use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use wrappings_core::doctor::{Report, Status};

use crate::window::Window;

pub(crate) const SHOW_REPORT: &str = "--check-computer";

const HOUR: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Offer {
    Nothing,
    Repair,
    Update(String),
    Restart,
}

#[derive(Debug)]
pub(crate) struct Computer {
    bar: adw::Banner,
    offer: RefCell<Offer>,
    busy: Cell<bool>,
}

pub(crate) fn attach(
    window: &Rc<Window>,
    toolbar: &adw::ToolbarView,
    menu: &gio::Menu,
    report: bool,
) {
    let bar = adw::Banner::builder().use_markup(false).build();
    toolbar.add_top_bar(&bar);
    let computer = Rc::new(Computer {
        bar,
        offer: RefCell::new(Offer::Nothing),
        busy: Cell::new(false),
    });

    menu.prepend(Some("Check This Computer"), Some("win.check-computer"));
    let check = gio::SimpleAction::new("check-computer", None);
    let (owner, this) = (Rc::downgrade(window), computer.clone());
    check.connect_activate(move |_, _| {
        if let Some(window) = owner.upgrade() {
            show_report(&window, &this);
        }
    });
    window.parent().add_action(&check);

    let (owner, this) = (Rc::downgrade(window), computer.clone());
    computer.bar.connect_button_clicked(move |_| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let offer = this.offer.borrow().clone();
        match offer {
            Offer::Repair => show_report(&window, &this),
            Offer::Update(version) => update(&window, &this, version),
            Offer::Restart => window.restart(&[]),
            Offer::Nothing => {}
        }
    });

    if report {
        show_report(window, &computer);
    } else {
        look_for_problems(window, &computer);
    }
    if window.engine().updates_itself() {
        offer_updates(window, &computer, menu);
    }
}

impl Computer {
    fn say(&self, title: &str, button: Option<&str>, offer: Offer) {
        self.bar.set_title(title);
        self.bar.set_button_label(button);
        self.bar.set_revealed(true);
        self.offer.replace(offer);
    }

    fn clear(&self) {
        self.bar.set_revealed(false);
        self.offer.replace(Offer::Nothing);
    }
}

fn look_for_problems(window: &Rc<Window>, computer: &Rc<Computer>) {
    let engine = window.engine().clone();
    let this = computer.clone();
    glib::spawn_future_local(async move {
        let Ok(report) = gio::spawn_blocking(move || engine.examine()).await else {
            return;
        };
        if !report.works() {
            this.say(
                "Apps cannot run in sandboxes properly on this computer yet",
                Some("Show"),
                Offer::Repair,
            );
        }
    });
}

fn show_report(window: &Rc<Window>, computer: &Rc<Computer>) {
    if computer.busy.replace(true) {
        return;
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(12);
    content.set_margin_bottom(24);
    content.set_margin_start(18);
    content.set_margin_end(18);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&content)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scrolled));
    let dialog = adw::Dialog::builder()
        .title("This Computer")
        .content_width(560)
        .content_height(620)
        .child(&toolbar)
        .build();
    let this = computer.clone();
    dialog.connect_closed(move |_| this.busy.set(false));
    dialog.present(Some(window.parent()));
    fill(window, computer, &content);
}

fn waiting(content: &gtk::Box, text: &str) {
    while let Some(child) = content.first_child() {
        content.remove(&child);
    }
    let spinner = gtk::Spinner::builder()
        .spinning(true)
        .width_request(32)
        .height_request(32)
        .margin_top(48)
        .build();
    content.append(&spinner);
    content.append(&gtk::Label::builder().label(text).wrap(true).build());
}

fn fill(window: &Rc<Window>, computer: &Rc<Computer>, content: &gtk::Box) {
    waiting(content, "Checking…");
    let engine = window.engine().clone();
    let (window, computer, content) = (window.clone(), computer.clone(), content.clone());
    glib::spawn_future_local(async move {
        let Ok(report) = gio::spawn_blocking(move || engine.examine()).await else {
            return;
        };
        while let Some(child) = content.first_child() {
            content.remove(&child);
        }
        if report.works() && *computer.offer.borrow() == Offer::Repair {
            computer.clear();
        }
        show(&window, &computer, &content, &report);
    });
}

