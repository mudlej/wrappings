#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use wrappings_core::config::{
    self, BroadcastRule, BusPolicy, CallRule, ConfigSection, Dbus, Desktop, Filesystem,
    InstanceConfig, Launch, Network, NetworkMode, Portal, Portals, PresetProvenance, Windowing,
    changed_sections,
};
use wrappings_core::dbus::{
    BusName, InterfaceName, MemberName, ObjectPath, ObjectPathPattern, OwnPattern,
};
use wrappings_core::env::Env;
use wrappings_core::error::SchemaError;
use wrappings_core::name::PresetName;
use wrappings_core::paths::Paths;
use wrappings_core::portal::{PORTAL_REQUEST_SUBTREE, PORTAL_SESSION_SUBTREE};
use wrappings_core::preset::{PRESET_SCHEMA_VERSION, PresetDefinition, PresetFile};
use wrappings_core::state::{
    AdoptionKind, AdoptionRecord, DegradedItem, DegradedKind, InstanceState, STATE_SCHEMA_VERSION,
};
use wrappings_core::value::{ConfigPath, ContentHash, EnvVarName, Timestamp};

const MINIMAL: &str =
    "schema_version = 1\nwindowing = \"wayland\"\n\n[launch]\nexecutable = \"/usr/bin/pinta\"\n";

const ANDROID_STUDIO: &str = r#"schema_version = 1
windowing = "wayland"
gpu = true
audio = true

[launch]
executable = "/usr/bin/android-studio"

[network]
mode = "full"

[filesystem]
read_write = ["~/Downloads", "~/Code"]

[portals]
grants = ["file_chooser", "open_uri", "settings"]

[dbus.session]
talk = ["org.freedesktop.Notifications", "org.kde.StatusNotifierWatcher"]

[desktop]
generate = true
shadow_source = true
source = "/usr/share/applications/android-studio.desktop"
"#;

const EVERY_TABLE: &str = r#"schema_version = 1
windowing = "wayland"
gpu = true
audio = true

[launch]
executable = "/usr/bin/pinta"
flags = ["--ozone-platform=wayland"]

[network]
mode = "full"

[filesystem]
read_write = ["~/Downloads"]

[portals]
app_marker = true
grants = ["file_chooser"]

[dbus]

[dbus.session]
talk = ["org.freedesktop.Notifications"]

[[dbus.session.call]]
name = "org.freedesktop.Notifications"
interface = "org.freedesktop.Notifications"

[[dbus.session.broadcast]]
name = "org.freedesktop.Notifications"
interface = "org.freedesktop.Notifications"
object_path = "/org/freedesktop/Notifications"

[desktop]
generate = true

[preset]
name = "pinta"
version = 1
source_hash = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
applied_at = 1
"#;

const INSTALLED: &str = "/bin/sh";

fn path() -> PathBuf {
    PathBuf::from("/home/dev/.local/share/wrappings/instances/pinta/instance.toml")
}

fn paths() -> Paths {
    Paths::from_env(&Env {
        home: Some(PathBuf::from("/home/dev")),
        ..Env::default()
    })
    .unwrap()
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut rendered = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        rendered.push('\n');
        rendered.push_str(&inner.to_string());
        source = inner.source();
    }
    rendered
}

fn parse_failure(text: &str) -> String {
    match config::parse_instance(&path(), text) {
        Ok(value) => panic!("expected a failure, parsed {value:?}"),
        Err(error) => chain(&error),
    }
}

fn inject(base: &str, after: &str, line: &str) -> String {
    let mut out = String::new();
    let mut injected = false;
    for existing in base.lines() {
        out.push_str(existing);
        out.push('\n');
        if !injected && existing.trim() == after {
            out.push_str(line);
            out.push('\n');
            injected = true;
        }
    }
    assert!(injected, "{after} is not in the document");
    out
}

fn installed_instance() -> InstanceConfig {
    let mut config = config::parse_instance(&path(), MINIMAL).unwrap();
    config.launch.executable = ConfigPath::from_str(INSTALLED).unwrap();
    config
}

