#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use wrappings_core::dbuslog::{Finding, Parser};

const CAPTURED: &str = include_str!("fixtures/proxy.log");

const CONSTRUCTED_NO_DEST: &str =
    "C9: -> (no dest) call org.example.Interface.Method at /org/example
*DENIED*
";

fn parse(text: &str) -> (Parser, Vec<Finding>) {
    let mut parser = Parser::new();
    let mut live = Vec::new();
    for line in text.lines() {
        live.extend(parser.push(line));
    }
    live.extend(parser.finish());
    (parser, live)
}

fn findings(text: &str) -> Vec<Finding> {
    parse(text).0.report().findings().cloned().collect()
}

fn has(text: &str, wanted: &Finding) -> bool {
    findings(text).iter().any(|finding| finding == wanted)
}

#[test]
fn captured_output_yields_the_expected_findings() {
    let (parser, live) = parse(CAPTURED);
    let report = parser.report();
    let found: Vec<Finding> = report.findings().cloned().collect();

    assert!(found.contains(&Finding::WantsToOwn {
        name: "org.example.Wanted".to_owned()
    }));
    assert!(found.contains(&Finding::WantsToTalk {
        name: "org.example.Noisy".to_owned()
    }));
    assert!(found.contains(&Finding::WantsToSee {
        name: "org.gnome.Shell".to_owned()
    }));
    assert!(found.contains(&Finding::BlockedCall {
        destination: "org.freedesktop.portal.Desktop".to_owned(),
        interface: "org.freedesktop.portal.Camera".to_owned(),
        member: "AccessCamera".to_owned(),
        path: "/org/freedesktop/portal/desktop".to_owned(),
        hidden: false,
    }));
    assert!(found.contains(&Finding::BlockedCall {
        destination: "org.freedesktop.portal.Desktop".to_owned(),
        interface: "org.freedesktop.DBus.Introspectable".to_owned(),
        member: "Introspect".to_owned(),
        path: "/org/freedesktop/portal/desktop".to_owned(),
        hidden: false,
    }));
    assert!(found.contains(&Finding::BlockedBroadcast {
        sender: ":1.0".to_owned(),
        interface: "org.example.Sig".to_owned(),
        member: "Fired".to_owned(),
        path: "/org/example".to_owned(),
    }));

    assert_eq!(found.len(), live.len(), "a finding was reported twice");
    assert_eq!(found.len(), 7, "{found:#?}");
}

#[test]
fn a_denied_request_name_is_an_own_finding() {
    let record =
        "C2: -> org.freedesktop.DBus call org.freedesktop.DBus.RequestName at /org/freedesktop/DBus
Filtering message due to arg0 org.example.Wanted, policy: 0 (required 3)
*HIDDEN* (ping)
";
    let found = findings(record);
    assert_eq!(
        found,
        [Finding::WantsToOwn {
            name: "org.example.Wanted".to_owned()
        }],
        "the marker was read instead of the Filtering line"
    );
}

#[test]
fn a_denied_get_name_owner_is_a_see_finding() {
    let record = "C2: -> org.freedesktop.DBus call org.freedesktop.DBus.GetNameOwner at /org/freedesktop/DBus
Filtering message due to arg0 org.gnome.Shell, policy: 0 (required 1)
B7: <- (no sender) return from C2
*REWRITTEN*
";
    assert_eq!(
        findings(record),
        [Finding::WantsToSee {
            name: "org.gnome.Shell".to_owned()
        }]
    );
}

#[test]
fn a_start_service_by_name_is_a_talk_finding() {
    let record = "C3: -> org.freedesktop.DBus call org.freedesktop.DBus.StartServiceByName at /org/freedesktop/DBus
Filtering message due to arg0 org.example.Noisy, policy: 1 (required 2)
*HIDDEN* (ping)
";
    assert_eq!(
        findings(record),
        [Finding::WantsToTalk {
            name: "org.example.Noisy".to_owned()
        }]
    );
}

#[test]
fn a_filtered_in_broadcast_is_a_denial() {
    let record = "B9: <- :1.0 signal org.example.Sig.Fired at /org/example
*FILTERED IN*
";
    assert_eq!(
        findings(record),
        [Finding::BlockedBroadcast {
            sender: ":1.0".to_owned(),
            interface: "org.example.Sig".to_owned(),
            member: "Fired".to_owned(),
            path: "/org/example".to_owned(),
        }],
        "FILTERED IN was read as an allow"
    );

    let delivered = "B9: <- :1.0 signal org.example.Sig.Fired at /org/example\n";
    assert!(findings(delivered).is_empty());
}

#[test]
fn negative_serials_parse() {
    let record = "C-65536: -> org.freedesktop.portal.Desktop call org.example.Interface.Method at /org/example
*DENIED*
";
    assert_eq!(findings(record).len(), 1, "a fake serial was dropped");
    assert_eq!(parse(record).0.report().unparsed, 0);
}

