use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::error::{Error, IoAction, IoError, IoResultExt, StoreError};
use crate::fsatomic::FILE_MODE;

const LOCKS: &str = "/proc/locks";
pub const LOCK_BUDGET: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_millis(5);

pub fn holder(path: &Path) -> Option<u32> {
    let mut text = String::new();
    File::open(path).ok()?.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

pub fn stop_holder(path: &Path) -> Result<(), String> {
    let Some(held) = holder(path) else {
        return Err(
            "does not name the process that holds its lock, so it cannot be stopped from here"
                .to_owned(),
        );
    };
    let Some(pid) = i32::try_from(held)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return Err(format!(
            "recorded {held} as its process, which is not a process id"
        ));
    };
    rustix::process::kill_process(pid, rustix::process::Signal::TERM)
        .map_err(|error| format!("did not take the signal, {error}"))
}

pub fn is_held(path: &Path) -> bool {
    let Ok(data) = std::fs::metadata(path) else {
        return false;
    };
    let device = format!(
        "{:02x}:{:02x}",
        rustix::fs::major(data.dev()),
        rustix::fs::minor(data.dev())
    );
    std::fs::read_to_string(LOCKS)
        .is_ok_and(|text| names_lock(&text, holder(path), &device, data.ino()))
}

fn names_lock(text: &str, pid: Option<u32>, device: &str, inode: u64) -> bool {
    let pid = pid.map(|pid| pid.to_string());
    let inode = inode.to_string();
    text.lines().any(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [_, "FLOCK", _, _, owner, file, ..] = words.as_slice() else {
            return false;
        };
        file.rsplit_once(':').is_some_and(|(on, held)| {
            held == inode && (on == device || pid.as_deref() == Some(*owner))
        })
    })
}

#[derive(Debug)]
pub struct Lock {
    file: File,
}

impl Lock {
    pub fn acquire(path: &Path, budget: Duration) -> Result<Self, Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(FILE_MODE)
            .open(path)
            .at(IoAction::Lock, path)?;
        let deadline = Instant::now() + budget;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err(Error::Store(StoreError::Locked {
                            path: path.to_path_buf(),
                        }));
                    }
                    std::thread::sleep(RETRY_INTERVAL);
                }
                Err(TryLockError::Error(source)) => {
                    return Err(Error::Io(IoError {
                        action: IoAction::Lock,
                        path: path.to_path_buf(),
                        source,
                    }));
                }
            }
        }
    }

    pub fn note_holder(&mut self, path: &Path) -> Result<(), IoError> {
        self.file.set_len(0).at(IoAction::Write, path)?;
        self.file.rewind().at(IoAction::Write, path)?;
        self.file
            .write_all(format!("{}\n", std::process::id()).as_bytes())
            .at(IoAction::Write, path)?;
        self.file.flush().at(IoAction::Write, path)
    }

    pub fn still_current(&self, path: &Path) -> Result<bool, IoError> {
        let held = self.file.metadata().at(IoAction::Metadata, path)?;
        match std::fs::metadata(path) {
            Ok(current) => Ok(current.dev() == held.dev() && current.ino() == held.ino()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error).at(IoAction::Metadata, path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_lock_is_seen_without_being_taken() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("app.lock");
        assert!(!is_held(&path));
        let mut lock = Lock::acquire(&path, Duration::ZERO).unwrap();
        lock.note_holder(&path).unwrap();
        let line = "1: FLOCK  ADVISORY  WRITE 42 00:26:7 0 EOF";
        assert!(names_lock(line, Some(42), "00:99", 7));
        assert!(names_lock(line, None, "00:26", 7));
        assert!(!names_lock(line, Some(43), "00:99", 7));
        assert!(!names_lock(line, Some(42), "00:26", 8));
        assert!(is_held(&path));
        drop(lock);
        assert!(!is_held(&path));
        assert!(Lock::acquire(&path, Duration::ZERO).is_ok());
    }
}