fn full_instance() -> InstanceConfig {
    let mut environment = BTreeMap::new();
    environment.insert(
        EnvVarName::from_str("MOZ_ENABLE_WAYLAND").unwrap(),
        "1".to_owned(),
    );
    InstanceConfig {
        schema_version: 1,
        windowing: Windowing::Wayland,
        gpu: true,
        audio: true,
        theme: true,
        launch: Launch {
            executable: ConfigPath::from_str("/usr/bin/pinta").unwrap(),
            flags: vec!["--ozone-platform=wayland".to_owned()],
            args: vec!["--new-window".to_owned()],
            environment,
        },
        network: Network {
            mode: NetworkMode::Isolated,
        },
        filesystem: Filesystem {
            read_write: vec![ConfigPath::from_str("~/Downloads").unwrap()],
            read_only: vec![ConfigPath::from_str("/usr/share/fonts").unwrap()],
        },
        portals: Portals {
            app_marker: true,
            grants: BTreeSet::from([Portal::FileChooser, Portal::Settings]),
        },
        dbus: Dbus {
            session: BusPolicy {
                own: vec![OwnPattern::from_str("org.mozilla.firefox.*").unwrap()],
                talk: vec![BusName::from_str("org.freedesktop.Notifications").unwrap()],
                call: vec![CallRule {
                    name: BusName::from_str("org.freedesktop.Notifications").unwrap(),
                    interface: InterfaceName::from_str("org.freedesktop.Notifications").unwrap(),
                    member: Some(MemberName::from_str("Notify").unwrap()),
                    object_path: Some(ObjectPathPattern::Exact(
                        ObjectPath::from_str("/org/freedesktop/Notifications").unwrap(),
                    )),
                }],
                broadcast: vec![BroadcastRule {
                    name: BusName::from_str("org.freedesktop.Notifications").unwrap(),
                    interface: InterfaceName::from_str("org.freedesktop.Notifications").unwrap(),
                    member: Some(MemberName::from_str("ActionInvoked").unwrap()),
                    object_path: ObjectPathPattern::Subtree(
                        ObjectPath::from_str("/org/freedesktop/Notifications").unwrap(),
                    ),
                }],
            },
            system: BusPolicy {
                own: Vec::new(),
                talk: vec![BusName::from_str("org.freedesktop.UPower").unwrap()],
                call: Vec::new(),
                broadcast: Vec::new(),
            },
        },
        desktop: Desktop {
            generate: true,
            autostart: true,
            shadow_source: true,
            source: Some(ConfigPath::from_str("/usr/share/applications/pinta.desktop").unwrap()),
            name: Some("Pinta at home".to_owned()),
        },
        preset: Some(PresetProvenance {
            name: PresetName::parse("pinta").unwrap(),
            version: 1,
            source_hash: ContentHash::of_bytes(b"pinta"),
            applied_at: Timestamp::from_secs(1_700_000_000),
        }),
    }
}

#[test]
fn unknown_key_rejected_in_every_table() {
    let cases = [
        ("top level", "schema_version = 1"),
        ("launch", "[launch]"),
        ("network", "[network]"),
        ("filesystem", "[filesystem]"),
        ("portals", "[portals]"),
        ("dbus", "[dbus]"),
        ("dbus.session", "[dbus.session]"),
        ("dbus.session.call", "[[dbus.session.call]]"),
        ("dbus.session.broadcast", "[[dbus.session.broadcast]]"),
        ("desktop", "[desktop]"),
        ("preset", "[preset]"),
    ];
    for (label, header) in cases {
        let text = inject(EVERY_TABLE, header, "bogus = 1");
        let rendered = parse_failure(&text);
        assert!(rendered.contains("bogus"), "{label}: {rendered}");
        assert!(rendered.contains("line"), "{label}: {rendered}");
    }
    config::parse_instance(&path(), EVERY_TABLE).unwrap();
}

#[test]
fn unknown_enum_variant_rejected() {
    for (find, replace) in [
        ("windowing = \"wayland\"", "windowing = \"mir\""),
        ("mode = \"full\"", "mode = \"bridge\""),
        ("grants = [\"file_chooser\"]", "grants = [\"wifi\"]"),
    ] {
        let text = EVERY_TABLE.replace(find, replace);
        let rendered = parse_failure(&text);
        assert!(rendered.contains("line"), "{rendered}");
    }
}

#[test]
fn missing_schema_version_rejected() {
    let text = MINIMAL.replace("schema_version = 1\n", "");
    let outcome = config::parse_instance(&path(), &text);
    assert!(
        matches!(outcome, Err(SchemaError::VersionMissing { .. })),
        "{outcome:?}"
    );
    let rendered = chain(&outcome.unwrap_err());
    assert!(rendered.contains("instance.toml"), "{rendered}");
}

