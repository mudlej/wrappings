#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use support::procfs::{Probe, ProcfsMode};
use support::{TestEnv, at, demo, words};
use wrappings_core::config::{ConfigFile, InstanceConfig, Windowing};
use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Outcome, Program, Runner};
use wrappings_core::host::{self, Found, Kind};
use wrappings_core::name::InstanceName;
use wrappings_core::paths::Paths;
use wrappings_core::sandbox::{self, Op, Request, Sandbox, Seccomp};
use wrappings_core::seccomp;
use wrappings_core::state::DegradedKind;
use wrappings_core::value::ConfigPath;

struct Real {
    env: TestEnv,
    name: InstanceName,
    config: InstanceConfig,
    runner: HostRunner,
    mode: ProcfsMode,
}

impl Real {
    fn new(command: &[&str]) -> Option<Self> {
        let runner = HostRunner::new(&Env::from_process());
        let mode = match support::procfs::probe(&runner) {
            Probe::Available(mode) => mode,
            Probe::NoBwrap => {
                println!("bwrap is not on PATH, this sandbox test is skipped");
                return None;
            }
            Probe::Unexpected(stderr) => panic!("bwrap failed unexpectedly: {stderr}"),
        };

        let env = TestEnv::new();
        let name = demo();
        let mut config = ConfigFile::new(
            wrappings_core::config::CONFIG_SCHEMA_VERSION,
            ConfigPath::from_str_or_panic("/bin/sh"),
        );
        config.windowing = Windowing::None;
        config.launch.args = command.iter().map(|word| (*word).to_owned()).collect();
        env.store().create(&name, &config).unwrap();
        Some(Self {
            env,
            name,
            config,
            runner,
            mode,
        })
    }

    fn paths(&self) -> Paths {
        self.env.paths()
    }

    fn env_value(&self) -> Env {
        self.env.env()
    }

    fn sandbox(&self, seccomp: &Seccomp) -> Sandbox {
        let paths = self.paths();
        let env = self.env_value();
        let host = host::probe(&host::Probe {
            root: Path::new("/"),
            env: &env,
            paths: &paths,
            windowing: self.config.windowing,
            gpu: self.config.gpu,
            audio: self.config.audio,
            network: self.config.network.mode,
        });
        let read_write: Vec<Found> = self
            .config
            .filesystem
            .read_write
            .iter()
            .map(|entry| host::exists(entry.resolve(&paths)))
            .collect();
        let read_only: Vec<Found> = self
            .config
            .filesystem
            .read_only
            .iter()
            .map(|entry| host::exists(entry.resolve(&paths)))
            .collect();
        let mut sandbox = sandbox::resolve(&Request {
            name: &self.name,
            buses: &sandbox::Buses::default(),
            config: &self.config,
            host: &host,
            paths: &paths,
            env: &env,
            read_write: &read_write,
            read_only: &read_only,
            theme: None,
            openers: None,
            documents: None,
            app_marker: None,
            resolv_conf: None,
            isolated: false,
            json_status: None,
            agent: None,
            arguments: &[],
            seccomp,
            at: at(),
        });
        if self.mode == ProcfsMode::BindHost {
            for op in &mut sandbox.ops {
                if matches!(op, Op::Proc { .. }) {
                    *op = Op::DevBind {
                        source: PathBuf::from("/proc"),
                        dest: PathBuf::from("/proc"),
                    };
                }
            }
        }
        sandbox
    }

    fn run(&self, sandbox: &Sandbox) -> Outcome {
        let bwrap = self.runner.locate("bwrap").unwrap();
        let mut arguments = sandbox::render(sandbox);
        let program = Program {
            name: bwrap.into(),
            args: std::mem::take(&mut arguments),
        };
        self.runner.run(&program).unwrap()
    }

    fn run_filtered(&self, sandbox: &Sandbox, filter: &std::fs::File) -> Outcome {
        seccomp::make_inheritable(filter).unwrap();
        self.run(sandbox)
    }
}

trait FromStrOrPanic {
    fn from_str_or_panic(value: &str) -> Self;
}

impl FromStrOrPanic for ConfigPath {
    fn from_str_or_panic(value: &str) -> Self {
        use std::str::FromStr;
        Self::from_str(value).unwrap()
    }
}

fn stdout(outcome: &Outcome) -> String {
    String::from_utf8_lossy(&outcome.stdout).into_owned()
}

