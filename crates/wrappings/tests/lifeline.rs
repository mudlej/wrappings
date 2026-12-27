#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(dead_code)]

mod tools;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BARE: &str = "schema_version = 1
windowing = \"wayland\"

[launch]
executable = \"/bin/sh\"
";

const BWRAP: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$CAPTURED/bwrap"
echo one >> "$CAPTURED/sandboxes"
prev=
json=
for a in "$@"; do
  if [ "$prev" = --json-status-fd ]; then json=$a; fi
  prev=$a
done
while [ "$1" != "--" ]; do shift; done
shift
echo $$ > "$CAPTURED/agent-pid"
if [ -n "$json" ]; then
  printf '{ "child-pid": %d, "mnt-namespace": 4026534020 }\n' $$ > /proc/self/fd/$json
fi
for a in "$@"; do
  shift
  case $a in /run/wrappings/agent) a=$AGENT ;; esac
  set -- "$@" "$a"
done
exec "$@"
"#;

const PARKED: &str = "read parked; exit 0";

const PASTA: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$CAPTURED/pasta"
while [ "$1" != "--" ]; do shift; done
shift
exec "$@"
"#;

const PASTA_THAT_EXITS_ZERO: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$CAPTURED/pasta"
exit 0
"#;

const PASTA_THAT_FAILS: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$CAPTURED/pasta"
echo "Failed to set up tap device in namespace" >&2
exit 1
"#;

struct Live {
    root: tempfile::TempDir,
    running: Option<Child>,
    parked: Option<std::process::ChildStdin>,
}

impl Drop for Live {
    fn drop(&mut self) {
        drop(self.parked.take());
        if let Some(mut child) = self.running.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Live {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for directory in ["config", "data", "run", "bin", "captured", "home"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        let live = Self {
            root,
            running: None,
            parked: None,
        };
        live.stub("bwrap", BWRAP);
        live
    }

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
            .env(
                "AGENT",
                Path::new(env!("CARGO_BIN_EXE_wrappings")).with_file_name("wrappings-agent"),
            )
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
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY");
        command
    }

    fn create(&self, mode: &str) {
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
        std::fs::write(&path, format!("{text}\n[network]\nmode = \"{mode}\"\n")).unwrap();
    }

    fn start(&mut self) {
        let mut running = self
            .command(&["run", "demo", "-c", PARKED])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(self.path("captured/stderr")).unwrap())
            .spawn()
            .unwrap();
        self.parked = running.stdin.take();
        self.running = Some(running);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if self.agents() > 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "the sandbox never started, {}",
            std::fs::read_to_string(self.path("captured/stderr")).unwrap_or_default()
        );
    }

    fn agents(&self) -> usize {
        let Ok(text) = std::fs::read_to_string(self.path("captured/agent-pid")) else {
            return 0;
        };
        let Ok(pid) = text.trim().parse::<u32>() else {
            return 0;
        };
        let cmdline = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        usize::from(cmdline.contains("wrappings-agent"))
    }

    fn lock_is_free(&self) -> bool {
        let path = self.path("run/wrappings/demo.lock");
        let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) else {
            return true;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                true
            }
            Err(_) => false,
        }
    }
}