#[test]
fn newer_schema_version_rejected() {
    let text = MINIMAL.replace("schema_version = 1", "schema_version = 2");
    let outcome = config::parse_instance(&path(), &text);
    assert!(
        matches!(
            outcome,
            Err(SchemaError::VersionTooNew {
                found: 2,
                supported: 1,
                ..
            })
        ),
        "{outcome:?}"
    );

    let with_future_keys = format!("{text}from_the_future = true\n");
    let outcome = config::parse_instance(&path(), &with_future_keys);
    assert!(
        matches!(outcome, Err(SchemaError::VersionTooNew { .. })),
        "{outcome:?}"
    );
    assert!(!chain(&outcome.unwrap_err()).contains("from_the_future"));
}

#[test]
fn zero_schema_version_rejected() {
    let text = MINIMAL.replace("schema_version = 1", "schema_version = 0");
    let outcome = config::parse_instance(&path(), &text);
    assert!(
        matches!(outcome, Err(SchemaError::VersionInvalid { found: 0, .. })),
        "{outcome:?}"
    );
}

#[test]
fn minimal_instance_round_trip() {
    let parsed = config::parse_instance(&path(), MINIMAL).unwrap();
    let rendered = config::render(&parsed).unwrap();
    let reparsed = config::parse_instance(&path(), &rendered).unwrap();
    assert_eq!(parsed, reparsed);
    assert_eq!(rendered, MINIMAL);
}

#[test]
fn full_instance_round_trip() {
    let value = full_instance();
    let rendered = config::render(&value).unwrap();
    let reparsed = config::parse_instance(&path(), &rendered).unwrap();
    assert_eq!(value, reparsed);
}

#[test]
fn preset_table_absent_and_present() {
    let without = config::parse_instance(&path(), MINIMAL).unwrap();
    assert!(without.preset.is_none());
    let with = config::parse_instance(&path(), EVERY_TABLE).unwrap();
    assert!(with.preset.is_some());

    let preset_text = format!(
        "{MINIMAL}\n[preset]\nname = \"pinta\"\nversion = 1\ndisplay_name = \"Pinta\"\nsummary = \"Image editor\"\n"
    );
    let preset: PresetFile = config::parse(&path(), &preset_text, PRESET_SCHEMA_VERSION).unwrap();
    assert_eq!(
        preset.preset,
        Some(PresetDefinition {
            name: PresetName::parse("pinta").unwrap(),
            version: 1,
            display_name: "Pinta".to_owned(),
            summary: "Image editor".to_owned(),
            executable_candidates: Vec::new(),
            desktop_candidates: Vec::new(),
            uncertain: Vec::new(),
        })
    );
    let bare: PresetFile = config::parse(&path(), MINIMAL, PRESET_SCHEMA_VERSION).unwrap();
    assert!(bare.preset.is_none());
}

#[test]
fn android_studio_config_parses() {
    let parsed = config::parse_instance(&path(), ANDROID_STUDIO).unwrap();
    assert_eq!(parsed.windowing, Windowing::Wayland);
    assert!(parsed.gpu);
    assert!(parsed.audio);
    assert_eq!(parsed.launch.executable.as_str(), "/usr/bin/android-studio");
    assert_eq!(parsed.network.mode, NetworkMode::Full);
    assert_eq!(
        parsed
            .filesystem
            .read_write
            .iter()
            .map(ConfigPath::as_str)
            .collect::<Vec<_>>(),
        ["~/Downloads", "~/Code"]
    );
    assert_eq!(
        parsed.portals.grants,
        BTreeSet::from([Portal::FileChooser, Portal::OpenUri, Portal::Settings])
    );
    assert_eq!(
        parsed
            .dbus
            .session
            .talk
            .iter()
            .map(BusName::as_str)
            .collect::<Vec<_>>(),
        [
            "org.freedesktop.Notifications",
            "org.kde.StatusNotifierWatcher"
        ]
    );
    assert!(parsed.desktop.generate);
    assert!(parsed.desktop.shadow_source);
    assert_eq!(
        parsed.desktop.source.as_ref().map(ConfigPath::as_str),
        Some("/usr/share/applications/android-studio.desktop")
    );
}