fn stderr(outcome: &Outcome) -> String {
    String::from_utf8_lossy(&outcome.stderr).into_owned()
}

fn filter_descriptor() -> Option<(std::fs::File, i32)> {
    match seccomp::build() {
        seccomp::Filter::Built { program, .. } => {
            let file = seccomp::to_memfd(&program).unwrap();
            let number = std::os::fd::AsRawFd::as_raw_fd(&file);
            Some((file, number))
        }
        seccomp::Filter::Unsupported { arch } => {
            println!("no filter is built on {arch}, this test is skipped");
            None
        }
    }
}

#[test]
fn a_sandbox_runs_a_command() {
    let Some(real) = Real::new(&["-c", "echo ok"]) else {
        return;
    };
    let sandbox = real.sandbox(&Seccomp::Unavailable("not under test".to_owned()));
    let outcome = real.run(&sandbox);
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));
    assert_eq!(stdout(&outcome).trim(), "ok");
}

#[test]
fn the_private_home_replaces_the_real_one() {
    let Some(real) = Real::new(&["-c", "printf '%s\\n' \"$HOME\"; ls -A \"$HOME\""]) else {
        return;
    };
    let paths = real.paths();
    let home = paths.home().to_path_buf();
    std::fs::write(home.join("host-only"), "secret").unwrap();
    std::fs::write(paths.instance_home(&real.name).join("instance-only"), "").unwrap();

    let sandbox = real.sandbox(&Seccomp::Unavailable("not under test".to_owned()));
    let outcome = real.run(&sandbox);
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));

    let printed = stdout(&outcome);
    let lines: Vec<&str> = printed.lines().map(str::trim).collect();
    assert_eq!(lines[0], home.to_str().unwrap());
    assert_eq!(&lines[1..], ["instance-only"]);
    assert!(!printed.contains("host-only"));
}

#[test]
fn the_filter_adds_one_to_the_filter_count() {
    let Some(real) = Real::new(&["-c", "grep Seccomp_filters /proc/self/status"]) else {
        return;
    };
    let Some((filter, number)) = filter_descriptor() else {
        return;
    };

    let without = real.run(&real.sandbox(&Seccomp::Unavailable("not under test".to_owned())));
    let with = real.run_filtered(&real.sandbox(&Seccomp::Descriptor(number)), &filter);
    assert_eq!(without.status, Some(0), "{}", stderr(&without));
    assert_eq!(with.status, Some(0), "{}", stderr(&with));

    let count = |outcome: &Outcome| -> u32 {
        stdout(outcome)
            .split_whitespace()
            .next_back()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("no count in {:?}", stdout(outcome)))
    };
    assert_eq!(count(&with), count(&without) + 1);
}

#[test]
fn denied_syscalls_are_denied_and_others_are_not() {
    let probe = "
import ctypes, os, sys
libc = ctypes.CDLL(None, use_errno=True)
def call(name, *args):
    ctypes.set_errno(0)
    result = libc.syscall(*args)
    return (result, ctypes.get_errno())
buffer = ctypes.create_string_buffer(1024)
print('modify_ldt', *call('modify_ldt', 154, 0, buffer, 1024))
print('keyctl', *call('keyctl', 250, 0, -2, 0, 0, 0))
print('getpid', 0 if libc.syscall(39) > 0 else 1, 0)
";
    let Some(real) = Real::new(&["-c", &format!("python3 -c \"{}\"", probe.replace('"', "'"))])
    else {
        return;
    };
    let Some((filter, number)) = filter_descriptor() else {
        return;
    };

    let without = real.run(&real.sandbox(&Seccomp::Unavailable("not under test".to_owned())));
    let with = real.run_filtered(&real.sandbox(&Seccomp::Descriptor(number)), &filter);
    assert_eq!(without.status, Some(0), "{}", stderr(&without));
    assert_eq!(with.status, Some(0), "{}", stderr(&with));

    let read = |outcome: &Outcome| -> Vec<(String, i64, i32)> {
        stdout(outcome)
            .lines()
            .map(|line| {
                let mut parts = line.split_whitespace();
                let name = parts.next().unwrap_or_default().to_owned();
                let result: i64 = parts.next().unwrap_or("0").parse().unwrap_or(0);
                let errno: i32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
                (name, result, errno)
            })
            .collect()
    };
    let before = read(&without);
    let after = read(&with);
    assert_eq!(before.len(), 3, "{:?}", stdout(&without));

    assert_eq!(before[0].0, "modify_ldt");
    assert_eq!(
        before[0].1, 0,
        "modify_ldt should succeed without the filter"
    );
    assert_eq!(after[0].1, -1);
    assert_eq!(
        after[0].2, 1,
        "modify_ldt should give EPERM with the filter"
    );

    assert_eq!(before[1].0, "keyctl");
    assert_eq!(
        before[1].2, 126,
        "keyctl should give ENOKEY without the filter"
    );
    assert_eq!(after[1].1, -1);
    assert_eq!(after[1].2, 1, "keyctl should give EPERM with the filter");

    assert_eq!(before[2].1, 0, "getpid should work without the filter");
    assert_eq!(after[2].1, 0, "getpid should work with the filter");
}

