//! `FilteredView` host for GTK (Linux-only): runs `filtrate`'s `ErasedEffect`
//! contract on Vulkan (`wgpu::Backends::VULKAN`).
//!
//! GTK never exposes a rendered widget's GPU texture handle through public
//! API, so the child is captured through the snapshot pipeline
//! (`snapshot_child` → `GskRenderNode` → `gsk_renderer_render_texture` →
//! `GdkTextureDownloader`). The filter executes on a headless Vulkan wgpu
//! device (matching Linux's Vulkan-only GPU policy and supporting `filtrate`'s
//! off-thread pipeline compilation), and the filtered pixels are presented to
//! GTK as a `GdkMemoryTexture`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use gdk4::prelude::*;
use glib::subclass::prelude::*;
use glib::thread_guard::ThreadGuard;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use gtk4::{Orientation, Widget};
use waterui_backend_core::ChildView;
use waterui_core::Environment;
use waterui_graphics::backend::filtrate::{
    EffectContext, EffectFrameClock, EffectInput, EffectOutput, PipelineCache,
};
use waterui_graphics::backend::{AnyEffect, ErasedEffect, FilteredView, ParamGuards};

use crate::renderer::GtkRenderer;

#[cfg(not(target_os = "linux"))]
compile_error!(
    "GTK FilteredView implementation is Linux-only. The waterui-gtk crate should not be built on non-Linux targets."
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelSize {
    width: u32,
    height: u32,
}

/// One cached GPU texture the filter pipeline uses, reallocated only when
/// its size changes.
#[derive(Debug)]
pub struct CachedTexture {
    size: PixelSize,
    texture: wgpu::Texture,
}

impl CachedTexture {
    fn get_or_create<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        label: &'static str,
        size: PixelSize,
        usage: wgpu::TextureUsages,
    ) -> &'a Self {
        if slot.as_ref().is_none_or(|cached| cached.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.width,
                    height: size.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
            });
            *slot = Some(Self { size, texture });
        }
        slot.as_ref().unwrap()
    }
}

/// The async bring-up state machine: device request, then filter setup.
/// `Idle` doubles as "ready for the next step" once the device exists.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SetupPhase {
    #[default]
    Idle,
    RequestingDevice,
    RequestingEffect,
    Ready,
}

mod imp {
    use gtk4::subclass::prelude::*;

