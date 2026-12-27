#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::io::Read;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use support::procfs::{Probe, ProcfsMode};
use support::{TestEnv, at, demo};
use wrappings_core::config::{ConfigFile, InstanceConfig, NetworkMode, Windowing};
use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Outcome, Program, Runner};
use wrappings_core::host::{self, Found};
use wrappings_core::name::InstanceName;
use wrappings_core::sandbox::{self, Op, Request, Seccomp};
use wrappings_core::value::ConfigPath;

struct Networked {
    env: TestEnv,
    name: InstanceName,
    config: InstanceConfig,
    runner: HostRunner,
    mode: ProcfsMode,
}

fn networked(mode: NetworkMode, command: &[&str]) -> Option<Networked> {
    let runner = HostRunner::new(&Env::from_process());
    let procfs = match support::procfs::probe(&runner) {
        Probe::Available(procfs) => procfs,
        Probe::NoBwrap => {
            println!("bwrap is not on PATH, this network test is skipped");
            return None;
        }
        Probe::Unexpected(stderr) => panic!("bwrap failed unexpectedly: {stderr}"),
    };
    let env = TestEnv::new();
    let name = demo();
    let mut config = ConfigFile::new(
        wrappings_core::config::CONFIG_SCHEMA_VERSION,
        ConfigPath::from_str("/bin/sh").unwrap(),
    );
    config.windowing = Windowing::None;
    config.network.mode = mode;
    config.launch.args = command.iter().map(|word| (*word).to_owned()).collect();
    env.store().create(&name, &config).unwrap();
    Some(Networked {
        env,
        name,
        config,
        runner,
        mode: procfs,
    })
}

impl Networked {
    fn run(&self) -> Outcome {
        let paths = self.env.paths();
        let env = self.env.env();
        let host = host::probe(&host::Probe {
            root: Path::new("/"),
            env: &env,
            paths: &paths,
            windowing: self.config.windowing,
            gpu: false,
            audio: false,
            network: self.config.network.mode,
        });
        let mut sandbox = sandbox::resolve(&Request {
            name: &self.name,
            buses: &sandbox::Buses::default(),
            config: &self.config,
            host: &host,
            paths: &paths,
            env: &env,
            read_write: &[] as &[Found],
            read_only: &[] as &[Found],
            theme: None,
            openers: None,
            documents: None,
            app_marker: None,
            resolv_conf: None,
            isolated: false,
            json_status: None,
            agent: None,
            arguments: &[],
            seccomp: &Seccomp::Unavailable("not needed for a network test".to_owned()),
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
        let bwrap = self.runner.locate("bwrap").unwrap();
        self.runner
            .run(&Program {
                name: bwrap.into(),
                args: sandbox::render(&sandbox),
            })
            .unwrap()
    }
}

fn interfaces(reported: &str) -> Vec<String> {
    reported
        .lines()
        .skip(2)
        .filter_map(|line| line.split(':').next())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

fn host_interfaces() -> Vec<String> {
    let mut text = String::new();
    std::fs::File::open("/proc/net/dev")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    interfaces(&text)
}

fn probe_script(port: u16) -> String {
    format!(
        "python3 -c 'import socket,sys;s=socket.socket();s.settimeout(3);print(\"connect\", s.connect_ex((\"127.0.0.1\", {port})))'"
    )
}

#[test]
fn none_has_only_loopback() {
    let Some(sandbox) = networked(NetworkMode::None, &["-c", "cat /proc/net/dev"]) else {
        return;
    };
    let outcome = sandbox.run();
    let reported = String::from_utf8_lossy(&outcome.stdout).into_owned();
    let found = interfaces(&reported);
    assert_eq!(
        found,
        ["lo"],
        "an instance with no network saw {found:?}, {reported}"
    );
    assert!(
        host_interfaces().len() > 1,
        "the host has only a loopback interface, so this test could not tell the modes apart"
    );
}

#[test]
fn none_cannot_reach_anything() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let Some(sandbox) = networked(NetworkMode::None, &["-c", &probe_script(port)]) else {
        return;
    };
    let outcome = sandbox.run();
    let reported = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(
        reported.contains("connect"),
        "the probe never ran, {}",
        String::from_utf8_lossy(&outcome.stderr)
    );
    assert!(
        !reported.contains("connect 0"),
        "an instance with no network reached a listener on the host, {reported}"
    );
}

#[test]
fn full_shares_the_host_stack() {
    let Some(sandbox) = networked(NetworkMode::Full, &["-c", "cat /proc/net/dev"]) else {
        return;
    };
    let outcome = sandbox.run();
    let reported = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert_eq!(
        interfaces(&reported),
        host_interfaces(),
        "the interface list inside differs from the host's, {reported}"
    );
}

#[test]
fn full_reaches_a_local_listener() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(1) {
            drop(stream);
        }
    });
    let Some(sandbox) = networked(NetworkMode::Full, &["-c", &probe_script(port)]) else {
        return;
    };
    let outcome = sandbox.run();
    let reported = String::from_utf8_lossy(&outcome.stdout).into_owned();
    assert!(
        reported.contains("connect 0"),
        "full mode could not reach a listener the host can reach, so a negative result in isolated mode would prove nothing, {reported} {}",
        String::from_utf8_lossy(&outcome.stderr)
    );
}
