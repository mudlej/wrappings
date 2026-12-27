#![allow(clippy::unwrap_used)]
#![allow(dead_code)]
#![allow(clippy::expect_used)]

#[path = "../src/protocol.rs"]
mod protocol;

use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use protocol::HEADER;

struct Sandbox {
    directory: tempfile::TempDir,
    socket: PathBuf,
    bwrap: Child,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::write(self.directory.path().join("stop"), "");
        let _ = self.bwrap.kill();
        let _ = self.bwrap.wait();
    }
}

fn bwrap() -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .map(|directory| Path::new(directory).join("bwrap"))
        .find(|candidate| candidate.is_file())
}

fn fresh_procfs(bwrap: &Path) -> bool {
    Command::new(bwrap)
        .args([
            "--unshare-user",
            "--unshare-pid",
            "--ro-bind",
            "/usr",
            "/usr",
            "--proc",
            "/proc",
            "/usr/bin/true",
        ])
        .output()
        .map(|outcome| outcome.status.success())
        .unwrap_or(false)
}

fn start(script: &str) -> Option<Sandbox> {
    let Some(bwrap) = bwrap() else {
        println!("bwrap is not on PATH, this sandbox test is skipped");
        return None;
    };
    let directory = tempfile::tempdir().unwrap();
    let script = script.replace("{dir}", &directory.path().display().to_string());
    let script = script.as_str();
    let socket = directory.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    rustix::io::fcntl_setfd(listener.as_fd(), rustix::io::FdFlags::empty()).unwrap();
    let number = listener.as_raw_fd();
    let agent = env!("CARGO_BIN_EXE_wrappings-agent");

    let mut command = Command::new(&bwrap);
    command.args([
        "--unshare-user",
        "--unshare-pid",
        "--as-pid-1",
        "--die-with-parent",
        "--ro-bind",
        "/usr",
        "/usr",
        "--symlink",
        "usr/bin",
        "/bin",
        "--symlink",
        "usr/lib",
        "/lib",
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--symlink",
        "usr/sbin",
        "/sbin",
        "--ro-bind",
        "/etc",
        "/etc",
    ]);
    if fresh_procfs(&bwrap) {
        command.args(["--proc", "/proc"]);
    } else {
        command.args(["--bind", "/proc", "/proc"]);
    }
    command.args(["--dev", "/dev"]);
    command.args(["--ro-bind", agent, agent]);
    command.args([
        "--bind",
        &directory.path().display().to_string(),
        &directory.path().display().to_string(),
    ]);
    command.args([
        "--",
        agent,
        "--socket-fd",
        &number.to_string(),
        "--prefix",
        "1",
    ]);
    command.args(["--", "/bin/sh", "-c", script]);
    let held = std::fs::File::create(directory.path().join("agent.log")).unwrap();
    let bwrap = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(held)
        .spawn()
        .unwrap();
    drop(listener);

    Some(Sandbox {
        directory,
        socket,
        bwrap,
    })
}

impl Sandbox {
    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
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

    fn handoff(&self, arguments: &[&str]) -> Option<(u8, String)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match UnixStream::connect(&self.socket) {
                Ok(stream) => break stream,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let frame = protocol::request(
            &arguments
                .iter()
                .map(|argument| argument.as_bytes().to_vec())
                .collect::<Vec<Vec<u8>>>(),
        );
        stream.write_all(&frame).ok()?;
        let mut reply = Vec::new();
        let mut chunk = [0u8; 256];
        while reply.len() <= HEADER {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => reply.extend_from_slice(&chunk[..read]),
            }
        }
        if reply.len() <= HEADER {
            return None;
        }
        Some((
            reply[HEADER],
            String::from_utf8_lossy(&reply[HEADER + 1..]).into_owned(),
        ))
    }

    fn finished(&mut self, within: Duration) -> Option<i32> {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            match self.bwrap.try_wait() {
                Ok(Some(status)) => return Some(status.code().unwrap_or(-1)),
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => return None,
            }
        }
        None
    }

    fn zombies(&self) -> usize {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| {
                let stat = entry.path().join("stat");
                std::fs::read_to_string(stat).is_ok_and(|text| {
                    text.rsplit(')')
                        .next()
                        .is_some_and(|tail| tail.trim_start().starts_with('Z'))
                        && text.contains("orphan-of-wrappings-agent")
                })
            })
            .count()
    }
}

