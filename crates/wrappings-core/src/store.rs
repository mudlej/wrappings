use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::{self, CONFIG_SCHEMA_VERSION, InstanceConfig};
use crate::error::{Error, IoAction, IoError, IoResultExt, SchemaError, StoreError};
use crate::fsatomic;
use crate::lock::{LOCK_BUDGET, Lock};
use crate::name::InstanceName;
use crate::paths::Paths;
use crate::state::{self, InstanceState, STATE_SCHEMA_VERSION};
use crate::value::ContentHash;

#[derive(Debug)]
pub struct Store {
    paths: Paths,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub name: InstanceName,
    pub config: InstanceConfig,
    hash: ContentHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedState {
    pub state: InstanceState,
    pub fault: Option<StateFault>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateFault {
    FromNewerVersion {
        path: PathBuf,
        found: u32,
        supported: u32,
    },
    Unreadable {
        path: PathBuf,
        detail: String,
    },
}

impl Store {
    pub fn new(paths: Paths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn list(&self) -> Result<Vec<InstanceName>, Error> {
        let directory = self.paths.instances_dir();
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Error::Io(io_error(error, IoAction::ReadDir, directory))),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.at(IoAction::ReadDir, directory)?;
            let Some(name) = entry.file_name().to_str().and_then(parse_name) else {
                continue;
            };
            if self.paths.instance_config(&name).is_file() {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn exists(&self, name: &InstanceName) -> Result<bool, Error> {
        let path = self.paths.instance_config(name);
        match std::fs::metadata(&path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::Io(io_error(error, IoAction::Metadata, &path))),
        }
    }

    pub fn create(&self, name: &InstanceName, config: &InstanceConfig) -> Result<Loaded, Error> {
        let config_path = self.paths.instance_config(name);
        let issues = config.validate_values();
        if !issues.is_empty() {
            return Err(Error::Schema(SchemaError::Invalid {
                path: config_path.clone(),
                count: issues.len(),
                issues,
            }));
        }

        self.reap()?;
        let directory = self.paths.instance_dir(name);
        fsatomic::create_dir_all(self.paths.instances_dir())?;

        let lock_path = self.paths.instance_config_lock(name);
        let reserved = match fsatomic::create_dir(&directory) {
            Ok(()) => true,
            Err(error) if error.source.kind() == ErrorKind::AlreadyExists => false,
            Err(error) => return Err(Error::Io(error)),
        };
        let lock = self.lock(name, &lock_path)?;
        if !reserved && !lock.still_current(&lock_path)? {
            return Err(Error::Store(StoreError::Locked { path: lock_path }));
        }
        if config_path.exists() {
            return Err(Error::Store(StoreError::AlreadyExists {
                name: name.as_str().to_owned(),
            }));
        }

        let mut config = config.clone();
        config.schema_version = CONFIG_SCHEMA_VERSION;
        let text = config::render(&config)?;

        let home = self.paths.instance_home(name);
        if !home.is_dir() {
            fsatomic::create_dir(&home)?;
        }
        fsatomic::write_atomic(&config_path, &text)?;

        drop(lock);
        Ok(Loaded {
            name: name.clone(),
            config,
            hash: ContentHash::of_bytes(text.as_bytes()),
        })
    }

    pub fn load(&self, name: &InstanceName) -> Result<Loaded, Error> {
        let path = self.paths.instance_config(name);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Err(not_found(name)),
            Err(error) => return Err(Error::Io(io_error(error, IoAction::Read, &path))),
        };
        Ok(Loaded {
            name: name.clone(),
            config: config::parse_instance(&path, &text)?,
            hash: ContentHash::of_bytes(text.as_bytes()),
        })
    }

    pub fn save(&self, loaded: &mut Loaded) -> Result<(), Error> {
        let name = &loaded.name;
        let path = self.paths.instance_config(name);
        let lock_path = self.paths.instance_config_lock(name);
        let lock = self.lock(name, &lock_path)?;
        if !lock.still_current(&lock_path)? {
            return Err(not_found(name));
        }

        let current = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Err(not_found(name)),
            Err(error) => return Err(Error::Io(io_error(error, IoAction::Read, &path))),
        };
        if ContentHash::of_bytes(current.as_bytes()) != loaded.hash {
            return Err(Error::Store(StoreError::ConcurrentModification { path }));
        }

        loaded.config.schema_version = CONFIG_SCHEMA_VERSION;
        let text = config::render(&loaded.config)?;
        fsatomic::remove_stale_temporaries_for(&self.paths.instance_dir(name), "instance.toml")?;
        fsatomic::write_atomic(&path, &text)?;
        loaded.hash = ContentHash::of_bytes(text.as_bytes());
        Ok(())
    }

    pub fn state(&self, name: &InstanceName) -> Result<LoadedState, Error> {
        let path = self.paths.instance_state(name);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(LoadedState {
                    state: InstanceState::default(),
                    fault: None,
                });
            }
            Err(error) => return Err(Error::Io(io_error(error, IoAction::Read, &path))),
        };
        Ok(read_state(&path, &text))
    }

    pub fn update_state<F>(&self, name: &InstanceName, f: F) -> Result<LoadedState, Error>
    where
        F: FnOnce(&mut InstanceState),
    {
        let path = self.paths.instance_state(name);
        let lock_path = self.paths.instance_state_lock(name);
        let lock = self.lock(name, &lock_path)?;
        if !lock.still_current(&lock_path)? {
            return Err(not_found(name));
        }

        let mut loaded = self.state(name)?;
        f(&mut loaded.state);
        if loaded.fault.is_some() {
            return Ok(loaded);
        }

        loaded.state.schema_version = STATE_SCHEMA_VERSION;
        let text = state::render(&loaded.state)?;
        fsatomic::remove_stale_temporaries_for(&self.paths.instance_dir(name), "state.toml")?;
        fsatomic::write_atomic(&path, &text)?;
        Ok(loaded)
    }

    pub fn delete(&self, name: &InstanceName) -> Result<(), Error> {
        self.reap()?;
        let directory = self.paths.instance_dir(name);
        let config_lock_path = self.paths.instance_config_lock(name);
        let state_lock_path = self.paths.instance_state_lock(name);

        let config_lock = self.lock(name, &config_lock_path)?;
        let state_lock = self.lock(name, &state_lock_path)?;
        if !config_lock.still_current(&config_lock_path)?
            || !state_lock.still_current(&state_lock_path)?
        {
            return Err(not_found(name));
        }
        if !self.paths.instance_config(name).is_file() {
            return Err(not_found(name));
        }

        let deleting = self.paths.deleting_dir();
        fsatomic::create_dir_all(&deleting)?;
        let renamed = loop {
            let target = deleting.join(marker());
            if target.exists() {
                continue;
            }
            match std::fs::rename(&directory, &target) {
                Ok(()) => break target,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(Error::Io(io_error(error, IoAction::Rename, &directory))),
            }
        };

        drop(state_lock);
        drop(config_lock);
        let _ = std::fs::remove_dir_all(&renamed);
        Ok(())
    }

    pub fn reap(&self) -> Result<usize, Error> {
        let deleting = self.paths.deleting_dir();
        let entries = match std::fs::read_dir(&deleting) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(Error::Io(io_error(error, IoAction::ReadDir, &deleting))),
        };
        let mut removed = 0;
        for entry in entries {
            let entry = entry.at(IoAction::ReadDir, &deleting)?;
            if std::fs::remove_dir_all(entry.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn lock(&self, name: &InstanceName, path: &Path) -> Result<Lock, Error> {
        match Lock::acquire(path, LOCK_BUDGET) {
            Err(Error::Io(error)) if error.source.kind() == ErrorKind::NotFound => {
                Err(not_found(name))
            }
            other => other,
        }
    }
}

fn read_state(path: &Path, text: &str) -> LoadedState {
    let found = match config::probe_version(path, text, STATE_SCHEMA_VERSION) {
        Ok(found) => found,
        Err(error) => return unreadable(path, &error),
    };
    if found > STATE_SCHEMA_VERSION {
        return LoadedState {
            state: InstanceState::default(),
            fault: Some(StateFault::FromNewerVersion {
                path: path.to_path_buf(),
                found,
                supported: STATE_SCHEMA_VERSION,
            }),
        };
    }
    match state::parse(path, text) {
        Ok(state) => LoadedState { state, fault: None },
        Err(error) => unreadable(path, &error),
    }
}

fn unreadable(path: &Path, error: &SchemaError) -> LoadedState {
    let mut detail = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        detail = inner.to_string();
        source = inner.source();
    }
    LoadedState {
        state: InstanceState::default(),
        fault: Some(StateFault::Unreadable {
            path: path.to_path_buf(),
            detail,
        }),
    }
}

fn parse_name(raw: &str) -> Option<InstanceName> {
    InstanceName::parse(raw).ok()
}

fn not_found(name: &InstanceName) -> Error {
    Error::Store(StoreError::NotFound {
        name: name.as_str().to_owned(),
    })
}

fn io_error(source: std::io::Error, action: IoAction, path: &Path) -> IoError {
    IoError {
        action,
        path: path.to_path_buf(),
        source,
    }
}

fn marker() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    format!("{nanos}-{}", std::process::id())
}
