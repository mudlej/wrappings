use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

pub const MAGIC: [u8; 4] = *b"wrap";
pub const VERSION: u16 = 1;
pub const HEADER: usize = 12;
pub const MAX_PAYLOAD: u32 = 65536;
pub const KIND_RUN: u16 = 1;
pub const KIND_RESULT: u16 = 2;
pub const ACCEPTED: u8 = 0;
pub const REPLY_BUDGET: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Accepted(String),
    Rejected(String),
    Unreachable(String),
    Silent,
}

pub fn request(arguments: &[OsString]) -> Vec<u8> {
    let mut payload = Vec::new();
    for argument in arguments {
        payload.extend_from_slice(argument.as_bytes());
        payload.push(0);
    }
    let mut frame = Vec::with_capacity(HEADER + payload.len());
    frame.extend_from_slice(&MAGIC);
    frame.extend_from_slice(&VERSION.to_le_bytes());
    frame.extend_from_slice(&KIND_RUN.to_le_bytes());
    frame.extend_from_slice(
        &u32::try_from(payload.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    frame.extend_from_slice(&payload);
    frame
}

pub fn attempt(socket: &Path, arguments: &[OsString]) -> Outcome {
    let frame = request(arguments);
    if frame.len() - HEADER > MAX_PAYLOAD as usize {
        return Outcome::Rejected(format!(
            "the arguments are {} bytes and the limit is {MAX_PAYLOAD}",
            frame.len() - HEADER
        ));
    }
    let mut stream = match UnixStream::connect(socket) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::NotFound
            ) =>
        {
            return Outcome::Unreachable(format!("{} is not answering, {error}", socket.display()));
        }
        Err(error) => {
            return Outcome::Unreachable(format!(
                "{} could not be reached, {error}",
                socket.display()
            ));
        }
    };
    if stream.set_read_timeout(Some(REPLY_BUDGET)).is_err() || stream.write_all(&frame).is_err() {
        return Outcome::Silent;
    }
    read_reply(&mut stream)
}

fn read_reply(stream: &mut UnixStream) -> Outcome {
    let deadline = Instant::now() + REPLY_BUDGET;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 512];
    while reply.len() < HEADER && Instant::now() < deadline {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => reply.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    if reply.len() < HEADER {
        return Outcome::Silent;
    }
    if reply[0..4] != MAGIC || u16::from_le_bytes([reply[4], reply[5]]) != VERSION {
        return Outcome::Rejected("the reply is not a wrappings handoff result".to_owned());
    }
    if u16::from_le_bytes([reply[6], reply[7]]) != KIND_RESULT {
        return Outcome::Rejected("the reply is not a handoff result".to_owned());
    }
    let length = u32::from_le_bytes([reply[8], reply[9], reply[10], reply[11]]) as usize;
    while reply.len() < HEADER + length && Instant::now() < deadline {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => reply.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    if reply.len() < HEADER + 1 {
        return Outcome::Silent;
    }
    let text = String::from_utf8_lossy(&reply[HEADER + 1..HEADER + length.max(1)]).into_owned();
    if reply[HEADER] == ACCEPTED {
        Outcome::Accepted(text)
    } else {
        Outcome::Rejected(text)
    }
}
