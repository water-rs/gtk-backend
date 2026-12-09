//! In-process `GTK4` preview runner driven by `water preview` and
//! `water preview --all`.
//!
//! Mounts a `WaterUI` view inside an undecorated `gtk4::Window` at the
//! requested logical size, settles `ContentLedger` items and any asynchronous
//! `FilteredHost` pipelines, and rasterizes the widget tree through `GSK` at
//! the requested display scale into premultiplied `RGBA8` pixels.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future as _;
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use accesskit::ActionRequest;
use gdk4::prelude::TextureExt as _;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use nami::Signal as _;
use num_traits::ToPrimitive as _;
use waterui::theme::{color::Background, installed_color_signal};
use waterui_backend_core::ResourceContext;
use waterui_backend_core::input::InputEvent;
use waterui_backend_core::offscreen::{
    Capture, CaptureColor, CapturedFrame, FrameAlpha, MountRequest, MountedSession, OffscreenMount,
    OffscreenSession, PumpOutcome,
};
use waterui_capture::content_ledger::{ContentError, ContentFailure};
use waterui_capture::view_renderer::RenderError;
use waterui_capture::{ContentLedger, RenderResult};
use waterui_controls::menu::CloseWindowChord;
use waterui_core::handler::ViewBuilder;
use waterui_core::{AnyView, Environment};
use waterui_graphics::color::{Srgb, WorkingColor, working};
use waterui_preview_host::PreviewHostError;
use waterui_preview_protocol::run::{PreviewColorScheme, PreviewRunConfig};

use crate::components::graphics::applied_filter::FilteredHost;
use crate::renderer::GtkRenderer;
use crate::util::{ScopedCss, resolved_color_to_css_rgba};

/// The mounted offscreen session a `GTK4` preview binary drives.
pub type PreviewSession = GtkOffscreenSession;

/// Per-frame timing breakdown reported by [`GtkOffscreenSession`].
#[derive(Debug, Clone, Copy, Default)]
pub struct GtkFrameProfile;

/// Why reading back a frame from [`GtkOffscreenSession`] failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureFailure {
    /// The preview window has no `GDK` surface yet.
    #[error("the GTK preview window has no GDK surface")]
    MissingSurface,
    /// Neither a surface-matched `GSK` renderer nor `CairoRenderer` could be
    /// realized for the preview window.
    #[error("failed to create a GSK renderer for the GTK preview surface")]
    RendererUnavailable,
    /// `GTK4` preview capture does not support high-dynamic-range readback.
    #[error("GTK preview capture does not support HDR readback")]
    UnsupportedHdr,
    /// `GSK` produced a texture with non-positive dimensions.
    #[error("GSK returned a texture with invalid dimensions {width}x{height}")]
    InvalidTextureSize {
        /// Texture width reported by `GDK`.
        width: i32,
        /// Texture height reported by `GDK`.
        height: i32,
    },
}