    // The glib subclass macros expand against the parent scope, so this module
    // deliberately re-exports it wholesale rather than tracking each generated use.
    #[allow(
        clippy::wildcard_imports,
        reason = "glib subclass macros expand against the parent scope"
    )]
    use super::*;

    /// Everything the filter host owns. All fields are main-thread only —
    /// GTK widgets are confined to the GTK thread, and the `RefCell` never
    /// crosses an await (async tasks take the values they need and hand them
    /// back on completion).
    #[derive(Debug)]
    pub struct FilteredHost {
        /// The state the widget carries, `Rc`-shared so async device-setup and
        /// filter-setup tasks can publish their result back.
        pub state: Rc<RefCell<FilterState>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FilteredHost {
        const NAME: &'static str = "WateruiFilteredHost";
        type Type = super::FilteredHost;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for FilteredHost {
        fn dispose(&self) {
            let (child, _paintable) = {
                let mut state = self.state.borrow_mut();
                // Dropping the paintable disconnects its `invalidate-contents`
                // handler; the handler only holds a `WeakRef` to us.
                (state.child.take(), state.paintable.take())
            };
            if let Some(child) = child {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for FilteredHost {
        fn compute_expand(&self, hexpand: &mut bool, vexpand: &mut bool) {
            let child = self.state.borrow().child.clone();
            if let Some(child) = child {
                *hexpand = child.compute_expand(Orientation::Horizontal);
                *vexpand = child.compute_expand(Orientation::Vertical);
            }
        }

        fn measure(&self, orientation: Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.state
                .borrow()
                .child
                .clone()
                .map_or((-1, -1, -1, -1), |child| {
                    child.measure(orientation, for_size)
                })
        }

        #[allow(
            clippy::cast_sign_loss,
            reason = "allocated sizes and scale factor are non-negative"
        )]
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let child = self.state.borrow().child.clone();
            if let Some(child) = child {
                child.allocate(width, height, baseline, None);
            }
            let scale = self.obj().scale_factor().max(1) as u32;
            let size = PixelSize {
                width: (width.max(1) as u32).saturating_mul(scale),
                height: (height.max(1) as u32).saturating_mul(scale),
            };
            let mut state = self.state.borrow_mut();
            if state.capture_size != Some(size) {
                state.capture_size = Some(size);
                state.capture_dirty = true;
            }
        }

        fn unrealize(&self) {
            {
                let mut state = self.state.borrow_mut();
                state.generation += 1;
                state.capture_dirty = true;
                state.capture_size = None;
                state.presented = None;
                state.input_texture = None;
                state.output_texture = None;
                state.pipeline_cache = None;
                state.wgpu_queue = None;
                state.wgpu_device = None;
                // `gsk_renderer_new_for_surface` renderers must be
                // unrealized before disposal or GSK aborts.
                if let Some(renderer) = state.gsk_renderer.take() {
                    renderer.unrealize();
                }
                state.setup_phase = SetupPhase::Idle;
            }
            self.parent_unrealize();
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            self.snapshot_filtered(snapshot);
        }
    }

    pub struct FilterState {
        pub child: Option<gtk4::Widget>,
        pub paintable: Option<gtk4::WidgetPaintable>,
        /// The erased effect — a `filtrate::Executor` for a portable
        /// filter, or the GPU effect itself — built on this thread.
        pub effect: Option<Box<dyn ErasedEffect>>,
        /// The subscriptions feeding the effect's reactive parameters;
        /// dropping them freezes the parameters at their last value.
        pub guards: Option<ParamGuards>,
        /// The renderer that rasterizes the child's render node for capture.
        /// Bound to the surface; recreated on unrealize.
        pub gsk_renderer: Option<gsk::Renderer>,
        pub wgpu_device: Option<wgpu::Device>,
        pub wgpu_queue: Option<wgpu::Queue>,
        pub pipeline_cache: Option<Rc<PipelineCache>>,
        /// Where the async bring-up stands. The effect holds wgpu objects
        /// across `setup`, so a new device means a new setup.
        pub setup_phase: SetupPhase,
        /// Set when the child's contents or the pixel size changed, so the
        /// next snapshot re-captures and re-filters.
        pub capture_dirty: bool,
        /// The input size the next capture will produce, maintained by
        /// `size_allocate` so `snapshot` never has to guess the scale factor.
        pub capture_size: Option<PixelSize>,
        pub input_texture: Option<CachedTexture>,
        pub output_texture: Option<CachedTexture>,
        /// The filtered frame currently on screen.
        pub presented: Option<gdk4::Texture>,
        pub frame_clock: EffectFrameClock,
        /// Bumped on unrealize; in-flight async work created against a dead
        /// surface observes it and discards its result.
        pub generation: u64,
        /// Count of filtered frames this host has appended to its snapshot;
        /// the e2e readiness gate sequences per-host presentation events.
        pub presented_frames: u64,
    }

    // `ErasedEffect` and `ParamGuards` are not `Debug`; the counters and
    // presence flags carry everything a Debug dump is for.
    impl std::fmt::Debug for FilterState {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("FilterState")
                .field("child", &self.child)
                .field("paintable", &self.paintable)
                .field("effect", &self.effect.is_some())
                .field("guards", &self.guards.is_some())
                .field("gsk_renderer", &self.gsk_renderer)
                .field("wgpu_device", &self.wgpu_device)
                .field("wgpu_queue", &self.wgpu_queue)
                .field("setup_phase", &self.setup_phase)
                .field("capture_dirty", &self.capture_dirty)
                .field("capture_size", &self.capture_size)
                .field("input_texture", &self.input_texture)
                .field("output_texture", &self.output_texture)
                .field("presented", &self.presented)
                .field("generation", &self.generation)
                .field("presented_frames", &self.presented_frames)
                .finish_non_exhaustive()
        }
    }

    impl Default for FilteredHost {
        fn default() -> Self {
            Self {
                state: Rc::new(RefCell::new(FilterState {
                    child: None,
                    paintable: None,
                    effect: None,
                    guards: None,
                    gsk_renderer: None,
                    wgpu_device: None,
                    wgpu_queue: None,
                    pipeline_cache: None,
                    setup_phase: SetupPhase::Idle,
                    capture_dirty: true,
                    capture_size: None,
                    input_texture: None,
                    output_texture: None,
                    presented: None,
                    frame_clock: EffectFrameClock::new(),
                    generation: 0,
                    presented_frames: 0,
                })),
            }
        }
    }
}

