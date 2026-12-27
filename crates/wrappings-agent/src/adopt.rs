#![allow(unsafe_code)]

use std::fmt;
use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;

#[derive(Debug)]
pub(crate) enum Error {
    NotListening(i32),
    NotASocket(i32, rustix::io::Errno),
    NotAPipe(i32),
    Unreadable(i32, rustix::io::Errno),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotListening(number) => {
                write!(f, "descriptor {number} is a socket that is not listening")
            }
            Self::NotASocket(number, source) => {
                write!(f, "descriptor {number} is not a listening socket, {source}")
            }
            Self::NotAPipe(number) => write!(f, "descriptor {number} is not a pipe"),
            Self::Unreadable(number, source) => {
                write!(f, "descriptor {number} cannot be read, {source}")
            }
        }
    }
}

pub(crate) fn keeps_accepting(error: rustix::io::Errno) -> bool {
    !matches!(
        error,
        rustix::io::Errno::NOTSOCK | rustix::io::Errno::BADF | rustix::io::Errno::INVAL
    )
}

pub(crate) fn lifeline(number: i32) -> Result<OwnedFd, Error> {
    let borrowed = unsafe { BorrowedFd::borrow_raw(number) };
    match rustix::fs::fstat(borrowed) {
        Ok(held) if rustix::fs::FileType::from_raw_mode(held.st_mode).is_fifo() => {
            Ok(unsafe { OwnedFd::from_raw_fd(number) })
        }
        Ok(_) => Err(Error::NotAPipe(number)),
        Err(source) => Err(Error::Unreadable(number, source)),
    }
}

pub(crate) fn adopt(number: i32) -> Result<UnixListener, Error> {
    let borrowed = unsafe { BorrowedFd::borrow_raw(number) };
    match rustix::net::sockopt::socket_acceptconn(borrowed) {
        Ok(true) => Ok(UnixListener::from(unsafe { OwnedFd::from_raw_fd(number) })),
        Ok(false) => Err(Error::NotListening(number)),
        Err(source) => Err(Error::NotASocket(number, source)),
    }
}
