#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod tools;

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use wrappings_core::bridge;
use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Runner};
use wrappings_core::name::InstanceName;
use wrappings_core::state::{LaunchOutcome, parse_record};

const BARE: &str = "schema_version = 1
windowing = \"wayland\"

[launch]
executable = \"/bin/sh\"
";

const BUS: &str = "<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>";

const NEEDED: [&str; 3] = ["bwrap", "xdg-dbus-proxy", "dbus-daemon"];

struct Bridge {
    root: tempfile::TempDir,
    address: String,
    daemon: u32,
    running: Option<Child>,
    parked: Option<std::process::ChildStdin>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.parked.take());
        if let Some(mut child) = self.running.take() {
            let _ = child.wait();
        }
        let _ = Command::new("kill").arg(self.daemon.to_string()).status();
    }
}

fn located(name: &str) -> Option<PathBuf> {
    HostRunner::new(&Env::from_process()).locate(name)
}

fn start() -> Option<Bridge> {
    for name in NEEDED {
        if located(name).is_none() {
            println!("{name} is not on PATH, this real bridge test is skipped");
            return None;
        }
    }
    let root = tempfile::tempdir().unwrap();
    let settings = root.path().join("bus.conf");
    std::fs::write(&settings, BUS).unwrap();
    let started = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", settings.display()))
        .args(["--print-address=1", "--print-pid=1", "--fork"])
        .output()
        .ok()?;
    if !started.status.success() {
        println!("dbus-daemon would not start, this real bridge test is skipped");
        return None;
    }
    let printed = String::from_utf8_lossy(&started.stdout);
    let mut lines = printed.lines();
    let address = lines.next()?.to_owned();
    let daemon: u32 = lines.next()?.trim().parse().ok()?;

    for directory in ["config", "data", "run", "bin", "captured", "home"] {
        std::fs::create_dir(root.path().join(directory)).unwrap();
    }
    let bridge = Bridge {
        root,
        address,
        daemon,
        running: None,
        parked: None,
    };
    if let Some(found) = located("dbus-send") {
        std::os::unix::fs::symlink(found, bridge.path("bin").join("dbus-send")).unwrap();
    }
    let real = located("bwrap").unwrap();
    bridge.stub(
        "bwrap",
        &format!(
            r#"#!/bin/sh
for a in "$@"; do
  case $a in *xdg-dbus-proxy) exec {} "$@" ;; esac
done
printf '%s\n' "$@" > "$CAPTURED/bwrap"
touch "$CAPTURED/running"
read parked
exit 0
"#,
            real.display()
        ),
    );
    std::os::unix::fs::symlink(
        located("xdg-dbus-proxy").unwrap(),
        bridge.path("bin/xdg-dbus-proxy"),
    )
    .unwrap();
    Some(bridge)
}

impl Bridge {
    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    fn stub(&self, name: &str, body: &str) {
        let path = self.path("bin").join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wrappings"));
        command
            .args(arguments)
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.path("bin").display(),
                    tools::beside(self.root.path()).display()
                ),
            )
            .env("CAPTURED", self.path("captured"))
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env_remove("XAUTHORITY");
        command
    }

    fn create(&self, picker: bool) {
        let created = self
            .command(&["create", "demo", "--executable", "/bin/sh"])
            .output()
            .unwrap();
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        let path = self
            .path("data")
            .join("wrappings/instances/demo/instance.toml");
        let text = BARE
            .to_owned()
            .replace("windowing = \"wayland\"", "windowing = \"none\"");
        let grants = if picker {
            "\n[portals]\ngrants = [\"file_chooser\"]\n"
        } else {
            ""
        };
        std::fs::write(&path, format!("{text}{grants}")).unwrap();
    }

    fn launch(&mut self) {
        let mut running = self
            .command(&["run", "demo", "-c", "true"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(self.path("captured/stderr")).unwrap())
            .spawn()
            .unwrap();
        self.parked = running.stdin.take();
        self.running = Some(running);
        let mut waited = 0;
        while !self.path("captured/running").exists() && waited < 10_000 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            waited += 1;
        }
        assert!(
            self.path("captured/running").exists(),
            "the sandbox never started, {}",
            self.complaints()
        );
    }

    fn release(&mut self) {
        drop(self.parked.take());
        if let Some(mut child) = self.running.take() {
            assert_eq!(
                child.wait().unwrap().code(),
                Some(0),
                "{}",
                self.complaints()
            );
        }
    }

    fn complaints(&self) -> String {
        std::fs::read_to_string(self.path("captured/stderr")).unwrap_or_default()
    }

    fn bwrapinfo(&self) -> PathBuf {
        self.path("run/.flatpak/wrappings-demo/bwrapinfo.json")
    }

    fn child_pid(&self) -> u32 {
        let text = std::fs::read_to_string(self.bwrapinfo()).unwrap_or_else(|error| {
            panic!("{}, {}", error, self.complaints());
        });
        bridge::child_pid_of(&text).unwrap_or_else(|| panic!("{text}"))
    }

    fn record(&self) -> Option<wrappings_core::state::LaunchRecord> {
        let path = self
            .path("data")
            .join("wrappings/instances/demo/last-launch.toml");
        let text = std::fs::read_to_string(&path).ok()?;
        parse_record(Path::new("last-launch.toml"), &text)
    }
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[test]
fn a_launch_places_a_readable_marker() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(true);
    bridge.launch();

    let pid = bridge.child_pid();
    let marker = format!("/proc/{pid}/root/.flatpak-info");
    let text = std::fs::read_to_string(&marker)
        .unwrap_or_else(|error| panic!("the portal could not read {marker}, {error}"));
    assert!(text.contains("[Application]"), "{text}");
    assert!(text.contains("name=com.mudlej.wrappings.demo"), "{text}");
    assert!(text.contains("instance-id=wrappings-demo"), "{text}");

    bridge.release();
}

