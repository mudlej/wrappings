use std::ffi::OsString;
use std::io::IoSliceMut;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;

use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};

const MAX_DESCRIPTORS: usize = 16;
const FD_OPTIONS: &[&str] = &[
    "--add-seccomp-fd",
    "--args",
    "--bind-data",
    "--bind-fd",
    "--block-fd",
    "--file",
    "--info-fd",
    "--json-status-fd",
    "--lifeline-fd",
    "--pidns",
    "--ro-bind-data",
    "--ro-bind-fd",
    "--seccomp",
    "--socket-fd",
    "--sync-fd",
    "--userns",
    "--userns-block-fd",
    "--userns2",
];

pub(crate) const FLAG: &str = "--relay-fds";

pub(crate) fn run(arguments: &[OsString]) -> Result<(), String> {
    let (socket, targets, mut command) = parse(arguments)?;
    let mut received = receive(&socket, targets.len() + 1)?;
    let original_stdin = received.remove(0);
    rustix::stdio::dup2_stdin(&original_stdin)
        .map_err(|error| format!("cannot restore stdin, {error}"))?;
    drop(original_stdin);
    rewrite(&mut command, &targets, &received)?;

    let Some((program, rest)) = command.split_first() else {
        return Err("no relayed command line was given".to_owned());
    };
    let error = Command::new(program).args(rest).exec();
    Err(format!(
        "cannot start relayed {}, {error}",
        program.to_string_lossy()
    ))
}

fn parse(arguments: &[OsString]) -> Result<(OsString, Vec<i32>, Vec<OsString>), String> {
    if arguments.first().and_then(|value| value.to_str()) != Some(FLAG) {
        return Err(format!("the relay must start with {FLAG}"));
    }
    let Some(socket) = arguments.get(1).cloned() else {
        return Err(format!("{FLAG} needs the socket to receive from"));
    };
    let Some(encoded) = arguments.get(2).and_then(|value| value.to_str()) else {
        return Err(format!("{FLAG} needs descriptor numbers"));
    };
    let targets: Vec<i32> = encoded
        .split(',')
        .map(|value| {
            value
                .parse()
                .map_err(|_| format!("{value} is not a descriptor number"))
        })
        .collect::<Result<_, _>>()?;
    if targets.is_empty() || targets.len() > MAX_DESCRIPTORS {
        return Err(format!(
            "the relay needs between 1 and {MAX_DESCRIPTORS} descriptors"
        ));
    }
    if arguments.get(3).and_then(|value| value.to_str()) != Some("--") {
        return Err("the relayed command must follow --".to_owned());
    }
    let command = arguments[4..].to_vec();
    if command.is_empty() {
        return Err("no relayed command line was given".to_owned());
    }
    Ok((socket, targets, command))
}

fn receive(socket: &OsString, expected: usize) -> Result<Vec<OwnedFd>, String> {
    let input = UnixStream::connect(socket)
        .map_err(|error| format!("cannot reach the descriptor relay, {error}"))?;
    let mut byte = [0u8; 1];
    let mut slices = [IoSliceMut::new(&mut byte)];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_DESCRIPTORS + 1))];
    let mut ancillary = RecvAncillaryBuffer::new(&mut space);
    let message = recvmsg(&input, &mut slices, &mut ancillary, RecvFlags::empty())
        .map_err(|error| format!("cannot receive descriptors, {error}"))?;
    if message.bytes != 1 {
        return Err("the descriptor relay closed before sending its message".to_owned());
    }
    let mut received = Vec::new();
    for item in ancillary.drain() {
        if let RecvAncillaryMessage::ScmRights(descriptors) = item {
            received.extend(descriptors);
        }
    }
    if received.len() != expected {
        return Err(format!(
            "the descriptor relay sent {} descriptors instead of {expected}",
            received.len()
        ));
    }
    Ok(received)
}

fn rewrite(command: &mut [OsString], targets: &[i32], received: &[OwnedFd]) -> Result<(), String> {
    let mut replaced = vec![false; targets.len()];
    for index in 1..command.len() {
        let Some(option) = command[index - 1].to_str() else {
            continue;
        };
        if !FD_OPTIONS.contains(&option) {
            continue;
        }
        let Some(value) = command[index].to_str() else {
            continue;
        };
        let Ok(value) = value.parse::<i32>() else {
            continue;
        };
        let Some(target) = targets.iter().position(|target| value == *target) else {
            continue;
        };
        command[index] = OsString::from(received[target].as_raw_fd().to_string());
        replaced[target] = true;
    }
    if let Some(missing) = replaced.iter().position(|found| !found) {
        return Err(format!(
            "descriptor {} is not used by the relayed command",
            targets[missing]
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_descriptor_arguments_are_rewritten() {
        let (first, _) = std::io::pipe().unwrap_or_else(|error| panic!("{error}"));
        let (second, _) = std::io::pipe().unwrap_or_else(|error| panic!("{error}"));
        let received = vec![OwnedFd::from(first), OwnedFd::from(second)];
        let mut command: Vec<OsString> = [
            "/usr/bin/bwrap",
            "--json-status-fd",
            "9",
            "--",
            "/usr/bin/wrappings-agent",
            "--socket-fd",
            "10",
            "--prefix",
            "9",
            "--",
            "/usr/bin/true",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();

        let result = rewrite(&mut command, &[9, 10], &received);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            command[2],
            OsString::from(received[0].as_raw_fd().to_string())
        );
        assert_eq!(
            command[6],
            OsString::from(received[1].as_raw_fd().to_string())
        );
        assert_eq!(command[8], "9", "a non-descriptor number was rewritten");
    }

    #[test]
    fn every_sent_descriptor_must_be_used() {
        let (first, _) = std::io::pipe().unwrap_or_else(|error| panic!("{error}"));
        let received = vec![OwnedFd::from(first)];
        let mut command = vec![OsString::from("/usr/bin/true")];
        let error =
            rewrite(&mut command, &[9], &received).expect_err("an unused descriptor was accepted");
        assert!(error.contains("descriptor 9"), "{error}");
    }
}
