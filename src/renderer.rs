//! View renderer implementing [`NativeBackend`] to realize `WaterUI` views as GTK widgets.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use glib::object::ObjectExt;
use glib::value::ToValue;
use gtk4::Align;
use gtk4::Widget;
use gtk4::glib::Propagation;
use gtk4::prelude::*;
use nami::Signal;
use waterui::Url;
use waterui_accessibility::{
    AccessibilityAdjustable, AccessibilityChecked, AccessibilityChildren,
    AccessibilityCustomActions, AccessibilityGeometry, AccessibilityHidden, AccessibilityHint,
    AccessibilityIdentifier, AccessibilityLabel, AccessibilityLiveRegion, AccessibilityRole,
    AccessibilityState, AccessibilityStateSignal, AccessibilityValue,
};
use waterui_animation::Angle;
use waterui_animation::animation::FrameRateVote;
use waterui_backend_core::native_backend::{NativeBackend, Realize, report_unprovided};
use waterui_backend_core::{ChildView, NativeBackendFamily};
use waterui_controls::anchored_overlay::AnchoredOverlay;
use waterui_controls::badge::BadgeConfig;
use waterui_controls::button::ButtonConfig;
use waterui_controls::card::CardConfig;
use waterui_controls::disclosure::DisclosureConfig;
use waterui_controls::divider::Divider;
use waterui_controls::progress::ProgressConfig;
use waterui_controls::secure::{DynamicRange, DynamicRangeMetadata, Secure};
use waterui_controls::sheet::Sheet;
use waterui_controls::tooltip::Tooltip;
use waterui_core::backend::ErasedPayload;
use waterui_core::handler::{BoxedAction, ReportExtraction};
use waterui_core::layout::{LayoutPriority, Point, StretchAxis};
use waterui_core::metadata::MetadataKey;
use waterui_core::{
    AnyView, Binding, Dynamic, Environment, Metadata, NativeView, Retain, Str, View,
};
use waterui_graphics::Gradient;
use waterui_graphics::color::{Color, WorkingColor};
use waterui_interaction::cursor::{Cursor, CursorStyle};
use waterui_interaction::drag_drop::{
    DragPayload, Draggable, DropDestination, DropInfo, Files, PlatformRepresentation, TransferKind,
};
use waterui_interaction::event::{Event, HoverEvent, LifeCycle, LifeCycleHook, OnEvent, TaskHook};
use waterui_interaction::focus::Focused;
use waterui_interaction::gesture::{GestureObserver, PointerButton};
use waterui_interaction::interaction::{Hittable, Selected};
use waterui_interaction::key::{KeyHandling, KeyPress, OnKeyPress};
use waterui_layout::container::{FixedContainer, LazyContainer};
use waterui_layout::pager::PagerConfig;
use waterui_layout::report_size::ReportSize;
use waterui_layout::resizable_split::ResizableSplitConfig;
use waterui_layout::safe_area::IgnoreSafeArea;
use waterui_layout::scroll::ScrollView;
use waterui_layout::spacer::Spacer;
use waterui_shape::background::{GlassBackground, MaterialBackground, MaterialGroup};
use waterui_shape::border::Border;
use waterui_shape::filter::Opacity;
use waterui_shape::floating::Floating;
use waterui_shape::style::{Offset, Rotation, Scale, Shadow};
use waterui_shape::{ClipShape, Mask, ResolvedShape, ResolvedStrokedShape, ShapeKind};
use waterui_structural_transition::TransitionSpec;
use waterui_text::TextConfig;

use crate::browser_input;
use crate::components::extras::{WuiReportSize, attach_sheet};
use crate::components::graphics::clip_shape_widget::WuiClipShape;
use crate::components::graphics::shadow_widget::WuiShadow;
#[cfg(waterui_feature = "menu")]
use crate::components::menu::rebuild_menu_popover;
use crate::layout::proposal::{note_reported_axis, set_layout_priority, transparent_to_content};
#[cfg(waterui_feature = "menu")]
use crate::menu_shortcuts::arm_while_open;
use crate::util::{ScopedCss, store_watcher_guard, store_watcher_guards, subscribe_then_get};

pub(crate) const CSS_CLASS_DYNAMIC_RANGE_SDR: &str = "waterui-dynamic-range-sdr";
pub(crate) const CSS_CLASS_DYNAMIC_RANGE_HDR: &str = "waterui-dynamic-range-hdr";

const FOCUS_ANCHOR_DATA_KEY: &str = "waterui_focus_anchor";
const FOCUS_REQUEST_PENDING_DATA_KEY: &str = "waterui_focus_request_pending";
const FOCUS_MAP_HANDLER_INSTALLED_DATA_KEY: &str = "waterui_focus_map_handler_installed";
const RETAIN_DATA_KEY: &str = "waterui-retain-metadata";

const GTK_METADATA_CSS_PRIORITY: u32 = gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION;
const CSS_CLASS_BORDER: &str = "waterui-metadata-border";
const CSS_CLASS_SCALE: &str = "waterui-metadata-scale";
const CSS_CLASS_ROTATION: &str = "waterui-metadata-rotation";
const CSS_CLASS_OFFSET: &str = "waterui-metadata-offset";

const fn gtk_accessibility_role(role: &AccessibilityRole) -> gtk4::AccessibleRole {
    match role {
        AccessibilityRole::Button => gtk4::AccessibleRole::Button,
        AccessibilityRole::Link => gtk4::AccessibleRole::Link,
        AccessibilityRole::Image => gtk4::AccessibleRole::Img,
        AccessibilityRole::Text => gtk4::AccessibleRole::Label,
        AccessibilityRole::Header => gtk4::AccessibleRole::Heading,
        // GTK has no landmark role for a footer; `Section` is the closest
        // container role, which is also what a plain section maps to.
        AccessibilityRole::Footer | AccessibilityRole::Section => gtk4::AccessibleRole::Section,
        AccessibilityRole::Navigation => gtk4::AccessibleRole::Navigation,
        AccessibilityRole::Main => gtk4::AccessibleRole::Main,
        AccessibilityRole::Search => gtk4::AccessibleRole::Search,
        AccessibilityRole::Article => gtk4::AccessibleRole::Document,
        AccessibilityRole::List => gtk4::AccessibleRole::List,
        AccessibilityRole::ListItem => gtk4::AccessibleRole::ListItem,
        AccessibilityRole::Checkbox => gtk4::AccessibleRole::Checkbox,
        AccessibilityRole::RadioButton => gtk4::AccessibleRole::Radio,
        AccessibilityRole::Switch => gtk4::AccessibleRole::Switch,
        AccessibilityRole::Slider => gtk4::AccessibleRole::Slider,
        AccessibilityRole::ProgressBar => gtk4::AccessibleRole::ProgressBar,
        AccessibilityRole::Tab => gtk4::AccessibleRole::Tab,
        AccessibilityRole::TabList => gtk4::AccessibleRole::TabList,
        AccessibilityRole::TabPanel => gtk4::AccessibleRole::TabPanel,
        AccessibilityRole::Menu => gtk4::AccessibleRole::Menu,
        AccessibilityRole::MenuItem => gtk4::AccessibleRole::MenuItem,
        AccessibilityRole::MenuBar => gtk4::AccessibleRole::MenuBar,
        AccessibilityRole::MenuItemCheckbox => gtk4::AccessibleRole::MenuItemCheckbox,
        AccessibilityRole::MenuItemRadio => gtk4::AccessibleRole::MenuItemRadio,
        AccessibilityRole::Combobox => gtk4::AccessibleRole::ComboBox,
        AccessibilityRole::Option => gtk4::AccessibleRole::Option,
        AccessibilityRole::Group => gtk4::AccessibleRole::Group,
        _ => gtk4::AccessibleRole::Generic,
    }
}

fn apply_gtk_accessibility_state(widget: &Widget, state: &AccessibilityState) {
    widget.update_state(&[
        gtk4::accessible::State::Disabled(state.is_disabled()),
        gtk4::accessible::State::Selected(Some(state.is_selected())),
        gtk4::accessible::State::Expanded(state.expanded_state()),
        gtk4::accessible::State::Busy(state.is_busy()),
        gtk4::accessible::State::Hidden(state.is_hidden()),
    ]);
    match state.checked_state() {
        None => widget.reset_state(gtk4::AccessibleState::Checked),
        Some(checked) => {
            let tristate = match checked {
                AccessibilityChecked::False => gtk4::AccessibleTristate::False,
                AccessibilityChecked::True => gtk4::AccessibleTristate::True,
                AccessibilityChecked::Mixed => gtk4::AccessibleTristate::Mixed,
            };
            widget.update_state(&[gtk4::accessible::State::Checked(tristate)]);
        }
    }
}

#[derive(Debug)]
pub(crate) struct FocusAnchorMarker;

#[derive(Debug)]
struct PendingFocusRequest;

#[derive(Debug)]
struct FocusMapHandlerInstalled;

#[derive(Debug, Default)]
struct ReactiveAxisPair {
    x: Cell<Option<f32>>,
    y: Cell<Option<f32>>,
}

impl ReactiveAxisPair {
    fn update_x(&self, value: f32) {
        self.x.set(Some(value));
    }

    fn update_y(&self, value: f32) {
        self.y.set(Some(value));
    }

    fn values(&self) -> Option<(f32, f32)> {
        Some((self.x.get()?, self.y.get()?))
    }
}

pub(crate) fn mark_focus_anchor(widget: &impl IsA<Widget>) {
    // SAFETY: `FOCUS_ANCHOR_DATA_KEY` is private to this module and is only
    // ever paired with `FocusAnchorMarker`, so every read of the key downcasts
    // to the type stored here; widget data is only touched on the GTK main
    // thread.
    unsafe {
        widget
            .as_ref()
            .set_data(FOCUS_ANCHOR_DATA_KEY, FocusAnchorMarker);
    }
}

/// Whether `anchor` or one of its descendants holds keyboard focus.
fn anchor_holds_focus(anchor: &Widget) -> bool {
    anchor
        .state_flags()
        .contains(gtk4::StateFlags::FOCUS_WITHIN)
}

fn attach_focus_metadata(widget: Widget, binding: &Binding<bool>) -> Widget {
    let anchor = resolve_single_focus_anchor(&widget);

    anchor.connect_state_flags_changed({
        let binding = binding.clone();
        move |anchor, _| {
            let focused = anchor_holds_focus(anchor);
            if binding.snapshot() != focused {
                binding.set(focused);
            }
        }
    });

    let (focused, guard) = subscribe_then_get(binding, {
        let anchor = anchor.clone();
        move |ctx| {
            if ctx.into_value() {
                request_focus(&anchor);
            } else {
                clear_focus(&anchor);
            }
        }
    });
    if focused {
        request_focus(&anchor);
    }
    store_watcher_guard(&widget, guard);

    widget
}

fn resolve_single_focus_anchor(widget: &Widget) -> Widget {
    let mut anchors = Vec::new();
    collect_focus_anchors(widget, &mut anchors);
    assert!(
        anchors.len() == 1,
        "GTK Focused metadata requires exactly one TextField or SecureField anchor in its subtree, found {}",
        anchors.len()
    );
    anchors
        .pop()
        .expect("focus anchor count was asserted to be exactly one")
}