#[test]
fn the_marker_the_portal_would_read_is_the_one_we_rendered() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(true);
    bridge.launch();

    let pid = bridge.child_pid();
    let placed = std::fs::read_to_string(format!("/proc/{pid}/root/.flatpak-info")).unwrap();
    let name = InstanceName::parse("demo").unwrap();
    assert_eq!(placed, bridge::marker(&name).text);
    let mode = std::fs::metadata(format!("/proc/{pid}/root/.flatpak-info"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600, "{mode:o}");

    bridge.release();
}

#[test]
fn the_child_pid_is_the_proxy() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(true);
    bridge.launch();

    let pid = bridge.child_pid();
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
    let first = cmdline.split(|byte| *byte == 0).next().unwrap_or_default();
    let program = String::from_utf8_lossy(first).into_owned();
    assert!(
        program.ends_with("xdg-dbus-proxy"),
        "the published pid is {program}, not the proxy"
    );

    bridge.release();
}

#[test]
fn the_proxy_still_proxies_when_sandboxed() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(true);
    bridge.launch();

    let socket = bridge.path("run/wrappings/demo/bus");
    let answered = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.DBus",
            "--object-path",
            "/org/freedesktop/DBus",
            "--method",
            "org.freedesktop.DBus.ListNames",
        ])
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", socket.display()),
        )
        .output()
        .unwrap();
    assert!(
        answered.status.success(),
        "the sandboxed proxy stopped proxying, {}",
        String::from_utf8_lossy(&answered.stderr)
    );
    assert!(
        String::from_utf8_lossy(&answered.stdout).contains("org.freedesktop.DBus"),
        "{}",
        String::from_utf8_lossy(&answered.stdout)
    );

    bridge.release();
}

#[test]
fn closing_the_launch_stops_the_wrapped_proxy() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(true);
    bridge.launch();
    let pid = bridge.child_pid();
    assert!(alive(pid));

    bridge.release();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while alive(pid) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!alive(pid), "the wrapped proxy outlived the launch");
    assert!(
        !bridge.bwrapinfo().exists(),
        "the file the portal reads outlived the launch"
    );
    assert!(!bridge.bwrapinfo().parent().unwrap().exists());
}

#[test]
fn an_absent_document_portal_degrades_and_launches() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(true);
    bridge.launch();

    let mut running = String::new();
    std::fs::File::open(bridge.path("captured/stderr"))
        .unwrap()
        .read_to_string(&mut running)
        .unwrap();
    assert!(
        running.contains("portal_unavailable"),
        "a bus with no document portal was not reported, {running}"
    );
    assert!(bridge.path("captured/bwrap").exists(), "{running}");

    bridge.release();
    let record = bridge.record().unwrap();
    assert_eq!(record.outcome, LaunchOutcome::Degraded);
    assert!(
        record
            .detail
            .iter()
            .any(|line| line.contains("ServiceUnknown")),
        "{:?}",
        record.detail
    );
}

#[test]
fn an_instance_without_the_picker_still_gets_a_sandboxed_proxy() {
    let Some(mut bridge) = start() else {
        return;
    };
    bridge.create(false);
    bridge.launch();

    let pid = bridge.child_pid();
    let text = std::fs::read_to_string(format!("/proc/{pid}/root/.flatpak-info")).unwrap();
    assert!(text.contains("name=com.mudlej.wrappings.demo"), "{text}");
    let sandbox = std::fs::read_to_string(bridge.path("captured/bwrap")).unwrap();
    assert!(
        !sandbox.contains("/doc"),
        "an instance without the grant was given the document bind"
    );

    bridge.release();
}
