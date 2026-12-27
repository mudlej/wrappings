use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::{InstanceConfig, NetworkMode, Portal, Windowing};
use crate::env::Env;
use crate::host::{CPU_TOPOLOGY, Found, Host};
use crate::name::InstanceName;
use crate::paths::Paths;
use crate::state::{DegradedItem, DegradedKind};
use crate::theme::{self, Theme};
use crate::value::Timestamp;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Unshare(Namespace),
    Identity {
        uid: u32,
        gid: u32,
    },
    NewSession,
    DieWithParent,
    AsPidOne,
    RoBind {
        source: PathBuf,
        dest: PathBuf,
    },
    RoBindTry {
        source: PathBuf,
        dest: PathBuf,
    },
    Bind {
        source: PathBuf,
        dest: PathBuf,
    },
    DevBind {
        source: PathBuf,
        dest: PathBuf,
    },
    Symlink {
        target: PathBuf,
        dest: PathBuf,
    },
    Dir {
        dest: PathBuf,
        perms: Option<u32>,
    },
    File {
        fd: i32,
        dest: PathBuf,
        perms: Option<u32>,
    },
    RoBindData {
        fd: i32,
        dest: PathBuf,
    },
    Proc {
        dest: PathBuf,
    },
    Dev {
        dest: PathBuf,
    },
    ClearEnv,
    SetEnv {
        name: String,
        value: OsString,
    },
    Chdir {
        dest: PathBuf,
    },
    Seccomp {
        fd: i32,
    },
    JsonStatus {
        fd: i32,
    },
    EndOfOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    User,
    Ipc,
    Pid,
    Uts,
    CgroupTry,
    Net,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seccomp {
    Descriptor(i32),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    pub ops: Vec<Op>,
    pub command: Vec<OsString>,
    pub degraded: Vec<DegradedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub program: PathBuf,
    pub socket_fd: i32,
    pub lifeline_fd: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Buses {
    pub session: Option<PathBuf>,
    pub system: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Request<'a> {
    pub name: &'a InstanceName,
    pub config: &'a InstanceConfig,
    pub host: &'a Host,
    pub paths: &'a Paths,
    pub env: &'a Env,
    pub buses: &'a Buses,
    pub read_write: &'a [Found],
    pub read_only: &'a [Found],
    pub theme: Option<&'a Theme>,
    pub openers: Option<&'a Path>,
    pub documents: Option<&'a Found>,
    pub app_marker: Option<i32>,
    pub resolv_conf: Option<i32>,
    pub isolated: bool,
    pub json_status: Option<i32>,
    pub agent: Option<&'a Agent>,
    pub arguments: &'a [OsString],
    pub seccomp: &'a Seccomp,
    pub at: Timestamp,
}

pub const AGENT_PATH: &str = "/run/wrappings/agent";
const SUSE_CERTIFICATES: &str = "/var/lib/ca-certificates";
pub const NO_WAYLAND: &str = "This desktop does not run on Wayland, so the app cannot show its window. Choose a Wayland session when you log in.";
pub const WAYLAND_SOCKET: &str = "wayland-0";
const SYS_SKELETON: &[&str] = &[
    "/sys/block",
    "/sys/bus",
    "/sys/class",
    "/sys/dev",
    "/sys/devices",
];

pub fn resolve(request: &Request<'_>) -> Sandbox {
    let config = request.config;
    let host = request.host;
    let home = request.paths.home().to_path_buf();
    let wayland = config.windowing == Windowing::Wayland;

    let mut ops = Vec::new();
    let mut degraded = Vec::new();
    let note = |degraded: &mut Vec<DegradedItem>, kind: DegradedKind, detail: String| {
        degraded.push(DegradedItem {
            at: request.at,
            kind,
            detail,
        });
    };

    ops.push(Op::Unshare(Namespace::User));
    ops.push(Op::Unshare(Namespace::Ipc));
    ops.push(Op::Unshare(Namespace::Pid));
    ops.push(Op::Unshare(Namespace::Uts));
    ops.push(Op::Unshare(Namespace::CgroupTry));
    let unshare_net = match config.network.mode {
        NetworkMode::None => true,
        NetworkMode::Isolated => !request.isolated,
        NetworkMode::Full => false,
    };
    if request.isolated {
        ops.push(Op::Identity {
            uid: rustix::process::getuid().as_raw(),
            gid: rustix::process::getgid().as_raw(),
        });
    }
    if unshare_net {
        ops.push(Op::Unshare(Namespace::Net));
    }
    ops.push(Op::NewSession);
    ops.push(Op::DieWithParent);
    if request.agent.is_some() {
        ops.push(Op::AsPidOne);
    }

    ops.push(ro_bind("/usr", "/usr"));
    if let Some(agent) = request.agent {
        ops.push(Op::RoBind {
            source: agent.program.clone(),
            dest: PathBuf::from(AGENT_PATH),
        });
    }
    ops.push(Op::RoBindTry {
        source: PathBuf::from("/opt"),
        dest: PathBuf::from("/opt"),
    });
    for entry in &host.root_entries {
        match entry {
            crate::host::RootEntry::Symlink { name, target } => ops.push(Op::Symlink {
                target: target.clone(),
                dest: PathBuf::from("/").join(name),
            }),
            crate::host::RootEntry::Directory { name } => {
                let path = PathBuf::from("/").join(name);
                ops.push(Op::RoBind {
                    source: path.clone(),
                    dest: path,
                });
            }
        }
    }
    ops.push(ro_bind("/etc", "/etc"));
    ops.push(Op::RoBindTry {
        source: PathBuf::from(SUSE_CERTIFICATES),
        dest: PathBuf::from(SUSE_CERTIFICATES),
    });
    if let Some(fd) = request.app_marker
        && config.portals.app_marker
    {
        ops.push(Op::File {
            fd,
            dest: PathBuf::from(crate::bridge::MARKER_PATH),
            perms: Some(0o600),
        });
    }
    if let Some(openers) = request.openers {
        for launchers in &host.launchers {
            ops.push(ro_bind(openers, launchers));
        }
    }
    if !unshare_net && let Some(target) = &host.resolv_conf_target {
        ops.push(Op::RoBindTry {
            source: target.clone(),
            dest: target.clone(),
        });
    }
    ops.push(Op::Proc {
        dest: PathBuf::from("/proc"),
    });
    ops.push(Op::Dev {
        dest: PathBuf::from("/dev"),
    });
    ops.push(Op::Dir {
        dest: PathBuf::from("/tmp"),
        perms: None,
    });
    ops.push(Op::Dir {
        dest: PathBuf::from("/var"),
        perms: None,
    });
    ops.push(Op::Dir {
        dest: PathBuf::from("/sys"),
        perms: Some(0o700),
    });
    for entry in SYS_SKELETON {
        ops.push(Op::Dir {
            dest: PathBuf::from(entry),
            perms: Some(0o755),
        });
    }
    ops.push(Op::RoBindTry {
        source: PathBuf::from(CPU_TOPOLOGY),
        dest: PathBuf::from(CPU_TOPOLOGY),
    });

    if let Some(gpu) = &host.gpu {
        if gpu.dri {
            ops.push(Op::DevBind {
                source: PathBuf::from("/dev/dri"),
                dest: PathBuf::from("/dev/dri"),
            });
        } else {
            note(
                &mut degraded,
                DegradedKind::MissingPath,
                "/dev/dri is absent, so the sandbox renders in software".to_owned(),
            );
        }
        for (link, resolved) in &gpu.char_links {
            ops.push(Op::Symlink {
                target: resolved.clone(),
                dest: link.clone(),
            });
        }
        for directory in &gpu.device_dirs {
            ops.push(Op::DevBind {
                source: directory.clone(),
                dest: directory.clone(),
            });
        }
        for device in &gpu.nvidia_devices {
            ops.push(Op::DevBind {
                source: device.clone(),
                dest: device.clone(),
            });
        }
        for module in &gpu.nvidia_modules {
            ops.push(Op::RoBindTry {
                source: module.clone(),
                dest: module.clone(),
            });
        }
    }

    let runtime = request.paths.runtime_root().ok().map(Path::to_path_buf);
    if let Some(runtime) = &runtime {
        ops.push(Op::Dir {
            dest: runtime.clone(),
            perms: Some(0o700),
        });
        if let Some(fd) = request.app_marker {
            let dest = runtime.join("flatpak-info");
            ops.push(if config.portals.app_marker {
                Op::Symlink {
                    target: PathBuf::from(crate::bridge::MARKER_PATH),
                    dest,
                }
            } else {
                Op::File {
                    fd,
                    dest,
                    perms: Some(0o600),
                }
            });
        }
        if runtime.starts_with(&home) {
            note(
                &mut degraded,
                DegradedKind::MissingRuntimeSocket,
                format!(
                    "the runtime directory {} is inside {}, so the private home replaces it and the sockets bound there do not survive",
                    runtime.display(),
                    home.display()
                ),
            );
        }
    }

    if let Some(runtime) = &runtime
        && let Some(socket) = &request.buses.session
    {
        ops.push(Op::RoBind {
            source: socket.clone(),
            dest: crate::proxy::session_socket_in_sandbox(runtime),
        });
    }
    if let Some(socket) = &request.buses.system {
        ops.push(Op::RoBind {
            source: socket.clone(),
            dest: PathBuf::from(crate::proxy::SYSTEM_SOCKET_PATH),
        });
    }
    if let Some(documents) = request.documents {
        match (documents.present(), request.paths.documents_dir()) {
            (Some(source), Ok(dest)) => ops.push(Op::Bind {
                source: source.to_path_buf(),
                dest,
            }),
            _ => note(
                &mut degraded,
                DegradedKind::PortalUnavailable,
                format!(
                    "the file picker will return paths the sandbox cannot open, {} is {}",
                    documents.path().display(),
                    documents.state()
                ),
            ),
        }
    }

    let mut wayland_bound = false;
    if wayland {
        match (host.wayland_socket.present(), &runtime) {
            (Some(socket), Some(runtime)) => {
                ops.push(Op::RoBind {
                    source: socket.to_path_buf(),
                    dest: runtime.join(WAYLAND_SOCKET),
                });
                wayland_bound = true;
            }
            _ => note(
                &mut degraded,
                DegradedKind::MissingRuntimeSocket,
                if request.env.wayland_display.is_none() {
                    NO_WAYLAND.to_owned()
                } else {
                    format!(
                        "WAYLAND_DISPLAY names {}, which is {}",
                        display_path(&host.wayland_socket),
                        host.wayland_socket.state()
                    )
                },
            ),
        }
    }

    if config.audio {
        let mut bound = false;
        for socket in [&host.pipewire_socket, &host.pulse_socket] {
            if let Some(path) = socket.present() {
                ops.push(Op::RoBind {
                    source: path.to_path_buf(),
                    dest: path.to_path_buf(),
                });
                bound = true;
            }
        }
        if !bound {
            note(
                &mut degraded,
                DegradedKind::MissingRuntimeSocket,
                format!(
                    "no audio socket, {} is {} and {} is {}",
                    display_path(&host.pipewire_socket),
                    host.pipewire_socket.state(),
                    display_path(&host.pulse_socket),
                    host.pulse_socket.state()
                ),
            );
        }
    }

    ops.push(Op::Bind {
        source: request.paths.instance_home(request.name),
        dest: home.clone(),
    });
    if let Some(held) = request.theme {
        if let Some(config) = &held.config {
            ops.push(Op::RoBind {
                source: config.clone(),
                dest: PathBuf::from(theme::CONFIG_DIR),
            });
        }
        for (source, dest) in &held.binds {
            ops.push(Op::RoBindTry {
                source: source.clone(),
                dest: dest.clone(),
            });
        }
        for path in &held.hidden {
            ops.push(ro_bind(Path::new("/dev/null"), path));
        }
    }
    for (label, entries, found) in [
        (
            "filesystem.read_write",
            &config.filesystem.read_write,
            request.read_write,
        ),
        (
            "filesystem.read_only",
            &config.filesystem.read_only,
            request.read_only,
        ),
    ] {
        for (index, entry) in entries.iter().enumerate() {
            let resolved = entry.resolve(request.paths);
            let state = found.get(index);
            match state.and_then(Found::present) {
                Some(path) if path.starts_with("/dev") => ops.push(Op::DevBind {
                    source: path.to_path_buf(),
                    dest: path.to_path_buf(),
                }),
                Some(path) => ops.push(if label == "filesystem.read_write" {
                    Op::Bind {
                        source: path.to_path_buf(),
                        dest: path.to_path_buf(),
                    }
                } else {
                    Op::RoBind {
                        source: path.to_path_buf(),
                        dest: path.to_path_buf(),
                    }
                }),
                None => note(
                    &mut degraded,
                    DegradedKind::MissingPath,
                    format!(
                        "{label} names {}, which is {}",
                        resolved.display(),
                        state.map_or("absent", Found::state)
                    ),
                ),
            }
        }
    }

    if let Some(fd) = request.resolv_conf {
        ops.push(Op::RoBindData {
            fd,
            dest: host
                .resolv_conf_target
                .clone()
                .unwrap_or_else(|| PathBuf::from(crate::network::SANDBOX_RESOLV_CONF)),
        });
    }

    ops.push(Op::ClearEnv);
    for (name, value) in environment(request, wayland_bound) {
        ops.push(Op::SetEnv { name, value });
    }
    ops.push(Op::Chdir { dest: home });

    if let Some(fd) = request.json_status {
        ops.push(Op::JsonStatus { fd });
    }
    match request.seccomp {
        Seccomp::Descriptor(fd) => ops.push(Op::Seccomp { fd: *fd }),
        Seccomp::Unavailable(reason) => note(
            &mut degraded,
            DegradedKind::SeccompUnavailable,
            format!("no syscall filter was loaded, {reason}"),
        ),
    }
    ops.push(Op::EndOfOptions);

    Sandbox {
        ops,
        command: command(request),
        degraded,
    }
}

pub fn render(sandbox: &Sandbox) -> Vec<OsString> {
    let mut arguments = render_ops(&sandbox.ops);
    arguments.extend(sandbox.command.iter().cloned());
    arguments
}

pub fn render_ops(ops: &[Op]) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = Vec::new();
    for op in ops {
        match op {
            Op::Unshare(namespace) => {
                arguments.push(OsString::from(match namespace {
                    Namespace::User => "--unshare-user",
                    Namespace::Ipc => "--unshare-ipc",
                    Namespace::Pid => "--unshare-pid",
                    Namespace::Uts => "--unshare-uts",
                    Namespace::CgroupTry => "--unshare-cgroup-try",
                    Namespace::Net => "--unshare-net",
                }));
            }
            Op::Identity { uid, gid } => {
                arguments.push(OsString::from("--uid"));
                arguments.push(OsString::from(uid.to_string()));
                arguments.push(OsString::from("--gid"));
                arguments.push(OsString::from(gid.to_string()));
            }
            Op::NewSession => arguments.push(OsString::from("--new-session")),
            Op::DieWithParent => arguments.push(OsString::from("--die-with-parent")),
            Op::AsPidOne => arguments.push(OsString::from("--as-pid-1")),
            Op::RoBind { source, dest } => {
                arguments.push(OsString::from("--ro-bind"));
                arguments.push(source.into());
                arguments.push(dest.into());
            }
            Op::RoBindTry { source, dest } => {
                arguments.push(OsString::from("--ro-bind-try"));
                arguments.push(source.into());
                arguments.push(dest.into());
            }
            Op::Bind { source, dest } => {
                arguments.push(OsString::from("--bind"));
                arguments.push(source.into());
                arguments.push(dest.into());
            }
            Op::DevBind { source, dest } => {
                arguments.push(OsString::from("--dev-bind"));
                arguments.push(source.into());
                arguments.push(dest.into());
            }
            Op::Symlink { target, dest } => {
                arguments.push(OsString::from("--symlink"));
                arguments.push(target.into());
                arguments.push(dest.into());
            }
            Op::Dir { dest, perms } => {
                if let Some(perms) = perms {
                    arguments.push(OsString::from("--perms"));
                    arguments.push(OsString::from(format!("{perms:04o}")));
                }
                arguments.push(OsString::from("--dir"));
                arguments.push(dest.into());
            }
            Op::File { fd, dest, perms } => {
                if let Some(perms) = perms {
                    arguments.push(OsString::from("--perms"));
                    arguments.push(OsString::from(format!("{perms:04o}")));
                }
                arguments.push(OsString::from("--file"));
                arguments.push(OsString::from(fd.to_string()));
                arguments.push(dest.into());
            }
            Op::RoBindData { fd, dest } => {
                arguments.push(OsString::from("--ro-bind-data"));
                arguments.push(OsString::from(fd.to_string()));
                arguments.push(dest.into());
            }
            Op::Proc { dest } => {
                arguments.push(OsString::from("--proc"));
                arguments.push(dest.into());
            }
            Op::Dev { dest } => {
                arguments.push(OsString::from("--dev"));
                arguments.push(dest.into());
            }
            Op::ClearEnv => arguments.push(OsString::from("--clearenv")),
            Op::SetEnv { name, value } => {
                arguments.push(OsString::from("--setenv"));
                arguments.push(OsString::from(name));
                arguments.push(value.clone());
            }
            Op::Chdir { dest } => {
                arguments.push(OsString::from("--chdir"));
                arguments.push(dest.into());
            }
            Op::Seccomp { fd } => {
                arguments.push(OsString::from("--seccomp"));
                arguments.push(OsString::from(fd.to_string()));
            }
            Op::JsonStatus { fd } => {
                arguments.push(OsString::from("--json-status-fd"));
                arguments.push(OsString::from(fd.to_string()));
            }
            Op::EndOfOptions => arguments.push(OsString::from("--")),
        }
    }
    arguments
}

