#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Runner};
use wrappings_core::network::{self, Isolation};

const RAN: &str = "the program ran";
const TAP: &str = "Failed to set up tap device in namespace";
const TUN: &str = "/dev/net/tun";

fn pasta() -> Option<PathBuf> {
    let found = HostRunner::new(&Env::from_process()).locate(network::PROGRAM);
    if found.is_none() {
        assert!(
            std::env::var_os("WRAPPINGS_REQUIRE_TOOLS").is_none(),
            "{} is not on PATH and WRAPPINGS_REQUIRE_TOOLS is set, so this suite would have passed without running anything",
            network::PROGRAM
        );
        println!("{} is not on PATH, this test is skipped", network::PROGRAM);
    }
    found
}

fn isolation(program: &Path, forward_dns: bool) -> Isolation {
    Isolation {
        program: program.to_path_buf(),
        forward_dns,
    }
}

fn attempt(program: &Path, arguments: &[String]) -> String {
    let output = Command::new(program)
        .args(arguments)
        .arg("/bin/true")
        .output()
        .unwrap();
    if output.status.success() {
        return RAN.to_owned();
    }
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn reached_the_tap(reported: &str) -> bool {
    reported == RAN || reported.contains(TAP) || reported.contains(TUN)
}

fn words(arguments: &[std::ffi::OsString]) -> Vec<String> {
    arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_deliberately_wrong_flag_is_rejected() {
    let Some(program) = pasta() else {
        return;
    };
    for wrong in [
        "--no-map-gww",
        "--config-nett",
        "--ns-if-name",
        "--dns-forwards",
        "--quiett",
    ] {
        let mut arguments = words(&network::arguments(&isolation(&program, false)));
        arguments.pop();
        arguments.push(wrong.to_owned());
        arguments.push("--".to_owned());
        let reported = attempt(&program, &arguments);
        assert!(
            !reached_the_tap(&reported),
            "{wrong} reached the tap, so this file cannot tell a good argument list from a bad one, {reported}"
        );
        assert!(
            reported.contains("unrecognized option") || reported.contains("Usage:"),
            "{wrong} produced {reported}"
        );
    }
}

#[test]
fn the_real_pasta_accepts_our_arguments() {
    let Some(program) = pasta() else {
        return;
    };
    let arguments = words(&network::arguments(&isolation(&program, false)));
    let reported = attempt(&program, &arguments);
    assert!(
        reached_the_tap(&reported),
        "the real pasta refused the arguments we give it, {reported}"
    );
    assert!(
        !reported.contains("unrecognized option") && !reported.contains("Usage:"),
        "{reported}"
    );
}

#[test]
fn every_mode_argument_set_is_accepted() {
    let Some(program) = pasta() else {
        return;
    };
    for forward_dns in [false, true] {
        let arguments = words(&network::arguments(&isolation(&program, forward_dns)));
        let reported = attempt(&program, &arguments);
        assert!(
            reached_the_tap(&reported),
            "forward_dns {forward_dns} was refused, {reported}"
        );
    }
}

#[test]
fn a_rejected_value_is_distinguished_from_a_rejected_flag() {
    let Some(program) = pasta() else {
        return;
    };
    let cases = [
        (vec!["--config-net", "-t", "bogus"], "Invalid port"),
        (
            vec!["--config-net", "--dns-forward", "bogus"],
            "Invalid DNS",
        ),
    ];
    for (arguments, expected) in cases {
        let arguments: Vec<String> = arguments
            .into_iter()
            .map(str::to_owned)
            .chain(std::iter::once("--".to_owned()))
            .collect();
        let reported = attempt(&program, &arguments);
        assert!(
            !reached_the_tap(&reported),
            "a bad value reached the tap, {reported}"
        );
        assert!(reported.contains(expected), "{reported}");
        assert!(
            !reported.contains("unrecognized option"),
            "a bad value was reported as a bad flag, {reported}"
        );
    }
}

#[test]
fn a_service_on_this_computer_is_out_of_reach() {
    let Some(program) = pasta() else {
        return;
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let reaches = |arguments: &[String]| {
        Command::new(&program)
            .args(arguments)
            .args([
                "bash",
                "-c",
                &format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo reached"),
            ])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).contains("reached"))
            .unwrap()
    };
    let open = ["--config-net", "--quiet", "--"].map(str::to_owned);
    if !reaches(&open) {
        return;
    }
    assert!(!reaches(&words(&network::arguments(&isolation(
        &program, false
    )))));
}
