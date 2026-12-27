use std::fmt;

pub(crate) const MAGIC: [u8; 4] = *b"wrap";
pub(crate) const VERSION: u16 = 1;
pub(crate) const HEADER: usize = 12;
pub(crate) const MAX_PAYLOAD: u32 = 65536;
pub(crate) const KIND_RUN: u16 = 1;
pub(crate) const KIND_RESULT: u16 = 2;
pub(crate) const ACCEPTED: u8 = 0;
pub(crate) const REJECTED: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) version: u16,
    pub(crate) kind: u16,
    pub(crate) length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refusal {
    NotOurs,
    Version(u16),
    Kind(u16),
    TooLong(u32),
    Unterminated,
    EmptyArgument,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOurs => f.write_str("not a wrappings handoff"),
            Self::Version(found) => write!(
                f,
                "this agent speaks handoff version {VERSION} and the request is version {found}, restart the instance so it picks up the agent that shipped with it"
            ),
            Self::Kind(found) => write!(f, "handoff message kind {found} is not a request to run"),
            Self::TooLong(length) => write!(
                f,
                "the argument list is {length} bytes and the limit is {MAX_PAYLOAD}"
            ),
            Self::Unterminated => f.write_str("the argument list is not terminated"),
            Self::EmptyArgument => f.write_str("the argument list contains an empty argument"),
        }
    }
}

pub(crate) fn header(bytes: &[u8; HEADER]) -> Result<Header, Refusal> {
    if bytes[0..4] != MAGIC {
        return Err(Refusal::NotOurs);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != VERSION {
        return Err(Refusal::Version(version));
    }
    let kind = u16::from_le_bytes([bytes[6], bytes[7]]);
    if kind != KIND_RUN {
        return Err(Refusal::Kind(kind));
    }
    let length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if length > MAX_PAYLOAD {
        return Err(Refusal::TooLong(length));
    }
    Ok(Header {
        version,
        kind,
        length,
    })
}

pub(crate) fn arguments(payload: &[u8]) -> Result<Vec<Vec<u8>>, Refusal> {
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    if payload.last() != Some(&0) {
        return Err(Refusal::Unterminated);
    }
    let mut found = Vec::new();
    for argument in payload[..payload.len() - 1].split(|byte| *byte == 0) {
        if argument.is_empty() {
            return Err(Refusal::EmptyArgument);
        }
        found.push(argument.to_vec());
    }
    Ok(found)
}

#[allow(dead_code)]
pub(crate) fn request(arguments: &[Vec<u8>]) -> Vec<u8> {
    let mut payload = Vec::new();
    for argument in arguments {
        payload.extend_from_slice(argument);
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

pub(crate) fn result(outcome: u8, text: &str) -> Vec<u8> {
    let mut payload = vec![outcome];
    payload.extend_from_slice(text.as_bytes());
    let mut frame = Vec::with_capacity(HEADER + payload.len());
    frame.extend_from_slice(&MAGIC);
    frame.extend_from_slice(&VERSION.to_le_bytes());
    frame.extend_from_slice(&KIND_RESULT.to_le_bytes());
    frame.extend_from_slice(
        &u32::try_from(payload.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    frame.extend_from_slice(&payload);
    frame
}
