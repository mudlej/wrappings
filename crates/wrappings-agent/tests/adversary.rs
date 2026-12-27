#![allow(clippy::unwrap_used)]
#![allow(dead_code)]
#![allow(clippy::expect_used)]

#[path = "../src/protocol.rs"]
mod protocol;

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use protocol::HEADER;

struct Agent {
    directory: tempfile::TempDir,
    socket: PathBuf,
    process: Child,
    parked: Option<std::process::ChildStdin>,
    marks: std::cell::Cell<u32>,
}

impl Drop for Agent {
    fn drop(&mut self) {
        drop(self.parked.take());
        let _ = self.process.wait();
    }
}

fn start() -> Agent {
    started(&[])
}

fn started(before: &[&str]) -> Agent {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    rustix::io::fcntl_setfd(listener.as_fd(), rustix::io::FdFlags::empty()).unwrap();
    let number = std::os::fd::AsRawFd::as_raw_fd(&listener);
    let live = "read parked; exit 0";
    let agent = env!("CARGO_BIN_EXE_wrappings-agent");
    let mut command = if before.is_empty() {
        let mut command = Command::new(agent);
        command.args(["--socket-fd", &number.to_string(), "--prefix", "1"]);
        command.args(["--", "/bin/sh", "-c", live]);
        command
    } else {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!(
            "{} exec {agent} --socket-fd {number} --prefix 1 -- /bin/sh -c '{live}'",
            before.join(" ")
        ));
        command
    };
    let log = std::fs::File::create(directory.path().join("agent.log")).unwrap();
    let mut process = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    drop(listener);

    let agent = Agent {
        directory,
        socket,
        parked: process.stdin.take(),
        process,
        marks: std::cell::Cell::new(0),
    };
    agent.wait_until_serving();
    agent
}

