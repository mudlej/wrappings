#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::{TestEnv, demo};
use wrappings_core::launch;
use wrappings_core::state::{
    LAUNCH_SCHEMA_VERSION, LaunchOutcome, LaunchRecord, parse_record, render_record,
};
use wrappings_core::value::{ContentHash, Timestamp};

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("exit 0")
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn record(outcome: LaunchOutcome, detail: &[&str]) -> LaunchRecord {
    LaunchRecord::new(
        outcome,
        Timestamp::from_secs(17),
        detail.iter().map(|line| (*line).to_owned()).collect(),
    )
}

#[test]
fn the_three_outcomes_round_trip() {
    for outcome in [
        LaunchOutcome::Degraded,
        LaunchOutcome::Refused,
        LaunchOutcome::HandedToScope,
    ] {
        let written = record(outcome, &["one", "two"]);
        let text = render_record(&written).unwrap();
        let parsed = parse_record(Path::new("last-launch.toml"), &text).unwrap();
        assert_eq!(parsed, written);
    }

    let text = render_record(&record(
        LaunchOutcome::HandedToScope,
        &["wrappings-demo.scope"],
    ))
    .unwrap();
    assert!(text.contains("outcome = \"handed_to_scope\""), "{text}");
    assert!(text.contains("schema_version = 1"), "{text}");
}

#[test]
fn a_record_from_a_newer_version_is_ignored() {
    let text = format!(
        "schema_version = {}\nat = 17\noutcome = \"refused\"\n",
        LAUNCH_SCHEMA_VERSION + 1
    );
    assert_eq!(parse_record(Path::new("last-launch.toml"), &text), None);
    assert_eq!(parse_record(Path::new("last-launch.toml"), "garbage"), None);
    assert_eq!(
        parse_record(Path::new("last-launch.toml"), "at = 17\n"),
        None
    );
}

#[test]
fn writing_replaces_the_file_whole_and_sweeps_temporaries() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();
    let path = paths.instance_launch_record(&name);

    launch::write_record(&paths, &name, &record(LaunchOutcome::Degraded, &["first"]));
    let first = std::fs::read_to_string(&path).unwrap();
    assert!(first.contains("first"));
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let stale = paths
        .instance_dir(&name)
        .join(format!(".last-launch.toml.tmp.{}.1", dead_pid()));
    std::fs::write(&stale, "left by a killed launch").unwrap();

    launch::write_record(&paths, &name, &record(LaunchOutcome::Refused, &["second"]));
    let second = std::fs::read_to_string(&path).unwrap();
    assert!(second.contains("second"));
    assert!(!second.contains("first"));
    assert!(!stale.exists(), "the temporary was not swept");
}

#[test]
fn a_clean_launch_removes_the_record_it_inherited() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();
    let path = paths.instance_launch_record(&name);

    launch::remove_record(&paths, &name, None);
    assert!(!path.exists());

    launch::write_record(
        &paths,
        &name,
        &record(LaunchOutcome::HandedToScope, &["wrappings-demo.scope"]),
    );
    let inherited = launch::record_hash(&paths, &name);
    assert!(inherited.is_some());
    launch::remove_record(&paths, &name, inherited);
    assert!(!path.exists());
}

#[test]
fn a_removal_leaves_a_record_written_by_another_launch() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();
    let path = paths.instance_launch_record(&name);

    launch::write_record(
        &paths,
        &name,
        &record(LaunchOutcome::HandedToScope, &["wrappings-demo.scope"]),
    );
    let inherited = launch::record_hash(&paths, &name);

    launch::write_record(
        &paths,
        &name,
        &record(
            LaunchOutcome::Refused,
            &["instance demo is already running"],
        ),
    );

    launch::remove_record(&paths, &name, inherited);
    let surviving = std::fs::read_to_string(&path).unwrap();
    assert!(surviving.contains("already running"), "{surviving}");
    assert_eq!(
        parse_record(&path, &surviving).unwrap().outcome,
        LaunchOutcome::Refused
    );

    let stale = paths
        .instance_dir(&name)
        .join(format!(".last-launch.toml.tmp.{}.2", dead_pid()));
    std::fs::write(&stale, "left behind").unwrap();
    launch::remove_record(&paths, &name, launch::record_hash(&paths, &name));
    assert!(!path.exists());
    assert!(!stale.exists(), "the removal path did not sweep");
}

