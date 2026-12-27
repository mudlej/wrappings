use std::ffi::OsString;
use std::fmt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use crate::config::{
    self, CONFIG_SCHEMA_VERSION, InstanceConfig, Launch, NetworkMode, Portal, Windowing,
};
use crate::dbus::{BusName, OwnPattern};
use crate::error::{Error, IoAction, IoResultExt, MigrateError};
use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::name::InstanceName;
use crate::paths::Paths;
use crate::state::{self, AdoptionKind, AdoptionRecord};
use crate::store::Store;
use crate::value::{ConfigPath, Timestamp};

pub const BUBBLEJAIL: &str = "bubblejail";
pub const INSTANCES: &str = "instances";
pub const SERVICES: &str = "services.toml";
pub const HOME: &str = "home";
pub const REMOVED: &str = "removed-by-wrappings";
pub const MARKER: &str = "adoption-in-progress.toml";
pub const RESERVED: &str = ".reserved-";
pub const COPY: &str = "cp";
pub const REFLINK_ALWAYS: &str = "--reflink=always";
pub const REFLINK_AUTO: &str = "--reflink=auto";
pub const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
pub const STATUS_NOTIFIER: &str = "org.kde.StatusNotifierWatcher";
pub const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2";
pub const PROC: &str = "/proc";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub directory: PathBuf,
    pub services: PathBuf,
    pub home: PathBuf,
}

pub fn root_of(paths: &Paths) -> PathBuf {
    paths
        .data_dir()
        .parent()
        .unwrap_or_else(|| paths.data_dir())
        .join(BUBBLEJAIL)
        .join(INSTANCES)
}

pub fn removed_dir(root: &Path) -> PathBuf {
    root.parent().unwrap_or(root).join(REMOVED)
}

