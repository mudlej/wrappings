#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod tools;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use wrappings_core::state::{LaunchOutcome, parse_record};

const BARE: &str = "schema_version = 1
windowing = \"wayland\"

[launch]
executable = \"/bin/sh\"
";

const WRAPPER: &str = r#"#!/bin/sh
prev=
json=
wrapper=
for a in "$@"; do
  if [ "$prev" = --json-status-fd ]; then json=$a; fi
  case $a in *xdg-dbus-proxy) wrapper=yes ;; esac
  prev=$a
done
if [ -n "$wrapper" ]; then
  printf '%s\n' "$@" > "$CAPTURED/wrapper"
  while [ "$1" != "--" ]; do shift; done
  shift
  printf '{ "child-pid": %d, "mnt-namespace": 4026534020 }\n' $$ > /proc/self/fd/$json
  exec "$@"
fi
"#;

const PROXY: &str = r#"#!/bin/sh
exec 2>/dev/null
printf '%s\n' "$@" > "$CAPTURED/proxy"
for a in "$@"; do case "$a" in --fd=*) fd=${a#--fd=} ;; esac; done
printf x > /proc/self/fd/$fd
sleep 5
"#;

const DBUS_SEND: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$CAPTURED/dbus-send"
exit 0
"#;

fn sandbox_stub(body: &str) -> String {
    format!("{WRAPPER}{body}")
}

struct Harness {
    root: tempfile::TempDir,
    buses: tempfile::TempDir,
    listening: Vec<std::os::unix::net::UnixListener>,
    extra: Vec<(String, String)>,
}

impl Harness {
    fn new() -> Self {
        Self::rooted(tempfile::tempdir().unwrap())
    }

    fn outside_tmp() -> Option<Self> {
        let holder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/run");
        std::fs::create_dir_all(&holder).unwrap();
        let holder = std::fs::canonicalize(&holder).unwrap();
        if holder.starts_with("/tmp") {
            println!(
                "the checkout is under /tmp at {}, so a bind of /tmp would swallow this test's own scratch root and invert its premise, this test is skipped",
                holder.display()
            );
            return None;
        }
        Some(Self::rooted(tempfile::TempDir::new_in(&holder).unwrap()))
    }

    fn rooted(root: tempfile::TempDir) -> Self {
        for directory in ["config", "data", "run", "bin", "captured", "home"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        let mut harness = Self {
            root,
            buses: tempfile::tempdir().unwrap(),
            listening: Vec::new(),
            extra: Vec::new(),
        };
        harness.stub(
            "bwrap",
            &sandbox_stub("printf '%s\\n' \"$@\" > \"$CAPTURED/bwrap\"\nexit 0\n"),
        );
        harness.stub("xdg-dbus-proxy", PROXY);
        harness.stub("dbus-send", DBUS_SEND);
        for name in ["bus-real", "system-bus-real"] {
            let path = harness.bus(name);
            harness
                .listening
                .push(std::os::unix::net::UnixListener::bind(&path).unwrap());
        }
        harness
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    fn bus(&self, name: &str) -> PathBuf {
        self.buses.path().join(name)
    }

    fn stub(&self, name: &str, body: &str) {
        let path = self.path("bin").join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        if name == "systemd-run" {
            let manager = self.path("run/systemd");
            let _ = std::fs::create_dir(&manager);
            let _ = std::os::unix::net::UnixListener::bind(manager.join("private"));
        }
    }

    fn remove_stub(&self, name: &str) {
        let _ = std::fs::remove_file(self.path("bin").join(name));
    }

    fn captured(&self, name: &str) -> Option<Vec<String>> {
        std::fs::read_to_string(self.path("captured").join(name))
            .ok()
            .map(|text| text.lines().map(str::to_owned).collect())
    }

    fn instance_file(&self, name: &str, file: &str) -> PathBuf {
        self.path("data")
            .join("wrappings/instances")
            .join(name)
            .join(file)
    }

    fn create(&self, name: &str, windowing: &str) {
        let created = self.run(&["create", name, "--executable", "/bin/sh"]);
        assert_eq!(code(&created), 0, "{}", stderr(&created));
        let path = self.instance_file(name, "instance.toml");
        let text = BARE.to_owned();
        std::fs::write(
            &path,
            text.replace(
                "windowing = \"wayland\"",
                &format!("windowing = \"{windowing}\""),
            ),
        )
        .unwrap();
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wrappings"));
        command
            .args(arguments)
            .envs(self.extra.clone())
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
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", self.bus("bus-real").display()),
            )
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", self.bus("system-bus-real").display()),
            )
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env_remove("XAUTHORITY");
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn degraded_in_state(harness: &Harness, name: &str) -> bool {
    std::fs::read_to_string(harness.instance_file(name, "state.toml"))
        .is_ok_and(|text| text.contains("[[degraded]]"))
}

fn index_of(words: &[String], value: &str) -> usize {
    words
        .iter()
        .position(|word| word == value)
        .unwrap_or_else(|| panic!("{value} is not in {words:?}"))
}

fn wait_for(condition: impl Fn() -> bool, complaint: &str) {
    let mut waited = 0;
    while !condition() && waited < 10_000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        waited += 1;
    }
    assert!(condition(), "{complaint}");
}

fn portal_degraded(harness: &Harness, name: &str) -> bool {
    std::fs::read_to_string(harness.instance_file(name, "state.toml"))
        .is_ok_and(|text| text.contains("portal_unavailable"))
}

fn record(harness: &Harness, name: &str) -> Option<wrappings_core::state::LaunchRecord> {
    let path = harness.instance_file(name, "last-launch.toml");
    let text = std::fs::read_to_string(&path).ok()?;
    parse_record(Path::new("last-launch.toml"), &text)
}

#[test]
fn a_launch_without_a_systemd_manager_records_the_scope_and_continues() {
    let harness = Harness::new();
    harness.create("demo", "none");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let captured = harness.captured("bwrap").unwrap();
    assert!(captured.contains(&"--unshare-user".to_owned()));
    assert_eq!(captured[captured.len() - 4], "--");
    assert_eq!(captured[captured.len() - 3], "/bin/sh");
    assert_eq!(captured[captured.len() - 2], "-c");

    let state = std::fs::read_to_string(harness.instance_file("demo", "state.toml")).unwrap();
    assert!(state.contains("scope_unavailable"), "{state}");
    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::Degraded);
    assert!(
        written
            .detail
            .iter()
            .any(|line| line.contains("no systemd user manager"))
    );
}

#[test]
fn a_missing_instance_is_refused_without_a_record() {
    let harness = Harness::new();
    let output = harness.run(&["run", "absent"]);
    assert_eq!(code(&output), 1);
    assert!(
        stderr(&output).contains("no instance named absent"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("hint: "));
    assert!(!harness.instance_file("absent", "last-launch.toml").exists());
}

#[test]
fn a_configuration_that_does_not_validate_is_refused_and_recorded() {
    let harness = Harness::new();
    harness.create("demo", "none");
    let path = harness.instance_file("demo", "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace(
            "executable = \"/bin/sh\"",
            "executable = \"/usr/bin/definitely-absent\"",
        ),
    )
    .unwrap();

    let output = harness.run(&["run", "demo"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    let reported = stderr(&output);
    assert!(reported.contains("does not exist"), "{reported}");

    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::Refused);
    assert!(harness.captured("bwrap").is_none());

    assert_eq!(
        written.detail[0],
        "1 problem in ".to_owned() + path.to_str().unwrap()
    );
    assert_eq!(
        written.detail[1],
        "launch.executable: /usr/bin/definitely-absent does not exist"
    );
    assert_eq!(
        written.detail[2],
        "hint: install the application, or point launch.executable at the installed binary"
    );
    for line in &written.detail[1..] {
        assert!(
            reported.contains(line.trim_start_matches("hint: ")),
            "{line}"
        );
    }
}

#[test]
fn a_second_launch_is_refused_while_the_first_holds_the_lock() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "bwrap",
        &sandbox_stub("printf '%s\\n' \"$@\" > \"$CAPTURED/bwrap\"\ntouch \"$CAPTURED/running\"\nread parked\nexit 0\n"),
    );

    let mut holder = harness
        .command(&["run", "demo", "-c", "true"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut waited = 0;
    while !harness.path("captured/running").exists() && waited < 5000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        waited += 1;
    }
    assert!(
        harness.path("captured/running").exists(),
        "the first launch never started"
    );
    assert!(harness.path("run/wrappings/demo.lock").is_file());

    let refused = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&refused), 1);
    assert!(
        stderr(&refused).contains("did not take the arguments"),
        "{}",
        stderr(&refused)
    );
    assert!(
        stderr(&refused).contains("close demo and start it again"),
        "{}",
        stderr(&refused)
    );

    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::Refused);
    assert!(
        written.detail[0].contains("did not take the arguments"),
        "{:?}",
        written.detail
    );

    drop(holder.stdin.take());
    holder.kill().unwrap();
    holder.wait().unwrap();
    harness.stub(
        "bwrap",
        &sandbox_stub("printf '%s\\n' \"$@\" > \"$CAPTURED/bwrap\"\nexit 0\n"),
    );

    let after = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&after), 0, "{}", stderr(&after));
}

