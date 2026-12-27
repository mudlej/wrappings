use std::collections::BTreeSet;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use crate::config::{NetworkMode, Windowing};
use crate::env::Env;
use crate::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub root_entries: Vec<RootEntry>,
    pub opt: bool,
    pub cpu_topology: bool,
    pub launchers: Vec<PathBuf>,
    pub resolv_conf_target: Option<PathBuf>,
    pub wayland_socket: Found,
    pub pipewire_socket: Found,
    pub pulse_socket: Found,
    pub gpu: Option<GpuHost>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Present(PathBuf),
    Absent(PathBuf),
    WrongKind { path: PathBuf, expected: Kind },
}

impl Found {
    pub fn present(&self) -> Option<&Path> {
        match self {
            Self::Present(path) => Some(path),
            _ => None,
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::Present(path) | Self::Absent(path) | Self::WrongKind { path, .. } => path,
        }
    }

    pub fn state(&self) -> &'static str {
        match self {
            Self::Present(_) => "present",
            Self::Absent(path) if path.as_os_str().is_empty() => "not set",
            Self::Absent(_) => "absent",
            Self::WrongKind { expected, .. } => match expected {
                Kind::Socket => "not a socket",
                Kind::Directory => "not a directory",
                Kind::File => "not a regular file",
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Socket,
    Directory,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootEntry {
    Symlink { name: String, target: PathBuf },
    Directory { name: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuHost {
    pub dri: bool,
    pub char_links: Vec<(PathBuf, PathBuf)>,
    pub device_dirs: Vec<PathBuf>,
    pub nvidia_devices: Vec<PathBuf>,
    pub nvidia_modules: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct Probe<'a> {
    pub root: &'a Path,
    pub env: &'a Env,
    pub paths: &'a Paths,
    pub windowing: Windowing,
    pub gpu: bool,
    pub audio: bool,
    pub network: NetworkMode,
}

pub const CPU_TOPOLOGY: &str = "/sys/devices/system/cpu";

pub fn probe(request: &Probe<'_>) -> Host {
    let wayland = request.windowing == Windowing::Wayland;
    let runtime = request.paths.runtime_root().ok().map(Path::to_path_buf);

    Host {
        root_entries: root_entries(request.root),
        opt: is_directory(&under(request.root, "opt")),
        cpu_topology: is_directory(&under(request.root, CPU_TOPOLOGY)),
        launchers: ["/usr/share/applications", "/usr/local/share/applications"]
            .into_iter()
            .filter(|path| is_directory(&under(request.root, path)))
            .map(PathBuf::from)
            .collect(),
        resolv_conf_target: match request.network {
            NetworkMode::Full | NetworkMode::Isolated => resolv_conf_target(request.root),
            NetworkMode::None => None,
        },
        wayland_socket: if wayland {
            look(wayland_path(request.env, runtime.as_deref()), Kind::Socket)
        } else {
            Found::Absent(PathBuf::new())
        },
        pipewire_socket: if request.audio {
            look(
                runtime_socket(runtime.as_deref(), "pipewire-0"),
                Kind::Socket,
            )
        } else {
            Found::Absent(PathBuf::new())
        },
        pulse_socket: if request.audio {
            look(
                runtime_socket(runtime.as_deref(), "pulse/native"),
                Kind::Socket,
            )
        } else {
            Found::Absent(PathBuf::new())
        },
        gpu: if request.gpu {
            Some(gpu_host(request.root))
        } else {
            None
        },
    }
}

fn under(root: &Path, absolute: &str) -> PathBuf {
    root.join(absolute.trim_start_matches('/'))
}

fn is_directory(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_dir())
}

pub fn exists(path: PathBuf) -> Found {
    if path.as_os_str().is_empty() || std::fs::metadata(&path).is_err() {
        return Found::Absent(path);
    }
    Found::Present(path)
}

pub fn look(path: PathBuf, expected: Kind) -> Found {
    if path.as_os_str().is_empty() {
        return Found::Absent(path);
    }
    let Ok(meta) = std::fs::metadata(&path) else {
        return Found::Absent(path);
    };
    let matched = match expected {
        Kind::Socket => meta.file_type().is_socket(),
        Kind::Directory => meta.is_dir(),
        Kind::File => meta.is_file(),
    };
    if matched {
        Found::Present(path)
    } else {
        Found::WrongKind { path, expected }
    }
}

fn root_entries(root: &Path) -> Vec<RootEntry> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !(name == "bin" || name == "sbin" || name.starts_with("lib")) {
            continue;
        }
        let Ok(kind) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if kind.is_symlink() {
            if let Ok(target) = std::fs::read_link(entry.path()) {
                found.push(RootEntry::Symlink { name, target });
            }
        } else if kind.is_dir() {
            found.push(RootEntry::Directory { name });
        }
    }
    found.sort_by(|left, right| entry_name(left).cmp(entry_name(right)));
    found
}

fn entry_name(entry: &RootEntry) -> &str {
    match entry {
        RootEntry::Symlink { name, .. } | RootEntry::Directory { name } => name,
    }
}

fn resolv_conf_target(root: &Path) -> Option<PathBuf> {
    let path = under(root, "etc/resolv.conf");
    std::fs::read_link(&path).ok()?;
    std::fs::canonicalize(&path).ok()
}

fn wayland_path(env: &Env, runtime: Option<&Path>) -> PathBuf {
    let Some(display) = &env.wayland_display else {
        return PathBuf::new();
    };
    let named = PathBuf::from(display);
    if named.is_absolute() {
        return named;
    }
    match runtime {
        Some(runtime) => runtime.join(named),
        None => PathBuf::new(),
    }
}

fn runtime_socket(runtime: Option<&Path>, name: &str) -> PathBuf {
    match runtime {
        Some(runtime) => runtime.join(name),
        None => PathBuf::new(),
    }
}

fn gpu_host(root: &Path) -> GpuHost {
    let mut host = GpuHost::default();
    let mut devices: BTreeSet<String> = BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(under(root, "dev/dri")) {
        for entry in entries.flatten() {
            let is_char =
                std::fs::metadata(entry.path()).is_ok_and(|meta| meta.file_type().is_char_device());
            if let (true, Some(name)) = (is_char, entry.file_name().to_str()) {
                devices.insert(name.to_owned());
            }
        }
    }
    host.dri = !devices.is_empty();

    if host.dri
        && let Ok(entries) = std::fs::read_dir(under(root, "sys/dev/char"))
    {
        for entry in entries.flatten() {
            let Ok(resolved) = std::fs::canonicalize(entry.path()) else {
                continue;
            };
            let named = resolved
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| devices.contains(name));
            if !named {
                continue;
            }
            if let Some(directory) = resolved.parent().and_then(Path::parent) {
                host.device_dirs.push(directory.to_path_buf());
            }
            host.char_links.push((entry.path(), resolved));
        }
    }
    host.char_links.sort();
    host.device_dirs.sort();
    host.device_dirs.dedup();
    host.nvidia_devices = prefixed(&under(root, "dev"), "nvidia");
    host.nvidia_modules = prefixed(&under(root, "sys/module"), "nvidia");
    host
}

fn prefixed(directory: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(prefix))
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}
