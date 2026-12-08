//! GTK container component using native GTK layout.

use gtk4::Widget;
use gtk4::prelude::*;
use waterui_backend_core::ChildView;
use waterui_core::Environment;
use waterui_layout::{StretchAxis, container::FixedContainer};

use crate::components::fixed_container_widget::WuiFixedContainer;
use crate::renderer::GtkRenderer;

/// Renders a `FixedContainer` as a [`WuiFixedContainer`].
pub(crate) fn render_fixed_container<C: ChildView<GtkRenderer>>(
    container: FixedContainer<Vec<C>>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (layout, children) = container.into_inner();

    let children_with_axes: Vec<(gtk4::Widget, StretchAxis)> = children
        .into_iter()
        .map(|view| renderer.render_child_with_axis(view, env))
        .collect();

    WuiFixedContainer::new(layout, children_with_axes).upcast()
}
