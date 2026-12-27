#![allow(clippy::unwrap_used)]
#![allow(dead_code)]
#![allow(clippy::expect_used)]

#[path = "../../wrappings-agent/src/protocol.rs"]
mod agent;

mod tools;

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use wrappings_core::handoff;
use wrappings_core::state::{LaunchOutcome, parse_record};

const BARE: &str = "schema_version = 1
windowing = \"wayland\"

[launch]
executable = \"/bin/sh\"
";

const PARKED: &str = "read parked; exit 0";

const BWRAP: &str = r#"#!/bin/sh
echo one >> "$CAPTURED/sandboxes"
while [ "$1" != "--" ]; do shift; done
shift
for a in "$@"; do
  shift
  case $a in /run/wrappings/agent) a=$AGENT ;; esac
  set -- "$@" "$a"
done
exec "$@"
"#;

struct Instance {
    root: tempfile::TempDir,
    running: Option<Child>,
    parked: Option<std::process::ChildStdin>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        drop(self.parked.take());
        if let Some(mut child) = self.running.take() {
            let _ = child.wait();
        }
    }
}

impl Instance {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for directory in ["config", "data", "run", "bin", "captured", "home"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        let instance = Self {
            root,
            running: None,
            parked: None,
        };
        instance.stub("bwrap", BWRAP);
        instance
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

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    fn create(&self) {
        let created = self.run(&["create", "demo", "--executable", "/bin/sh"]);
        assert!(created.status.success(), "{}", stderr(&created));
        let path = self.instance_file("instance.toml");
        let text = BARE.to_owned();
        std::fs::write(
            &path,
            text.replace("windowing = \"wayland\"", "windowing = \"none\""),
        )
        .unwrap();
    }

    fn instance_file(&self, file: &str) -> PathBuf {
        self.path("data")
            .join("wrappings/instances/demo")
            .join(file)
    }

    fn socket(&self) -> PathBuf {
        self.path("run/wrappings/demo/agent.sock")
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
            if self.sandboxes() == 1 && UnixStream::connect(self.socket()).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "the first launch never reached its agent, {}",
            std::fs::read_to_string(self.path("captured/stderr")).unwrap_or_default()
        );
    }

