use crate::create;
use crate::engine::{Bubble, Engine, Sandbox, Snapshot};
use crate::settings::Settings;
use crate::takeover;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use wrappings_core::config::NetworkMode;
use wrappings_core::name::InstanceName;

const REFRESH: Duration = Duration::from_secs(2);

pub(crate) struct Window {
    pub(crate) engine: Arc<Engine>,
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    pages: adw::NavigationView,
    list: gtk::Box,
    shown: RefCell<Option<Snapshot>>,
    settings: RefCell<Option<Rc<Settings>>>,
    working: Cell<u32>,
    changes: Cell<u64>,
}

pub(crate) fn plain_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row
}

pub(crate) fn icon_image(icon: &str, size: i32) -> gtk::Image {
    let image = if icon.starts_with('/') {
        gtk::Image::from_file(Path::new(icon))
    } else {
        gtk::Image::from_icon_name(icon)
    };
    image.set_pixel_size(size);
    image
}

pub(crate) fn network_words(mode: NetworkMode) -> &'static str {
    match mode {
        NetworkMode::Full => "Internet and local network",
        NetworkMode::Isolated => "Internet",
        NetworkMode::None => "No internet",
    }
}

fn round_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("circular");
    button
}

fn state_words(sandbox: &Sandbox) -> String {
    let Some(config) = &sandbox.config else {
        return "Its settings cannot be read".to_owned();
    };
    if sandbox.problem.is_some() && !sandbox.running {
        return "Needs attention".to_owned();
    }
    let folders = config.filesystem.read_write.len() + config.filesystem.read_only.len();
    let folders = match folders {
        0 => "No folders".to_owned(),
        1 => "1 folder".to_owned(),
        many => format!("{many} folders"),
    };
    let state = if sandbox.running { "Running" } else { "Closed" };
    format!(
        "{state} · {} · {folders}",
        network_words(config.network.mode)
    )
}

impl Window {
    pub(crate) fn open(app: &adw::Application, engine: &Arc<Engine>, report: bool) -> Rc<Self> {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 24);
        list.set_margin_top(18);
        list.set_margin_bottom(24);
        list.set_margin_start(16);
        list.set_margin_end(16);
        let clamp = adw::Clamp::builder().maximum_size(640).child(&list).build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();

        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.set_tooltip_text(Some("New sandbox"));
        let header = adw::HeaderBar::new();
        header.pack_start(&add);
        let menu = gio::Menu::new();
        menu.append(Some("About Wrappings"), Some("win.about"));
        let more = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text("Menu")
            .build();
        header.pack_end(&more);
        let main = adw::ToolbarView::new();
        main.add_top_bar(&header);
        main.set_content(Some(&scrolled));

