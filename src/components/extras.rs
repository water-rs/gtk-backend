//! GTK4 realizations for `NativeBackend` components and modal/overlay metadata.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{Align, Orientation, Widget};
use nami::Signal;
use waterui_backend_core::ChildView;
use waterui_controls::card::{CardConfig, CardStyle};
use waterui_controls::disclosure::DisclosureConfig;
use waterui_controls::sheet::Sheet;
use waterui_core::Environment;
use waterui_core::views::SharedAnyViews;
use waterui_layout::pager::PagerConfig;
use waterui_layout::resizable_split::{ResizableSplitConfig, SplitOrientation};
use waterui_text::TextConfig;

use crate::components::typography::text::render_text;
use crate::layout::proposal::transparent_to_content;
use crate::renderer::GtkRenderer;
use crate::util::{ScopedCss, store_watcher_guard, store_watcher_guards, subscribe_then_get};

#[cfg(waterui_feature = "highlight")]
pub(crate) fn render_code(
    config: waterui_text::code::CodeConfig,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let highlighted = config.highlighted(env);
    let text_widget = render_text(TextConfig::new(highlighted), env, renderer);
    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Never)
        .child(&text_widget)
        .build();
    scroller.add_css_class("monospace");
    scroller.add_css_class("card");
    scroller.upcast()
}

#[cfg(waterui_feature = "avatar")]
#[allow(
    clippy::cast_possible_truncation,
    reason = "GTK widget size requests are integer logical pixels"
)]
pub(crate) fn render_avatar<C: ChildView<GtkRenderer>>(
    mut config: waterui_controls::avatar::AvatarConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let inner: Widget = if let Some(fallback) = config.take_fallback() {
        renderer.render_child(fallback, env)
    } else if let Some(monogram) = config.monogram().cloned() {
        let label = gtk4::Label::new(None);
        label.set_halign(Align::Center);
        label.set_valign(Align::Center);
        let (initial, guard) = subscribe_then_get(&monogram, {
            let label = label.clone();
            move |ctx| {
                let text = ctx.into_value();
                let label = label.clone();
                glib::idle_add_local_once(move || {
                    label.set_text(text.as_str());
                });
            }
        });
        label.set_text(initial.as_str());
        store_watcher_guard(&label, Box::new(guard));
        label.upcast()
    } else {
        gtk4::Box::new(Orientation::Horizontal, 0).upcast()
    };

    let side = config.side();
    let container = gtk4::Box::new(Orientation::Horizontal, 0);
    container.set_halign(Align::Center);
    container.set_valign(Align::Center);
    container.append(&inner);
    if let Some(side) = side {
        let px = side.ceil().max(0.0) as i32;
        container.set_size_request(px, px);
    }

    let (initial_spoken, spoken_guard) = subscribe_then_get(config.spoken(), {
        let container = container.clone();
        move |ctx| {
            let label = ctx.into_value();
            let container = container.clone();
            glib::idle_add_local_once(move || {
                container.update_property(&[gtk4::accessible::Property::Label(label.as_str())]);
            });
        }
    });
    container.update_property(&[gtk4::accessible::Property::Label(initial_spoken.as_str())]);
    store_watcher_guard(&container, Box::new(spoken_guard));

    let widget: Widget = container.upcast();
    if let Some(shape) = config.shape() {
        crate::components::graphics::clip_shape_widget::WuiClipShape::new(
            shape.kind(),
            shape.commands(),
            &widget,
        )
        .upcast()
    } else {
        widget
    }
}

#[cfg(waterui_feature = "link")]
pub(crate) fn render_link<C: ChildView<GtkRenderer>>(
    config: waterui_controls::link::LinkConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (label, url) = config.into_parts();
    let button = gtk4::Button::new();
    button.set_has_frame(false);
    button.add_css_class("link");
    let label_widget = renderer.render_child(label.build(), env);
    button.set_child(Some(&label_widget));
    button.connect_clicked(move |btn| {
        let target = url.snapshot();
        let parent = btn
            .root()
            .and_then(|root| root.downcast::<gtk4::Window>().ok());
        gtk4::UriLauncher::new(target.as_str()).launch(
            parent.as_ref(),
            None::<&gtk4::gio::Cancellable>,
            |_| {},
        );
    });
    button.upcast()
}

