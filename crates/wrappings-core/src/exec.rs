use std::ffi::OsString;
use std::fmt;
use std::io::{BufRead, BufReader, ErrorKind, IoSlice};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::env::Env;
use crate::error::{IoAction, IoError, IoResultExt};

const RELAY_BUDGET: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub name: OsString,
    pub args: Vec<OsString>,
}

impl Program {
    pub fn new(
        name: impl Into<OsString>,
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> Self {
        Self {
            name: name.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Outcome {
    pub fn succeeded(&self) -> bool {
        self.status == Some(0)
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

pub trait Runner: fmt::Debug {
    fn locate(&self, name: &str) -> Option<PathBuf>;
    fn run(&self, program: &Program) -> Result<Outcome, IoError>;
    fn run_attached(&self, program: &Program) -> Result<Outcome, IoError> {
        self.run_attached_closing(program, Vec::new())
    }
    fn run_attached_closing(
        &self,
        program: &Program,
        held: Vec<OwnedFd>,
    ) -> Result<Outcome, IoError>;
    fn run_attached_passing(
        &self,
        program: &Program,
        relay: &Path,
        passed: Vec<OwnedFd>,
        held: Vec<OwnedFd>,
    ) -> Result<Outcome, IoError> {
        let _ = relay;
        drop(passed);
        self.run_attached_closing(program, held)
    }
    fn exec(&self, program: &Program) -> IoError;
    fn start(&self, program: &Program) -> Result<(), IoError>;
    fn start_capturing(&self, program: &Program) -> Result<Box<dyn BufRead + Send>, IoError>;
}

#[derive(Debug, Clone)]
pub struct HostRunner {
    path: Vec<PathBuf>,
}

impl HostRunner {
    pub fn new(env: &Env) -> Self {
        Self {
            path: env.path.clone().unwrap_or_default(),
        }
    }
}

impl Runner for HostRunner {
    fn locate(&self, name: &str) -> Option<PathBuf> {
        self.path
            .iter()
            .map(|directory| directory.join(name))
            .find(|candidate| is_executable(candidate))
    }

    fn run(&self, program: &Program) -> Result<Outcome, IoError> {
        let output = Command::new(&program.name)
            .args(&program.args)
            .output()
            .at(IoAction::Execute, Path::new(&program.name))?;
        Ok(Outcome {
            status: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    fn run_attached_closing(
        &self,
        program: &Program,
        held: Vec<OwnedFd>,
    ) -> Result<Outcome, IoError> {
        let mut child = Command::new(&program.name)
            .args(&program.args)
            .spawn()
            .at(IoAction::Execute, Path::new(&program.name))?;
        drop(held);
        let status = child
            .wait()
            .at(IoAction::Execute, Path::new(&program.name))?;
        Ok(Outcome {
            status: status.code(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }

    fn run_attached_passing(
        &self,
        program: &Program,
        relay: &Path,
        passed: Vec<OwnedFd>,
        held: Vec<OwnedFd>,
    ) -> Result<Outcome, IoError> {
        let path = Path::new(&program.name);
        let _ = std::fs::remove_file(relay);
        let listener = UnixListener::bind(relay).at(IoAction::Create, relay)?;
        listener.set_nonblocking(true).at(IoAction::Create, relay)?;
        let mut child = Command::new(&program.name)
            .args(&program.args)
            .spawn()
            .at(IoAction::Execute, path)?;
        let connected = await_relay(&listener, &mut child);
        let _ = std::fs::remove_file(relay);
        let sender = match connected {
            Ok(Some(sender)) => sender,
            Ok(None) => {
                drop(passed);
                drop(held);
                let status = child.wait().at(IoAction::Execute, path)?;
                return Ok(Outcome {
                    status: status.code(),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                });
            }
            Err(source) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(source).at(IoAction::Read, relay);
            }
        };
        let input = std::io::stdin();
        let mut descriptors = Vec::with_capacity(passed.len() + 1);
        descriptors.push(input.as_fd());
        descriptors.extend(passed.iter().map(AsFd::as_fd));
        let sent = send_descriptors(&sender, &descriptors);
        drop(passed);
        drop(held);
        if let Err(source) = sent {
            let _ = child.kill();
            let _ = child.wait();
            return Err(IoError {
                action: IoAction::Write,
                path: PathBuf::from("descriptor relay"),
                source,
            });
        }
        let status = child.wait().at(IoAction::Execute, path)?;
        Ok(Outcome {
            status: status.code(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }

    fn exec(&self, program: &Program) -> IoError {
        let source = Command::new(&program.name).args(&program.args).exec();
        IoError {
            action: IoAction::Execute,
            path: PathBuf::from(&program.name),
            source,
        }
    }

    fn start(&self, program: &Program) -> Result<(), IoError> {
        let mut child = Command::new(&program.name)
            .args(&program.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .at(IoAction::Execute, Path::new(&program.name))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    fn start_capturing(&self, program: &Program) -> Result<Box<dyn BufRead + Send>, IoError> {
        let path = Path::new(&program.name);
        let mut child = Command::new(&program.name)
            .args(&program.args)
            .stdout(Stdio::piped())
            .spawn()
            .at(IoAction::Execute, path)?;
        let Some(stdout) = child.stdout.take() else {
            return Err(IoError {
                action: IoAction::Read,
                path: path.to_path_buf(),
                source: std::io::Error::from(std::io::ErrorKind::BrokenPipe),
            });
        };
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(Box::new(BufReader::new(stdout)))
    }
}

fn await_relay(listener: &UnixListener, child: &mut Child) -> std::io::Result<Option<UnixStream>> {
    let deadline = Instant::now() + RELAY_BUDGET;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(Some(stream));
            }
            Err(error) if error.kind() != ErrorKind::WouldBlock => return Err(error),
            Err(_) => {}
        }
        if child.try_wait()?.is_some() {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(std::io::Error::from(ErrorKind::TimedOut));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn send_descriptors(socket: &UnixStream, descriptors: &[BorrowedFd<'_>]) -> std::io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(17))];
    let mut ancillary = rustix::net::SendAncillaryBuffer::new(&mut space);
    if !ancillary.push(rustix::net::SendAncillaryMessage::ScmRights(descriptors)) {
        return Err(std::io::Error::other(
            "too many descriptors for the relay message",
        ));
    }
    let byte = [1u8];
    let sent = rustix::net::sendmsg(
        socket,
        &[IoSlice::new(&byte)],
        &mut ancillary,
        rustix::net::SendFlags::NOSIGNAL,
    )
    .map_err(std::io::Error::from)?;
    if sent != byte.len() {
        return Err(std::io::Error::from(std::io::ErrorKind::WriteZero));
    }
    Ok(())
}

fn is_executable(candidate: &Path) -> bool {
    std::fs::metadata(candidate)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}
