//! GTK system palette projection into `WaterUI` theme slots.

use std::rc::Rc;

use gdk4::RGBA;
use gtk4::{Settings, Widget, prelude::*};
use nami::{Binding, Computed, SignalExt, binding};
use waterui::theme::{
    ColorScheme,
    color::{
        Accent, AccentContainer, AccentForeground, Background, Border, Error, ErrorForeground,
        Foreground, MutedForeground, SelectionContainer, SelectionForeground, Surface,
        SurfaceVariant, Tertiary, TertiaryContainer,
    },
    install_color_scheme, install_color_signal, install_font_signal, installed_color_scheme,
    installed_color_signal,
};
use waterui_core::Environment;
use waterui_graphics::color::{Srgb, WorkingColor};
use waterui_text::font::{
    Body, Caption, FontSlot, FontWeight, Footnote, Headline, ResolvedFont, Subheadline, Title,
};

struct Palette {
    background: Binding<WorkingColor>,
    surface: Binding<WorkingColor>,
    surface_variant: Binding<WorkingColor>,
    border: Binding<WorkingColor>,
    foreground: Binding<WorkingColor>,
    muted_foreground: Binding<WorkingColor>,
    accent: Binding<WorkingColor>,
    accent_container: Binding<WorkingColor>,
    accent_foreground: Binding<WorkingColor>,
    tertiary: Binding<WorkingColor>,
    tertiary_container: Binding<WorkingColor>,
    selection_container: Binding<WorkingColor>,
    selection_foreground: Binding<WorkingColor>,
    error: Binding<WorkingColor>,
    error_foreground: Binding<WorkingColor>,
}

/// Installs GTK's named system colors and keeps them synchronized with theme changes.
pub fn install(env: &mut Environment, widget: &Widget) {
    let settings = Settings::default().expect("GTK theme installation requires default settings");
    let palette = Rc::new(Palette::read(widget));
    install_missing::<Background>(env, &palette.background);
    install_missing::<Surface>(env, &palette.surface);
    install_missing::<SurfaceVariant>(env, &palette.surface_variant);
    install_missing::<Border>(env, &palette.border);
    install_missing::<Foreground>(env, &palette.foreground);
    install_missing::<MutedForeground>(env, &palette.muted_foreground);
    install_missing::<Accent>(env, &palette.accent);
    install_missing::<AccentContainer>(env, &palette.accent_container);
    install_missing::<AccentForeground>(env, &palette.accent_foreground);
    install_missing::<Tertiary>(env, &palette.tertiary);
    install_missing::<TertiaryContainer>(env, &palette.tertiary_container);
    install_missing::<SelectionContainer>(env, &palette.selection_container);
    install_missing::<SelectionForeground>(env, &palette.selection_foreground);
    install_missing::<Error>(env, &palette.error);
    install_missing::<ErrorForeground>(env, &palette.error_foreground);

    if installed_color_scheme(env).is_none() {
        let scheme = binding(system_scheme(&settings));
        install_color_scheme(env, scheme.computed());
        settings.connect_notify_local(
            Some("gtk-application-prefer-dark-theme"),
            move |settings, _| {
                scheme.set(system_scheme(settings));
            },
        );
    }

    install_fonts(env, &settings);

    let palette_for_appearance = Rc::clone(&palette);
    let widget_for_appearance = widget.clone();
    settings.connect_notify_local(Some("gtk-application-prefer-dark-theme"), move |_, _| {
        palette_for_appearance.update(&widget_for_appearance);
    });
    let widget = widget.clone();
    settings.connect_notify_local(Some("gtk-theme-name"), move |_, _| palette.update(&widget));
}

fn install_missing<T: 'static>(env: &mut Environment, value: &Binding<WorkingColor>) {
    if installed_color_signal::<T>(env).is_none() {
        install_color_signal::<T>(env, value.clone().computed());
    }
}

