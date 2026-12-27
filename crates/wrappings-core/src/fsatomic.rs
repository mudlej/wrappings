use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fs::{MemfdFlags, memfd_create};

use crate::error::{IoAction, IoError, IoResultExt};

pub const DIR_MODE: u32 = 0o700;
pub const FILE_MODE: u32 = 0o600;

pub fn memfd(name: &str, bytes: &[u8]) -> Result<File, IoError> {
    let path = Path::new(name);
    let held = memfd_create(name, MemfdFlags::CLOEXEC)
        .map_err(std::io::Error::from)
        .at(IoAction::Create, path)?;
    let mut file = File::from(held);
    file.write_all(bytes).at(IoAction::Write, path)?;
    file.rewind().at(IoAction::Write, path)?;
    Ok(file)
}

pub fn read_text(path: &Path) -> Result<String, IoError> {
    std::fs::read_to_string(path).at(IoAction::Read, path)
}

pub fn create_dir(path: &Path) -> Result<(), IoError> {
    DirBuilder::new()
        .mode(DIR_MODE)
        .create(path)
        .at(IoAction::Create, path)
}

pub fn create_dir_all(path: &Path) -> Result<(), IoError> {
    DirBuilder::new()
        .mode(DIR_MODE)
        .recursive(true)
        .create(path)
        .at(IoAction::Create, path)
}

pub fn sync_dir(dir: &Path) -> Result<(), IoError> {
    let handle = File::open(dir).at(IoAction::Read, dir)?;
    handle.sync_all().at(IoAction::Sync, dir)
}

pub fn write_atomic(path: &Path, contents: &str) -> Result<(), IoError> {
    replace(path, contents, true)
}

pub fn write_replacing(path: &Path, contents: &str) -> Result<(), IoError> {
    replace(path, contents, false)
}

fn replace(path: &Path, contents: &str, durable: bool) -> Result<(), IoError> {
    let directory = parent_of(path)?;
    let temporary = temporary_path(path)?;

    if let Err(error) = write_new_file(&temporary, contents, durable) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary, path).at(IoAction::Rename, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if durable {
        sync_dir(directory)?;
    }
    Ok(())
}

pub fn create_new(path: &Path, contents: &str) -> Result<bool, IoError> {
    let directory = parent_of(path)?;
    match write_new_file(path, contents, true) {
        Ok(()) => {
            sync_dir(directory)?;
            Ok(true)
        }
        Err(error) if error.source.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn remove_abandoned_temporaries_for(dir: &Path, owned: &str) -> Result<(), IoError> {
    sweep(dir, owned, true)
}

pub fn remove_stale_temporaries_for(dir: &Path, owned: &str) -> Result<(), IoError> {
    sweep(dir, owned, false)
}

fn sweep(dir: &Path, owned: &str, spare_live_writers: bool) -> Result<(), IoError> {
    let prefix = format!(".{owned}.tmp.");
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).at(IoAction::ReadDir, dir),
    };
    for entry in entries {
        let entry = entry.at(IoAction::ReadDir, dir)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let name = match name.strip_prefix('.') {
            Some(inner) if inner.starts_with(&prefix) => inner,
            _ => name,
        };
        if name.starts_with(&prefix) {
            if spare_live_writers && written_by_a_live_process(&name[prefix.len()..]) {
                continue;
            }
            let path = entry.path();
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error).at(IoAction::Remove, &path),
            }
        }
    }
    Ok(())
}

fn written_by_a_live_process(suffix: &str) -> bool {
    let Some(pid) = suffix.split('.').next() else {
        return false;
    };
    if pid.is_empty() || !pid.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    Path::new("/proc").join(pid).exists()
}

fn write_new_file(path: &Path, contents: &str, durable: bool) -> Result<(), IoError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)
        .at(IoAction::Create, path)?;
    file.write_all(contents.as_bytes())
        .at(IoAction::Write, path)?;
    if durable {
        file.sync_all().at(IoAction::Sync, path)?;
    }
    Ok(())
}

fn parent_of(path: &Path) -> Result<&Path, IoError> {
    path.parent().ok_or_else(|| IoError {
        action: IoAction::Write,
        path: path.to_path_buf(),
        source: std::io::Error::from(ErrorKind::InvalidInput),
    })
}

fn temporary_path(path: &Path) -> Result<PathBuf, IoError> {
    let directory = parent_of(path)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| IoError {
            action: IoAction::Write,
            path: path.to_path_buf(),
            source: std::io::Error::from(ErrorKind::InvalidInput),
        })?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    Ok(directory.join(format!(".{name}.tmp.{}.{nanos}", std::process::id())))
}
