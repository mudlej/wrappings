macro_rules! on {
    ($owner:expr, |$this:ident $(, $arg:pat_param)*| $body:expr) => {{
        let weak = std::rc::Rc::downgrade($owner);
        move |$($arg),*| {
            if let Some($this) = weak.upgrade() {
                $body
            }
        }
    }};
}

mod computer;
mod create;
mod engine;
mod settings;
mod takeover;
mod window;

use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) use wrappings_core::single_file::APP_ID;

fn main() -> glib::ExitCode {
    close_fds::set_fds_cloexec(3, &[]);
    let asked = std::env::args().nth(1);
    if asked.as_deref() == Some(wrappings_core::doctor::PROBE) {
        return glib::ExitCode::SUCCESS;
    }
    let report = asked.as_deref() == Some(computer::SHOW_REPORT);
    let engine = match engine::Engine::new() {
        Ok(engine) => Arc::new(engine),
        Err(reason) => {
            eprintln!("wrappings-gui: {reason}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = adw::Application::builder().application_id(APP_ID).build();
    let open: RefCell<Option<Rc<window::Window>>> = RefCell::new(None);
    app.connect_activate(move |app| {
        if let Some(window) = open.borrow().as_ref() {
            window.present();
            return;
        }
        gtk::Window::set_default_icon_name(APP_ID);
        open.replace(Some(window::Window::open(app, &engine, report)));
    });
    app.run_with_args::<&str>(&[])
}