impl Agent {
    fn connect(&self) -> UnixStream {
        let stream = UnixStream::connect(&self.socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        stream
    }

    fn reply_of(&self, stream: &mut UnixStream) -> Option<(u8, String)> {
        let mut frame = Vec::new();
        let mut chunk = [0u8; 512];
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => frame.extend_from_slice(&chunk[..read]),
                Err(_) => break,
            }
            if frame.len() > HEADER {
                break;
            }
        }
        if frame.len() <= HEADER {
            return None;
        }
        Some((
            frame[HEADER],
            String::from_utf8_lossy(&frame[HEADER + 1..]).into_owned(),
        ))
    }

    fn handoff(&self, arguments: &[&str]) -> Option<(u8, String)> {
        let mut stream = self.connect();
        let frame = protocol::request(
            &arguments
                .iter()
                .map(|argument| argument.as_bytes().to_vec())
                .collect::<Vec<Vec<u8>>>(),
        );
        stream.write_all(&frame).ok()?;
        self.reply_of(&mut stream)
    }

    fn wait_until_serving(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if UnixStream::connect(&self.socket).is_ok() && self.serves() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the agent never started serving");
    }

    fn serves(&self) -> bool {
        let index = self.marks.get() + 1;
        self.marks.set(index);
        let mark = self.directory.path().join(format!("mark{index}"));
        let Some((outcome, text)) = self.handoff(&["-c", &format!("touch {}", mark.display())])
        else {
            return false;
        };
        if outcome != protocol::ACCEPTED {
            return false;
        }
        assert!(text.starts_with("started "), "{text}");
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if mark.is_file() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn still_serving(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.serves() {
            assert!(
                Instant::now() < deadline,
                "the agent stopped serving after the attack"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn alive(&self) -> bool {
        std::path::Path::new(&format!("/proc/{}", self.process.id())).is_dir()
    }

    fn cpu_ticks(&self) -> u64 {
        let text = std::fs::read_to_string(format!("/proc/{}/stat", self.process.id()))
            .unwrap_or_default();
        let Some(tail) = text.rsplit(')').next() else {
            return 0;
        };
        let fields: Vec<&str> = tail.split_whitespace().collect();
        let user: u64 = fields
            .get(11)
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let system: u64 = fields
            .get(12)
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        user + system
    }

    fn children(&self) -> usize {
        let text = std::fs::read_to_string(format!(
            "/proc/{}/task/{}/children",
            self.process.id(),
            self.process.id()
        ))
        .unwrap_or_default();
        text.split_whitespace().count()
    }

    fn descriptors(&self) -> usize {
        std::fs::read_dir(format!("/proc/{}/fd", self.process.id()))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }
}

#[test]
fn a_silent_peer_does_not_wedge_the_agent() {
    let agent = start();
    let held = agent.connect();
    agent.still_serving();
    drop(held);
}

#[test]
fn a_truncated_header_does_not_wedge_the_agent() {
    let agent = start();
    let mut held = agent.connect();
    held.write_all(b"wrap\x01\x00").unwrap();
    agent.still_serving();
    drop(held);
}

#[test]
fn a_length_of_four_gigabytes_is_refused_without_allocating() {
    let agent = start();
    let mut frame = protocol::request(&[b"x".to_vec()]);
    frame[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut stream = agent.connect();
    stream.write_all(&frame[..HEADER]).unwrap();
    let (outcome, text) = agent.reply_of(&mut stream).unwrap();
    assert_eq!(outcome, protocol::REJECTED);
    assert!(text.contains("limit is 65536"), "{text}");
    agent.still_serving();
}

#[test]
fn one_byte_over_the_limit_is_refused() {
    let agent = start();
    let mut frame = protocol::request(&[b"x".to_vec()]);
    frame[8..12].copy_from_slice(&(protocol::MAX_PAYLOAD + 1).to_le_bytes());
    let mut stream = agent.connect();
    stream.write_all(&frame[..HEADER]).unwrap();
    let (outcome, _) = agent.reply_of(&mut stream).unwrap();
    assert_eq!(outcome, protocol::REJECTED);
    agent.still_serving();
}

#[test]
fn sixty_four_kilobytes_of_noise_is_survived() {
    let agent = start();
    let mut noise = Vec::with_capacity(65536);
    let mut seed = 0x243f_6a88_85a3_08d3u64;
    while noise.len() < 65536 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        noise.extend_from_slice(&seed.to_le_bytes());
    }
    let mut stream = agent.connect();
    let _ = stream.write_all(&noise);
    let _ = agent.reply_of(&mut stream);
    drop(stream);
    agent.still_serving();
}

#[test]
fn a_peer_that_disappears_after_the_header_runs_nothing() {
    let agent = start();
    let mark = agent.directory.path().join("never");
    let frame = protocol::request(&[
        b"-c".to_vec(),
        format!("touch {}", mark.display()).into_bytes(),
    ]);
    let mut stream = agent.connect();
    stream.write_all(&frame[..HEADER]).unwrap();
    drop(stream);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!mark.exists(), "a headerless request was executed");
    agent.still_serving();
}

#[test]
fn half_a_payload_is_never_executed() {
    let agent = start();
    let mark = agent.directory.path().join("half");
    let frame = protocol::request(&[
        b"-c".to_vec(),
        format!("touch {}", mark.display()).into_bytes(),
    ]);
    let mut stream = agent.connect();
    stream.write_all(&frame[..frame.len() - 4]).unwrap();
    drop(stream);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!mark.exists(), "half a payload was executed");
    agent.still_serving();
}

#[test]
fn a_payload_that_does_not_end_in_nul_is_refused() {
    let agent = start();
    let mut frame = protocol::request(&[b"-c".to_vec(), b"touch /tmp/never".to_vec()]);
    let last = frame.len() - 1;
    frame[last] = b'x';
    let mut stream = agent.connect();
    stream.write_all(&frame).unwrap();
    let (outcome, text) = agent.reply_of(&mut stream).unwrap();
    assert_eq!(outcome, protocol::REJECTED);
    assert!(text.contains("not terminated"), "{text}");
    agent.still_serving();
}

#[test]
fn a_payload_of_nothing_but_nuls_is_refused() {
    let agent = start();
    let mut frame = Vec::new();
    frame.extend_from_slice(&protocol::MAGIC);
    frame.extend_from_slice(&protocol::VERSION.to_le_bytes());
    frame.extend_from_slice(&protocol::KIND_RUN.to_le_bytes());
    frame.extend_from_slice(&100u32.to_le_bytes());
    frame.extend_from_slice(&[0u8; 100]);
    let mut stream = agent.connect();
    stream.write_all(&frame).unwrap();
    let (outcome, text) = agent.reply_of(&mut stream).unwrap();
    assert_eq!(outcome, protocol::REJECTED);
    assert!(text.contains("empty argument"), "{text}");
    agent.still_serving();
}

#[test]
fn a_ninth_connection_is_answered_rather_than_hung() {
    let agent = start();
    let mut held = Vec::new();
    for _ in 0..8 {
        held.push(agent.connect());
    }
    std::thread::sleep(Duration::from_millis(300));
    let mut ninth = agent.connect();
    let (outcome, text) = agent.reply_of(&mut ninth).unwrap();
    assert_eq!(outcome, protocol::REJECTED);
    assert!(text.contains("too many connections"), "{text}");
    drop(held);
    agent.still_serving();
}

#[test]
fn a_dribbling_peer_is_dropped_at_the_deadline_from_accept() {
    let agent = start();
    let mut stream = agent.connect();
    let frame = protocol::request(&[b"-c".to_vec(), b"true".to_vec()]);
    let started = Instant::now();
    for byte in &frame {
        if stream.write_all(&[*byte]).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        if started.elapsed() > Duration::from_secs(4) {
            break;
        }
    }
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "the dribble was too short to reach the deadline"
    );
    agent.still_serving();
}