fn collect_focus_anchors(widget: &Widget, anchors: &mut Vec<Widget>) {
    // SAFETY: `FOCUS_ANCHOR_DATA_KEY` only ever stores `FocusAnchorMarker`
    // (see `mark_focus_anchor`), and the returned pointer is discarded after
    // the presence check, so no reference outlives this main-thread call.
    if unsafe { widget.data::<FocusAnchorMarker>(FOCUS_ANCHOR_DATA_KEY) }.is_some() {
        anchors.push(widget.clone());
    }

    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_focus_anchors(&current, anchors);
        child = current.next_sibling();
    }
}

fn request_focus(anchor: &Widget) {
    if anchor_holds_focus(anchor) {
        return;
    }

    if anchor.is_mapped() {
        assert!(
            anchor.grab_focus(),
            "GTK Focused metadata failed to focus its resolved TextField/SecureField anchor"
        );
        return;
    }

    // SAFETY: `FOCUS_REQUEST_PENDING_DATA_KEY` only ever stores
    // `PendingFocusRequest`, and the returned pointer is discarded after the
    // presence check, so no reference outlives this main-thread call.
    if unsafe { anchor.data::<PendingFocusRequest>(FOCUS_REQUEST_PENDING_DATA_KEY) }.is_some() {
        return;
    }

    // SAFETY: same key/type pairing as the check above; widget data is only
    // touched on the GTK main thread.
    unsafe { anchor.set_data(FOCUS_REQUEST_PENDING_DATA_KEY, PendingFocusRequest) };
    // SAFETY: `FOCUS_MAP_HANDLER_INSTALLED_DATA_KEY` only ever stores
    // `FocusMapHandlerInstalled`, and the returned pointer is discarded after
    // the presence check, so no reference outlives this main-thread call.
    if unsafe {
        anchor
            .data::<FocusMapHandlerInstalled>(FOCUS_MAP_HANDLER_INSTALLED_DATA_KEY)
            .is_none()
    } {
        // SAFETY: same key/type pairing as the check above; widget data is
        // only touched on the GTK main thread.
        unsafe {
            anchor.set_data(
                FOCUS_MAP_HANDLER_INSTALLED_DATA_KEY,
                FocusMapHandlerInstalled,
            );
        };
        anchor.connect_map(|widget| {
            // SAFETY: `FOCUS_REQUEST_PENDING_DATA_KEY` only ever stores
            // `PendingFocusRequest`; stealing transfers ownership of the
            // marker to this main-thread call, and no other reference to it
            // exists because presence checks discard their pointers.
            if unsafe { widget.steal_data::<PendingFocusRequest>(FOCUS_REQUEST_PENDING_DATA_KEY) }
                .is_none()
            {
                return;
            }

            assert!(
                widget.grab_focus(),
                "GTK Focused metadata failed to focus its resolved TextField/SecureField anchor when it was mapped"
            );
        });
    }
}

fn clear_focus(anchor: &Widget) {
    // SAFETY: `FOCUS_REQUEST_PENDING_DATA_KEY` only ever stores
    // `PendingFocusRequest`; stealing transfers ownership of the marker to
    // this main-thread call, and no other reference to it exists because
    // presence checks discard their pointers.
    let _ = unsafe { anchor.steal_data::<PendingFocusRequest>(FOCUS_REQUEST_PENDING_DATA_KEY) };

    if !anchor_holds_focus(anchor) {
        return;
    }

    let Some(root) = anchor.root() else {
        panic!("focused anchor lost its GTK root while still holding focus");
    };
    root.set_focus(None::<&Widget>);
}

fn wrap_for_metadata(child: &Widget) -> gtk4::Box {
    let wrapper = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    wrapper.set_halign(Align::Fill);
    wrapper.set_valign(Align::Fill);
    wrapper.append(child);
    transparent_to_content(wrapper.upcast_ref(), child);
    wrapper
}

fn attach_css_provider(widget: &impl IsA<gtk4::Widget>, class_name: &str) -> ScopedCss {
    ScopedCss::attach(widget, class_name, GTK_METADATA_CSS_PRIORITY)
}

fn cursor_style_to_gtk_name(style: CursorStyle) -> &'static str {
    match style {
        CursorStyle::Arrow => "default",
        CursorStyle::PointingHand => "pointer",
        CursorStyle::IBeam => "text",
        CursorStyle::Crosshair => "crosshair",
        CursorStyle::OpenHand => "grab",
        CursorStyle::ClosedHand => "grabbing",
        CursorStyle::NotAllowed => "not-allowed",
        CursorStyle::ResizeLeft => "w-resize",
        CursorStyle::ResizeRight => "e-resize",
        CursorStyle::ResizeUp => "n-resize",
        CursorStyle::ResizeDown => "s-resize",
        CursorStyle::ResizeLeftRight => "ew-resize",
        CursorStyle::ResizeUpDown => "ns-resize",
        CursorStyle::Move => "move",
        CursorStyle::Wait => "wait",
        CursorStyle::Copy => "copy",
        _ => panic!("unsupported CursorStyle variant on GTK backend"),
    }
}

fn apply_border_css(
    css: &ScopedCss,
    resolved: WorkingColor,
    width: f32,
    corner_radius: f32,
    edges: waterui_layout::EdgeSet,
) {
    let color = crate::util::resolved_color_to_css_rgba(resolved);
    let top = if edges.top { width } else { 0.0 };
    let left = if edges.leading { width } else { 0.0 };
    let bottom = if edges.bottom { width } else { 0.0 };
    let right = if edges.trailing { width } else { 0.0 };
    css.set_declarations(&format!(
        "border-style: solid; border-color: {color}; \
         border-top-width: {top:.2}px; border-left-width: {left:.2}px; \
         border-bottom-width: {bottom:.2}px; border-right-width: {right:.2}px; \
         border-radius: {corner_radius:.2}px;"
    ));
}

fn apply_scale_css(css: &ScopedCss, x: f32, y: f32, anchor: waterui_shape::style::Anchor) {
    let origin_x = anchor.x * 100.0;
    let origin_y = anchor.y * 100.0;
    css.set_declarations(&format!(
        "transform: scale({x:.5}, {y:.5}); transform-origin: {origin_x:.3}% {origin_y:.3}%;"
    ));
}

fn apply_rotation_css(css: &ScopedCss, angle_degrees: f32, anchor: waterui_shape::style::Anchor) {
    let origin_x = anchor.x * 100.0;
    let origin_y = anchor.y * 100.0;
    css.set_declarations(&format!(
        "transform: rotate({angle_degrees:.5}deg); transform-origin: {origin_x:.3}% {origin_y:.3}%;"
    ));
}

fn apply_offset_css(css: &ScopedCss, x: f32, y: f32) {
    css.set_declarations(&format!("transform: translate({x:.2}px, {y:.2}px);"));
}

/// MIME type an in-process drag puts on the wire.
const IN_PROCESS_DRAG_MIME: &str = "application/x-waterui-in-process";

thread_local! {
    static DRAG_PAYLOADS: RefCell<HashMap<gdk4::Drag, DragPayload>> =
        RefCell::new(HashMap::new());
}

fn register_drag_payload(drag: &gdk4::Drag, payload: DragPayload) {
    DRAG_PAYLOADS.with(|payloads| {
        payloads.borrow_mut().insert(drag.clone(), payload);
    });
}

fn unregister_drag_payload(drag: &gdk4::Drag) {
    DRAG_PAYLOADS.with(|payloads| {
        payloads.borrow_mut().remove(drag);
    });
}

fn local_drag_payload(drop: &gdk4::Drop) -> Option<DragPayload> {
    let drag = drop.drag()?;
    DRAG_PAYLOADS.with(|payloads| payloads.borrow().get(&drag).cloned())
}

fn drag_content_provider(payload: &DragPayload) -> gdk4::ContentProvider {
    match payload.platform_representation() {
        PlatformRepresentation::Text(text) => {
            gdk4::ContentProvider::for_value(&text.to_string().to_value())
        }
        PlatformRepresentation::Url(url) => {
            let text_provider = gdk4::ContentProvider::for_value(&url.to_string().to_value());
            let uri_list = format!("{url}\r\n");
            let uri_provider = gdk4::ContentProvider::for_bytes(
                "text/uri-list",
                &glib::Bytes::from(uri_list.as_bytes()),
            );
            gdk4::ContentProvider::new_union(&[text_provider, uri_provider])
        }
        PlatformRepresentation::Files(files) => {
            let mut uri_list = String::new();
            for url in files.urls() {
                uri_list.push_str(url.as_str());
                uri_list.push_str("\r\n");
            }
            gdk4::ContentProvider::for_bytes(
                "text/uri-list",
                &glib::Bytes::from(uri_list.as_bytes()),
            )
        }
        PlatformRepresentation::InProcess => {
            gdk4::ContentProvider::for_bytes(IN_PROCESS_DRAG_MIME, &glib::Bytes::from_static(&[]))
        }
    }
}

fn remote_drop_mime_matches(formats: &gdk4::ContentFormats, kind: TransferKind) -> bool {
    const TEXT_MIMES: &[&str] = &[
        "text/plain;charset=utf-8",
        "text/plain",
        "UTF8_STRING",
        "STRING",
        "TEXT",
        "COMPOUND_TEXT",
    ];
    match kind {
        TransferKind::Text => TEXT_MIMES
            .iter()
            .any(|mime| formats.contain_mime_type(mime)),
        TransferKind::Url => {
            formats.contain_mime_type("text/uri-list")
                || TEXT_MIMES
                    .iter()
                    .any(|mime| formats.contain_mime_type(mime))
        }
        TransferKind::Files => formats.contain_mime_type("text/uri-list"),
        TransferKind::InProcess(_) => false,
    }
}

fn drop_destination_accepts(drop: &gdk4::Drop, destination: &DropDestination) -> bool {
    local_drag_payload(drop).map_or_else(
        || remote_drop_mime_matches(&drop.formats(), destination.accepted_kind()),
        |payload| destination.accepts(&payload),
    )
}

fn drop_value_string(value: &glib::Value) -> Option<String> {
    if let Ok(text) = value.get::<String>() {
        return Some(text);
    }
    if let Ok(text) = value.get::<glib::GString>() {
        return Some(text.to_string());
    }
    None
}

fn drop_value_urls(value: &glib::Value) -> Option<Vec<Url>> {
    let files = value.get::<gdk4::FileList>().ok()?;
    Some(
        files
            .files()
            .iter()
            .filter_map(|file| file.uri().parse::<Url>().ok())
            .collect(),
    )
}