pub fn detect(root: &Path) -> Result<Vec<Candidate>, Error> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::Migrate(MigrateError::SourceUnreadable {
                path: root.to_path_buf(),
                detail: error.to_string(),
            }));
        }
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.at(IoAction::ReadDir, root)?;
        let directory = entry.path();
        let services = directory.join(SERVICES);
        if !services.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        found.push(Candidate {
            name,
            home: directory.join(HOME),
            services,
            directory,
        });
    }
    found.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(found)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Became(String),
    NotTranslated(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub source: String,
    pub outcome: Outcome,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.outcome {
            Outcome::Became(text) => write!(f, "{}  ->  {text}", self.source),
            Outcome::NotTranslated(reason) => {
                write!(f, "{}  ->  not translated, {reason}", self.source)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translated {
    pub config: InstanceConfig,
    pub lines: Vec<Line>,
}

impl Translated {
    pub fn untranslated(&self) -> Vec<&Line> {
        self.lines
            .iter()
            .filter(|line| matches!(line.outcome, Outcome::NotTranslated(_)))
            .collect()
    }
}

const KNOWN: [&str; 15] = [
    "common",
    "wayland",
    "x11",
    "network",
    "pasta_network",
    "pulse_audio",
    "pipewire",
    "direct_rendering",
    "notify",
    "xdg_desktop_portal",
    "systray",
    "v4l",
    "home_share",
    "root_share",
    "mpris",
];

pub fn translate(text: &str, source: &Path) -> Result<Translated, Error> {
    let table: toml::Table = toml::from_str(text).map_err(|error| {
        Error::Migrate(MigrateError::Unreadable {
            path: source.to_path_buf(),
            detail: error.message().to_owned(),
        })
    })?;

    let mut lines = Vec::new();
    let mut config = InstanceConfig {
        schema_version: CONFIG_SCHEMA_VERSION,
        windowing: Windowing::None,
        gpu: false,
        audio: false,
        theme: true,
        launch: Launch {
            executable: ConfigPath::from_str("/bin/false").unwrap_or_else(|_| fallback()),
            flags: Vec::new(),
            args: Vec::new(),
            environment: Default::default(),
        },
        network: config::Network::default(),
        filesystem: config::Filesystem::default(),
        portals: config::Portals::default(),
        dbus: config::Dbus::default(),
        desktop: config::Desktop::default(),
        preset: None,
    };

    let stem = executable(&table, &mut config, &mut lines);

    let wayland = table.contains_key("wayland");
    let x11 = table.contains_key("x11");
    config.windowing = if wayland || x11 {
        Windowing::Wayland
    } else {
        Windowing::None
    };
    if wayland {
        lines.push(became(
            "wayland",
            format!("windowing = {}", word(config.windowing)),
        ));
    }
    if x11 {
        lines.push(not_translated(
            "x11",
            "sandboxes here only use wayland".to_owned(),
        ));
    }

    config.network.mode = if table.contains_key("network") {
        NetworkMode::Full
    } else if table.contains_key("pasta_network") {
        NetworkMode::Isolated
    } else {
        NetworkMode::None
    };
    if table.contains_key("network") {
        lines.push(became("network", "network.mode = full".to_owned()));
    }
    if table.contains_key("pasta_network") {
        lines.push(became(
            "pasta_network",
            "network.mode = isolated".to_owned(),
        ));
    }

    for section in ["pulse_audio", "pipewire"] {
        if table.contains_key(section) {
            config.audio = true;
            lines.push(became(
                section,
                "audio = true, which grants the microphone with playback".to_owned(),
            ));
        }
    }
    if table.contains_key("direct_rendering") {
        config.gpu = true;
        lines.push(became("direct_rendering", "gpu = true".to_owned()));
    }
    if table.contains_key("notify") {
        talk(&mut config, NOTIFICATIONS);
        config.portals.grants.insert(Portal::Notification);
        lines.push(became(
            "notify",
            format!("dbus.session.talk += {NOTIFICATIONS}"),
        ));
    }
    if table.contains_key("systray") {
        talk(&mut config, STATUS_NOTIFIER);
        lines.push(became(
            "systray",
            format!("dbus.session.talk += {STATUS_NOTIFIER}"),
        ));
    }
    if table.contains_key("xdg_desktop_portal") {
        for grant in [
            Portal::FileChooser,
            Portal::FileTransfer,
            Portal::OpenUri,
            Portal::Settings,
        ] {
            config.portals.grants.insert(grant);
        }
        lines.push(became(
            "xdg_desktop_portal",
            "portals.grants = file_chooser, file_transfer, open_uri, settings".to_owned(),
        ));
    }
    if table.contains_key("xdg_desktop_portal") && table.contains_key("pipewire") {
        config.portals.grants.insert(Portal::ScreenCast);
        lines.push(became(
            "pipewire",
            "portals.grants += screen_cast, and the desktop asks before anything is shared"
                .to_owned(),
        ));
    }
    if table.contains_key("v4l") {
        config.portals.grants.insert(Portal::Camera);
        lines.push(became(
            "v4l",
            "portals.grants += camera, as a portal grant rather than a device bind".to_owned(),
        ));
    }
    if table.contains_key("mpris") {
        let pattern = format!("{MPRIS_PREFIX}.{stem}.*");
        match OwnPattern::from_str(&pattern) {
            Ok(own) => {
                config.dbus.session.own.push(own);
                lines.push(became(
                    "mpris",
                    format!("dbus.session.own += {pattern}, derived from the executable name"),
                ));
            }
            Err(error) => lines.push(not_translated(
                "mpris",
                format!("{pattern} is not a name this tool can own, {error}"),
            )),
        }
    }

    home_share(&table, &mut config, &mut lines);
    root_share(&table, &mut config, &mut lines);

    for key in table.keys() {
        if KNOWN.contains(&key.as_str()) {
            continue;
        }
        lines.push(not_translated(
            key,
            "this instance has no equivalent setting".to_owned(),
        ));
    }

    Ok(Translated { config, lines })
}

fn fallback() -> ConfigPath {
    ConfigPath::from_str("/bin/false").unwrap_or_else(|_| unreachable_path())
}

fn unreachable_path() -> ConfigPath {
    ConfigPath::from_str("/").unwrap_or_else(|_| unreachable_path())
}

fn word(windowing: Windowing) -> &'static str {
    match windowing {
        Windowing::None => "none",
        Windowing::Wayland => "wayland",
    }
}

fn became(source: &str, text: String) -> Line {
    Line {
        source: source.to_owned(),
        outcome: Outcome::Became(text),
    }
}

fn not_translated(source: &str, reason: String) -> Line {
    Line {
        source: source.to_owned(),
        outcome: Outcome::NotTranslated(reason),
    }
}

fn talk(config: &mut InstanceConfig, name: &str) {
    if let Ok(parsed) = BusName::from_str(name)
        && !config.dbus.session.talk.contains(&parsed)
    {
        config.dbus.session.talk.push(parsed);
    }
}

fn executable(table: &toml::Table, config: &mut InstanceConfig, lines: &mut Vec<Line>) -> String {
    let Some(common) = table.get("common").and_then(toml::Value::as_table) else {
        lines.push(not_translated(
            "common.executable_name",
            "the file names no executable, so the instance has nothing to run".to_owned(),
        ));
        return "unknown".to_owned();
    };

    let words: Vec<String> = match common.get("executable_name") {
        Some(toml::Value::String(one)) => vec![one.clone()],
        Some(toml::Value::Array(many)) => many
            .iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };

    if let Some(name) = common.get("dbus_name") {
        let names: Vec<String> = match name {
            toml::Value::String(one) => vec![one.clone()],
            toml::Value::Array(many) => many
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        for name in names {
            match OwnPattern::from_str(&name) {
                Ok(own) => {
                    config.dbus.session.own.push(own);
                    lines.push(became(
                        "common.dbus_name",
                        format!("dbus.session.own += {name}"),
                    ));
                }
                Err(error) => lines.push(not_translated(
                    "common.dbus_name",
                    format!("{name} is not a name this tool can own, {error}"),
                )),
            }
        }
    }
    for key in common.keys() {
        if key == "executable_name" || key == "dbus_name" {
            continue;
        }
        lines.push(not_translated(
            &format!("common.{key}"),
            "this instance has no equivalent setting".to_owned(),
        ));
    }

    let Some((first, rest)) = words.split_first() else {
        lines.push(not_translated(
            "common.executable_name",
            "the file names no executable, so the instance has nothing to run".to_owned(),
        ));
        return "unknown".to_owned();
    };

    let stem = Path::new(first)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| first.clone());
    let derived = !first.starts_with('/');
    let path = if derived {
        format!("/usr/bin/{stem}")
    } else {
        first.clone()
    };
    match ConfigPath::from_str(&path) {
        Ok(parsed) => {
            config.launch.executable = parsed;
            let flags = rest.iter().take_while(|word| word.starts_with('-')).count();
            config.launch.flags = rest[..flags].to_vec();
            config.launch.args = rest[flags..].to_vec();
            let mut text = format!("launch.executable = {path}");
            if derived {
                text.push_str(", derived from a bare name and worth checking");
            }
            if flags > 0 {
                text.push_str(&format!(", launch.flags = {}", rest[..flags].join(" ")));
            }
            if flags < rest.len() {
                text.push_str(&format!(", launch.args = {}", rest[flags..].join(" ")));
            }
            lines.push(became("common.executable_name", text));
        }
        Err(error) => lines.push(not_translated(
            "common.executable_name",
            format!("{path} is not a usable executable path, {error}"),
        )),
    }
    stem
}

fn home_share(table: &toml::Table, config: &mut InstanceConfig, lines: &mut Vec<Line>) {
    let Some(section) = table.get("home_share").and_then(toml::Value::as_table) else {
        return;
    };
    let entries: Vec<String> = section
        .get("home_paths")
        .and_then(toml::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if entries.is_empty() {
        lines.push(not_translated(
            "home_share.home_paths",
            "the section carries no paths".to_owned(),
        ));
        return;
    }
    let mut written = Vec::new();
    for entry in entries {
        let text = if entry.starts_with('/') {
            entry.clone()
        } else {
            format!("~/{}", entry.trim_start_matches("./"))
        };
        match ConfigPath::from_str(&text) {
            Ok(path) => {
                written.push(path.as_str().to_owned());
                config.filesystem.read_write.push(path);
            }
            Err(error) => lines.push(not_translated(
                "home_share.home_paths",
                format!("{text} is not a usable path, {error}"),
            )),
        }
    }
    if !written.is_empty() {
        lines.push(became(
            "home_share.home_paths",
            format!("filesystem.read_write = {}", written.join(", ")),
        ));
    }
}

fn root_share(table: &toml::Table, config: &mut InstanceConfig, lines: &mut Vec<Line>) {
    let Some(section) = table.get("root_share").and_then(toml::Value::as_table) else {
        return;
    };
    let mut written = Vec::new();
    let mut refused = Vec::new();
    for (key, value) in section {
        let Some(values) = value.as_array() else {
            continue;
        };
        for entry in values.iter().filter_map(toml::Value::as_str) {
            match ConfigPath::from_str(entry) {
                Ok(path) if entry.starts_with('/') => {
                    written.push(path.as_str().to_owned());
                    config.filesystem.read_write.push(path);
                }
                _ => refused.push(format!("root_share.{key} = {entry}")),
            }
        }
    }
    if !written.is_empty() {
        lines.push(became(
            "root_share",
            format!("filesystem.read_write = {}", written.join(", ")),
        ));
    }
    for entry in refused {
        lines.push(not_translated(
            "root_share",
            format!("{entry} is not an absolute path"),
        ));
    }
    if written.is_empty() && lines.iter().all(|line| line.source != "root_share") {
        lines.push(not_translated(
            "root_share",
            "the section carries no absolute paths".to_owned(),
        ));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    Dangling { link: PathBuf, target: PathBuf },
    Outside { link: PathBuf, target: PathBuf },
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dangling { link, target } => write!(
                f,
                "{} points at {}, which does not exist from the clone, so it was copied broken",
                link.display(),
                target.display()
            ),
            Self::Outside { link, target } => write!(
                f,
                "{} points at {}, which is outside the instance and stays that way",
                link.display(),
                target.display()
            ),
        }
    }
}

pub fn inspect(home: &Path, clone: &Path, root: &Path) -> Result<Vec<Note>, Error> {
    let held = std::fs::symlink_metadata(home)
        .at(IoAction::Metadata, home)
        .map_err(|_| {
            Error::Migrate(MigrateError::NoHome {
                path: home.to_path_buf(),
            })
        })?;
    if held.file_type().is_symlink() {
        let target = std::fs::read_link(home).unwrap_or_default();
        let resolved = normalise(&join(home.parent().unwrap_or(home), &target));
        return Err(Error::Migrate(MigrateError::SymlinkedHome {
            path: home.to_path_buf(),
            target: resolved,
        }));
    }
    if !held.is_dir() {
        return Err(Error::Migrate(MigrateError::NoHome {
            path: home.to_path_buf(),
        }));
    }
    if let Some(parent) = home.parent()
        && let Ok(above) = std::fs::metadata(parent)
        && above.dev() != held.dev()
    {
        return Err(Error::Migrate(MigrateError::MountPoint {
            path: home.to_path_buf(),
        }));
    }

    let mut notes = Vec::new();
    walk(home, home, clone, root, &mut notes)?;
    Ok(notes)
}

fn walk(
    directory: &Path,
    home: &Path,
    clone: &Path,
    root: &Path,
    notes: &mut Vec<Note>,
) -> Result<(), Error> {
    let entries = std::fs::read_dir(directory).map_err(|error| {
        Error::Migrate(MigrateError::SourceUnreadable {
            path: directory.to_path_buf(),
            detail: error.to_string(),
        })
    })?;
    for entry in entries {
        let entry = entry.at(IoAction::ReadDir, directory)?;
        let path = entry.path();
        let kind = entry.file_type().at(IoAction::Metadata, &path)?;
        if kind.is_symlink() {
            let target = std::fs::read_link(&path).at(IoAction::Read, &path)?;
            let inside = path.strip_prefix(home).unwrap_or(&path);
            let from = clone.join(inside);
            let resolved = normalise(&join(from.parent().unwrap_or(&from), &target));
            if resolved.starts_with(root) {
                return Err(Error::Migrate(MigrateError::LinkIntoRoot {
                    link: path,
                    target: resolved,
                }));
            }
            let present = match resolved.strip_prefix(clone) {
                Ok(rest) => home.join(rest).symlink_metadata().is_ok(),
                Err(_) => resolved.symlink_metadata().is_ok(),
            };
            if present {
                if resolved.strip_prefix(clone).is_err() {
                    notes.push(Note::Outside {
                        link: path,
                        target: resolved,
                    });
                }
            } else {
                notes.push(Note::Dangling {
                    link: path,
                    target: resolved,
                });
            }
            continue;
        }
        if kind.is_dir() {
            walk(&path, home, clone, root, notes)?;
        }
    }
    Ok(())
}

fn join(base: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    }
}

pub fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub program: String,
    pub path: PathBuf,
}

