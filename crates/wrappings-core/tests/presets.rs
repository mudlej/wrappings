#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::collections::BTreeSet;

use support::TestEnv;
use wrappings_core::config::{NetworkMode, Portal, Windowing};
use wrappings_core::preset::{BUILTIN, BuiltinPreset, PresetFile, instantiate};
use wrappings_core::value::{ContentHash, Timestamp};

fn parsed(builtin: &BuiltinPreset) -> PresetFile {
    toml::from_str(builtin.content).unwrap_or_else(|error| {
        panic!(
            "{} v{} does not parse, {error}",
            builtin.name, builtin.version
        )
    })
}

fn instance(builtin: &BuiltinPreset) -> wrappings_core::config::InstanceConfig {
    let file = parsed(builtin);
    let hash = ContentHash::of_bytes(builtin.content.as_bytes());
    instantiate(&file, &hash, Timestamp::from_secs(1))
        .unwrap_or_else(|| panic!("{} carries no preset table", builtin.name))
}

#[test]
fn every_builtin_preset_parses() {
    assert_eq!(BUILTIN.len(), 8, "the set changed size");
    let mut seen = BTreeSet::new();
    for builtin in BUILTIN {
        let file = parsed(builtin);
        let definition = file
            .preset
            .as_ref()
            .unwrap_or_else(|| panic!("{} has no preset table", builtin.name));
        assert_eq!(definition.name.as_str(), builtin.name);
        assert_eq!(definition.version, builtin.version);
        assert!(
            seen.insert(builtin.name),
            "{} appears twice in BUILTIN",
            builtin.name
        );
        assert!(!definition.display_name.is_empty(), "{}", builtin.name);
        assert!(!definition.summary.is_empty(), "{}", builtin.name);
    }
}

#[test]
fn every_preset_creates_a_valid_instance() {
    let env = TestEnv::new();
    let paths = env.paths();
    for builtin in BUILTIN {
        let config = instance(builtin);
        let issues = config.validate_values();
        assert!(issues.is_empty(), "{} {issues:?}", builtin.name);
        let name = wrappings_core::name::InstanceName::parse(builtin.name).unwrap();
        let created = env.store().create(&name, &config);
        assert!(created.is_ok(), "{} {:?}", builtin.name, created.err());
        let reloaded = env.store().load(&name).unwrap();
        assert_eq!(reloaded.config, config, "{}", builtin.name);
        let structural = config
            .validate(&paths)
            .err()
            .unwrap_or_default()
            .into_iter()
            .filter(|issue| issue.field != "launch.executable")
            .collect::<Vec<_>>();
        assert!(structural.is_empty(), "{} {structural:?}", builtin.name);
    }
}

#[test]
fn every_preset_names_at_least_one_candidate() {
    for builtin in BUILTIN {
        let file = parsed(builtin);
        let definition = file.preset.unwrap();
        let paths: Vec<String> = std::iter::once(file.launch.executable.as_str().to_owned())
            .chain(
                definition
                    .executable_candidates
                    .iter()
                    .map(|candidate| candidate.as_str().to_owned()),
            )
            .collect();
        assert!(
            paths.len() > 1,
            "{} names only one executable path, so one packaging choice makes it uninstantiable",
            builtin.name
        );
        for path in &paths {
            assert!(path.starts_with('/'), "{} names {path}", builtin.name);
        }
    }
}

#[test]
fn every_preset_uses_wayland() {
    for builtin in BUILTIN {
        let file = parsed(builtin);
        assert_eq!(
            file.windowing,
            Windowing::Wayland,
            "{} does not run under wayland alone",
            builtin.name
        );
    }
}

#[test]
fn audio_presets_are_the_ones_that_make_sound() {
    let expected: BTreeSet<&str> = [
        "brave",
        "waterfox",
        "mullvad-browser",
        "freetube",
        "obsidian",
    ]
    .into_iter()
    .collect();
    let carrying: BTreeSet<&str> = BUILTIN
        .iter()
        .filter(|builtin| parsed(builtin).audio)
        .map(|builtin| builtin.name)
        .collect();
    assert_eq!(
        carrying, expected,
        "the set carrying audio, and with it the microphone, changed"
    );
}

