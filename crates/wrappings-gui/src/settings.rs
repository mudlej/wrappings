use crate::engine::{self, Engine, Sandbox};
use crate::window::{Window, plain_row};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use wrappings_core::config::{InstanceConfig, NetworkMode, Portal};
use wrappings_core::name::InstanceName;
use wrappings_core::value::ConfigPath;

const NETWORKS: [(NetworkMode, &str); 3] = [
    (NetworkMode::Full, "Internet and local"),
    (NetworkMode::Isolated, "Internet only"),
    (NetworkMode::None, "Off"),
];

pub(crate) struct Settings {
    owner: Weak<Window>,
    page: adw::NavigationPage,
    heading: adw::WindowTitle,
    banner: adw::Banner,
    run: gtk::Button,
    title: adw::EntryRow,
    installed: adw::SwitchRow,
    bubblejail: adw::SwitchRow,
    links: adw::SwitchRow,
    network: adw::ComboRow,
    permissions: Vec<(Permission, adw::SwitchRow)>,
    folders: adw::PreferencesGroup,
    folder_rows: RefCell<Vec<adw::ActionRow>>,
    original: adw::PreferencesGroup,
    held: RefCell<Sandbox>,
    filling: Cell<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Permission {
    Audio,
    Camera,
    Screen,
    Notifications,
    Graphics,
}

impl Permission {
    const ALL: [(Self, &str, &str); 5] = [
        (
            Self::Audio,
            "Sound and microphone",
            "These cannot be separated",
        ),
        (Self::Camera, "Camera", "The desktop asks before it is used"),
        (
            Self::Screen,
            "Screen sharing",
            "You choose what to share each time",
        ),
        (Self::Notifications, "Notifications", ""),
        (
            Self::Graphics,
            "Graphics card",
            "Faster drawing, games and video",
        ),
    ];

    fn read(self, config: &InstanceConfig) -> bool {
        match self {
            Self::Audio => config.audio,
            Self::Camera => config.portals.grants.contains(&Portal::Camera),
            Self::Screen => config.portals.grants.contains(&Portal::ScreenCast),
            Self::Notifications => engine::notifications(config),
            Self::Graphics => config.gpu,
        }
    }

    fn write(self, config: &mut InstanceConfig, on: bool) {
        let portal = match self {
            Self::Audio => {
                config.audio = on;
                return;
            }
            Self::Graphics => {
                config.gpu = on;
                return;
            }
            Self::Notifications => {
                engine::set_notifications(config, on);
                return;
            }
            Self::Camera => Portal::Camera,
            Self::Screen => Portal::ScreenCast,
        };
        if on {
            config.portals.grants.insert(portal);
            if portal == Portal::Camera {
                engine::use_portal_camera(config);
            }
        } else {
            config.portals.grants.remove(&portal);
        }
    }
}

fn switch(title: &str, subtitle: &str) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row
}

pub(crate) fn network_row(title: &str) -> adw::ComboRow {
    let words: Vec<&str> = NETWORKS.iter().map(|(_, words)| *words).collect();
    adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&words))
        .build()
}

pub(crate) fn select_network(row: &adw::ComboRow, mode: NetworkMode) {
    let at = NETWORKS.iter().position(|(held, _)| *held == mode);
    row.set_selected(at.and_then(|at| u32::try_from(at).ok()).unwrap_or(0));
}

pub(crate) fn selected_network(row: &adw::ComboRow) -> NetworkMode {
    usize::try_from(row.selected())
        .ok()
        .and_then(|at| NETWORKS.get(at))
        .map_or(NetworkMode::None, |(mode, _)| *mode)
}

