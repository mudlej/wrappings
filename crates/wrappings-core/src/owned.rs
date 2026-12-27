use std::path::{Path, PathBuf};

use crate::paths::Paths;
use crate::proxy;
use crate::sandbox::AGENT_PATH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owned {
    PrivateHome,
    InstanceStore,
    RuntimeDirectory,
    SessionBusSocket,
    SystemBusSocket,
    DocumentDirectory,
    Helpers,
}

impl Owned {
    pub const ALL: &'static [Self] = &[
        Self::PrivateHome,
        Self::InstanceStore,
        Self::RuntimeDirectory,
        Self::SessionBusSocket,
        Self::SystemBusSocket,
        Self::DocumentDirectory,
        Self::Helpers,
    ];

    pub fn describe(self) -> &'static str {
        match self {
            Self::PrivateHome => "the private home of the instance",
            Self::InstanceStore => "the directory holding every instance",
            Self::RuntimeDirectory => "the runtime directory the sandbox binds its sockets into",
            Self::SessionBusSocket => "the session bus socket the sandbox talks to",
            Self::SystemBusSocket => "the system bus socket the sandbox talks to",
            Self::DocumentDirectory => "the directory the file picker's results appear in",
            Self::Helpers => "the directory holding the sandbox's own helper and theme",
        }
    }

    pub fn destination(self, paths: &Paths) -> Option<PathBuf> {
        match self {
            Self::PrivateHome => Some(paths.home().to_path_buf()),
            Self::InstanceStore => Some(paths.instances_dir().to_path_buf()),
            Self::RuntimeDirectory => paths.runtime_root().ok().map(Path::to_path_buf),
            Self::SessionBusSocket => paths
                .runtime_root()
                .ok()
                .map(proxy::session_socket_in_sandbox),
            Self::SystemBusSocket => Some(PathBuf::from(proxy::SYSTEM_SOCKET_PATH)),
            Self::DocumentDirectory => paths.documents_dir().ok(),
            Self::Helpers => Path::new(AGENT_PATH).parent().map(Path::to_path_buf),
        }
    }
}

pub fn destinations(paths: &Paths) -> Vec<(Owned, PathBuf)> {
    Owned::ALL
        .iter()
        .filter_map(|owned| owned.destination(paths).map(|path| (*owned, path)))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swallowed {
    pub description: &'static str,
    pub is_the_entry: bool,
}

pub fn swallowed_by(paths: &Paths, resolved: &Path) -> Option<Swallowed> {
    destinations(paths)
        .into_iter()
        .find(|(_, path)| path.starts_with(resolved))
        .map(|(owned, path)| Swallowed {
            description: owned.describe(),
            is_the_entry: path == resolved,
        })
}