/// Why a `GTK4` preview run failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PreviewError {
    /// `GTK4` failed to initialize (for example, no X11 or Wayland display).
    #[error("failed to initialize GTK4: {0}")]
    GtkInit(#[from] glib::BoolError),
    /// The offscreen session could not mount the view.
    #[error(transparent)]
    Mount(#[from] RenderError),
    /// The preview host failed to settle, capture, or write the run.
    #[error(transparent)]
    Host(#[from] PreviewHostError<CaptureFailure>),
}

/// Offscreen renderer that mounts `WaterUI` views into a `GTK4` window and
/// captures frames through `GSK`.
#[derive(Debug, Clone, Copy, Default)]
pub struct GtkOffscreenRenderer;

impl GtkOffscreenRenderer {
    /// Creates a new `GTK4` offscreen renderer.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// A live `GTK4` view tree mounted by [`GtkOffscreenRenderer`].
pub struct GtkOffscreenSession {
    window: gtk4::Window,
    root: gtk4::Widget,
    gsk_renderer: Option<gsk::Renderer>,
    ledger: ContentLedger,
    env: Environment,
    _background_css: ScopedCss,
    logical_width: i32,
    logical_height: i32,
    pixel_width: u32,
    pixel_height: u32,
    scale: f32,
    color: CaptureColor,
    first_frame_ticked: Rc<Cell<bool>>,
    redraw_requested: bool,
}

impl std::fmt::Debug for GtkOffscreenSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GtkOffscreenSession")
            .field("logical_width", &self.logical_width)
            .field("logical_height", &self.logical_height)
            .field("pixel_width", &self.pixel_width)
            .field("pixel_height", &self.pixel_height)
            .field("scale", &self.scale)
            .field("color", &self.color)
            .finish_non_exhaustive()
    }
}

impl Drop for GtkOffscreenSession {
    fn drop(&mut self) {
        if let Some(renderer) = self.gsk_renderer.take() {
            renderer.unrealize();
        }
        self.window.close();
        drain_main_context(&glib::MainContext::default());
    }
}

impl OffscreenMount for GtkOffscreenRenderer {
    type Session = GtkOffscreenSession;

    /// Mounts the tree `content` builds under `env` in an undecorated `GTK4`
    /// window shaped by `request`.
    ///
    /// # Errors
    /// Returns [`RenderError`] when `request` asks for `HDR` readback.
    fn mount(
        &self,
        content: impl ViewBuilder,
        env: &Environment,
        request: MountRequest,
    ) -> Result<Self::Session, RenderError> {
        if request.hdr() {
            return Err(RenderError::Capture(Box::new(
                CaptureFailure::UnsupportedHdr,
            )));
        }

        let size = request.size();
        let scale = normalize_scale(request.scale());
        let logical_width = logical_dimension(size.width);
        let logical_height = logical_dimension(size.height);
        let pixel_width = pixel_dimension(size.width, scale);
        let pixel_height = pixel_dimension(size.height, scale);

        let window = gtk4::Window::builder()
            .default_width(logical_width)
            .default_height(logical_height)
            .decorated(false)
            .build();

        let ledger = ContentLedger::new();
        let mut mount_env = env.extending(ledger.clone());
        if installed_color_signal::<Background>(&mount_env).is_none() {
            crate::theme::install(&mut mount_env, window.upcast_ref());
        }
        if mount_env.get::<CloseWindowChord>().is_none() {
            mount_env.insert(CloseWindowChord::standard());
        }
        crate::install_menu_shortcuts(&window, &mut mount_env);

        let background_css = ScopedCss::attach(
            &window,
            "waterui-preview-background",
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let background = resolve_background_color(&mount_env);
        background_css.set_declarations(&format!(
            "background-color: {}; margin: 0; padding: 0; border: 0; box-shadow: none;",
            resolved_color_to_css_rgba(background),
        ));

        let mut renderer = GtkRenderer::new();
        let root = renderer.render(content.build(), &mount_env);
        window.set_child(Some(&root));

        let first_frame_ticked = Rc::new(Cell::new(false));
        let ticked = Rc::clone(&first_frame_ticked);
        window.add_tick_callback(move |_, _| {
            ticked.set(true);
            glib::ControlFlow::Break
        });

        window.present();

        Ok(GtkOffscreenSession {
            window,
            root,
            gsk_renderer: None,
            ledger,
            env: mount_env,
            _background_css: background_css,
            logical_width,
            logical_height,
            pixel_width,
            pixel_height,
            scale,
            color: request.color(),
            first_frame_ticked,
            redraw_requested: false,
        })
    }
}

impl GtkOffscreenSession {
    fn background_rgba(&self) -> gdk4::RGBA {
        let color = resolve_background_color(&self.env);
        let srgb = working::to_srgb(color);
        gdk4::RGBA::new(
            srgb.red.clamp(0.0, 1.0),
            srgb.green.clamp(0.0, 1.0),
            srgb.blue.clamp(0.0, 1.0),
            color.components[3].clamp(0.0, 1.0),
        )
    }

    fn ensure_gsk_renderer(&mut self) -> Result<&gsk::Renderer, CaptureFailure> {
        if self.gsk_renderer.is_none() {
            let surface = self
                .window
                .surface()
                .ok_or(CaptureFailure::MissingSurface)?;
            let renderer = create_renderer(&surface)?;
            self.gsk_renderer = Some(renderer);
        }
        Ok(self
            .gsk_renderer
            .as_ref()
            .expect("GSK renderer initialized above"))
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "GSK viewport rectangles use f32 units; window sizes are small integers"
    )]
    fn capture_sdr(&mut self) -> Result<RenderResult, CaptureFailure> {
        if self.color == CaptureColor::HdrDisplayP3 {
            return Err(CaptureFailure::UnsupportedHdr);
        }

        let context = glib::MainContext::default();
        drain_main_context(&context);

        let background = self.background_rgba();
        let logical_rect = graphene::Rect::new(
            0.0,
            0.0,
            self.logical_width as f32,
            self.logical_height as f32,
        );
        let snapshot = gtk4::Snapshot::new();
        snapshot.append_color(&background, &logical_rect);
        self.window.snapshot_child(&self.root, &snapshot);

        let node = snapshot
            .to_node()
            .expect("background color node guarantees a non-empty snapshot");
        let scaled = gsk::TransformNode::new(
            &node,
            Some(&gsk::Transform::default().scale(self.scale, self.scale)),
        );
        let viewport =
            graphene::Rect::new(0.0, 0.0, self.pixel_width as f32, self.pixel_height as f32);
        let renderer = self.ensure_gsk_renderer()?;
        let texture = renderer.render_texture(&scaled, Some(&viewport));

        let raw_width = texture.width();
        let raw_height = texture.height();
        let (Ok(width), Ok(height)) = (u32::try_from(raw_width), u32::try_from(raw_height)) else {
            return Err(CaptureFailure::InvalidTextureSize {
                width: raw_width,
                height: raw_height,
            });
        };
        if width == 0 || height == 0 {
            return Err(CaptureFailure::InvalidTextureSize {
                width: raw_width,
                height: raw_height,
            });
        }

        let mut downloader = gdk4::TextureDownloader::new(&texture);
        downloader.set_format(gdk4::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, stride) = downloader.download_bytes();

        let width_usize = usize::try_from(width).expect("texture width fits usize");
        let height_usize = usize::try_from(height).expect("texture height fits usize");
        let row_bytes = width_usize
            .checked_mul(4)
            .expect("row byte count fits usize");
        let mut rgba = Vec::with_capacity(row_bytes * height_usize);
        for row in 0..height_usize {
            let start = row * stride;
            rgba.extend_from_slice(&bytes[start..start + row_bytes]);
        }

        Ok(RenderResult::new(rgba, width, height))
    }
}

impl OffscreenSession for GtkOffscreenSession {
    type Profile = GtkFrameProfile;

    fn pump_at(&mut self, _at: Instant, capture: bool) -> PumpOutcome<Self::Profile> {
        let context = glib::MainContext::default();
        drain_main_context(&context);
        if self.redraw_requested {
            self.redraw_requested = false;
            self.window.queue_draw();
            drain_main_context(&context);
        }
        let frame = if capture {
            self.capture_sdr().ok()
        } else {
            None
        };
        PumpOutcome {
            rebuilt: false,
            profile: GtkFrameProfile,
            tree_update: None,
            content_types: BTreeMap::new(),
            frame,
            hdr_frame: None,
            device_lost: false,
            ui_focus: None,
        }
    }

    fn is_settled(&self) -> bool {
        !self.redraw_requested
            && !glib::MainContext::default().pending()
            && self.first_frame_ticked.get()
            && filtered_hosts_settled(&self.root)
    }

    fn is_settled_except_perpetual(&self) -> bool {
        self.is_settled()
    }

    fn has_pending_semantic_update(&self) -> bool {
        false
    }

    fn perform_accessibility_action(&mut self, _request: ActionRequest) -> bool {
        false
    }

    fn push_input_event(&mut self, _event: InputEvent) {}

    fn request_redraw(&mut self) {
        self.redraw_requested = true;
        self.window.queue_draw();
    }

    fn clear_ui_focus(&mut self) -> bool {
        let had_focus = gtk4::prelude::GtkWindowExt::focus(&self.window).is_some();
        gtk4::prelude::GtkWindowExt::set_focus(&self.window, gtk4::Widget::NONE);
        had_focus
    }

    fn wait_for_local_work(&self, timeout: Duration) -> bool {
        let context = glib::MainContext::default();
        if context.pending() {
            return true;
        }
        if timeout.is_zero() {
            return false;
        }
        let timed_out = Rc::new(Cell::new(false));
        let timed_out_flag = Rc::clone(&timed_out);
        let timer = glib::timeout_add_local_once(timeout, move || {
            timed_out_flag.set(true);
        });
        context.iteration(true);
        let fired = timed_out.get();
        if !fired {
            timer.remove();
        }
        !fired
    }
}

impl MountedSession for GtkOffscreenSession {
    type Failure = CaptureFailure;

    fn frame_alpha(&self) -> FrameAlpha {
        FrameAlpha::Premultiplied
    }

    fn await_content(&mut self, _at: Instant, deadline: Duration) -> Result<(), ContentError> {
        let context = glib::MainContext::default();
        let until = Instant::now() + deadline;
        // Wake the GLib loop periodically so the deadline is enforced even if
        // no display or async event arrives.
        let ticker =
            glib::timeout_add_local(Duration::from_millis(16), || glib::ControlFlow::Continue);
        let mut draw_queued = false;
        let result = loop {
            drain_main_context(&context);

            let mapped_and_sized = self.window.is_mapped()
                && self.window.surface().is_some()
                && self.window.width() > 0
                && self.window.height() > 0;

            if mapped_and_sized && !draw_queued {
                self.window.queue_draw();
                draw_queued = true;
            }

            let view_settled = mapped_and_sized
                && self.first_frame_ticked.get()
                && filtered_hosts_settled(&self.root);

            match poll_settled(&self.ledger) {
                Poll::Ready(Ok(())) if view_settled => {
                    drain_main_context(&context);
                    break Ok(());
                }
                Poll::Ready(Err(failure)) => break Err(ContentError::Failed(failure)),
                Poll::Ready(Ok(())) | Poll::Pending => {}
            }

            if Instant::now() >= until {
                break Err(ContentError::Pending {
                    outstanding: self.ledger.outstanding(),
                    deadline,
                });
            }

            context.iteration(true);
        };
        ticker.remove();
        result
    }

    fn capture_at(&mut self, _at: Instant) -> Result<Capture, Self::Failure> {
        let frame = self.capture_sdr()?;
        Ok(Capture {
            frame: CapturedFrame::Sdr(frame),
            alpha: FrameAlpha::Premultiplied,
        })
    }
}

/// Runs one `GTK4` preview capture and writes its configured output.
///
/// # Errors
/// Returns [`PreviewError`] if `GTK4` fails to initialize, the view cannot be
/// mounted, owed content fails or times out, rasterization fails, or writing
/// the output fails.
pub fn run(
    compose: impl FnOnce(Environment) -> Environment + 'static,
    view: impl Fn() -> AnyView + 'static,
    resources: ResourceContext,
    config: PreviewRunConfig,
) -> Result<(), PreviewError> {
    run_session(compose, view, resources, config, |mut session, config| {
        waterui_preview_host::drive(&mut session, config.mode(), config.content_deadline())
    })
}

/// Initializes `GTK4`, mounts `view` under the composed environment, and hands
/// the live [`PreviewSession`] to `drive`.
///
/// # Errors
/// Returns [`PreviewError`] if `GTK4` fails to initialize, mounting fails, or
/// `drive` returns an error.
pub fn run_session(
    compose: impl FnOnce(Environment) -> Environment + 'static,
    view: impl Fn() -> AnyView + 'static,
    resources: ResourceContext,
    config: PreviewRunConfig,
    drive: impl FnOnce(PreviewSession, PreviewRunConfig) -> Result<(), PreviewHostError<CaptureFailure>>
    + 'static,
) -> Result<(), PreviewError> {
    gtk4::init()?;

    if let Some(scheme) = config.color_scheme()
        && let Some(settings) = gtk4::Settings::default()
    {
        settings.set_property(
            "gtk-application-prefer-dark-theme",
            matches!(scheme, PreviewColorScheme::Dark),
        );
    }

    let inspector = crate::init_main_thread_executors();
    let mut env = Environment::new();
    waterui::inspector::install(&mut env, inspector);
    waterui_text::install_system_font_collection(&mut env);
    env.insert(resources);
    waterui_backend_core::install_application_resources(&mut env);
    env.insert(CloseWindowChord::standard());

    // Install GTK's platform theme before `compose(env)` so the application
    // sees platform defaults and can override any slot it wants.
    let probe = gtk4::Window::new();
    crate::theme::install(&mut env, probe.upcast_ref());

    let env = compose(env);
    let request = waterui_preview_host::mount_request(&config);
    let session = GtkOffscreenRenderer::new().mount(view, &env, request)?;
    drive(session, config)?;
    Ok(())
}

fn create_renderer(surface: &gdk4::Surface) -> Result<gsk::Renderer, CaptureFailure> {
    if let Some(renderer) = gsk::Renderer::for_surface(surface) {
        return Ok(renderer);
    }
    let cairo = gsk::CairoRenderer::new();
    cairo
        .realize(gdk4::Surface::NONE)
        .map_err(|_| CaptureFailure::RendererUnavailable)?;
    Ok(cairo.upcast())
}

fn resolve_background_color(env: &Environment) -> WorkingColor {
    installed_color_signal::<Background>(env).map_or_else(
        || Srgb::new(1.0, 1.0, 1.0).resolve(),
        |signal| signal.snapshot(),
    )
}

fn poll_settled(ledger: &ContentLedger) -> Poll<Result<(), ContentFailure>> {
    pin!(ledger.settled()).poll(&mut Context::from_waker(Waker::noop()))
}

fn drain_main_context(context: &glib::MainContext) {
    while context.iteration(false) {}
}

fn filtered_hosts_settled(widget: &gtk4::Widget) -> bool {
    if let Some(host) = widget.downcast_ref::<FilteredHost>()
        && !host.is_settled()
    {
        return false;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if !filtered_hosts_settled(&current) {
            return false;
        }
        child = current.next_sibling();
    }
    true
}

const fn normalize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn logical_dimension(points: f32) -> i32 {
    if !points.is_finite() || points <= 1.0 {
        return 1;
    }
    points.round().to_i32().unwrap_or(1).max(1)
}

fn pixel_dimension(points: f32, scale: f32) -> u32 {
    let scaled = f64::from(points.max(1.0)) * f64::from(scale);
    if !scaled.is_finite() || scaled <= 1.0 {
        return 1;
    }
    scaled.round().to_u32().unwrap_or(1).max(1)
}