        let pages = adw::NavigationView::new();
        pages.add(&adw::NavigationPage::new(&main, "Wrappings"));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&pages));
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Wrappings")
            .default_width(760)
            .default_height(720)
            .width_request(360)
            .height_request(300)
            .content(&toasts)
            .build();

        let this = Rc::new(Self {
            engine: engine.clone(),
            window,
            toasts,
            pages,
            list,
            shown: RefCell::new(None),
            settings: RefCell::new(None),
            working: Cell::new(0),
            changes: Cell::new(0),
        });

        add.connect_clicked(on!(&this, |this, _| create::open(&this)));
        this.pages.connect_popped(on!(&this, |this, _, _| {
            this.settings.replace(None);
        }));
        let about = gio::SimpleAction::new("about", None);
        about.connect_activate(on!(&this, |this, _, _| {
            let about = adw::AboutDialog::builder()
                .application_name("Wrappings")
                .application_icon(crate::APP_ID)
                .version(env!("CARGO_PKG_VERSION"))
                .comments("Runs apps in sandboxes and lets you choose what each one can reach.")
                .build();
            about.present(Some(&this.window));
        }));
        this.window.add_action(&about);
        crate::computer::attach(&this, &main, &menu, report);

        this.refresh();
        let weak = Rc::downgrade(&this);
        glib::timeout_add_local(REFRESH, move || match weak.upgrade() {
            Some(this) => {
                if this.window.is_visible() && !this.window.is_suspended() {
                    this.refresh();
                }
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        this.window.present();
        this
    }

    pub(crate) fn present(&self) {
        self.window.present();
    }

    pub(crate) fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }

    pub(crate) fn restart(&self, arguments: &[&str]) {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(self.engine.window_program())
            .args(arguments)
            .exec();
        self.failure("Wrappings could not restart", &error.to_string());
    }

    pub(crate) fn parent(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub(crate) fn toast(&self, message: &str) {
        let toast = adw::Toast::builder()
            .use_markup(false)
            .title(message)
            .timeout(6)
            .build();
        self.toasts.add_toast(toast);
    }

    pub(crate) fn failure(&self, heading: &str, reason: &str) {
        let dialog = adw::AlertDialog::new(Some(heading), None);
        dialog.set_body(reason);
        dialog.add_response("close", "Close");
        dialog.set_close_response("close");
        dialog.present(Some(&self.window));
    }

    pub(crate) fn refresh(self: &Rc<Self>) {
        if self.working.get() > 0 {
            return;
        }
        let engine = self.engine.clone();
        let at = self.changes.get();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let Ok(found) = gio::spawn_blocking(move || engine.snapshot()).await else {
                return;
            };
            if this.changes.get() == at && this.working.get() == 0 {
                this.show(found);
            }
        });
    }

    pub(crate) fn work<T: Send + 'static>(
        self: &Rc<Self>,
        job: impl FnOnce(&Engine) -> Result<T, String> + Send + 'static,
        then: impl FnOnce(&Rc<Self>, Result<T, String>) + 'static,
    ) {
        self.working.set(self.working.get() + 1);
        self.changes.set(self.changes.get() + 1);
        let engine = self.engine.clone();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(move || job(&engine))
                .await
                .unwrap_or_else(|_| Err("Something went wrong inside Wrappings".to_owned()));
            this.working.set(this.working.get() - 1);
            then(&this, done);
            this.shown.replace(None);
            this.refresh();
        });
    }

    pub(crate) fn start(self: &Rc<Self>, name: &InstanceName, title: &str) {
        let engine = self.engine.clone();
        let this = self.clone();
        let (name, title) = (name.clone(), title.to_owned());
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(move || engine.start(&name)).await;
            if let Ok(Err(reason)) = done {
                this.failure(&format!("{title} could not start"), &reason);
            }
            this.refresh();
        });
        let this = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(600), move || this.refresh());
    }

    pub(crate) fn stop(self: &Rc<Self>, name: &InstanceName, title: &str, again: bool) {
        let (stopping, starting, title) = (name.clone(), name.clone(), title.to_owned());
        self.work(
            move |engine| engine.stop(&stopping),
            move |this, done| match done {
                Ok(()) if again => this.start(&starting, &title),
                Ok(()) => {}
                Err(reason) => this.failure(&format!("{title} did not close"), &reason),
            },
        );
    }

    fn show(self: &Rc<Self>, found: Snapshot) {
        if self.shown.borrow().as_ref() == Some(&found) {
            return;
        }
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        if found.sandboxes.is_empty() && found.bubbles.is_empty() {
            let empty = adw::StatusPage::builder()
                .icon_name(crate::APP_ID)
                .title("No sandboxes yet")
                .description("Add an app to choose what it can reach")
                .vexpand(true)
                .build();
            self.list.append(&empty);
        }
        if !found.sandboxes.is_empty() {
            let group = adw::PreferencesGroup::builder().title("Sandboxes").build();
            for sandbox in &found.sandboxes {
                group.add(&self.sandbox_row(sandbox));
            }
            self.list.append(&group);
        }
        if !found.bubbles.is_empty() {
            let group = adw::PreferencesGroup::builder()
                .title("Still in bubblejail")
                .description("Moving makes a copy. The original stays as it is")
                .build();
            for bubble in &found.bubbles {
                group.add(&self.bubble_row(bubble));
            }
            self.list.append(&group);
        }
        let open = self.settings.borrow().clone();
        if let Some(settings) = open {
            match found
                .sandboxes
                .iter()
                .find(|sandbox| sandbox.name == *settings.name())
            {
                Some(sandbox) => settings.update(sandbox),
                None => {
                    self.pages.pop();
                }
            }
        }
        self.shown.replace(Some(found));
    }

    fn sandbox_row(self: &Rc<Self>, sandbox: &Sandbox) -> adw::ActionRow {
        let row = plain_row(&sandbox.title, &state_words(sandbox));
        row.add_prefix(&icon_image(&sandbox.icon, 40));
        let run = if sandbox.running {
            round_button("media-playback-stop-symbolic", "Close the app")
        } else {
            round_button("media-playback-start-symbolic", "Open the app")
        };
        let gear = round_button("emblem-system-symbolic", "Settings");
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("More")
            .build();
        more.add_css_class("circular");
        let menu = gio::Menu::new();
        menu.append(Some("Open Its Files"), Some("row.files"));
        menu.append(Some("Open Settings File"), Some("row.config"));
        let last = gio::Menu::new();
        last.append(Some("Delete…"), Some("row.delete"));
        menu.append_section(None, &last);
        more.set_menu_model(Some(&menu));

        let actions = gio::SimpleActionGroup::new();
        for (action, path) in [
            ("files", self.engine.paths().instance_home(&sandbox.name)),
            ("config", self.engine.paths().instance_config(&sandbox.name)),
        ] {
            let action = gio::SimpleAction::new(action, None);
            action.connect_activate(on!(self, |this, _, _| this.launch_file(&path)));
            actions.add_action(&action);
        }
        let delete = gio::SimpleAction::new("delete", None);
        delete.set_enabled(!sandbox.running);
        let gone = sandbox.clone();
        delete.connect_activate(on!(self, |this, _, _| this.ask_delete(&gone)));
        actions.add_action(&delete);
        row.insert_action_group("row", Some(&actions));

        let (name, title, running) = (sandbox.name.clone(), sandbox.title.clone(), sandbox.running);
        run.connect_clicked(on!(self, |this, button| {
            button.set_sensitive(false);
            if running {
                this.stop(&name, &title, false);
            } else {
                this.start(&name, &title);
            }
        }));
        let chosen = sandbox.name.clone();
        gear.connect_clicked(on!(self, |this, _| this.open_settings(&chosen)));
        let chosen = sandbox.name.clone();
        row.set_activatable(true);
        row.connect_activated(on!(self, |this, _| this.open_settings(&chosen)));
        for suffix in [
            run.upcast_ref::<gtk::Widget>(),
            gear.upcast_ref(),
            more.upcast_ref(),
        ] {
            row.add_suffix(suffix);
        }
        row
    }

    fn bubble_row(self: &Rc<Self>, bubble: &Bubble) -> adw::ActionRow {
        let words = if bubble.taken {
            "A sandbox with this name already exists"
        } else if bubble.running {
            "Running, close it before moving"
        } else {
            "Closed"
        };
        let row = plain_row(&bubble.title, words);
        row.add_prefix(&icon_image(&bubble.icon, 40));
        let go = gtk::Button::with_label("Move…");
        go.set_valign(gtk::Align::Center);
        go.set_sensitive(!bubble.running && !bubble.taken);
        let bubble = bubble.clone();
        go.connect_clicked(on!(self, |this, _| takeover::open(&this, &bubble)));
        row.add_suffix(&go);
        row
    }

    pub(crate) fn open_settings(self: &Rc<Self>, name: &InstanceName) {
        let sandbox = self.shown.borrow().as_ref().and_then(|shown| {
            shown
                .sandboxes
                .iter()
                .find(|held| held.name == *name)
                .cloned()
        });
        let Some(sandbox) = sandbox else {
            return;
        };
        if self.settings.borrow().is_some() {
            return;
        }
        let settings = Settings::new(self, &sandbox);
        self.pages.push(settings.page());
        self.settings.replace(Some(settings));
    }

    pub(crate) fn open_when_listed(self: &Rc<Self>, name: InstanceName) {
        let engine = self.engine.clone();
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(found) = gio::spawn_blocking(move || engine.snapshot()).await {
                this.show(found);
                this.open_settings(&name);
                glib::timeout_add_local_once(Duration::from_millis(400), move || {
                    if let Some(settings) = this.settings.borrow().as_ref() {
                        settings.rest_focus();
                    }
                });
            }
        });
    }

    pub(crate) fn launch_file(&self, path: &Path) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
        launcher.launch(Some(&self.window), gio::Cancellable::NONE, |_| {});
    }

    fn ask_delete(self: &Rc<Self>, sandbox: &Sandbox) {
        let body = if sandbox.original.as_ref().is_some_and(|path| path.is_dir()) {
            "Its files and settings go to the trash, and its hidden menu entries come back. The bubblejail original stays."
        } else {
            "Its files, sign-ins and settings go to the trash, and the hidden menu entry comes back."
        };
        let dialog = adw::AlertDialog::new(None, Some(body));
        dialog.set_heading(Some(&format!("Delete {}?", sandbox.title)));
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let (name, title) = (sandbox.name.clone(), sandbox.title.clone());
        dialog.connect_response(
            Some("delete"),
            on!(self, |this, _, _| {
                let name = name.clone();
                let title = title.clone();
                this.work(
                    move |engine| {
                        let directory = engine.put_entries_back(&name)?;
                        gio::File::for_path(directory)
                            .trash(gio::Cancellable::NONE)
                            .map_err(|error| error.to_string())
                    },
                    move |this, done| match done {
                        Ok(()) => this.toast(&format!("{title} is in the trash")),
                        Err(reason) => {
                            this.failure(&format!("{title} was not deleted"), &reason);
                        }
                    },
                );
            }),
        );
        dialog.present(Some(&self.window));
    }
}
