mod adopt;
mod protocol;
mod relay;

use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use rustix::net::{SocketFlags, accept_with};
use rustix::process::{WaitOptions, WaitStatus, wait};

use protocol::HEADER;

const TICK: Duration = Duration::from_millis(200);
const DEADLINE: Duration = Duration::from_secs(2);
const CONNECTIONS: usize = 8;

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    if arguments.first().and_then(|argument| argument.to_str()) == Some(relay::FLAG) {
        return match relay::run(&arguments) {
            Ok(()) => ExitCode::SUCCESS,
            Err(reason) => fail(&reason),
        };
    }
    let request = match parse(&arguments) {
        Ok(request) => request,
        Err(reason) => return fail(&reason),
    };
    let listener = match adopt::adopt(request.socket_fd) {
        Ok(listener) => listener,
        Err(reason) => return fail(&reason.to_string()),
    };
    if let Err(reason) = listener.set_nonblocking(true) {
        return fail(&format!(
            "the handoff socket cannot be made non blocking, {reason}"
        ));
    }
    let lifeline = match request.lifeline_fd.map(adopt::lifeline) {
        Some(Ok(held)) => Some(held),
        Some(Err(reason)) => return fail(&reason.to_string()),
        None => None,
    };
    close_fds::set_fds_cloexec(3, &[]);
    let first = match spawn(&request.command) {
        Ok(child) => child,
        Err(reason) => return fail(&reason),
    };
    ExitCode::from(serve(listener, lifeline, &request, first))
}

fn fail(reason: &str) -> ExitCode {
    eprintln!("wrappings-agent: {reason}");
    ExitCode::from(70)
}

#[derive(Debug)]
struct Request {
    socket_fd: i32,
    lifeline_fd: Option<i32>,
    prefix: usize,
    command: Vec<OsString>,
}

fn parse(arguments: &[OsString]) -> Result<Request, String> {
    let mut socket_fd = None;
    let mut lifeline_fd = None;
    let mut prefix = None;
    let mut command = Vec::new();
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].to_string_lossy().into_owned();
        match argument.as_str() {
            "--socket-fd" | "--prefix" | "--lifeline-fd" => {
                let Some(value) = arguments.get(index + 1) else {
                    return Err(format!("{argument} needs a value"));
                };
                let value = value.to_string_lossy();
                if argument == "--socket-fd" {
                    socket_fd = Some(
                        value
                            .parse::<i32>()
                            .map_err(|_| format!("{value} is not a descriptor number"))?,
                    );
                } else if argument == "--lifeline-fd" {
                    lifeline_fd = Some(
                        value
                            .parse::<i32>()
                            .map_err(|_| format!("{value} is not a descriptor number"))?,
                    );
                } else {
                    prefix = Some(
                        value
                            .parse::<usize>()
                            .map_err(|_| format!("{value} is not a prefix length"))?,
                    );
                }
                index += 2;
            }
            "--" => {
                command = arguments[index + 1..].to_vec();
                break;
            }
            other => return Err(format!("{other} is not an argument this agent takes")),
        }
    }
    let Some(socket_fd) = socket_fd else {
        return Err("no socket descriptor was given".to_owned());
    };
    if command.is_empty() {
        return Err("no command line was given".to_owned());
    }
    let prefix = prefix.unwrap_or(command.len());
    if prefix == 0 || prefix > command.len() {
        return Err(format!(
            "the prefix length {prefix} does not fit a command line of {} elements",
            command.len()
        ));
    }
    Ok(Request {
        socket_fd,
        lifeline_fd,
        prefix,
        command,
    })
}

fn spawn(command: &[OsString]) -> Result<i32, String> {
    let Some((program, rest)) = command.split_first() else {
        return Err("no command line was given".to_owned());
    };
    Command::new(program)
        .args(rest)
        .spawn()
        .map(|child| i32::try_from(child.id()).unwrap_or(-1))
        .map_err(|error| format!("cannot start {}, {error}", program.to_string_lossy()))
}

#[derive(Debug)]
struct Connection {
    stream: UnixStream,
    deadline: Instant,
    buffer: Vec<u8>,
    reply: Vec<u8>,
    done: bool,
}

impl Connection {
    fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            deadline: Instant::now() + DEADLINE,
            buffer: Vec::with_capacity(HEADER),
            reply: Vec::new(),
            done: false,
        }
    }

    fn answer(&mut self, outcome: u8, text: &str) {
        self.reply = protocol::result(outcome, text);
        self.done = true;
    }
}