fn agent_is_built() -> bool {
    let built = Path::new(env!("CARGO_BIN_EXE_wrappings"))
        .parent()
        .map(|directory| directory.join("wrappings-agent"));
    if built.is_some_and(|path| path.is_file()) {
        return true;
    }
    println!("wrappings-agent is not built beside wrappings, this test is skipped");
    false
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn killing_the_supervisor_ends_the_sandbox() {
    if !agent_is_built() {
        return;
    }
    let mut live = Live::new();
    live.create("none");
    live.start();
    assert_eq!(live.agents(), 1);
    assert!(
        !live.lock_is_free(),
        "the lock was free while a sandbox ran"
    );

    let mut supervisor = live.running.take().unwrap();
    supervisor.kill().unwrap();
    supervisor.wait().unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while (live.agents() > 0 || !live.lock_is_free()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        live.agents(),
        0,
        "the sandbox outlived the supervisor that owned it"
    );
    assert!(
        live.lock_is_free(),
        "the lock is still held after the sandbox ended"
    );
}

#[test]
fn the_lock_is_never_free_while_a_sandbox_runs() {
    if !agent_is_built() {
        return;
    }
    let mut live = Live::new();
    live.create("none");
    live.start();

    for _ in 0..25 {
        let agents = live.agents();
        let free = live.lock_is_free();
        assert!(
            !(agents > 0 && free),
            "a sandbox was running while the lock read free, which is what lets a second launch start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    let mut supervisor = live.running.take().unwrap();
    supervisor.kill().unwrap();
    supervisor.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while live.agents() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        live.agents(),
        0,
        "the sandbox outlived the supervisor, so the lock and the sandbox are out of step for good rather than for one poll"
    );
}

#[test]
fn a_missing_pasta_degrades_and_starts_with_no_network() {
    let live = Live::new();
    live.create("isolated");
    let launched = live
        .command(&["run", "demo", "-c", "true"])
        .output()
        .unwrap();
    assert!(launched.status.success(), "{}", stderr(&launched));

    let state =
        std::fs::read_to_string(live.path("data/wrappings/instances/demo/state.toml")).unwrap();
    assert!(state.contains("network_helper_unavailable"), "{state}");
    assert!(state.contains("no network at all"), "{state}");

    let captured = std::fs::read_to_string(live.path("captured/bwrap")).unwrap_or_default();
    assert!(
        captured.contains("--unshare-net"),
        "an instance that asked to be isolated and could not be got the host network, {captured}"
    );
}

fn captured(live: &Live, name: &str) -> Vec<String> {
    std::fs::read_to_string(live.path("captured").join(name))
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

#[test]
fn an_isolated_launch_goes_through_pasta_and_the_sandbox_still_starts() {
    if !agent_is_built() {
        return;
    }
    let live = Live::new();
    live.create("isolated");
    live.stub("pasta", PASTA);

    let launched = live
        .command(&["run", "demo", "-c", "true"])
        .output()
        .unwrap();
    assert!(launched.status.success(), "{}", stderr(&launched));

    let pasta = captured(&live, "pasta");
    assert!(pasta.iter().any(|word| word == "--config-net"), "{pasta:?}");
    assert!(pasta.iter().any(|word| word == "--quiet"), "{pasta:?}");
    let end = pasta.iter().position(|word| word == "--").unwrap();
    assert!(
        pasta[end + 1] == "/bin/sh" && pasta[end + 4].ends_with("wrappings-agent"),
        "pasta did not enter through the descriptor relay, {pasta:?}"
    );
    assert_eq!(pasta[end + 5], "--relay-fds", "{pasta:?}");
    let sandbox_at = pasta[end + 6..]
        .iter()
        .position(|word| word == "--")
        .map(|offset| end + 7 + offset)
        .unwrap_or_else(|| panic!("{pasta:?}"));
    assert!(pasta[sandbox_at].ends_with("bwrap"), "{pasta:?}");

    let sandbox = captured(&live, "bwrap");
    assert!(
        !sandbox.iter().any(|word| word == "--unshare-net"),
        "the sandbox unshared the network under pasta, {sandbox:?}"
    );
    assert!(
        sandbox.iter().any(|word| word == "--json-status-fd"),
        "nothing would tell a failed pasta from an application that ran, {sandbox:?}"
    );
    let state = std::fs::read_to_string(live.path("data/wrappings/instances/demo/state.toml"))
        .unwrap_or_default();
    assert!(
        !state.contains("network_helper_unavailable"),
        "a working pasta was reported as unavailable, {state}"
    );
}

#[test]
fn a_pasta_that_dies_before_the_sandbox_starts_is_recorded_as_a_failure() {
    if !agent_is_built() {
        return;
    }
    let live = Live::new();
    live.create("isolated");
    live.stub("pasta", PASTA_THAT_FAILS);

    let launched = live
        .command(&["run", "demo", "-c", "true"])
        .output()
        .unwrap();
    assert!(
        captured(&live, "bwrap").is_empty(),
        "the sandbox started even though pasta failed"
    );
    let _ = launched;

    let record =
        std::fs::read_to_string(live.path("data/wrappings/instances/demo/last-launch.toml"))
            .unwrap_or_default();
    assert!(
        record.contains("network_helper_unavailable"),
        "a pasta that never started the sandbox was not recorded, {record}"
    );
    assert!(
        record.contains("exited before the sandbox started"),
        "{record}"
    );
    let state = std::fs::read_to_string(live.path("data/wrappings/instances/demo/state.toml"))
        .unwrap_or_default();
    assert!(state.contains("network_helper_unavailable"), "{state}");
}

#[test]
fn every_refusal_route_exits_non_zero() {
    if !agent_is_built() {
        return;
    }
    let routes: [(&str, &str); 2] = [
        ("a helper that fails", PASTA_THAT_FAILS),
        (
            "a helper that exits zero without starting the sandbox",
            PASTA_THAT_EXITS_ZERO,
        ),
    ];
    for (what, stub) in routes {
        let live = Live::new();
        live.create("isolated");
        live.stub("pasta", stub);

        let launched = live
            .command(&["run", "demo", "-c", "true"])
            .output()
            .unwrap();
        assert!(
            captured(&live, "bwrap").is_empty(),
            "{what} started a sandbox anyway"
        );
        let record =
            std::fs::read_to_string(live.path("data/wrappings/instances/demo/last-launch.toml"))
                .unwrap_or_default();
        assert!(
            record.contains("outcome = \"refused\""),
            "{what} was not recorded as a refusal, {record}"
        );
        assert_ne!(
            launched.status.code(),
            Some(0),
            "{what} recorded a refusal and told its caller the application ran, {}",
            stderr(&launched)
        );
        assert!(
            stderr(&launched).contains("never started"),
            "{what} said nothing of its own at the terminal, {}",
            stderr(&launched)
        );
    }
}

#[test]
fn the_other_refusal_routes_still_exit_non_zero() {
    let live = Live::new();
    live.create("none");

    let absent = live.command(&["run", "missing"]).output().unwrap();
    assert_eq!(absent.status.code(), Some(1), "{}", stderr(&absent));

    live.stub("bwrap", "#!/bin/sh\nexit 0\n");
    std::fs::remove_file(live.path("bin/bwrap")).unwrap();
    let without = live
        .command(&["run", "demo", "-c", "true"])
        .output()
        .unwrap();
    assert_eq!(without.status.code(), Some(1), "{}", stderr(&without));
    let record =
        std::fs::read_to_string(live.path("data/wrappings/instances/demo/last-launch.toml"))
            .unwrap_or_default();
    assert!(record.contains("outcome = \"refused\""), "{record}");
}