pub fn holders(directory: &Path) -> Vec<Holder> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(PROC) else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let descriptors = entry.path().join("fd");
        let Ok(open) = std::fs::read_dir(&descriptors) else {
            continue;
        };
        for held in open.flatten() {
            let Ok(target) = std::fs::read_link(held.path()) else {
                continue;
            };
            if !target.starts_with(directory) {
                continue;
            }
            let program = std::fs::read_to_string(entry.path().join("comm"))
                .map(|text| text.trim().to_owned())
                .unwrap_or_else(|_| "a process".to_owned());
            found.push(Holder {
                pid,
                program,
                path: target,
            });
            break;
        }
    }
    found.sort_by_key(|holder| holder.pid);
    found
}

pub fn supervisors(candidate: &Candidate) -> Vec<Holder> {
    let Ok(entries) = std::fs::read_dir(PROC) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            let words: Vec<String> = line
                .split(|byte| *byte == 0)
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect();
            let program = words.iter().take(3).position(|word| {
                Path::new(word)
                    .file_name()
                    .is_some_and(|name| name == BUBBLEJAIL)
            })?;
            (crate::hiding::named_in(words.get(program + 1..)?)? == candidate.name).then(|| {
                Holder {
                    pid,
                    program: BUBBLEJAIL.to_owned(),
                    path: candidate.directory.clone(),
                }
            })
        })
        .collect()
}

