#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::str::FromStr;
use std::time::{Duration, Instant};

use support::TestEnv;
use wrappings_core::bridge;
use wrappings_core::config::{InstanceConfig, NetworkMode, Portal, Windowing};
use wrappings_core::dbus::{BusName, InterfaceName, ObjectPath, ObjectPathPattern};
use wrappings_core::dbuslog::LogMode;
use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Runner};
use wrappings_core::host::{self, Host};
use wrappings_core::launch::{self, Launch, Proxy, Wrapping};
use wrappings_core::name::InstanceName;
use wrappings_core::paths::Paths;
use wrappings_core::proxy;
use wrappings_core::state::DegradedItem;
use wrappings_core::value::{ConfigPath, Timestamp};

struct Bus {
    address: String,
    daemon: u32,
    service: Child,
    probe: PathBuf,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.service.kill();
        let _ = self.service.wait();
        let _ = Command::new("kill").arg(self.daemon.to_string()).status();
    }
}

fn missing(reason: &str) {
    println!("{reason}, this real proxy test is skipped");
}

fn build_probe(env: &TestEnv) -> Option<PathBuf> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dbus_probe.c");
    let binary = env.root().join("dbus_probe");
    let flags = Command::new("pkg-config")
        .args(["--cflags", "--libs", "gio-2.0"])
        .output()
        .ok()?;
    if !flags.status.success() {
        return None;
    }
    let flags = String::from_utf8_lossy(&flags.stdout);
    let built = Command::new("gcc")
        .arg("-o")
        .arg(&binary)
        .arg(&source)
        .args(flags.split_whitespace())
        .output()
        .ok()?;
    if !built.status.success() {
        println!("{}", String::from_utf8_lossy(&built.stderr));
        return None;
    }
    Some(binary)
}

fn start_bus(env: &TestEnv) -> Option<Bus> {
    if HostRunner::new(&Env::from_process())
        .locate(proxy::PROGRAM)
        .is_none()
    {
        missing(&format!("{} is not on PATH", proxy::PROGRAM));
        return None;
    }
    if bwrap().is_none() {
        missing(&format!("{} is not on PATH", launch::BWRAP));
        return None;
    }
    let Some(probe) = build_probe(env) else {
        missing("the gio test probe could not be built");
        return None;
    };
    let started = Command::new("dbus-daemon")
        .args(["--session", "--print-address=1", "--print-pid=1", "--fork"])
        .output()
        .ok()?;
    if !started.status.success() {
        missing("dbus-daemon would not start");
        return None;
    }
    let printed = String::from_utf8_lossy(&started.stdout);
    let mut lines = printed.lines();
    let address = lines.next()?.to_owned();
    let daemon: u32 = lines.next()?.trim().parse().ok()?;

    let mut service = Command::new(&probe)
        .env("DBUS_SESSION_BUS_ADDRESS", &address)
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut ready = String::new();
    if let Some(stdout) = service.stdout.as_mut() {
        let mut reader = BufReader::new(stdout);
        let _ = reader.read_line(&mut ready);
    }
    assert_eq!(ready.trim(), "SERVING");
    Some(Bus {
        address,
        daemon,
        service,
        probe,
    })
}

fn config(grants: &[Portal], ordinary: bool) -> InstanceConfig {
    let mut config = wrappings_core::config::ConfigFile::new(
        wrappings_core::config::CONFIG_SCHEMA_VERSION,
        ConfigPath::from_str("/bin/sh").unwrap(),
    );
    config.windowing = Windowing::None;
    config.portals.grants = grants.iter().copied().collect::<BTreeSet<Portal>>();
    if ordinary {
        config.dbus.session.call = vec![wrappings_core::config::CallRule {
            name: BusName::from_str("org.example.Ordinary").unwrap(),
            interface: InterfaceName::from_str("org.example.Interface").unwrap(),
            member: None,
            object_path: Some(ObjectPathPattern::Exact(
                ObjectPath::from_str("/org/example/unrelated").unwrap(),
            )),
        }];
    }
    config
}

struct Running {
    _env: TestEnv,
    proxy: Option<Proxy>,
    socket: PathBuf,
    degraded: Vec<DegradedItem>,
}

impl Running {
    fn address(&self) -> String {
        proxy::address_of(&self.socket)
    }

    fn call(&self, bus: &Bus, method: &str, path: &str) -> String {
        let output = Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--dest",
                "org.freedesktop.portal.Desktop",
                "--object-path",
                path,
                "--method",
                method,
            ])
            .env("DBUS_SESSION_BUS_ADDRESS", self.address())
            .output()
            .unwrap();
        let _ = bus;
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }
}