#[test]
fn the_lock_is_a_sibling_of_the_directory_the_sandbox_can_reach() {
    let harness = Harness::new();
    harness.create("demo", "none");
    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let lock = harness.path("run/wrappings/demo.lock");
    assert!(lock.is_file());
    assert!(
        harness.path("run/wrappings/demo").is_dir(),
        "the bus socket directory was not created"
    );
    assert!(
        !harness.path("run/wrappings/demo/demo.lock").exists(),
        "the lock is inside the directory the sandbox can reach"
    );
    let captured = harness.captured("bwrap").unwrap();
    assert!(
        !captured
            .iter()
            .any(|argument| argument.contains("demo.lock")),
        "the lock reached the sandbox"
    );
}

#[test]
fn the_degraded_list_is_replaced_rather_than_appended() {
    let harness = Harness::new();
    harness.create("demo", "wayland");

    let first = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&first), 0, "{}", stderr(&first));
    let state = std::fs::read_to_string(harness.instance_file("demo", "state.toml")).unwrap();
    assert_eq!(state.matches("[[degraded]]").count(), 2, "{state}");

    let second = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&second), 0, "{}", stderr(&second));
    let state = std::fs::read_to_string(harness.instance_file("demo", "state.toml")).unwrap();
    assert_eq!(state.matches("[[degraded]]").count(), 2, "{state}");
}