impl Palette {
    fn read(widget: &Widget) -> Self {
        let accent = lookup(widget, "theme_selected_bg_color");
        Self {
            background: binding(lookup(widget, "theme_bg_color")),
            surface: binding(lookup(widget, "theme_base_color")),
            surface_variant: binding(lookup(widget, "theme_unfocused_bg_color")),
            border: binding(lookup(widget, "borders")),
            foreground: binding(lookup(widget, "theme_fg_color")),
            muted_foreground: binding(lookup(widget, "theme_unfocused_fg_color")),
            accent: binding(accent),
            accent_container: binding(with_opacity(accent, 0.2)),
            accent_foreground: binding(lookup(widget, "theme_selected_fg_color")),
            tertiary: binding(accent),
            tertiary_container: binding(with_opacity(accent, 0.2)),
            selection_container: binding(accent),
            selection_foreground: binding(lookup(widget, "theme_selected_fg_color")),
            // GTK's Default theme exports the error emphasis as
            // `error_color` — `error_bg_color` / `error_fg_color` are
            // libadwaita names that do not exist without an Adwaita
            // stylesheet. The Default theme paints destructive content
            // white on its colored fill (`.destructive-action` gets
            // `button(normal, $destructive_color, white)`), and exports
            // that white as `theme_selected_fg_color`, so the pair maps
            // onto Error / ErrorForeground the way
            // `theme_selected_bg_color` / `theme_selected_fg_color` map
            // onto the accent pair.
            error: binding(lookup(widget, "error_color")),
            error_foreground: binding(lookup(widget, "theme_selected_fg_color")),
        }
    }

    fn update(&self, widget: &Widget) {
        let accent = lookup(widget, "theme_selected_bg_color");
        self.background.set(lookup(widget, "theme_bg_color"));
        self.surface.set(lookup(widget, "theme_base_color"));
        self.surface_variant
            .set(lookup(widget, "theme_unfocused_bg_color"));
        self.border.set(lookup(widget, "borders"));
        self.foreground.set(lookup(widget, "theme_fg_color"));
        self.muted_foreground
            .set(lookup(widget, "theme_unfocused_fg_color"));
        self.accent.set(accent);
        self.accent_container.set(with_opacity(accent, 0.2));
        self.accent_foreground
            .set(lookup(widget, "theme_selected_fg_color"));
        self.tertiary.set(accent);
        self.tertiary_container.set(with_opacity(accent, 0.2));
        self.selection_container.set(accent);
        self.selection_foreground
            .set(lookup(widget, "theme_selected_fg_color"));
        self.error.set(lookup(widget, "error_color"));
        self.error_foreground
            .set(lookup(widget, "theme_selected_fg_color"));
    }
}

/// Reads one of the GTK theme's named colors.
///
/// GTK 4.10 deprecated `GtkStyleContext` as a whole without providing any
/// replacement for looking a *named* theme color up: `gtk_widget_get_color`
/// exposes only the widget's current foreground, which cannot answer
/// `theme_bg_color`, `theme_base_color`, `borders`, or
/// `theme_selected_fg_color`. Framework principle 6 requires the backend to
/// resolve `WaterUI`'s theme tokens from the platform theme rather than
/// hard-coding colors, so this stays until GTK ships a successor API; the
/// expectation is scoped to this one function so nothing else silently keeps
/// using the deprecated style context.
#[expect(
    deprecated,
    reason = "GTK 4.10 deprecated GtkStyleContext with no replacement for named-color lookup"
)]
fn lookup(widget: &Widget, name: &str) -> WorkingColor {
    let rgba = widget
        .style_context()
        .lookup_color(name)
        .unwrap_or_else(|| panic!("GTK theme does not define required color {name}"));
    resolved(rgba)
}

fn resolved(rgba: RGBA) -> WorkingColor {
    Srgb::new(rgba.red(), rgba.green(), rgba.blue())
        .resolve()
        .with_alpha(rgba.alpha())
}

fn with_opacity(color: WorkingColor, opacity: f32) -> WorkingColor {
    color.with_alpha(color.components[3] * opacity)
}