#[test]
fn the_agent_is_pid_one() {
    let Some(mut sandbox) =
        start("echo $PPID > {dir}/parent; while [ ! -e {dir}/stop ]; do sleep 0.05; done")
    else {
        return;
    };
    assert!(
        sandbox.wait_for("parent", Duration::from_secs(5)),
        "the first child never reported its parent"
    );
    let parent = std::fs::read_to_string(sandbox.path("parent")).unwrap();
    assert_eq!(
        parent.trim(),
        "1",
        "the agent is not pid 1 inside the sandbox, the first child reports parent {parent}"
    );
    std::fs::write(sandbox.path("stop"), "").unwrap();
    assert_eq!(sandbox.finished(Duration::from_secs(5)), Some(0));
}

#[test]
fn it_exits_when_the_sandbox_empties() {
    let Some(mut sandbox) = start("true") else {
        return;
    };
    assert_eq!(
        sandbox.finished(Duration::from_secs(3)),
        Some(0),
        "the agent did not exit when its only child did"
    );
}

#[test]
fn it_returns_the_first_child_status() {
    let Some(mut sandbox) = start("exit 7") else {
        return;
    };
    assert_eq!(sandbox.finished(Duration::from_secs(3)), Some(7));
}

#[test]
fn it_does_not_exit_when_a_child_is_still_running() {
    let script = "(sleep 2 &) ; exit 0";
    let Some(mut sandbox) = start(script) else {
        return;
    };
    assert_eq!(
        sandbox.finished(Duration::from_millis(1200)),
        None,
        "the agent exited while an orphaned child was still running, which would kill the sandbox"
    );
    assert_eq!(
        sandbox.finished(Duration::from_secs(4)),
        Some(0),
        "the agent did not exit once the last child had gone"
    );
}

#[test]
fn it_stays_while_a_handoff_child_lives() {
    let Some(mut sandbox) = start("while [ ! -e {dir}/go ]; do sleep 0.05; done") else {
        return;
    };
    let done = sandbox.path("handoff-done");
    let answer = sandbox.handoff(&["-c", &format!("sleep 2; touch {}", done.display())]);
    assert!(matches!(answer, Some((0, _))), "{answer:?}");

    std::fs::write(sandbox.path("go"), "").unwrap();
    assert_eq!(
        sandbox.finished(Duration::from_millis(1000)),
        None,
        "the agent exited on the first child while a handoff child was still running"
    );
    assert!(
        sandbox.wait_for("handoff-done", Duration::from_secs(5)),
        "the handoff child did not finish"
    );
    assert_eq!(
        sandbox.finished(Duration::from_secs(3)),
        Some(0),
        "the agent did not exit once the handoff child had gone"
    );
}

#[test]
fn it_reaps_an_orphaned_grandchild() {
    let Some(mut sandbox) = start(
        "/bin/sh -c 'exec -a orphan-of-wrappings-agent sleep 1' & sleep 0.2; while [ ! -e {dir}/go ]; do sleep 0.05; done",
    ) else {
        return;
    };
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        sandbox.zombies(),
        0,
        "an orphaned grandchild was left as a zombie"
    );
    let _ = sandbox.bwrap.kill();
}

#[test]
fn a_handoff_reaches_the_application_inside_the_sandbox() {
    let Some(mut sandbox) = start("while [ ! -e {dir}/go ]; do sleep 0.05; done") else {
        return;
    };
    let mark = sandbox.path("inside");
    let answer = sandbox.handoff(&["-c", &format!("echo $$ > {}", mark.display())]);
    let (outcome, text) = answer.expect("no reply from the agent inside the sandbox");
    assert_eq!(outcome, protocol::ACCEPTED, "{text}");
    assert!(
        sandbox.wait_for("inside", Duration::from_secs(3)),
        "the handoff never ran inside the sandbox"
    );
    let reported = std::fs::read_to_string(&mark).unwrap();
    let pid: i32 = reported.trim().parse().unwrap();
    assert!(
        pid > 1 && pid < 1000,
        "the handoff ran outside the pid namespace, it reported {pid}"
    );
    let _ = sandbox.bwrap.kill();
}