pub fn is_running(candidate: &Candidate) -> bool {
    !supervisors(candidate).is_empty() || !holders(&candidate.directory).is_empty()
}

#[derive(Debug, Default)]
struct NoCopyOnWrite {
    files: Vec<PathBuf>,
    directories: Vec<PathBuf>,
}

impl NoCopyOnWrite {
    fn find(home: &Path) -> Self {
        let mut found = Self::default();
        let mut waiting = vec![PathBuf::new()];
        while let Some(directory) = waiting.pop() {
            let path = home.join(&directory);
            if has_no_copy_on_write(&path) {
                found.directories.push(directory.clone());
            }
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let relative = directory.join(entry.file_name());
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => waiting.push(relative),
                    Ok(kind) if kind.is_file() && has_no_copy_on_write(&entry.path()) => {
                        found.files.push(relative);
                    }
                    _ => {}
                }
            }
        }
        found
    }

    fn prepare(&self, home: &Path, clone: &Path) -> Result<(), Error> {
        for file in &self.files {
            let path = clone.join(file);
            if let Some(parent) = path.parent() {
                fsatomic::create_dir_all(parent)?;
            }
            fsatomic::create_new(&path, "")?;
            if !set_no_copy_on_write(&path) {
                std::fs::remove_file(&path).at(IoAction::Remove, &path)?;
                eprintln!(
                    "warning: {} may have to be copied in full",
                    home.join(file).display()
                );
            }
        }
        Ok(())
    }

    fn finish(&self, clone: &Path) {
        for directory in &self.directories {
            set_no_copy_on_write(&clone.join(directory));
        }
    }
}

