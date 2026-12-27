#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::str::FromStr;

use support::TestEnv;
use wrappings_core::config::{self, ConfigSection, Portal};
use wrappings_core::error::{Error, PresetError, SchemaError};
use wrappings_core::name::PresetName;
use wrappings_core::preset::{
    BUILTIN, BuiltinPreset, PRESET_SCHEMA_VERSION, PresetFile, divergence, instantiate,
    latest_version, list, load, sync,
};
use wrappings_core::value::{ConfigPath, ContentHash, Timestamp};

const NEXT: &str = r#"schema_version = 1
windowing = "wayland"

[launch]
executable = "/usr/bin/pdfarranger"

[preset]
name = "pdfarranger"
version = 3
display_name = "PDF Arranger"
summary = "Image editor"
"#;

fn pdfarranger() -> PresetName {
    PresetName::parse("pdfarranger").unwrap()
}

fn pdfarranger_builtin() -> &'static BuiltinPreset {
    BUILTIN
        .iter()
        .find(|builtin| builtin.name == "pdfarranger")
        .expect("pdfarranger is a built in preset")
}

fn every_other(name: &str) -> Vec<(PresetName, u32)> {
    BUILTIN
        .iter()
        .filter(|builtin| builtin.name != name)
        .map(|builtin| (PresetName::parse(builtin.name).unwrap(), builtin.version))
        .collect()
}

fn all_installed() -> Vec<(PresetName, u32)> {
    let mut all: Vec<(PresetName, u32)> = BUILTIN
        .iter()
        .map(|builtin| (PresetName::parse(builtin.name).unwrap(), builtin.version))
        .collect();
    all.sort();
    all
}

fn next_builtin() -> Vec<BuiltinPreset> {
    let mut builtins = BUILTIN.to_vec();
    builtins.push(BuiltinPreset {
        name: "pdfarranger",
        version: 3,
        content: NEXT,
    });
    builtins
}

#[test]
fn builtin_round_trip_is_byte_exact() {
    for builtin in BUILTIN {
        let path = std::path::PathBuf::from(format!("{}.v{}.toml", builtin.name, builtin.version));
        let parsed: PresetFile = config::parse(&path, builtin.content, PRESET_SCHEMA_VERSION)
            .unwrap_or_else(|error| panic!("{}: {error}", builtin.name));
        let rendered = config::render(&parsed).unwrap();
        assert_eq!(rendered, builtin.content, "{}", builtin.name);
    }
}

#[test]
fn builtin_metadata_matches_registry() {
    for builtin in BUILTIN {
        let path = std::path::PathBuf::from(format!("{}.v{}.toml", builtin.name, builtin.version));
        let parsed: PresetFile =
            config::parse(&path, builtin.content, PRESET_SCHEMA_VERSION).unwrap();
        let definition = parsed.preset.unwrap();
        assert_eq!(definition.name.as_str(), builtin.name);
        assert_eq!(definition.version, builtin.version);
    }
}

#[test]
fn full_preset_round_trip() {
    let env = TestEnv::new();
    let text = r#"schema_version = 1
windowing = "wayland"
gpu = true
audio = true

[launch]
executable = "/usr/bin/pdfarranger"
flags = ["--flag"]
args = ["--arg"]

[launch.environment]
MOZ_ENABLE_WAYLAND = "1"

[network]
mode = "isolated"

[filesystem]
read_write = ["~/Pictures"]
read_only = ["/usr/share/fonts"]

[portals]
app_marker = true
grants = ["file_chooser", "print"]

[dbus.session]
own = ["org.mozilla.firefox.*"]
talk = ["org.freedesktop.Notifications"]

[[dbus.session.call]]
name = "org.freedesktop.Notifications"
interface = "org.freedesktop.Notifications"
member = "Notify"
object_path = "/org/freedesktop/Notifications"

[[dbus.session.broadcast]]
name = "org.freedesktop.Notifications"
interface = "org.freedesktop.Notifications"
object_path = "/org/freedesktop/Notifications/*"

[desktop]
generate = true
autostart = true
shadow_source = true
source = "/usr/share/applications/pdfarranger.desktop"

[preset]
name = "pdfarranger"
version = 1
display_name = "PDF Arranger"
summary = "Image editor"
executable_candidates = ["/usr/local/bin/pdfarranger"]
desktop_candidates = ["/usr/share/applications/com.github.jeromerobert.pdfarranger.desktop"]
"#;
    env.write_preset("pdfarranger", 1, text);
    let (parsed, hash) = load(&env.paths(), &pdfarranger(), 1).unwrap();
    let rendered = config::render(&parsed).unwrap();
    assert_eq!(rendered, text);
    assert_eq!(hash, ContentHash::of_bytes(text.as_bytes()));
}