pub(crate) fn render_card<C: ChildView<GtkRenderer>>(
    config: CardConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let container = gtk4::Box::new(Orientation::Vertical, 6);
    container.add_css_class("card");
    match config.style {
        CardStyle::Outlined => container.add_css_class("frame"),
        CardStyle::Automatic | CardStyle::Elevated | CardStyle::Filled | _ => {}
    }
    if let Some(title) = config.title {
        let title_widget = render_text(title.resolve(env), env, renderer);
        title_widget.add_css_class("heading");
        container.append(&title_widget);
    }
    if let Some(subtitle) = config.subtitle {
        let subtitle_widget = render_text(subtitle.resolve(env), env, renderer);
        subtitle_widget.add_css_class("dim-label");
        container.append(&subtitle_widget);
    }
    let content = renderer.render_child(config.content, env);
    container.append(&content);
    container.upcast()
}

pub(crate) fn render_disclosure<C: ChildView<GtkRenderer>>(
    config: DisclosureConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (header, content_builder, expanded) = config.into_parts();
    let expander = gtk4::Expander::new(None);
    let header_widget = renderer.render_child(header.build(), env);
    expander.set_label_widget(Some(&header_widget));

    let syncing = Rc::new(Cell::new(false));
    let built = Rc::new(Cell::new(false));
    let env_clone = env.clone();
    let ensure_content = Rc::new({
        let expander = expander.clone();
        let built = Rc::clone(&built);
        move || {
            if !built.replace(true) {
                let mut child_renderer = GtkRenderer::new();
                let child = child_renderer.render_child(content_builder.build(), &env_clone);
                expander.set_child(Some(&child));
            }
        }
    });

    let (initial_expanded, guard) = subscribe_then_get(&expanded, {
        let expander = expander.clone();
        let syncing = Rc::clone(&syncing);
        let ensure_content = Rc::clone(&ensure_content);
        move |ctx| {
            let is_expanded = ctx.into_value();
            let expander = expander.clone();
            let syncing = Rc::clone(&syncing);
            let ensure_content = Rc::clone(&ensure_content);
            glib::idle_add_local_once(move || {
                if is_expanded {
                    ensure_content();
                }
                syncing.set(true);
                expander.set_expanded(is_expanded);
                syncing.set(false);
            });
        }
    });

    if initial_expanded {
        ensure_content();
    }
    syncing.set(true);
    expander.set_expanded(initial_expanded);
    syncing.set(false);

    expander.connect_expanded_notify({
        let expanded = expanded.clone();
        let syncing = Rc::clone(&syncing);
        let ensure_content = Rc::clone(&ensure_content);
        move |exp| {
            if syncing.get() {
                return;
            }
            let is_expanded = exp.is_expanded();
            if is_expanded {
                ensure_content();
            }
            if expanded.snapshot() != is_expanded {
                expanded.set(is_expanded);
            }
        }
    });

    store_watcher_guard(&expander, Box::new(guard));
    expander.upcast()
}

#[cfg(waterui_feature = "calendar")]
pub(crate) fn render_calendar<C: ChildView<GtkRenderer>>(
    config: waterui_form::calendar::CalendarConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let root = gtk4::Box::new(Orientation::Vertical, 6);
    let label = renderer.render_child(config.label().build(), env);
    root.append(&label);

    let clamp_guard = config.watch_range_clamp();
    let calendar = gtk4::Calendar::new();
    let apply_date = |calendar: &gtk4::Calendar, date: waterui_form::picker::date::Date| {
        if let Ok(dt) = glib::DateTime::from_local(
            i32::from(date.year()),
            i32::from(date.month()),
            i32::from(date.day()),
            0,
            0,
            0.0,
        ) {
            calendar.select_day(&dt);
        }
    };

    let syncing = Rc::new(Cell::new(false));
    let value = config.value().clone();
    let (initial, value_guard) = subscribe_then_get(&value, {
        let calendar = calendar.clone();
        let syncing = Rc::clone(&syncing);
        move |ctx| {
            let date = ctx.into_value();
            let calendar = calendar.clone();
            let syncing = Rc::clone(&syncing);
            glib::idle_add_local_once(move || {
                syncing.set(true);
                apply_date(&calendar, date);
                syncing.set(false);
            });
        }
    });
    syncing.set(true);
    apply_date(&calendar, initial);
    syncing.set(false);

    calendar.connect_day_selected({
        let value = value.clone();
        let syncing = Rc::clone(&syncing);
        move |cal| {
            if syncing.get() {
                return;
            }
            let selected = cal.date();
            if let (Ok(year), Ok(month), Ok(day)) = (
                i16::try_from(selected.year()),
                i8::try_from(selected.month()),
                i8::try_from(selected.day_of_month()),
            ) && let Ok(date) = waterui_form::picker::date::Date::new(year, month, day)
            {
                value.set(date);
            }
        }
    });

    root.append(&calendar);
    store_watcher_guards(&root, vec![clamp_guard, Box::new(value_guard)]);
    root.upcast()
}