fn payload_from_drop_value(value: &glib::Value, kind: TransferKind) -> Option<DragPayload> {
    match kind {
        TransferKind::Text => {
            drop_value_string(value).map(|text| DragPayload::new(Str::from(text)))
        }
        TransferKind::Url => {
            let url = drop_value_urls(value)
                .and_then(|urls| urls.into_iter().next())
                .or_else(|| {
                    drop_value_string(value)
                        .and_then(|text| text.parse::<Url>().ok())
                        .filter(Url::is_absolute)
                })?;
            Some(DragPayload::new(url))
        }
        TransferKind::Files => {
            let urls = drop_value_urls(value).or_else(|| {
                drop_value_string(value).map(|text| {
                    text.lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty() && !line.starts_with('#'))
                        .filter_map(|line| line.parse::<Url>().ok())
                        .collect()
                })
            })?;
            let urls: Vec<Url> = urls
                .into_iter()
                .filter(|url| url.is_absolute() && url.scheme() == Some("file"))
                .collect();
            (!urls.is_empty()).then(|| DragPayload::new(Files::new(urls)))
        }
        TransferKind::InProcess(_) => None,
    }
}

fn call_boxed_action(action: &Rc<RefCell<BoxedAction<()>>>, env: &Environment) {
    if let Ok(mut handler) = action.try_borrow_mut() {
        (**handler)(env).report_extraction();
    }
}

const fn gesture_pointer_button(gtk_button: u32) -> Option<PointerButton> {
    match gtk_button {
        1 => Some(PointerButton::Primary),
        2 => Some(PointerButton::Middle),
        3 => Some(PointerButton::Secondary),
        4 => Some(PointerButton::Back),
        5 => Some(PointerButton::Forward),
        _ => None,
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "GTK widget geometry is integer pixels while WaterUI layout is f32"
)]
#[allow(
    clippy::too_many_lines,
    reason = "one cohesive widget-construction pass; splitting it would scatter GTK setup order"
)]
fn install_gesture_observer(
    widget: &Widget,
    gesture: waterui_interaction::gesture::Gesture,
    action: Rc<RefCell<BoxedAction<()>>>,
    env: Environment,
) {
    use waterui_interaction::gesture::{
        DragEvent, Gesture, GesturePhase, LongPressEvent, MagnificationEvent, RotationEvent,
        TapEvent,
    };

    match gesture {
        Gesture::Tap(tap) => {
            let click = gtk4::GestureClick::new();
            click.set_button(0);
            click.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let required_count = tap.count().get();
            let buttons = tap.get_buttons();
            let env_for_handler = env;
            let action_for_handler = action.clone();
            click.connect_pressed(move |gesture, n_press, x, y| {
                let Some(button) = gesture_pointer_button(gesture.current_button()) else {
                    gesture.set_state(gtk4::EventSequenceState::Denied);
                    return;
                };
                if !buttons.accepts(button) {
                    gesture.set_state(gtk4::EventSequenceState::Denied);
                    return;
                }
                if n_press as u32 >= required_count {
                    let tap_event =
                        TapEvent::new(Point::new(x as f32, y as f32), n_press as u32, button);
                    let mut local_env = env_for_handler.clone();
                    local_env.insert(tap_event);
                    call_boxed_action(&action_for_handler, &local_env);
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                }
            });
            widget.add_controller(click);
        }
        Gesture::LongPress(long_press) => {
            let press = gtk4::GestureLongPress::new();
            press.set_button(0);
            let duration = long_press
                .get_minimum_duration()
                .unwrap_or_else(|| Duration::from_millis(500));
            press.set_delay_factor(duration.as_secs_f64() / 0.5);
            press.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let env_for_handler = env;
            let action_for_handler = action.clone();
            let buttons = long_press.get_buttons();
            press.connect_pressed(move |gesture, x, y| {
                let Some(button) = gesture_pointer_button(gesture.current_button()) else {
                    gesture.set_state(gtk4::EventSequenceState::Denied);
                    return;
                };
                if !buttons.accepts(button) {
                    gesture.set_state(gtk4::EventSequenceState::Denied);
                    return;
                }
                let event = LongPressEvent::new(Point::new(x as f32, y as f32), duration, button);
                let mut local_env = env_for_handler.clone();
                local_env.insert(event);
                call_boxed_action(&action_for_handler, &local_env);
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            });
            widget.add_controller(press);
        }
        Gesture::Drag(drag) => {
            let drag_gesture = gtk4::GestureDrag::new();
            drag_gesture.set_button(0);
            drag_gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let min_distance = drag.min_distance();
            let buttons = drag.get_buttons();
            let drag_button = Rc::new(Cell::new(None));
            let drag_started = Rc::new(RefCell::new(false));
            {
                let env_for_handler = env.clone();
                let action_for_handler = action.clone();
                let drag_started = drag_started.clone();
                let drag_button = drag_button.clone();
                drag_gesture.connect_drag_begin(move |gesture, x, y| {
                    *drag_started.borrow_mut() = false;
                    let Some(button) = gesture_pointer_button(gesture.current_button()) else {
                        gesture.set_state(gtk4::EventSequenceState::Denied);
                        drag_button.set(None);
                        return;
                    };
                    if !buttons.accepts(button) {
                        gesture.set_state(gtk4::EventSequenceState::Denied);
                        drag_button.set(None);
                        return;
                    }
                    drag_button.set(Some(button));
                    let event = DragEvent::new(
                        GesturePhase::Started,
                        Point::new(x as f32, y as f32),
                        Point::new(0.0, 0.0),
                        Point::new(0.0, 0.0),
                        button,
                    );
                    let mut local_env = env_for_handler.clone();
                    local_env.insert(event);
                    call_boxed_action(&action_for_handler, &local_env);
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                });
            }
            {
                let env_for_handler = env.clone();
                let action_for_handler = action.clone();
                let drag_started = drag_started.clone();
                let drag_button = drag_button.clone();
                drag_gesture.connect_drag_update(move |gesture, offset_x, offset_y| {
                    let Some(button) = drag_button.get() else {
                        return;
                    };
                    let distance = offset_x.hypot(offset_y) as f32;
                    if distance < min_distance && !*drag_started.borrow() {
                        return;
                    }
                    *drag_started.borrow_mut() = true;
                    let start = gesture.start_point().unwrap_or((0.0, 0.0));
                    let event = DragEvent::new(
                        GesturePhase::Updated,
                        Point::new((start.0 + offset_x) as f32, (start.1 + offset_y) as f32),
                        Point::new(offset_x as f32, offset_y as f32),
                        Point::new(0.0, 0.0),
                        button,
                    );
                    let mut local_env = env_for_handler.clone();
                    local_env.insert(event);
                    call_boxed_action(&action_for_handler, &local_env);
                });
            }
            {
                let env_for_handler = env;
                let action_for_handler = action.clone();
                drag_gesture.connect_drag_end(move |gesture, offset_x, offset_y| {
                    let Some(button) = drag_button.get() else {
                        return;
                    };
                    if !*drag_started.borrow() {
                        return;
                    }
                    let start = gesture.start_point().unwrap_or((0.0, 0.0));
                    let event = DragEvent::new(
                        GesturePhase::Ended,
                        Point::new((start.0 + offset_x) as f32, (start.1 + offset_y) as f32),
                        Point::new(offset_x as f32, offset_y as f32),
                        Point::new(0.0, 0.0),
                        button,
                    );
                    let mut local_env = env_for_handler.clone();
                    local_env.insert(event);
                    call_boxed_action(&action_for_handler, &local_env);
                });
            }
            widget.add_controller(drag_gesture);
        }
        Gesture::Magnification(_) => {
            let zoom = gtk4::GestureZoom::new();
            let env_for_handler = env;
            let action_for_handler = action.clone();
            zoom.connect_scale_changed(move |gesture, scale| {
                let center = gesture.bounding_box().map_or_else(
                    || Point::new(0.0, 0.0),
                    |bbox| Point::new(bbox.x() as f32, bbox.y() as f32),
                );
                let event =
                    MagnificationEvent::new(GesturePhase::Updated, center, scale as f32, 0.0);
                let mut local_env = env_for_handler.clone();
                local_env.insert(event);
                call_boxed_action(&action_for_handler, &local_env);
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            });
            widget.add_controller(zoom);
        }
        Gesture::Rotation(_) => {
            let rotate = gtk4::GestureRotate::new();
            let env_for_handler = env;
            let action_for_handler = action.clone();
            rotate.connect_angle_changed(move |gesture, angle, _delta| {
                let center = gesture.bounding_box().map_or_else(
                    || Point::new(0.0, 0.0),
                    |bbox| Point::new(bbox.x() as f32, bbox.y() as f32),
                );
                let event = RotationEvent::new(
                    GesturePhase::Updated,
                    center,
                    Angle::radians(angle as f32),
                    0.0,
                );
                let mut local_env = env_for_handler.clone();
                local_env.insert(event);
                call_boxed_action(&action_for_handler, &local_env);
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            });
            widget.add_controller(rotate);
        }
        Gesture::Then(then) => {
            let armed = Rc::new(RefCell::new(false));
            let first_action: Rc<RefCell<BoxedAction<()>>> = Rc::new(RefCell::new(Box::new({
                let armed = armed.clone();
                move |_env: &Environment| {
                    *armed.borrow_mut() = true;
                    Ok(())
                }
            })));
            let second_action: Rc<RefCell<BoxedAction<()>>> = Rc::new(RefCell::new(Box::new({
                let chained_action = action.clone();
                move |env: &Environment| {
                    if !*armed.borrow() {
                        return Ok(());
                    }
                    *armed.borrow_mut() = false;
                    call_boxed_action(&chained_action, env);
                    Ok(())
                }
            })));
            install_gesture_observer(widget, then.first().clone(), first_action, env.clone());
            install_gesture_observer(widget, then.then().clone(), second_action, env);
        }
        Gesture::Simultaneous(simultaneous) => {
            install_gesture_observer(
                widget,
                simultaneous.first().clone(),
                action.clone(),
                env.clone(),
            );
            install_gesture_observer(widget, simultaneous.second().clone(), action, env);
        }
        Gesture::Exclusive(exclusive) => {
            let consumed = Rc::new(RefCell::new(false));
            let first_action: Rc<RefCell<BoxedAction<()>>> = Rc::new(RefCell::new(Box::new({
                let consumed = consumed.clone();
                let shared_action = action.clone();
                move |env: &Environment| {
                    *consumed.borrow_mut() = true;
                    call_boxed_action(&shared_action, env);
                    let consumed = consumed.clone();
                    glib::idle_add_local_once(move || {
                        *consumed.borrow_mut() = false;
                    });
                    Ok(())
                }
            })));
            let second_action: Rc<RefCell<BoxedAction<()>>> = Rc::new(RefCell::new(Box::new({
                let shared_action = action.clone();
                move |env: &Environment| {
                    if *consumed.borrow() {
                        return Ok(());
                    }
                    call_boxed_action(&shared_action, env);
                    let consumed = consumed.clone();
                    glib::idle_add_local_once(move || {
                        *consumed.borrow_mut() = false;
                    });
                    Ok(())
                }
            })));
            install_gesture_observer(widget, exclusive.first().clone(), first_action, env.clone());
            install_gesture_observer(widget, exclusive.second().clone(), second_action, env);
        }
        _ => panic!("unsupported Gesture variant on GTK backend"),
    }
}

/// Offscreen renderer placeholder for `waterui-gtk`.
#[cfg(waterui_feature = "capture")]
#[derive(Debug, Default, Clone, Copy)]
pub struct GtkOffscreenRenderer;

