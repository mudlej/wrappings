#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use support::RecordingRunner;
use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Program, Runner};

fn write_script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let path = directory.join(name);
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn ran(runner: &HostRunner, program: &Program) -> wrappings_core::exec::Outcome {
    for _ in 0..20 {
        match runner.run(program) {
            Ok(outcome) => return outcome,
            Err(error) if error.source.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => panic!("{error}"),
        }
    }
    panic!("{} stayed busy", program.name.to_string_lossy());
}

fn runner_over(directory: &Path) -> HostRunner {
    HostRunner::new(&Env {
        path: Some(vec![directory.to_path_buf()]),
        ..Env::default()
    })
}

#[test]
fn host_runner_locates_on_path() {
    let directory = tempfile::tempdir().unwrap();
    let script = write_script(directory.path(), "present", "#!/bin/sh\nexit 0\n");
    let plain = directory.path().join("not-executable");
    fs::write(&plain, "text").unwrap();

    let runner = runner_over(directory.path());
    assert_eq!(runner.locate("present"), Some(script));
    assert_eq!(runner.locate("absent"), None);
    assert_eq!(runner.locate("not-executable"), None);
}

#[test]
fn host_runner_captures_output_and_status() {
    let directory = tempfile::tempdir().unwrap();
    let script = write_script(
        directory.path(),
        "noisy",
        "#!/bin/sh\nprintf 'out'\nprintf 'err' >&2\nexit 3\n",
    );

    let runner = runner_over(directory.path());
    let outcome = ran(&runner, &Program::new(script, Vec::<String>::new()));
    assert_eq!(outcome.status, Some(3));
    assert_eq!(outcome.stdout, b"out");
    assert_eq!(outcome.stderr, b"err");
    assert!(!outcome.succeeded());
    assert_eq!(outcome.stderr_text(), "err");
}

#[test]
fn arguments_reach_the_child() {
    let directory = tempfile::tempdir().unwrap();
    let script = write_script(
        directory.path(),
        "echoing",
        "#!/bin/sh\nprintf '%s' \"$2\"\n",
    );

    let runner = runner_over(directory.path());
    let outcome = ran(&runner, &Program::new(script, ["first", "second"]));
    assert_eq!(outcome.stdout, b"second");
}

#[test]
fn signal_death_reports_no_status() {
    let directory = tempfile::tempdir().unwrap();
    let script = write_script(directory.path(), "doomed", "#!/bin/sh\nkill -9 $$\n");

    let runner = runner_over(directory.path());
    let outcome = ran(&runner, &Program::new(script, Vec::<String>::new()));
    assert_eq!(outcome.status, None);
}

#[test]
fn missing_program_names_the_path() {
    let directory = tempfile::tempdir().unwrap();
    let runner = runner_over(directory.path());
    let absent = directory.path().join("absent");
    let error = runner
        .run(&Program::new(absent.clone(), Vec::<String>::new()))
        .unwrap_err();
    let rendered = error.to_string();
    assert!(rendered.contains("execute"), "{rendered}");
    assert!(rendered.contains(absent.to_str().unwrap()), "{rendered}");
}

#[test]
fn recording_runner_records_arguments() {
    let runner = RecordingRunner::new().locating("bwrap", "/home/dev/.local/bin/bwrap");
    assert_eq!(
        runner.locate("bwrap"),
        Some(PathBuf::from("/home/dev/.local/bin/bwrap"))
    );
    assert_eq!(runner.locate("pasta"), None);

    let program = Program::new("/home/dev/.local/bin/bwrap", ["--version"]);
    let outcome = runner.run(&program).unwrap();
    assert!(outcome.succeeded());
    assert_eq!(runner.calls(), vec![program]);
}

fn zombie_children() -> Vec<u32> {
    let ours = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(tail) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = tail.1.split_whitespace();
        let state = fields.next().unwrap_or_default();
        let parent: u32 = fields
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        if parent == ours && state == "Z" {
            found.push(pid);
        }
    }
    found
}

#[test]
fn a_started_program_is_reaped() {
    let directory = tempfile::tempdir().unwrap();
    let script = write_script(directory.path(), "quick", "#!/bin/sh\nexit 0\n");
    let runner = runner_over(directory.path());

    runner
        .start(&Program::new(script, Vec::<String>::new()))
        .unwrap();

    let mut waited = 0;
    while !zombie_children().is_empty() && waited < 2000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        waited += 1;
    }
    assert!(
        zombie_children().is_empty(),
        "a started program was left unreaped: {:?}",
        zombie_children()
    );
}