#[test]
fn serialised_text_keeps_tables_after_scalars() {
    let rendered = config::render(&full_instance()).unwrap();
    let last_scalar = rendered.find("audio = true").unwrap();
    let launch = rendered.find("[launch]").unwrap();
    assert!(last_scalar < launch, "{rendered}");

    let talk = rendered.find("talk = [").unwrap();
    let call = rendered.find("[[dbus.session.call]]").unwrap();
    let broadcast = rendered.find("[[dbus.session.broadcast]]").unwrap();
    assert!(talk < call, "{rendered}");
    assert!(call < broadcast, "{rendered}");

    let reparsed = config::parse_instance(&path(), &rendered).unwrap();
    assert_eq!(reparsed, full_instance());
}

#[test]
fn invalid_value_error_carries_location() {
    let cases = [
        ("executable = \"/usr/bin/pinta\"", "executable = \"pinta\""),
        (
            "talk = [\"org.freedesktop.Notifications\"]",
            "talk = [\"org.freedesktop.portal-x.*\"]",
        ),
        (
            "interface = \"org.freedesktop.Notifications\"",
            "interface = \"org.freedesktop.Notifications.*\"",
        ),
        (
            "object_path = \"/org/freedesktop/Notifications\"",
            "object_path = \"org/freedesktop/Notifications\"",
        ),
    ];
    for (find, replace) in cases {
        let text = EVERY_TABLE.replace(find, replace);
        let rendered = parse_failure(&text);
        assert!(rendered.contains("line"), "{replace}: {rendered}");
    }

    let with_environment = EVERY_TABLE.replace(
        "flags = [\"--ozone-platform=wayland\"]",
        "flags = []\n\n[launch.environment]\n\"1BAD\" = \"x\"",
    );
    let rendered = parse_failure(&with_environment);
    assert!(rendered.contains("line"), "{rendered}");

    let with_own = EVERY_TABLE.replace(
        "talk = [\"org.freedesktop.Notifications\"]",
        "own = [\"org.mozilla.*\"]",
    );
    let rendered = parse_failure(&with_own);
    assert!(rendered.contains("line"), "{rendered}");
}

#[test]
fn tilde_alone_is_rejected_at_parse_time() {
    let text = EVERY_TABLE.replace("read_write = [\"~/Downloads\"]", "read_write = [\"~\"]");
    let rendered = parse_failure(&text);
    assert!(rendered.contains("\"~\""), "{rendered}");
    assert!(rendered.contains("line"), "{rendered}");
}

#[test]
fn validate_rejects_host_home_bind() {
    let paths = paths();
    for entry in ["/", "/home/dev"] {
        let mut config = config::parse_instance(&path(), MINIMAL).unwrap();
        config.filesystem.read_write = vec![ConfigPath::from_str(entry).unwrap()];
        let issues = config.validate(&paths).unwrap_err();
        assert!(
            issues
                .iter()
                .any(|issue| issue.field == "filesystem.read_write"),
            "{issues:?}"
        );
        assert!(
            issues.iter().all(|issue| issue.remedy.is_some()),
            "{issues:?}"
        );
    }

    let mut config = config::parse_instance(&path(), MINIMAL).unwrap();
    config.filesystem.read_only =
        vec![ConfigPath::from_str("/home/dev/.local/share/wrappings/instances/other").unwrap()];
    let issues = config.validate(&paths).unwrap_err();
    assert!(
        issues.iter().any(|issue| issue
            .message
            .contains("inside the wrappings instances directory")),
        "{issues:?}"
    );
}