pub(crate) fn render_pager<C: ChildView<GtkRenderer>>(
    config: PagerConfig<C>,
    env: &Environment,
    _renderer: &mut GtkRenderer,
) -> Widget {
    let (selection, pages, show_page_indicator) = config.into_parts();
    let pages = SharedAnyViews::from(pages);
    let container = gtk4::Box::new(Orientation::Vertical, 6);
    container.set_hexpand(true);
    container.set_vexpand(true);

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    container.append(&stack);

    if show_page_indicator {
        let switcher = gtk4::StackSwitcher::new();
        switcher.set_stack(Some(&stack));
        switcher.set_halign(Align::Center);
        container.append(&switcher);
    }

    let syncing = Rc::new(Cell::new(false));
    let rebuild_pages = Rc::new({
        let stack = stack.clone();
        let pages = pages.clone();
        let selection = selection.clone();
        let env = env.clone();
        let syncing = Rc::clone(&syncing);
        move || {
            syncing.set(true);
            while let Some(child) = stack.first_child() {
                stack.remove(&child);
            }
            let snapshot = pages.snapshot();
            let count = snapshot.len();
            let mut page_renderer = GtkRenderer::new();
            for index in 0..count {
                if let (Some(id), Some(page_view)) =
                    (snapshot.get_id(index), snapshot.get_view(index))
                {
                    let name = i32::from(id).to_string();
                    let widget = page_renderer.render_child(page_view, &env);
                    stack.add_named(&widget, Some(&name));
                }
            }
            let selected_name = i32::from(selection.snapshot()).to_string();
            if stack.child_by_name(&selected_name).is_some() {
                stack.set_visible_child_name(&selected_name);
            }
            syncing.set(false);
        }
    });

    rebuild_pages();

    stack.connect_visible_child_name_notify({
        let selection = selection.clone();
        let pages = pages.clone();
        let syncing = Rc::clone(&syncing);
        move |stack| {
            if syncing.get() {
                return;
            }
            let Some(name) = stack.visible_child_name() else {
                return;
            };
            let Ok(raw_id) = name.parse::<i32>() else {
                return;
            };
            let snapshot = pages.snapshot();
            for index in 0..snapshot.len() {
                if let Some(id) = snapshot.get_id(index)
                    && i32::from(id) == raw_id
                {
                    if selection.snapshot() != id {
                        selection.set(id);
                    }
                    break;
                }
            }
        }
    });

    let pages_guard = pages.watch(.., {
        let rebuild_pages = Rc::clone(&rebuild_pages);
        move |_, _| {
            let rebuild_pages = Rc::clone(&rebuild_pages);
            glib::idle_add_local_once(move || rebuild_pages());
        }
    });

    let (_, selection_guard) = subscribe_then_get(&selection, {
        let stack = stack.clone();
        let syncing = Rc::clone(&syncing);
        move |ctx| {
            let id = ctx.into_value();
            let stack = stack.clone();
            let syncing = Rc::clone(&syncing);
            glib::idle_add_local_once(move || {
                let name = i32::from(id).to_string();
                if stack.child_by_name(&name).is_some() {
                    syncing.set(true);
                    stack.set_visible_child_name(&name);
                    syncing.set(false);
                }
            });
        }
    });

    store_watcher_guards(
        &container,
        vec![Box::new(pages_guard), Box::new(selection_guard)],
    );
    container.upcast()
}

