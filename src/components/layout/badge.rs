//! GTK4 Badge component implementation.
//!
//! A badge is a numeric indicator overlaid on top of another view: a zero
//! value renders a small dot, any other value renders a pill with the count.

use gtk4::Widget;
use gtk4::prelude::*;
use nami::{Signal, SignalExt};
use waterui_backend_core::ChildView;
use waterui_controls::badge::{BadgeConfig, BadgeValue};
use waterui_core::Environment;
use waterui_graphics::color::WorkingColor;

use crate::renderer::GtkRenderer;
use crate::util::{ScopedCss, resolved_color_to_css_rgba, store_watcher_guard, subscribe_then_get};

const BADGE_CSS_CLASS: &str = "waterui-badge";

/// Side length of the dot indicator shown for [`BadgeValue::Dot`].
const DOT_SIZE: i32 = 6;

/// Height and minimum width of the labeled pill indicator.
const PILL_SIZE: i32 = 16;

fn badge_declarations(is_dot: bool, color: WorkingColor) -> String {
    let background = resolved_color_to_css_rgba(color);
    if is_dot {
        format!("border-radius: 999px; padding: 0; background-color: {background};")
    } else {
        format!(
            "border-radius: 999px; padding: 0 5px; min-width: {PILL_SIZE}px; min-height: {PILL_SIZE}px; font-size: 11px; font-weight: bold; color: #ffffff; background-color: {background};"
        )
    }
}

fn apply_badge(
    label: &gtk4::Label,
    css: &ScopedCss,
    value: &BadgeValue,
    color: WorkingColor,
    env: &Environment,
) {
    match value {
        BadgeValue::Hidden | BadgeValue::Count(0) => {
            label.set_visible(false);
        }
        BadgeValue::Dot => {
            label.set_visible(true);
            label.set_text("");
            label.set_size_request(DOT_SIZE, DOT_SIZE);
            css.set_declarations(&badge_declarations(true, color));
        }
        BadgeValue::Count(count) => {
            label.set_visible(true);
            label.set_text(&count.to_string());
            label.set_size_request(-1, -1);
            css.set_declarations(&badge_declarations(false, color));
        }
        BadgeValue::Text(text) => {
            let plain = text.resolve(env).content().snapshot().to_plain();
            label.set_visible(!plain.is_empty());
            label.set_text(plain.as_str());
            label.set_size_request(-1, -1);
            css.set_declarations(&badge_declarations(false, color));
        }
    }
}

/// Renders a `WaterUI` Badge as a `GtkOverlay`: the wrapped content is the
/// main child so the badge sizes to it, and the indicator is a `GtkLabel`
/// pinned to the top-trailing corner as an overlay that does not affect
/// the overlay's own size request.
pub(crate) fn render_badge<C: ChildView<GtkRenderer>>(
    config: BadgeConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let BadgeConfig {
        value,
        content,
        color,
    } = config;

    let overlay = gtk4::Overlay::new();
    let content_widget = renderer.render_child(content, env);
    overlay.set_child(Some(&content_widget));
    // The overlay sizes to its main child — the badge is chrome that does
    // not participate — so every layout channel reads through to it.
    crate::layout::proposal::transparent_to_content(overlay.upcast_ref(), &content_widget);

    let badge = gtk4::Label::new(None);
    badge.set_halign(gtk4::Align::End);
    badge.set_valign(gtk4::Align::Start);
    badge.set_margin_end(-DOT_SIZE / 2);
    badge.set_margin_top(-DOT_SIZE / 2);
    overlay.add_overlay(&badge);

    let css = ScopedCss::attach(
        &badge,
        BADGE_CSS_CLASS,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let env_for_color = env.clone();
    let combined = value.zip(&color.map(move |c| c.resolve(&env_for_color).snapshot()));
    let (initial, guard) = subscribe_then_get(&combined, {
        let badge = badge.clone();
        let css = css.clone();
        let env = env.clone();
        move |ctx| {
            let (value, color) = ctx.into_value();
            let badge = badge.clone();
            let css = css.clone();
            let env = env.clone();
            glib::idle_add_local_once(move || apply_badge(&badge, &css, &value, color, &env));
        }
    });
    let (value, color) = initial;
    apply_badge(&badge, &css, &value, color, env);
    store_watcher_guard(&overlay, Box::new(guard));

    overlay.upcast()
}
