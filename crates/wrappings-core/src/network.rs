use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::exec::Program;

pub const PROGRAM: &str = "pasta";
pub const STARTER: [&str; 3] = ["/bin/sh", "-c", "exec \"$0\" \"$@\""];
pub const RESOLV_CONF: &str = "/etc/resolv.conf";
pub const SANDBOX_RESOLV_CONF: &str = "/etc/resolv.conf";
pub const INTERFACE: &str = "wrap0";
pub const RESOLV_MEMFD: &str = "wrappings-resolv-conf";
pub const FORWARD_ADDRESS: &str = "169.254.1.1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolation {
    pub program: PathBuf,
    pub forward_dns: bool,
}

impl Isolation {
    pub fn resolv_conf(&self) -> Option<String> {
        self.forward_dns
            .then(|| format!("nameserver {FORWARD_ADDRESS}\n"))
    }
}

pub fn forwards_dns(resolv_conf: &str) -> bool {
    nameservers(resolv_conf)
        .iter()
        .any(|address| is_loopback(address))
}

pub fn nameservers(resolv_conf: &str) -> Vec<String> {
    resolv_conf
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("nameserver"))
        .filter_map(|rest| rest.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

pub fn is_loopback(address: &str) -> bool {
    let plain = address.split('%').next().unwrap_or(address);
    match plain.parse::<std::net::IpAddr>() {
        Ok(parsed) => parsed.is_loopback(),
        Err(_) => false,
    }
}

pub fn arguments(isolation: &Isolation) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = [
        "--config-net",
        "--no-map-gw",
        "-t",
        "none",
        "-u",
        "none",
        "-T",
        "none",
        "-U",
        "none",
        "--ns-ifname",
        INTERFACE,
        "--quiet",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    if isolation.forward_dns {
        arguments.push(OsString::from("--dns-forward"));
        arguments.push(OsString::from(FORWARD_ADDRESS));
    }
    arguments.push(OsString::from("--"));
    arguments
}

pub fn wrap(isolation: &Isolation, sandbox: &Program) -> Program {
    let mut args = arguments(isolation);
    args.push(sandbox.name.clone());
    args.extend(sandbox.args.iter().cloned());
    Program {
        name: isolation.program.clone().into(),
        args,
    }
}

pub fn wrap_relayed(
    isolation: &Isolation,
    sandbox: &Program,
    relay: &Path,
    socket: &Path,
    descriptors: &[i32],
) -> Program {
    let mut args = arguments(isolation);
    args.extend(STARTER.map(OsString::from));
    args.push(relay.into());
    args.push(OsString::from("--relay-fds"));
    args.push(socket.into());
    args.push(OsString::from(
        descriptors
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(","),
    ));
    args.push(OsString::from("--"));
    args.push(sandbox.name.clone());
    args.extend(sandbox.args.iter().cloned());
    Program {
        name: isolation.program.clone().into(),
        args,
    }
}