fn system_scheme(settings: &Settings) -> ColorScheme {
    if settings.property::<bool>("gtk-application-prefer-dark-theme") {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

struct TypeScale {
    body: Binding<ResolvedFont>,
    title: Binding<ResolvedFont>,
    headline: Binding<ResolvedFont>,
    subheadline: Binding<ResolvedFont>,
    caption: Binding<ResolvedFont>,
    footnote: Binding<ResolvedFont>,
}

/// Installs the platform type scale for every font slot the app theme leaves
/// unset, and keeps it tracking `gtk-font-name`.
///
/// GTK publishes a single UI font: its declared size and weight are the
/// platform's body setting, and the other slots keep their proportion to body
/// from the framework default scale — the same role the Apple backend's
/// `NSFont.preferredFont(forTextStyle:)` mapping plays. No family is
/// installed: leaving it unset lets Pango resolve the themed face itself,
/// including `monospace` for the `Monospaced` design.
fn install_fonts(env: &mut Environment, settings: &Settings) {
    let scale = Rc::new(TypeScale::read(settings));
    install_font_missing::<Body>(env, &scale.body);
    install_font_missing::<Title>(env, &scale.title);
    install_font_missing::<Headline>(env, &scale.headline);
    install_font_missing::<Subheadline>(env, &scale.subheadline);
    install_font_missing::<Caption>(env, &scale.caption);
    install_font_missing::<Footnote>(env, &scale.footnote);
    settings.connect_notify_local(Some("gtk-font-name"), move |settings, _| {
        scale.update(settings);
    });
}

fn install_font_missing<T: FontSlot + 'static>(
    env: &mut Environment,
    font: &Binding<ResolvedFont>,
) {
    if env.query::<T, Computed<ResolvedFont>>().is_none() {
        install_font_signal::<T>(env, font.computed());
    }
}

impl TypeScale {
    fn read(settings: &Settings) -> Self {
        Self {
            body: binding(slot_font::<Body>(settings)),
            title: binding(slot_font::<Title>(settings)),
            headline: binding(slot_font::<Headline>(settings)),
            subheadline: binding(slot_font::<Subheadline>(settings)),
            caption: binding(slot_font::<Caption>(settings)),
            footnote: binding(slot_font::<Footnote>(settings)),
        }
    }

    fn update(&self, settings: &Settings) {
        self.body.set(slot_font::<Body>(settings));
        self.title.set(slot_font::<Title>(settings));
        self.headline.set(slot_font::<Headline>(settings));
        self.subheadline.set(slot_font::<Subheadline>(settings));
        self.caption.set(slot_font::<Caption>(settings));
        self.footnote.set(slot_font::<Footnote>(settings));
    }
}

/// Resolves one font slot against GTK's UI font.
///
/// `gtk-font-name` names the face every native label draws in, so its size is
/// the platform's body size and its weight the platform's base weight; the
/// slot keeps its share of the framework's default type scale on top. A
/// setting that expresses no size or weight leaves the slot's framework
/// default untouched.
fn slot_font<T: FontSlot>(settings: &Settings) -> ResolvedFont {
    let default = T::DEFAULT;
    let Some(name) = settings.gtk_font_name() else {
        return default;
    };
    let description = gtk4::pango::FontDescription::from_string(name.as_str());
    let size = if description.size() > 0 {
        let declared = f64::from(description.size()) / f64::from(gtk4::pango::SCALE);
        // Non-absolute description sizes are already in points; absolute ones
        // arrive in device pixels, where 96 px make 72 pt.
        let body = if description.is_size_absolute() {
            declared * 0.75
        } else {
            declared
        };
        #[allow(clippy::cast_possible_truncation)]
        {
            (body * f64::from(default.size()) / f64::from(<Body as FontSlot>::DEFAULT.size()))
                as f32
        }
    } else {
        default.size()
    };
    let weight = font_weight(description.weight());
    let mut font = default.family().map_or_else(
        || ResolvedFont::new(size, weight),
        |family| ResolvedFont::with_family(size, weight, family.clone()),
    );
    font = font.with_design(default.design());
    if let Some(bold_weight) = default.bold_weight() {
        font = font.with_bold_weight(bold_weight);
    }
    if let Some(line_height) = default.line_height() {
        font = font.with_typography_metrics(line_height, default.letter_spacing());
    }
    font
}

/// Maps a Pango weight onto `FontWeight`'s nine buckets.
fn font_weight(weight: gtk4::pango::Weight) -> FontWeight {
    use gtk4::glib::translate::IntoGlib;
    match weight.into_glib() {
        ..=150 => FontWeight::Thin,
        151..=250 => FontWeight::UltraLight,
        251..=350 => FontWeight::Light,
        351..=450 => FontWeight::Normal,
        451..=550 => FontWeight::Medium,
        551..=650 => FontWeight::SemiBold,
        651..=750 => FontWeight::Bold,
        751..=850 => FontWeight::UltraBold,
        _ => FontWeight::Black,
    }
}