#[test]
fn an_unchanged_degraded_list_does_not_touch_the_state_file() {
    let harness = Harness::new();
    harness.create("demo", "none");

    assert_eq!(code(&harness.run(&["run", "demo", "-c", "true"])), 0);
    let path = harness.instance_file("demo", "state.toml");
    let before = std::fs::read_to_string(&path).unwrap();
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));

    assert_eq!(code(&harness.run(&["run", "demo", "-c", "true"])), 0);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), stamp);
}

#[test]
fn a_clean_launch_leaves_no_record() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "systemd-run",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$CAPTURED/systemd-run\"\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
    );

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let captured = harness.captured("systemd-run").unwrap();
    assert_eq!(captured[0], "--user");
    assert_eq!(captured[1], "--scope");
    assert!(captured.contains(&"--unit=wrappings-demo.scope".to_owned()));
    assert!(captured.contains(&"sandbox-exec".to_owned()));
    assert!(captured.contains(&"--started-at".to_owned()));

    assert!(
        !harness.instance_file("demo", "last-launch.toml").exists(),
        "a clean launch left a record, {}",
        std::fs::read_to_string(harness.instance_file("demo", "last-launch.toml"))
            .unwrap_or_default()
    );
    assert!(!degraded_in_state(&harness, "demo"));
}

#[test]
fn the_handed_to_scope_record_survives_a_scope_that_fails() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub("systemd-run", "#!/bin/sh\nexit 3\n");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 3, "{}", stderr(&output));
    assert!(
        harness.captured("bwrap").is_none(),
        "the sandbox was started anyway"
    );

    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::HandedToScope);
    assert_eq!(written.detail, vec!["wrappings-demo.scope".to_owned()]);
}

#[test]
fn a_clean_launch_removes_the_record_the_scope_left() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "systemd-run",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$CAPTURED/systemd-run\"\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
    );

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(!harness.instance_file("demo", "last-launch.toml").exists());
}

#[test]
fn the_notification_carries_one_line_per_cause() {
    let harness = Harness::new();
    harness.create("demo", "wayland");
    harness.stub(
        "notify-send",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$CAPTURED/notify-send\"\n",
    );

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let mut waited = 0;
    while harness.captured("notify-send").is_none() && waited < 2000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        waited += 1;
    }
    let captured = harness.captured("notify-send").unwrap();
    assert_eq!(captured[0], "--app-name=wrappings");
    assert_eq!(captured[1], "--urgency=normal");
    assert_eq!(captured[2], "demo started with limits");
    assert!(captured[3].contains("scope_unavailable"), "{captured:?}");
    assert!(captured.iter().any(|line| line.contains("Wayland")));
}

