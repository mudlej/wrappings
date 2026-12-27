#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use wrappings_core::error::NameError;
use wrappings_core::name::{INSTANCE_NAME_MAX, InstanceName};
use wrappings_core::portal::{IDENTITY_PREFIX, is_valid_app_name};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expect {
    Accept,
    Empty,
    TooLong,
    BadStart(char),
    BadCharacter(char),
    TrailingDash,
    DoubledDash,
    NotApplicable,
}

struct Row {
    identity: String,
    upstream: bool,
    element: String,
    ours: Expect,
}

fn row(identity: &str, upstream: bool, element: &str, ours: Expect) -> Row {
    Row {
        identity: identity.to_owned(),
        upstream,
        element: element.to_owned(),
        ours,
    }
}

fn table() -> Vec<Row> {
    let at_limit = format!("{IDENTITY_PREFIX}{}", "a".repeat(234));
    let over_limit = format!("{IDENTITY_PREFIX}{}", "a".repeat(235));
    vec![
        row("com.mudlej.wrappings.brave", true, "brave", Expect::Accept),
        row(
            "com.mudlej.wrappings.brave-browser",
            true,
            "brave-browser",
            Expect::Accept,
        ),
        row(
            "com.mudlej.wrappings.b_rave",
            true,
            "b_rave",
            Expect::Accept,
        ),
        row(
            "com.mudlej.wrappings.brave2",
            true,
            "brave2",
            Expect::Accept,
        ),
        row(
            "com.mudlej.wrappings._brave",
            true,
            "_brave",
            Expect::Accept,
        ),
        row(
            "com.mudlej.wrappings.brav.e-x",
            true,
            "brav.e-x",
            Expect::BadCharacter('.'),
        ),
        row(
            "com.mudlej.wrappings.-brave",
            true,
            "-brave",
            Expect::BadStart('-'),
        ),
        row(
            "com.mudlej.wrappings.brave-",
            true,
            "brave-",
            Expect::TrailingDash,
        ),
        row(
            "com.mudlej.wrappings.brave--x",
            true,
            "brave--x",
            Expect::DoubledDash,
        ),
        row(
            "com.mudlej.wrappings.Brave",
            true,
            "Brave",
            Expect::BadStart('B'),
        ),
        row(
            "com.mudlej.wrappings.9brave",
            false,
            "9brave",
            Expect::BadStart('9'),
        ),
        row(
            "com.mudlej.wrappings-x.brave",
            false,
            "",
            Expect::NotApplicable,
        ),
        row("com.mudlej.wrappings.", false, "", Expect::Empty),
        row(
            "com.mudlej..Wrappings.brave",
            false,
            "",
            Expect::NotApplicable,
        ),
        row(
            ".com.mudlej.wrappings.brave",
            false,
            "",
            Expect::NotApplicable,
        ),
        row("com.mudlej", false, "", Expect::NotApplicable),
        row("brave", false, "brave", Expect::Accept),
        row("", false, "", Expect::Empty),
        row(
            "com.mudlej.wrappings.brave x",
            false,
            "brave x",
            Expect::BadCharacter(' '),
        ),
        row(
            "com.mudlej.wrappings.brave\n",
            false,
            "brave\n",
            Expect::BadCharacter('\n'),
        ),
        row(
            "com.mudlej.wrappings.bravé",
            false,
            "bravé",
            Expect::BadCharacter('é'),
        ),
        row(&at_limit, true, &"a".repeat(234), Expect::TooLong),
        row(&over_limit, false, &"a".repeat(235), Expect::TooLong),
    ]
}

fn assert_matches(element: &str, expected: &Expect) {
    let outcome = InstanceName::parse(element);
    match (expected, &outcome) {
        (Expect::Accept, Ok(parsed)) => assert_eq!(parsed.as_str(), element),
        (Expect::Empty, Err(NameError::Empty)) => {}
        (Expect::TooLong, Err(NameError::TooLong { .. })) => {}
        (Expect::BadStart(ch), Err(NameError::BadStart { ch: got })) => assert_eq!(ch, got),
        (Expect::BadCharacter(ch), Err(NameError::BadCharacter { ch: got, .. })) => {
            assert_eq!(ch, got);
        }
        (Expect::TrailingDash, Err(NameError::TrailingDash)) => {}
        (Expect::DoubledDash, Err(NameError::DoubledDash)) => {}
        _ => panic!("{element:?} expected {expected:?}, got {outcome:?}"),
    }
}

#[test]
fn flatpak_name_table() {
    for entry in table() {
        assert_eq!(
            is_valid_app_name(&entry.identity),
            entry.upstream,
            "{:?}",
            entry.identity
        );
    }
}