fn has_no_copy_on_write(path: &Path) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|file| rustix::fs::ioctl_getflags(&file).ok())
        .is_some_and(|flags| flags.contains(rustix::fs::IFlags::NOCOW))
}

fn set_no_copy_on_write(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    rustix::fs::ioctl_getflags(&file)
        .and_then(|flags| rustix::fs::ioctl_setflags(&file, flags | rustix::fs::IFlags::NOCOW))
        .is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reflink {
    Always,
    Auto,
}

impl Reflink {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Always => REFLINK_ALWAYS,
            Self::Auto => REFLINK_AUTO,
        }
    }
}

pub fn clone_command(program: &Path, source: &Path, destination: &Path, how: Reflink) -> Program {
    Program::new(
        program,
        [
            OsString::from("-a"),
            OsString::from(how.flag()),
            OsString::from("-T"),
            OsString::from("--"),
            source.as_os_str().to_owned(),
            destination.as_os_str().to_owned(),
        ],
    )
}

#[derive(Debug)]
pub struct Request<'a> {
    pub runner: &'a dyn Runner,
    pub store: &'a Store,
    pub root: PathBuf,
    pub candidate: Candidate,
    pub name: InstanceName,
    pub home: Option<PathBuf>,
    pub reflink: Reflink,
    pub now: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adopted {
    pub name: InstanceName,
    pub source: PathBuf,
    pub home: PathBuf,
    pub lines: Vec<Line>,
    pub notes: Vec<Note>,
    pub bytes: u64,
    pub reflink: Reflink,
}

