#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use support::{canonical_config, words};
use wrappings_core::config::{
    BroadcastRule, CallRule, InstanceConfig, Portal, Portals, PresetProvenance,
};
use wrappings_core::dbus::{BusName, InterfaceName, MemberName, ObjectPath, ObjectPathPattern};
use wrappings_core::proxy::{self, Bus, Invocation, Request};

fn session() -> Bus {
    Bus {
        address: "unix:path=/rt/bus-real".to_owned(),
        socket: PathBuf::from("/rt/wrappings/demo/bus"),
    }
}

fn system() -> Bus {
    Bus {
        address: "unix:path=/run/dbus/system_bus_socket".to_owned(),
        socket: PathBuf::from("/rt/wrappings/demo/system-bus"),
    }
}

fn canonical() -> InstanceConfig {
    let mut config = canonical_config();
    config.portals = Portals {
        app_marker: false,
        grants: BTreeSet::from([Portal::FileChooser, Portal::Settings]),
    };
    config.dbus.session.own =
        vec![wrappings_core::dbus::OwnPattern::from_str("org.mozilla.firefox.*").unwrap()];
    config.dbus.session.talk = vec![BusName::from_str("org.freedesktop.Notifications").unwrap()];
    config
}

fn rendered(config: &InstanceConfig, log: bool) -> Vec<String> {
    let session = session();
    let system = system();
    words(
        &proxy::invocation(&Request {
            program: Path::new("/usr/bin/xdg-dbus-proxy"),
            config,
            session: Some(&session),
            system: Some(&system),
            ready_fd: 7,
            log,
        })
        .arguments,
    )
}

