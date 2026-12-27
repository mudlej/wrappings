use crate::engine::{App, Creation};
use crate::settings::{network_row, select_network, selected_network};
use crate::takeover::dialog_page;
use crate::window::{Window, icon_image, plain_row};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

pub(crate) fn open(owner: &Rc<Window>) {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 18);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search installed apps")
        .build();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    list.add_css_class("navigation-sidebar");
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(270)
        .max_content_height(270)
        .child(&list)
        .build();
    let frame = gtk::Frame::builder().child(&scrolled).build();
    let empty = gtk::Label::new(Some("Looking for apps…"));
    empty.add_css_class("dim-label");
    empty.set_margin_top(24);
    list.set_placeholder(Some(&empty));

    let title = adw::EntryRow::builder().title("Name").build();
    let network = network_row("Internet");
    let hide = adw::SwitchRow::builder()
        .title("Hide the normal app")
        .subtitle("So it is not opened by mistake. It stays installed")
        .use_markup(false)
        .active(true)
        .build();
    let choices = adw::PreferencesGroup::new();
    choices.add(&title);
    choices.add(&network);
    choices.add(&hide);
    choices.set_sensitive(false);
    column.append(&search);
    column.append(&frame);
    column.append(&choices);

    let (dialog, go) = dialog_page("New Sandbox", "Create", &column);
    go.set_sensitive(false);
    let apps: Rc<RefCell<Vec<App>>> = Rc::default();

    let engine = owner.engine.clone();
    let (filled, rows) = (apps.clone(), list.clone());
    glib::spawn_future_local(async move {
        let found = gio::spawn_blocking(move || engine.apps())
            .await
            .unwrap_or_default();
        for app in &found {
            let row = plain_row(
                &app.name,
                if app.has_preset() {
                    "Has a ready-made setup"
                } else {
                    ""
                },
            );
            row.add_prefix(&icon_image(&app.icon, 32));
            rows.append(&row);
        }
        empty.set_label("No app matches");
        filled.replace(found);
    });

    let wanted = search.clone();
    let filtered = apps.clone();
    list.set_filter_func(move |row| {
        let text = wanted.text().to_lowercase();
        text.trim().is_empty()
            || at(&filtered, row).is_none_or(|app| app.name.to_lowercase().contains(text.trim()))
    });
    let rows = list.clone();
    search.connect_search_changed(move |_| rows.invalidate_filter());

    let chosen = apps.clone();
    let (name, reach, hiding, ready) = (title.clone(), network.clone(), hide.clone(), go.clone());
    list.connect_row_selected(move |_, row| {
        let Some(app) = row.and_then(|row| at(&chosen, row)) else {
            return;
        };
        name.set_text(&app.name);
        select_network(&reach, app.network);
        hiding.set_title(&format!("Hide the normal {}", app.name));
        choices.set_sensitive(true);
        ready.set_sensitive(true);
    });
    let ready = go.clone();
    let rows = list.clone();
    title.connect_changed(move |title| {
        ready.set_sensitive(!title.text().trim().is_empty() && rows.selected_row().is_some());
    });

    let closing = dialog.clone();
    go.connect_clicked(on!(owner, |owner, go| {
        let Some(app) = list.selected_row().and_then(|row| at(&apps, &row)) else {
            return;
        };
        go.set_sensitive(false);
        closing.set_can_close(false);
        let wanted = Creation {
            app,
            title: title.text().trim().to_owned(),
            network: selected_network(&network),
            hide_installed: hide.is_active(),
        };
        let (shown, dialog) = (wanted.title.clone(), closing.clone());
        owner.work(
            move |engine| engine.create(&wanted),
            move |owner, done| {
                dialog.force_close();
                match done {
                    Ok(name) => owner.open_when_listed(name),
                    Err(reason) => owner.failure(&format!("{shown} was not created"), &reason),
                }
            },
        );
    }));
    dialog.present(Some(owner.parent()));
    search.grab_focus();
}

fn at(apps: &Rc<RefCell<Vec<App>>>, row: &gtk::ListBoxRow) -> Option<App> {
    let index = usize::try_from(row.index()).ok()?;
    apps.borrow().get(index).cloned()
}