#[test]
fn without_a_notifier_the_causes_go_to_stderr() {
    let harness = Harness::new();
    harness.create("demo", "wayland");
    harness.remove_stub("notify-send");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let reported = stderr(&output);
    assert!(
        reported.contains("warning: demo started with limits"),
        "{reported}"
    );
    assert!(reported.contains("scope_unavailable"), "{reported}");
}

#[test]
fn a_missing_bwrap_refuses_the_launch() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.remove_stub("bwrap");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 1);
    assert!(
        stderr(&output).contains("bwrap is not on PATH"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("hint: "));
    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::Refused);
    assert!(written.detail[0].contains("bwrap"));
}

#[test]
fn arguments_reach_the_sandbox_unchanged() {
    let harness = Harness::new();
    harness.create("demo", "none");

    let output = harness.run(&[
        "run",
        "demo",
        "-c",
        "--new-window",
        "https://example.invalid",
    ]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let captured = harness.captured("bwrap").unwrap();
    let tail = &captured[captured.len() - 4..];
    assert_eq!(
        tail,
        [
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            "--new-window".to_owned(),
            "https://example.invalid".to_owned()
        ]
    );
}

#[test]
fn the_exit_status_of_the_sandbox_is_the_exit_status_of_run() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub("bwrap", &sandbox_stub("exit 7\n"));

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 7);
}