#[test]
fn the_canonical_instance_renders_exactly() {
    let expected: Vec<String> = "--fd=7
unix:path=/rt/bus-real
/rt/wrappings/demo/bus
--filter
--own=org.mozilla.firefox.*
--talk=org.freedesktop.Notifications
--call=org.freedesktop.portal.Desktop=org.freedesktop.DBus.Properties.*@/org/freedesktop/portal/desktop
--call=org.freedesktop.portal.Desktop=org.freedesktop.DBus.Introspectable.*@/org/freedesktop/portal/desktop
--call=org.freedesktop.portal.Desktop=org.freedesktop.portal.FileChooser.*@/org/freedesktop/portal/desktop
--call=org.freedesktop.portal.Desktop=org.freedesktop.portal.Settings.*@/org/freedesktop/portal/desktop
--call=org.freedesktop.portal.Desktop=org.freedesktop.portal.Request.Close@/org/freedesktop/portal/desktop/request/*
--call=org.freedesktop.portal.Desktop=org.freedesktop.portal.Session.Close@/org/freedesktop/portal/desktop/session/*
--broadcast=org.freedesktop.portal.Desktop=org.freedesktop.portal.Request.Response@/org/freedesktop/portal/desktop/request/*
--broadcast=org.freedesktop.portal.Desktop=org.freedesktop.portal.Settings.SettingChanged@/org/freedesktop/portal/desktop
unix:path=/run/dbus/system_bus_socket
/rt/wrappings/demo/system-bus
--filter"
        .lines()
        .map(str::to_owned)
        .collect();

    assert_eq!(rendered(&canonical(), false), expected);
}

#[test]
fn filter_is_emitted_for_both_buses() {
    let emitted = rendered(&canonical(), false);
    let filters: Vec<usize> = emitted
        .iter()
        .enumerate()
        .filter(|(_, argument)| *argument == "--filter")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(filters.len(), 2, "{emitted:?}");
    for filter in filters {
        assert!(emitted[filter - 1].starts_with('/'), "{emitted:?}");
        assert!(emitted[filter - 2].starts_with("unix:path="), "{emitted:?}");
    }

    let logged = rendered(&canonical(), true);
    assert_eq!(logged.iter().filter(|word| *word == "--log").count(), 2);
    for (index, argument) in logged.iter().enumerate() {
        if argument == "--log" {
            assert_eq!(logged[index - 1], "--filter");
        }
    }
}

#[test]
fn a_member_less_rule_ends_in_a_star() {
    let rule = CallRule {
        name: BusName::from_str("org.example.Service").unwrap(),
        interface: InterfaceName::from_str("org.example.Interface").unwrap(),
        member: None,
        object_path: None,
    };
    assert_eq!(
        proxy::call_argument(&rule),
        OsString::from("--call=org.example.Service=org.example.Interface.*")
    );

    let named = CallRule {
        member: Some(MemberName::from_str("Method").unwrap()),
        ..rule
    };
    assert_eq!(
        proxy::call_argument(&named),
        OsString::from("--call=org.example.Service=org.example.Interface.Method")
    );
}

#[test]
fn a_subtree_path_renders_with_the_suffix() {
    let exact = CallRule {
        name: BusName::from_str("org.example.Service").unwrap(),
        interface: InterfaceName::from_str("org.example.Interface").unwrap(),
        member: None,
        object_path: Some(ObjectPathPattern::Exact(
            ObjectPath::from_str("/org/example").unwrap(),
        )),
    };
    assert!(
        proxy::call_argument(&exact)
            .to_string_lossy()
            .ends_with("@/org/example")
    );

    let subtree = CallRule {
        object_path: Some(ObjectPathPattern::Subtree(
            ObjectPath::from_str("/org/example").unwrap(),
        )),
        ..exact
    };
    assert!(
        proxy::call_argument(&subtree)
            .to_string_lossy()
            .ends_with("@/org/example/*")
    );

    let broadcast = BroadcastRule {
        name: BusName::from_str("org.example.Service").unwrap(),
        interface: InterfaceName::from_str("org.example.Interface").unwrap(),
        member: Some(MemberName::from_str("Fired").unwrap()),
        object_path: ObjectPathPattern::Subtree(ObjectPath::from_str("/org/example").unwrap()),
    };
    assert_eq!(
        proxy::broadcast_argument(&broadcast),
        OsString::from(
            "--broadcast=org.example.Service=org.example.Interface.Fired@/org/example/*"
        )
    );
}

#[test]
fn no_call_or_broadcast_name_is_a_wildcard() {
    let mut config = canonical();
    config.portals.grants = Portal::ALL.iter().copied().collect();
    let rendered = rendered(&config, false);
    let mut checked = 0;
    for argument in &rendered {
        let Some(rule) = argument
            .strip_prefix("--call=")
            .or_else(|| argument.strip_prefix("--broadcast="))
        else {
            continue;
        };
        checked += 1;
        let (name, rest) = rule.split_once('=').unwrap();
        assert!(!name.contains('*'), "{argument}");
        let interface = rest.split('@').next().unwrap();
        let (interface, _) = interface.rsplit_once('.').unwrap();
        assert!(!interface.contains('*'), "{argument}");
    }
    assert!(checked >= Portal::ALL.len(), "{checked} rules checked");
}

#[test]
fn own_is_the_only_wildcard() {
    let mut config = canonical();
    config.portals.grants = Portal::ALL.iter().copied().collect();
    let mut owned = 0;
    for argument in rendered(&config, false) {
        if !argument.contains('*') {
            continue;
        }
        if let Some(pattern) = argument.strip_prefix("--own=") {
            owned += 1;
            let prefix = pattern.strip_suffix(".*").unwrap_or(pattern);
            assert!(!prefix.contains('*'), "{argument}");
            assert!(prefix.split('.').count() >= 3, "{argument}");
            assert!(!prefix.starts_with("org.freedesktop."), "{argument}");
            continue;
        }
        let rule = argument
            .strip_prefix("--call=")
            .or_else(|| argument.strip_prefix("--broadcast="))
            .unwrap_or_else(|| panic!("a wildcard outside a rule, {argument}"));
        let (name, rest) = rule.split_once('=').unwrap();
        assert!(!name.contains('*'), "{argument}");
        let (qualified, path) = match rest.split_once('@') {
            Some((qualified, path)) => (qualified, Some(path)),
            None => (rest, None),
        };
        let interface = qualified.strip_suffix(".*").unwrap_or(qualified);
        assert!(!interface.contains('*'), "{argument}");
        if let Some(path) = path {
            let base = path.strip_suffix("/*").unwrap_or(path);
            assert!(!base.contains('*'), "{argument}");
        }
    }
    assert_eq!(owned, 1, "the own pattern was not rendered");
}

#[test]
fn every_grant_pairs_a_call_with_a_broadcast() {
    for grant in Portal::ALL {
        let mut config = canonical();
        config.portals.grants = BTreeSet::from([*grant]);
        let rendered = rendered(&config, false);
        let calls: Vec<&String> = rendered
            .iter()
            .filter(|argument| argument.starts_with("--call=org.freedesktop.portal.Desktop="))
            .collect();
        let broadcasts: Vec<&String> = rendered
            .iter()
            .filter(|argument| argument.starts_with("--broadcast=org.freedesktop.portal.Desktop="))
            .collect();
        assert!(!calls.is_empty(), "{grant:?}");
        assert!(
            !broadcasts.is_empty(),
            "{grant:?} has calls and no broadcast"
        );
        assert!(
            broadcasts.iter().any(|argument| argument.contains(
                "org.freedesktop.portal.Request.Response@/org/freedesktop/portal/desktop/request/*"
            )),
            "{grant:?}"
        );
        assert!(
            rendered
                .iter()
                .filter(|argument| argument.starts_with("--call="))
                .any(|argument| argument.contains(grant.interface().as_str())),
            "{grant:?}"
        );
    }
}

#[test]
fn the_system_bus_is_default_deny() {
    let mut config = canonical_config();
    config.portals.grants = Portal::ALL.iter().copied().collect();
    let rendered = rendered(&config, false);
    let system = rendered
        .iter()
        .position(|argument| argument == "/rt/wrappings/demo/system-bus")
        .unwrap();
    assert_eq!(
        rendered[system - 1],
        "unix:path=/run/dbus/system_bus_socket"
    );
    assert_eq!(rendered[system + 1], "--filter");
    assert_eq!(rendered.len(), system + 2, "{:?}", &rendered[system..]);
}

#[test]
fn portal_rules_never_reach_the_system_bus() {
    let mut config = canonical();
    config.portals.grants = Portal::ALL.iter().copied().collect();
    config.dbus.system.talk = vec![BusName::from_str("org.freedesktop.UPower").unwrap()];
    let rendered = rendered(&config, false);
    let system = rendered
        .iter()
        .position(|argument| argument == "/rt/wrappings/demo/system-bus")
        .unwrap();
    for argument in &rendered[system..] {
        assert!(!argument.contains("portal"), "{argument}");
    }
    assert_eq!(rendered[system + 2], "--talk=org.freedesktop.UPower");
}

#[test]
fn a_bus_that_is_absent_emits_no_block() {
    let config = canonical();
    let system = system();
    let only_system = proxy::invocation(&Request {
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        config: &config,
        session: None,
        system: Some(&system),
        ready_fd: 7,
        log: false,
    });
    let rendered = words(&only_system.arguments);
    assert_eq!(rendered[0], "--fd=7");
    assert_eq!(rendered[1], "unix:path=/run/dbus/system_bus_socket");
    assert!(!rendered.iter().any(|argument| argument.contains("portal")));

    let neither = proxy::invocation(&Request {
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        config: &config,
        session: None,
        system: None,
        ready_fd: 7,
        log: false,
    });
    assert_eq!(words(&neither.arguments), ["--fd=7"]);
}

#[test]
fn the_invocation_is_a_wrapper_prefix_and_the_proxy() {
    let config = canonical();
    let session = session();
    let mut invocation = proxy::invocation(&Request {
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        config: &config,
        session: Some(&session),
        system: None,
        ready_fd: 7,
        log: false,
    });
    assert!(invocation.wrapper.is_empty());

    let bare = invocation.program();
    assert_eq!(bare.name, OsString::from("/usr/bin/xdg-dbus-proxy"));
    assert_eq!(bare.args, invocation.arguments);

    invocation.wrapper = vec![
        OsString::from("/usr/bin/bwrap"),
        OsString::from("--ro-bind"),
        OsString::from("/usr"),
        OsString::from("/usr"),
        OsString::from("--"),
    ];
    let wrapped = invocation.program();
    assert_eq!(wrapped.name, OsString::from("/usr/bin/bwrap"));
    assert_eq!(
        words(&wrapped.args)[..5],
        ["--ro-bind", "/usr", "/usr", "--", "/usr/bin/xdg-dbus-proxy"]
    );
    assert_eq!(words(&wrapped.args)[5..], words(&invocation.arguments)[..]);
}

#[test]
fn an_unreachable_address_is_reported_with_its_state() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("absent");
    let error = proxy::reachable(&proxy::address_of(&missing)).unwrap_err();
    assert!(error.contains("absent"), "{error}");

    let regular = directory.path().join("regular");
    std::fs::write(&regular, "not a socket").unwrap();
    let error = proxy::reachable(&proxy::address_of(&regular)).unwrap_err();
    assert!(error.contains("not a socket"), "{error}");

    let socket = directory.path().join("live");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert!(proxy::reachable(&proxy::address_of(&socket)).is_ok());
    drop(listener);

    assert!(proxy::reachable("tcp:host=localhost,port=1").is_ok());
    assert!(
        proxy::reachable(&format!(
            "unix:path={},guid=abc",
            directory.path().join("live").display()
        ))
        .is_ok()
    );
}

#[test]
fn a_preset_provenance_does_not_reach_the_proxy() {
    let mut config = canonical();
    config.preset = Some(PresetProvenance {
        name: wrappings_core::name::PresetName::parse("brave").unwrap(),
        version: 1,
        source_hash: wrappings_core::value::ContentHash::of_bytes(b"x"),
        applied_at: wrappings_core::value::Timestamp::from_secs(1),
    });
    let rendered = rendered(&config, false);
    assert!(!rendered.iter().any(|argument| argument.contains("brave")));
}

#[test]
fn the_socket_paths_follow_the_instance() {
    let invocation = Invocation {
        wrapper: Vec::new(),
        program: PathBuf::from("/usr/bin/xdg-dbus-proxy"),
        arguments: Vec::new(),
    };
    assert_eq!(invocation.program().args.len(), 0);
    assert_eq!(
        proxy::session_socket_in_sandbox(Path::new("/rt")),
        PathBuf::from("/rt/bus")
    );
    assert_eq!(
        proxy::system_address(None),
        "unix:path=/run/dbus/system_bus_socket"
    );
    assert_eq!(proxy::system_address(Some("unix:path=/x")), "unix:path=/x");
}
