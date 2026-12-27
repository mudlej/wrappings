#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use support::TestEnv;
use wrappings_core::bridge::{self, InstanceId};
use wrappings_core::name::{INSTANCE_NAME_MAX, InstanceName};
use wrappings_core::portal::PortalIdentity;

fn build_gate(env: &TestEnv) -> Option<PathBuf> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/portal_gate.c");
    let binary = env.root().join("portal_gate");
    let flags = Command::new("pkg-config")
        .args(["--cflags", "--libs", "glib-2.0"])
        .output()
        .ok()?;
    if !flags.status.success() {
        return None;
    }
    let flags = String::from_utf8_lossy(&flags.stdout);
    let built = Command::new("gcc")
        .arg("-o")
        .arg(&binary)
        .arg(&source)
        .args(flags.split_whitespace())
        .output()
        .ok()?;
    if !built.status.success() {
        println!("{}", String::from_utf8_lossy(&built.stderr));
        return None;
    }
    Some(binary)
}

struct Gate {
    binary: PathBuf,
    env: TestEnv,
}

impl Gate {
    fn new() -> Option<Self> {
        let env = TestEnv::new();
        match build_gate(&env) {
            Some(binary) => Some(Self { binary, env }),
            None => {
                println!("the portal gate harness could not be built, this test is skipped");
                None
            }
        }
    }

    fn verdict(&self, marker: &str) -> String {
        let path = self.env.root().join("marker");
        std::fs::write(&path, marker).unwrap();
        let output = Command::new(&self.binary).arg(&path).output().unwrap();
        assert!(output.status.success(), "the harness itself failed");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}

fn named(name: &str) -> String {
    let name = InstanceName::parse(name).unwrap();
    bridge::marker(&name).text
}

#[test]
fn the_marker_we_render_is_classified_as_sandboxed() {
    let Some(gate) = Gate::new() else {
        return;
    };
    assert_eq!(
        gate.verdict(&named("demo")),
        "sandboxed Application com.mudlej.wrappings.demo wrappings-demo"
    );
}

#[test]
fn the_longest_name_we_accept_is_still_classified() {
    let Some(gate) = Gate::new() else {
        return;
    };
    let longest = "a".repeat(INSTANCE_NAME_MAX);
    assert_eq!(
        gate.verdict(&named(&longest)),
        format!("sandboxed Application com.mudlej.wrappings.{longest} wrappings-{longest}")
    );
}

#[test]
fn a_runtime_group_takes_over_the_identity() {
    let Some(gate) = Gate::new() else {
        return;
    };
    let marker = format!("[Runtime]\nname=org.other.Runtime\n\n{}", named("demo"));
    assert_eq!(
        gate.verdict(&marker),
        "sandboxed Runtime org.other.Runtime wrappings-demo"
    );
}

#[test]
fn a_marker_without_an_instance_group_fails_outright() {
    let Some(gate) = Gate::new() else {
        return;
    };
    let verdict = gate.verdict("[Application]\nname=com.mudlej.wrappings.demo\n");
    assert!(verdict.starts_with("failed no instance-id:"), "{verdict}");
}

#[test]
fn an_empty_instance_id_passes_the_marker_gate_and_bites_later() {
    let Some(gate) = Gate::new() else {
        return;
    };
    let verdict =
        gate.verdict("[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=\n");
    assert_eq!(verdict, "sandboxed Application com.mudlej.wrappings.demo");
    assert_eq!(
        bridge::verdict_of(
            "[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=\n"
        ),
        bridge::Verdict::EmptyInstanceId
    );
}

#[test]
fn a_name_the_portal_rejects_fails_outright() {
    let Some(gate) = Gate::new() else {
        return;
    };
    for name in ["com.mudlej.wrappings.de mo", "wrappings"] {
        let marker =
            format!("[Application]\nname={name}\n\n[Instance]\ninstance-id=wrappings-demo\n");
        let verdict = gate.verdict(&marker);
        assert_eq!(verdict, format!("failed name {name} is not a valid app id"));
        assert!(!bridge::verdict_of(&marker).accepted(), "{name}");
    }
}

#[test]
fn our_own_gate_never_accepts_what_the_portal_refuses() {
    let Some(gate) = Gate::new() else {
        return;
    };
    let hand_built = [
        "[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=wrappings-demo\n",
        "[Application]\nname=com.mudlej\n\n[Instance]\ninstance-id=wrappings-demo\n",
        "[Application]\nname=.leading.dot\n\n[Instance]\ninstance-id=x\n",
        "[Application]\nname=com.mudlej.wrappings.demo\n",
        "[Instance]\ninstance-id=x\n",
        "[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=\n",
        "not a key file at all\n",
    ];
    for marker in hand_built {
        let portal = gate.verdict(marker).starts_with("sandboxed ");
        let ours = bridge::verdict_of(marker).accepted();
        assert!(
            portal || !ours,
            "our gate accepted a marker the portal refuses, {marker}"
        );
    }
}

#[test]
fn every_name_we_accept_renders_a_marker_the_portal_takes() {
    let Some(gate) = Gate::new() else {
        return;
    };
    for name in ["a_b", "demo", "brave-browser", "x1", "obsidian_vault-two"] {
        let parsed = InstanceName::parse(name).unwrap();
        let identity = PortalIdentity::for_instance(&parsed);
        let instance = InstanceId::for_instance(&parsed);
        assert_eq!(
            gate.verdict(&bridge::marker(&parsed).text),
            format!("sandboxed Application {identity} {instance}"),
            "{name}"
        );
    }
}
