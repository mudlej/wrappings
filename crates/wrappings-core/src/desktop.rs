use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::config::InstanceConfig;
use crate::dbus::OwnPattern;
use crate::entry::{self, Arg, Entry, Exec};
use crate::error::{DesktopError, Error, IoError};
use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::handlers::{self, Handlers};
use crate::hiding;
use crate::name::InstanceName;
use crate::paths::Paths;
use crate::portal::PortalIdentity;
use crate::state::{DesktopEntryRecord, Redirected, ShadowedEntry};
use crate::store::Store;
use crate::value::{ConfigPath, ContentHash, EnvVarName, Timestamp};

pub const UPDATE_DATABASE: &str = "update-desktop-database";
pub const VALIDATE: &str = "desktop-file-validate";
pub const DEFAULT_APPLICATIONS: &str = "Default Applications";
pub const STRIPPED: &[&str] = &["TryExec", "DBusActivatable", "Path", "X-Flatpak"];
pub const AUTOSTART_STRIPPED: &[&str] = &["Hidden", "X-GNOME-Autostart-enabled"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    Synthetic,
    Flags(Vec<String>),
    ManyFileCodes(Vec<char>),
    ActionWithoutExec(String),
    ActionWithoutGroup(String),
    UnrewritableAction { action: String, reason: String },
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Synthetic => f.write_str(
                "no installed entry was found, so the launcher carries no icon and no file type associations",
            ),
            Self::Flags(flags) => write!(
                f,
                "the installed entry passes flags this instance does not, {}",
                flags.join(" ")
            ),
            Self::ManyFileCodes(codes) => write!(
                f,
                "the installed entry carries more than one file or url field code, {}, and a command line may contain at most one",
                codes
                    .iter()
                    .map(|code| format!("%{code}"))
                    .collect::<Vec<String>>()
                    .join(" ")
            ),
            Self::ActionWithoutExec(action) => write!(
                f,
                "the action {action} has no Exec, so it does nothing when clicked, which is what it does today"
            ),
            Self::ActionWithoutGroup(action) => write!(
                f,
                "the action {action} is listed with no group of its own, so there is nothing to rewrite"
            ),
            Self::UnrewritableAction { action, reason } => {
                write!(f, "the Exec of the action {action} was left alone, {reason}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derivation {
    pub text: String,
    pub autostart: Option<String>,
    pub notes: Vec<Note>,
}

#[derive(Debug)]
pub struct Request<'a> {
    pub name: &'a InstanceName,
    pub identity: &'a PortalIdentity,
    pub program: &'a Path,
    pub source: Option<&'a Source>,
    pub autostart: bool,
    pub title: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub path: PathBuf,
    pub text: String,
}

impl Source {
    pub fn read(path: &Path) -> Result<Self, IoError> {
        Ok(Self {
            path: path.to_path_buf(),
            text: fsatomic::read_text(path)?,
        })
    }

    pub fn hash(&self) -> ContentHash {
        ContentHash::of_bytes(self.text.as_bytes())
    }
}

pub fn derive(request: &Request<'_>) -> Result<Derivation, DesktopError> {
    let mut notes = Vec::new();
    let generated = match request.source {
        Some(source) => {
            let parsed = Entry::parse(&source.text).map_err(|error| DesktopError::Unparseable {
                path: source.path.clone(),
                reason: error.to_string(),
            })?;
            rewrite(parsed, request, &mut notes)?
        }
        None => {
            notes.push(Note::Synthetic);
            synthetic(request)
        }
    };
    let text = generated.render();
    let autostart = request.autostart.then(|| {
        let mut copy = generated.clone();
        for key in AUTOSTART_STRIPPED {
            copy.remove(entry::DESKTOP_ENTRY, key);
        }
        copy.render()
    });
    Ok(Derivation {
        text,
        autostart,
        notes,
    })
}

fn rewrite(
    mut parsed: Entry,
    request: &Request<'_>,
    notes: &mut Vec<Note>,
) -> Result<Entry, DesktopError> {
    let source_exec = parsed.unescaped(entry::DESKTOP_ENTRY, "Exec");
    let code = match &source_exec {
        Some(value) => {
            let exec = parse_exec(value, request, notes, entry::DESKTOP_ENTRY)?;
            let flags = Exec {
                args: command_of(&exec).to_vec(),
            }
            .flags();
            if !flags.is_empty() {
                notes.push(Note::Flags(flags));
            }
            let codes = exec.file_codes();
            if codes.len() > 1 {
                notes.push(Note::ManyFileCodes(codes));
            }
            exec.best_file_code()
        }
        None => None,
    };
    parsed.set(
        entry::DESKTOP_ENTRY,
        "Exec",
        &launcher(request, code).render(),
    );
    if let Some(title) = request.title {
        set_title(&mut parsed, title);
    } else if !named_after(request, source_exec.as_deref()) {
        for key in parsed.keys(entry::DESKTOP_ENTRY) {
            let key = key.to_string();
            if key != "Name" && !key.starts_with("Name[") {
                continue;
            }
            if let Some(shown) = parsed.value(entry::DESKTOP_ENTRY, &key) {
                let shown = format!("{shown} ({})", request.name);
                parsed.set(entry::DESKTOP_ENTRY, &key, &shown);
            }
        }
    }
    for key in STRIPPED {
        parsed.remove(entry::DESKTOP_ENTRY, key);
    }

    for group in parsed.action_groups() {
        let Some(value) = parsed.unescaped(&group, "Exec") else {
            continue;
        };
        let action = group
            .strip_prefix(entry::ACTION_PREFIX)
            .unwrap_or(&group)
            .to_owned();
        let rewritten = match Exec::parse(&value) {
            Ok(exec) => {
                let mut held = launcher(request, None);
                held.args.extend(
                    command_of(&exec)
                        .iter()
                        .skip(1)
                        .filter(|arg| !arg.is_field())
                        .cloned(),
                );
                held.args.extend(exec.best_file_code().map(Arg::field));
                held
            }
            Err(error) => {
                notes.push(Note::UnrewritableAction {
                    action,
                    reason: error.to_string(),
                });
                continue;
            }
        };
        parsed.set(&group, "Exec", &rewritten.render());
    }
    for action in parsed.list(entry::DESKTOP_ENTRY, "Actions") {
        let group = format!("{}{action}", entry::ACTION_PREFIX);
        if !parsed.has_group(&group) {
            notes.push(Note::ActionWithoutGroup(action));
        } else if parsed.value(&group, "Exec").is_none() {
            notes.push(Note::ActionWithoutExec(action));
        }
    }
    Ok(parsed)
}

fn set_title(entry: &mut Entry, title: &str) {
    entry.remove(entry::DESKTOP_ENTRY, "Name");
    entry.set(entry::DESKTOP_ENTRY, "Name", &entry::escape_value(title));
}

pub fn command_words(text: &str) -> Option<(String, Vec<String>)> {
    let exec = Entry::parse(text)
        .ok()?
        .unescaped(entry::DESKTOP_ENTRY, "Exec")
        .and_then(|value| Exec::parse(&value).ok())?;
    let mut words = command_of(&exec)
        .iter()
        .filter_map(Arg::literal)
        .map(str::to_owned);
    Some((words.next()?, words.collect()))
}

fn command_of(exec: &Exec) -> &[Arg] {
    let launched_by_env = exec
        .program()
        .and_then(Arg::literal)
        .is_some_and(|program| matches!(program, "env" | "/usr/bin/env"));
    if !launched_by_env {
        return &exec.args;
    }
    let assignments = exec
        .args
        .iter()
        .skip(1)
        .take_while(|arg| arg.literal().is_some_and(|text| text.contains('=')))
        .count();
    &exec.args[1 + assignments..]
}

fn assignments_of(exec: &Exec) -> Vec<(String, String)> {
    let command = command_of(exec).len();
    exec.args[..exec.args.len() - command]
        .iter()
        .filter_map(Arg::literal)
        .filter_map(|text| text.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

fn named_after(request: &Request<'_>, exec: Option<&str>) -> bool {
    let name = request.name.as_str();
    let program = exec
        .and_then(|text| Exec::parse(text).ok())
        .and_then(|exec| {
            command_of(&exec)
                .first()
                .and_then(Arg::literal)
                .map(PathBuf::from)
        })
        .and_then(|path| {
            path.file_name()
                .map(|file| file.to_string_lossy().to_lowercase())
        });
    let stem = request
        .source
        .and_then(|source| source.path.file_stem())
        .map(|stem| stem.to_string_lossy().to_lowercase());
    program.as_deref() == Some(name)
        || stem.is_some_and(|stem| {
            stem == name || stem.rsplit('.').next().is_some_and(|last| last == name)
        })
}

fn parse_exec(
    value: &str,
    request: &Request<'_>,
    notes: &mut Vec<Note>,
    group: &str,
) -> Result<Exec, DesktopError> {
    match Exec::parse(value) {
        Ok(exec) => Ok(exec),
        Err(error) => {
            let _ = (notes, group);
            Err(DesktopError::Unparseable {
                path: request
                    .source
                    .map(|source| source.path.clone())
                    .unwrap_or_default(),
                reason: format!("its Exec cannot be read, {error}"),
            })
        }
    }
}

fn launcher(request: &Request<'_>, code: Option<char>) -> Exec {
    let mut args = vec![
        Arg::text(&request.program.to_string_lossy()),
        Arg::text("run"),
        Arg::text(request.name.as_str()),
    ];
    if let Some(code) = code {
        args.push(Arg::field(code));
    }
    Exec { args }
}

fn synthetic(request: &Request<'_>) -> Entry {
    let mut generated = Entry::parse("[Desktop Entry]\n").unwrap_or(Entry::empty());
    generated.set(entry::DESKTOP_ENTRY, "Type", "Application");
    set_title(
        &mut generated,
        request.title.unwrap_or(request.name.as_str()),
    );
    generated.set(
        entry::DESKTOP_ENTRY,
        "Exec",
        &launcher(request, None).render(),
    );
    generated.set(entry::DESKTOP_ENTRY, "Terminal", "false");
    generated.set(entry::DESKTOP_ENTRY, "Icon", request.name.as_str());
    generated
}

pub fn bus_name_of(source: &Path) -> Option<OwnPattern> {
    let stem = source.file_stem()?.to_str()?;
    if stem.split('.').count() < 3 {
        return None;
    }
    OwnPattern::from_str(stem).ok()
}

pub fn complete(paths: &Paths, config: &mut InstanceConfig) {
    let Some(source) = source_running(paths, &config.launch.executable.resolve(paths)) else {
        return;
    };
    config.desktop.generate = true;
    if let Some(name) = bus_name_of(&source)
        && !config.dbus.session.own.contains(&name)
    {
        config.dbus.session.own.push(name);
    }
    if let Ok(parsed) = std::fs::read_to_string(&source)
        .map_err(|_| ())
        .and_then(|text| Entry::parse(&text).map_err(|_| ()))
    {
        config.portals.app_marker = parsed
            .list(entry::DESKTOP_ENTRY, "Categories")
            .iter()
            .any(|category| category == "KDE");
        if let Some(exec) = parsed
            .unescaped(entry::DESKTOP_ENTRY, "Exec")
            .and_then(|text| Exec::parse(&text).ok())
        {
            for (name, value) in assignments_of(&exec) {
                if let Ok(name) = EnvVarName::from_str(&name) {
                    config.launch.environment.entry(name).or_insert(value);
                }
            }
        }
    }
    config.desktop.source = source
        .to_str()
        .and_then(|text| ConfigPath::from_str(text).ok());
}

fn source_running(paths: &Paths, executable: &Path) -> Option<PathBuf> {
    let program = executable.file_name()?;
    let mut found: Vec<PathBuf> = Vec::new();
    for directory in paths.data_dirs() {
        let Ok(entries) = std::fs::read_dir(directory.join("applications")) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|kind| kind != "desktop") {
                continue;
            }
            let Some(parsed) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| Entry::parse(&text).ok())
            else {
                continue;
            };
            let hidden = ["NoDisplay", "Hidden"]
                .iter()
                .any(|key| parsed.value(entry::DESKTOP_ENTRY, key) == Some("true"));
            let named = path.file_stem().is_some_and(|stem| {
                stem.to_string_lossy()
                    .to_lowercase()
                    .contains(&program.to_string_lossy().to_lowercase())
            });
            let runs = parsed
                .value(entry::DESKTOP_ENTRY, "Exec")
                .and_then(|text| Exec::parse(text).ok())
                .filter(|exec| named || command_of(exec).iter().skip(1).all(Arg::is_field))
                .and_then(|exec| {
                    command_of(&exec)
                        .first()
                        .and_then(Arg::literal)
                        .map(PathBuf::from)
                });
            let matches = runs.is_some_and(|runs| {
                if runs.is_absolute() {
                    runs == executable
                        || std::fs::canonicalize(&runs).ok().is_some_and(|real| {
                            std::fs::canonicalize(executable).is_ok_and(|ours| ours == real)
                        })
                } else {
                    runs.as_os_str() == program
                }
            });
            if matches && !hidden {
                found.push(path);
            }
        }
    }
    found.sort_by_key(|path| (path.as_os_str().len(), path.clone()));
    found.into_iter().next()
}