#[test]
fn a_read_only_socket_bind_can_be_connected_to() {
    let Some(mut real) = Real::new(&[]) else {
        return;
    };
    let socket = real.env.root().join("runtime").join("wayland-1");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            use std::io::Write;
            let _ = stream.write_all(b"served");
        }
    });

    real.config.windowing = Windowing::Wayland;
    real.config.launch.args = vec![
        "-c".to_owned(),
        format!(
            "python3 -c \"import socket; s=socket.socket(socket.AF_UNIX); s.connect('{}'); print(s.recv(16).decode())\"",
            real.paths()
                .runtime_root()
                .unwrap()
                .join("wayland-0")
                .display()
        ),
    ];
    let mut env = real.env_value();
    env.wayland_display = Some("wayland-1".to_owned());
    let paths = real.paths();
    let host = host::probe(&host::Probe {
        root: Path::new("/"),
        env: &env,
        paths: &paths,
        windowing: Windowing::Wayland,
        gpu: false,
        audio: false,
        network: real.config.network.mode,
    });
    assert_eq!(host.wayland_socket, Found::Present(socket));

    let mut sandbox = real.sandbox(&Seccomp::Unavailable("not under test".to_owned()));
    let runtime = paths.runtime_root().unwrap().to_path_buf();
    let insert = sandbox
        .ops
        .iter()
        .position(|op| matches!(op, Op::ClearEnv))
        .unwrap();
    sandbox.ops.insert(
        insert,
        Op::RoBind {
            source: host.wayland_socket.present().unwrap().to_path_buf(),
            dest: runtime.join("wayland-0"),
        },
    );

    let outcome = real.run(&sandbox);
    server.join().unwrap();
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));
    assert_eq!(stdout(&outcome).trim(), "served");
}

#[test]
fn a_dangling_socket_path_degrades_rather_than_killing_the_launch() {
    let Some(mut real) = Real::new(&["-c", "echo started"]) else {
        return;
    };
    let dangling = real.env.root().join("runtime").join("wayland-1");
    std::os::unix::fs::symlink("/nowhere/at/all", &dangling).unwrap();

    real.config.windowing = Windowing::Wayland;
    let paths = real.paths();
    let mut env = real.env_value();
    env.wayland_display = Some("wayland-1".to_owned());
    let host = host::probe(&host::Probe {
        root: Path::new("/"),
        env: &env,
        paths: &paths,
        windowing: Windowing::Wayland,
        gpu: false,
        audio: false,
        network: real.config.network.mode,
    });
    assert_eq!(host.wayland_socket, Found::Absent(dangling));

    let mut sandbox = sandbox::resolve(&Request {
        name: &real.name,
        buses: &sandbox::Buses::default(),
        config: &real.config,
        host: &host,
        paths: &paths,
        env: &env,
        read_write: &[],
        read_only: &[],
        theme: None,
        openers: None,
        documents: None,
        app_marker: None,
        resolv_conf: None,
        isolated: false,
        json_status: None,
        agent: None,
        arguments: &[],
        seccomp: &Seccomp::Unavailable("not under test".to_owned()),
        at: at(),
    });
    if real.mode == ProcfsMode::BindHost {
        for op in &mut sandbox.ops {
            if matches!(op, Op::Proc { .. }) {
                *op = Op::DevBind {
                    source: PathBuf::from("/proc"),
                    dest: PathBuf::from("/proc"),
                };
            }
        }
    }

    let rendered = words(&sandbox::render(&sandbox));
    assert!(!rendered.contains(&"wayland-0".to_owned()));
    assert!(
        sandbox
            .degraded
            .iter()
            .any(|item| item.kind == DegradedKind::MissingRuntimeSocket)
    );

    let outcome = real.run(&sandbox);
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));
    assert_eq!(stdout(&outcome).trim(), "started");
}