#[cfg(waterui_feature = "capture")]
impl waterui::ViewRenderer for GtkOffscreenRenderer {
    fn render_to_rgba<V: View>(
        &self,
        _view: V,
        _env: &Environment,
        _request: waterui::RenderRequest,
    ) -> impl core::future::Future<Output = Result<waterui::RenderResult, waterui::RenderError>>
    {
        core::future::ready(Err(waterui::RenderError::Host(String::from(
            "offscreen capture is not yet implemented for waterui-gtk",
        ))))
    }
}

/// GTK renderer that realizes `WaterUI` views as GTK4 widgets through [`NativeBackend`].
#[derive(Debug, Clone)]
pub struct GtkRenderer {
    /// Stretch axis of the leaf view currently being resolved, as observed by
    /// the first non-transparent handler on the realization chain. Containers
    /// probe it through [`render_child_with_axis`](Self::render_child_with_axis)
    /// and [`render_any_with_axis`](Self::render_any_with_axis); transparent
    /// metadata wrappers let their content's leaf answer instead.
    leaf_axis: Rc<Cell<Option<StretchAxis>>>,
}

impl GtkRenderer {
    /// Creates a new GTK renderer.
    #[must_use]
    pub fn new() -> Self {
        Self {
            leaf_axis: Rc::new(Cell::new(None)),
        }
    }

    /// Renders a view to a GTK widget.
    pub fn render<V: View>(&mut self, view: V, env: &Environment) -> Widget {
        Realize::child(self, view, env, ())
    }

    /// Renders an `AnyView` to a GTK widget.
    pub fn render_any(&mut self, view: AnyView, env: &Environment) -> Widget {
        Realize::child(self, view, env, ())
    }

    /// Renders `view` and reports the resolved leaf's [`StretchAxis`].
    pub fn render_any_with_axis(
        &mut self,
        view: AnyView,
        env: &Environment,
    ) -> (Widget, StretchAxis) {
        let prev = self.leaf_axis.replace(None);
        let widget = self.render_any(view, env);
        let axis = self.leaf_axis.replace(prev).unwrap_or(StretchAxis::None);
        note_reported_axis(&widget, axis);
        (widget, axis)
    }

    /// Realizes a child slot to a GTK widget.
    pub(crate) fn render_child<C: ChildView<Self>>(
        &mut self,
        child: C,
        env: &Environment,
    ) -> Widget {
        child.realize(self, env, ())
    }

    /// Realizes a child slot and reports the resolved leaf's [`StretchAxis`].
    pub(crate) fn render_child_with_axis<C: ChildView<Self>>(
        &mut self,
        child: C,
        env: &Environment,
    ) -> (Widget, StretchAxis) {
        let prev = self.leaf_axis.replace(None);
        let widget = child.realize(self, env, ());
        let axis = self.leaf_axis.replace(prev).unwrap_or(StretchAxis::None);
        note_reported_axis(&widget, axis);
        (widget, axis)
    }

    fn record_leaf_axis(&self, axis: StretchAxis) {
        if self.leaf_axis.get().is_none() {
            self.leaf_axis.set(Some(axis));
        }
    }
}

impl Default for GtkRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeBackendFamily for GtkRenderer {
    type Output = Widget;
    type Ctx = ();
    type Backend<'a> = Self;

    fn reborrow<'r>(backend: &'r mut Self::Backend<'_>) -> Self::Backend<'r> {
        backend.clone()
    }
}

impl NativeBackend for GtkRenderer {
    type Output = Widget;
    type Ctx = ();
    type Family = Self;

    #[cfg(all(waterui_feature = "webview", feature = "webview-system"))]
    type WebViewController = crate::webview::GtkWebViewController;

    #[cfg(all(waterui_feature = "webview", not(feature = "webview-system")))]
    type WebViewController = waterui_backend_core::webview::UnavailableWebViewController;

    #[cfg(waterui_feature = "capture")]
    type Offscreen = GtkOffscreenRenderer;