#[test]
fn the_timing_line_reports_micros_to_bwrap() {
    let harness = Harness::new();
    harness.create("demo", "none");

    let output = harness.run(&["--timing", "run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let line = stderr(&output)
        .lines()
        .find(|line| line.starts_with("timing: "))
        .map(str::to_owned)
        .unwrap();
    assert!(line.ends_with(" us to bwrap"), "{line}");
    let micros = line
        .trim_start_matches("timing: ")
        .trim_end_matches(" us to bwrap");
    assert!(micros.parse::<u64>().is_ok(), "{line}");
}

#[test]
fn sandbox_exec_is_hidden_and_runs_without_a_scope() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub("systemd-run", "#!/bin/sh\nexit 0\n");

    let help = harness.run(&["--help"]);
    assert!(!stdout(&help).contains("sandbox-exec"), "{}", stdout(&help));

    let output = harness.run(&["sandbox-exec", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(harness.captured("bwrap").is_some());
    assert!(harness.captured("systemd-run").is_none());
    assert!(!degraded_in_state(&harness, "demo"));
}

#[test]
fn a_bind_that_would_swallow_the_private_home_is_refused() {
    let harness = Harness::new();
    harness.create("demo", "none");
    let path = harness.instance_file("demo", "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let ancestor = harness.path("home");
    std::fs::write(
        &path,
        format!(
            "{text}\n[filesystem]\nread_write = [\"{}\"]\n",
            ancestor.display()
        ),
    )
    .unwrap();

    let validated = harness.run(&["validate", "demo"]);
    assert_eq!(code(&validated), 1, "{}", stdout(&validated));
    assert!(
        stdout(&validated).contains("is the private home of the instance"),
        "{}",
        stdout(&validated)
    );

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 1, "{}", stderr(&output));
    assert!(
        harness.captured("bwrap").is_none(),
        "the sandbox was built anyway"
    );

    let written = record(&harness, "demo").unwrap();
    assert!(
        written
            .detail
            .iter()
            .any(|line| line.contains(ancestor.to_str().unwrap())),
        "{:?}",
        written.detail
    );
}

#[test]
fn a_bind_that_would_swallow_the_runtime_directory_is_refused() {
    let harness = Harness::new();
    harness.create("demo", "none");
    let path = harness.instance_file("demo", "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!(
            "{text}\n[filesystem]\nread_only = [\"{}\"]\n",
            harness.path("run").display()
        ),
    )
    .unwrap();

    let validated = harness.run(&["validate", "demo"]);
    assert_eq!(code(&validated), 1, "{}", stdout(&validated));
    assert!(
        stdout(&validated).contains("the runtime directory the sandbox binds its sockets into"),
        "{}",
        stdout(&validated)
    );
}

#[test]
fn a_neighbour_of_a_registered_destination_is_still_accepted() {
    let Some(harness) = Harness::outside_tmp() else {
        return;
    };
    harness.create("demo", "none");

    let path = harness.instance_file("demo", "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let neighbours = [
        "/tmp/shared".to_owned(),
        "/usr/share/fonts".to_owned(),
        harness.path("home").join("Downloads").display().to_string(),
    ];
    let quoted: Vec<String> = neighbours
        .iter()
        .map(|entry| format!("\"{entry}\""))
        .collect();
    std::fs::write(
        &path,
        format!(
            "{text}\n[filesystem]\nread_write = [{}]\n",
            quoted.join(", ")
        ),
    )
    .unwrap();

    let validated = harness.run(&["validate", "demo"]);
    assert_eq!(
        code(&validated),
        0,
        "{}{}",
        stdout(&validated),
        stderr(&validated)
    );
}

#[test]
fn the_proxy_is_started_with_our_arguments() {
    let harness = Harness::new();
    harness.create("demo", "none");
    let path = harness.instance_file("demo", "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("{text}\n[portals]\ngrants = [\"file_chooser\"]\n"),
    )
    .unwrap();

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let captured = harness.captured("proxy").unwrap();
    assert!(captured[0].starts_with("--fd="), "{captured:?}");
    assert_eq!(
        captured[1],
        format!("unix:path={}", harness.bus("bus-real").display())
    );
    assert_eq!(
        captured[2],
        harness.path("run/wrappings/demo/bus").display().to_string()
    );
    assert_eq!(captured[3], "--filter");
    assert!(
        captured.iter().any(|argument| argument
            == "--call=org.freedesktop.portal.Desktop=org.freedesktop.portal.FileChooser.*@/org/freedesktop/portal/desktop"),
        "{captured:?}"
    );
    assert!(
        captured.iter().any(|argument| argument
            == "--broadcast=org.freedesktop.portal.Desktop=org.freedesktop.portal.Request.Response@/org/freedesktop/portal/desktop/request/*"),
        "{captured:?}"
    );
    assert!(!captured.iter().any(|argument| argument == "--log"));

    let state = std::fs::read_to_string(harness.instance_file("demo", "state.toml"));
    assert!(
        !state.is_ok_and(|text| text.contains("proxy_unavailable")),
        "the proxy was started and still reported unavailable"
    );

    let bwrap = harness.captured("bwrap").unwrap();
    let bus = bwrap
        .iter()
        .position(|argument| argument == "DBUS_SESSION_BUS_ADDRESS")
        .unwrap();
    assert_eq!(
        bwrap[bus + 1],
        format!("unix:path={}/bus", harness.path("run").display())
    );
    assert!(
        bwrap
            .iter()
            .any(|argument| argument == "/run/dbus/system_bus_socket")
    );
}

#[test]
fn an_absent_session_bus_degrades_and_still_launches() {
    let harness = Harness::new();
    harness.create("demo", "none");

    let output = harness
        .command(&["run", "demo", "-c", "true"])
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output()
        .unwrap();
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(
        harness.captured("bwrap").is_some(),
        "the sandbox did not start"
    );

    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::Degraded);
    assert!(
        written
            .detail
            .iter()
            .any(|line| line.contains("DBUS_SESSION_BUS_ADDRESS")),
        "{:?}",
        written.detail
    );
    let state = std::fs::read_to_string(harness.instance_file("demo", "state.toml")).unwrap();
    assert!(state.contains("proxy_unavailable"), "{state}");
}

#[test]
fn a_missing_proxy_degrades_and_still_launches() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.remove_stub("xdg-dbus-proxy");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let bwrap = harness.captured("bwrap").unwrap();
    assert!(
        !bwrap
            .iter()
            .any(|argument| argument == "DBUS_SESSION_BUS_ADDRESS")
    );
    let session = harness.path("run/wrappings/demo/bus").display().to_string();
    assert!(!bwrap.contains(&session), "{bwrap:?}");

    let written = record(&harness, "demo").unwrap();
    assert!(
        written
            .detail
            .iter()
            .any(|line| line.contains("xdg-dbus-proxy")),
        "{:?}",
        written.detail
    );
}