fn start(bus: &Bus, config: &InstanceConfig, env: TestEnv) -> Running {
    let runner = HostRunner::new(&Env::from_process());
    let name = InstanceName::parse("demo").unwrap();
    let store = env.store();
    store.create(&name, config).unwrap();
    let captured = Env {
        session_bus_address: Some(bus.address.clone()),
        system_bus_address: Some(bus.address.clone()),
        ..env.env()
    };
    let mut degraded = Vec::new();
    let launch = Launch {
        store: &store,
        runner: &runner,
        env: &captured,
        name: &name,
        config,
        arguments: &[],
        root: Path::new("/"),
        started_at: 0,
        timing: false,
        dbus_log: Some(LogMode::Parsed),
        already_degraded: Vec::new(),
        announce: true,
    };
    let host = probed(&captured, &env.paths());
    let bwrap = bwrap().unwrap();
    let marker = bridge::marker(&name);
    let proxy = launch::start_proxy(
        &launch,
        &Wrapping {
            bwrap: &bwrap,
            host: &host,
            marker: &marker,
        },
        &mut degraded,
        Timestamp::from_secs(1),
    );
    let socket = env.paths().instance_session_socket(&name).unwrap();
    Running {
        _env: env,
        proxy,
        socket,
        degraded,
    }
}

fn probed(env: &Env, paths: &Paths) -> Host {
    host::probe(&host::Probe {
        root: Path::new("/"),
        env,
        paths,
        windowing: Windowing::None,
        gpu: false,
        audio: false,
        network: NetworkMode::None,
    })
}

fn bwrap() -> Option<PathBuf> {
    HostRunner::new(&Env::from_process()).locate(launch::BWRAP)
}

fn connects(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

#[test]
fn the_proxy_accepts_our_arguments() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let running = start(&bus, &config(&[Portal::FileChooser], true), env);
    assert!(
        running.proxy.is_some(),
        "the proxy did not become ready, {:?}",
        running.degraded
    );
    assert!(running.degraded.is_empty(), "{:?}", running.degraded);
}

#[test]
fn readiness_precedes_the_socket_being_usable() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let running = start(&bus, &config(&[Portal::FileChooser], false), env);
    assert!(running.proxy.is_some());
    assert!(
        connects(&running.socket),
        "the readiness byte arrived before the socket was listening"
    );
}

#[test]
fn closing_the_read_end_stops_the_proxy() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let mut running = start(&bus, &config(&[Portal::FileChooser], false), env);
    assert!(connects(&running.socket));

    running.proxy.take().unwrap().finish();
    let deadline = Instant::now() + Duration::from_secs(5);
    while connects(&running.socket) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !connects(&running.socket),
        "the proxy outlived the readiness pipe"
    );
}

#[test]
fn an_allowed_portal_call_reaches_the_bus() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let running = start(&bus, &config(&[Portal::FileChooser], false), env);
    assert!(running.proxy.is_some());
    let answer = running.call(
        &bus,
        "org.freedesktop.portal.FileChooser.OpenFile",
        "/org/freedesktop/portal/desktop",
    );
    assert!(answer.contains("served"), "{answer}");
}

#[test]
fn a_denied_portal_call_is_refused() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let running = start(&bus, &config(&[Portal::FileChooser], false), env);
    let answer = running.call(
        &bus,
        "org.freedesktop.portal.Camera.AccessCamera",
        "/org/freedesktop/portal/desktop",
    );
    assert!(answer.contains("AccessDenied"), "{answer}");
}

#[test]
fn the_rule_text_means_what_the_proxy_reads() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let running = start(&bus, &config(&[Portal::FileChooser], false), env);
    assert!(running.proxy.is_some());

    let cases = [
        (
            "org.freedesktop.portal.FileChooser.OpenFile",
            "/org/freedesktop/portal/desktop",
            true,
            "the member wildcard suffix",
        ),
        (
            "org.freedesktop.portal.Request.Close",
            "/org/freedesktop/portal/desktop/request/1_42/tok",
            true,
            "the request subtree",
        ),
        (
            "org.freedesktop.portal.Request.Close",
            "/org/freedesktop/portal/desktop/request/1_42/tok/extra",
            true,
            "the collision path",
        ),
        (
            "org.freedesktop.portal.Request.Close",
            "/org/freedesktop/portal/desktop",
            false,
            "the subtree widened upward",
        ),
        (
            "org.freedesktop.portal.Request.Close",
            "/org/freedesktop/portal/desktop/requestfoo",
            false,
            "the element boundary",
        ),
        (
            "org.freedesktop.portal.Camera.AccessCamera",
            "/org/freedesktop/portal/desktop",
            false,
            "a grant leaked between interfaces",
        ),
        (
            "org.freedesktop.portal.Request.Response",
            "/org/freedesktop/portal/desktop/request/1_42/tok",
            false,
            "a broadcast rule authorised a call",
        ),
    ];
    for (method, path, allowed, reason) in cases {
        let answer = running.call(&bus, method, path);
        assert_eq!(
            answer.contains("served"),
            allowed,
            "{reason}, {method} at {path} gave {answer}"
        );
    }
}