    fn with_family<R>(&mut self, f: impl for<'a> FnOnce(&mut Self::Backend<'a>) -> R) -> R {
        f(self)
    }

    #[cfg(all(waterui_feature = "webview", feature = "webview-system"))]
    fn web_view_controller(&self) -> Self::WebViewController {
        crate::webview::GtkWebViewController
    }

    #[cfg(all(waterui_feature = "webview", not(feature = "webview-system")))]
    fn web_view_controller(&self) -> Self::WebViewController {
        waterui_backend_core::webview::UnavailableWebViewController
    }

    #[cfg(waterui_feature = "capture")]
    fn offscreen(&self, _env: &Environment) -> Self::Offscreen {
        GtkOffscreenRenderer
    }

    // ---- Natives ----

    fn empty(&mut self, (): (), _env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(StretchAxis::None);
        let empty = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        empty.set_visible(false);
        empty.upcast()
    }

    fn text(&mut self, native: TextConfig, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::text::render_text(&native, env, self)
    }

    #[cfg(waterui_feature = "highlight")]
    fn code(
        &mut self,
        native: waterui_text::code::CodeConfig,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_code(&native, env, self)
    }

    fn label(&mut self, native: Str, _env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(StretchAxis::None);
        gtk4::Label::new(Some(native.as_str())).upcast()
    }

    fn color(&mut self, native: Color, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::color::render_color(&native, env, self)
    }

    fn spacer(&mut self, native: Spacer, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::spacer::render_spacer(&native, env, self)
    }

    fn divider(&mut self, native: Divider, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::divider::render_divider(native, env, self)
    }

    fn shape(&mut self, native: ResolvedShape, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::shape::render_shape(&native, env, self)
    }

    fn stroked_shape(&mut self, native: ResolvedStrokedShape, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::shape::render_stroked_shape(&native, env, self)
    }

    fn gradient(&mut self, native: Gradient, env: &Environment, (): ()) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::gradient::render_gradient(&native, env, self)
    }

    #[cfg(any(waterui_feature = "gpu", waterui_feature = "cpu"))]
    fn shader_paint(
        &mut self,
        native: waterui_graphics::ShaderPaintView,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        #[cfg(waterui_feature = "gpu")]
        {
            let _ = env;
            crate::components::gpu_surface::render_gpu(
                waterui_graphics::backend::GpuContentLeaf::from(native.into_gpu_view()),
            )
        }
        #[cfg(not(waterui_feature = "gpu"))]
        {
            drop(native);
            report_unprovided(
                "waterui-gtk without gpu feature",
                "waterui_graphics::ShaderPaintView",
            );
            self.empty((), env, ())
        }
    }

    #[cfg(waterui_feature = "canvas")]
    fn canvas(
        &mut self,
        native: waterui_graphics::backend::CanvasView,
        _env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::gpu_surface::render_canvas(native)
    }

    #[cfg(waterui_feature = "gpu")]
    fn gpu(
        &mut self,
        native: waterui_graphics::backend::GpuContentLeaf,
        _env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::gpu_surface::render_gpu(native)
    }

    #[cfg(waterui_feature = "gpu")]
    fn external_frame(
        &mut self,
        native: waterui_graphics::gpu::external::ExternalFrameView,
        _env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::gpu_surface::render_external_frame(native)
    }

    #[cfg(waterui_feature = "video")]
    fn video(
        &mut self,
        native: waterui_backend_core::video::video::NativeVideoConfig,
        env: &Environment,
        (): (),
    ) -> Widget {
        drop(native);
        report_unprovided("waterui-gtk", "waterui_video::video::NativeVideoConfig");
        self.empty((), env, ())
    }

    #[cfg(waterui_feature = "video")]
    fn video_player(
        &mut self,
        native: waterui_backend_core::video::video::NativeVideoPlayerConfig,
        env: &Environment,
        (): (),
    ) -> Widget {
        drop(native);
        report_unprovided(
            "waterui-gtk",
            "waterui_video::video::NativeVideoPlayerConfig",
        );
        self.empty((), env, ())
    }

    #[cfg(waterui_feature = "camera")]
    fn camera_preview(
        &mut self,
        native: waterui_backend_core::media::camera::CameraPreviewConfig,
        env: &Environment,
        (): (),
    ) -> Widget {
        drop(native);
        report_unprovided("waterui-gtk", "waterui_media::camera::CameraPreviewConfig");
        self.empty((), env, ())
    }

    #[cfg(waterui_feature = "webview")]
    fn web_view(
        &mut self,
        native: waterui_backend_core::webview::WebViewOpen,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        #[cfg(feature = "webview-system")]
        {
            crate::components::webview::render_webview(native, env, self)
        }
        #[cfg(not(feature = "webview-system"))]
        {
            drop(native);
            report_unprovided(
                "waterui-gtk without its `webview-system` feature",
                "waterui_webview::WebViewOpen",
            );
            self.empty((), env, ())
        }
    }

    #[cfg(waterui_feature = "map")]
    fn map(
        &mut self,
        native: waterui_backend_core::map::MapConfig,
        env: &Environment,
        (): (),
    ) -> Widget {
        drop(native);
        report_unprovided("waterui-gtk", "waterui_map::MapConfig");
        self.empty((), env, ())
    }

    // ---- Parents ----

    #[cfg(waterui_feature = "avatar")]
    fn avatar<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::avatar::AvatarConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_avatar(native, env, self)
    }

    fn button<C: ChildView<Self>>(
        &mut self,
        native: ButtonConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::button::render_button(native, env, self)
    }

    #[cfg(waterui_feature = "link")]
    fn link<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::link::LinkConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_link(native, env, self)
    }

    fn badge<C: ChildView<Self>>(
        &mut self,
        native: BadgeConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::badge::render_badge(native, env, self)
    }

    fn card<C: ChildView<Self>>(
        &mut self,
        native: CardConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_card(native, env, self)
    }

    fn disclosure<C: ChildView<Self>>(
        &mut self,
        native: DisclosureConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_disclosure(native, env, self)
    }

    fn progress<C: ChildView<Self>>(
        &mut self,
        native: ProgressConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::progress::render_progress(native, env, self)
    }

    #[cfg(waterui_feature = "toggle")]
    fn toggle<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::toggle::ToggleConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::toggle::render_toggle(native, env, self)
    }

    #[cfg(waterui_feature = "slider")]
    fn slider<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::slider::SliderConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::slider::render_slider(native, env, self)
    }

    #[cfg(waterui_feature = "stepper")]
    fn stepper<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::stepper::StepperConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::stepper::render_stepper(native, env, self)
    }

    #[cfg(waterui_feature = "text-field")]
    fn text_field<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::text_field::TextFieldConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::text_field::render_text_field(&native, env, self)
    }

    #[cfg(waterui_feature = "secure-field")]
    fn secure_field<C: ChildView<Self>>(
        &mut self,
        native: waterui_form::secure::SecureFieldConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::secure_field::render_secure_field(&native, env, self)
    }

    #[cfg(waterui_feature = "picker")]
    fn picker<C: ChildView<Self>>(
        &mut self,
        native: waterui_form::picker::PickerConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::picker::render_picker(&native, env, self)
    }

    #[cfg(waterui_feature = "color-picker")]
    fn color_picker<C: ChildView<Self>>(
        &mut self,
        native: waterui_form::picker::color::ColorPickerConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::color_picker::render_color_picker(&native, env, self)
    }

    #[cfg(waterui_feature = "date-picker")]
    fn date_picker<C: ChildView<Self>>(
        &mut self,
        native: waterui_form::picker::date::DatePickerConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::date_picker::render_date_picker(&native, env, self)
    }

    #[cfg(waterui_feature = "multi-date-picker")]
    fn multi_date_picker<C: ChildView<Self>>(
        &mut self,
        native: waterui_form::picker::multi_date::MultiDatePickerConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::multi_date_picker::render_multi_date_picker(&native, env, self)
    }

    #[cfg(waterui_feature = "calendar")]
    fn calendar<C: ChildView<Self>>(
        &mut self,
        native: waterui_form::calendar::CalendarConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_calendar(&native, env, self)
    }

    #[cfg(waterui_feature = "menu")]
    fn menu<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::menu::ResolvedMenu<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::menu::render_menu(&native, env, self)
    }

    fn scroll<C: ChildView<Self>>(
        &mut self,
        native: ScrollView<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::scroll_view::render_scroll_view(native, env, self)
    }

    fn pager<C: ChildView<Self>>(
        &mut self,
        native: PagerConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_pager(native, env, self)
    }

    fn resizable_split<C: ChildView<Self>>(
        &mut self,
        native: ResizableSplitConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_resizable_split(native, env, self)
    }

    fn fixed_container<C: ChildView<Self>>(
        &mut self,
        native: FixedContainer<Vec<C>>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::container::render_fixed_container(native, env, self)
    }

    fn dynamic<C: ChildView<Self>>(
        &mut self,
        native: Dynamic<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::dynamic::render_dynamic(native, env, self)
    }

    fn lazy_container<C: ChildView<Self>>(
        &mut self,
        native: LazyContainer<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::lazy_container::render_lazy_container(native, env, self)
    }

    #[cfg(waterui_feature = "effects")]
    fn filtered<C: ChildView<Self>>(
        &mut self,
        native: waterui_graphics::backend::FilteredView<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::graphics::applied_filter::render_filtered(native, env, self)
    }

    #[cfg(waterui_feature = "list")]
    fn list<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::list::ListConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::list::render_list(&native, env, self)
    }

    #[cfg(waterui_feature = "list")]
    fn list_row<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::list::ListRowConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_list_row(native, env, self)
    }

    #[cfg(waterui_feature = "table")]
    fn table<C: ChildView<Self>>(
        &mut self,
        native: waterui_controls::table::TableConfig<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::extras::render_table(native, env, self)
    }

    #[cfg(waterui_feature = "navigation")]
    fn navigation_view<C: ChildView<Self>>(
        &mut self,
        native: waterui_navigation::ResolvedNavigationView<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::navigation::render_navigation_view(native, env, self)
    }

    #[cfg(waterui_feature = "navigation")]
    fn navigation_split<C: ChildView<Self>>(
        &mut self,
        native: waterui_navigation::split::NavigationSplitLayout<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::navigation::render_navigation_split(native, env, self)
    }

    #[cfg(waterui_feature = "navigation")]
    fn navigation_stack<C: ChildView<Self>>(
        &mut self,
        native: waterui_navigation::NavigationStackLayout<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::navigation::render_navigation_stack(native, env, self)
    }

    #[cfg(waterui_feature = "navigation")]
    fn tabs<C: ChildView<Self>>(
        &mut self,
        native: waterui_navigation::tab::TabsLayout<C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        self.record_leaf_axis(NativeView::stretch_axis(&native));
        crate::components::tabs::render_tabs(native, env, self)
    }

    // ---- Metadata ----

    fn environment<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Environment, C>,
        _env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, &metadata.value, ())
    }

    fn retain<C: ChildView<Self>>(
        &mut self,
        mut metadata: Metadata<Retain, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.value.resolve(env);
        let widget = metadata.content.realize(self, env, ());
        // SAFETY: `RETAIN_DATA_KEY` is written here only and never read back;
        // the value is stored purely so widget destruction drops it, and widget
        // data lives on the GTK main thread.
        unsafe { widget.set_data(RETAIN_DATA_KEY, metadata.value) };
        widget
    }

    fn layout_priority<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<LayoutPriority, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        set_layout_priority(&widget, metadata.value.get());
        widget
    }

    fn report_size<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<ReportSize, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        WuiReportSize::new(metadata.value, &content).upcast()
    }

    fn frame_rate<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<FrameRateVote, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn lifecycle_hook<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<LifeCycleHook, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        match metadata.value.lifecycle() {
            LifeCycle::Appear => {
                let mut hook = Some(metadata.value);
                let env = env.clone();
                glib::idle_add_local_once(move || {
                    if let Some(hook) = hook.take() {
                        hook.handle(&env);
                    }
                });
            }
            LifeCycle::Disappear => {
                let hook = Rc::new(RefCell::new(Some(metadata.value)));
                let env = env.clone();
                widget.connect_unrealize(move |_| {
                    if let Some(hook) = hook.borrow_mut().take() {
                        hook.handle(&env);
                    }
                });
            }
            _ => panic!("unsupported LifeCycle variant on GTK backend"),
        }
        widget
    }

    fn task_hook<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<TaskHook, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        if let Some(future) = metadata.value.build_future(env) {
            let handle = Rc::new(RefCell::new(Some(
                glib::MainContext::default().spawn_local(future),
            )));
            widget.connect_unrealize(move |_| {
                if let Some(join) = handle.borrow_mut().take() {
                    join.abort();
                }
            });
        }
        widget
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "GTK pointer coordinates are f64 while WaterUI Point is f32"
    )]
    fn on_event<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<OnEvent, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_can_target(true);
        let expected = metadata.value.event();
        let handler = Rc::new(RefCell::new(metadata.value));
        let env = env.clone();
        let motion = gtk4::EventControllerMotion::new();
        match expected {
            Event::HoverEnter => {
                motion.connect_enter(move |_, _, _| {
                    if let Ok(mut on_event) = handler.try_borrow_mut() {
                        on_event.handle(&env);
                    }
                });
            }
            Event::HoverMove => {
                motion.connect_motion(move |_, x, y| {
                    if let Ok(mut on_event) = handler.try_borrow_mut() {
                        let hover_env =
                            env.extending(HoverEvent::new(Point::new(x as f32, y as f32)));
                        on_event.handle(&hover_env);
                    }
                });
            }
            Event::HoverExit => {
                motion.connect_leave(move |_| {
                    if let Ok(mut on_event) = handler.try_borrow_mut() {
                        on_event.handle(&env);
                    }
                });
            }
            _ => panic!("unsupported OnEvent variant on GTK backend"),
        }
        widget.add_controller(motion);
        widget
    }

    fn on_key_press<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<OnKeyPress, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let handler = Rc::new(RefCell::new(metadata.value));
        let env = env.clone();
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Bubble);
        keys.connect_key_pressed(move |_, keyval, keycode, state| {
            let press = KeyPress::new(
                browser_input::surface_key(keyval),
                browser_input::surface_code(keycode),
                browser_input::surface_modifiers(state),
                false,
            );
            if let Ok(mut handler) = handler.try_borrow_mut()
                && handler.handle(&env.extending(press)) == KeyHandling::Handled
            {
                return Propagation::Stop;
            }
            Propagation::Proceed
        });
        widget.add_controller(keys);
        widget
    }

    fn gesture_observer<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<GestureObserver, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_can_target(true);
        let (gesture, action) = metadata.value.into_parts();
        install_gesture_observer(&widget, gesture, Rc::new(RefCell::new(action)), env.clone());
        widget
    }

    fn selected<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Selected, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let (initial, guard) = subscribe_then_get(&metadata.value.0, {
            let widget = widget.clone();
            move |ctx| {
                let selected = ctx.into_value();
                let widget = widget.clone();
                glib::idle_add_local_once(move || {
                    widget.update_state(&[gtk4::accessible::State::Selected(Some(selected))]);
                    if selected {
                        widget.add_css_class("selected");
                    } else {
                        widget.remove_css_class("selected");
                    }
                });
            }
        });
        widget.update_state(&[gtk4::accessible::State::Selected(Some(initial))]);
        if initial {
            widget.add_css_class("selected");
        } else {
            widget.remove_css_class("selected");
        }
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn accessibility_adjustable<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityAdjustable, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn accessibility_children<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityChildren, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let child = metadata.content.realize(self, env, ());
        if !metadata.value.excludes_descendants() {
            return child;
        }
        child.set_accessible_role(gtk4::AccessibleRole::Group);
        let mut descendant = child.first_child();
        while let Some(widget) = descendant {
            widget.update_state(&[gtk4::accessible::State::Hidden(true)]);
            descendant = widget.next_sibling();
        }
        child
    }

    fn accessibility_custom_actions<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityCustomActions, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn accessibility_geometry<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityGeometry, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn accessibility_hidden<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityHidden, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.update_state(&[gtk4::accessible::State::Hidden(metadata.value.is_hidden())]);
        widget
    }

    fn accessibility_hint<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityHint, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let signal = metadata.value.resolve(env);
        let weak = widget.downgrade();
        let (initial, guard) = subscribe_then_get(&signal, move |ctx| {
            if let Some(widget) = weak.upgrade() {
                let hint = ctx.into_value();
                widget.update_property(&[gtk4::accessible::Property::Description(hint.as_str())]);
            }
        });
        widget.update_property(&[gtk4::accessible::Property::Description(initial.as_str())]);
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn accessibility_identifier<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityIdentifier, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_widget_name(metadata.value.as_str().as_str());
        widget
    }

    fn accessibility_label<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityLabel, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let signal = metadata.value.resolve(env);
        let weak = widget.downgrade();
        let (initial, guard) = subscribe_then_get(&signal, move |ctx| {
            if let Some(widget) = weak.upgrade() {
                let label = ctx.into_value();
                widget.update_property(&[gtk4::accessible::Property::Label(label.as_str())]);
            }
        });
        widget.update_property(&[gtk4::accessible::Property::Label(initial.as_str())]);
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn accessibility_live_region<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityLiveRegion, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn accessibility_role<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityRole, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_accessible_role(gtk_accessibility_role(&metadata.value));
        widget
    }

    fn accessibility_state<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityState, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        apply_gtk_accessibility_state(&widget, &metadata.value);
        widget
    }

    fn accessibility_state_signal<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityStateSignal, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let weak = widget.downgrade();
        let (initial, guard) = subscribe_then_get(metadata.value.state(), move |ctx| {
            if let Some(widget) = weak.upgrade() {
                apply_gtk_accessibility_state(&widget, &ctx.into_value());
            }
        });
        apply_gtk_accessibility_state(&widget, &initial);
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn accessibility_value<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AccessibilityValue, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let signal = metadata.value.resolve(env);
        let weak = widget.downgrade();
        let (initial, guard) = subscribe_then_get(&signal, move |ctx| {
            if let Some(widget) = weak.upgrade() {
                let value = ctx.into_value();
                widget.update_property(&[gtk4::accessible::Property::Description(value.as_str())]);
            }
        });
        widget.update_property(&[gtk4::accessible::Property::Description(initial.as_str())]);
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn transition<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<TransitionSpec, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn opacity<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Opacity, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let (initial, guard) = subscribe_then_get(metadata.value.value(), {
            let widget = widget.clone();
            move |ctx| {
                let alpha = ctx.into_value();
                let widget = widget.clone();
                glib::idle_add_local_once(move || {
                    widget.set_opacity(f64::from(alpha));
                });
            }
        });
        widget.set_opacity(f64::from(initial));
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn scale<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Scale, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        let wrapper = wrap_for_metadata(&content);
        let scoped_css = attach_css_provider(&wrapper, CSS_CLASS_SCALE);
        let scale = metadata.value;
        let anchor = scale.anchor();
        let values = Rc::new(ReactiveAxisPair::default());
        let (initial_x, x_guard) = subscribe_then_get(scale.x(), {
            let scoped_css = scoped_css.clone();
            let values = values.clone();
            move |ctx| {
                values.update_x(ctx.into_value());
                if let Some((x, y)) = values.values() {
                    let scoped_css = scoped_css.clone();
                    glib::idle_add_local_once(move || {
                        apply_scale_css(&scoped_css, x, y, anchor);
                    });
                }
            }
        });
        values.update_x(initial_x);
        let (initial_y, y_guard) = subscribe_then_get(scale.y(), {
            let scoped_css = scoped_css.clone();
            let values = values.clone();
            move |ctx| {
                values.update_y(ctx.into_value());
                if let Some((x, y)) = values.values() {
                    let scoped_css = scoped_css.clone();
                    glib::idle_add_local_once(move || {
                        apply_scale_css(&scoped_css, x, y, anchor);
                    });
                }
            }
        });
        values.update_y(initial_y);
        let (x, y) = values
            .values()
            .expect("GTK scale signals must be initialized after subscription");
        apply_scale_css(&scoped_css, x, y, anchor);
        store_watcher_guards(&wrapper, vec![Box::new(x_guard), Box::new(y_guard)]);
        wrapper.upcast()
    }

    fn rotation<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Rotation, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        let wrapper = wrap_for_metadata(&content);
        let scoped_css = attach_css_provider(&wrapper, CSS_CLASS_ROTATION);
        let rotation = metadata.value;
        let anchor = rotation.anchor();
        let (initial, guard) = subscribe_then_get(rotation.angle(), {
            let scoped_css = scoped_css.clone();
            move |ctx| {
                let degrees = ctx.into_value().to_degrees();
                let scoped_css = scoped_css.clone();
                glib::idle_add_local_once(move || {
                    apply_rotation_css(&scoped_css, degrees, anchor);
                });
            }
        });
        apply_rotation_css(&scoped_css, initial.to_degrees(), anchor);
        store_watcher_guard(&wrapper, Box::new(guard));
        wrapper.upcast()
    }

    fn offset<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Offset, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        let wrapper = wrap_for_metadata(&content);
        let scoped_css = attach_css_provider(&wrapper, CSS_CLASS_OFFSET);
        let offset = metadata.value;
        let values = Rc::new(ReactiveAxisPair::default());
        let (initial_x, x_guard) = subscribe_then_get(offset.x(), {
            let scoped_css = scoped_css.clone();
            let values = values.clone();
            move |ctx| {
                values.update_x(ctx.into_value());
                if let Some((x, y)) = values.values() {
                    let scoped_css = scoped_css.clone();
                    glib::idle_add_local_once(move || {
                        apply_offset_css(&scoped_css, x, y);
                    });
                }
            }
        });
        values.update_x(initial_x);
        let (initial_y, y_guard) = subscribe_then_get(offset.y(), {
            let scoped_css = scoped_css.clone();
            let values = values.clone();
            move |ctx| {
                values.update_y(ctx.into_value());
                if let Some((x, y)) = values.values() {
                    let scoped_css = scoped_css.clone();
                    glib::idle_add_local_once(move || {
                        apply_offset_css(&scoped_css, x, y);
                    });
                }
            }
        });
        values.update_y(initial_y);
        let (x, y) = values
            .values()
            .expect("GTK offset signals must be initialized after subscription");
        apply_offset_css(&scoped_css, x, y);
        store_watcher_guards(&wrapper, vec![Box::new(x_guard), Box::new(y_guard)]);
        wrapper.upcast()
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "GDK RGBA components are f32 while resolved colors are f64"
    )]
    fn shadow<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Shadow, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        let shadow = metadata.value;
        let to_rgba = |resolved| {
            let (r, g, b, a) = crate::util::resolved_color_to_srgba_f64(resolved);
            gdk4::RGBA::new(r as f32, g as f32, b as f32, a as f32)
        };
        let color_signal = shadow.get_color().resolve(env);
        let weak: Rc<RefCell<Option<glib::WeakRef<WuiShadow>>>> = Rc::new(RefCell::new(None));
        let (initial_color, color_guard) = subscribe_then_get(&color_signal, {
            let weak = Rc::clone(&weak);
            move |ctx| {
                let resolved = ctx.into_value();
                let weak = Rc::clone(&weak);
                glib::idle_add_local_once(move || {
                    if let Some(shadow) = weak.borrow().as_ref().and_then(glib::WeakRef::upgrade) {
                        shadow.set_color(to_rgba(resolved));
                    }
                });
            }
        });
        let offsets = Rc::new(ReactiveAxisPair::default());
        let (initial_horizontal, horizontal_guard) = subscribe_then_get(shadow.offset_x(), {
            let weak = Rc::clone(&weak);
            let offsets = Rc::clone(&offsets);
            move |ctx| {
                offsets.update_x(ctx.into_value());
                if let Some((ox, oy)) = offsets.values() {
                    let weak = Rc::clone(&weak);
                    glib::idle_add_local_once(move || {
                        if let Some(shadow) =
                            weak.borrow().as_ref().and_then(glib::WeakRef::upgrade)
                        {
                            shadow.set_offset(ox, oy);
                        }
                    });
                }
            }
        });
        offsets.update_x(initial_horizontal);
        let (initial_vertical, vertical_guard) = subscribe_then_get(shadow.offset_y(), {
            let weak = Rc::clone(&weak);
            let offsets = Rc::clone(&offsets);
            move |ctx| {
                offsets.update_y(ctx.into_value());
                if let Some((ox, oy)) = offsets.values() {
                    let weak = Rc::clone(&weak);
                    glib::idle_add_local_once(move || {
                        if let Some(shadow) =
                            weak.borrow().as_ref().and_then(glib::WeakRef::upgrade)
                        {
                            shadow.set_offset(ox, oy);
                        }
                    });
                }
            }
        });
        offsets.update_y(initial_vertical);
        let (initial_radius, radius_guard) = subscribe_then_get(shadow.radius(), {
            let weak = Rc::clone(&weak);
            move |ctx| {
                let radius = ctx.into_value();
                let weak = Rc::clone(&weak);
                glib::idle_add_local_once(move || {
                    if let Some(shadow) = weak.borrow().as_ref().and_then(glib::WeakRef::upgrade) {
                        shadow.set_blur(radius);
                    }
                });
            }
        });

        let (kind, commands) = shadow
            .get_silhouette()
            .map_or((ShapeKind::Rect, &[][..]), |clip| {
                (clip.kind(), clip.commands())
            });
        let wrapper = WuiShadow::new(
            kind,
            commands,
            initial_horizontal,
            initial_vertical,
            initial_radius,
            to_rgba(initial_color),
            &content,
        );
        *weak.borrow_mut() = Some(wrapper.downgrade());
        store_watcher_guards(
            &wrapper,
            vec![
                Box::new(color_guard),
                Box::new(horizontal_guard),
                Box::new(vertical_guard),
                Box::new(radius_guard),
            ],
        );
        wrapper.upcast()
    }

    fn border<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Border, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        let wrapper = wrap_for_metadata(&content);
        let scoped_css = attach_css_provider(&wrapper, CSS_CLASS_BORDER);
        let border = metadata.value;
        let edges = border.get_edges();
        let color_signal = border.color().resolve(env);
        let state = Rc::new(RefCell::new((
            color_signal.snapshot(),
            border.width().snapshot(),
            border.get_corner_radius().snapshot(),
        )));

        let apply = {
            let state = Rc::clone(&state);
            Rc::new(move || {
                let (color, width, radius) = *state.borrow();
                apply_border_css(&scoped_css, color, width, radius, edges);
            })
        };

        let (initial_color, color_guard) = subscribe_then_get(&color_signal, {
            let state = Rc::clone(&state);
            let apply = Rc::clone(&apply);
            move |ctx| {
                state.borrow_mut().0 = ctx.into_value();
                let apply = Rc::clone(&apply);
                glib::idle_add_local_once(move || apply());
            }
        });
        let (initial_width, width_guard) = subscribe_then_get(border.width(), {
            let state = Rc::clone(&state);
            let apply = Rc::clone(&apply);
            move |ctx| {
                state.borrow_mut().1 = ctx.into_value();
                let apply = Rc::clone(&apply);
                glib::idle_add_local_once(move || apply());
            }
        });
        let (initial_radius, radius_guard) = subscribe_then_get(border.get_corner_radius(), {
            let state = Rc::clone(&state);
            let apply = Rc::clone(&apply);
            move |ctx| {
                state.borrow_mut().2 = ctx.into_value();
                let apply = Rc::clone(&apply);
                glib::idle_add_local_once(move || apply());
            }
        });
        *state.borrow_mut() = (initial_color, initial_width, initial_radius);
        apply();
        store_watcher_guards(
            &wrapper,
            vec![
                Box::new(color_guard),
                Box::new(width_guard),
                Box::new(radius_guard),
            ],
        );
        wrapper.upcast()
    }

    fn clip_shape<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<ClipShape, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        WuiClipShape::new(metadata.value.kind(), metadata.value.commands(), &content).upcast()
    }

    fn material_background<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<MaterialBackground, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn glass_background<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<GlassBackground, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn material_group<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<MaterialGroup, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn floating<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Floating, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn ignore_safe_area<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<IgnoreSafeArea, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn cursor<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Cursor, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_can_target(true);
        let hovered = Rc::new(Cell::new(false));
        let style_state = Rc::new(Cell::new(None));
        let (initial_style, guard) = subscribe_then_get(metadata.value.style(), {
            let style_state = style_state.clone();
            let hovered = hovered.clone();
            let widget = widget.clone();
            move |ctx| {
                let style = ctx.into_value();
                style_state.set(Some(style));
                if hovered.get() {
                    let widget = widget.clone();
                    glib::idle_add_local_once(move || {
                        widget.set_cursor_from_name(Some(cursor_style_to_gtk_name(style)));
                    });
                }
            }
        });
        style_state.set(Some(initial_style));
        let motion = gtk4::EventControllerMotion::new();
        {
            let hovered = hovered.clone();
            let widget = widget.clone();
            motion.connect_enter(move |_, _, _| {
                hovered.set(true);
                let style = style_state
                    .get()
                    .expect("GTK cursor signal must be initialized before pointer entry");
                widget.set_cursor_from_name(Some(cursor_style_to_gtk_name(style)));
            });
        }
        {
            let widget = widget.clone();
            motion.connect_leave(move |_| {
                hovered.set(false);
                widget.set_cursor_from_name(None);
            });
        }
        widget.add_controller(motion);
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn tooltip<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Tooltip, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let config = metadata.value.text().resolve(env);
        let content_signal = config.content();
        let (initial, guard) = subscribe_then_get(&content_signal, {
            let widget = widget.clone();
            move |ctx| {
                let text = ctx.into_value().to_plain();
                let widget = widget.clone();
                glib::idle_add_local_once(move || {
                    widget.set_tooltip_text(Some(text.as_str()));
                });
            }
        });
        widget.set_tooltip_text(Some(initial.to_plain().as_str()));
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn draggable<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Draggable, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_can_target(true);
        let draggable = Rc::new(metadata.value);
        let prepared = Rc::new(RefCell::new(None::<DragPayload>));
        let source = gtk4::DragSource::new();
        source.set_actions(gdk4::DragAction::COPY);
        source.connect_prepare({
            let draggable = draggable.clone();
            let prepared = prepared.clone();
            move |_, _, _| {
                let payload = draggable.payload();
                *prepared.borrow_mut() = Some(payload.clone());
                Some(drag_content_provider(&payload))
            }
        });
        source.connect_drag_begin(move |_, drag| {
            let payload = prepared
                .borrow_mut()
                .take()
                .unwrap_or_else(|| draggable.payload());
            register_drag_payload(drag, payload);
        });
        source.connect_drag_end(|_, drag, _| unregister_drag_payload(drag));
        widget.add_controller(source);
        widget
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "GTK drop coordinates are f64 while WaterUI Point is f32"
    )]
    #[allow(
        clippy::too_many_lines,
        reason = "platform and in-process drop targets share one cohesive setup"
    )]
    fn drop_destination<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<DropDestination, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_can_target(true);
        let destination = Rc::new(RefCell::new(metadata.value));
        let hovered = Rc::new(Cell::new(false));
        let kind = destination.borrow().accepted_kind();
        if kind.is_platform() {
            let gtypes: &[glib::Type] = match kind {
                TransferKind::Files => &[
                    gdk4::FileList::static_type(),
                    String::static_type(),
                    glib::GString::static_type(),
                ],
                TransferKind::Url => &[
                    String::static_type(),
                    glib::GString::static_type(),
                    gdk4::FileList::static_type(),
                ],
                _ => &[String::static_type(), glib::GString::static_type()],
            };
            let target =
                gtk4::DropTarget::new(gtypes[0], gdk4::DragAction::COPY | gdk4::DragAction::MOVE);
            target.set_types(gtypes);
            target.connect_enter({
                let destination = destination.clone();
                let hovered = hovered.clone();
                let env = env.clone();
                move |target, x, y| {
                    let accepts = target
                        .current_drop()
                        .is_some_and(|drop| drop_destination_accepts(&drop, &destination.borrow()));
                    if accepts {
                        hovered.set(true);
                        if let Ok(mut destination) = destination.try_borrow_mut() {
                            destination.enter(DropInfo::new(Point::new(x as f32, y as f32)), &env);
                        }
                        gdk4::DragAction::COPY
                    } else {
                        gdk4::DragAction::empty()
                    }
                }
            });
            target.connect_leave({
                let destination = destination.clone();
                let hovered = hovered.clone();
                let env = env.clone();
                move |_| {
                    if hovered.replace(false)
                        && let Ok(mut destination) = destination.try_borrow_mut()
                    {
                        destination.exit(&env);
                    }
                }
            });
            target.connect_drop({
                let env = env.clone();
                move |target, value, x, y| {
                    hovered.set(false);
                    let Ok(mut destination) = destination.try_borrow_mut() else {
                        return false;
                    };
                    let info = DropInfo::new(Point::new(x as f32, y as f32));
                    if let Some(drop) = target.current_drop()
                        && let Some(payload) = local_drag_payload(&drop)
                    {
                        if destination.accepts(&payload) {
                            destination.deliver(payload, info, &env);
                            return true;
                        }
                        return false;
                    }
                    let kind = destination.accepted_kind();
                    let Some(payload) = payload_from_drop_value(value, kind) else {
                        return false;
                    };
                    destination.deliver(payload, info, &env);
                    true
                }
            });
            widget.add_controller(target);
        } else {
            let target = gtk4::DropTargetAsync::new(
                Some(gdk4::ContentFormats::new(&[IN_PROCESS_DRAG_MIME])),
                gdk4::DragAction::COPY | gdk4::DragAction::MOVE,
            );
            target.connect_accept({
                let destination = destination.clone();
                move |_, drop| {
                    local_drag_payload(drop)
                        .is_some_and(|payload| destination.borrow().accepts(&payload))
                }
            });
            target.connect_drag_enter({
                let destination = destination.clone();
                let hovered = hovered.clone();
                let env = env.clone();
                move |_, drop, x, y| {
                    let accepts = local_drag_payload(drop)
                        .is_some_and(|payload| destination.borrow().accepts(&payload));
                    if accepts {
                        hovered.set(true);
                        if let Ok(mut destination) = destination.try_borrow_mut() {
                            destination.enter(DropInfo::new(Point::new(x as f32, y as f32)), &env);
                        }
                        gdk4::DragAction::COPY
                    } else {
                        gdk4::DragAction::empty()
                    }
                }
            });
            target.connect_drag_motion({
                let destination = destination.clone();
                move |_, drop, _, _| {
                    if local_drag_payload(drop)
                        .is_some_and(|payload| destination.borrow().accepts(&payload))
                    {
                        gdk4::DragAction::COPY
                    } else {
                        gdk4::DragAction::empty()
                    }
                }
            });
            target.connect_drag_leave({
                let destination = destination.clone();
                let hovered = hovered.clone();
                let env = env.clone();
                move |_, _| {
                    if hovered.replace(false)
                        && let Ok(mut destination) = destination.try_borrow_mut()
                    {
                        destination.exit(&env);
                    }
                }
            });
            target.connect_drop({
                let env = env.clone();
                move |_, drop, x, y| {
                    hovered.set(false);
                    let Ok(mut destination) = destination.try_borrow_mut() else {
                        return false;
                    };
                    let Some(payload) = local_drag_payload(drop) else {
                        return false;
                    };
                    if !destination.accepts(&payload) {
                        return false;
                    }
                    destination.deliver(
                        payload,
                        DropInfo::new(Point::new(x as f32, y as f32)),
                        &env,
                    );
                    drop.finish(gdk4::DragAction::COPY);
                    true
                }
            });
            widget.add_controller(target);
        }
        widget
    }

    fn hittable<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Hittable, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        let (initial, guard) = subscribe_then_get(metadata.value.enabled(), {
            let widget = widget.clone();
            move |ctx| {
                let enabled = ctx.into_value();
                let widget = widget.clone();
                glib::idle_add_local_once(move || {
                    widget.set_can_target(enabled);
                    widget.set_sensitive(enabled);
                });
            }
        });
        widget.set_can_target(initial);
        widget.set_sensitive(initial);
        store_watcher_guard(&widget, Box::new(guard));
        widget
    }

    fn focused<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Focused, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        attach_focus_metadata(widget, &metadata.value.0)
    }

    fn secure<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Secure, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn dynamic_range<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<DynamicRangeMetadata, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let content = metadata.content.realize(self, env, ());
        let wrapper = wrap_for_metadata(&content);
        let apply_range = |wrapper: &gtk4::Box, range: DynamicRange| match range {
            DynamicRange::Standard => {
                wrapper.add_css_class(CSS_CLASS_DYNAMIC_RANGE_SDR);
                wrapper.remove_css_class(CSS_CLASS_DYNAMIC_RANGE_HDR);
            }
            DynamicRange::High => {
                wrapper.add_css_class(CSS_CLASS_DYNAMIC_RANGE_HDR);
                wrapper.remove_css_class(CSS_CLASS_DYNAMIC_RANGE_SDR);
            }
            _ => {}
        };
        let (initial, guard) = subscribe_then_get(metadata.value.range(), {
            let wrapper = wrapper.clone();
            move |ctx| {
                let range = ctx.into_value();
                let wrapper = wrapper.clone();
                glib::idle_add_local_once(move || apply_range(&wrapper, range));
            }
        });
        apply_range(&wrapper, initial);
        store_watcher_guard(&wrapper, Box::new(guard));
        wrapper.upcast()
    }

    #[cfg(waterui_feature = "dialog")]
    fn dialog<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<waterui_controls::dialog::Dialog, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        crate::components::extras::attach_dialog(widget, metadata.value, env)
    }

    #[cfg(waterui_feature = "navigation")]
    fn navigation_link_hint<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<waterui_navigation::NavigationLinkHint, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    #[cfg(waterui_feature = "navigation")]
    fn navigation_transition_source<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<waterui_navigation::NavigationTransitionSource, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    #[cfg(waterui_feature = "navigation")]
    fn navigation_transition_destination<C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<waterui_navigation::NavigationTransitionDestination, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    // ---- Parent metadata ----

    fn mask<S: ChildView<Self>, C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Mask<S>, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        metadata.content.realize(self, env, ())
    }

    fn anchored_overlay<S: ChildView<Self>, C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<AnchoredOverlay<S>, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        crate::components::anchored_overlay::render_anchored_overlay(self, metadata, env)
    }

    fn sheet<S: ChildView<Self>, C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<Sheet<S>, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        attach_sheet(widget, metadata.value, env)
    }

    #[cfg(waterui_feature = "menu")]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "GTK popover pointing rectangle uses integer logical pixels"
    )]
    fn resolved_context_menu<S: ChildView<Self>, C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<waterui_controls::context_menu::ResolvedContextMenu<S>, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        widget.set_can_target(true);
        let items = metadata.value.items;
        let popover_state: Rc<RefCell<Option<gtk4::Popover>>> = Rc::new(RefCell::new(None));
        let click = gtk4::GestureClick::new();
        click.set_button(3);
        click.connect_pressed({
            let widget = widget.clone();
            let env = env.clone();
            move |_, _, x, y| {
                let entries = items.snapshot();
                if entries.is_empty() {
                    return;
                }
                if let Some(existing) = popover_state.borrow_mut().take() {
                    existing.popdown();
                    existing.unparent();
                }
                let popover = gtk4::Popover::new();
                popover.set_has_arrow(true);
                popover.set_parent(&widget);
                popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
                rebuild_menu_popover(&popover, entries.clone(), &env);
                arm_while_open(&popover, entries, &env);
                popover.popup();
                *popover_state.borrow_mut() = Some(popover);
            }
        });
        widget.add_controller(click);
        widget
    }

    #[cfg(waterui_feature = "snackbar")]
    fn snackbar_host<S: ChildView<Self>, C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<waterui_controls::snackbar::SnackbarHostConfig<S>, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        let widget = metadata.content.realize(self, env, ());
        crate::components::extras::attach_snackbar_host(&widget, &metadata.value, env)
    }

    // ---- Unrecognized payloads ----

    fn provided<T: NativeView + 'static>(
        &mut self,
        _native: T,
        env: &Environment,
        (): (),
    ) -> Widget {
        report_unprovided("waterui-gtk", core::any::type_name::<T>());
        self.empty((), env, ())
    }

    fn provided_dyn(&mut self, native: ErasedPayload<'_>, env: &Environment, (): ()) -> Widget {
        report_unprovided("waterui-gtk", native.type_name());
        self.empty((), env, ())
    }

    fn provided_metadata<K: MetadataKey, C: ChildView<Self>>(
        &mut self,
        metadata: Metadata<K, C>,
        env: &Environment,
        (): (),
    ) -> Widget {
        report_unprovided("waterui-gtk", core::any::type_name::<K>());
        metadata.content.realize(self, env, ())
    }

    fn provided_metadata_dyn(
        &mut self,
        metadata: ErasedPayload<'_>,
        env: &Environment,
        (): (),
    ) -> Widget {
        report_unprovided("waterui-gtk", metadata.type_name());
        self.empty((), env, ())
    }
}

