use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] IoError),
    #[error(transparent)]
    Env(#[from] EnvError),
    #[error(transparent)]
    Name(#[from] NameError),
    #[error(transparent)]
    Schema(#[from] SchemaError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Preset(#[from] PresetError),
    #[error(transparent)]
    Launch(#[from] LaunchError),
    #[error(transparent)]
    Desktop(#[from] DesktopError),
    #[error(transparent)]
    Migrate(#[from] MigrateError),
}

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("{path} is not a bubblejail service file, {detail}")]
    Unreadable { path: PathBuf, detail: String },
    #[error("{name} already exists here, so there is nothing to adopt it into")]
    AlreadyHere { name: String },
    #[error("{path} is a symlink to {target}")]
    SymlinkedHome { path: PathBuf, target: PathBuf },
    #[error("{path} is not a directory")]
    NoHome { path: PathBuf },
    #[error("{path} is a mount point, so it belongs to another filesystem")]
    MountPoint { path: PathBuf },
    #[error(
        "{link} points at {target}, which is inside the directory this migration must not write to"
    )]
    LinkIntoRoot { link: PathBuf, target: PathBuf },
    #[error("cannot adopt {name}, it is running, pid {pid} ({program}) has {path} open")]
    Running {
        name: String,
        pid: u32,
        program: String,
        path: PathBuf,
    },
    #[error("cp is not on PATH, so nothing can be cloned")]
    NoCopy,
    #[error("copying {original} failed, {detail}")]
    CopyFailed {
        original: PathBuf,
        reserved: PathBuf,
        status: Option<i32>,
        detail: String,
    },
    #[error("{path} could not be read, {detail}")]
    SourceUnreadable { path: PathBuf, detail: String },
    #[error("{reserved} could not be committed as {committed}, {detail}")]
    CommitFailed {
        reserved: PathBuf,
        committed: PathBuf,
        detail: String,
    },
    #[error("{name} was not adopted from bubblejail")]
    NotAdopted { name: String },
    #[error("{name} records {path}, which is not inside {root}")]
    SourceOutside {
        name: String,
        path: PathBuf,
        root: PathBuf,
    },
    #[error("{name} has no clone at {path}, so the original is all there is")]
    NoClone { name: String, path: PathBuf },
    #[error("{name} has not run successfully since it was adopted")]
    NeverRan { name: String },
    #[error("{path} already exists, and two directories of one name are two profiles")]
    Collision { path: PathBuf },
    #[error("{path} is not an interrupted adoption")]
    NotReserved { path: PathBuf },
    #[error("{from} could not be moved to {to}, {detail}")]
    MoveFailed {
        from: PathBuf,
        to: PathBuf,
        detail: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopError {
    #[error("{path} is not a desktop entry, {reason}")]
    Unparseable { path: PathBuf, reason: String },
    #[error("{path} has changed since wrappings wrote it")]
    LocalEdit { path: PathBuf, keys: Vec<String> },
    #[error("{path} is already in {directory}")]
    SourceInApplications { path: PathBuf, directory: PathBuf },
    #[error("the entry {path} recorded for {name} no longer exists")]
    SourceGone { name: String, path: PathBuf },
    #[error("{name} has no desktop entry")]
    NotGenerated { name: String },
    #[error("{name} has nothing shadowed")]
    NotShadowed { name: String },
    #[error("{path} is a bubblejail launcher that covers the installed entry")]
    Covered { path: PathBuf },
}

#[derive(Debug, thiserror::Error)]
#[error("cannot {action} {path}")]
pub struct IoError {
    pub action: IoAction,
    pub path: PathBuf,
    #[source]
    pub source: std::io::Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoAction {
    Read,
    Write,
    Create,
    Remove,
    Rename,
    Lock,
    ReadDir,
    Metadata,
    Sync,
    Execute,
}

impl fmt::Display for IoAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Create => "create",
            Self::Remove => "remove",
            Self::Rename => "rename",
            Self::Lock => "lock",
            Self::ReadDir => "list",
            Self::Metadata => "inspect",
            Self::Sync => "flush",
            Self::Execute => "execute",
        };
        f.write_str(word)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EnvError {
    #[error("HOME is not set")]
    MissingHome,
    #[error("no runtime directory")]
    NoRuntimeDir,
}

#[derive(Debug, thiserror::Error)]
pub enum NameError {
    #[error("name is empty")]
    Empty,
    #[error("name is {len} bytes, the limit is {max}")]
    TooLong { len: usize, max: usize },
    #[error("name starts with {ch:?}, it must start with a lowercase letter or an underscore")]
    BadStart { ch: char },
    #[error("name contains {ch:?} at position {index}")]
    BadCharacter { ch: char, index: usize },
    #[error("name ends with a dash")]
    TrailingDash,
    #[error("name contains a doubled dash")]
    DoubledDash,
    #[error("{input:?} contains nothing usable as a name")]
    Unusable { input: String },
}

#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("cannot parse {path}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("cannot serialise configuration")]
    Serialize {
        #[source]
        source: toml::ser::Error,
    },
    #[error("{path} has schema_version {found}, this wrappings supports {supported}")]
    VersionTooNew {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    #[error("{path} has schema_version {found}, versions start at 1")]
    VersionInvalid {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    #[error("{path} has no schema_version")]
    VersionMissing { path: PathBuf, supported: u32 },
    #[error("{path} is a preset file but its [preset] table is instance provenance")]
    PresetTableIsProvenance { path: PathBuf },
    #[error("{path} is a preset file but has no [preset] table")]
    PresetTableMissing { path: PathBuf },
    #[error("{path} is not valid UTF-8")]
    NonUtf8Path { path: PathBuf },
    #[error("{count} {} in {path}", if *count == 1 { "problem" } else { "problems" })]
    Invalid {
        path: PathBuf,
        count: usize,
        issues: Vec<ValidationIssue>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    pub field: &'static str,
    pub message: String,
    pub remedy: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("instance {name} already exists")]
    AlreadyExists { name: String },
    #[error("no instance named {name}")]
    NotFound { name: String },
    #[error("{path} is locked by another wrappings process")]
    Locked { path: PathBuf },
    #[error("{path} changed since it was read")]
    ConcurrentModification { path: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub enum PresetError {
    #[error("no preset named {name}")]
    NotFound { name: String },
    #[error("preset {name} has no version {version}")]
    VersionNotFound { name: String, version: u32 },
    #[error(
        "{path} declares {declared} v{declared_version} but is named for {expected} v{expected_version}"
    )]
    NameMismatch {
        path: PathBuf,
        declared: String,
        declared_version: u32,
        expected: String,
        expected_version: u32,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("instance {name} is already running")]
    AlreadyRunning { name: String },
    #[error("instance {name} is running and did not take the arguments, {reason}")]
    HandoffFailed { name: String, reason: String },
    #[error("{name} is not on PATH")]
    MissingProgram { name: &'static str },
    #[error("the transient scope {unit} could not be created, {detail}")]
    ScopeFailed { unit: String, detail: String },
    #[error("the sandbox for {name} was terminated by a signal")]
    Signalled { name: String },
    #[error("the sandbox for {name} never started, {program} exited first")]
    HelperFailed { name: String, program: &'static str },
}

impl Error {
    pub fn remedy(&self) -> Option<String> {
        match self {
            Self::Io(error) => io_remedy(error),
            Self::Env(error) => Some(env_remedy(error)),
            Self::Name(_) => Some(format!(
                "use a name of lowercase letters, digits, underscores and single dashes, starting with a letter or underscore, at most {} bytes",
                crate::name::INSTANCE_NAME_MAX
            )),
            Self::Schema(error) => schema_remedy(error),
            Self::Store(error) => Some(store_remedy(error)),
            Self::Preset(error) => Some(preset_remedy(error)),
            Self::Launch(error) => Some(launch_remedy(error)),
            Self::Desktop(error) => Some(desktop_remedy(error)),
            Self::Migrate(error) => migrate_remedy(error),
        }
    }
}

fn copy_remedy(original: &Path, reserved: &Path, detail: &str) -> String {
    let discard = reserved
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if detail.contains("failed to clone") || detail.contains("Operation not supported") {
        return format!(
            "{} is not on a filesystem that can share extents, adopt it with --copy to copy the bytes instead, and remove what was copied with wrappings migrate discard {discard}",
            original.display()
        );
    }
    format!(
        "nothing was committed, remove what was copied with wrappings migrate discard {discard}, and check what under {} cannot be read",
        original.display()
    )
}

fn migrate_remedy(error: &MigrateError) -> Option<String> {
    match error {
        MigrateError::SymlinkedHome { target, .. } => Some(format!(
            "adopt the directory it points at instead, with --home {}",
            target.display()
        )),
        MigrateError::MountPoint { path } => Some(format!(
            "{} is another filesystem, so adopt it with --home pointing at a directory on this one, or copy it here first",
            path.display()
        )),
        MigrateError::LinkIntoRoot { link, .. } => Some(format!(
            "replace {} with the file it points at, or remove it, then adopt again",
            link.display()
        )),
        MigrateError::Running { .. } => Some("close the application and run this again".to_owned()),
        MigrateError::CopyFailed {
            original,
            reserved,
            detail,
            ..
        } => Some(copy_remedy(original, reserved, detail)),
        MigrateError::CommitFailed { reserved, .. } => Some(format!(
            "nothing was committed and {} holds the clone, remove it with wrappings migrate discard {}",
            reserved.display(),
            reserved
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        )),
        MigrateError::SourceUnreadable { path, .. } => Some(format!(
            "nothing was cloned, a copy that cannot read {} would be a profile with a hole in it, so fix the permissions and adopt again",
            path.display()
        )),
        MigrateError::NotReserved { .. } => Some(
            "only a directory left behind by an interrupted adoption can be discarded, wrappings migrate detect lists them"
                .to_owned(),
        ),
        MigrateError::NoCopy => Some("install coreutils, which provides cp".to_owned()),
        MigrateError::NeverRan { name } => Some(format!(
            "run {name} once and check it works before removing what it came from"
        )),
        MigrateError::NoClone { name, .. } => Some(format!(
            "{name} has nothing of its own, so removing the original would lose the profile"
        )),
        MigrateError::Collision { path } => Some(format!(
            "move or remove {} first, it holds a profile of the same name",
            path.display()
        )),
        MigrateError::AlreadyHere { name } => Some(format!(
            "delete {name} first if the one here is not the one you want to keep"
        )),
        _ => None,
    }
}

fn desktop_remedy(error: &DesktopError) -> String {
    match error {
        DesktopError::Unparseable { path, .. } => {
            format!(
                "fix {} or point desktop.source at another entry",
                path.display()
            )
        }
        DesktopError::LocalEdit { keys, .. } => format!(
            "run the same command with --force to discard the edit to {}",
            keys.join(", ")
        ),
        DesktopError::SourceInApplications { directory, .. } => format!(
            "masking works by directory precedence and nothing sorts above {}, so move or rename that file yourself",
            directory.display()
        ),
        DesktopError::SourceGone { name, .. } => {
            format!("run wrappings desktop remove {name}, or install the application again")
        }
        DesktopError::NotGenerated { name } => {
            format!("run wrappings desktop sync {name} first")
        }
        DesktopError::NotShadowed { name } => {
            format!("run wrappings desktop shadow {name} first")
        }
        DesktopError::Covered { .. } => {
            "hide the bubblejail launcher first, then show the installed entry".to_owned()
        }
    }
}

fn launch_remedy(error: &LaunchError) -> String {
    match error {
        LaunchError::AlreadyRunning { name } => {
            format!("close {name} and start it again, or wait for it to finish")
        }
        LaunchError::HandoffFailed { name, .. } => format!(
            "close {name} and start it again, since starting a second sandbox would put two applications on one private home"
        ),
        LaunchError::MissingProgram { name } => {
            format!("install {name}, or put it on PATH")
        }
        LaunchError::ScopeFailed { unit, .. } => {
            format!("stop the unit with systemctl --user stop {unit}, then run the instance again")
        }
        LaunchError::HelperFailed { program, .. } => format!(
            "read what {program} printed above, and start the instance again once its network can be created"
        ),
        LaunchError::Signalled { .. } => {
            "run the instance again, and look for an out of memory kill if it keeps happening"
                .to_owned()
        }
    }
}

fn io_remedy(error: &IoError) -> Option<String> {
    let path = error.path.display();
    match error.source.kind() {
        std::io::ErrorKind::PermissionDenied => {
            Some(format!("check the ownership and mode of {path}"))
        }
        std::io::ErrorKind::NotFound => Some(format!(
            "{} does not exist",
            error.path.parent().unwrap_or(&error.path).display()
        )),
        std::io::ErrorKind::StorageFull => {
            Some(format!("free space on the filesystem holding {path}"))
        }
        std::io::ErrorKind::ReadOnlyFilesystem => Some(format!("{path} is on a read-only mount")),
        _ => None,
    }
}

fn env_remedy(error: &EnvError) -> String {
    match error {
        EnvError::MissingHome => "set HOME, or pass --config-home and --data-home".to_owned(),
        EnvError::NoRuntimeDir => {
            "pass --runtime-dir, or run inside a session that sets XDG_RUNTIME_DIR".to_owned()
        }
    }
}

fn schema_remedy(error: &SchemaError) -> Option<String> {
    match error {
        SchemaError::Parse { path, .. } => Some(format!(
            "correct {} at the reported line, the accepted keys are listed in the message",
            path.display()
        )),
        SchemaError::Serialize { .. } => None,
        SchemaError::VersionTooNew { path, .. } => Some(format!(
            "upgrade wrappings, or restore the previous version of {}",
            path.display()
        )),
        SchemaError::VersionInvalid {
            path, supported, ..
        }
        | SchemaError::VersionMissing { path, supported } => Some(format!(
            "set schema_version = {supported} in {}",
            path.display()
        )),
        SchemaError::PresetTableIsProvenance { .. } => Some(
            "a preset file's [preset] table needs display_name and summary, not source_hash"
                .to_owned(),
        ),
        SchemaError::PresetTableMissing { .. } => Some(
            "add a [preset] table naming the preset, its version, a display_name and a summary"
                .to_owned(),
        ),
        SchemaError::NonUtf8Path { .. } => {
            Some("rename the file so its path is valid UTF-8".to_owned())
        }
        SchemaError::Invalid { .. } => None,
    }
}

fn store_remedy(error: &StoreError) -> String {
    match error {
        StoreError::AlreadyExists { name } => {
            format!("choose another name, or remove it with wrappings delete {name} --yes")
        }
        StoreError::NotFound { .. } => {
            "run wrappings list to see the instances that exist".to_owned()
        }
        StoreError::Locked { .. } => {
            "another wrappings process is writing this instance, retry in a moment".to_owned()
        }
        StoreError::ConcurrentModification { .. } => {
            "reload the instance and apply the change again".to_owned()
        }
    }
}

fn preset_remedy(error: &PresetError) -> String {
    match error {
        PresetError::NotFound { .. } => {
            "run wrappings preset sync to write the built in presets, then wrappings preset list to see them"
                .to_owned()
        }
        PresetError::VersionNotFound { .. } => {
            "run wrappings preset list to see the versions that exist".to_owned()
        }
        PresetError::NameMismatch {
            declared,
            declared_version,
            ..
        } => format!(
            "rename the file to {declared}.v{declared_version}.toml, or correct its [preset] table"
        ),
    }
}

pub trait IoResultExt<T> {
    fn at(self, action: IoAction, path: &Path) -> Result<T, IoError>;
}

impl<T> IoResultExt<T> for Result<T, std::io::Error> {
    fn at(self, action: IoAction, path: &Path) -> Result<T, IoError> {
        self.map_err(|source| IoError {
            action,
            path: path.to_path_buf(),
            source,
        })
    }
}