#[test]
fn the_response_broadcast_is_delivered() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let running = start(&bus, &config(&[Portal::FileChooser], false), env);
    assert!(running.proxy.is_some());

    let heard = listen(&bus.probe, &running.address());
    assert!(
        heard.contains("org.freedesktop.portal.Request.Response"),
        "the portal reply never arrived, {heard}"
    );
}

fn listen(probe: &Path, address: &str) -> String {
    let output = Command::new(probe)
        .arg("listen")
        .env("DBUS_SESSION_BUS_ADDRESS", address)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_stale_socket_does_not_stop_a_launch() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let name = InstanceName::parse("demo").unwrap();
    let session = env.paths().instance_session_socket(&name).unwrap();
    let system = env.paths().instance_system_socket(&name).unwrap();
    std::fs::create_dir_all(session.parent().unwrap()).unwrap();
    std::fs::write(&session, "a regular file where a socket goes").unwrap();
    let stale = std::os::unix::net::UnixListener::bind(&system).unwrap();
    let before = std::fs::metadata(&system).unwrap().ino();
    drop(stale);

    let running = start(&bus, &config(&[Portal::FileChooser], false), env);
    assert!(
        running.proxy.is_some(),
        "a stale path stopped the launch, {:?}",
        running.degraded
    );
    assert!(connects(&session));
    assert_ne!(
        std::fs::metadata(&system).unwrap().ino(),
        before,
        "the proxy did not rebind the stale socket"
    );
}

fn sandbox_stub(env: &TestEnv, body: &str) -> PathBuf {
    let directory = env.root().join("bin");
    std::fs::create_dir_all(&directory).unwrap();
    let stub = directory.join("bwrap");
    let real = bwrap().unwrap();
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  case $a in *xdg-dbus-proxy) exec {} \"$@\" ;; esac\ndone\n{body}",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    directory
}

fn supervised(bus: &Bus, config: &InstanceConfig, env: &TestEnv, stubs: PathBuf) -> Vec<String> {
    let process = Env::from_process();
    let mut path = vec![stubs];
    path.extend(process.path.clone().unwrap_or_default());
    let runner = HostRunner::new(&Env {
        path: Some(path.clone()),
        ..process
    });
    let name = InstanceName::parse("demo").unwrap();
    let store = env.store();
    store.create(&name, config).unwrap();
    let captured = Env {
        session_bus_address: Some(bus.address.clone()),
        system_bus_address: Some(bus.address.clone()),
        path: Some(path),
        ..env.env()
    };
    let status = launch::supervise(&Launch {
        store: &store,
        runner: &runner,
        env: &captured,
        name: &name,
        config,
        arguments: &[],
        root: Path::new("/"),
        started_at: 0,
        timing: false,
        dbus_log: Some(LogMode::Parsed),
        already_degraded: Vec::new(),
        announce: true,
    });
    assert_eq!(status.map_err(|error| error.to_string()), Ok(0));
    let record =
        std::fs::read_to_string(env.paths().instance_launch_record(&name)).unwrap_or_default();
    let state = std::fs::read_to_string(env.paths().instance_state(&name)).unwrap_or_default();
    vec![record, state]
}

#[test]
fn a_proxy_that_dies_during_the_session_reaches_the_record() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let name = InstanceName::parse("demo").unwrap();
    let socket = env.paths().instance_session_socket(&name).unwrap();
    let stubs = sandbox_stub(
        &env,
        &format!(
            "pkill -f \"xdg-dbus-proxy.*{}\"\nsleep 1\n",
            socket.to_str().unwrap()
        ),
    );

    let written = supervised(&bus, &config(&[Portal::FileChooser], false), &env, stubs);
    for text in &written {
        assert!(
            text.contains("the bus proxy exited while the sandbox was running"),
            "the proxy was killed under the sandbox and this is all the user got, {text}"
        );
        assert!(text.contains("proxy_unavailable"), "{text}");
    }
    assert!(!connects(&socket));
}