fn ro_bind(source: impl AsRef<Path>, dest: impl AsRef<Path>) -> Op {
    Op::RoBind {
        source: source.as_ref().to_path_buf(),
        dest: dest.as_ref().to_path_buf(),
    }
}

fn display_path(found: &Found) -> String {
    let path = found.path();
    if path.as_os_str().is_empty() {
        "no path".to_owned()
    } else {
        path.display().to_string()
    }
}

fn environment(request: &Request<'_>, wayland: bool) -> Vec<(String, OsString)> {
    let env = request.env;
    let home = request.paths.home();
    let mut set: Vec<(String, OsString)> = Vec::new();
    let mut put = |name: &str, value: OsString| set.push((name.to_owned(), value));

    put("HOME", home.into());
    if let Some(user) = &env.user {
        put("USER", user.into());
    }
    if let Some(logname) = env.logname.as_ref().or(env.user.as_ref()) {
        put("LOGNAME", logname.into());
    }
    put("PATH", path_variable(env, home));
    if let Ok(runtime) = request.paths.runtime_root() {
        put("XDG_RUNTIME_DIR", runtime.into());
        if request.buses.session.is_some() {
            put(
                "DBUS_SESSION_BUS_ADDRESS",
                crate::proxy::address_of(&crate::proxy::session_socket_in_sandbox(runtime)).into(),
            );
        }
    }
    if request.buses.system.is_some() {
        put(
            "DBUS_SYSTEM_BUS_ADDRESS",
            crate::proxy::address_of(Path::new(crate::proxy::SYSTEM_SOCKET_PATH)).into(),
        );
    }
    put("WRAPPINGS_INSTANCE", request.name.as_str().into());
    if let Some(lang) = &env.lang {
        put("LANG", lang.into());
    }
    if let Some(desktop) = &env.xdg_current_desktop {
        put("XDG_CURRENT_DESKTOP", desktop.into());
    }
    if let Some(session) = &env.xdg_session_type {
        put("XDG_SESSION_TYPE", session.into());
    }
    if let Some(session) = &env.xdg_session_desktop {
        put("XDG_SESSION_DESKTOP", session.into());
    }
    if let Some(session) = &env.desktop_session {
        put("DESKTOP_SESSION", session.into());
    }
    if wayland {
        put("WAYLAND_DISPLAY", WAYLAND_SOCKET.into());
    }
    for (name, value) in &env.session {
        put(name, value.into());
    }
    if let Some(theme) = request.theme {
        put("XDG_CONFIG_DIRS", theme.config_dirs());
    }
    if request.config.portals.grants.contains(&Portal::FileChooser)
        || request.config.portals.grants.contains(&Portal::Settings)
    {
        put("GTK_USE_PORTAL", "1".into());
        put("GDK_DEBUG", "portals".into());
    }
    if request.config.portals.grants.contains(&Portal::FileChooser) {
        put("PLASMA_INTEGRATION_USE_PORTAL", "1".into());
    }
    for (name, value) in &request.config.launch.environment {
        put(name.as_str(), value.into());
    }
    set
}