pub(crate) fn render_resizable_split<C: ChildView<GtkRenderer>>(
    config: ResizableSplitConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (orientation, _divider_style, dividers, panes) = config.into_parts();
    let gtk_orientation = match orientation {
        SplitOrientation::Horizontal => Orientation::Horizontal,
        SplitOrientation::Vertical => Orientation::Vertical,
    };

    let mut pane_widgets: Vec<Widget> = panes
        .into_iter()
        .map(|slot| renderer.render_child(slot.content, env))
        .collect();

    if pane_widgets.is_empty() {
        return gtk4::Box::new(gtk_orientation, 0).upcast();
    }
    if pane_widgets.len() == 1 {
        return pane_widgets.pop().expect("single pane exists");
    }

    let mut iter = pane_widgets.into_iter().rev();
    let mut current = iter.next().expect("at least two panes");
    let mut paneds = Vec::new();
    for widget in iter {
        let paned = gtk4::Paned::new(gtk_orientation);
        paned.set_hexpand(true);
        paned.set_vexpand(true);
        paned.set_start_child(Some(&widget));
        paned.set_end_child(Some(&current));
        paned.set_resize_start_child(true);
        paned.set_resize_end_child(true);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        paneds.push(paned.clone());
        current = paned.upcast();
    }

    // Keep divider binding observed on the root widget so external updates
    // remain wired if needed.
    if let Some(root_paned) = paneds.last().cloned() {
        let (_, guard) = subscribe_then_get(&dividers, {
            let root_paned = root_paned.clone();
            move |ctx| {
                let fractions = ctx.into_value();
                if let Some(&first) = fractions.first() {
                    let root_paned = root_paned.clone();
                    glib::idle_add_local_once(move || {
                        let extent = match gtk_orientation {
                            Orientation::Horizontal => root_paned.width(),
                            Orientation::Vertical => root_paned.height(),
                            _ => 0,
                        };
                        if extent > 0 {
                            #[allow(
                                clippy::cast_possible_truncation,
                                clippy::cast_precision_loss,
                                reason = "GTK paned position is integer logical pixels"
                            )]
                            let pos = (extent as f32 * first.clamp(0.0, 1.0)).round() as i32;
                            root_paned.set_position(pos);
                        }
                    });
                }
            }
        });
        store_watcher_guard(&root_paned, Box::new(guard));
    }

    current
}