#[test]
fn sync_writes_missing_versions() {
    let env = TestEnv::new();
    let report = sync(&env.paths(), BUILTIN).unwrap();
    assert_eq!(report.written.len(), BUILTIN.len());
    assert!(
        report.written.contains(&(pdfarranger(), 2)),
        "{:?}",
        report.written
    );
    assert!(report.already_present.is_empty());
    assert!(report.newer_than_in_use.is_empty());
    assert_eq!(list(&env.paths()).unwrap(), all_installed());
    assert_eq!(
        latest_version(&env.paths(), &pdfarranger()).unwrap(),
        Some(2)
    );
}

#[test]
fn sync_writes_are_private() {
    let env = TestEnv::new();
    sync(&env.paths(), BUILTIN).unwrap();
    let path = env.paths().preset_file(&pdfarranger(), 2);
    let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn sync_leaves_existing_file_untouched() {
    let env = TestEnv::new();
    let edited = format!("# my own notes\n{}", pdfarranger_builtin().content);
    env.write_preset("pdfarranger", 2, &edited);

    let report = sync(&env.paths(), BUILTIN).unwrap();
    assert_eq!(report.written, every_other("pdfarranger"));
    assert_eq!(report.already_present, vec![(pdfarranger(), 2)]);
    assert_eq!(
        std::fs::read_to_string(env.paths().preset_file(&pdfarranger(), 2)).unwrap(),
        edited
    );
}

#[test]
fn sync_does_not_follow_a_symlink() {
    let env = TestEnv::new();
    let paths = env.paths();
    std::fs::create_dir_all(paths.presets_dir()).unwrap();
    let target = env.root().join("elsewhere.toml");
    std::os::unix::fs::symlink(&target, paths.preset_file(&pdfarranger(), 2)).unwrap();

    let report = sync(&paths, BUILTIN).unwrap();
    assert_eq!(report.already_present, vec![(pdfarranger(), 2)]);
    assert_eq!(report.written, every_other("pdfarranger"));
    assert!(!target.exists());
}

#[test]
fn newer_version_lands_alongside_edited_file() {
    let env = TestEnv::new();
    let paths = env.paths();
    let edited = format!("# hand edited\n{}", pdfarranger_builtin().content);
    env.write_preset("pdfarranger", 2, &edited);

    let report = sync(&paths, &next_builtin()).unwrap();
    let mut wanted = every_other("pdfarranger");
    wanted.push((pdfarranger(), 3));
    assert_eq!(report.written, wanted);
    assert_eq!(report.already_present, vec![(pdfarranger(), 2)]);
    assert_eq!(report.newer_than_in_use, vec![(pdfarranger(), 3)]);
    assert_eq!(
        std::fs::read_to_string(paths.preset_file(&pdfarranger(), 2)).unwrap(),
        edited
    );
    assert_eq!(
        std::fs::read_to_string(paths.preset_file(&pdfarranger(), 3)).unwrap(),
        NEXT
    );
    let mut wanted = all_installed();
    wanted.push((pdfarranger(), 3));
    wanted.sort();
    assert_eq!(list(&paths).unwrap(), wanted);
}

#[test]
fn instantiate_copies_capabilities_and_records_provenance() {
    let env = TestEnv::new();
    sync(&env.paths(), BUILTIN).unwrap();
    let (preset, hash) = load(&env.paths(), &pdfarranger(), 2).unwrap();
    let now = Timestamp::from_secs(1_700_000_000);
    let config = instantiate(&preset, &hash, now).unwrap();

    assert_eq!(config.schema_version, config::CONFIG_SCHEMA_VERSION);
    assert_eq!(config.windowing, preset.windowing);
    assert_eq!(config.gpu, preset.gpu);
    assert_eq!(config.audio, preset.audio);
    assert_eq!(config.network, preset.network);
    assert_eq!(config.filesystem, preset.filesystem);
    assert_eq!(config.portals, preset.portals);
    assert_eq!(config.dbus, preset.dbus);
    assert_eq!(config.desktop.generate, preset.desktop.generate);
    assert!(config.portals.grants.contains(&Portal::FileChooser));

    let provenance = config.preset.unwrap();
    assert_eq!(provenance.name, pdfarranger());
    assert_eq!(provenance.version, 2);
    assert_eq!(provenance.source_hash, hash);
    assert_eq!(provenance.applied_at, now);
}

#[test]
fn instantiate_resolves_executable_candidate() {
    let env = TestEnv::new();
    let text = r#"schema_version = 1
windowing = "wayland"

[launch]
executable = "/usr/bin/definitely-not-installed"

[preset]
name = "pdfarranger"
version = 1
display_name = "PDF Arranger"
summary = "Image editor"
executable_candidates = ["/usr/bin/also-absent", "/bin/sh"]
"#;
    env.write_preset("pdfarranger", 1, text);
    let (preset, hash) = load(&env.paths(), &pdfarranger(), 1).unwrap();
    let config = instantiate(&preset, &hash, Timestamp::from_secs(1)).unwrap();
    assert_eq!(config.launch.executable.as_str(), "/bin/sh");
}

#[test]
fn divergence_detected_after_edit() {
    let env = TestEnv::new();
    sync(&env.paths(), BUILTIN).unwrap();
    let (preset, hash) = load(&env.paths(), &pdfarranger(), 2).unwrap();
    let mut config = instantiate(&preset, &hash, Timestamp::from_secs(1)).unwrap();

    let unchanged = divergence(&env.paths(), &config).unwrap().unwrap();
    assert!(unchanged.sections.is_empty());
    assert!(!unchanged.preset_file_changed);
    assert_eq!(unchanged.newer_version_available, None);

    config.audio = true;
    let diverged = divergence(&env.paths(), &config).unwrap().unwrap();
    assert_eq!(
        diverged.sections.iter().copied().collect::<Vec<_>>(),
        vec![ConfigSection::Audio]
    );

    assert!(
        divergence(&env.paths(), &TestEnv::config())
            .unwrap()
            .is_none()
    );
}

#[test]
fn divergence_ignores_resolved_candidate() {
    let env = TestEnv::new();
    let text = r#"schema_version = 1
windowing = "wayland"

[launch]
executable = "/usr/bin/definitely-not-installed"

[preset]
name = "pdfarranger"
version = 1
display_name = "PDF Arranger"
summary = "Image editor"
executable_candidates = ["/bin/sh"]
"#;
    env.write_preset("pdfarranger", 1, text);
    let (preset, hash) = load(&env.paths(), &pdfarranger(), 1).unwrap();
    let config = instantiate(&preset, &hash, Timestamp::from_secs(1)).unwrap();
    assert_eq!(config.launch.executable.as_str(), "/bin/sh");

    let reported = divergence(&env.paths(), &config).unwrap().unwrap();
    assert!(reported.sections.is_empty(), "{reported:?}");
}

#[test]
fn divergence_reports_changed_preset_file() {
    let env = TestEnv::new();
    sync(&env.paths(), BUILTIN).unwrap();
    let (preset, hash) = load(&env.paths(), &pdfarranger(), 2).unwrap();
    let config = instantiate(&preset, &hash, Timestamp::from_secs(1)).unwrap();

    env.write_preset(
        "pdfarranger",
        2,
        &format!("# edited\n{}", pdfarranger_builtin().content),
    );
    let reported = divergence(&env.paths(), &config).unwrap().unwrap();
    assert!(reported.preset_file_changed);
    assert!(reported.sections.is_empty());

    sync(&env.paths(), &next_builtin()).unwrap();
    let reported = divergence(&env.paths(), &config).unwrap().unwrap();
    assert_eq!(reported.newer_version_available, Some(3));
}

#[test]
fn preset_with_provenance_table_is_rejected() {
    let env = TestEnv::new();
    let text = r#"schema_version = 1
windowing = "wayland"

[launch]
executable = "/usr/bin/pdfarranger"

[preset]
name = "pdfarranger"
version = 1
source_hash = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
applied_at = 1
"#;
    env.write_preset("pdfarranger", 1, text);
    let outcome = load(&env.paths(), &pdfarranger(), 1);
    assert!(
        matches!(
            outcome,
            Err(Error::Schema(SchemaError::PresetTableIsProvenance { .. }))
        ),
        "{outcome:?}"
    );

    let without = text.replace(
        "[preset]\nname = \"pdfarranger\"\nversion = 1\nsource_hash = \"sha256:0000000000000000000000000000000000000000000000000000000000000000\"\napplied_at = 1\n",
        "",
    );
    env.write_preset("bruno", 1, &without);
    let outcome = load(&env.paths(), &PresetName::parse("bruno").unwrap(), 1);
    assert!(
        matches!(
            outcome,
            Err(Error::Schema(SchemaError::PresetTableMissing { .. }))
        ),
        "{outcome:?}"
    );
}

#[test]
fn preset_file_name_must_match_declaration() {
    let env = TestEnv::new();
    env.write_preset("pdfarranger", 1, NEXT);
    let outcome = load(&env.paths(), &pdfarranger(), 1);
    match outcome {
        Err(Error::Preset(PresetError::NameMismatch {
            declared_version,
            expected_version,
            ..
        })) => {
            assert_eq!(declared_version, 3);
            assert_eq!(expected_version, 1);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn preset_name_with_dot_is_rejected() {
    assert!(PresetName::parse("pdfarranger.v1").is_err());
    assert!(PresetName::parse("pdfarranger").is_ok());
    assert!(ConfigPath::from_str("/usr/bin/pdfarranger").is_ok());

    let env = TestEnv::new();
    env.write_preset("pdfarranger", 1, BUILTIN[0].content);
    std::fs::write(
        env.paths().presets_dir().join("not.a.preset.toml"),
        BUILTIN[0].content,
    )
    .unwrap();
    assert_eq!(list(&env.paths()).unwrap(), vec![(pdfarranger(), 1)]);
}

#[test]
fn missing_preset_is_reported_by_name() {
    let env = TestEnv::new();
    let outcome = load(&env.paths(), &pdfarranger(), 1);
    assert!(
        matches!(outcome, Err(Error::Preset(PresetError::NotFound { .. }))),
        "{outcome:?}"
    );

    sync(&env.paths(), BUILTIN).unwrap();
    let outcome = load(&env.paths(), &pdfarranger(), 7);
    assert!(
        matches!(
            outcome,
            Err(Error::Preset(PresetError::VersionNotFound {
                version: 7,
                ..
            }))
        ),
        "{outcome:?}"
    );
}

#[test]
fn a_divergence_that_lists_nothing_does_not_matter() {
    let env = TestEnv::new();
    env.write_preset(
        "pdfarranger",
        1,
        NEXT.replace("version = 3", "version = 1").as_str(),
    );
    let (preset, hash) = load(&env.paths(), &pdfarranger(), 1).unwrap();
    let config = instantiate(&preset, &hash, Timestamp::from_secs(1)).unwrap();
    let fresh = divergence(&env.paths(), &config).unwrap().unwrap();
    assert!(fresh.sections.is_empty());
    assert!(!fresh.preset_file_changed);
    assert_eq!(fresh.newer_version_available, None);
    assert!(!fresh.matters(), "a fresh instance reported a divergence");

    let mut changed = config.clone();
    changed.audio = !changed.audio;
    let real = divergence(&env.paths(), &changed).unwrap().unwrap();
    assert!(real.matters());
    assert!(!real.sections.is_empty());

    env.write_preset(
        "pdfarranger",
        1,
        NEXT.replace("version = 3", "version = 1")
            .replace("Image editor", "Image editor, edited")
            .as_str(),
    );
    let touched = divergence(&env.paths(), &config).unwrap().unwrap();
    assert!(touched.preset_file_changed);
    assert!(touched.matters(), "an edited preset file went unnoticed");
}