fn path_variable(env: &Env, home: &Path) -> OsString {
    let mut kept: Vec<String> = Vec::new();
    for entry in env.path.iter().flatten() {
        let Some(text) = entry.to_str() else {
            continue;
        };
        let usable = text.starts_with("/usr/")
            || text == "/bin"
            || text == "/sbin"
            || entry.starts_with(home);
        if usable && !kept.iter().any(|existing| existing == text) {
            kept.push(text.to_owned());
        }
    }
    if kept.is_empty() {
        return OsString::from("/usr/local/bin:/usr/bin");
    }
    OsString::from(kept.join(":"))
}

fn command(request: &Request<'_>) -> Vec<OsString> {
    let launch = &request.config.launch;
    let mut command = vec![OsString::from(launch.executable.resolve(request.paths))];
    command.extend(launch.flags.iter().map(OsString::from));
    let prefix = command.len();
    if request.arguments.is_empty() {
        command.extend(launch.args.iter().map(OsString::from));
    } else {
        command.extend(request.arguments.iter().cloned());
    }
    let Some(agent) = request.agent else {
        return command;
    };
    let mut wrapped = vec![
        OsString::from(AGENT_PATH),
        OsString::from("--socket-fd"),
        OsString::from(agent.socket_fd.to_string()),
        OsString::from("--lifeline-fd"),
        OsString::from(agent.lifeline_fd.to_string()),
        OsString::from("--prefix"),
        OsString::from(prefix.to_string()),
        OsString::from("--"),
    ];
    wrapped.extend(command);
    wrapped
}