#[cfg(waterui_feature = "list")]
pub(crate) fn render_list_row<C: ChildView<GtkRenderer>>(
    config: waterui_controls::list::ListRowConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let (label, value, layout, value_color) = config.into_parts();
    let label_widget = renderer.render_child(label.build(), env);
    let value_widget = render_text(value.resolve(env), env, renderer);

    if let Some(color) = value_color {
        let scoped = ScopedCss::attach(
            &value_widget,
            "waterui-list-row-value",
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let color_signal = color.resolve(env);
        let (initial, guard) = subscribe_then_get(&color_signal, {
            let scoped = scoped.clone();
            move |ctx| {
                let resolved = ctx.into_value();
                let scoped = scoped.clone();
                glib::idle_add_local_once(move || {
                    let css = crate::util::resolved_color_to_css_rgba(resolved);
                    scoped.set_declarations(&format!("color: {css};"));
                });
            }
        });
        let css = crate::util::resolved_color_to_css_rgba(initial);
        scoped.set_declarations(&format!("color: {css};"));
        store_watcher_guard(&value_widget, Box::new(guard));
    }

    let container = match layout {
        waterui_controls::list::RowLayout::Inline => {
            let row = gtk4::Box::new(Orientation::Horizontal, 8);
            label_widget.set_hexpand(true);
            label_widget.set_halign(Align::Start);
            value_widget.set_halign(Align::End);
            row.append(&label_widget);
            row.append(&value_widget);
            row
        }
        waterui_controls::list::RowLayout::Detail => {
            let col = gtk4::Box::new(Orientation::Vertical, 2);
            label_widget.set_halign(Align::Start);
            value_widget.set_halign(Align::Start);
            col.append(&label_widget);
            col.append(&value_widget);
            col
        }
        _ => {
            let row = gtk4::Box::new(Orientation::Horizontal, 8);
            label_widget.set_hexpand(true);
            label_widget.set_halign(Align::Start);
            value_widget.set_halign(Align::End);
            row.append(&label_widget);
            row.append(&value_widget);
            row
        }
    };
    container.set_hexpand(true);
    container.upcast()
}

#[cfg(waterui_feature = "table")]
pub(crate) fn render_table<C: ChildView<GtkRenderer>>(
    config: waterui_controls::table::TableConfig<C>,
    env: &Environment,
    renderer: &mut GtkRenderer,
) -> Widget {
    let root = gtk4::Box::new(Orientation::Vertical, 4);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let config = Rc::new(config);

    // Header row
    let header_row = gtk4::Box::new(Orientation::Horizontal, 8);
    header_row.set_homogeneous(true);
    for (col_idx, column) in config.columns().iter().enumerate() {
        let label_widget = render_text(column.label().resolve(env), env, renderer);
        if column.is_sortable() {
            let btn = gtk4::Button::new();
            btn.set_has_frame(false);
            btn.set_child(Some(&label_widget));
            let config = Rc::clone(&config);
            btn.connect_clicked(move |_| config.toggle_sort(col_idx));
            header_row.append(&btn);
        } else {
            header_row.append(&label_widget);
        }
    }
    root.append(&header_row);

    let list_box = gtk4::ListBox::new();
    match config.selection() {
        waterui_controls::table::TableSelection::None => {
            list_box.set_selection_mode(gtk4::SelectionMode::None);
        }
        waterui_controls::table::TableSelection::Single(_) => {
            list_box.set_selection_mode(gtk4::SelectionMode::Single);
        }
        waterui_controls::table::TableSelection::Multiple(_) => {
            list_box.set_selection_mode(gtk4::SelectionMode::Multiple);
        }
    }

    let rebuild_rows = Rc::new({
        let list_box = list_box.clone();
        let config = Rc::clone(&config);
        let env = env.clone();
        move || {
            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }
            let snapshot = config.rows().snapshot();
            let mut row_renderer = GtkRenderer::new();
            for index in 0..snapshot.len() {
                if let Some(row) = snapshot.get_view(index) {
                    let row_box = gtk4::Box::new(Orientation::Horizontal, 8);
                    row_box.set_homogeneous(true);
                    for cell in row.into_cells() {
                        let cell_widget = row_renderer.render_child(cell, &env);
                        row_box.append(&cell_widget);
                    }
                    let list_row = gtk4::ListBoxRow::new();
                    list_row.set_child(Some(&row_box));
                    list_box.append(&list_row);
                }
            }
        }
    });

    rebuild_rows();

    let rows_guard = config.rows().watch(.., {
        let rebuild_rows = Rc::clone(&rebuild_rows);
        move |_, _| {
            let rebuild_rows = Rc::clone(&rebuild_rows);
            glib::idle_add_local_once(move || rebuild_rows());
        }
    });

    let scroller = gtk4::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&list_box)
        .build();
    root.append(&scroller);
    store_watcher_guard(&root, Box::new(rows_guard));
    root.upcast()
}

mod report_size_imp {
    use std::cell::RefCell;

    use gtk4::Widget;
    use gtk4::prelude::*;
    use gtk4::subclass::prelude::*;
    use waterui_core::layout::Size;
    use waterui_layout::report_size::ReportSize;