#[test]
fn unique_and_absent_destinations_parse() {
    assert!(has(
        CONSTRUCTED_NO_DEST,
        &Finding::BlockedCall {
            destination: "(no dest)".to_owned(),
            interface: "org.example.Interface".to_owned(),
            member: "Method".to_owned(),
            path: "/org/example".to_owned(),
            hidden: false,
        }
    ));

    let unique = "C4: -> :1.42 call org.example.Interface.Method at /org/example\n*HIDDEN*\n";
    assert!(has(
        unique,
        &Finding::BlockedCall {
            destination: ":1.42".to_owned(),
            interface: "org.example.Interface".to_owned(),
            member: "Method".to_owned(),
            path: "/org/example".to_owned(),
            hidden: true,
        }
    ));

    let broadcast = "C2: -> all signal org.example.Client.Ping at /org/example\n";
    assert_eq!(parse(broadcast).0.report().unparsed, 0, "all was unparsed");

    let absent_sender = "B7: <- (no sender) return from C2\n*REWRITTEN*\n";
    assert_eq!(parse(absent_sender).0.report().unparsed, 0);
}

#[test]
fn an_empty_interface_parses() {
    let record = "C5: -> org.example.Service call .Method at /org/example\n*DENIED*\n";
    assert!(has(
        record,
        &Finding::BlockedCall {
            destination: "org.example.Service".to_owned(),
            interface: String::new(),
            member: "Method".to_owned(),
            path: "/org/example".to_owned(),
            hidden: false,
        }
    ));
}

#[test]
fn the_last_dot_splits_interface_from_member() {
    let record = "C6: -> org.example.Service call org.freedesktop.portal.FileChooser.OpenFile at /p\n*DENIED*\n";
    let found = findings(record);
    let Finding::BlockedCall {
        interface, member, ..
    } = &found[0]
    else {
        panic!("{found:?}");
    };
    assert_eq!(interface, "org.freedesktop.portal.FileChooser");
    assert_eq!(member, "OpenFile");
}

#[test]
fn a_path_less_header_parses() {
    let record = "C7: -> org.example.Service call org.example.Interface.Method\n*DENIED*\n";
    let found = findings(record);
    let Finding::BlockedCall { path, member, .. } = &found[0] else {
        panic!("{found:?}");
    };
    assert_eq!(path, "");
    assert_eq!(member, "Method");
}

#[test]
fn unparsed_lines_are_counted() {
    let text =
        "C1: -> org.freedesktop.DBus call org.freedesktop.DBus.Hello at /org/freedesktop/DBus
something the proxy printed that we do not know
another one
";
    let (parser, _) = parse(text);
    assert_eq!(parser.report().unparsed, 2);

    let (captured, _) = parse(CAPTURED);
    assert_eq!(
        captured.report().unparsed,
        0,
        "the captured output has lines the grammar does not cover"
    );
}

#[test]
fn findings_deduplicate() {
    let once = "C3: -> org.freedesktop.portal.Desktop call org.freedesktop.portal.Camera.AccessCamera at /org/freedesktop/portal/desktop\n*DENIED* (ping)\n";
    let looping: String = once.repeat(20);
    let (parser, live) = parse(&looping);
    assert_eq!(parser.report().len(), 1);
    assert_eq!(live.len(), 1, "a repeated denial was reported every time");
}

#[test]
fn a_portal_call_names_the_grant_that_would_allow_it() {
    let finding = Finding::BlockedCall {
        destination: "org.freedesktop.portal.Desktop".to_owned(),
        interface: "org.freedesktop.portal.Camera".to_owned(),
        member: "AccessCamera".to_owned(),
        path: "/org/freedesktop/portal/desktop".to_owned(),
        hidden: false,
    };
    let lines = finding.lines();
    assert!(lines[0].contains("org.freedesktop.portal.Camera.AccessCamera"));
    assert_eq!(lines[1], "add camera to portals.grants");

    let hidden = Finding::BlockedCall {
        destination: "org.gnome.Shell".to_owned(),
        interface: "org.gnome.Shell".to_owned(),
        member: "Eval".to_owned(),
        path: "/org/gnome/Shell".to_owned(),
        hidden: true,
    };
    assert_eq!(
        hidden.lines()[1],
        "add org.gnome.Shell to dbus.session.talk"
    );

    let ordinary = Finding::BlockedCall {
        destination: "org.example.Service".to_owned(),
        interface: "org.example.Interface".to_owned(),
        member: "Method".to_owned(),
        path: "/org/example".to_owned(),
        hidden: false,
    };
    assert!(ordinary.lines()[1].contains("dbus.session.call"));

    let owned = Finding::WantsToOwn {
        name: "org.mozilla.firefox".to_owned(),
    };
    let lines = owned.lines();
    assert_eq!(lines[1], "add it to instance.toml under [dbus.session]:");
    assert_eq!(lines[2], "own = [\"org.mozilla.firefox\"]");
}

#[test]
fn a_proxy_that_went_away_is_a_finding() {
    let mut parser = Parser::new();
    let first = parser.note(Finding::ProxyGone);
    assert_eq!(first, [Finding::ProxyGone]);
    assert!(parser.note(Finding::ProxyGone).is_empty());
    assert!(parser.report().findings().any(|f| *f == Finding::ProxyGone));
    assert!(Finding::ProxyGone.lines()[0].contains("exited"));
}