#[test]
fn a_peer_that_never_reads_the_reply_does_not_block_the_agent() {
    let agent = start();
    let mark = agent.directory.path().join("unread");
    let frame = protocol::request(&[
        b"-c".to_vec(),
        format!("touch {}", mark.display()).into_bytes(),
    ]);
    let mut stream = agent.connect();
    stream.write_all(&frame).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(mark.is_file(), "the request was not executed");
    agent.still_serving();
    drop(stream);
}

#[test]
fn a_version_mismatch_is_answered_and_the_agent_keeps_serving() {
    let agent = start();
    let mut frame = protocol::request(&[b"-c".to_vec(), b"true".to_vec()]);
    frame[4] = 2;
    let mut stream = agent.connect();
    stream.write_all(&frame).unwrap();
    let (outcome, text) = agent.reply_of(&mut stream).unwrap();
    assert_eq!(outcome, protocol::REJECTED);
    assert!(text.contains("version 2"), "{text}");
    assert!(text.contains("restart the instance"), "{text}");
    agent.still_serving();
}

#[test]
fn fifty_handoffs_leak_no_descriptor_and_no_zombie() {
    let agent = start();
    agent.still_serving();
    std::thread::sleep(Duration::from_millis(300));
    let descriptors = agent.descriptors();
    for _ in 0..50 {
        assert!(agent.serves(), "a handoff in the loop was refused");
    }
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        agent.descriptors() <= descriptors + 1,
        "descriptors grew from {descriptors} to {}",
        agent.descriptors()
    );
    assert!(
        agent.children() <= 2,
        "children accumulated, {} are left",
        agent.children()
    );
}

#[test]
fn exhausted_descriptors_neither_wedge_the_agent_nor_spin_it() {
    let agent = started(&["ulimit -n 24;"]);
    let mut held = Vec::new();
    for _ in 0..8 {
        held.push(agent.connect());
    }
    let mut refused = 0;
    for _ in 0..40 {
        match UnixStream::connect(&agent.socket) {
            Ok(stream) => held.push(stream),
            Err(_) => refused += 1,
        }
    }
    let before = agent.cpu_ticks();
    std::thread::sleep(Duration::from_secs(2));
    let burned = agent.cpu_ticks() - before;
    assert!(agent.alive(), "the agent exited under descriptor pressure");
    assert!(
        burned < 100,
        "the agent burned {burned} ticks in two seconds, which is a spin, {refused} connects were refused"
    );
    drop(held);
    agent.still_serving();
}