    #[derive(Debug, Default)]
    pub struct WuiReportSize {
        pub reporter: RefCell<Option<ReportSize>>,
        pub child: RefCell<Option<Widget>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WuiReportSize {
        const NAME: &'static str = "WuiReportSize";
        type Type = super::WuiReportSize;
        type ParentType = Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for WuiReportSize {
        fn dispose(&self) {
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for WuiReportSize {
        #[allow(
            clippy::cast_precision_loss,
            reason = "GTK allocated sizes are integer logical pixels"
        )]
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if let Some(reporter) = self.reporter.borrow().as_ref() {
                reporter.report(Size::new(width as f32, height as f32));
            }
        }
    }
}

glib::wrapper! {
    /// A transparent wrapper that reports its allocated size to a `ReportSize` binding.
    pub(crate) struct WuiReportSize(ObjectSubclass<report_size_imp::WuiReportSize>)
        @extends Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl WuiReportSize {
    pub(crate) fn new(reporter: waterui_layout::report_size::ReportSize, child: &Widget) -> Self {
        let widget: Self = glib::Object::new();
        widget.set_halign(Align::Fill);
        widget.set_valign(Align::Fill);
        *widget.imp().reporter.borrow_mut() = Some(reporter);
        child.set_parent(&widget);
        *widget.imp().child.borrow_mut() = Some(child.clone());
        transparent_to_content(widget.upcast_ref(), child);
        widget
    }
}

#[cfg(waterui_feature = "dialog")]
pub(crate) fn attach_dialog(
    widget: Widget,
    dialog: waterui_controls::dialog::Dialog,
    env: &Environment,
) -> Widget {
    let dialog = Rc::new(dialog);
    let env = env.clone();
    let active = Rc::new(Cell::new(false));
    let present = Rc::new({
        let widget = widget.clone();
        let dialog = Rc::clone(&dialog);
        let env = env.clone();
        let active = Rc::clone(&active);
        move || {
            if active.replace(true) {
                return;
            }
            let title = dialog.title().resolve(&env).content().snapshot().to_plain();
            let detail = dialog
                .message_text()
                .map(|msg| msg.resolve(&env).content().snapshot().to_plain());
            let actions = dialog.resolved_actions();
            let labels: Vec<String> = actions
                .iter()
                .map(|a| {
                    a.title()
                        .resolve(&env)
                        .content()
                        .snapshot()
                        .to_plain()
                        .to_string()
                })
                .collect();
            let button_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let cancel_idx = actions
                .iter()
                .position(|a| a.role() == Some(waterui_controls::button::ButtonRole::Cancel))
                .and_then(|i| i32::try_from(i).ok())
                .unwrap_or(-1);

            let alert = gtk4::AlertDialog::builder()
                .message(title.as_str())
                .buttons(button_refs)
                .cancel_button(cancel_idx)
                .modal(true)
                .build();
            if let Some(detail) = detail {
                alert.set_detail(detail.as_str());
            }

            let parent = widget
                .root()
                .and_then(|root| root.downcast::<gtk4::Window>().ok());
            let dialog_cb = Rc::clone(&dialog);
            let env_cb = env.clone();
            let active_cb = Rc::clone(&active);
            alert.choose(
                parent.as_ref(),
                None::<&gtk4::gio::Cancellable>,
                move |result| {
                    active_cb.set(false);
                    match result {
                        Ok(choice) => {
                            if let Ok(index) = usize::try_from(choice)
                                && let Some(action) = actions.get(index)
                            {
                                dialog_cb.run_action(action, &env_cb);
                            } else {
                                dialog_cb.run_cancel(&env_cb);
                            }
                        }
                        Err(_) => dialog_cb.run_cancel(&env_cb),
                    }
                },
            );
        }
    });

    let (initial, guard) = subscribe_then_get(dialog.is_presented(), {
        let present = Rc::clone(&present);
        move |ctx| {
            if ctx.into_value() {
                let present = Rc::clone(&present);
                glib::idle_add_local_once(move || present());
            }
        }
    });
    if initial {
        let present = Rc::clone(&present);
        glib::idle_add_local_once(move || present());
    }
    store_watcher_guard(&widget, Box::new(guard));
    widget
}

pub(crate) fn attach_sheet<S: ChildView<GtkRenderer>>(
    widget: Widget,
    sheet: Sheet<S>,
    env: &Environment,
) -> Widget {
    let sheet = Rc::new(sheet);
    let env = env.clone();
    let window_slot: Rc<RefCell<Option<gtk4::Window>>> = Rc::new(RefCell::new(None));

    let sync = Rc::new({
        let widget = widget.clone();
        let sheet = Rc::clone(&sheet);
        let env = env.clone();
        let window_slot = Rc::clone(&window_slot);
        move |presented: bool| {
            if presented {
                if window_slot.borrow().is_some() {
                    return;
                }
                let win = gtk4::Window::new();
                win.set_modal(true);
                if let Some(parent) = widget
                    .root()
                    .and_then(|root| root.downcast::<gtk4::Window>().ok())
                {
                    win.set_transient_for(Some(&parent));
                }
                if let Some(label) = sheet.accessible_label() {
                    let title = label.resolve(&env).content().snapshot().to_plain();
                    win.set_title(Some(title.as_str()));
                }
                let child_env = env.extending(sheet.dismiss_handle());
                let mut child_renderer = GtkRenderer::new();
                let content = child_renderer.render_child(sheet.build_content(), &child_env);
                win.set_child(Some(&content));

                let sheet_close = Rc::clone(&sheet);
                let env_close = env.clone();
                let window_slot_close = Rc::clone(&window_slot);
                win.connect_close_request(move |_| {
                    if !sheet_close.is_dismissible() && sheet_close.is_presented().snapshot() {
                        return glib::Propagation::Stop;
                    }
                    window_slot_close.borrow_mut().take();
                    if sheet_close.is_presented().snapshot() {
                        sheet_close.run_user_dismiss(&env_close);
                    }
                    glib::Propagation::Proceed
                });

                *window_slot.borrow_mut() = Some(win.clone());
                win.present();
            } else if let Some(win) = window_slot.borrow_mut().take() {
                win.close();
            }
        }
    });

    let (initial, guard) = subscribe_then_get(sheet.is_presented(), {
        let sync = Rc::clone(&sync);
        move |ctx| {
            let presented = ctx.into_value();
            let sync = Rc::clone(&sync);
            glib::idle_add_local_once(move || sync(presented));
        }
    });
    if initial {
        let sync = Rc::clone(&sync);
        glib::idle_add_local_once(move || sync(true));
    }
    store_watcher_guard(&widget, Box::new(guard));
    widget
}

#[cfg(waterui_feature = "snackbar")]
pub(crate) fn attach_snackbar_host<S: ChildView<GtkRenderer>>(
    content: Widget,
    config: waterui_controls::snackbar::SnackbarHostConfig<S>,
    env: &Environment,
) -> Widget {
    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&content));
    transparent_to_content(overlay.upcast_ref(), &content);