pub fn adopt(request: &Request<'_>) -> Result<Adopted, Error> {
    let paths = request.store.paths();
    let source_home = request
        .home
        .clone()
        .unwrap_or_else(|| request.candidate.home.clone());

    if request.store.exists(&request.name)? {
        return Err(Error::Migrate(MigrateError::AlreadyHere {
            name: request.name.as_str().to_owned(),
        }));
    }

    let text = std::fs::read_to_string(&request.candidate.services)
        .at(IoAction::Read, &request.candidate.services)?;
    let mut translated = translate(&text, &request.candidate.services)?;
    if translated.config.windowing != Windowing::None {
        crate::desktop::complete(paths, &mut translated.config);
    }
    crate::hiding::carry_over(paths, &request.candidate, &mut translated.config);

    let mut held = holders(&request.candidate.directory);
    held.extend(holders(&source_home));
    held.extend(supervisors(&request.candidate));
    if let Some(holder) = held.first() {
        return Err(Error::Migrate(MigrateError::Running {
            name: request.name.as_str().to_owned(),
            pid: holder.pid,
            program: holder.program.clone(),
            path: holder.path.clone(),
        }));
    }

    let reserved = paths.instances_dir().join(format!(
        "{}{RESERVED}{}",
        request.name.as_str(),
        std::process::id()
    ));
    let clone = reserved.join(HOME);
    let notes = inspect(&source_home, &clone, &request.root)?;

    fsatomic::create_dir_all(paths.instances_dir())?;
    fsatomic::create_dir(&reserved)?;
    fsatomic::write_atomic(
        &reserved.join(MARKER),
        &marker_text(&source_home, request.now),
    )?;

    let Some(program) = request.runner.locate(COPY) else {
        return Err(Error::Migrate(MigrateError::NoCopy));
    };
    let uncopied = NoCopyOnWrite::find(&source_home);
    uncopied.prepare(&source_home, &clone)?;
    let command = clone_command(&program, &source_home, &clone, request.reflink);
    match request.runner.run(&command) {
        Ok(outcome) if outcome.succeeded() => {}
        Ok(outcome) => {
            return Err(Error::Migrate(MigrateError::CopyFailed {
                original: source_home,
                reserved,
                status: outcome.status,
                detail: first_line(&outcome.stderr_text()),
            }));
        }
        Err(error) => {
            return Err(Error::Migrate(MigrateError::CopyFailed {
                original: source_home,
                reserved,
                status: None,
                detail: error.to_string(),
            }));
        }
    }

    uncopied.finish(&clone);
    drop_stale_colours(&clone)?;

    let rendered = config::render(&translated.config)?;
    fsatomic::write_atomic(&reserved.join("instance.toml"), &rendered)?;

    let fresh = state::InstanceState {
        adopted_from: Some(AdoptionRecord {
            source: request.candidate.directory.clone(),
            source_kind: AdoptionKind::Bubblejail,
            adopted_at: request.now,
        }),
        ..state::InstanceState::default()
    };
    let state_text = state::render(&fresh)?;
    fsatomic::write_atomic(&reserved.join("state.toml"), &state_text)?;

    let committed = paths.instance_dir(&request.name);
    std::fs::rename(&reserved, &committed).map_err(|error| {
        Error::Migrate(MigrateError::CommitFailed {
            reserved: reserved.clone(),
            committed: committed.clone(),
            detail: error.to_string(),
        })
    })?;
    std::fs::remove_file(committed.join(MARKER)).at(IoAction::Remove, &committed)?;

    Ok(Adopted {
        name: request.name.clone(),
        source: request.candidate.directory.clone(),
        home: paths.instance_home(&request.name),
        lines: translated.lines,
        notes,
        bytes: size_of(&paths.instance_home(&request.name)),
        reflink: request.reflink,
    })
}