glib::wrapper! {
    /// A container that presents its child's filtered rendering.
    ///
    /// The child is parented normally — measured, allocated, realized — but
    /// never reaches the screen unfiltered: `snapshot` emits only the filtered
    /// texture node, never `snapshot_child`.
    pub struct FilteredHost(ObjectSubclass<imp::FilteredHost>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl FilteredHost {
    fn new() -> Self {
        glib::Object::new()
    }

    /// Whether Vulkan device and effect setup finished and the current child
    /// contents have been filtered.
    #[cfg(feature = "preview")]
    #[must_use]
    pub(crate) fn is_settled(&self) -> bool {
        let state = self.imp().state.borrow();
        state.setup_phase == SetupPhase::Ready && !state.capture_dirty
    }
}

/// Builds the filtered-container widget hosting `content` under the erased
/// `effect`, keeping `guards` alive as long as the realization.
pub fn render_filtered_view(effect: AnyEffect, guards: ParamGuards, content: Widget) -> Widget {
    let host = FilteredHost::new();
    tracing::debug!(
        "[gtk-filter] create filter host host_id={}",
        host.as_ptr() as usize
    );
    content.set_parent(&host);
    // The host is transparent to layout — its measure and allocation pass the
    // content through untouched — so every layout channel reads through to
    // the content it captures.
    crate::layout::proposal::transparent_to_content(host.upcast_ref(), &content);
    // A filter lowers into `filtrate`'s `Executor` here; a GPU-only effect
    // arrives as itself. The boxed effect is `!Send` and stays on the GTK
    // main thread.
    let mut effect = effect.build();

    // `GtkWidgetPaintable` reports damage inside the child subtree
    // (`invalidate-contents`); that is the recapture trigger — an unrelated
    // sibling redrawing must not re-run the capture pipeline.
    let paintable = gtk4::WidgetPaintable::new(Some(&content));
    paintable.connect_invalidate_contents({
        let host = host.downgrade();
        move |_| {
            let Some(host) = host.upgrade() else { return };
            host.imp().state.borrow_mut().capture_dirty = true;
            host.queue_draw();
        }
    });

    // The effect's redraw callback (animated parameters, external wakers)
    // schedules a GTK frame; the `WeakRef` crosses threads inside a
    // `ThreadGuard` and is only dereferenced back on the main context.
    let host_guard = Arc::new(ThreadGuard::new(host.downgrade()));
    let main_context = glib::MainContext::default();
    let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let host_guard = Arc::clone(&host_guard);
        main_context.invoke(move || {
            if let Some(host) = host_guard.get_ref().upgrade() {
                host.queue_draw();
            }
        });
    });
    effect.set_redraw_callback(waker);

    {
        let mut state = host.imp().state.borrow_mut();
        state.child = Some(content);
        state.effect = Some(effect);
        state.guards = Some(guards);
        state.paintable = Some(paintable);
    }

    host.upcast()
}

/// Downloads `texture` as R8G8B8A8 premultiplied rows, returning the pixel
/// bytes and their row stride.
fn download_rgba_premultiplied(texture: &gdk4::Texture) -> (glib::Bytes, usize) {
    let mut downloader = gdk4::TextureDownloader::new(texture);
    downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
    downloader.download_bytes()
}

