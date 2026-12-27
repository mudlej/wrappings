use std::ffi::OsString;
use std::path::Path;

use crate::exec::Program;
use crate::host::{self, Kind};
use crate::name::InstanceName;
use crate::paths::Paths;

pub const SUBCOMMAND: &str = "sandbox-exec";
pub const PROGRAM: &str = "systemd-run";

pub fn unit_name(name: &InstanceName) -> String {
    format!("wrappings-{}.scope", name.as_str())
}

pub fn reachable(paths: &Paths) -> bool {
    paths
        .systemd_socket()
        .is_ok_and(|socket| host::look(socket, Kind::Socket).present().is_some())
}

pub fn command(
    systemd_run: &Path,
    self_executable: &Path,
    name: &InstanceName,
    started_at: u64,
    forwarded: &[OsString],
    arguments: &[OsString],
) -> Program {
    let mut args: Vec<OsString> = vec![
        OsString::from("--user"),
        OsString::from("--scope"),
        OsString::from("--quiet"),
        OsString::from("--collect"),
        OsString::from(format!("--unit={}", unit_name(name))),
        OsString::from(format!(
            "--description=wrappings instance {}",
            name.as_str()
        )),
        OsString::from("--"),
        self_executable.into(),
        OsString::from(SUBCOMMAND),
        OsString::from("--started-at"),
        OsString::from(started_at.to_string()),
    ];
    args.extend(forwarded.iter().cloned());
    args.push(OsString::from(name.as_str()));
    args.extend(arguments.iter().cloned());
    Program {
        name: systemd_run.into(),
        args,
    }
}
