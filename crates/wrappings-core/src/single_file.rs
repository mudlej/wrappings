use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::entry::{Arg, DESKTOP_ENTRY, Entry, Exec};
use crate::error::{Error, IoAction, IoError, IoResultExt};
use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::lock::Lock;
use crate::paths::Paths;

pub const APP_ID: &str = "com.mudlej.wrappings";
pub const COMMAND: &str = "wrappings";
pub const WINDOW: &str = "wrappings-gui";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const PROGRAMS: [&str; 3] = [crate::launch::AGENT, WINDOW, COMMAND];
const ENTRY: &str = include_str!("../../../packaging/com.mudlej.wrappings.desktop");
const ICON: &str = include_str!("../../../packaging/com.mudlej.wrappings.svg");
const OURS: &str = "X-Wrappings-SingleFile=true";
const LOCK_BUDGET: Duration = Duration::from_secs(30);

pub fn folder(paths: &Paths) -> PathBuf {
    paths.home().join(".local/bin")
}

fn note(paths: &Paths) -> PathBuf {
    paths.data_dir().join("single-file")
}

pub fn running_from() -> Option<PathBuf> {
    let mount = PathBuf::from(std::env::var_os("APPDIR")?);
    let program = std::env::current_exe().ok()?;
    (mount.is_absolute() && program.starts_with(&mount))
        .then(|| program.parent().map(Path::to_path_buf))
        .flatten()
}

pub fn placed_version(paths: &Paths) -> Option<String> {
    std::fs::read_to_string(note(paths))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|_| folder(paths).join(COMMAND).is_file())
}

pub fn updates_itself(paths: &Paths, program: &Path) -> bool {
    program.parent() == Some(&folder(paths)) && placed_version(paths).is_some()
}

pub fn numbers(version: &str) -> Option<Vec<u32>> {
    version
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u32>>>()
        .filter(|found| found.len() == 3)
}

pub fn is_newer(candidate: &str, than: &str) -> bool {
    match (numbers(candidate), numbers(than)) {
        (Some(candidate), Some(than)) => candidate > than,
        _ => false,
    }
}

pub fn place(paths: &Paths, runner: &dyn Runner, from: &Path) -> Result<(), Error> {
    let to = folder(paths);
    std::fs::create_dir_all(&to).at(IoAction::Create, &to)?;
    fsatomic::create_dir_all(paths.data_dir())?;
    let _lock = Lock::acquire(&paths.data_dir().join(".lock.single-file"), LOCK_BUDGET)?;
    if placed_version(paths).is_some_and(|placed| is_newer(&placed, VERSION)) {
        return Ok(());
    }
    for name in PROGRAMS {
        put(&from.join(name), &to, name)?;
    }
    keep_entry(paths, runner, &to)?;
    fsatomic::write_atomic(&note(paths), &format!("{VERSION}\n"))?;
    Ok(())
}

fn put(from: &Path, to: &Path, name: &str) -> Result<(), Error> {
    let wanted = std::fs::read(from).at(IoAction::Read, from)?;
    let path = to.join(name);
    if std::fs::read(&path).is_ok_and(|present| present == wanted) {
        return Ok(());
    }
    let beside = to.join(format!(".{name}.new"));
    let written = std::fs::write(&beside, &wanted)
        .and_then(|()| {
            std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o755))?;
            std::fs::rename(&beside, &path)
        })
        .at(IoAction::Write, &path);
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    Ok(written?)
}

fn keep_entry(paths: &Paths, runner: &dyn Runner, programs: &Path) -> Result<(), Error> {
    let entry = paths.applications_dir().join(format!("{APP_ID}.desktop"));
    match std::fs::read_to_string(&entry) {
        Ok(text) if text != ENTRY && !text.lines().any(|line| line == OURS) => return Ok(()),
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(error).at(IoAction::Read, &entry).map_err(Error::Io);
        }
        _ => {}
    }
    let mut wanted = Entry::parse(ENTRY).map_err(|error| {
        Error::Io(IoError {
            action: IoAction::Read,
            path: entry.clone(),
            source: std::io::Error::other(error.to_string()),
        })
    })?;
    let exec = Exec {
        args: vec![Arg::text(&programs.join(WINDOW).to_string_lossy())],
    };
    wanted.set(DESKTOP_ENTRY, "Exec", &exec.render());
    let mut text = wanted.render();
    text.push_str(OURS);
    text.push('\n');
    let icons = paths.data_home().join("icons/hicolor");
    let icon = icons.join("scalable/apps").join(format!("{APP_ID}.svg"));
    for (path, text) in [(&entry, text.as_str()), (&icon, ICON)] {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory).at(IoAction::Create, directory)?;
        }
        if std::fs::read_to_string(path).is_ok_and(|present| present == text) {
            continue;
        }
        fsatomic::write_atomic(path, text)?;
    }
    if icons.join("icon-theme.cache").is_file()
        && let Some(program) = runner.locate("gtk-update-icon-cache")
    {
        let _ = runner.run(&Program::new(
            program,
            ["-qtf".into(), icons.into_os_string()],
        ));
    }
    Ok(())
}
