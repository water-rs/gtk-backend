//! GTK4 multi-date picker component implementation.

use std::collections::BTreeSet;

use gtk4::prelude::*;
use gtk4::{Calendar, Widget};
use nami::Signal;
use waterui_backend_core::ChildView;
use waterui_core::Environment;
use waterui_form::picker::date::Date;
use waterui_form::picker::multi_date::MultiDatePickerConfig;

use crate::renderer::GtkRenderer;
use crate::util::store_watcher_guards;

/// Renders a `WaterUI` `MultiDatePicker` as a GTK4 `Calendar`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "widget-model indices are bounded by the collection length"
)]
pub(crate) fn render_multi_date_picker<C: ChildView<GtkRenderer>>(
    config: &MultiDatePickerConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let label = renderer.render_child(config.label().build(), env);
    root.append(&label);

    let calendar = Calendar::new();
    let value = config.value().clone();
    let decorated = config.decorated().clone();

    apply_multi_date_state(&calendar, &value.snapshot(), &decorated.snapshot());

    calendar.connect_day_selected({
        let calendar = calendar.clone();
        let value = value.clone();
        move |_| {
            let selected = calendar.date();
            let date = Date::new(
                selected.year() as i16,
                selected.month() as i8,
                selected.day_of_month() as i8,
            )
            .expect("GTK Calendar selected date must be representable");
            let mut dates = value.snapshot();
            if !dates.remove(&date) {
                dates.insert(date);
            }
            value.set(dates);
        }
    });

    calendar.connect_notify_local(Some("month"), {
        let calendar = calendar.clone();
        let value = value.clone();
        let decorated = decorated.clone();
        move |_, _| apply_multi_date_state(&calendar, &value.snapshot(), &decorated.snapshot())
    });
    calendar.connect_notify_local(Some("year"), {
        let calendar = calendar.clone();
        let value = value.clone();
        let decorated = decorated.clone();
        move |_, _| apply_multi_date_state(&calendar, &value.snapshot(), &decorated.snapshot())
    });

    let value_guard = value.watch({
        let calendar = calendar.clone();
        let decorated = decorated.clone();
        move |ctx: nami::watcher::Context<BTreeSet<Date>>| {
            let dates = ctx.into_value();
            let decorated_dates = decorated.snapshot();
            let calendar = calendar.clone();
            glib::idle_add_local_once(move || {
                apply_multi_date_state(&calendar, &dates, &decorated_dates);
            });
        }
    });

    let decorated_guard = decorated.watch({
        let calendar = calendar.clone();
        let value = value.clone();
        move |ctx: nami::watcher::Context<BTreeSet<Date>>| {
            let decorated_dates = ctx.into_value();
            let selected_dates = value.snapshot();
            let calendar = calendar.clone();
            glib::idle_add_local_once(move || {
                apply_multi_date_state(&calendar, &selected_dates, &decorated_dates);
            });
        }
    });

    root.append(&calendar);
    store_watcher_guards(
        &root,
        vec![Box::new(value_guard), Box::new(decorated_guard)],
    );
    root.upcast()
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "widget-model indices are bounded by the collection length"
)]
fn apply_multi_date_state(
    calendar: &Calendar,
    selected: &BTreeSet<Date>,
    decorated: &BTreeSet<Date>,
) {
    for day in 1..=31 {
        calendar.unmark_day(day);
    }

    let visible = calendar.date();
    let visible_year = visible.year() as i16;
    let visible_month = visible.month() as i8;

    for date in selected.iter().chain(decorated.iter()) {
        if date.year() == visible_year && date.month() == visible_month {
            calendar.mark_day(
                u32::try_from(date.day()).expect("WaterUI dates always use positive day numbers"),
            );
        }
    }

    if let Some(first_selected) = selected
        .iter()
        .find(|date| date.year() == visible_year && date.month() == visible_month)
    {
        let date_time = glib::DateTime::from_local(
            i32::from(first_selected.year()),
            i32::from(first_selected.month()),
            i32::from(first_selected.day()),
            0,
            0,
            0.0,
        )
        .expect("multi-date picker selection must be valid for glib::DateTime");
        calendar.select_day(&date_time);
    }
}