#[test]
fn validate_rejects_portal_bus_by_hand() {
    let paths = paths();
    let portal_bus = BusName::from_str("org.freedesktop.portal.Desktop").unwrap();
    let portal_interface = InterfaceName::from_str("org.freedesktop.portal.FileChooser").unwrap();
    let notifications = BusName::from_str("org.freedesktop.Notifications").unwrap();
    let object_path =
        ObjectPathPattern::Exact(ObjectPath::from_str("/org/freedesktop/portal/desktop").unwrap());

    let mut own = installed_instance();
    own.dbus.session.own = vec![OwnPattern::from_str("org.freedesktop.portal.Desktop").unwrap()];
    let mut talk = installed_instance();
    talk.dbus.session.talk = vec![portal_bus.clone()];
    let mut call = installed_instance();
    call.dbus.session.call = vec![CallRule {
        name: portal_bus.clone(),
        interface: portal_interface.clone(),
        member: None,
        object_path: Some(object_path.clone()),
    }];
    let mut broadcast = installed_instance();
    broadcast.dbus.session.broadcast = vec![BroadcastRule {
        name: portal_bus,
        interface: portal_interface.clone(),
        member: None,
        object_path: object_path.clone(),
    }];
    let mut interface_only = installed_instance();
    interface_only.dbus.system.call = vec![CallRule {
        name: notifications,
        interface: portal_interface,
        member: None,
        object_path: Some(object_path),
    }];

    for (label, config) in [
        ("own", own),
        ("talk", talk),
        ("call", call),
        ("broadcast", broadcast),
        ("interface", interface_only),
    ] {
        let issues = config.validate(&paths).unwrap_err();
        assert_eq!(issues.len(), 1, "{label}: {issues:?}");
        assert_eq!(
            issues[0].remedy.as_deref(),
            Some("grant portal access through portals.grants"),
            "{label}"
        );
        assert!(issues[0].field.starts_with("dbus."), "{label}");
    }
}

#[test]
fn validate_reports_all_issues() {
    let paths = paths();
    let mut config = installed_instance();
    config.filesystem.read_write = vec![ConfigPath::from_str("/home/dev").unwrap()];
    config.desktop.autostart = true;
    config.desktop.shadow_source = true;
    let issues = config.validate(&paths).unwrap_err();
    assert_eq!(issues.len(), 3, "{issues:?}");
    let fields: Vec<&str> = issues.iter().map(|issue| issue.field).collect();
    assert!(fields.contains(&"filesystem.read_write"), "{fields:?}");
    assert!(fields.contains(&"desktop.autostart"), "{fields:?}");
    assert!(fields.contains(&"desktop.shadow_source"), "{fields:?}");
}

#[test]
fn changed_sections_detects_each_section() {
    let base = full_instance();
    assert!(changed_sections(&base, &base).is_empty());

    let mut windowing = base.clone();
    windowing.windowing = Windowing::None;
    let mut gpu = base.clone();
    gpu.gpu = false;
    let mut audio = base.clone();
    audio.audio = false;
    let mut launch = base.clone();
    launch.launch.flags.clear();
    let mut network = base.clone();
    network.network.mode = NetworkMode::Full;
    let mut filesystem = base.clone();
    filesystem.filesystem.read_only.clear();
    let mut portals = base.clone();
    portals.portals.app_marker = false;
    let mut dbus = base.clone();
    dbus.dbus.system.talk.clear();
    let mut desktop = base.clone();
    desktop.desktop.autostart = false;

    let cases = [
        (windowing, ConfigSection::Windowing),
        (gpu, ConfigSection::Gpu),
        (audio, ConfigSection::Audio),
        (launch, ConfigSection::Launch),
        (network, ConfigSection::Network),
        (filesystem, ConfigSection::Filesystem),
        (portals, ConfigSection::Portals),
        (dbus, ConfigSection::Dbus),
        (desktop, ConfigSection::Desktop),
    ];
    for (changed, expected) in cases {
        assert_eq!(
            changed_sections(&base, &changed),
            BTreeSet::from([expected]),
            "{expected:?}"
        );
    }

    let mut version_only = base.clone();
    version_only.schema_version = 99;
    version_only.preset = None;
    assert!(changed_sections(&base, &version_only).is_empty());

    assert!(ConfigSection::Desktop.applies_live());
    for section in [
        ConfigSection::Windowing,
        ConfigSection::Gpu,
        ConfigSection::Audio,
        ConfigSection::Launch,
        ConfigSection::Network,
        ConfigSection::Filesystem,
        ConfigSection::Portals,
        ConfigSection::Dbus,
    ] {
        assert!(!section.applies_live(), "{section:?}");
    }
}

fn portals_with(grants: BTreeSet<Portal>) -> Portals {
    Portals {
        app_marker: false,
        grants,
    }
}