impl imp::FilteredHost {
    /// The `snapshot` vfunc body: ensure the Vulkan wgpu stack exists,
    /// recapture the child when its contents changed, run the filter, and
    /// emit the filtered texture node.
    ///
    /// Every `self.state.borrow()` is bound to a `let` before the code that
    /// might borrow again: a borrow sitting in a `match` or `if` scrutinee
    /// lives until the whole expression ends, which would keep the `RefCell`
    /// borrowed across `init_gsk_renderer`/`capture_and_filter` and panic.
    #[allow(
        clippy::cast_precision_loss,
        reason = "GSK works in f32 logical units; widget sizes are well inside its exact range"
    )]
    fn snapshot_filtered(&self, snapshot: &gtk4::Snapshot) {
        let obj = self.obj().clone();
        let child = self.state.borrow().child.clone();
        let Some(child) = child else { return };
        let Some(surface) = obj.native().and_then(|native| native.surface()) else {
            return;
        };

        self.init_gsk_renderer(&surface);
        self.init_wgpu();
        self.init_filter();

        let ready = matches!(self.state.borrow().setup_phase, SetupPhase::Ready);
        if !ready {
            // Device request or effect setup still in flight; they queue a
            // redraw when they land.
            return;
        }

        let capture_dirty = self.state.borrow().capture_dirty;
        let needs_redraw = if capture_dirty {
            self.capture_and_filter(&obj, &child).unwrap_or(false)
        } else {
            false
        };

        let presented = self.state.borrow().presented.clone();
        if let Some(texture) = presented {
            let rect = graphene::Rect::new(0.0, 0.0, obj.width() as f32, obj.height() as f32);
            snapshot.append_texture(&texture, &rect);
            let mut state = self.state.borrow_mut();
            state.presented_frames += 1;
            tracing::debug!(
                "[gtk-filter] filtered frame presented host_id={} seq={}",
                obj.as_ptr() as usize,
                state.presented_frames
            );
        }
        if needs_redraw {
            obj.queue_draw();
        }
    }

    /// Creates the GSK capture renderer bound to `surface`.
    fn init_gsk_renderer(&self, surface: &gdk4::Surface) {
        if self.state.borrow().gsk_renderer.is_some() {
            return;
        }
        let renderer = gsk::Renderer::for_surface(surface).unwrap_or_else(|| {
            panic!("FilteredView: gsk_renderer_new_for_surface returned no renderer")
        });
        self.state.borrow_mut().gsk_renderer = Some(renderer);
    }

    /// Requests a Vulkan wgpu device on the main context.
    fn init_wgpu(&self) {
        {
            let mut state = self.state.borrow_mut();
            if state.wgpu_device.is_some() || state.setup_phase != SetupPhase::Idle {
                return;
            }
            state.setup_phase = SetupPhase::RequestingDevice;
        }

        let generation = self.state.borrow().generation;
        let obj = self.obj().clone();
        let imp_state = Rc::clone(&self.state);
        glib::MainContext::default().spawn_local(async move {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::VULKAN;
            let instance = wgpu::Instance::new(descriptor);
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .expect("FilteredView: failed to request Vulkan wgpu adapter");

            // Request what the adapter actually supports: downlevel limits would
            // starve compute filters of workgroup and storage resources the
            // device really has.
            let device_descriptor = wgpu::DeviceDescriptor {
                label: Some("WaterUI GTK FilteredView (Vulkan) Device"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::default(),
                trace: wgpu::Trace::default(),
            };
            let result = adapter.request_device(&device_descriptor).await;
            {
                let mut state = imp_state.borrow_mut();
                if state.generation != generation {
                    return;
                }
                match result {
                    Ok((device, queue)) => {
                        device.on_uncaptured_error(Arc::new(|error: wgpu::Error| {
                            tracing::error!("[wgpu] uncaptured error: {error}");
                        }));
                        state.wgpu_device = Some(device);
                        state.wgpu_queue = Some(queue);
                        state.pipeline_cache = Some(Rc::new(PipelineCache::new()));
                        state.setup_phase = SetupPhase::Idle;
                    }
                    Err(error) => {
                        panic!("FilteredView: failed to request wgpu device: {error}")
                    }
                }
            }
            obj.queue_draw();
        });
    }

    /// Runs the effect's `setup` once the Vulkan device exists.
    fn init_filter(&self) {
        let (device, queue, pipeline_cache, mut effect) = {
            let mut state = self.state.borrow_mut();
            if state.setup_phase != SetupPhase::Idle {
                return;
            }
            let (Some(device), Some(queue), Some(pipeline_cache), Some(effect)) = (
                state.wgpu_device.clone(),
                state.wgpu_queue.clone(),
                state.pipeline_cache.clone(),
                state.effect.take(),
            ) else {
                return;
            };
            state.setup_phase = SetupPhase::RequestingEffect;
            (device, queue, pipeline_cache, effect)
        };

        let generation = self.state.borrow().generation;
        let obj = self.obj().clone();
        let imp_state = Rc::clone(&self.state);
        glib::MainContext::default().spawn_local(async move {
            let context = EffectContext {
                device: &device,
                queue: &queue,
                input_format: wgpu::TextureFormat::Rgba8Unorm,
                output_format: wgpu::TextureFormat::Rgba8Unorm,
                pipelines: &pipeline_cache,
            };
            effect
                .setup(&context)
                .await
                .unwrap_or_else(|error| panic!("FilteredView: effect setup failed: {error}"));
            {
                let mut state = imp_state.borrow_mut();
                state.effect = Some(effect);
                if state.generation == generation {
                    state.setup_phase = SetupPhase::Ready;
                    state.capture_dirty = true;
                } else {
                    // The effect was set up against a dead surface; leave
                    // the phase `unrealize` already reset so the next
                    // snapshot runs the whole bring-up again.
                    state.setup_phase = SetupPhase::Idle;
                }
            }
            obj.queue_draw();
        });
    }

    /// The per-snapshot GPU handles the capture phases share, cloned out of
    /// the state so no `RefCell` borrow crosses a call boundary.
    fn gpu_parts(&self) -> Option<GpuParts> {
        let state = self.state.borrow();
        match (
            state.gsk_renderer.clone(),
            state.wgpu_device.clone(),
            state.wgpu_queue.clone(),
            state.capture_size,
        ) {
            (Some(renderer), Some(device), Some(queue), Some(size)) => Some(GpuParts {
                renderer,
                device,
                queue,
                size,
            }),
            _ => None,
        }
    }

    /// Captures the child's rendering, runs the filter on Vulkan, and
    /// publishes the result as `state.presented`.
    ///
    /// On success the capture-dirty flag is consumed and the return value is
    /// the filter's "another frame needed" hint; on failure the flag stays
    /// set so the next snapshot retries.
    fn capture_and_filter(&self, obj: &FilteredHost, child: &gtk4::Widget) -> Option<bool> {
        let gpu = self.gpu_parts()?;
        let Some(input_texture) = self.capture_child(obj, child, &gpu) else {
            // An empty child subtree is a legitimate empty frame — present
            // nothing, but do consume the dirty flag.
            let mut state = self.state.borrow_mut();
            state.presented = None;
            state.capture_dirty = false;
            return Some(false);
        };
        #[allow(
            clippy::cast_precision_loss,
            reason = "display scale factors are small positive integers"
        )]
        let length_scale = obj.scale_factor().max(1) as f32;
        let needs_redraw = self.render_filtered(&gpu, &input_texture, length_scale);
        self.state.borrow_mut().capture_dirty = false;
        Some(needs_redraw)
    }

    /// Renders the child's render node to pixels and uploads them into the
    /// cached input texture. `None` means the child produced no node at all.
    #[allow(
        clippy::cast_precision_loss,
        reason = "GSK works in f32 logical units; widget sizes are well inside its exact range"
    )]
    fn capture_child(
        &self,
        obj: &FilteredHost,
        child: &gtk4::Widget,
        gpu: &GpuParts,
    ) -> Option<wgpu::Texture> {
        // Snapshot the child into its own `Snapshot` and rasterize the node
        // at device resolution: the capture is the filter's input, so it has
        // to carry real pixels, not logical units.
        let child_snapshot = gtk4::Snapshot::new();
        obj.snapshot_child(child, &child_snapshot);
        let node = child_snapshot.to_node()?;
        let scale = obj.scale_factor().max(1) as f32;
        let node =
            gsk::TransformNode::new(&node, Some(&gsk::Transform::default().scale(scale, scale)));
        let captured = gpu.renderer.render_texture(
            &node,
            Some(&graphene::Rect::new(
                0.0,
                0.0,
                gpu.size.width as f32,
                gpu.size.height as f32,
            )),
        );

        let (pixels, stride) = download_rgba_premultiplied(&captured);

        let input_texture = {
            let mut state = self.state.borrow_mut();
            let input = CachedTexture::get_or_create(
                &mut state.input_texture,
                &gpu.device,
                "waterui_gtk_applied_filter_input",
                gpu.size,
                wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
            );
            input.texture.clone()
        };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &input_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(
                    u32::try_from(stride).expect("FilteredView: capture stride exceeds u32"),
                ),
                rows_per_image: Some(gpu.size.height),
            },
            wgpu::Extent3d {
                width: gpu.size.width,
                height: gpu.size.height,
                depth_or_array_layers: 1,
            },
        );
        Some(input_texture)
    }

    /// Runs the filter into the cached Vulkan output texture, reads back the
    /// RGBA8 premultiplied pixels into a `GdkMemoryTexture`, and publishes it
    /// as `state.presented`. Returns the filter's "another frame needed" hint.
    fn render_filtered(
        &self,
        gpu: &GpuParts,
        input_texture: &wgpu::Texture,
        length_scale: f32,
    ) -> bool {
        let (output_width, output_height) = {
            let state = self.state.borrow();
            state
                .effect
                .as_ref()
                .expect("FilteredView used before setup")
                .output_size(gpu.size.width, gpu.size.height)
        };
        let output_size = PixelSize {
            width: output_width.max(1),
            height: output_height.max(1),
        };
        let output_texture = {
            let mut state = self.state.borrow_mut();
            let output = CachedTexture::get_or_create(
                &mut state.output_texture,
                &gpu.device,
                "waterui_gtk_applied_filter_output",
                output_size,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            );
            output.texture.clone()
        };

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("WaterUI GTK FilteredView"),
            });
        let needs_redraw = {
            let mut state = self.state.borrow_mut();
            let timing = state.frame_clock.tick();
            let effect = state
                .effect
                .as_mut()
                .expect("FilteredView used before setup");
            let input =
                EffectInput::new(&gpu.device, &gpu.queue, input_texture, timing, length_scale);
            let output = EffectOutput::new(&gpu.device, &gpu.queue, &output_texture);
            effect
                .encode_render(&input, &output, &mut encoder)
                .unwrap_or_else(|error| panic!("FilteredView: effect render failed: {error}"))
                || effect.redraw_hint()
        };
        let gdk_texture = readback_texture_rgba(gpu, &output_texture, output_size, encoder);
        self.state.borrow_mut().presented = Some(gdk_texture);
        needs_redraw
    }
}