#[cfg(test)]
mod focus_tests {
    use std::time::{Duration, Instant};

    use glib::MainContext;

    use super::*;

    fn init() {
        gtk4::init().expect("GTK tests need a display; run them under xvfb-run");
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let context = MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for GTK state");
            context.iteration(true);
        }
    }

    fn has_pending_focus_request(anchor: &impl ObjectExt) -> bool {
        // SAFETY: `FOCUS_REQUEST_PENDING_DATA_KEY` only ever stores
        // `PendingFocusRequest`, and the returned pointer is discarded after
        // the presence check; widget data is only touched on this thread.
        unsafe { anchor.data::<PendingFocusRequest>(FOCUS_REQUEST_PENDING_DATA_KEY) }.is_some()
    }

    fn labelled_entry() -> (gtk4::Box, gtk4::Entry) {
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        container.append(&gtk4::Label::new(Some("Field")));
        let entry = gtk4::Entry::new();
        mark_focus_anchor(&entry);
        container.append(&entry);
        (container, entry)
    }

    fn toplevel_focused(window: &gtk4::Window) -> bool {
        window
            .surface()
            .and_then(|surface| surface.downcast::<gdk4::Toplevel>().ok())
            .is_some_and(|toplevel| toplevel.state().contains(gdk4::ToplevelState::FOCUSED))
    }

    fn present_active(window: &gtk4::Window, child: &Widget) {
        window.set_child(Some(child));
        window.present();
        wait_until(|| window.is_mapped() && toplevel_focused(window));
    }

    fn focus_inside(_window: &gtk4::Window, anchor: &gtk4::Entry) -> bool {
        anchor_holds_focus(&anchor.clone().upcast::<Widget>())
    }

    #[test]
    fn resolves_the_single_marked_anchor_in_a_subtree() {
        init();
        let (container, entry) = labelled_entry();
        let resolved = resolve_single_focus_anchor(&container.upcast());
        assert_eq!(resolved, entry.upcast::<Widget>());
    }

    #[test]
    #[should_panic(expected = "requires exactly one TextField or SecureField")]
    fn attach_without_a_focus_anchor_panics() {
        init();
        let binding = Binding::container(false);
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        container.append(&gtk4::Label::new(Some("no anchor")));
        let _ = attach_focus_metadata(container.upcast(), &binding);
    }

    #[test]
    #[should_panic(expected = "found 2")]
    fn attach_with_two_focus_anchors_panics() {
        init();
        let binding = Binding::container(false);
        let container = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let first = gtk4::Entry::new();
        let second = gtk4::Entry::new();
        mark_focus_anchor(&first);
        mark_focus_anchor(&second);
        container.append(&first);
        container.append(&second);
        let _ = attach_focus_metadata(container.upcast(), &binding);
    }

    #[test]
    fn binding_writes_move_platform_focus() {
        init();
        let binding_a = Binding::container(false);
        let binding_b = Binding::container(false);
        let (container_a, entry_a) = labelled_entry();
        let (container_b, entry_b) = labelled_entry();
        let widget_a = attach_focus_metadata(container_a.upcast(), &binding_a);
        let widget_b = attach_focus_metadata(container_b.upcast(), &binding_b);

        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        vbox.append(&widget_a);
        vbox.append(&widget_b);
        let window = gtk4::Window::new();
        present_active(&window, &vbox.upcast());

        wait_until(|| focus_inside(&window, &entry_a));
        wait_until(|| binding_a.snapshot());
        assert!(!binding_b.snapshot());

        binding_b.set(true);
        wait_until(|| focus_inside(&window, &entry_b));
        wait_until(|| !focus_inside(&window, &entry_a));
        wait_until(|| !binding_a.snapshot());

        binding_b.set(false);
        wait_until(|| !focus_inside(&window, &entry_b));
    }

    #[test]
    fn platform_focus_updates_the_binding() {
        init();
        let binding = Binding::container(false);
        let (container, entry) = labelled_entry();
        let widget = attach_focus_metadata(container.upcast(), &binding);

        let window = gtk4::Window::new();
        present_active(&window, &widget);

        wait_until(|| binding.snapshot());
        assert!(focus_inside(&window, &entry));

        gtk4::prelude::RootExt::set_focus(&window, None::<&Widget>);
        wait_until(|| !binding.snapshot());

        entry.grab_focus();
        wait_until(|| binding.snapshot());
    }

    #[test]
    fn focus_request_on_an_unmapped_anchor_waits_for_map() {
        init();
        let binding = Binding::container(false);
        let (container, entry) = labelled_entry();
        let widget = attach_focus_metadata(container.upcast(), &binding);

        let window = gtk4::Window::new();
        window.set_child(Some(&widget));
        assert!(!entry.is_mapped());

        binding.set(true);
        assert!(
            has_pending_focus_request(&entry),
            "an unmapped anchor must record a pending focus request"
        );

        window.present();
        wait_until(|| focus_inside(&window, &entry));
        assert!(
            !has_pending_focus_request(&entry),
            "the pending request must be consumed once the anchor is mapped"
        );
    }

    #[test]
    fn initially_focused_binding_defers_until_map() {
        init();
        let binding = Binding::container(true);
        let (container, entry) = labelled_entry();
        let widget = attach_focus_metadata(container.upcast(), &binding);

        assert!(
            has_pending_focus_request(&entry),
            "an unmapped anchor must record the initial request as pending"
        );

        let window = gtk4::Window::new();
        present_active(&window, &widget);
        wait_until(|| focus_inside(&window, &entry));
    }

    #[test]
    fn clearing_a_pending_request_skips_late_map_focus() {
        init();
        let binding = Binding::container(false);
        let (container, entry) = labelled_entry();
        let widget = attach_focus_metadata(container.upcast(), &binding);

        let window = gtk4::Window::new();
        window.set_child(Some(&widget));

        binding.set(true);
        binding.set(false);
        assert!(
            !has_pending_focus_request(&entry),
            "clearing must drop the pending focus request"
        );

        window.present();
        wait_until(|| entry.is_mapped());
        wait_until(|| binding.snapshot());
        assert!(focus_inside(&window, &entry));
    }

    #[test]
    fn repeated_focus_requests_are_idempotent() {
        init();
        let binding = Binding::container(false);
        let (container, entry) = labelled_entry();
        let widget = attach_focus_metadata(container.upcast(), &binding);

        let window = gtk4::Window::new();
        present_active(&window, &widget);

        wait_until(|| focus_inside(&window, &entry));
        wait_until(|| binding.snapshot());

        binding.set(true);
        assert!(entry.grab_focus());
        wait_until(|| focus_inside(&window, &entry));
        assert!(binding.snapshot());
    }
}