#[test]
fn a_proxy_that_dies_during_the_session_reaches_the_record() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "xdg-dbus-proxy",
        "#!/bin/sh\nexec 2>/dev/null\nfor a in \"$@\"; do case \"$a\" in --fd=*) fd=${a#--fd=} ;; esac; done\necho $$ > \"$CAPTURED/proxy-pid\"\nprintf x > /proc/self/fd/$fd\nexec sleep 30\n",
    );
    harness.stub(
        "bwrap",
        &sandbox_stub("touch \"$CAPTURED/running\"\nread parked\nexit 0\n"),
    );
    let complaints = harness.path("captured/stderr");

    let mut child = harness
        .command(&["run", "demo", "-c", "true"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&complaints).unwrap())
        .spawn()
        .unwrap();
    wait_for(
        || harness.path("captured/running").exists(),
        "the sandbox never started",
    );

    let pid = std::fs::read_to_string(harness.path("captured/proxy-pid")).unwrap();
    let killed = Command::new("kill").arg(pid.trim()).status().unwrap();
    assert!(killed.success(), "the proxy could not be killed");
    wait_for(
        || {
            std::fs::read_to_string(&complaints)
                .is_ok_and(|text| text.contains("exited while the sandbox was running"))
        },
        "nothing noticed the proxy dying",
    );

    drop(child.stdin.take());
    assert_eq!(child.wait().unwrap().code(), Some(0));

    let written = record(&harness, "demo").unwrap();
    assert_eq!(written.outcome, LaunchOutcome::Degraded);
    assert!(
        written.detail.iter().any(|line| line
            .contains("proxy_unavailable: the bus proxy exited while the sandbox was running")),
        "{:?}",
        written.detail
    );
    let state = std::fs::read_to_string(harness.instance_file("demo", "state.toml")).unwrap();
    assert!(
        state.contains("the bus proxy exited while the sandbox was running"),
        "{state}"
    );
    assert_eq!(state.matches("proxy_unavailable").count(), 1, "{state}");
}

#[test]
fn the_end_of_run_summary_and_the_unparsed_count_reach_the_user() {
    let harness = Harness::new();
    harness.create("demo", "none");
    std::fs::write(
        harness.path("captured/log-lines"),
        concat!(
            "C2: -> org.freedesktop.portal.Desktop call org.freedesktop.portal.Camera.AccessCamera at /org/freedesktop/portal/desktop\n",
            "*DENIED* (ping)\n",
            "a line from a proxy version we have never seen\n",
            "another line from a proxy version we have never seen\n",
        ),
    )
    .unwrap();
    harness.stub(
        "xdg-dbus-proxy",
        "#!/bin/sh\nexec 2>/dev/null\nfor a in \"$@\"; do case \"$a\" in --fd=*) fd=${a#--fd=} ;; esac; done\nprintf x > /proc/self/fd/$fd\ncat \"$CAPTURED/log-lines\"\nwhile printf . > /proc/self/fd/$fd; do sleep 0.05; done\n",
    );

    let output = harness.run(&["run", "--dbus-log", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let reported = stderr(&output);
    assert!(
        reported.contains("dbus: call org.freedesktop.portal.Camera.AccessCamera at /org/freedesktop/portal/desktop on org.freedesktop.portal.Desktop"),
        "{reported}"
    );
    assert!(
        reported.contains("dbus: instance demo asked for things it was not granted"),
        "{reported}"
    );
    assert!(
        reported.contains("dbus: 2 lines of proxy output were not understood"),
        "{reported}"
    );
}

fn grant(harness: &Harness, name: &str, extra: &str) {
    let path = harness.instance_file(name, "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}\n[portals]\n{extra}")).unwrap();
}

fn by_app(harness: &Harness) -> PathBuf {
    let path = harness.path("run/doc/by-app/com.mudlej.wrappings.demo");
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn the_picker_instance_gets_the_document_bind_and_the_marker() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(
        &harness,
        "demo",
        "grants = [\"file_chooser\"]\napp_marker = true\n",
    );
    let source = by_app(&harness);

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let activation = harness.captured("dbus-send").unwrap();
    assert!(
        activation
            .iter()
            .any(|word| word == "--dest=org.freedesktop.portal.Documents"),
        "{activation:?}"
    );
    assert!(
        activation.iter().any(|word| word.starts_with("--bus=")),
        "{activation:?}"
    );

    let bwrap = harness.captured("bwrap").unwrap();
    let bind = index_of(&bwrap, source.to_str().unwrap());
    assert_eq!(bwrap[bind - 1], "--bind");
    assert_eq!(
        bwrap[bind + 1],
        harness.path("run/doc").display().to_string(),
        "the destination is the mountpoint, not the by-app path"
    );
    let marker = index_of(&bwrap, "/.flatpak-info");
    assert_eq!(bwrap[marker - 4], "--perms");
    assert_eq!(bwrap[marker - 3], "0600");
    assert_eq!(bwrap[marker - 2], "--file");

    let wrapper = harness.captured("wrapper").unwrap();
    let placed = index_of(&wrapper, "/.flatpak-info");
    assert_eq!(wrapper[placed - 2], "--file");
    assert_eq!(wrapper[placed - 4], "--perms");
    assert!(wrapper.iter().any(|word| word == "--json-status-fd"));
    assert!(wrapper.iter().any(|word| word == "--die-with-parent"));
    assert!(!portal_degraded(&harness, "demo"));
}

#[test]
fn no_document_bind_without_the_file_chooser_grant() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(&harness, "demo", "grants = [\"open_uri\"]\n");
    by_app(&harness);

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(
        harness.captured("dbus-send").is_none(),
        "the document portal was activated for an instance without the picker"
    );
    let bwrap = harness.captured("bwrap").unwrap();
    assert!(
        !bwrap
            .iter()
            .any(|word| word.contains("doc/by-app") || word.ends_with("/run/doc")),
        "{bwrap:?}"
    );
}