#[test]
fn owned_names_are_exact_or_prefixed() {
    let mut owners = 0;
    for builtin in BUILTIN {
        let file = parsed(builtin);
        for own in &file.dbus.session.own {
            owners += 1;
            let prefix = own.prefix();
            assert!(
                prefix.split('.').count() >= 3,
                "{} owns {own}, which is a namespace",
                builtin.name
            );
            assert!(
                !prefix.starts_with("org.freedesktop."),
                "{} owns {own} inside org.freedesktop",
                builtin.name
            );
        }
        assert!(
            file.dbus.system.own.is_empty(),
            "{} owns a name on the system bus",
            builtin.name
        );
    }
    assert!(
        owners > 0,
        "no preset owns anything, so nothing was checked"
    );
}

#[test]
fn every_grant_exists_in_the_enum() {
    let mut granted: BTreeSet<Portal> = BTreeSet::new();
    for builtin in BUILTIN {
        let file = parsed(builtin);
        for grant in &file.portals.grants {
            granted.insert(*grant);
        }
        for wanted in [Portal::FileChooser, Portal::OpenUri, Portal::Settings] {
            assert!(
                file.portals.grants.contains(&wanted),
                "{} does not grant {wanted:?}",
                builtin.name
            );
        }
        assert!(
            !file.portals.grants.contains(&Portal::Camera),
            "{} grants the camera",
            builtin.name
        );
        let browser = ["brave", "waterfox", "mullvad-browser"].contains(&builtin.name);
        assert_eq!(
            file.portals.grants.contains(&Portal::ScreenCast),
            browser,
            "{} has the wrong screen sharing grant",
            builtin.name
        );
    }
    assert!(granted.contains(&Portal::Print));
    assert!(granted.contains(&Portal::Inhibit));
    assert_eq!(
        wrappings_core::config::CONFIG_SCHEMA_VERSION,
        1,
        "the presets needed a schema the enum does not have"
    );
}

#[test]
fn keepassxc_owns_nothing_and_has_no_network() {
    let builtin = BUILTIN
        .iter()
        .find(|builtin| builtin.name == "keepassxc")
        .unwrap();
    let file = parsed(builtin);
    assert!(
        file.dbus.session.own.is_empty(),
        "keepassxc owns {:?}, which makes it a credential server",
        file.dbus.session.own
    );
    assert!(
        !file
            .dbus
            .session
            .talk
            .iter()
            .any(|name| name.as_str() == "org.freedesktop.secrets"),
        "keepassxc talks to the secret service"
    );
    assert_eq!(file.network.mode, NetworkMode::None);
    assert!(!file.audio);
}

#[test]
fn bruno_has_full_network() {
    let builtin = BUILTIN
        .iter()
        .find(|builtin| builtin.name == "bruno")
        .unwrap();
    assert_eq!(
        parsed(builtin).network.mode,
        NetworkMode::Full,
        "bruno cannot reach the loopback services it exists to call"
    );
    for browser in ["brave", "waterfox", "mullvad-browser", "freetube"] {
        let builtin = BUILTIN
            .iter()
            .find(|builtin| builtin.name == browser)
            .unwrap();
        assert_eq!(
            parsed(builtin).network.mode,
            NetworkMode::Isolated,
            "{browser} can reach the loopback interface"
        );
    }
}

#[test]
fn syncing_writes_every_preset_and_leaves_a_user_edit_alone() {
    let env = TestEnv::new();
    let paths = env.paths();
    let report = wrappings_core::preset::sync(&paths, BUILTIN).unwrap();
    assert_eq!(report.written.len(), BUILTIN.len());
    let listed = wrappings_core::preset::list(&paths).unwrap();
    assert_eq!(listed.len(), BUILTIN.len());

    let edited = paths.preset_file(
        &wrappings_core::name::PresetName::parse("brave").unwrap(),
        2,
    );
    let mine = std::fs::read_to_string(&edited)
        .unwrap()
        .replace("Brave", "My Brave");
    std::fs::write(&edited, &mine).unwrap();
    let before = std::fs::metadata(&edited).unwrap().modified().unwrap();

    let again = wrappings_core::preset::sync(&paths, BUILTIN).unwrap();
    assert!(again.written.is_empty(), "{:?}", again.written);
    assert_eq!(again.already_present.len(), BUILTIN.len());
    assert_eq!(std::fs::read_to_string(&edited).unwrap(), mine);
    assert_eq!(
        std::fs::metadata(&edited).unwrap().modified().unwrap(),
        before
    );
}