#[test]
fn the_root_symlinks_are_reconstructed() {
    let Some(real) = Real::new(&["-c", "readlink /bin || echo directory"]) else {
        return;
    };
    let outcome = real.run(&real.sandbox(&Seccomp::Unavailable("not under test".to_owned())));
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));
    let seen = stdout(&outcome).trim().to_owned();
    let expected = std::fs::read_link("/bin")
        .map(|target| target.display().to_string())
        .unwrap_or_else(|_| "directory".to_owned());
    assert_eq!(seen, expected);
}

#[test]
fn the_sys_skeleton_has_the_stated_modes() {
    let Some(real) = Real::new(&[
        "-c",
        "stat -c '%a %n' /sys /sys/block /sys/bus /sys/class /sys/dev /sys/devices",
    ]) else {
        return;
    };
    let outcome = real.run(&real.sandbox(&Seccomp::Unavailable("not under test".to_owned())));
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));
    let printed = stdout(&outcome);
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines[0], "700 /sys");
    for line in &lines[1..] {
        assert!(line.starts_with("755 "), "{line}");
    }
}

#[test]
fn the_environment_is_exactly_what_was_set() {
    let Some(mut real) = Real::new(&[]) else {
        return;
    };
    real.config.launch.executable = ConfigPath::from_str_or_panic("/usr/bin/env");
    real.config.launch.args = Vec::new();

    let sandbox = real.sandbox(&Seccomp::Unavailable("not under test".to_owned()));
    let outcome = real.run(&sandbox);
    assert_eq!(outcome.status, Some(0), "{}", stderr(&outcome));

    let home = real.paths().home().display().to_string();
    let mut seen: Vec<String> = stdout(&outcome).lines().map(str::to_owned).collect();
    seen.sort();
    let mut expected: Vec<String> = vec![
        format!("HOME={home}"),
        format!("PWD={home}"),
        format!(
            "XDG_RUNTIME_DIR={}",
            real.paths().runtime_root().unwrap().display()
        ),
        "WRAPPINGS_INSTANCE=demo".to_owned(),
        format!(
            "PATH={}",
            sandbox
                .ops
                .iter()
                .find_map(|op| match op {
                    Op::SetEnv { name, value } if name == "PATH" =>
                        Some(value.to_string_lossy().into_owned()),
                    _ => None,
                })
                .unwrap()
        ),
    ];
    for name in ["USER", "LOGNAME", "LANG", "XDG_CURRENT_DESKTOP"] {
        if let Some(value) = sandbox.ops.iter().find_map(|op| match op {
            Op::SetEnv { name: set, value } if set == name => {
                Some(value.to_string_lossy().into_owned())
            }
            _ => None,
        }) {
            expected.push(format!("{name}={value}"));
        }
    }
    expected.sort();
    assert_eq!(seen, expected);
}

#[test]
fn the_probed_paths_are_looked_at_through_symlinks() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("real.sock");
    let listener = std::os::unix::net::UnixListener::bind(&target).unwrap();
    let link = directory.path().join("link.sock");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    assert_eq!(
        host::look(link.clone(), Kind::Socket),
        Found::Present(link.clone())
    );
    drop(listener);
    std::fs::remove_file(&target).unwrap();
    assert_eq!(host::look(link.clone(), Kind::Socket), Found::Absent(link));

    let regular = directory.path().join("regular");
    std::fs::write(&regular, "x").unwrap();
    std::fs::set_permissions(&regular, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        host::look(regular.clone(), Kind::Socket),
        Found::WrongKind {
            path: regular,
            expected: Kind::Socket
        }
    );
}

#[test]
fn the_rendered_command_is_the_last_thing_on_the_line() {
    let Some(real) = Real::new(&["-c", "echo ok"]) else {
        return;
    };
    let sandbox = real.sandbox(&Seccomp::Unavailable("not under test".to_owned()));
    let rendered: Vec<OsString> = sandbox::render(&sandbox);
    let tail: Vec<OsString> = rendered[rendered.len() - sandbox.command.len()..].to_vec();
    assert_eq!(tail, sandbox.command);
    assert_eq!(
        rendered[rendered.len() - sandbox.command.len() - 1],
        OsString::from("--")
    );
}