    let top_box = gtk4::Box::new(Orientation::Vertical, 6);
    top_box.set_halign(Align::Center);
    top_box.set_valign(Align::Start);
    top_box.set_margin_top(12);
    overlay.add_overlay(&top_box);

    let bottom_box = gtk4::Box::new(Orientation::Vertical, 6);
    bottom_box.set_halign(Align::Center);
    bottom_box.set_valign(Align::End);
    bottom_box.set_margin_bottom(12);
    overlay.add_overlay(&bottom_box);

    let rebuild = Rc::new({
        let top_box = top_box.clone();
        let bottom_box = bottom_box.clone();
        let env = env.clone();
        move |items: Vec<waterui_controls::snackbar::SnackbarPresentation<S>>| {
            while let Some(child) = top_box.first_child() {
                top_box.remove(&child);
            }
            while let Some(child) = bottom_box.first_child() {
                bottom_box.remove(&child);
            }
            let mut item_renderer = GtkRenderer::new();
            for item in items {
                let row = gtk4::Box::new(Orientation::Horizontal, 8);
                row.add_css_class("osd");
                row.set_margin_start(12);
                row.set_margin_end(12);
                if let Some(icon) = item.icon() {
                    let icon_widget = item_renderer.render_child(icon.build(), &env);
                    row.append(&icon_widget);
                }
                let msg = render_text(item.message().resolve(&env), &env, &mut item_renderer);
                row.append(&msg);
                if let Some(action) = item.action() {
                    let label = action
                        .label()
                        .semantic_text()
                        .resolve(&env)
                        .content()
                        .snapshot()
                        .to_plain();
                    let btn = gtk4::Button::with_label(label.as_str());
                    let item_action = item.clone();
                    let env_action = env.clone();
                    btn.connect_clicked(move |_| item_action.trigger_action(&env_action));
                    row.append(&btn);
                }
                if item.closeable() {
                    let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
                    close_btn.add_css_class("flat");
                    let item_close = item.clone();
                    close_btn.connect_clicked(move |_| item_close.close());
                    row.append(&close_btn);
                }
                if item.position().is_top() {
                    top_box.append(&row);
                } else {
                    bottom_box.append(&row);
                }
            }
        }
    });

    let (initial, guard) = subscribe_then_get(config.presentations(), {
        let rebuild = Rc::clone(&rebuild);
        move |ctx| {
            let items = ctx.into_value();
            let rebuild = Rc::clone(&rebuild);
            glib::idle_add_local_once(move || rebuild(items));
        }
    });
    rebuild(initial);
    store_watcher_guard(&overlay, Box::new(guard));
    overlay.upcast()
}