fn show(window: &Rc<Window>, computer: &Rc<Computer>, content: &gtk::Box, report: &Report) {
    let verdict = gtk::Label::builder()
        .label(report.verdict())
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    verdict.add_css_class("title-4");
    content.append(&verdict);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    buttons.set_halign(gtk::Align::Center);
    if report.setup_helps() {
        let install = gtk::Button::with_label("Set Up This Computer");
        install.add_css_class("suggested-action");
        install.add_css_class("pill");
        let (window, computer, content) = (window.clone(), computer.clone(), content.clone());
        install.connect_clicked(move |_| install_missing(&window, &computer, &content));
        buttons.append(&install);
    }
    let copy = gtk::Button::with_label("Copy Report");
    copy.add_css_class("pill");
    let (text, owner) = (report.text(), window.clone());
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&text);
        owner.toast("Report copied");
    });
    buttons.append(&copy);
    content.append(&buttons);

    let checks = adw::PreferencesGroup::new();
    content.append(&checks);
    for check in &report.checks {
        let mut text = capitalised(&check.summary);
        if let Some(fix) = &check.fix {
            text.push('\n');
            text.push_str(fix);
        }
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(check.title)
            .subtitle(&text)
            .subtitle_lines(0)
            .build();
        let (icon, style) = match check.status {
            Status::Ok => ("object-select-symbolic", "success"),
            Status::Limited => ("dialog-warning-symbolic", "warning"),
            Status::Failed => ("dialog-error-symbolic", "error"),
            Status::Skipped => ("content-loading-symbolic", "dim-label"),
        };
        let image = gtk::Image::from_icon_name(icon);
        image.add_css_class(style);
        row.add_prefix(&image);
        checks.add(&row);
    }
}

fn install_missing(window: &Rc<Window>, computer: &Rc<Computer>, content: &gtk::Box) {
    waiting(
        content,
        "Setting up… Your system may ask for your password.",
    );
    let engine = window.engine().clone();
    let (window, computer, content) = (window.clone(), computer.clone(), content.clone());
    glib::spawn_future_local(async move {
        let done = gio::spawn_blocking(move || engine.install_missing())
            .await
            .unwrap_or_else(|_| Err("Something went wrong inside Wrappings".to_owned()));
        match done {
            Ok(()) => window.restart(&[SHOW_REPORT]),
            Err(reason) => window.failure("Setup did not finish", &reason),
        }
        fill(&window, &computer, &content);
    });
}

fn offer_updates(window: &Rc<Window>, computer: &Rc<Computer>, menu: &gio::Menu) {
    let section = gio::Menu::new();
    section.append(Some("Check for Updates"), Some("win.check-updates"));
    section.append(Some("Check for Updates Daily"), Some("win.daily-updates"));
    menu.prepend_section(None, &section);

    let check = gio::SimpleAction::new("check-updates", None);
    let (owner, this) = (Rc::downgrade(window), computer.clone());
    check.connect_activate(move |_, _| {
        if let Some(window) = owner.upgrade() {
            look(&window, &this, true);
        }
    });
    window.parent().add_action(&check);

    let daily = gio::SimpleAction::new_stateful(
        "daily-updates",
        None,
        &window.engine().checks_daily().to_variant(),
    );
    let owner = Rc::downgrade(window);
    daily.connect_activate(move |action, _| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let on = !window.engine().checks_daily();
        match window.engine().set_checks_daily(on) {
            Ok(()) => action.set_state(&on.to_variant()),
            Err(reason) => window.toast(&reason),
        }
    });
    window.parent().add_action(&daily);

    look(window, computer, false);
    let (owner, this) = (Rc::downgrade(window), computer.clone());
    glib::timeout_add_local(HOUR, move || match owner.upgrade() {
        Some(window) => {
            look(&window, &this, false);
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
}

fn look(window: &Rc<Window>, computer: &Rc<Computer>, asked: bool) {
    if !asked && !window.engine().checks_daily() {
        return;
    }
    let engine = window.engine().clone();
    let (window, this) = (window.clone(), computer.clone());
    glib::spawn_future_local(async move {
        let Ok(found) = gio::spawn_blocking(move || engine.newest(asked)).await else {
            return;
        };
        if matches!(*this.offer.borrow(), Offer::Repair | Offer::Restart) && !asked {
            return;
        }
        match found {
            Ok(Some(version)) => this.say(
                &format!("Wrappings {version} is available"),
                Some("Update"),
                Offer::Update(version),
            ),
            Ok(None) if asked => window.toast("This is the newest version"),
            Err(reason) if asked => {
                window.toast(&format!("Could not look for updates: {reason}"));
            }
            _ => {}
        }
    });
}

fn update(window: &Rc<Window>, computer: &Rc<Computer>, version: String) {
    computer.say(
        &format!("Updating to Wrappings {version}…"),
        None,
        Offer::Nothing,
    );
    let engine = window.engine().clone();
    let this = computer.clone();
    glib::spawn_future_local(async move {
        let wanted = version.clone();
        let done = gio::spawn_blocking(move || engine.update(&wanted))
            .await
            .unwrap_or_else(|_| Err("something went wrong inside Wrappings".to_owned()));
        match done {
            Ok(()) => this.say(
                &format!("Wrappings {version} is installed. Open apps keep running."),
                Some("Restart"),
                Offer::Restart,
            ),
            Err(reason) => this.say(
                &format!("Wrappings could not be updated: {reason}"),
                Some("Try Again"),
                Offer::Update(version),
            ),
        }
    });
}

fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}