#[test]
fn an_orderly_shutdown_records_nothing() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let name = InstanceName::parse("demo").unwrap();
    let socket = env.paths().instance_session_socket(&name).unwrap();
    let stubs = sandbox_stub(&env, "sleep 0.2\n");

    let written = supervised(&bus, &config(&[Portal::FileChooser], false), &env, stubs);
    for text in &written {
        assert!(
            !text.contains("proxy_unavailable"),
            "our own shutdown was reported as the proxy dying, {text}"
        );
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while connects(&socket) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !connects(&socket),
        "the launch returned and left the proxy running"
    );
}

#[test]
fn the_sandbox_cannot_start_before_the_proxy_is_serving() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let name = InstanceName::parse("demo").unwrap();
    let socket = env.paths().instance_session_socket(&name).unwrap();
    let answer = env.root().join("answer");
    let stubs = sandbox_stub(
        &env,
        &format!(
            "DBUS_SESSION_BUS_ADDRESS={} gdbus call --session --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop --method org.freedesktop.portal.FileChooser.OpenFile > {} 2>&1\nexit 0\n",
            proxy::address_of(&socket),
            answer.to_str().unwrap()
        ),
    );

    supervised(&bus, &config(&[Portal::FileChooser], false), &env, stubs);
    let served = std::fs::read_to_string(&answer).unwrap();
    assert!(
        served.contains("served"),
        "the sandbox ran before the proxy was serving the rules, {served}"
    );
}

#[test]
fn an_unreachable_bus_degrades() {
    let env = TestEnv::new();
    if HostRunner::new(&Env::from_process())
        .locate(proxy::PROGRAM)
        .is_none()
    {
        missing(&format!("{} is not on PATH", proxy::PROGRAM));
        return;
    }
    let runner = HostRunner::new(&Env::from_process());
    let name = InstanceName::parse("demo").unwrap();
    let store = env.store();
    let config = config(&[Portal::FileChooser], false);
    store.create(&name, &config).unwrap();
    let absent = env.root().join("no-such-bus");
    let captured = Env {
        session_bus_address: Some(proxy::address_of(&absent)),
        system_bus_address: Some(proxy::address_of(&absent)),
        ..env.env()
    };
    let mut degraded = Vec::new();
    let launch = Launch {
        store: &store,
        runner: &runner,
        env: &captured,
        name: &name,
        config: &config,
        arguments: &[],
        root: Path::new("/"),
        started_at: 0,
        timing: false,
        dbus_log: None,
        already_degraded: Vec::new(),
        announce: true,
    };
    let host = probed(&captured, &env.paths());
    let bwrap = bwrap().unwrap();
    let marker = bridge::marker(&name);
    let started = launch::start_proxy(
        &launch,
        &Wrapping {
            bwrap: &bwrap,
            host: &host,
            marker: &marker,
        },
        &mut degraded,
        Timestamp::from_secs(1),
    );
    assert!(started.is_none());
    assert_eq!(degraded.len(), 2, "{degraded:?}");
    for item in &degraded {
        assert!(item.detail.contains("no-such-bus"), "{}", item.detail);
        assert!(item.detail.contains("absent"), "{}", item.detail);
    }
}

#[test]
fn the_log_is_only_captured_when_it_was_asked_for() {
    let env = TestEnv::new();
    let Some(bus) = start_bus(&env) else {
        return;
    };
    let runner = HostRunner::new(&Env::from_process());
    let name = InstanceName::parse("demo").unwrap();
    let store = env.store();
    let config = config(&[Portal::FileChooser], false);
    store.create(&name, &config).unwrap();
    let captured = Env {
        session_bus_address: Some(bus.address.clone()),
        system_bus_address: Some(bus.address.clone()),
        ..env.env()
    };
    let mut degraded = Vec::new();
    let host = probed(&captured, &env.paths());
    let bwrap = bwrap().unwrap();
    let marker = bridge::marker(&name);
    let started = Instant::now();
    let launch = Launch {
        store: &store,
        runner: &runner,
        env: &captured,
        name: &name,
        config: &config,
        arguments: &[],
        root: Path::new("/"),
        started_at: 0,
        timing: false,
        dbus_log: None,
        already_degraded: Vec::new(),
        announce: true,
    };
    let proxy = launch::start_proxy(
        &launch,
        &Wrapping {
            bwrap: &bwrap,
            host: &host,
            marker: &marker,
        },
        &mut degraded,
        Timestamp::from_secs(1),
    );
    let waited = started.elapsed();
    assert!(proxy.is_some(), "{degraded:?}");
    assert!(
        waited < Duration::from_millis(500),
        "readiness took {waited:?}, which is the stdout reader being waited on"
    );

    let mut buffer = [0u8; 1];
    let socket = env.paths().instance_session_socket(&name).unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let _ = stream.read(&mut buffer);
}
