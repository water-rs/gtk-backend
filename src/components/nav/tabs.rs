//! GTK4 Tabs (Notebook) component implementation.

use gtk4::Widget;
use gtk4::prelude::*;
use nami::{Signal, SignalExt};
use waterui_backend_core::ChildView;
use waterui_core::Environment;
use waterui_core::id::Id;
use waterui_core::views::{ViewSnapshot, Views};
use waterui_navigation::tab::{TabStyle, TabsLayout};

use crate::components::nav::enforce_single_line_labels;
use crate::renderer::GtkRenderer;
use crate::util::store_watcher_guard;

/// Renders `WaterUI` `Tabs` as a GTK4 `Notebook`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "widget-model indices are bounded by the collection length"
)]
pub(crate) fn render_tabs<C: ChildView<GtkRenderer>>(
    tabs: TabsLayout<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (selection, tabs, style, _minimize_behavior, _accessory) = tabs.into_parts();

    let notebook = gtk4::Notebook::new();
    notebook.set_hexpand(true);
    notebook.set_vexpand(true);

    let position = match style {
        TabStyle::Sidebar => gtk4::PositionType::Left,
        _ => gtk4::PositionType::Bottom,
    };
    notebook.set_tab_pos(position);
    // A tab bar narrower than its labels scrolls rather than
    // clamping the window's minimum width to the tab strip.
    notebook.set_scrollable(true);

    // Track tab IDs for selection binding
    let mut tab_ids = Vec::new();

    // Add each tab
    let snapshot = tabs.snapshot();
    for index in snapshot.range() {
        let Some(id) = snapshot.get_id(index).map(|id| *id) else {
            continue;
        };
        let Some(tab) = snapshot.get_view(index) else {
            continue;
        };
        let (label, _icon, content, _badge, _enabled, _role) = tab.into_parts();
        tab_ids.push(id);

        // Render the label. `GtkNotebook` sizes each tab to its
        // *minimum* requisition, so the label's minimum must be its
        // full text: a wrapping label hyphenates character by
        // character, and an ellipsizing one collapses to a single
        // ellipsis. Single-line, non-ellipsizing reports the title's
        // natural width.
        let label_widget = renderer.render_child(label.build(), env);
        enforce_single_line_labels(&label_widget, gtk4::pango::EllipsizeMode::None);

        let content_widget = renderer.render_child(content.build(), env);
        notebook.append_page(&content_widget, Some(&label_widget));
    }

    // Set initial selection
    let initial_selection = selection.snapshot();
    if let Some(index) = tab_ids.iter().position(|id| *id == initial_selection) {
        notebook.set_current_page(Some(index as u32));
    }

    // Watch for selection binding changes -> update notebook
    let guard = selection.computed().watch({
        let notebook = notebook.clone();
        let tab_ids = tab_ids.clone();
        move |ctx: nami::watcher::Context<Id>| {
            let selected_id = ctx.into_value();
            if let Some(index) = tab_ids.iter().position(|id| *id == selected_id) {
                let notebook = notebook.clone();
                glib::idle_add_local_once(move || {
                    notebook.set_current_page(Some(index as u32));
                });
            }
        }
    });

    // Watch for notebook page changes -> update selection binding
    notebook.connect_switch_page({
        let tab_ids = tab_ids.clone();
        move |_, _, page_num| {
            if let Some(id) = tab_ids.as_slice().get(page_num as usize)
                && selection.snapshot() != *id
            {
                selection.set(*id);
            }
        }
    });

    // Store watcher guard
    store_watcher_guard(&notebook, guard);

    notebook.upcast()
}