#[test]
fn portal_rules_pair_calls_with_broadcasts() {
    assert_eq!(Portal::ALL.len(), 13);
    let response = MemberName::from_str("Response").unwrap();

    for bits in 1u32..(1 << 13) {
        let grants: BTreeSet<Portal> = Portal::ALL
            .iter()
            .enumerate()
            .filter(|(index, _)| bits & (1 << index) != 0)
            .map(|(_, grant)| *grant)
            .collect();
        let rules = portals_with(grants.clone()).rules();
        assert!(!rules.calls.is_empty(), "{grants:?}");
        assert!(!rules.broadcasts.is_empty(), "{grants:?}");
        assert!(
            rules.broadcasts.iter().any(|rule| {
                rule.interface.as_str() == "org.freedesktop.portal.Request"
                    && rule.member.as_ref() == Some(&response)
                    && rule.object_path.is_subtree()
                    && rule.object_path.path().as_str() == PORTAL_REQUEST_SUBTREE
            }),
            "{grants:?}"
        );
        for grant in &grants {
            assert!(
                rules
                    .calls
                    .iter()
                    .any(|rule| rule.interface == grant.interface()),
                "{grant:?}"
            );
        }
    }

    let empty = portals_with(BTreeSet::new()).rules();
    assert!(empty.calls.is_empty());
    assert!(empty.broadcasts.is_empty());
}

#[test]
fn portal_rules_have_no_wildcard_outside_a_path() {
    let rules = portals_with(BTreeSet::from_iter(Portal::ALL.iter().copied())).rules();
    let mut subtrees = Vec::new();
    for (name, interface, member, object_path) in rules
        .calls
        .iter()
        .map(|rule| {
            (
                &rule.name,
                &rule.interface,
                &rule.member,
                rule.object_path.clone(),
            )
        })
        .chain(rules.broadcasts.iter().map(|rule| {
            (
                &rule.name,
                &rule.interface,
                &rule.member,
                Some(rule.object_path.clone()),
            )
        }))
    {
        assert!(!name.as_str().contains('*'), "{name}");
        assert!(!interface.as_str().contains('*'), "{interface}");
        assert_eq!(BusName::from_str(name.as_str()).unwrap(), *name);
        assert_eq!(
            InterfaceName::from_str(interface.as_str()).unwrap(),
            *interface
        );
        if let Some(member) = member {
            assert_eq!(MemberName::from_str(member.as_str()).unwrap(), *member);
        }
        if let Some(pattern) = object_path
            && pattern.is_subtree()
        {
            subtrees.push(pattern.path().as_str().to_owned());
        }
    }
    subtrees.sort();
    subtrees.dedup();
    assert_eq!(subtrees, [PORTAL_REQUEST_SUBTREE, PORTAL_SESSION_SUBTREE]);
}

#[test]
fn portal_rules_close_requests_on_a_subtree() {
    let rules = portals_with(BTreeSet::from([Portal::FileChooser])).rules();
    let close = MemberName::from_str("Close").unwrap();
    for (interface, subtree) in [
        ("org.freedesktop.portal.Request", PORTAL_REQUEST_SUBTREE),
        ("org.freedesktop.portal.Session", PORTAL_SESSION_SUBTREE),
    ] {
        let rule = rules
            .calls
            .iter()
            .find(|rule| rule.interface.as_str() == interface)
            .unwrap_or_else(|| panic!("no call rule for {interface}"));
        assert_eq!(rule.member.as_ref(), Some(&close));
        let pattern = rule.object_path.as_ref().unwrap();
        assert!(pattern.is_subtree(), "{interface}");
        assert_eq!(pattern.path().as_str(), subtree);
    }
}

#[test]
fn call_rule_accepts_both_path_forms() {
    let text = EVERY_TABLE.replace(
        "[[dbus.session.call]]\nname = \"org.freedesktop.Notifications\"\ninterface = \"org.freedesktop.Notifications\"\n",
        "[[dbus.session.call]]\nname = \"org.freedesktop.Notifications\"\ninterface = \"org.freedesktop.Notifications\"\nobject_path = \"/org/freedesktop/Notifications\"\n\n[[dbus.session.call]]\nname = \"org.freedesktop.Notifications\"\ninterface = \"org.freedesktop.Notifications\"\nobject_path = \"/org/freedesktop/portal/desktop/request/*\"\n",
    );
    let parsed = config::parse_instance(&path(), &text).unwrap();
    let patterns: Vec<&ObjectPathPattern> = parsed
        .dbus
        .session
        .call
        .iter()
        .filter_map(|rule| rule.object_path.as_ref())
        .collect();
    assert_eq!(patterns.len(), 2);
    assert!(!patterns[0].is_subtree());
    assert!(patterns[1].is_subtree());

    let rendered = config::render(&parsed).unwrap();
    assert!(
        rendered.contains("object_path = \"/org/freedesktop/portal/desktop/request/*\""),
        "{rendered}"
    );
    assert_eq!(config::parse_instance(&path(), &rendered).unwrap(), parsed);
}