impl Settings {
    pub(crate) fn new(owner: &Rc<Window>, sandbox: &Sandbox) -> Rc<Self> {
        let run = gtk::Button::new();
        let heading = adw::WindowTitle::new("", "");
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&heading));
        header.pack_end(&run);
        let banner = adw::Banner::new("");
        banner.set_use_markup(false);

        let title = adw::EntryRow::builder()
            .title("Name in the menu")
            .show_apply_button(true)
            .build();
        let installed = switch("", "");
        let bubblejail = switch("", "So the old one is not opened by mistake");
        let links = switch(
            "Open web links here",
            "Links clicked in other apps open in this sandbox",
        );
        let menu = adw::PreferencesGroup::builder()
            .title("Menu entries")
            .description("What you see when you search for this app")
            .build();
        menu.add(&title);
        menu.add(&installed);
        menu.add(&bubblejail);
        menu.add(&links);

        let network = network_row("Internet");
        let reach = adw::PreferencesGroup::builder()
            .title("What it can use")
            .build();
        reach.add(&network);
        let permissions: Vec<(Permission, adw::SwitchRow)> = Permission::ALL
            .into_iter()
            .map(|(permission, title, subtitle)| {
                let row = switch(title, subtitle);
                reach.add(&row);
                (permission, row)
            })
            .collect();

        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.set_tooltip_text(Some("Add a folder"));
        add.set_valign(gtk::Align::Center);
        add.add_css_class("flat");
        let folders = adw::PreferencesGroup::builder()
            .title("Folders it can always see")
            .header_suffix(&add)
            .build();
        let original = adw::PreferencesGroup::builder()
            .title("Moved from bubblejail")
            .build();
        let kept = plain_row("The original is kept", "");
        let see = gtk::Button::from_icon_name("folder-open-symbolic");
        see.set_tooltip_text(Some("Open the folder"));
        see.set_valign(gtk::Align::Center);
        see.add_css_class("flat");
        kept.add_suffix(&see);
        if let Some(path) = &sandbox.original {
            kept.set_subtitle(&path.display().to_string());
            let path = path.clone();
            see.connect_clicked(on!(owner, |owner, _| owner.launch_file(&path)));
        }
        original.add(&kept);

        let column = gtk::Box::new(gtk::Orientation::Vertical, 24);
        column.set_margin_top(18);
        column.set_margin_bottom(24);
        column.set_margin_start(16);
        column.set_margin_end(16);
        for group in [&menu, &reach, &folders, &original] {
            column.append(group);
        }
        let clamp = adw::Clamp::builder()
            .maximum_size(640)
            .child(&column)
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.add_top_bar(&banner);
        view.set_content(Some(&scrolled));

        let this = Rc::new(Self {
            owner: Rc::downgrade(owner),
            page: adw::NavigationPage::new(&view, &sandbox.title),
            heading,
            banner,
            run,
            title,
            installed,
            bubblejail,
            links,
            network,
            permissions,
            folders,
            folder_rows: RefCell::new(Vec::new()),
            original,
            held: RefCell::new(sandbox.clone()),
            filling: Cell::new(false),
        });
        this.connect(&add, &view);
        this.page
            .connect_shown(on!(&this, |this, _| this.rest_focus()));
        this.update(sandbox);
        this
    }

    pub(crate) fn rest_focus(&self) {
        self.run.grab_focus();
        self.title.select_region(0, 0);
    }

    pub(crate) fn page(&self) -> &adw::NavigationPage {
        &self.page
    }

    pub(crate) fn name(&self) -> std::cell::Ref<'_, InstanceName> {
        std::cell::Ref::map(self.held.borrow(), |held| &held.name)
    }

    fn connect(self: &Rc<Self>, add: &gtk::Button, view: &adw::ToolbarView) {
        self.run.connect_clicked(on!(self, |this, button| {
            let held = this.held.borrow().clone();
            if let Some(owner) = this.owner.upgrade() {
                button.set_sensitive(false);
                if held.running {
                    owner.stop(&held.name, &held.title, false);
                } else {
                    owner.start(&held.name, &held.title);
                }
            }
        }));
        self.banner.connect_button_clicked(on!(self, |this, _| {
            let held = this.held.borrow().clone();
            if let Some(owner) = this.owner.upgrade() {
                owner.stop(&held.name, &held.title, true);
            }
        }));
        self.title.connect_apply(on!(self, |this, row| {
            let text = row.text().to_string();
            this.apply(move |engine, name| engine.rename(name, &text));
        }));
        self.installed.connect_active_notify(on!(self, |this, row| {
            let on = row.is_active();
            this.apply(move |engine, name| engine.hide_installed(name, on));
        }));
        self.bubblejail
            .connect_active_notify(on!(self, |this, row| {
                let on = row.is_active();
                this.apply(move |engine, name| engine.hide_bubblejail(name, on));
            }));
        self.links.connect_active_notify(on!(self, |this, row| {
            let on = row.is_active();
            this.apply(move |engine, name| engine.web_links(name, on));
        }));
        self.network.connect_selected_notify(on!(self, |this, row| {
            let mode = selected_network(row);
            this.edit(move |config| config.network.mode = mode);
        }));
        for (permission, row) in &self.permissions {
            let permission = *permission;
            row.connect_active_notify(on!(self, |this, row| {
                let on = row.is_active();
                this.edit(move |config| permission.write(config, on));
            }));
        }
        add.connect_clicked(on!(self, |this, _| this.pick_folders()));

        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(this), Ok(files)) = (weak.upgrade(), value.get::<gdk::FileList>()) else {
                return false;
            };
            let picked: Vec<PathBuf> = files.files().iter().filter_map(FileExt::path).collect();
            this.share(picked);
            true
        });
        view.add_controller(drop);
    }

    fn apply(
        self: &Rc<Self>,
        job: impl FnOnce(&Engine, &InstanceName) -> Result<(), String> + Send + 'static,
    ) {
        if self.filling.get() {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let name = self.name().clone();
        owner.work(
            move |engine| job(engine, &name),
            |owner, done| {
                if let Err(reason) = done {
                    owner.failure("That was not changed", &reason);
                }
            },
        );
    }

    fn edit(self: &Rc<Self>, change: impl FnOnce(&mut InstanceConfig) + Send + 'static) {
        self.apply(move |engine, name| engine.change(name, change));
    }

    fn pick_folders(self: &Rc<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title("Folders to share")
            .accept_label("Share")
            .build();
        dialog.select_multiple_folders(
            Some(owner.parent()),
            gio::Cancellable::NONE,
            on!(self, |this, picked| {
                let picked: Result<gio::ListModel, glib::Error> = picked;
                if let Ok(picked) = picked {
                    this.share(
                        picked
                            .iter::<gio::File>()
                            .flatten()
                            .filter_map(|file| file.path())
                            .collect(),
                    );
                }
            }),
        );
    }

    fn share(self: &Rc<Self>, picked: Vec<PathBuf>) {
        if picked.is_empty() {
            return;
        }
        self.apply(move |engine, name| {
            let mut paths = Vec::new();
            for path in &picked {
                if !path.is_dir() {
                    return Err(format!("{} is not a folder", path.display()));
                }
                paths.push(engine::config_path(engine.paths().home(), path)?);
            }
            engine.change(name, |config| {
                for path in paths {
                    if !config.filesystem.read_write.contains(&path) {
                        config.filesystem.read_only.retain(|held| *held != path);
                        config.filesystem.read_write.push(path);
                    }
                }
            })
        });
    }

    pub(crate) fn update(self: &Rc<Self>, sandbox: &Sandbox) {
        self.filling.set(true);
        self.fill(sandbox);
        self.filling.set(false);
    }

    fn fill(self: &Rc<Self>, sandbox: &Sandbox) {
        self.page.set_title(&sandbox.title);
        self.heading.set_title(&sandbox.title);
        self.heading
            .set_subtitle(if sandbox.running { "Running" } else { "Closed" });
        self.run
            .set_label(if sandbox.running { "Close" } else { "Open" });
        self.run.set_sensitive(true);
        match (&sandbox.problem, sandbox.needs_restart) {
            (Some(problem), _) => {
                self.banner.set_title(problem);
                self.banner.set_button_label(None);
                self.banner.set_revealed(true);
            }
            (None, true) => {
                self.banner
                    .set_title(&format!("Restart {} to apply your changes", sandbox.title));
                self.banner.set_button_label(Some("Restart"));
                self.banner.set_revealed(true);
            }
            (None, false) => self.banner.set_revealed(false),
        }

        let held_title = self.held.borrow().title.clone();
        if self.title.text() == held_title || self.title.text().is_empty() {
            self.title.set_text(&sandbox.title);
        }
        match &sandbox.menu.installed {
            Some(entry) => {
                self.installed.set_visible(true);
                self.installed
                    .set_title(&format!("Hide the normal {}", entry.name));
                self.installed.set_subtitle(if entry.covered {
                    "The bubblejail entry has taken its place"
                } else {
                    "So it is not opened by mistake. It stays installed"
                });
                self.installed.set_sensitive(!entry.covered);
                self.installed.set_active(entry.hidden);
            }
            None => self.installed.set_visible(false),
        }
        self.bubblejail
            .set_visible(!sandbox.menu.bubblejail.is_empty());
        self.bubblejail.set_title("Hide the bubblejail entry");
        self.bubblejail
            .set_active(sandbox.menu.bubblejail.iter().all(|entry| entry.hidden));
        self.links.set_visible(sandbox.menu.web_links.is_some());
        self.links
            .set_active(sandbox.menu.web_links.unwrap_or(false));
        self.original
            .set_visible(sandbox.original.as_ref().is_some_and(|path| path.is_dir()));

        if let Some(config) = &sandbox.config {
            select_network(&self.network, config.network.mode);
            for (permission, row) in &self.permissions {
                row.set_active(permission.read(config));
            }
            self.folders.set_description(Some(
                if config.portals.grants.contains(&Portal::FileChooser) {
                    "It can still open any other file you pick or drag in"
                } else {
                    "It cannot open files from anywhere else"
                },
            ));
            self.fill_folders(config);
        }
        self.held.replace(sandbox.clone());
    }

    fn fill_folders(self: &Rc<Self>, config: &InstanceConfig) {
        for row in self.folder_rows.take() {
            self.folders.remove(&row);
        }
        let files = &config.filesystem;
        let mut shared: Vec<(&ConfigPath, bool)> = files
            .read_write
            .iter()
            .map(|path| (path, true))
            .chain(files.read_only.iter().map(|path| (path, false)))
            .collect();
        shared.sort_by_key(|(path, _)| path.as_str().to_lowercase());
        let mut rows: Vec<adw::ActionRow> = shared
            .into_iter()
            .map(|(path, writes)| self.folder_row(path, writes))
            .collect();
        if rows.is_empty() {
            let row = plain_row("None", "Add a folder, or drop one here");
            row.add_css_class("dim-label");
            rows.push(row);
        }
        for row in &rows {
            self.folders.add(row);
        }
        self.folder_rows.replace(rows);
    }

    fn folder_row(self: &Rc<Self>, path: &ConfigPath, writes: bool) -> adw::ActionRow {
        let row = plain_row(&engine::short(path.as_str()), "");
        let access = gtk::DropDown::from_strings(&["Read and write", "Read only"]);
        access.set_valign(gtk::Align::Center);
        access.set_selected(u32::from(!writes));
        access.add_css_class("flat");
        let changed = path.clone();
        access.connect_selected_notify(on!(self, |this, access| {
            let path = changed.clone();
            let writes = access.selected() == 0;
            this.edit(move |config| {
                let files = &mut config.filesystem;
                let (from, to) = if writes {
                    (&mut files.read_only, &mut files.read_write)
                } else {
                    (&mut files.read_write, &mut files.read_only)
                };
                from.retain(|held| *held != path);
                if !to.contains(&path) {
                    to.push(path);
                }
            });
        }));
        let remove = gtk::Button::from_icon_name("list-remove-symbolic");
        remove.set_tooltip_text(Some("Stop sharing"));
        remove.set_valign(gtk::Align::Center);
        remove.add_css_class("flat");
        let gone = path.clone();
        remove.connect_clicked(on!(self, |this, _| {
            let path = gone.clone();
            this.edit(move |config| {
                config.filesystem.read_write.retain(|held| *held != path);
                config.filesystem.read_only.retain(|held| *held != path);
            });
        }));
        row.add_suffix(&access);
        row.add_suffix(&remove);
        row
    }
}
