#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::ffi::OsString;

use support::RecordingRunner;
use support::procfs::{ARGUMENTS, Probe, ProcfsMode, probe, probe_invocations, probe_with};
use wrappings_core::env::Env;
use wrappings_core::exec::HostRunner;

fn host() -> HostRunner {
    HostRunner::new(&Env::from_process())
}

#[test]
fn probe_classifies_environment() {
    match probe(&host()) {
        Probe::Available(ProcfsMode::Fresh) => {
            println!("a freshly mounted procfs works here");
        }
        Probe::Available(ProcfsMode::BindHost) => {
            println!("a fresh procfs is refused here, tests bind the host procfs instead");
        }
        Probe::NoBwrap => println!("bwrap is not on PATH, sandbox tests are skipped"),
        Probe::Unexpected(stderr) => panic!("bwrap failed for an unexpected reason: {stderr}"),
    }
}

#[test]
fn probe_is_cached() {
    let first = probe(&host());
    let second = probe(&host());
    assert_eq!(first, second);
    assert_eq!(probe_invocations(), 1);
}

#[test]
fn probe_uses_the_runner() {
    let runner = RecordingRunner::new().locating("bwrap", "/home/dev/.local/bin/bwrap");
    assert_eq!(probe_with(&runner), Probe::Available(ProcfsMode::Fresh));

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, OsString::from("/home/dev/.local/bin/bwrap"));
    assert_eq!(
        calls[0].args,
        ARGUMENTS
            .iter()
            .map(OsString::from)
            .collect::<Vec<OsString>>()
    );
}

#[test]
fn probe_without_bwrap_says_so() {
    let runner = RecordingRunner::new();
    assert_eq!(probe_with(&runner), Probe::NoBwrap);
    assert!(runner.calls().is_empty());
}