#[cfg(test)]
mod gesture_button_tests {
    use std::cell::Cell;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use glib::MainContext;
    use waterui_interaction::gesture::{Gesture, PointerButtons, TapGesture};

    use super::*;

    fn init() {
        gtk4::init().expect("GTK tests need a display; run them under xvfb-run");
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let context = MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for GTK state");
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn flag_action(flag: &Rc<Cell<bool>>) -> Rc<RefCell<BoxedAction<()>>> {
        let flag = flag.clone();
        Rc::new(RefCell::new(Box::new(move |_: &Environment| {
            flag.set(true);
            Ok(())
        }) as BoxedAction<()>))
    }

    fn click_active_window_center(button: u32) {
        let output = Command::new("xdotool")
            .args(["getactivewindow", "getwindowgeometry", "--shell"])
            .output()
            .expect("xdotool must be on PATH to synthesize pointer input");
        assert!(
            output.status.success(),
            "xdotool could not resolve the active window"
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let field = |name: &str| -> i64 {
            stdout
                .lines()
                .find_map(|line| line.strip_prefix(name).and_then(|v| v.trim().parse().ok()))
                .unwrap_or_else(|| panic!("xdotool getwindowgeometry reported no {name}"))
        };
        let (x, y) = (
            field("X=") + field("WIDTH=") / 2,
            field("Y=") + field("HEIGHT=") / 2,
        );
        let activated = Command::new("xdotool")
            .args(["getactivewindow", "windowactivate", "--sync"])
            .status()
            .expect("xdotool must be on PATH to synthesize pointer input");
        assert!(activated.success(), "xdotool could not raise the window");
        let status = Command::new("xdotool")
            .args([
                "mousemove",
                &x.to_string(),
                &y.to_string(),
                "click",
                &button.to_string(),
            ])
            .status()
            .expect("xdotool must be on PATH to synthesize pointer input");
        assert!(status.success(), "xdotool click failed");
    }

    #[test]
    fn denied_button_sequence_reaches_child_controller() {
        init();
        let parent = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let child = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        child.set_hexpand(true);
        child.set_vexpand(true);
        parent.append(&child);

        let parent_fired = Rc::new(Cell::new(false));
        let child_fired = Rc::new(Cell::new(false));
        install_gesture_observer(
            parent.upcast_ref(),
            Gesture::Tap(TapGesture::new().buttons(PointerButtons::MIDDLE)),
            flag_action(&parent_fired),
            Environment::new(),
        );
        install_gesture_observer(
            child.upcast_ref(),
            Gesture::Tap(TapGesture::new()),
            flag_action(&child_fired),
            Environment::new(),
        );

        let window = gtk4::Window::new();
        window.set_default_size(300, 300);
        window.set_child(Some(&parent));
        window.present();
        wait_until(|| window.is_mapped());
        std::thread::sleep(Duration::from_millis(500));
        wait_until(|| {
            parent
                .compute_bounds(&window)
                .is_some_and(|r| r.width() > 0.0)
        });

        click_active_window_center(2);
        wait_until(|| parent_fired.get());
        assert!(
            !child_fired.get(),
            "the claimed middle press must not reach the child"
        );

        parent_fired.set(false);
        click_active_window_center(1);
        wait_until(|| child_fired.get());
        assert!(
            !parent_fired.get(),
            "the denied primary press must not fire the MIDDLE-only tap"
        );
    }
}