#[test]
fn parse_names_the_file_it_could_not_read() {
    let outcome = config::parse_instance(Path::new("/tmp/broken.toml"), "not toml at all");
    let error = outcome.unwrap_err();
    assert!(error.to_string().contains("/tmp/broken.toml"), "{error}");
}

const STATE: &str = r#"schema_version = 1

[pending]
since = 17
sections = ["Desktop"]

[[degraded]]
at = 18
kind = "missing_path"
detail = "/home/dev/Downloads"

[[shadowed]]
original_path = "/usr/share/applications/pinta.desktop"
masking_path = "/home/dev/.local/share/applications/pinta.desktop"
written_at = 19
"#;

#[test]
fn unknown_key_rejected_in_state() {
    for header in [
        "schema_version = 1",
        "[pending]",
        "[[degraded]]",
        "[[shadowed]]",
    ] {
        let text = inject(STATE, header, "bogus = 1");
        let error = wrappings_core::state::parse(Path::new("state.toml"), &text).unwrap_err();
        let rendered = chain(&error);
        assert!(rendered.contains("bogus"), "{header}: {rendered}");
        assert!(rendered.contains("line"), "{header}: {rendered}");
    }
    wrappings_core::state::parse(Path::new("state.toml"), STATE).unwrap();
}

#[test]
fn state_round_trips() {
    let parsed = wrappings_core::state::parse(Path::new("state.toml"), STATE).unwrap();
    let rendered = wrappings_core::state::render(&parsed).unwrap();
    assert_eq!(rendered, STATE);
}

#[test]
fn format_versions_are_independent() {
    assert_eq!(config::CONFIG_SCHEMA_VERSION, 1);
    assert_eq!(STATE_SCHEMA_VERSION, 2);
    assert_eq!(PRESET_SCHEMA_VERSION, 1);

    let newer_state = STATE.replace("schema_version = 1", "schema_version = 3");
    assert!(
        config::probe_version(Path::new("state.toml"), &newer_state, STATE_SCHEMA_VERSION).unwrap()
            > STATE_SCHEMA_VERSION
    );
    config::parse_instance(&path(), MINIMAL).unwrap();
}

#[test]
fn degraded_kind_preserves_unknown_value() {
    let text = STATE.replace("kind = \"missing_path\"", "kind = \"future_cause\"");
    let parsed = wrappings_core::state::parse(Path::new("state.toml"), &text).unwrap();
    assert_eq!(
        parsed.degraded[0].kind,
        DegradedKind::Other("future_cause".to_owned())
    );
    assert_eq!(wrappings_core::state::render(&parsed).unwrap(), text);
}

#[test]
fn degraded_kind_other_rejects_bad_shape() {
    for bad in ["", "missing_path ", "Missing_Path", "9x", "a-b"] {
        let text = STATE.replace("kind = \"missing_path\"", &format!("kind = \"{bad}\""));
        let outcome = wrappings_core::state::parse(Path::new("state.toml"), &text);
        assert!(outcome.is_err(), "{bad:?} was accepted");
    }
}

#[test]
fn adoption_record_round_trips() {
    let mut state = InstanceState {
        adopted_from: Some(AdoptionRecord {
            source: PathBuf::from("/home/dev/.local/share/bubblejail/instances/brave"),
            source_kind: AdoptionKind::Bubblejail,
            adopted_at: Timestamp::from_secs(20),
        }),
        ..InstanceState::default()
    };
    state.degraded.push(DegradedItem {
        at: Timestamp::from_secs(21),
        kind: DegradedKind::ProxyUnavailable,
        detail: "xdg-dbus-proxy is not installed".to_owned(),
    });
    let rendered = wrappings_core::state::render(&state).unwrap();
    let reparsed = wrappings_core::state::parse(Path::new("state.toml"), &rendered).unwrap();
    assert_eq!(reparsed, state);
}