pub fn source_for(
    paths: &Paths,
    config: &InstanceConfig,
    candidates: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(configured) = &config.desktop.source {
        let resolved = configured.resolve(paths);
        return resolved.is_file().then_some(resolved);
    }
    let mut names: Vec<String> = candidates
        .iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();
    if let Some(program) = config.launch.executable.resolve(paths).file_name() {
        names.push(format!(
            "{}{}",
            program.to_string_lossy(),
            crate::paths::ENTRY_SUFFIX
        ));
    }
    let mut directories = vec![paths.applications_dir().to_path_buf()];
    directories.extend(
        paths
            .data_dirs()
            .iter()
            .map(|directory| directory.join("applications")),
    );
    for name in names {
        for directory in &directories {
            let candidate = directory.join(&name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drift {
    Current,
    SourceChanged,
    LocalEdit,
    Both,
    SourceGone,
}

pub fn drift(record: &DesktopEntryRecord) -> Drift {
    let edited = match std::fs::read(&record.generated_path) {
        Ok(bytes) => ContentHash::of_bytes(&bytes) != record.generated_hash,
        Err(_) => true,
    };
    let Ok(bytes) = std::fs::read(&record.source_path) else {
        return Drift::SourceGone;
    };
    match (ContentHash::of_bytes(&bytes) != record.source_hash, edited) {
        (false, false) => Drift::Current,
        (true, false) => Drift::SourceChanged,
        (false, true) => Drift::LocalEdit,
        (true, true) => Drift::Both,
    }
}

pub fn edited_keys(record: &DesktopEntryRecord, derived: &str) -> Vec<String> {
    let Ok(written) = std::fs::read_to_string(&record.generated_path) else {
        return vec![format!("{} is gone", record.generated_path.display())];
    };
    match (Entry::parse(&written), Entry::parse(derived)) {
        (Ok(before), Ok(after)) => differences_between(&before, &after),
        _ => vec![record.generated_path.display().to_string()],
    }
}

pub fn flags_line(flags: &[String]) -> String {
    crate::value::toml_list("flags", flags)
}

pub fn source_drifted(record: &DesktopEntryRecord) -> bool {
    let Ok(bytes) = std::fs::read(&record.source_path) else {
        return false;
    };
    ContentHash::of_bytes(&bytes) != record.source_hash
}

pub fn differences_between(before: &Entry, after: &Entry) -> Vec<String> {
    let mut found = Vec::new();
    for group in after.groups() {
        for key in after.keys(group) {
            let old = before.value(group, &key.to_string());
            let new = after.value(group, &key.to_string());
            if old != new {
                found.push(format!("{group}/{key}"));
            }
        }
    }
    for group in before.groups() {
        if !after.has_group(group) {
            found.push(format!("{group} was removed"));
            continue;
        }
        for key in before.keys(group) {
            if after.value(group, &key.to_string()).is_none()
                && before.value(group, &key.to_string()).is_some()
            {
                found.push(format!("{group}/{key} was removed"));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

pub fn mask_text(name: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName={name}\nNoDisplay=true\nHidden=true\n")
}

pub fn mask_for(paths: &Paths, source: &Path) -> Result<PathBuf, DesktopError> {
    let directory = paths.applications_dir();
    if source.parent() == Some(directory) {
        return Err(DesktopError::SourceInApplications {
            path: source.to_path_buf(),
            directory: directory.to_path_buf(),
        });
    }
    let Some(name) = source.file_name() else {
        return Err(DesktopError::SourceInApplications {
            path: source.to_path_buf(),
            directory: directory.to_path_buf(),
        });
    };
    Ok(directory.join(name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Associations {
    entries: Vec<(String, String)>,
    present: bool,
}

impl Associations {
    pub fn read(paths: &Paths) -> Self {
        let path = paths.mimeapps_list();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self {
                entries: Vec::new(),
                present: false,
            };
        };
        let Ok(parsed) = Entry::parse_associations(&text) else {
            return Self {
                entries: Vec::new(),
                present: true,
            };
        };
        let entries = parsed
            .keys(DEFAULT_APPLICATIONS)
            .into_iter()
            .filter_map(|key| {
                parsed
                    .value(DEFAULT_APPLICATIONS, &key.to_string())
                    .map(|value| (key.to_string(), value.to_owned()))
            })
            .collect();
        Self {
            entries,
            present: true,
        }
    }

    pub fn present(&self) -> bool {
        self.present
    }

    pub fn naming(&self, basename: &str) -> Vec<(String, String)> {
        self.entries
            .iter()
            .filter(|(_, value)| names(value, basename))
            .cloned()
            .collect()
    }

    pub fn value_of(&self, mime_type: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(held, _)| held == mime_type)
            .map(|(_, value)| value.as_str())
    }
}

pub fn names(value: &str, basename: &str) -> bool {
    entry::split_list(value).iter().any(|item| item == basename)
}

pub fn redirect(paths: &Paths, from: &str, to: &str) -> Result<Vec<Redirected>, Error> {
    let path = paths.mimeapps_list();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(Vec::new());
    };
    let mut parsed =
        Entry::parse_associations(&text).map_err(|error| DesktopError::Unparseable {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    let mut redirected = Vec::new();
    for key in parsed.keys(DEFAULT_APPLICATIONS) {
        let name = key.to_string();
        let Some(value) = parsed.value(DEFAULT_APPLICATIONS, &name) else {
            continue;
        };
        if !names(value, from) {
            continue;
        }
        redirected.push(Redirected {
            mime_type: name.clone(),
            previous: value.to_owned(),
        });
        parsed.set(DEFAULT_APPLICATIONS, &name, to);
    }
    if !redirected.is_empty() {
        write_text(&path, &parsed.render())?;
    }
    Ok(redirected)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restored {
    PutBack { mime_type: String, value: String },
    Removed { mime_type: String, value: String },
    LeftAlone { mime_type: String, value: String },
}

impl fmt::Display for Restored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PutBack { mime_type, value } => {
                write!(f, "{mime_type} opens with {value} again")
            }
            Self::Removed { mime_type, value } => write!(
                f,
                "{mime_type} has no default now, because {value} does not resolve to an entry that can launch"
            ),
            Self::LeftAlone { mime_type, value } => {
                write!(
                    f,
                    "{mime_type} was left naming {value}, which was chosen after the shadow"
                )
            }
        }
    }
}

pub fn restore(paths: &Paths, ours: &str, recorded: &[Redirected]) -> Result<Vec<Restored>, Error> {
    let path = paths.mimeapps_list();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(Vec::new());
    };
    let mut parsed =
        Entry::parse_associations(&text).map_err(|error| DesktopError::Unparseable {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    let mut report = Vec::new();
    let mut changed = false;
    for record in recorded {
        let current = parsed
            .value(DEFAULT_APPLICATIONS, &record.mime_type)
            .unwrap_or_default()
            .to_owned();
        if !names(&current, ours) {
            report.push(Restored::LeftAlone {
                mime_type: record.mime_type.clone(),
                value: current,
            });
            continue;
        }
        if !record.previous.is_empty() && launchable(paths, &record.previous) {
            parsed.set(DEFAULT_APPLICATIONS, &record.mime_type, &record.previous);
            report.push(Restored::PutBack {
                mime_type: record.mime_type.clone(),
                value: record.previous.clone(),
            });
        } else {
            parsed.remove(DEFAULT_APPLICATIONS, &record.mime_type);
            report.push(Restored::Removed {
                mime_type: record.mime_type.clone(),
                value: record.previous.clone(),
            });
        }
        changed = true;
    }
    if changed {
        write_text(&path, &parsed.render())?;
    }
    Ok(report)
}

pub fn launchable(paths: &Paths, value: &str) -> bool {
    entry::split_list(value)
        .iter()
        .filter(|basename| !basename.is_empty())
        .all(|basename| resolves(paths, basename))
}

fn resolves(paths: &Paths, basename: &str) -> bool {
    let mut directories = vec![paths.applications_dir().to_path_buf()];
    directories.extend(
        paths
            .data_dirs()
            .iter()
            .map(|directory| directory.join("applications")),
    );
    for directory in directories {
        let candidate = directory.join(basename);
        let Ok(text) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(parsed) = Entry::parse(&text) else {
            return false;
        };
        return parsed.value(entry::DESKTOP_ENTRY, "Hidden") != Some("true");
    }
    false
}

pub fn lost_defaults(paths: &Paths, shadowed: &[ShadowedEntry]) -> Vec<(String, String, String)> {
    if shadowed.is_empty() {
        return Vec::new();
    }
    let associations = Associations::read(paths);
    let mut lost = Vec::new();
    for record in shadowed {
        let Some(basename) = record.masking_path.file_name() else {
            continue;
        };
        let basename = basename.to_string_lossy().into_owned();
        for (mime_type, value) in associations.naming(&basename) {
            lost.push((mime_type, value, basename.clone()));
        }
    }
    lost
}

pub fn write_text(path: &Path, text: &str) -> Result<(), Error> {
    if let Some(directory) = path.parent() {
        fsatomic::create_dir_all(directory)?;
    }
    fsatomic::write_replacing(path, text)?;
    Ok(())
}

pub fn update_database(runner: &dyn Runner, paths: &Paths) -> Result<(), String> {
    let Some(program) = runner.locate(UPDATE_DATABASE) else {
        return Err(format!(
            "{UPDATE_DATABASE} is not on PATH, so the launcher works and file type associations wait for a cache rebuild"
        ));
    };
    let program = Program::new(program, [paths.applications_dir()]);
    match runner.run(&program) {
        Ok(outcome) if outcome.succeeded() => Ok(()),
        Ok(outcome) => Err(format!(
            "{UPDATE_DATABASE} refused the applications directory, {}",
            outcome.stderr_text().trim()
        )),
        Err(error) => Err(format!("{error}")),
    }
}

pub fn record(source: Option<&Source>, generated: &Path, text: &str) -> DesktopEntryRecord {
    DesktopEntryRecord {
        source_path: source.map(|source| source.path.clone()).unwrap_or_default(),
        source_hash: source
            .map(Source::hash)
            .unwrap_or_else(|| ContentHash::of_bytes(&[])),
        generated_path: generated.to_path_buf(),
        generated_hash: ContentHash::of_bytes(text.as_bytes()),
        written_at: Timestamp::now(),
    }
}

#[derive(Debug)]
pub struct Manager<'a> {
    pub store: &'a Store,
    pub runner: &'a dyn Runner,
    pub program: &'a Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    pub generated: PathBuf,
    pub autostart: Option<PathBuf>,
    pub notes: Vec<Note>,
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub generated: Option<PathBuf>,
    pub source: Option<PathBuf>,
    pub drift: Option<Drift>,
    pub differences: Vec<String>,
    pub synthetic: bool,
    pub shadowed: Vec<ShadowedEntry>,
    pub lost: Vec<Lost>,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    pub mime_type: String,
    pub took_it: String,
    pub ours: String,
    pub taker_is_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shadowing {
    pub mask: PathBuf,
    pub original: PathBuf,
    pub redirected: Vec<Redirected>,
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub deleted: Vec<PathBuf>,
    pub restored: Vec<Restored>,
    pub database: Option<String>,
}

impl Manager<'_> {
    pub(crate) fn paths(&self) -> &Paths {
        self.store.paths()
    }

    pub(crate) fn identity(&self, name: &InstanceName) -> PortalIdentity {
        PortalIdentity::for_instance(name)
    }

    fn candidates(&self, config: &InstanceConfig) -> Vec<PathBuf> {
        let Some(provenance) = &config.preset else {
            return Vec::new();
        };
        let Ok((file, _)) = crate::preset::load(self.paths(), &provenance.name, provenance.version)
        else {
            return Vec::new();
        };
        let Some(definition) = &file.preset else {
            return Vec::new();
        };
        definition
            .desktop_candidates
            .iter()
            .map(|candidate| candidate.resolve(self.paths()))
            .collect()
    }

    pub fn source_of(&self, name: &InstanceName, config: &InstanceConfig) -> Option<PathBuf> {
        source_for(self.paths(), config, &self.candidates(config)).or_else(|| {
            let _ = name;
            None
        })
    }

    pub fn sync(&self, name: &InstanceName, force: bool) -> Result<Synced, Error> {
        let loaded = self.store.load(name)?;
        let config = loaded.config;
        let held = self.store.state(name)?.state;
        let identity = self.identity(name);
        let source = match self.source_of(name, &config) {
            Some(path) => Some(Source::read(&path)?),
            None => None,
        };
        let derivation = derive(&Request {
            name,
            identity: &identity,
            program: self.program,
            source: source.as_ref(),
            autostart: config.desktop.autostart,
            title: config.desktop.name.as_deref(),
        })?;
        if let Some(record) = &held.desktop_entry
            && !force
            && matches!(drift(record), Drift::LocalEdit | Drift::Both)
        {
            return Err(Error::Desktop(DesktopError::LocalEdit {
                path: record.generated_path.clone(),
                keys: edited_keys(record, &derivation.text),
            }));
        }

        let generated = self.paths().applications_entry(&identity);
        let others = if generated.exists() {
            Vec::new()
        } else {
            self.opened_by_others(&derivation.text, source.as_ref())
        };
        write_text(&generated, &derivation.text)?;
        let entry_record = record(source.as_ref(), &generated, &derivation.text);

        let autostart = match &derivation.autostart {
            Some(text) => {
                let path = self.paths().autostart_entry(&identity);
                write_text(&path, text)?;
                Some((path, ContentHash::of_bytes(text.as_bytes())))
            }
            None => None,
        };
        let previous_autostart = held.autostart_entry.clone();
        let written = autostart.clone();
        self.store.update_state(name, move |state| {
            state.desktop_entry = Some(entry_record);
            state.autostart_entry = written.map(|(path, hash)| crate::state::AutostartRecord {
                generated_path: path,
                generated_hash: hash,
                written_at: Timestamp::now(),
            });
        })?;
        if autostart.is_none()
            && let Some(record) = previous_autostart
        {
            let _ = std::fs::remove_file(&record.generated_path);
        }

        let database = update_database(self.runner, self.paths()).err();
        let ours = crate::paths::entry_name(&identity);
        let now = Handlers::read(self.paths());
        let taken: Vec<(String, String)> = others
            .into_iter()
            .filter(|(kind, _)| now.opens(self.paths(), kind).as_deref() == Some(&ours))
            .collect();
        handlers::choose(self.paths(), &taken)?;

        Ok(Synced {
            generated,
            autostart: autostart.map(|(path, _)| path),
            notes: derivation.notes,
            database,
        })
    }

    fn opened_by_others(&self, launcher: &str, source: Option<&Source>) -> Vec<(String, String)> {
        let Ok(parsed) = Entry::parse(launcher) else {
            return Vec::new();
        };
        let own = source.and_then(|source| source.path.file_name()?.to_str());
        let before = Handlers::read(self.paths());
        parsed
            .list(entry::DESKTOP_ENTRY, "MimeType")
            .into_iter()
            .filter_map(|kind| {
                let name = before.opens(self.paths(), &kind)?;
                (Some(name.as_str()) != own).then_some((kind, name))
            })
            .collect()
    }

    pub fn status(&self, name: &InstanceName) -> Result<Status, Error> {
        let loaded = self.store.load(name)?;
        let config = loaded.config;
        let held = self.store.state(name)?.state;
        let identity = self.identity(name);
        let generated = self.paths().applications_entry(&identity);
        let source = self.source_of(name, &config);

        let mut differences = Vec::new();
        let mut notes = Vec::new();
        let mut synthetic = source.is_none();
        if let (Some(path), Some(record)) = (&source, &held.desktop_entry)
            && let (Ok(current), Ok(written)) = (
                Source::read(path),
                std::fs::read_to_string(&record.generated_path),
            )
        {
            let derived = derive(&Request {
                name,
                identity: &identity,
                program: self.program,
                source: Some(&current),
                autostart: config.desktop.autostart,
                title: config.desktop.name.as_deref(),
            })?;
            notes = derived.notes;
            synthetic = false;
            if let (Ok(before), Ok(after)) = (Entry::parse(&written), Entry::parse(&derived.text)) {
                differences = differences_between(&before, &after);
            }
        }

        Ok(Status {
            generated: generated.is_file().then_some(generated),
            source,
            drift: held.desktop_entry.as_ref().map(drift),
            differences,
            synthetic,
            shadowed: held.shadowed.clone(),
            lost: self.lost(&held.shadowed, &identity),
            notes,
        })
    }

    fn lost(&self, shadowed: &[ShadowedEntry], identity: &PortalIdentity) -> Vec<Lost> {
        let ours = crate::paths::entry_name(identity);
        lost_defaults(self.paths(), shadowed)
            .into_iter()
            .map(|(mime_type, took_it, _)| Lost {
                taker_is_hidden: !launchable(self.paths(), &took_it),
                mime_type,
                took_it,
                ours: ours.clone(),
            })
            .collect()
    }

    pub fn shadow(&self, name: &InstanceName) -> Result<Shadowing, Error> {
        let loaded = self.store.load(name)?;
        let config = loaded.config;
        let held = self.store.state(name)?.state;
        let identity = self.identity(name);
        let source = held
            .desktop_entry
            .as_ref()
            .map(|record| record.source_path.clone())
            .filter(|path| path.is_file())
            .or_else(|| self.source_of(name, &config))
            .ok_or_else(|| DesktopError::NotGenerated {
                name: name.as_str().to_owned(),
            })?;
        let mask = mask_for(self.paths(), &source)?;
        let mut kept = None;
        if mask.is_file() && !hiding::is_mask(&mask) {
            let own = Source::read(&mask)?;
            if hiding::bubblejail_instance(&own.text).is_some() {
                return Ok(Shadowing {
                    mask,
                    original: source,
                    redirected: Vec::new(),
                    database: None,
                });
            }
            kept = Some(self.keep(&mask, false)?);
        }
        let display = Source::read(&source)
            .ok()
            .and_then(|source| {
                Entry::parse(&source.text).ok().and_then(|parsed| {
                    parsed
                        .value(entry::DESKTOP_ENTRY, "Name")
                        .map(str::to_owned)
                })
            })
            .unwrap_or_else(|| name.as_str().to_owned());
        write_text(&mask, &mask_text(&display))?;

        let basename = source
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ours = crate::paths::entry_name(&identity);
        let found = redirect(self.paths(), &basename, &ours)?;

        let record = ShadowedEntry {
            original_path: source.clone(),
            masking_path: mask.clone(),
            written_at: Timestamp::now(),
            redirected: found.clone(),
        };
        let stored = record.clone();
        self.store.update_state(name, move |state| {
            merge_shadow(state, stored);
            state.kept.extend(kept);
        })?;

        Ok(Shadowing {
            mask,
            original: source,
            redirected: found,
            database: update_database(self.runner, self.paths()).err(),
        })
    }

    pub fn unshadow(&self, name: &InstanceName) -> Result<Removed, Error> {
        let held = self.store.state(name)?.state;
        if held.shadowed.is_empty() {
            return Err(Error::Desktop(DesktopError::NotShadowed {
                name: name.as_str().to_owned(),
            }));
        }
        let identity = self.identity(name);
        let ours = crate::paths::entry_name(&identity);
        let mut deleted = Vec::new();
        let mut restored = Vec::new();
        for record in &held.shadowed {
            if hiding::is_mask(&record.masking_path)
                && !self.masked_by_another(name, &record.masking_path)
                && std::fs::remove_file(&record.masking_path).is_ok()
            {
                deleted.push(record.masking_path.clone());
            }
            restored.extend(restore(self.paths(), &ours, &record.redirected)?);
        }
        let mut back = Vec::new();
        for kept in held.kept.iter().filter(|kept| !kept.bubblejail) {
            if self.put_back(kept)? {
                back.push(kept.kept.clone());
            }
        }
        self.store.update_state(name, |state| {
            state.shadowed.clear();
            state.kept.retain(|kept| !back.contains(&kept.kept));
        })?;
        Ok(Removed {
            deleted,
            restored,
            database: update_database(self.runner, self.paths()).err(),
        })
    }

    pub fn remove(&self, name: &InstanceName) -> Result<Removed, Error> {
        let held = self.store.state(name)?.state;
        let mut removed = if held.shadowed.is_empty() {
            Removed {
                deleted: Vec::new(),
                restored: Vec::new(),
                database: None,
            }
        } else {
            self.unshadow(name)?
        };
        self.put_everything_back(name)?;
        let identity = self.identity(name);
        for path in [
            self.paths().applications_entry(&identity),
            self.paths().autostart_entry(&identity),
        ] {
            if std::fs::remove_file(&path).is_ok() {
                removed.deleted.push(path);
            }
        }
        self.store.update_state(name, |state| {
            state.desktop_entry = None;
            state.autostart_entry = None;
        })?;
        removed.database = update_database(self.runner, self.paths()).err();
        Ok(removed)
    }
}

fn merge_shadow(state: &mut crate::state::InstanceState, record: ShadowedEntry) {
    if let Some(held) = state
        .shadowed
        .iter_mut()
        .find(|held| held.original_path == record.original_path)
    {
        for redirected in record.redirected {
            if !held
                .redirected
                .iter()
                .any(|existing| existing.mime_type == redirected.mime_type)
            {
                held.redirected.push(redirected);
            }
        }
        held.masking_path = record.masking_path;
        held.written_at = record.written_at;
        return;
    }
    state.shadowed.push(record);
}