#[test]
fn instance_name_table() {
    for entry in table() {
        if entry.ours == Expect::NotApplicable {
            continue;
        }
        assert_matches(&entry.element, &entry.ours);
    }
}

#[test]
fn accepted_names_produce_valid_identity() {
    for entry in table() {
        if entry.ours != Expect::Accept {
            continue;
        }
        let name = InstanceName::parse(&entry.element).unwrap();
        assert!(
            is_valid_app_name(name.identity().as_str()),
            "{:?}",
            name.identity()
        );
    }
}

#[test]
fn sanitise_table() {
    let accepted = [
        ("brave", "brave"),
        ("Brave", "brave"),
        ("Brave Web Browser", "brave-web-browser"),
        ("Mullvad Browser", "mullvad-browser"),
        ("  spaced  ", "spaced"),
        ("a...b", "a-b"),
        ("PDF Arranger", "pdf-arranger"),
        ("_private", "_private"),
        ("brave--work", "brave-work"),
        ("obsidian.vault", "obsidian-vault"),
    ];
    for (input, expected) in accepted {
        assert_eq!(
            InstanceName::sanitise(input).unwrap().as_str(),
            expected,
            "{input:?}"
        );
    }

    for unusable in ["", "é", "---", "   ", "。"] {
        let outcome = InstanceName::sanitise(unusable);
        assert!(
            matches!(outcome, Err(NameError::Unusable { .. })),
            "{unusable:?} gave {outcome:?}"
        );
    }

    let leading_digit = InstanceName::sanitise("9 lives");
    assert!(
        matches!(leading_digit, Err(NameError::BadStart { ch: '9' })),
        "{leading_digit:?}"
    );
}

#[test]
fn sanitise_output_is_accepted_by_parse() {
    let corpus = [
        "brave",
        "Brave",
        "Brave Web Browser",
        "obsidian",
        "Obsidian (work)",
        "EasyEffects",
        "PDF Arranger",
        "bruno",
        "free tube",
        "KeePassXC",
        "waterfox-classic",
        "librewolf/2",
    ];
    for input in corpus {
        let sanitised = InstanceName::sanitise(input).unwrap();
        let reparsed = InstanceName::parse(sanitised.as_str()).unwrap();
        assert_eq!(reparsed, sanitised, "{input:?}");
    }
}

#[test]
fn length_boundary() {
    let at_limit = "a".repeat(INSTANCE_NAME_MAX);
    assert!(InstanceName::parse(&at_limit).is_ok());

    for over in [INSTANCE_NAME_MAX + 1, 226, 234] {
        let name = "a".repeat(over);
        let outcome = InstanceName::parse(&name);
        assert!(
            matches!(
                outcome,
                Err(NameError::TooLong {
                    max: INSTANCE_NAME_MAX,
                    ..
                })
            ),
            "{over} gave {outcome:?}"
        );
        let identity = format!("{IDENTITY_PREFIX}{name}");
        assert!(is_valid_app_name(&identity), "{over}");
        assert!(identity.len() <= 255, "{over}");
    }
}

#[test]
fn identity_prefix_is_stable() {
    let name = InstanceName::parse("brave").unwrap();
    assert_eq!(IDENTITY_PREFIX, "com.mudlej.wrappings.");
    assert_eq!(name.identity().as_str(), "com.mudlej.wrappings.brave");
}

#[test]
fn length_is_counted_in_bytes() {
    let name = "é".repeat(INSTANCE_NAME_MAX);
    assert_eq!(name.chars().count(), INSTANCE_NAME_MAX);
    assert!(name.len() > INSTANCE_NAME_MAX);
    let outcome = InstanceName::parse(&name);
    assert!(
        matches!(outcome, Err(NameError::TooLong { .. })),
        "{outcome:?}"
    );
}

#[test]
fn error_messages_name_the_problem() {
    let cases = [
        (InstanceName::parse(""), "empty"),
        (InstanceName::parse(&"a".repeat(72)), "72"),
        (InstanceName::parse("Brave"), "'B'"),
        (InstanceName::parse("bra ve"), "' '"),
        (InstanceName::parse("brave-"), "dash"),
        (InstanceName::parse("brave--x"), "doubled dash"),
        (InstanceName::sanitise("é"), "é"),
    ];
    for (outcome, expected) in cases {
        let error = outcome.unwrap_err();
        let rendered = error.to_string();
        assert!(
            rendered.contains(expected),
            "{rendered:?} does not contain {expected:?}"
        );
    }
    assert!(
        InstanceName::parse(&"a".repeat(72))
            .unwrap_err()
            .to_string()
            .contains(&INSTANCE_NAME_MAX.to_string())
    );
}
