//! GTK stepper component implementation.

use gtk4::prelude::*;
use gtk4::{Adjustment, Box as GtkBox, Orientation, SpinButton, Widget};
use nami::{Signal, SignalExt};
use waterui_backend_core::ChildView;
use waterui_controls::stepper::StepperConfig;
use waterui_core::Environment;

use crate::renderer::GtkRenderer;
use crate::util::store_watcher_guards;

#[allow(
    clippy::cast_precision_loss,
    reason = "GtkAdjustment operates in f64 while WaterUI steppers carry i64 values"
)]
const fn i64_to_f64(value: i64) -> f64 {
    value as f64
}

/// Renders a `WaterUI` Stepper component as a GTK4 `SpinButton`.
pub(crate) fn render_stepper<C: ChildView<GtkRenderer>>(
    config: StepperConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (binding, step_signal, label, _formatted_value, range_signal, _size) = config.into_parts();

    // Create the layout box
    let container = GtkBox::new(Orientation::Horizontal, 8);

    // Render the label
    let label_widget = renderer.render_child(label.build(), env);
    container.append(&label_widget);

    // Create the spin button (stepper)
    let initial_range = range_signal.snapshot();
    let start = *initial_range.start();
    let end = *initial_range.end();
    let initial_value = binding.snapshot();
    let step = step_signal.snapshot();

    let adjustment = Adjustment::new(
        i64_to_f64(initial_value),
        i64_to_f64(start),
        i64_to_f64(end),
        i64_to_f64(step),
        i64_to_f64(step.saturating_mul(10)), // page increment
        0.0,                                 // page size (unused for spin buttons)
    );

    // Add spacer to push spin button to the right
    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    container.append(&spacer);

    let spin_button = SpinButton::new(Some(&adjustment), 1.0, 0);

    // Two-way binding: Binding -> SpinButton
    let value_guard = binding.computed().watch({
        let spin_button = spin_button.clone();
        move |ctx: nami::watcher::Context<i64>| {
            let value = ctx.into_value();
            let spin_button = spin_button.clone();
            glib::idle_add_local_once(move || {
                #[allow(clippy::cast_possible_truncation)]
                let current = spin_button.value() as i64;
                if value != current {
                    spin_button.set_value(i64_to_f64(value));
                }
            });
        }
    });

    let step_guard = step_signal.watch({
        let adjustment = adjustment.clone();
        move |ctx| {
            let step = ctx.into_value();
            let adjustment = adjustment.clone();
            glib::idle_add_local_once(move || {
                adjustment.set_step_increment(i64_to_f64(step));
                adjustment.set_page_increment(i64_to_f64(step.saturating_mul(10)));
            });
        }
    });

    let range_guard = range_signal.watch({
        let adjustment = adjustment;
        move |ctx| {
            let range = ctx.into_value();
            let adjustment = adjustment.clone();
            glib::idle_add_local_once(move || {
                adjustment.set_lower(i64_to_f64(*range.start()));
                adjustment.set_upper(i64_to_f64(*range.end()));
            });
        }
    });
    store_watcher_guards(&spin_button, vec![value_guard, step_guard, range_guard]);

    // Two-way binding: SpinButton -> Binding
    let binding_for_signal = binding;
    spin_button.connect_value_changed(move |btn| {
        #[allow(clippy::cast_possible_truncation)]
        let value = btn.value() as i64;
        if binding_for_signal.snapshot() != value {
            binding_for_signal.set(value);
        }
    });

    container.append(&spin_button);

    container.upcast()
}
