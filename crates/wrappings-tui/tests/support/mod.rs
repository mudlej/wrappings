#![allow(dead_code)]
#![allow(unreachable_pub)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::BufRead;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use wrappings_core::config::{
    CONFIG_SCHEMA_VERSION, ConfigFile, ConfigSection, InstanceConfig, NetworkMode, Portal,
};
use wrappings_core::env::Env;
use wrappings_core::error::{IoAction, IoError};
use wrappings_core::exec::{Outcome, Program, Runner};
use wrappings_core::lock::Lock;
use wrappings_core::name::{InstanceName, PresetName};
use wrappings_core::paths::Paths;
use wrappings_core::portal::PortalIdentity;
use wrappings_core::preset;
use wrappings_core::state::DesktopEntryRecord;
use wrappings_core::state::{DegradedItem, DegradedKind, PendingChanges};
use wrappings_core::store::Store;
use wrappings_core::value::{ConfigPath, ContentHash, Timestamp};
use wrappings_tui::app::App;
use wrappings_tui::model::{self, Snapshot};
use wrappings_tui::theme::Theme;
use wrappings_tui::view::{Focus, View, draw};
use wrappings_tui::work::{Context, Worker};

pub const NAMES: [&str; 12] = [
    "android-studio",
    "brave",
    "bruno",
    "easyeffects",
    "freetube",
    "jetbrains-toolbox",
    "keepassxc",
    "librewolf",
    "obsidian",
    "steam",
    "thunderbird",
    "waterfox",
];

pub struct Fixture {
    pub root: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for directory in ["config", "data", "run", "home"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        Self { root }
    }

    pub fn env(&self) -> Env {
        Env {
            home: Some(self.root.path().join("home")),
            config_home: Some(self.root.path().join("config")),
            data_home: Some(self.root.path().join("data")),
            runtime_dir: Some(self.root.path().join("run")),
            path: Some(vec![self.root.path().join("bin")]),
            session_bus_address: Some("unix:path=/run/host-bus".to_owned()),
            ..Env::default()
        }
    }

    pub fn paths(&self) -> Paths {
        Paths::from_env(&self.env()).unwrap()
    }

    pub fn store(&self) -> Store {
        Store::new(self.paths())
    }

    pub fn create(&self, name: &str) -> InstanceName {
        let parsed = InstanceName::parse(name).unwrap();
        let config = ConfigFile::new(
            CONFIG_SCHEMA_VERSION,
            ConfigPath::from_str("/bin/sh").unwrap(),
        );
        self.store().create(&parsed, &config).unwrap();
        parsed
    }

    pub fn configure(&self, name: &InstanceName, apply: impl FnOnce(&mut InstanceConfig)) {
        let store = self.store();
        let mut loaded = store.load(name).unwrap();
        apply(&mut loaded.config);
        store.save(&mut loaded).unwrap();
    }

    pub fn degrade(&self, name: &InstanceName, detail: &str) {
        let detail = detail.to_owned();
        self.store()
            .update_state(name, move |state| {
                state.degraded.push(DegradedItem {
                    at: Timestamp::from_secs(1),
                    kind: DegradedKind::MissingPath,
                    detail,
                });
            })
            .unwrap();
    }

    pub fn pend(&self, name: &InstanceName) {
        self.store()
            .update_state(name, |state| {
                state.pending = Some(PendingChanges {
                    since: Timestamp::from_secs(1),
                    sections: [ConfigSection::Filesystem].into_iter().collect(),
                });
            })
            .unwrap();
    }