/// Copies `output_texture` to a staging buffer, submits `encoder`, and wraps
/// the RGBA8 premultiplied pixels in a `GdkMemoryTexture`.
fn readback_texture_rgba(
    gpu: &GpuParts,
    output_texture: &wgpu::Texture,
    output_size: PixelSize,
    mut encoder: wgpu::CommandEncoder,
) -> gdk4::Texture {
    let unpadded_bpr = output_size.width * 4;
    let padded_bpr = unpadded_bpr.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("WaterUI GTK FilteredView Readback"),
        size: u64::from(padded_bpr) * u64::from(output_size.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: output_texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bpr),
                rows_per_image: Some(output_size.height),
            },
        },
        wgpu::Extent3d {
            width: output_size.width,
            height: output_size.height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .expect("FilteredView: readback map callback dropped")
        .expect("FilteredView: readback buffer map failed");

    let mapped = slice
        .get_mapped_range()
        .expect("FilteredView: readback buffer range is mapped");
    let row_bytes = usize::try_from(unpadded_bpr).expect("row bytes fit usize");
    let padded_bytes = usize::try_from(padded_bpr).expect("padded row bytes fit usize");
    let height = usize::try_from(output_size.height).expect("height fits usize");
    let mut pixels = Vec::with_capacity(row_bytes * height);
    for row in 0..height {
        let start = row * padded_bytes;
        pixels.extend_from_slice(&mapped[start..start + row_bytes]);
    }
    drop(mapped);
    readback.unmap();

    let width_i32 =
        i32::try_from(output_size.width).expect("FilteredView: output width exceeds i32");
    let height_i32 =
        i32::try_from(output_size.height).expect("FilteredView: output height exceeds i32");
    gdk4::MemoryTexture::new(
        width_i32,
        height_i32,
        gdk4::MemoryFormat::R8g8b8a8Premultiplied,
        &glib::Bytes::from_owned(pixels),
        row_bytes,
    )
    .upcast()
}