#[test]
fn a_record_that_cannot_be_written_is_not_propagated() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();
    let directory = paths.instance_dir(&name);

    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
    launch::write_record(
        &paths,
        &name,
        &record(LaunchOutcome::Degraded, &["nowhere"]),
    );
    launch::remove_record(&paths, &name, None);
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert!(!paths.instance_launch_record(&name).exists());
    store.load(&name).unwrap();
}

#[test]
fn the_refusal_record_carries_the_error_and_its_remedy() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();

    let error =
        wrappings_core::error::Error::Launch(wrappings_core::error::LaunchError::AlreadyRunning {
            name: name.as_str().to_owned(),
        });
    launch::refusal(&paths, &name, &error);

    let text = std::fs::read_to_string(paths.instance_launch_record(&name)).unwrap();
    let parsed = parse_record(Path::new("last-launch.toml"), &text).unwrap();
    assert_eq!(parsed.outcome, LaunchOutcome::Refused);
    assert_eq!(parsed.detail.len(), 2);
    assert!(parsed.detail[0].contains("already running"));
    assert!(
        parsed.detail[1].contains("close demo"),
        "{:?}",
        parsed.detail
    );
}

#[test]
fn a_hash_of_a_missing_record_is_nothing() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();

    assert_eq!(launch::record_hash(&paths, &name), None);
    launch::write_record(&paths, &name, &record(LaunchOutcome::Degraded, &["one"]));
    let text = std::fs::read_to_string(paths.instance_launch_record(&name)).unwrap();
    assert_eq!(
        launch::record_hash(&paths, &name),
        Some(ContentHash::of_bytes(text.as_bytes()))
    );
}

#[test]
fn the_sweep_spares_a_temporary_a_live_process_is_writing() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();
    let paths = env.paths();
    let directory = paths.instance_dir(&name);

    let dead = dead_pid();

    let live = directory.join(format!(".last-launch.toml.tmp.{}.1", std::process::id()));
    let abandoned = directory.join(format!(".last-launch.toml.tmp.{dead}.1"));
    let unrelated = directory.join(".last-launch.toml.tmp.notapid.1");
    for path in [&live, &abandoned, &unrelated] {
        std::fs::write(path, "in flight").unwrap();
    }

    launch::write_record(&paths, &name, &record(LaunchOutcome::Degraded, &["one"]));
    assert!(live.exists(), "another launch's temporary was swept");
    assert!(
        !abandoned.exists(),
        "a temporary from a dead launch survived"
    );
    assert!(!unrelated.exists(), "a temporary with no pid survived");

    launch::remove_record(&paths, &name, launch::record_hash(&paths, &name));
    assert!(
        live.exists(),
        "the removal path swept another launch's temporary"
    );
}

const DURABILITY_ROOT: &str = "WRAPPINGS_DURABILITY_ROOT";
const DURABILITY_MODE: &str = "WRAPPINGS_DURABILITY_MODE";

#[test]
#[ignore = "spawned under strace by the_record_is_written_without_fsync"]
fn durability_worker() {
    let Ok(root) = std::env::var(DURABILITY_ROOT) else {
        return;
    };
    let paths = support::env_paths(Path::new(&root));
    let name = demo();
    if std::env::var(DURABILITY_MODE).as_deref() == Ok("record") {
        launch::write_record(&paths, &name, &record(LaunchOutcome::Degraded, &["one"]));
    } else {
        wrappings_core::store::Store::new(paths)
            .update_state(&name, |state| state.degraded.clear())
            .unwrap();
    }
}

#[test]
fn the_record_is_written_without_fsync() {
    let env = TestEnv::new();
    let store = env.store();
    let name = demo();
    store.create(&name, &TestEnv::config()).unwrap();

    let counted = |mode: &str| -> Option<usize> {
        let output = env.root().join(format!("strace.{mode}"));
        let status = std::process::Command::new("strace")
            .args(["-f", "-e", "trace=fsync,fdatasync", "-o"])
            .arg(&output)
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "durability_worker", "--ignored"])
            .env(DURABILITY_ROOT, env.root())
            .env(DURABILITY_MODE, mode)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        assert!(status.success(), "the {mode} worker failed");
        let traced = std::fs::read_to_string(&output).unwrap();
        Some(
            traced
                .lines()
                .filter(|line| line.contains("fsync(") || line.contains("fdatasync("))
                .count(),
        )
    };

    let Some(durable) = counted("state") else {
        println!("strace is not available here, durability is not counted");
        return;
    };
    assert!(durable > 0, "the counter cannot see a durable write");
    assert_eq!(
        counted("record"),
        Some(0),
        "the launch record was written durably"
    );
}