    pub fn drift(&self, name: &InstanceName) {
        let source = self.root.path().join("share/applications/upstream.desktop");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "[Desktop Entry]\nName=Upstream\n").unwrap();
        let generated = self.paths().instance_dir(name).join("generated.desktop");
        std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
        let text = "[Desktop Entry]\nName=Generated\n";
        std::fs::write(&generated, text).unwrap();
        let record = DesktopEntryRecord {
            source_path: source,
            generated_path: generated,
            source_hash: ContentHash::of_bytes(b"a different upstream entry"),
            generated_hash: ContentHash::of_bytes(text.as_bytes()),
            written_at: Timestamp::from_secs(1),
        };
        self.store()
            .update_state(name, move |state| {
                state.desktop_entry = Some(record);
            })
            .unwrap();
    }

    pub fn instantiate(&self, instance: &str, preset: &str) -> InstanceName {
        let parsed = InstanceName::parse(instance).unwrap();
        let preset_name = PresetName::parse(preset).unwrap();
        let (definition, hash) = preset::load(&self.paths(), &preset_name, 1).unwrap();
        let config = preset::instantiate(&definition, &hash, Timestamp::from_secs(1)).unwrap();
        self.store().create(&parsed, &config).unwrap();
        parsed
    }

    pub fn diverge(&self, instance: &str) -> InstanceName {
        self.write_preset(
            "demo",
            1,
            concat!(
                "schema_version = 1\n",
                "windowing = \"wayland\"\n\n",
                "[launch]\nexecutable = \"/bin/sh\"\n\n",
                "[preset]\nname = \"demo\"\nversion = 1\n",
                "display_name = \"Demo\"\nsummary = \"a preset to diverge from\"\n",
            ),
        );
        let name = self.instantiate(instance, "demo");
        self.configure(&name, |config| config.audio = !config.audio);
        name
    }

    pub fn write_preset(&self, name: &str, version: u32, content: &str) {
        let directory = self.paths().presets_dir().to_path_buf();
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(format!("{name}.v{version}.toml")), content).unwrap();
    }

    pub fn grant(&self, name: &InstanceName, id: &str, file: &str) {
        let identity = PortalIdentity::for_instance(name);
        let directory = self.paths().document_dir(&identity).unwrap().join(id);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(file), "held").unwrap();
    }

    pub fn hold(&self, name: &InstanceName) -> Lock {
        let path = self.paths().instance_runtime_lock(name).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        Lock::acquire(&path, Duration::ZERO).unwrap()
    }

    pub fn bubblejail(&self, name: &str) -> PathBuf {
        let directory = wrappings_core::migrate::root_of(&self.paths()).join(name);
        std::fs::create_dir_all(directory.join(wrappings_core::migrate::HOME)).unwrap();
        std::fs::write(
            directory.join(wrappings_core::migrate::SERVICES),
            "[common]\nexecutable_name = \"/bin/sh\"\n\n[wayland]\n",
        )
        .unwrap();
        directory
    }

    pub fn snapshot(&self) -> Snapshot {
        model::refresh(&self.store(), None)
    }

    pub fn selected(&self, name: &str) -> Snapshot {
        model::refresh(&self.store(), Some(name))
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

pub fn realistic() -> Fixture {
    let fixture = Fixture::new();
    for name in NAMES {
        let instance = fixture.create(name);
        match name {
            "librewolf" => {
                fixture.configure(&instance, |config| {
                    config.audio = true;
                    config.network.mode = NetworkMode::Full;
                    config.portals.grants = [Portal::FileChooser].into_iter().collect();
                    config.filesystem.read_write =
                        vec![ConfigPath::from_str("~/Downloads").unwrap()];
                    config.filesystem.read_only = vec![
                        ConfigPath::from_str("~/dev/projects/wrappings/crates/wrappings-core/src")
                            .unwrap(),
                        ConfigPath::from_str("~/Music").unwrap(),
                    ];
                });
                fixture.degrade(
                    &instance,
                    "the last launch could not reach the camera portal",
                );
                fixture.pend(&instance);
            }
            "android-studio" => {
                fixture.degrade(&instance, "no wayland socket was found");
            }
            "obsidian" => fixture.pend(&instance),
            "bruno" => fixture.drift(&instance),
            _ => {}
        }
    }
    fixture
}

pub const WIDE_PATH: &str = "~/\u{6587}\u{6863}/\u{9879}\u{76ee}/\u{8bbe}\u{8ba1}\u{6587}\u{6863}";

pub fn wide() -> Fixture {
    let fixture = Fixture::new();
    let name = fixture.create("documents");
    fixture.configure(&name, |config| {
        config.filesystem.read_only = vec![ConfigPath::from_str(WIDE_PATH).unwrap()];
        config.filesystem.read_write = vec![ConfigPath::from_str("~/\u{5199}\u{771f}").unwrap()];
    });
    fixture.degrade(
        &name,
        "\u{6587}\u{4ef6}\u{9009}\u{62e9}\u{5668} could not be reached",
    );
    fixture
}

pub fn view<'a>(snapshot: &'a Snapshot, theme: Theme, focus: Focus) -> View<'a> {
    View::new(snapshot, theme, focus)
}

pub fn ascii() -> Theme {
    Theme {
        colour: true,
        unicode: false,
    }
}

pub fn render(view: &View<'_>, width: u16, height: u16) -> Vec<String> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = Rect::new(0, 0, width, height);
            draw(view, area, frame.buffer_mut());
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height).map(|y| row_of(buffer, y, width)).collect()
}

fn row_of(buffer: &ratatui::buffer::Buffer, y: u16, width: u16) -> String {
    let mut text = String::new();
    let mut x = 0;
    while x < width {
        let symbol = buffer[(x, y)].symbol();
        text.push_str(symbol);
        x += u16::try_from(wrappings_tui::layout::display_width(symbol).max(1)).unwrap_or(1);
    }
    text.trim_end().to_owned()
}

pub fn styles(view: &View<'_>, width: u16, height: u16) -> Vec<ratatui::style::Style> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = Rect::new(0, 0, width, height);
            draw(view, area, frame.buffer_mut());
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| buffer[(x, y)].style())
        .collect()
}

pub fn plain(snapshot: &Snapshot, width: u16, height: u16, focus: Focus) -> Vec<String> {
    render(&view(snapshot, Theme::default(), focus), width, height)
}

pub fn text_of(lines: &[String]) -> String {
    lines.join("\n")
}

#[derive(Debug)]
pub struct FakeRunner {
    located: BTreeMap<String, PathBuf>,
    outcome: Mutex<Outcome>,
    captured: Vec<u8>,
    calls: Mutex<Vec<Program>>,
}

