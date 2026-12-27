#![forbid(unsafe_code)]

pub mod app;
pub mod input;
pub mod layout;
pub mod model;
pub mod theme;
pub mod view;
pub mod work;

use std::ffi::OsString;
use std::io::stdout;
use std::path::PathBuf;
use std::process::ExitCode;

use ratatui::crossterm::event::{self, Event};
use ratatui::layout::Rect;
use wrappings_core::env::Env;
use wrappings_core::error::Error;
use wrappings_core::exec::{HostRunner, Program, Runner};
use wrappings_core::paths::Paths;
use wrappings_core::store::Store;

use crate::app::{App, IDLE, TICK};
use crate::theme::Theme;
use crate::view::draw;
use crate::work::{Context, Worker};

#[derive(Debug, Clone)]
pub struct Options {
    pub env: Env,
    pub executable: PathBuf,
    pub forwarded: Vec<OsString>,
    pub no_colour: bool,
    pub ascii: bool,
}

pub fn is_terminal() -> bool {
    rustix::termios::isatty(stdout())
}

pub fn run(options: Options) -> anyhow::Result<ExitCode> {
    let paths = Paths::from_env(&options.env).map_err(Error::Env)?;
    let theme = Theme::from_env(options.no_colour, options.ascii, |name| {
        std::env::var(name).ok()
    });
    let editor = HostRunner::new(&options.env);
    let worker = Worker::start(Context {
        store: Store::new(paths),
        runner: Box::new(HostRunner::new(&options.env)),
        executable: options.executable.clone(),
        forwarded: options.forwarded.clone(),
        session_bus_address: options.env.session_bus_address.clone(),
    });
    let mut app = App::new(theme);
    app.start(&worker);
    let mut terminal = ratatui::try_init()?;
    let outcome = drive(&mut app, &worker, &mut terminal, &options, &editor);
    ratatui::try_restore()?;
    outcome?;
    Ok(ExitCode::SUCCESS)
}

fn drive(
    app: &mut App,
    worker: &Worker,
    terminal: &mut ratatui::DefaultTerminal,
    options: &Options,
    editor: &HostRunner,
) -> anyhow::Result<()> {
    let mut dirty = true;
    loop {
        if dirty {
            let size = terminal.size()?;
            app.resize(Rect::new(0, 0, size.width, size.height));
            terminal.draw(|frame| {
                let area = frame.area();
                draw(&app.view(), area, frame.buffer_mut());
            })?;
        }
        let waiting = app.animating();
        dirty = waiting;
        if event::poll(if waiting { TICK } else { IDLE })? {
            match event::read()? {
                Event::Key(key) => app.key(key, worker),
                Event::Resize(width, height) => app.resize(Rect::new(0, 0, width, height)),
                _ => {}
            }
            dirty = true;
        }
        if app.tick(worker) {
            dirty = true;
        }
        if let Some(name) = app.take_edit() {
            edit(terminal, options, editor, &name)?;
            app.reread(worker);
            dirty = true;
        }
        if app.quitting {
            return Ok(());
        }
    }
}

fn edit(
    terminal: &mut ratatui::DefaultTerminal,
    options: &Options,
    editor: &HostRunner,
    name: &str,
) -> anyhow::Result<()> {
    ratatui::try_restore()?;
    let mut words = options.forwarded.clone();
    words.push(OsString::from("edit"));
    words.push(OsString::from(name));
    let outcome = editor.run_attached(&Program::new(&options.executable, words));
    *terminal = ratatui::try_init()?;
    terminal.clear()?;
    outcome?;
    Ok(())
}
