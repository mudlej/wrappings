#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};

use wrappings_core::desktop::{self, Note, Request, Source};
use wrappings_core::entry::Entry;
use wrappings_core::name::InstanceName;
use wrappings_core::portal::PortalIdentity;

const PROGRAM: &str = "/usr/local/bin/wrappings";

fn fixture(name: &str) -> Source {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/entries")
        .join(name);
    Source::read(&path).unwrap_or_else(|error| panic!("{}, {error}", path.display()))
}

fn installed(name: &str) -> Option<Source> {
    let path = PathBuf::from("/usr/share/applications").join(name);
    Source::read(&path).ok()
}

fn derived(source: Option<&Source>, instance: &str, autostart: bool) -> desktop::Derivation {
    let name = InstanceName::parse(instance).unwrap();
    let identity = PortalIdentity::for_instance(&name);
    desktop::derive(&Request {
        name: &name,
        identity: &identity,
        program: Path::new(PROGRAM),
        source,
        autostart,
        title: None,
    })
    .unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn the_canonical_brave_entry_derives_exactly() {
    let source = fixture("brave.desktop");
    let generated = derived(Some(&source), "brave", false);
    let expected = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/entries/brave.expected"),
    )
    .unwrap();
    assert_eq!(generated.text, expected);
}

#[test]
fn the_five_keys_are_removed() {
    let source = fixture("brave.desktop");
    let generated = derived(Some(&source), "brave", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    for key in ["TryExec", "DBusActivatable", "Path", "X-Flatpak"] {
        assert!(
            source.text.contains(&format!("\n{key}=")),
            "{key} is not in the fixture, so removing it proves nothing"
        );
        assert_eq!(
            parsed.value("Desktop Entry", key),
            None,
            "{key} survived derivation"
        );
    }
    assert_eq!(
        parsed.value("Desktop Entry", "Exec"),
        Some("/usr/local/bin/wrappings run brave %U")
    );
}

#[test]
fn x_flatpak_renamed_from_survives() {
    let source = fixture("brave.desktop");
    let generated = derived(Some(&source), "brave", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    assert_eq!(
        parsed.value("Desktop Entry", "X-Flatpak-RenamedFrom"),
        Some("brave-browser.desktop")
    );
}

#[test]
fn every_action_is_rewritten() {
    let source = fixture("brave.desktop");
    let generated = derived(Some(&source), "brave", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    assert_eq!(parsed.action_groups().len(), 2);
    for (group, flags) in [
        ("Desktop Action new-window", "--new-window %U"),
        ("Desktop Action new-private-window", "--incognito %U"),
    ] {
        assert_eq!(
            parsed.value(group, "Exec"),
            Some(format!("/usr/local/bin/wrappings run brave {flags}").as_str()),
            "{group}"
        );
    }
    assert!(
        !generated.text.contains("/usr/bin/brave"),
        "an unsandboxed command survived, {}",
        generated.text
    );
}

#[test]
fn an_unlisted_action_group_is_rewritten_too() {
    let source = fixture("actions.desktop");
    let generated = derived(Some(&source), "demo", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    assert_eq!(
        parsed.value("Desktop Action unlisted", "Exec"),
        Some("/usr/local/bin/wrappings run demo --unlisted")
    );
    assert!(
        !generated.text.contains("/usr/bin/tool"),
        "{}",
        generated.text
    );
}

#[test]
fn an_action_without_exec_is_kept_and_reported() {
    let source = fixture("actions.desktop");
    let generated = derived(Some(&source), "demo", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    assert!(parsed.has_group("Desktop Action two"));
    assert_eq!(parsed.value("Desktop Action two", "Exec"), None);
    assert_eq!(
        parsed.list("Desktop Entry", "Actions"),
        ["one", "two", "three"]
    );
    assert!(
        generated
            .notes
            .contains(&Note::ActionWithoutExec("two".to_owned())),
        "{:?}",
        generated.notes
    );
}

#[test]
fn an_action_with_no_group_is_kept_and_reported() {
    let source = fixture("actions.desktop");
    let generated = derived(Some(&source), "demo", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    assert_eq!(
        parsed.list("Desktop Entry", "Actions"),
        ["one", "two", "three"]
    );
    assert!(
        generated
            .notes
            .contains(&Note::ActionWithoutGroup("three".to_owned())),
        "{:?}",
        generated.notes
    );
}

#[test]
fn the_flags_are_reported_and_never_copied() {
    let source = fixture("brave.desktop");
    let generated = derived(Some(&source), "brave", false);
    assert!(
        generated.notes.contains(&Note::Flags(vec![
            "--enable-features=UseOzonePlatform".to_owned(),
            "--ozone-platform=wayland".to_owned(),
        ])),
        "{:?}",
        generated.notes
    );
    assert!(!generated.text.contains("ozone"), "{}", generated.text);
}

#[test]
fn localised_keys_and_comments_survive() {
    let source = fixture("hostile.desktop");
    let generated = derived(Some(&source), "demo", false);
    let parsed = Entry::parse(&generated.text).unwrap();
    let keys: Vec<String> = parsed
        .keys("Desktop Entry")
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(keys.contains(&"Name[de]".to_owned()), "{keys:?}");
    assert!(keys.contains(&"Name[sr]".to_owned()), "{keys:?}");
    assert!(keys.contains(&"X-Unknown-Key".to_owned()), "{keys:?}");
    assert!(
        generated.text.contains("# a comment inside the group"),
        "{}",
        generated.text
    );
    assert!(
        generated.text.contains("Comment=quotes \" and backslashes"),
        "{}",
        generated.text
    );
}

#[test]
fn every_localised_key_of_a_real_entry_survives() {
    let Some(source) = installed("nvim.desktop") else {
        println!("nvim.desktop is not installed, this test is skipped");
        return;
    };
    let before = Entry::parse(&source.text).unwrap();
    let generated = derived(Some(&source), "nvim", false);
    let after = Entry::parse(&generated.text).unwrap();
    let localised: Vec<String> = before
        .keys("Desktop Entry")
        .iter()
        .filter(|key| key.locale.is_some())
        .map(ToString::to_string)
        .collect();
    assert!(localised.len() > 50, "{}", localised.len());
    for key in &localised {
        assert_eq!(
            after.value("Desktop Entry", key),
            before.value("Desktop Entry", key),
            "{key} was lost"
        );
    }
    assert_eq!(
        desktop::differences_between(&before, &after),
        ["Desktop Entry/Exec", "Desktop Entry/TryExec was removed"]
    );
}

#[test]
fn the_field_code_is_preserved() {
    for (fixture_name, instance, expected) in [
        ("brave.desktop", "brave", "%U"),
        ("actions.desktop", "demo", "%f"),
        ("hostile.desktop", "demo", "%U"),
    ] {
        let source = fixture(fixture_name);
        let generated = derived(Some(&source), instance, false);
        let parsed = Entry::parse(&generated.text).unwrap();
        assert_eq!(
            parsed.value("Desktop Entry", "Exec"),
            Some(format!("{PROGRAM} run {instance} {expected}").as_str()),
            "{fixture_name}"
        );
    }
}

#[test]
fn a_synthetic_entry_is_generated_without_a_source() {
    let generated = derived(None, "demo", false);
    assert_eq!(
        generated.text,
        "[Desktop Entry]\nType=Application\nName=demo\nExec=/usr/local/bin/wrappings run demo\nTerminal=false\nIcon=demo\n"
    );
    assert!(generated.notes.contains(&Note::Synthetic));
}

#[test]
fn autostart_strips_the_disabling_keys() {
    let source = fixture("autostartable.desktop");
    let generated = derived(Some(&source), "demo", true);
    let autostart = generated.autostart.unwrap();
    assert!(generated.text.contains("Hidden=true"), "{}", generated.text);
    assert!(!autostart.contains("Hidden"), "{autostart}");
    assert!(
        !autostart.contains("X-GNOME-Autostart-enabled"),
        "{autostart}"
    );
    assert!(autostart.contains("Exec=/usr/local/bin/wrappings run demo %f"));
}

#[test]
fn no_autostart_text_without_the_setting() {
    let source = fixture("autostartable.desktop");
    assert!(derived(Some(&source), "demo", false).autostart.is_none());
}

#[test]
fn a_source_that_does_not_parse_is_refused_with_its_line() {
    let name = InstanceName::parse("demo").unwrap();
    let identity = PortalIdentity::for_instance(&name);
    let source = Source {
        path: PathBuf::from("/usr/share/applications/broken.desktop"),
        text: "[Desktop Entry]\nName Demo\n".to_owned(),
    };
    let error = desktop::derive(&Request {
        name: &name,
        identity: &identity,
        program: Path::new(PROGRAM),
        source: Some(&source),
        autostart: false,
        title: None,
    })
    .unwrap_err();
    let reported = error.to_string();
    assert!(reported.contains("broken.desktop"), "{reported}");
    assert!(reported.contains("line 2"), "{reported}");
}

#[test]
fn the_mask_names_what_it_hides() {
    let text = desktop::mask_text("Brave Web Browser");
    assert_eq!(
        text,
        "[Desktop Entry]\nType=Application\nName=Brave Web Browser\nNoDisplay=true\nHidden=true\n"
    );
    let parsed = Entry::parse(&text).unwrap();
    assert_eq!(parsed.value("Desktop Entry", "Hidden"), Some("true"));
}

#[test]
fn a_source_already_in_the_applications_directory_cannot_be_masked() {
    let env = support::TestEnv::new();
    let paths = env.paths();
    let inside = paths.applications_dir().join("nvim.desktop");
    let outside = PathBuf::from("/usr/share/applications/nvim.desktop");
    assert!(desktop::mask_for(&paths, &inside).is_err());
    assert_eq!(
        desktop::mask_for(&paths, &outside).unwrap(),
        paths.applications_dir().join("nvim.desktop")
    );
}

#[test]
fn a_program_behind_env_is_found_and_its_variables_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let applications = root.path().join("share/applications");
    std::fs::create_dir_all(&applications).unwrap();
    std::fs::write(
        applications.join("studio.desktop"),
        "[Desktop Entry]\nType=Application\nName=Studio\nExec=env \"QT_QPA_PLATFORM=wayland;xcb\" studio %f\n",
    )
    .unwrap();
    std::fs::write(
        applications.join("other.desktop"),
        "[Desktop Entry]\nType=Application\nName=Other\nExec=/bin/sh -c something\n",
    )
    .unwrap();
    let paths = wrappings_core::paths::Paths::from_env(&wrappings_core::env::Env {
        home: Some(root.path().to_path_buf()),
        data_dirs: Some(vec![root.path().join("share")]),
        ..Default::default()
    })
    .unwrap();
    let complete = |program: &str| {
        let mut config =
            wrappings_core::config::InstanceConfig::desktop_application(program.parse().unwrap());
        wrappings_core::desktop::complete(&paths, &mut config);
        config
    };
    let studio = complete("/usr/bin/studio");
    assert!(studio.desktop.generate);
    assert_eq!(
        studio.launch.environment.values().collect::<Vec<_>>(),
        ["wayland;xcb"]
    );
    assert!(!complete("/bin/sh").desktop.generate);
}