impl FakeRunner {
    pub fn new() -> Self {
        Self {
            located: BTreeMap::new(),
            outcome: Mutex::new(Outcome {
                status: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
            captured: Vec::new(),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn locating(mut self, name: &str, path: &str) -> Self {
        self.located.insert(name.to_owned(), PathBuf::from(path));
        self
    }

    pub fn capturing(mut self, text: &str) -> Self {
        self.captured = text.as_bytes().to_vec();
        self
    }

    pub fn answering(self, stdout: &str) -> Self {
        self.outcome.lock().unwrap().stdout = stdout.as_bytes().to_vec();
        self
    }

    pub fn calls(&self) -> MutexGuard<'_, Vec<Program>> {
        self.calls.lock().unwrap()
    }

    pub fn words(&self) -> Vec<Vec<String>> {
        self.calls()
            .iter()
            .map(|program| {
                std::iter::once(program.name.clone())
                    .chain(program.args.iter().cloned())
                    .map(|word| word.to_string_lossy().into_owned())
                    .collect()
            })
            .collect()
    }

    fn record(&self, program: &Program) -> Outcome {
        self.calls.lock().unwrap().push(program.clone());
        self.outcome.lock().unwrap().clone()
    }
}

impl Default for FakeRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl Runner for FakeRunner {
    fn locate(&self, name: &str) -> Option<PathBuf> {
        self.located.get(name).cloned()
    }

    fn run(&self, program: &Program) -> Result<Outcome, IoError> {
        Ok(self.record(program))
    }

    fn run_attached_closing(
        &self,
        program: &Program,
        held: Vec<std::os::fd::OwnedFd>,
    ) -> Result<Outcome, IoError> {
        drop(held);
        Ok(self.record(program))
    }

    fn exec(&self, program: &Program) -> IoError {
        self.record(program);
        IoError {
            action: IoAction::Execute,
            path: PathBuf::from(&program.name),
            source: std::io::Error::from(std::io::ErrorKind::Unsupported),
        }
    }

    fn start(&self, program: &Program) -> Result<(), IoError> {
        self.record(program);
        Ok(())
    }

    fn start_capturing(&self, program: &Program) -> Result<Box<dyn BufRead + Send>, IoError> {
        self.record(program);
        Ok(Box::new(std::io::Cursor::new(self.captured.clone())))
    }
}

pub fn os(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

#[derive(Debug, Clone)]
pub struct Shared(pub std::sync::Arc<FakeRunner>);

impl Runner for Shared {
    fn locate(&self, name: &str) -> Option<PathBuf> {
        self.0.locate(name)
    }

    fn run(&self, program: &Program) -> Result<Outcome, IoError> {
        self.0.run(program)
    }

    fn run_attached_closing(
        &self,
        program: &Program,
        held: Vec<std::os::fd::OwnedFd>,
    ) -> Result<Outcome, IoError> {
        self.0.run_attached_closing(program, held)
    }

    fn exec(&self, program: &Program) -> IoError {
        self.0.exec(program)
    }

    fn start(&self, program: &Program) -> Result<(), IoError> {
        self.0.start(program)
    }

    fn start_capturing(&self, program: &Program) -> Result<Box<dyn BufRead + Send>, IoError> {
        self.0.start_capturing(program)
    }
}

pub struct Running {
    pub app: App,
    pub worker: Worker,
    pub runner: std::sync::Arc<FakeRunner>,
}

impl Running {
    pub fn press(&mut self, code: KeyCode) {
        self.app
            .key(KeyEvent::new(code, KeyModifiers::NONE), &self.worker);
        self.settle();
    }

    pub fn letter(&mut self, letter: char) {
        self.press(KeyCode::Char(letter));
    }

    pub fn type_out(&mut self, text: &str) {
        for letter in text.chars() {
            self.letter(letter);
        }
    }

    pub fn settle(&mut self) {
        for _ in 0..400 {
            self.app.tick(&self.worker);
            if self.app.job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("a job never finished: {:?}", self.app.job);
    }

    pub fn select(&mut self, name: &str) {
        for _ in 0..self.app.snapshot.rows.len() {
            if self.app.selected_name().as_deref() == Some(name) {
                return;
            }
            self.press(KeyCode::Down);
        }
        assert_eq!(self.app.selected_name().as_deref(), Some(name));
    }

    pub fn drawn(&mut self, width: u16, height: u16) -> Vec<String> {
        self.app.resize(Rect::new(0, 0, width, height));
        render(&self.app.view(), width, height)
    }
}

pub fn boot(fixture: &Fixture, runner: FakeRunner) -> Running {
    let runner = std::sync::Arc::new(runner);
    let worker = Worker::start(Context {
        store: fixture.store(),
        runner: Box::new(Shared(runner.clone())),
        executable: PathBuf::from("/usr/bin/wrappings"),
        forwarded: os(&["--config-home", "/c"]),
        session_bus_address: fixture.env().session_bus_address,
    });
    let mut app = App::new(Theme::default());
    app.resize(Rect::new(0, 0, 120, 24));
    app.start(&worker);
    let mut running = Running {
        app,
        worker,
        runner,
    };
    running.settle();
    running
}
