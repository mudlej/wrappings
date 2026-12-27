use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::bridge::InstanceId;
use crate::env::Env;
use crate::error::EnvError;
use crate::name::{InstanceName, PresetName};
use crate::portal::PortalIdentity;

pub const DOCUMENTS_DIR: &str = "doc";
pub const BY_APP: &str = "by-app";
pub const FLATPAK_DIR: &str = ".flatpak";
pub const BWRAPINFO_NAME: &str = "bwrapinfo.json";
pub const MIMEAPPS_LIST: &str = "mimeapps.list";
pub const AGENT_SOCKET: &str = "agent.sock";
pub const ENTRY_SUFFIX: &str = ".desktop";

pub fn entry_name(identity: &PortalIdentity) -> String {
    format!("{identity}{ENTRY_SUFFIX}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    home: PathBuf,
    config_home: PathBuf,
    data_home: PathBuf,
    config_dir: PathBuf,
    data_dir: PathBuf,
    instances_dir: PathBuf,
    presets_dir: PathBuf,
    applications_dir: PathBuf,
    autostart_dir: PathBuf,
    data_dirs: Vec<PathBuf>,
    runtime_root: Option<PathBuf>,
}

impl Paths {
    pub fn from_env(env: &Env) -> Result<Self, EnvError> {
        let home = absolute(env.home.as_deref()).ok_or(EnvError::MissingHome)?;
        let config_home =
            absolute(env.config_home.as_deref()).unwrap_or_else(|| home.join(".config"));
        let data_home =
            absolute(env.data_home.as_deref()).unwrap_or_else(|| home.join(".local/share"));
        let data_dir = data_home.join("wrappings");
        let config_dir = config_home.join("wrappings");
        Ok(Self {
            instances_dir: data_dir.join("instances"),
            presets_dir: config_dir.join("presets"),
            applications_dir: data_home.join("applications"),
            autostart_dir: config_home.join("autostart"),
            data_dirs: data_dirs(env),
            runtime_root: runtime_root(env),
            home,
            config_home,
            data_home,
            config_dir,
            data_dir,
        })
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn mimeapps_list(&self) -> PathBuf {
        self.config_home.join(MIMEAPPS_LIST)
    }

    pub fn applications_entry(&self, identity: &PortalIdentity) -> PathBuf {
        self.applications_dir.join(entry_name(identity))
    }

    pub fn autostart_entry(&self, identity: &PortalIdentity) -> PathBuf {
        self.autostart_dir.join(entry_name(identity))
    }

    pub fn config_home(&self) -> &Path {
        &self.config_home
    }

    pub fn data_home(&self) -> &Path {
        &self.data_home
    }

    pub fn systemd_socket(&self) -> Result<PathBuf, EnvError> {
        Ok(self.runtime_root()?.join("systemd/private"))
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn presets_dir(&self) -> &Path {
        &self.presets_dir
    }

    pub fn instances_dir(&self) -> &Path {
        &self.instances_dir
    }

    pub fn deleting_dir(&self) -> PathBuf {
        self.instances_dir.join(".deleting")
    }

    pub fn applications_dir(&self) -> &Path {
        &self.applications_dir
    }

    pub fn autostart_dir(&self) -> &Path {
        &self.autostart_dir
    }

    pub fn data_dirs(&self) -> &[PathBuf] {
        &self.data_dirs
    }

    pub fn instance_dir(&self, name: &InstanceName) -> PathBuf {
        self.instances_dir.join(name.as_str())
    }

    pub fn instance_config(&self, name: &InstanceName) -> PathBuf {
        self.instance_dir(name).join("instance.toml")
    }

    pub fn instance_state(&self, name: &InstanceName) -> PathBuf {
        self.instance_dir(name).join("state.toml")
    }

    pub fn instance_home(&self, name: &InstanceName) -> PathBuf {
        self.instance_dir(name).join("home")
    }

    pub fn instance_config_lock(&self, name: &InstanceName) -> PathBuf {
        self.instance_dir(name).join(".lock.config")
    }

    pub fn instance_state_lock(&self, name: &InstanceName) -> PathBuf {
        self.instance_dir(name).join(".lock.state")
    }

    pub fn preset_file(&self, name: &PresetName, version: u32) -> PathBuf {
        self.presets_dir
            .join(format!("{}.v{version}.toml", name.as_str()))
    }

    pub fn runtime_root(&self) -> Result<&Path, EnvError> {
        self.runtime_root.as_deref().ok_or(EnvError::NoRuntimeDir)
    }

    pub fn runtime_dir(&self) -> Result<PathBuf, EnvError> {
        Ok(self.runtime_root()?.join("wrappings"))
    }

    pub fn instance_runtime_dir(&self, name: &InstanceName) -> Result<PathBuf, EnvError> {
        Ok(self.runtime_dir()?.join(name.as_str()))
    }

    pub fn instance_runtime_lock(&self, name: &InstanceName) -> Result<PathBuf, EnvError> {
        Ok(self.runtime_dir()?.join(format!("{}.lock", name.as_str())))
    }

    pub fn instance_launch_record(&self, name: &InstanceName) -> PathBuf {
        self.instance_dir(name).join("last-launch.toml")
    }

    pub fn instance_session_socket(&self, name: &InstanceName) -> Result<PathBuf, EnvError> {
        Ok(self.instance_runtime_dir(name)?.join("bus"))
    }

    pub fn instance_system_socket(&self, name: &InstanceName) -> Result<PathBuf, EnvError> {
        Ok(self.instance_runtime_dir(name)?.join("system-bus"))
    }

    pub fn instance_agent_socket(&self, name: &InstanceName) -> Result<PathBuf, EnvError> {
        Ok(self.instance_runtime_dir(name)?.join(AGENT_SOCKET))
    }

    pub fn instance_relay_socket(&self, name: &InstanceName) -> Result<PathBuf, EnvError> {
        Ok(self.instance_runtime_dir(name)?.join("relay"))
    }

    pub fn documents_dir(&self) -> Result<PathBuf, EnvError> {
        Ok(self.runtime_root()?.join(DOCUMENTS_DIR))
    }

    pub fn document_dir(&self, identity: &PortalIdentity) -> Result<PathBuf, EnvError> {
        Ok(self.documents_dir()?.join(BY_APP).join(identity.as_str()))
    }

    pub fn instance_bwrapinfo(&self, id: &InstanceId) -> Result<PathBuf, EnvError> {
        Ok(self
            .runtime_root()?
            .join(FLATPAK_DIR)
            .join(id.as_str())
            .join(BWRAPINFO_NAME))
    }
}

fn absolute(value: Option<&Path>) -> Option<PathBuf> {
    value
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
}

fn data_dirs(env: &Env) -> Vec<PathBuf> {
    let configured: Vec<PathBuf> = env
        .data_dirs
        .iter()
        .flatten()
        .filter(|entry| entry.is_absolute())
        .cloned()
        .collect();
    if configured.is_empty() {
        vec![
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share"),
        ]
    } else {
        configured
    }
}

fn runtime_root(env: &Env) -> Option<PathBuf> {
    if let Some(configured) = absolute(env.runtime_dir.as_deref()) {
        return Some(configured);
    }
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    let fallback = PathBuf::from(format!("/run/user/{uid}"));
    std::fs::metadata(&fallback).ok().map(|_| fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env {
            home: Some(PathBuf::from("/home/dev")),
            ..Env::default()
        }
    }

    #[test]
    fn derived_locations_hang_off_the_defaults() {
        let paths = Paths::from_env(&env()).unwrap();
        assert_eq!(
            paths.presets_dir(),
            Path::new("/home/dev/.config/wrappings/presets")
        );
        assert_eq!(
            paths.instances_dir(),
            Path::new("/home/dev/.local/share/wrappings/instances")
        );
    }

    #[test]
    fn preset_files_carry_the_version_in_the_name() {
        let paths = Paths::from_env(&env()).unwrap();
        let name = PresetName::parse("pinta").unwrap();
        assert_eq!(
            paths.preset_file(&name, 1),
            Path::new("/home/dev/.config/wrappings/presets/pinta.v1.toml")
        );
    }
}