#[test]
fn the_app_marker_is_emitted_only_when_configured() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(&harness, "demo", "grants = [\"file_chooser\"]\n");
    by_app(&harness);

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let bwrap = harness.captured("bwrap").unwrap();
    assert!(
        !bwrap.iter().any(|word| word == "/.flatpak-info"),
        "the application marker was placed without portals.app_marker"
    );
    let wrapper = harness.captured("wrapper").unwrap();
    assert!(
        wrapper.iter().any(|word| word == "/.flatpak-info"),
        "the proxy lost its marker, which is not optional"
    );
}

#[test]
fn a_flatpak_key_in_our_entry_is_reported() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(&harness, "demo", "grants = [\"file_chooser\"]\n");
    by_app(&harness);
    let applications = harness.path("data/applications");
    std::fs::create_dir_all(&applications).unwrap();
    let entry = applications.join("com.mudlej.wrappings.demo.desktop");
    std::fs::write(
        &entry,
        "[Desktop Entry]\nName=Demo\nExec=demo\nX-Flatpak=org.example.Demo\n",
    )
    .unwrap();

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let written = record(&harness, "demo").unwrap();
    let reported = written
        .detail
        .iter()
        .find(|line| line.contains("X-Flatpak"))
        .unwrap_or_else(|| panic!("{:?}", written.detail));
    assert!(reported.starts_with("portal_unavailable: "), "{reported}");
    assert!(reported.contains(entry.to_str().unwrap()), "{reported}");
    assert!(reported.contains("/run/flatpak/doc"), "{reported}");
    assert!(
        harness.captured("bwrap").is_some(),
        "the launch was refused instead of degraded"
    );
}

#[test]
fn an_entry_without_the_key_is_silent() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(&harness, "demo", "grants = [\"file_chooser\"]\n");
    by_app(&harness);
    let applications = harness.path("data/applications");
    std::fs::create_dir_all(&applications).unwrap();
    std::fs::write(
        applications.join("com.mudlej.wrappings.demo.desktop"),
        "[Desktop Entry]\nName=Demo\nExec=demo\nX-Flatpak-RenamedFrom=org.example.Old;\n",
    )
    .unwrap();

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(
        !stderr(&output).contains("X-Flatpak"),
        "{}",
        stderr(&output)
    );
    assert!(!portal_degraded(&harness, "demo"));
}

#[test]
fn an_absent_document_portal_degrades_and_still_launches() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(&harness, "demo", "grants = [\"file_chooser\"]\n");
    by_app(&harness);
    harness.stub(
        "dbus-send",
        "#!/bin/sh\necho 'Error org.freedesktop.DBus.Error.ServiceUnknown: The name org.freedesktop.portal.Documents was not provided by any .service files' >&2\nexit 1\n",
    );

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(
        harness.captured("bwrap").is_some(),
        "the launch was refused instead of degraded"
    );
    let written = record(&harness, "demo").unwrap();
    let reported = written
        .detail
        .iter()
        .find(|line| line.starts_with("portal_unavailable: "))
        .unwrap_or_else(|| panic!("{:?}", written.detail));
    assert!(reported.contains("ServiceUnknown"), "{reported}");
    assert!(
        reported.contains("the file picker will return paths the sandbox cannot open"),
        "{reported}"
    );
    let bwrap = harness.captured("bwrap").unwrap();
    assert!(!bwrap.iter().any(|word| word.contains("doc/by-app")));
}