/// Snapshot-scoped clones of the state handles `capture_child` and
/// `render_filtered` share.
struct GpuParts {
    renderer: gsk::Renderer,
    device: wgpu::Device,
    queue: wgpu::Queue,
    size: PixelSize,
}

/// Renders a `FilteredView` into a GTK filtered host widget.
pub fn render_filtered<C: ChildView<GtkRenderer>>(
    view: FilteredView<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let content = view.content.realize(renderer, env, ());
    render_filtered_view(view.effect, view.guards, content)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gdk4::MemoryFormat;
    use glib::Bytes;

    use super::*;

    /// Pumps the main context until `presented` differs from `previous`
    /// (or, with `None`, simply exists) — one iteration at a time so GTK's
    /// frame clock and the async bring-up tasks all get to run.
    fn wait_for_frame(host: &FilteredHost, previous: Option<&gdk4::Texture>) {
        let context = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(30);
        let ticker =
            glib::timeout_add_local(Duration::from_millis(25), || glib::ControlFlow::Continue);
        loop {
            let done = {
                let state = host.imp().state.borrow();
                match (&state.presented, previous) {
                    (Some(texture), Some(previous)) => {
                        !std::ptr::eq(texture.as_ptr(), previous.as_ptr())
                    }
                    (Some(_), None) => true,
                    (None, _) => false,
                }
            };
            if done {
                ticker.remove();
                return;
            }
            if Instant::now() >= deadline {
                ticker.remove();
                panic!("timed out waiting for the filtered frame");
            }
            context.iteration(true);
        }
    }

    /// The RGBA bytes of the pixel at the centre of a 64×64 texture.
    fn centre_pixel(texture: &gdk4::Texture) -> [u8; 4] {
        let (pixels, stride) = download_rgba_premultiplied(texture);
        pixels[32 * stride + 32 * 4..][..4]
            .try_into()
            .expect("four bytes per pixel")
    }

    #[allow(
        clippy::cast_sign_loss,
        reason = "the fixture size is a positive constant"
    )]
    fn solid_texture(pixel: [u8; 4], size: i32) -> gdk4::MemoryTexture {
        let pixels: Vec<u8> = (0..size * size).flat_map(|_| pixel).collect();
        gdk4::MemoryTexture::new(
            size,
            size,
            MemoryFormat::R8g8b8a8Premultiplied,
            &Bytes::from_owned(pixels),
            size as usize * 4,
        )
    }

    /// End-to-end: a solid-red `Picture` filtered by `Invert` must present an
    /// opaque cyan frame, and swapping the child's contents for blue must
    /// produce a fresh capture (opaque yellow). Red and blue are chosen so a
    /// channel swap anywhere between the GSK capture and the presented
    /// texture fails the assertion; a grey fixture cannot see one.
    #[test]
    fn applied_filter_inverts_and_recaptures_child_pixels() {
        gtk4::init().expect("GTK tests need a display; run them under xvfb-run");

        let picture = gtk4::Picture::for_paintable(&solid_texture([255, 0, 0, 255], 64));
        picture.set_content_fit(gtk4::ContentFit::Fill);
        let host = render_filtered_view(
            AnyEffect::filter(waterui_graphics::backend::filtrate::filters::Invert),
            ParamGuards::default(),
            picture.clone().upcast(),
        );
        let host = host
            .downcast::<FilteredHost>()
            .expect("render_filtered_view returns the host widget");

        let window = gtk4::Window::new();
        window.set_default_size(64, 64);
        window.set_child(Some(&host));
        window.present();

        wait_for_frame(&host, None);
        let presented = host
            .imp()
            .state
            .borrow()
            .presented
            .clone()
            .expect("a presented texture exists after the first frame");
        assert_eq!((presented.width(), presented.height()), (64, 64));
        assert_eq!(
            centre_pixel(&presented),
            [0, 255, 255, 255],
            "inverting opaque red must produce opaque cyan"
        );

        // Changing the child's pixels must trigger a recapture via
        // `WidgetPaintable::invalidate-contents`.
        picture.set_paintable(Some(&solid_texture([0, 0, 255, 255], 64)));
        wait_for_frame(&host, Some(&presented));
        let presented = host
            .imp()
            .state
            .borrow()
            .presented
            .clone()
            .expect("a presented texture exists after recapture");
        assert_eq!(
            centre_pixel(&presented),
            [255, 255, 0, 255],
            "inverting opaque blue must produce opaque yellow"
        );

        window.close();
    }
}
