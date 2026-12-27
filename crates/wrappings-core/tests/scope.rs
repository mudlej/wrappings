#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::ffi::OsString;
use std::path::Path;

use support::words;
use wrappings_core::name::{INSTANCE_NAME_MAX, InstanceName};
use wrappings_core::scope;

#[test]
fn the_scope_command_is_exactly_what_was_reviewed() {
    let name = InstanceName::parse("brave").unwrap();
    let program = scope::command(
        Path::new("/usr/bin/systemd-run"),
        Path::new("/usr/bin/wrappings"),
        &name,
        1_234_567_890,
        &[],
        &[OsString::from("https://example.invalid")],
    );

    assert_eq!(program.name, OsString::from("/usr/bin/systemd-run"));
    assert_eq!(
        words(&program.args),
        [
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--unit=wrappings-brave.scope",
            "--description=wrappings instance brave",
            "--",
            "/usr/bin/wrappings",
            "sandbox-exec",
            "--started-at",
            "1234567890",
            "brave",
            "https://example.invalid",
        ]
    );
}

#[test]
fn the_unit_name_follows_the_instance() {
    let name = InstanceName::parse("brave-work").unwrap();
    assert_eq!(scope::unit_name(&name), "wrappings-brave-work.scope");
}

#[test]
fn the_started_at_value_survives_the_command_line() {
    let name = InstanceName::parse("brave").unwrap();
    let program = scope::command(
        Path::new("/usr/bin/systemd-run"),
        Path::new("/usr/bin/wrappings"),
        &name,
        7,
        &[],
        &[],
    );
    let rendered = words(&program.args);
    let position = rendered
        .iter()
        .position(|argument| argument == "--started-at")
        .unwrap();
    assert_eq!(rendered[position + 1].parse::<u64>().unwrap(), 7);
    assert_eq!(rendered[position + 2], "brave");
}

#[test]
fn the_longest_instance_name_fits_a_unit_name() {
    let name = InstanceName::parse(&"a".repeat(INSTANCE_NAME_MAX)).unwrap();
    let unit = scope::unit_name(&name);
    assert_eq!(unit.len(), INSTANCE_NAME_MAX + 16);
    assert!(unit.len() <= 255, "{}", unit.len());
    assert!(unit.starts_with("wrappings-"));
    assert!(unit.ends_with(".scope"));
}

#[test]
fn no_argument_is_dropped_or_reordered() {
    let name = InstanceName::parse("brave").unwrap();
    let arguments: Vec<OsString> = ["--new-window", "-", "--", "https://example.invalid"]
        .iter()
        .map(OsString::from)
        .collect();
    let program = scope::command(
        Path::new("/usr/bin/systemd-run"),
        Path::new("/usr/bin/wrappings"),
        &name,
        1,
        &[],
        &arguments,
    );
    let rendered = program.args;
    assert_eq!(
        &rendered[rendered.len() - arguments.len()..],
        &arguments[..]
    );
}

#[test]
fn the_global_flags_travel_across_the_exec() {
    let name = InstanceName::parse("brave").unwrap();
    let forwarded: Vec<OsString> = ["--runtime-dir", "/tmp/rt", "--timing"]
        .iter()
        .map(OsString::from)
        .collect();
    let program = scope::command(
        Path::new("/usr/bin/systemd-run"),
        Path::new("/usr/bin/wrappings"),
        &name,
        7,
        &forwarded,
        &[OsString::from("--new-window")],
    );
    let rendered = words(&program.args);
    assert_eq!(
        rendered[rendered.len() - 7..],
        [
            "--started-at".to_owned(),
            "7".to_owned(),
            "--runtime-dir".to_owned(),
            "/tmp/rt".to_owned(),
            "--timing".to_owned(),
            "brave".to_owned(),
            "--new-window".to_owned(),
        ]
    );
}
