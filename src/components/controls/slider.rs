//! GTK4 Slider (Scale) component implementation.

use gtk4::Widget;
use gtk4::prelude::*;
use nami::{Signal, SignalExt};
use waterui_backend_core::ChildView;
use waterui_controls::slider::SliderConfig;
use waterui_core::Environment;

use crate::renderer::GtkRenderer;
use crate::util::store_watcher_guards;

/// Renders a `WaterUI` Slider component as a GTK4 Scale.
///
/// This creates a two-way binding:
/// - Scale value changes update the `Binding<f64>`
/// - `Binding<f64>` changes update the scale value
pub(crate) fn render_slider<C: ChildView<GtkRenderer>>(
    config: SliderConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (label, min_value_label, max_value_label, range, binding, _size, _formatter, _step) =
        config.into_parts();

    // Create container for label + scale
    let container = gtk4::Box::new(gtk4::Orientation::Vertical, 4);

    // Render the label if present
    let label_widget = renderer.render_child(label.build(), env);
    container.append(&label_widget);

    // Create horizontal box for min label + scale + max label
    let scale_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);

    // Min value label
    let min_label = renderer.render_child(min_value_label, env);
    scale_row.append(&min_label);

    // Create the scale
    let initial_range = range.snapshot();
    let span = (*initial_range.end() - *initial_range.start()).max(f64::EPSILON);
    let scale = gtk4::Scale::with_range(
        gtk4::Orientation::Horizontal,
        *initial_range.start(),
        *initial_range.end(),
        span / 100.0,
    );
    scale.set_hexpand(true);

    // Set initial value
    scale.set_value(binding.snapshot());

    // Watch for binding changes -> update scale
    let value_guard = binding.computed().watch({
        let scale = scale.clone();
        move |ctx| {
            let value = ctx.into_value();
            let scale = scale.clone();
            glib::idle_add_local_once(move || {
                if (scale.value() - value).abs() > f64::EPSILON {
                    scale.set_value(value);
                }
            });
        }
    });

    // Watch for range changes -> update scale bounds
    let range_guard = range.watch({
        let scale = scale.clone();
        move |ctx| {
            let next = ctx.into_value();
            let scale = scale.clone();
            glib::idle_add_local_once(move || {
                let start = *next.start();
                let end = *next.end();
                scale.set_range(start, end);
                let step = (end - start).max(f64::EPSILON) / 100.0;
                scale.set_increments(step, step * 10.0);
            });
        }
    });

    // Watch for scale changes -> update binding
    let binding_clone = binding;
    scale.connect_value_changed(move |scale| {
        let value = scale.value();
        if (binding_clone.snapshot() - value).abs() > f64::EPSILON {
            binding_clone.set(value);
        }
    });

    scale_row.append(&scale);

    // Max value label
    let max_label = renderer.render_child(max_value_label, env);
    scale_row.append(&max_label);

    container.append(&scale_row);

    // Store watcher guards
    store_watcher_guards(&container, vec![value_guard, range_guard]);

    container.upcast()
}
