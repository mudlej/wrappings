#![allow(clippy::unwrap_used)]
#![allow(dead_code)]
#![allow(clippy::expect_used)]

#[path = "../src/adopt.rs"]
mod adopt;

use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};

#[test]
fn only_a_listening_socket_is_adopted() {
    let directory = tempfile::tempdir().unwrap();

    let listener = UnixListener::bind(directory.path().join("live.sock")).unwrap();
    let adopted = adopt::adopt(listener.as_raw_fd());
    assert!(adopted.is_ok(), "{:?}", adopted.err());
    std::mem::forget(adopted);

    let file = std::fs::File::create(directory.path().join("plain")).unwrap();
    let refused = adopt::adopt(file.as_raw_fd()).unwrap_err();
    assert!(
        matches!(refused, adopt::Error::NotASocket(..)),
        "a regular file was adopted as a listener, {refused}"
    );
    assert!(refused.to_string().contains("not a listening socket"));

    let (connected, _peer) = UnixStream::pair().unwrap();
    let refused = adopt::adopt(connected.as_raw_fd()).unwrap_err();
    assert!(
        matches!(refused, adopt::Error::NotListening(_)),
        "a connected socket was adopted as a listener, {refused}"
    );
    assert!(refused.to_string().contains("not listening"));

    let refused = adopt::adopt(4242).unwrap_err();
    assert!(
        matches!(refused, adopt::Error::NotASocket(..)),
        "a descriptor that names nothing was adopted, {refused}"
    );
}
