#![allow(dead_code)]
#![allow(unreachable_pub)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

pub mod bubblejail;
pub mod procfs;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;

use wrappings_core::config::{CONFIG_SCHEMA_VERSION, ConfigFile, InstanceConfig};
use wrappings_core::env::Env;
use wrappings_core::error::{IoAction, IoError};
use wrappings_core::exec::{Outcome, Program, Runner};
use wrappings_core::paths::Paths;
use wrappings_core::store::Store;
use wrappings_core::value::ConfigPath;

pub const TEST_EXECUTABLE: &str = "/bin/sh";

pub fn env_paths(root: &Path) -> Paths {
    Paths::from_env(&env_at(root)).unwrap()
}

pub fn env_at(root: &Path) -> Env {
    Env {
        home: Some(root.join("home")),
        config_home: Some(root.join("config")),
        data_home: Some(root.join("data")),
        runtime_dir: Some(root.join("runtime")),
        ..Env::default()
    }
}

#[derive(Debug)]
pub struct TestEnv {
    root: tempfile::TempDir,
}

impl TestEnv {
    pub fn new() -> Self {
        Self::hold(tempfile::tempdir().unwrap())
    }

    pub fn in_directory(parent: &Path) -> Self {
        Self::hold(tempfile::TempDir::new_in(parent).unwrap())
    }

    fn hold(root: tempfile::TempDir) -> Self {
        for directory in ["config", "data", "runtime", "home"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        Self { root }
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn env(&self) -> Env {
        env_at(self.root())
    }

    pub fn paths(&self) -> Paths {
        Paths::from_env(&self.env()).unwrap()
    }

    pub fn store(&self) -> Store {
        Store::new(self.paths())
    }

    pub fn write_preset(&self, name: &str, version: u32, content: &str) {
        let directory = self.paths().presets_dir().to_path_buf();
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(format!("{name}.v{version}.toml")), content).unwrap();
    }

    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root().join(relative)).unwrap()
    }

    pub fn config() -> InstanceConfig {
        ConfigFile::new(
            CONFIG_SCHEMA_VERSION,
            ConfigPath::from_str(TEST_EXECUTABLE).unwrap(),
        )
    }
}

impl Default for TestEnv {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub struct RecordingRunner {
    located: BTreeMap<String, PathBuf>,
    outcome: Outcome,
    captured: Vec<u8>,
    calls: Mutex<Vec<Program>>,
}

impl RecordingRunner {
    pub fn new() -> Self {
        Self {
            located: BTreeMap::new(),
            outcome: Outcome {
                status: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            },
            captured: Vec::new(),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn locating(mut self, name: &str, path: &str) -> Self {
        self.located.insert(name.to_owned(), PathBuf::from(path));
        self
    }

    pub fn returning(mut self, outcome: Outcome) -> Self {
        self.outcome = outcome;
        self
    }

    pub fn capturing(mut self, text: &str) -> Self {
        self.captured = text.as_bytes().to_vec();
        self
    }

    pub fn calls(&self) -> Vec<Program> {
        self.calls.lock().unwrap().clone()
    }
}

impl Default for RecordingRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl Runner for RecordingRunner {
    fn locate(&self, name: &str) -> Option<PathBuf> {
        self.located.get(name).cloned()
    }

    fn run(&self, program: &Program) -> Result<Outcome, IoError> {
        self.calls.lock().unwrap().push(program.clone());
        Ok(self.outcome.clone())
    }

    fn run_attached_closing(
        &self,
        program: &Program,
        held: Vec<std::os::fd::OwnedFd>,
    ) -> Result<Outcome, IoError> {
        drop(held);
        self.run(program)
    }

    fn exec(&self, program: &Program) -> IoError {
        self.calls.lock().unwrap().push(program.clone());
        IoError {
            action: IoAction::Execute,
            path: PathBuf::from(&program.name),
            source: std::io::Error::from(std::io::ErrorKind::Unsupported),
        }
    }

    fn start(&self, program: &Program) -> Result<(), IoError> {
        self.calls.lock().unwrap().push(program.clone());
        Ok(())
    }

    fn start_capturing(
        &self,
        program: &Program,
    ) -> Result<Box<dyn std::io::BufRead + Send>, IoError> {
        self.calls.lock().unwrap().push(program.clone());
        Ok(Box::new(std::io::Cursor::new(self.captured.clone())))
    }
}

use std::ffi::OsString;
use wrappings_core::config::{Filesystem, Launch, Portals, Windowing};
use wrappings_core::host::{Found, Host, RootEntry};
use wrappings_core::name::InstanceName;
use wrappings_core::value::{EnvVarName, Timestamp};

pub const CANONICAL_HOME: &str = "/h";
pub const CANONICAL_RUNTIME: &str = "/rt";

pub fn canonical_env() -> Env {
    Env {
        home: Some(PathBuf::from(CANONICAL_HOME)),
        data_home: Some(PathBuf::from("/d")),
        config_home: Some(PathBuf::from("/c")),
        runtime_dir: Some(PathBuf::from(CANONICAL_RUNTIME)),
        path: Some(
            ["/usr/local/bin", "/usr/bin", "/bin", "/h/.local/bin"]
                .iter()
                .map(PathBuf::from)
                .collect(),
        ),
        wayland_display: Some("wayland-1".to_owned()),
        user: Some("dev".to_owned()),
        lang: Some("en_GB.UTF-8".to_owned()),
        xdg_current_desktop: Some("KDE".to_owned()),
        xdg_session_type: Some("wayland".to_owned()),
        ..Env::default()
    }
}

pub fn canonical_config() -> InstanceConfig {
    let mut config = ConfigFile::new(
        CONFIG_SCHEMA_VERSION,
        ConfigPath::from_str("/usr/bin/demo-app").unwrap(),
    );
    config.windowing = Windowing::Wayland;
    config.audio = true;
    config.launch = Launch {
        executable: ConfigPath::from_str("/usr/bin/demo-app").unwrap(),
        flags: vec!["--ozone-platform=wayland".to_owned()],
        args: Vec::new(),
        environment: BTreeMap::from([(
            EnvVarName::from_str("MOZ_ENABLE_WAYLAND").unwrap(),
            "1".to_owned(),
        )]),
    };
    config.filesystem = Filesystem {
        read_write: vec![ConfigPath::from_str("~/Downloads").unwrap()],
        read_only: vec![ConfigPath::from_str("~/Documents").unwrap()],
    };
    config.portals = Portals::default();
    config
}

pub fn canonical_host() -> Host {
    Host {
        root_entries: ["bin", "lib", "lib64", "sbin"]
            .iter()
            .map(|name| RootEntry::Symlink {
                name: (*name).to_owned(),
                target: PathBuf::from("usr").join(name),
            })
            .collect(),
        opt: true,
        cpu_topology: true,
        launchers: Vec::new(),
        resolv_conf_target: None,
        wayland_socket: Found::Present(PathBuf::from("/rt/wayland-1")),
        pipewire_socket: Found::Present(PathBuf::from("/rt/pipewire-0")),
        pulse_socket: Found::Absent(PathBuf::from("/rt/pulse/native")),
        gpu: None,
    }
}

pub fn demo() -> InstanceName {
    InstanceName::parse("demo").unwrap()
}

pub fn at() -> Timestamp {
    Timestamp::from_secs(1_700_000_000)
}

pub fn words(arguments: &[OsString]) -> Vec<String> {
    arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}