#[test]
fn an_unmounted_document_directory_degrades_and_still_launches() {
    let harness = Harness::new();
    harness.create("demo", "none");
    grant(&harness, "demo", "grants = [\"file_chooser\"]\n");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let written = record(&harness, "demo").unwrap();
    let reported = written
        .detail
        .iter()
        .find(|line| line.starts_with("portal_unavailable: "))
        .unwrap_or_else(|| panic!("{:?}", written.detail));
    assert!(
        reported.contains("by-app/com.mudlej.wrappings.demo"),
        "{reported}"
    );
    assert!(reported.contains("absent"), "{reported}");
}

#[test]
fn the_bwrapinfo_file_names_the_proxy_and_is_removed_afterwards() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "bwrap",
        &sandbox_stub("touch \"$CAPTURED/running\"\nread parked\nexit 0\n"),
    );

    let mut child = harness
        .command(&["run", "demo", "-c", "true"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(
        || harness.path("captured/running").exists(),
        "the sandbox never started",
    );

    let written = harness.path("run/.flatpak/wrappings-demo/bwrapinfo.json");
    let text = std::fs::read_to_string(&written).unwrap();
    let pid: u32 = text
        .trim()
        .trim_start_matches("{\"child-pid\": ")
        .trim_end_matches('}')
        .parse()
        .unwrap();
    assert!(
        Path::new(&format!("/proc/{pid}")).exists(),
        "the file names a process that is not alive"
    );
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap();
    assert!(
        comm.trim() == "sleep" || comm.trim().contains("proxy"),
        "the published pid is not the proxy, it is {comm}"
    );

    drop(child.stdin.take());
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert!(!written.exists(), "the bwrapinfo file outlived the launch");
    assert!(!written.parent().unwrap().exists());
}

#[test]
fn a_proxy_that_fails_readiness_leaves_no_file_naming_a_dead_process() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub("xdg-dbus-proxy", "#!/bin/sh\nexit 0\n");

    let output = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let written = record(&harness, "demo").unwrap();
    assert!(
        written
            .detail
            .iter()
            .any(|line| line.contains("exited before it was ready")),
        "{:?}",
        written.detail
    );

    let published = harness.path("run/.flatpak/wrappings-demo/bwrapinfo.json");
    assert!(
        !published.exists(),
        "a launch that never got a proxy left {} behind naming a dead process",
        published.display()
    );
    assert!(!published.parent().unwrap().exists());
}

#[test]
fn a_killed_supervisor_leaves_a_file_the_next_launch_replaces() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "bwrap",
        &sandbox_stub("touch \"$CAPTURED/running\"\nread parked\nexit 0\n"),
    );
    let published = harness.path("run/.flatpak/wrappings-demo/bwrapinfo.json");

    let mut child = harness
        .command(&["run", "demo", "-c", "true"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(
        || harness.path("captured/running").exists(),
        "the sandbox never started",
    );
    assert!(published.exists());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        published.exists(),
        "nothing can remove the file when the supervisor is killed outright, and section 6 says so"
    );

    drop(child.stdin.take());
    std::fs::remove_file(harness.path("captured/running")).unwrap();
    harness.stub(
        "bwrap",
        &sandbox_stub("printf '%s\\n' \"$@\" > \"$CAPTURED/bwrap\"\nexit 0\n"),
    );
    let after = harness.run(&["run", "demo", "-c", "true"]);
    assert_eq!(code(&after), 0, "{}", stderr(&after));
    assert!(
        !published.exists(),
        "the next launch of the same instance did not clear the stale file"
    );
}

#[test]
fn the_dbus_log_flag_reaches_the_proxy_and_the_second_stage() {
    let harness = Harness::new();
    harness.create("demo", "none");
    harness.stub(
        "systemd-run",
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$CAPTURED/systemd-run\"\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
    );

    let output = harness.run(&["run", "--dbus-log", "demo", "-c", "true"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));

    let scoped = harness.captured("systemd-run").unwrap();
    assert!(
        scoped
            .iter()
            .any(|argument| argument == "--dbus-log=parsed"),
        "{scoped:?}"
    );

    let captured = harness.captured("proxy").unwrap();
    assert_eq!(captured.iter().filter(|word| *word == "--log").count(), 2);
}
