use crate::engine::{self, Bubble, Preview};
use crate::window::{Window, icon_image, network_words, plain_row};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

pub(crate) fn dialog_page(
    title: &str,
    action: &str,
    column: &gtk::Box,
) -> (adw::Dialog, gtk::Button) {
    let cancel = gtk::Button::with_label("Cancel");
    let go = gtk::Button::with_label(action);
    go.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&go);
    column.set_margin_top(18);
    column.set_margin_bottom(24);
    column.set_margin_start(16);
    column.set_margin_end(16);
    let clamp = adw::Clamp::builder()
        .maximum_size(520)
        .child(column)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scrolled));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(560)
        .content_height(660)
        .child(&view)
        .build();
    let weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    (dialog, go)
}

pub(crate) fn open(owner: &Rc<Window>, bubble: &Bubble) {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 24);
    let top = gtk::Box::new(gtk::Orientation::Vertical, 12);
    top.append(&icon_image(&bubble.icon, 72));
    let words = gtk::Label::builder()
        .label(
            "Its files, sign-ins and settings are copied.\nThe bubblejail original is not changed.",
        )
        .justify(gtk::Justification::Center)
        .wrap(true)
        .build();
    words.add_css_class("dim-label");
    top.append(&words);
    column.append(&top);

    let keeps = adw::PreferencesGroup::builder().title("It keeps").build();
    let network = plain_row("Internet", "…");
    let folders = plain_row("Folders", "…");
    let size = plain_row("Size", "…");
    for row in [&network, &folders, &size] {
        keeps.add(row);
    }
    column.append(&keeps);
    let left = adw::PreferencesGroup::builder()
        .title("It does not keep")
        .visible(false)
        .build();
    column.append(&left);

    let after = adw::PreferencesGroup::builder()
        .title("After moving")
        .build();
    let old = adw::SwitchRow::builder()
        .title("Hide the bubblejail entry")
        .subtitle("So the old one is not opened by mistake")
        .active(true)
        .build();
    let installed = adw::SwitchRow::builder()
        .subtitle("It stays installed, only its menu entry is hidden")
        .active(true)
        .use_markup(false)
        .build();
    installed.set_title(&format!("Hide the normal {}", bubble.title));
    after.add(&old);
    after.add(&installed);
    column.append(&after);

    let (dialog, go) = dialog_page(&format!("Move {}", bubble.title), "Move", &column);
    go.set_sensitive(false);

    let engine = owner.engine.clone();
    let candidate = bubble.candidate.clone();
    let ready = go.clone();
    let weak = Rc::downgrade(owner);
    glib::spawn_future_local(async move {
        let found = gio::spawn_blocking(move || engine.preview(&candidate)).await;
        match found {
            Ok(Ok(preview)) => {
                fill(&preview, &network, &folders, &size, &left);
                ready.set_sensitive(preview.fits);
            }
            Ok(Err(reason)) => {
                if let Some(owner) = weak.upgrade() {
                    owner.failure("Its settings cannot be read", &reason);
                }
            }
            Err(_) => {}
        }
    });

    let bubble = bubble.clone();
    let closing = dialog.clone();
    go.connect_clicked(on!(owner, |owner, go| {
        go.set_sensitive(false);
        go.set_label("Moving…");
        closing.set_can_close(false);
        let candidate = bubble.candidate.clone();
        let (hide_old, hide_installed) = (old.is_active(), installed.is_active());
        let (title, dialog) = (bubble.title.clone(), closing.clone());
        owner.work(
            move |engine| engine.adopt(&candidate, hide_old, hide_installed),
            move |owner, done| {
                dialog.force_close();
                match done {
                    Ok(name) => {
                        owner.toast(&format!("{title} was moved"));
                        owner.open_when_listed(name);
                    }
                    Err(reason) => owner.failure(&format!("{title} was not moved"), &reason),
                }
            },
        );
    }));
    dialog.present(Some(owner.parent()));
}

fn fill(
    preview: &Preview,
    network: &adw::ActionRow,
    folders: &adw::ActionRow,
    size: &adw::ActionRow,
    left: &adw::PreferencesGroup,
) {
    network.set_subtitle(network_words(preview.network));
    folders.set_subtitle(&if preview.folders.is_empty() {
        "None".to_owned()
    } else {
        preview.folders.join(", ")
    });
    let bytes = engine::size_words(preview.bytes);
    size.set_subtitle(&match (preview.shared, preview.fits) {
        (true, _) => format!("{bytes}, shares disk space with the original"),
        (false, true) => format!("{bytes}, the copy needs as much space again"),
        (false, false) => format!("{bytes}, there is not enough free space for a copy"),
    });
    for line in &preview.left_behind {
        left.add(&plain_row(line, ""));
    }
    left.set_visible(!preview.left_behind.is_empty());
}