fn drop_stale_colours(home: &Path) -> Result<(), Error> {
    let path = home.join(".config/kdeglobals");
    if !std::fs::symlink_metadata(&path).is_ok_and(|held| held.is_file()) {
        return Ok(());
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let kept = crate::theme::without_appearance(&text);
    if kept != text {
        fsatomic::write_replacing(&path, &kept)?;
    }
    Ok(())
}

fn marker_text(source: &Path, now: Timestamp) -> String {
    format!(
        "source = \"{}\"\nstarted_at = {now}\npid = {}\n",
        source.display(),
        std::process::id()
    )
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it failed and said nothing")
        .trim()
        .to_owned()
}

pub fn shares_space(runner: &dyn Runner, paths: &Paths) -> bool {
    let Some(program) = runner.locate(COPY) else {
        return false;
    };
    if fsatomic::create_dir_all(paths.data_dir()).is_err() {
        return false;
    }
    let from = paths
        .data_dir()
        .join(format!(".sharing.{}", std::process::id()));
    let to = from.with_extension("copy");
    let shared = std::fs::write(&from, "wrappings").is_ok()
        && runner
            .run(&clone_command(&program, &from, &to, Reflink::Always))
            .is_ok_and(|outcome| outcome.succeeded());
    let _ = std::fs::remove_file(&from);
    let _ = std::fs::remove_file(&to);
    shared
}

pub fn free_space(paths: &Paths) -> Option<u64> {
    let found = rustix::fs::statvfs(paths.data_dir()).ok()?;
    Some(found.f_bavail.saturating_mul(found.f_frsize))
}

pub fn size_of(directory: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total += size_of(&entry.path());
        } else if let Ok(data) = entry.metadata() {
            total += data.len();
        }
    }
    total
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interrupted {
    pub path: PathBuf,
    pub source: Option<String>,
    pub bytes: u64,
}

pub fn is_reserved(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(RESERVED))
}

pub fn discard(paths: &Paths, name: &str) -> Result<PathBuf, Error> {
    let path = paths.instances_dir().join(name);
    let held = interrupted(paths)?;
    if !held.iter().any(|one| one.path == path) {
        return Err(Error::Migrate(MigrateError::NotReserved { path }));
    }
    std::fs::remove_dir_all(&path).at(IoAction::Remove, &path)?;
    Ok(path)
}

pub fn interrupted(paths: &Paths) -> Result<Vec<Interrupted>, Error> {
    let directory = paths.instances_dir();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::Migrate(MigrateError::SourceUnreadable {
                path: directory.to_path_buf(),
                detail: error.to_string(),
            }));
        }
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_reserved(&path) {
            continue;
        }
        let marker = path.join(MARKER);
        if !marker.is_file() {
            continue;
        }
        let source = std::fs::read_to_string(&marker).ok().and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("source = ").map(str::to_owned))
                .map(|value| value.trim_matches('"').to_owned())
        });
        found.push(Interrupted {
            bytes: size_of(&path),
            path,
            source,
        });
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(found)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub name: InstanceName,
    pub from: PathBuf,
    pub to: PathBuf,
}

pub fn cleanup(store: &Store, root: &Path, name: &InstanceName) -> Result<Moved, Error> {
    let paths = store.paths();
    let state = store.state(name)?.state;
    let started = state.last_started;
    let Some(record) = state.adopted_from else {
        return Err(Error::Migrate(MigrateError::NotAdopted {
            name: name.as_str().to_owned(),
        }));
    };
    if record.source_kind != AdoptionKind::Bubblejail {
        return Err(Error::Migrate(MigrateError::NotAdopted {
            name: name.as_str().to_owned(),
        }));
    }
    if !normalise(&record.source).starts_with(root) {
        return Err(Error::Migrate(MigrateError::SourceOutside {
            name: name.as_str().to_owned(),
            path: record.source,
            root: root.to_path_buf(),
        }));
    }
    let home = paths.instance_home(name);
    if size_of(&home) == 0 {
        return Err(Error::Migrate(MigrateError::NoClone {
            name: name.as_str().to_owned(),
            path: home,
        }));
    }
    if !started.is_some_and(|at| at.as_secs() >= record.adopted_at.as_secs()) {
        return Err(Error::Migrate(MigrateError::NeverRan {
            name: name.as_str().to_owned(),
        }));
    }

    let destination = removed_dir(root).join(name.as_str());
    if destination.exists() {
        return Err(Error::Migrate(MigrateError::Collision {
            path: destination,
        }));
    }
    fsatomic::create_dir_all(&removed_dir(root))?;
    std::fs::rename(&record.source, &destination).map_err(|error| {
        Error::Migrate(MigrateError::MoveFailed {
            from: record.source.clone(),
            to: destination.clone(),
            detail: error.to_string(),
        })
    })?;
    store.update_state(name, |state| {
        if let Some(record) = &mut state.adopted_from {
            record.source = destination.clone();
        }
    })?;
    Ok(Moved {
        name: name.clone(),
        from: record.source,
        to: destination,
    })
}