    fn sandboxes(&self) -> usize {
        std::fs::read_to_string(self.path("captured/sandboxes"))
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    fn record(&self) -> Option<wrappings_core::state::LaunchRecord> {
        let text = std::fs::read_to_string(self.instance_file("last-launch.toml")).ok()?;
        parse_record(Path::new("last-launch.toml"), &text)
    }

    fn wait_for(&self, name: &str, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if self.path(name).exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn agent_is_built() -> bool {
    let built = Path::new(env!("CARGO_BIN_EXE_wrappings"))
        .parent()
        .map(|directory| directory.join("wrappings-agent"));
    if built.is_some_and(|path| path.is_file()) {
        return true;
    }
    println!("wrappings-agent is not built beside wrappings, this handoff test is skipped");
    false
}

#[test]
fn a_second_launch_hands_off() {
    if !agent_is_built() {
        return;
    }
    let mut instance = Instance::new();
    instance.create();
    instance.start();
    assert_eq!(instance.sandboxes(), 1);

    let mark = instance.path("captured/handed");
    let second = instance.run(&["run", "demo", "-c", &format!("touch {}", mark.display())]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert!(
        instance.wait_for("captured/handed", Duration::from_secs(3)),
        "the arguments never arrived inside the running instance"
    );
    assert_eq!(
        instance.sandboxes(),
        1,
        "a second sandbox was created for a running instance"
    );
    assert!(
        String::from_utf8_lossy(&second.stdout).is_empty(),
        "an accepted handoff printed something"
    );
}

#[test]
fn a_second_launch_does_not_touch_the_private_home() {
    if !agent_is_built() {
        return;
    }
    let mut instance = Instance::new();
    instance.create();
    instance.start();
    let state = instance.instance_file("state.toml");
    let before = std::fs::read_to_string(&state).unwrap_or_default();

    let record =
        std::fs::read_to_string(instance.instance_file("last-launch.toml")).unwrap_or_default();
    let home = instance.instance_file("home");
    let files = std::fs::read_dir(&home).map(Iterator::count).unwrap_or(0);

    let second = instance.run(&["run", "demo", "-c", "true"]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert_eq!(
        std::fs::read_to_string(&state).unwrap_or_default(),
        before,
        "the handing off launch rewrote the instance state"
    );
    assert_eq!(
        std::fs::read_to_string(instance.instance_file("last-launch.toml")).unwrap_or_default(),
        record,
        "the handing off launch rewrote the launch record"
    );
    assert_eq!(
        std::fs::read_dir(&home).map(Iterator::count).unwrap_or(0),
        files,
        "the handing off launch wrote into the private home"
    );
}

#[test]
fn a_folder_the_caller_left_open_stays_outside() {
    if !agent_is_built() {
        return;
    }
    let instance = Instance::new();
    instance.create();
    let outside = std::fs::File::open("/").unwrap();
    rustix::io::fcntl_setfd(&outside, rustix::io::FdFlags::empty()).unwrap();
    let output = instance.run(&[
        "run",
        "demo",
        "-c",
        "echo open; for held in /proc/self/fd/*; do echo ${held##*/}; done",
    ]);
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let open: Vec<&str> = text.lines().collect();
    assert_eq!(open[..4], ["open", "0", "1", "2"], "{}", stderr(&output));
    assert_eq!(
        open.len(),
        5,
        "something besides the listing is open, {open:?}"
    );
}

#[test]
fn an_exited_instance_launches_normally() {
    let instance = Instance::new();
    instance.create();
    let socket = instance.socket();
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let stale = UnixListener::bind(&socket).unwrap();
    drop(stale);
    assert!(socket.exists(), "the stale socket was not left behind");

    let launched = instance.run(&["run", "demo", "-c", "true"]);
    assert!(launched.status.success(), "{}", stderr(&launched));
    assert_eq!(
        instance.sandboxes(),
        1,
        "a stale socket stopped a launch that should have started"
    );
}

struct Peer {
    listener: UnixListener,
    _lock: std::fs::File,
}

impl Peer {
    fn answer_with(&self, frame: Vec<u8>) -> std::thread::JoinHandle<()> {
        let listener = self.listener.try_clone().unwrap();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut chunk = [0u8; 512];
            let _ = stream.read(&mut chunk);
            let _ = stream.write_all(&frame);
        })
    }
}

fn hold_the_instance(instance: &Instance) -> Peer {
    let runtime = instance.path("run/wrappings");
    std::fs::create_dir_all(runtime.join("demo")).unwrap();
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(runtime.join("demo.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let socket = instance.socket();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    Peer {
        listener,
        _lock: lock,
    }
}

#[test]
fn an_unanswering_agent_refuses() {
    let instance = Instance::new();
    instance.create();
    let peer = hold_the_instance(&instance);

    let refused = instance.run(&["run", "demo", "-c", "true"]);
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("answered nothing within 3 seconds"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(
        instance.sandboxes(),
        0,
        "a second sandbox was started while the first was still holding the lock"
    );
    drop(peer);
}

#[test]
fn a_version_mismatch_refuses_and_says_so() {
    let instance = Instance::new();
    instance.create();
    let peer = hold_the_instance(&instance);
    let answering = peer.answer_with(agent::result(
        agent::REJECTED,
        &agent::Refusal::Version(9).to_string(),
    ));

    let refused = instance.run(&["run", "demo", "-c", "true"]);
    let _ = answering.join();
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("restart the instance"),
        "{}",
        stderr(&refused)
    );
    assert!(
        stderr(&refused).contains("version 9"),
        "the agent's own message was not printed, {}",
        stderr(&refused)
    );
    assert_eq!(instance.sandboxes(), 0, "a rejection started a sandbox");
    drop(peer);
}

#[test]
fn the_refusal_is_recorded() {
    let instance = Instance::new();
    instance.create();
    let peer = hold_the_instance(&instance);

    let refused = instance.run(&["run", "demo", "-c", "true"]);
    assert_eq!(refused.status.code(), Some(1));
    let written = instance.record().expect("no refusal record was written");
    assert_eq!(written.outcome, LaunchOutcome::Refused);
    assert!(
        written.detail[0].contains("did not take the arguments"),
        "{:?}",
        written.detail
    );
    assert!(
        written.detail[1].contains("close demo"),
        "{:?}",
        written.detail
    );
    drop(peer);
}

#[test]
fn the_protocol_copies_agree() {
    let cases: Vec<Vec<String>> = vec![
        vec![],
        vec!["https://example.invalid".to_owned()],
        vec!["--new-window".to_owned(), "a space".to_owned()],
        vec!["\u{1f600} not ascii".to_owned(), "tab\there".to_owned()],
    ];
    for arguments in cases {
        let owned: Vec<std::ffi::OsString> =
            arguments.iter().map(std::ffi::OsString::from).collect();
        let frame = handoff::request(&owned);
        let mut header = [0u8; 12];
        header.copy_from_slice(&frame[..12]);
        let parsed = agent::header(&header).expect("the agent refused a frame the client built");
        assert_eq!(parsed.length as usize, frame.len() - 12);
        let read = agent::arguments(&frame[12..]).expect("the agent refused a payload");
        let text: Vec<String> = read
            .iter()
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect();
        assert_eq!(text, arguments);
    }
    assert_eq!(handoff::MAGIC, agent::MAGIC);
    assert_eq!(handoff::VERSION, agent::VERSION);
    assert_eq!(handoff::HEADER, agent::HEADER);
    assert_eq!(handoff::MAX_PAYLOAD, agent::MAX_PAYLOAD);
    assert_eq!(handoff::KIND_RUN, agent::KIND_RUN);
    assert_eq!(handoff::KIND_RESULT, agent::KIND_RESULT);
    assert_eq!(handoff::ACCEPTED, agent::ACCEPTED);
}

#[test]
fn the_own_remedy_line_is_valid_toml() {
    let finding = wrappings_core::dbuslog::Finding::WantsToOwn {
        name: "org.mozilla.firefox".to_owned(),
    };
    let lines = finding.lines();
    let line = lines
        .iter()
        .find(|line| line.starts_with("own = "))
        .unwrap_or_else(|| panic!("no pasteable line in {lines:?}"));
    let parsed: toml::Table = line.parse().unwrap_or_else(|error| {
        panic!("the line we told the user to paste does not parse, {error}, {line}")
    });
    let names: Vec<&str> = parsed["own"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    assert_eq!(names, ["org.mozilla.firefox"]);
}