fn serve(
    listener: UnixListener,
    lifeline: Option<std::os::fd::OwnedFd>,
    request: &Request,
    first: i32,
) -> u8 {
    let mut accepting = true;
    let mut connections: Vec<Connection> = Vec::new();
    let mut status: u8 = 0;
    loop {
        let mut fds: Vec<PollFd<'_>> = Vec::new();
        if accepting {
            fds.push(PollFd::new(&listener, PollFlags::IN));
        }
        let watched = lifeline.as_ref().map(|held| {
            fds.push(PollFd::new(held, PollFlags::IN));
            fds.len() - 1
        });
        for connection in &connections {
            fds.push(PollFd::new(
                &connection.stream,
                if connection.reply.is_empty() {
                    PollFlags::IN
                } else {
                    PollFlags::OUT
                },
            ));
        }
        let _ = poll(&mut fds, Some(&timeout(TICK)));
        let ready = accepting && fds.first().is_some_and(|held| !held.revents().is_empty());

        if let Some(index) = watched
            && fds
                .get(index)
                .is_some_and(|held| !held.revents().is_empty())
            && supervisor_is_gone(lifeline.as_ref())
        {
            return status;
        }
        if ready {
            accepting = take_connections(&listener, &mut connections);
        }
        for connection in &mut connections {
            advance(connection, request);
        }
        let now = Instant::now();
        connections.retain(|connection| {
            !connection.reply.is_empty() || (!connection.done && connection.deadline > now)
        });

        if let Reaped::Empty = reap(first, &mut status) {
            return status;
        }
    }
}

fn supervisor_is_gone(lifeline: Option<&std::os::fd::OwnedFd>) -> bool {
    let Some(held) = lifeline else {
        return false;
    };
    let mut byte = [0u8; 1];
    match rustix::io::read(held, &mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(Errno::AGAIN | Errno::INTR) => false,
        Err(_) => true,
    }
}

fn timeout(left: Duration) -> rustix::time::Timespec {
    rustix::time::Timespec {
        tv_sec: i64::try_from(left.as_secs()).unwrap_or(0),
        tv_nsec: i64::from(left.subsec_nanos()),
    }
}

fn take_connections(listener: &UnixListener, connections: &mut Vec<Connection>) -> bool {
    loop {
        match accept_with(listener, SocketFlags::NONBLOCK | SocketFlags::CLOEXEC) {
            Ok(held) => {
                let mut connection = Connection::new(UnixStream::from(held));
                if connections.len() >= CONNECTIONS {
                    connection.answer(protocol::REJECTED, "too many connections at once");
                    write_reply(&mut connection);
                }
                connections.push(connection);
            }
            Err(error) => return adopt::keeps_accepting(error),
        }
    }
}

fn advance(connection: &mut Connection, request: &Request) {
    if !connection.reply.is_empty() {
        write_reply(connection);
        return;
    }
    if connection.done {
        return;
    }
    let mut chunk = [0u8; 4096];
    match connection.stream.read(&mut chunk) {
        Ok(0) => {
            connection.done = true;
            return;
        }
        Ok(read) => connection.buffer.extend_from_slice(&chunk[..read]),
        Err(error)
            if error.kind() == ErrorKind::WouldBlock || error.kind() == ErrorKind::Interrupted =>
        {
            return;
        }
        Err(_) => {
            connection.done = true;
            return;
        }
    }
    if connection.buffer.len() < HEADER {
        return;
    }
    let mut bytes = [0u8; HEADER];
    bytes.copy_from_slice(&connection.buffer[..HEADER]);
    let header = match protocol::header(&bytes) {
        Ok(header) => header,
        Err(refusal) => {
            connection.answer(protocol::REJECTED, &refusal.to_string());
            write_reply(connection);
            return;
        }
    };
    let wanted = HEADER.saturating_add(header.length as usize);
    if connection.buffer.len() < wanted {
        return;
    }
    match protocol::arguments(&connection.buffer[HEADER..wanted]) {
        Ok(arguments) => run(connection, request, arguments),
        Err(refusal) => connection.answer(protocol::REJECTED, &refusal.to_string()),
    }
    write_reply(connection);
}

fn run(connection: &mut Connection, request: &Request, arguments: Vec<Vec<u8>>) {
    let mut command: Vec<OsString> = request.command[..request.prefix].to_vec();
    command.extend(arguments.into_iter().map(OsString::from_vec));
    match spawn(&command) {
        Ok(pid) => connection.answer(protocol::ACCEPTED, &format!("started {pid}")),
        Err(reason) => connection.answer(protocol::REJECTED, &reason),
    }
}

fn write_reply(connection: &mut Connection) {
    match connection.stream.write(&connection.reply) {
        Ok(written) if written >= connection.reply.len() => {
            connection.reply.clear();
            connection.done = true;
        }
        Ok(written) => {
            connection.reply.drain(..written);
        }
        Err(error)
            if error.kind() == ErrorKind::Interrupted || error.kind() == ErrorKind::WouldBlock => {}
        Err(_) => {
            connection.reply.clear();
            connection.done = true;
        }
    }
}

enum Reaped {
    Continue,
    Empty,
}

fn reap(first: i32, status: &mut u8) -> Reaped {
    loop {
        match wait(WaitOptions::NOHANG) {
            Ok(Some((pid, reported))) => {
                if pid.as_raw_nonzero().get() == first {
                    *status = exit_code(&reported);
                }
            }
            Ok(None) => return Reaped::Continue,
            Err(Errno::INTR) => {}
            Err(Errno::CHILD) => return Reaped::Empty,
            Err(_) => return Reaped::Continue,
        }
    }
}

fn exit_code(reported: &WaitStatus) -> u8 {
    if let Some(code) = reported.exit_status() {
        return u8::try_from(code).unwrap_or(1);
    }
    if let Some(signal) = reported.terminating_signal() {
        return u8::try_from(128 + signal).unwrap_or(1);
    }
    1
}
