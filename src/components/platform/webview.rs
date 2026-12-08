//! Renders `WebViewOpen` through the platform's own `WebKitGTK` engine.
//!
//! Only the bridged system engine is handled here. A browser engine the
//! application links installs its own realization, and that draws through the
//! generic `GpuContentLeaf` path instead of ever reaching `WebViewOpen`.

use gtk4::Widget;
use gtk4::prelude::*;
use waterui_core::Environment;
use waterui_webview::WebViewOpen;

use crate::renderer::GtkRenderer;
use crate::webview::GtkWebViewController;

/// Renders a `WebViewOpen` through [`GtkWebViewController`].
pub(crate) fn render_webview(
    open: WebViewOpen,
    env: &Environment,
    _renderer: &mut GtkRenderer,
) -> Widget {
    let Some(opened) = open.open_with(&GtkWebViewController, env) else {
        return gtk4::Box::new(gtk4::Orientation::Vertical, 0).upcast();
    };
    let widget = opened.handle().widget();
    widget.unparent();
    // SAFETY: `waterui_webview_owner` is written once on the GTK main thread
    // to keep the reactive `WebView` wrapper (and its subscriptions) alive
    // until the widget is disposed.
    unsafe {
        widget.set_data("waterui_webview_owner", opened.into_webview());
    }
    widget
}
