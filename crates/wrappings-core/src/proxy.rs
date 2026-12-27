use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::{BroadcastRule, BusPolicy, CallRule, InstanceConfig, PortalRules};
use crate::host::{self, Found, Host, Kind, RootEntry};
use crate::sandbox::Op;

pub const PROGRAM: &str = "xdg-dbus-proxy";
pub const SESSION_SOCKET: &str = "bus";
pub const SYSTEM_SOCKET: &str = "system-bus";
pub const SYSTEM_SOCKET_PATH: &str = "/run/dbus/system_bus_socket";
pub const UNIX_PREFIX: &str = "unix:path=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bus {
    pub address: String,
    pub socket: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub wrapper: Vec<OsString>,
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
}

#[derive(Debug)]
pub struct Request<'a> {
    pub program: &'a Path,
    pub config: &'a InstanceConfig,
    pub session: Option<&'a Bus>,
    pub system: Option<&'a Bus>,
    pub ready_fd: i32,
    pub log: bool,
}

pub fn system_address(configured: Option<&str>) -> String {
    configured.map_or_else(
        || format!("{UNIX_PREFIX}{SYSTEM_SOCKET_PATH}"),
        str::to_owned,
    )
}

pub fn session_socket_in_sandbox(runtime_root: &Path) -> PathBuf {
    runtime_root.join(SESSION_SOCKET)
}

pub fn address_of(socket: &Path) -> String {
    format!("{UNIX_PREFIX}{}", socket.display())
}

pub fn reachable(address: &str) -> Result<(), String> {
    let Some(path) = socket_of(address) else {
        return Ok(());
    };
    match host::look(path.clone(), Kind::Socket) {
        Found::Present(_) => Ok(()),
        other => Err(format!(
            "{address} names {}, which is {}",
            path.display(),
            other.state()
        )),
    }
}

pub fn call_argument(rule: &CallRule) -> OsString {
    OsString::from(format!(
        "--call={}={}{}{}",
        rule.name,
        rule.interface,
        member_of(rule.member.as_ref()),
        path_of(rule.object_path.as_ref())
    ))
}

pub fn broadcast_argument(rule: &BroadcastRule) -> OsString {
    OsString::from(format!(
        "--broadcast={}={}{}@{}",
        rule.name,
        rule.interface,
        member_of(rule.member.as_ref()),
        rule.object_path
    ))
}

pub fn portal_arguments(rules: &PortalRules) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = rules.calls.iter().map(call_argument).collect();
    arguments.extend(rules.broadcasts.iter().map(broadcast_argument));
    arguments
}

#[derive(Debug)]
pub struct Wrapper<'a> {
    pub bwrap: &'a Path,
    pub host: &'a Host,
    pub program: &'a Path,
    pub runtime_dir: &'a Path,
    pub session: Option<&'a Bus>,
    pub system: Option<&'a Bus>,
    pub marker_fd: i32,
    pub status_fd: i32,
}

pub fn socket_of(address: &str) -> Option<PathBuf> {
    let path = address.strip_prefix(UNIX_PREFIX)?;
    Some(PathBuf::from(path.split(',').next().unwrap_or(path)))
}

pub fn wrapper(request: &Wrapper<'_>) -> Vec<OsString> {
    let mut ops = vec![ro_bind("/usr")];
    for entry in &request.host.root_entries {
        match entry {
            RootEntry::Symlink { name, target } => ops.push(Op::Symlink {
                target: target.clone(),
                dest: PathBuf::from("/").join(name),
            }),
            RootEntry::Directory { name } => ops.push(ro_bind(PathBuf::from("/").join(name))),
        }
    }
    ops.push(ro_bind("/etc"));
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
    ops.push(ro_bind(request.program));
    ops.push(Op::Bind {
        source: request.runtime_dir.to_path_buf(),
        dest: request.runtime_dir.to_path_buf(),
    });
    for bus in [request.session, request.system].into_iter().flatten() {
        if let Some(socket) = socket_of(&bus.address) {
            ops.push(ro_bind(&socket));
        }
    }
    ops.push(Op::File {
        fd: request.marker_fd,
        dest: PathBuf::from(crate::bridge::MARKER_PATH),
        perms: Some(0o600),
    });
    ops.push(Op::DieWithParent);
    ops.push(Op::JsonStatus {
        fd: request.status_fd,
    });
    ops.push(Op::EndOfOptions);

    let mut arguments = vec![OsString::from(request.bwrap)];
    arguments.extend(crate::sandbox::render_ops(&ops));
    arguments
}

fn ro_bind(path: impl AsRef<Path>) -> Op {
    let path = path.as_ref().to_path_buf();
    Op::RoBind {
        source: path.clone(),
        dest: path,
    }
}

pub fn invocation(request: &Request<'_>) -> Invocation {
    let mut arguments = vec![OsString::from(format!("--fd={}", request.ready_fd))];
    if let Some(session) = request.session {
        arguments.extend(bus_arguments(
            session,
            &request.config.dbus.session,
            Some(&request.config.portals.rules()),
            request.log,
        ));
    }
    if let Some(system) = request.system {
        arguments.extend(bus_arguments(
            system,
            &request.config.dbus.system,
            None,
            request.log,
        ));
    }
    Invocation {
        wrapper: Vec::new(),
        program: request.program.to_path_buf(),
        arguments,
    }
}

impl Invocation {
    pub fn program(&self) -> crate::exec::Program {
        match self.wrapper.split_first() {
            Some((name, rest)) => {
                let mut args: Vec<OsString> = rest.to_vec();
                args.push(self.program.clone().into());
                args.extend(self.arguments.iter().cloned());
                crate::exec::Program {
                    name: name.clone(),
                    args,
                }
            }
            None => crate::exec::Program {
                name: self.program.clone().into(),
                args: self.arguments.clone(),
            },
        }
    }
}

fn bus_arguments(
    bus: &Bus,
    policy: &BusPolicy,
    portals: Option<&PortalRules>,
    log: bool,
) -> Vec<OsString> {
    let mut arguments = vec![
        OsString::from(&bus.address),
        bus.socket.clone().into(),
        OsString::from("--filter"),
    ];
    if log {
        arguments.push(OsString::from("--log"));
    }
    for pattern in &policy.own {
        arguments.push(OsString::from(format!("--own={pattern}")));
    }
    for name in &policy.talk {
        arguments.push(OsString::from(format!("--talk={name}")));
    }
    arguments.extend(policy.call.iter().map(call_argument));
    arguments.extend(policy.broadcast.iter().map(broadcast_argument));
    if let Some(portals) = portals {
        arguments.extend(portal_arguments(portals));
    }
    arguments
}

fn member_of(member: Option<&crate::dbus::MemberName>) -> String {
    member.map_or_else(|| ".*".to_owned(), |member| format!(".{member}"))
}

fn path_of(pattern: Option<&crate::dbus::ObjectPathPattern>) -> String {
    pattern.map_or_else(String::new, |pattern| format!("@{pattern}"))
}
