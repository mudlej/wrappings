use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{
    self, CONFIG_SCHEMA_VERSION, ConfigFile, ConfigSection, InstanceConfig, PresetProvenance,
    changed_sections,
};
use crate::error::{Error, IoAction, IoError, IoResultExt, PresetError, SchemaError};
use crate::fsatomic;
use crate::name::PresetName;
use crate::paths::Paths;
use crate::value::{ConfigPath, ContentHash, Timestamp};

pub const PRESET_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetDefinition {
    pub name: PresetName,
    pub version: u32,
    pub display_name: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub executable_candidates: Vec<ConfigPath>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desktop_candidates: Vec<ConfigPath>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<String>,
}

pub type PresetFile = ConfigFile<PresetDefinition>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinPreset {
    pub name: &'static str,
    pub version: u32,
    pub content: &'static str,
}

pub const BUILTIN: &[BuiltinPreset] = &[
    BuiltinPreset {
        name: "brave",
        version: 2,
        content: include_str!("../presets/brave.v2.toml"),
    },
    BuiltinPreset {
        name: "waterfox",
        version: 2,
        content: include_str!("../presets/waterfox.v2.toml"),
    },
    BuiltinPreset {
        name: "mullvad-browser",
        version: 3,
        content: include_str!("../presets/mullvad-browser.v3.toml"),
    },
    BuiltinPreset {
        name: "freetube",
        version: 2,
        content: include_str!("../presets/freetube.v2.toml"),
    },
    BuiltinPreset {
        name: "obsidian",
        version: 2,
        content: include_str!("../presets/obsidian.v2.toml"),
    },
    BuiltinPreset {
        name: "bruno",
        version: 2,
        content: include_str!("../presets/bruno.v2.toml"),
    },
    BuiltinPreset {
        name: "keepassxc",
        version: 2,
        content: include_str!("../presets/keepassxc.v2.toml"),
    },
    BuiltinPreset {
        name: "pdfarranger",
        version: 2,
        content: include_str!("../presets/pdfarranger.v2.toml"),
    },
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub written: Vec<(PresetName, u32)>,
    pub already_present: Vec<(PresetName, u32)>,
    pub newer_than_in_use: Vec<(PresetName, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    pub sections: BTreeSet<ConfigSection>,
    pub preset_file_changed: bool,
    pub newer_version_available: Option<u32>,
}

impl Divergence {
    pub fn matters(&self) -> bool {
        !self.sections.is_empty()
            || self.preset_file_changed
            || self.newer_version_available.is_some()
    }
}

pub fn sync(paths: &Paths, builtins: &[BuiltinPreset]) -> Result<SyncReport, Error> {
    fsatomic::create_dir_all(paths.presets_dir())?;
    let mut report = SyncReport::default();
    for builtin in builtins {
        let name = PresetName::parse(builtin.name)?;
        let installed = latest_version(paths, &name)?;
        let path = paths.preset_file(&name, builtin.version);
        if fsatomic::create_new(&path, builtin.content)? {
            report.written.push((name.clone(), builtin.version));
            if installed.is_some_and(|present| builtin.version > present) {
                report.newer_than_in_use.push((name, builtin.version));
            }
        } else {
            report.already_present.push((name, builtin.version));
        }
    }
    Ok(report)
}

pub fn list(paths: &Paths) -> Result<Vec<(PresetName, u32)>, Error> {
    let directory = paths.presets_dir();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::Io(IoError {
                action: IoAction::ReadDir,
                path: directory.to_path_buf(),
                source: error,
            }));
        }
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.at(IoAction::ReadDir, directory)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(pair) = split_file_name(name) {
            found.push(pair);
        }
    }
    found.sort();
    Ok(found)
}

pub fn latest_version(paths: &Paths, name: &PresetName) -> Result<Option<u32>, Error> {
    Ok(list(paths)?
        .into_iter()
        .filter(|(present, _)| present == name)
        .map(|(_, version)| version)
        .max())
}

pub fn load(
    paths: &Paths,
    name: &PresetName,
    version: u32,
) -> Result<(PresetFile, ContentHash), Error> {
    let path = paths.preset_file(name, version);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(Error::Preset(if latest_version(paths, name)?.is_some() {
                PresetError::VersionNotFound {
                    name: name.as_str().to_owned(),
                    version,
                }
            } else {
                PresetError::NotFound {
                    name: name.as_str().to_owned(),
                }
            }));
        }
        Err(error) => {
            return Err(Error::Io(IoError {
                action: IoAction::Read,
                path,
                source: error,
            }));
        }
    };

    let file: PresetFile = match config::parse(&path, &text, PRESET_SCHEMA_VERSION) {
        Ok(file) => file,
        Err(error) => {
            let as_instance: Result<InstanceConfig, SchemaError> =
                config::parse(&path, &text, PRESET_SCHEMA_VERSION);
            if as_instance.is_ok_and(|instance| instance.preset.is_some()) {
                return Err(Error::Schema(SchemaError::PresetTableIsProvenance { path }));
            }
            return Err(Error::Schema(error));
        }
    };
    let Some(definition) = &file.preset else {
        return Err(Error::Schema(SchemaError::PresetTableMissing { path }));
    };
    if definition.name != *name || definition.version != version {
        return Err(Error::Preset(PresetError::NameMismatch {
            path,
            declared: definition.name.as_str().to_owned(),
            declared_version: definition.version,
            expected: name.as_str().to_owned(),
            expected_version: version,
        }));
    }
    Ok((file, ContentHash::of_bytes(text.as_bytes())))
}

pub fn instantiate(
    preset: &PresetFile,
    preset_hash: &ContentHash,
    now: Timestamp,
) -> Option<InstanceConfig> {
    let definition = preset.preset.as_ref()?;
    let mut config = InstanceConfig {
        schema_version: CONFIG_SCHEMA_VERSION,
        windowing: preset.windowing,
        gpu: preset.gpu,
        audio: preset.audio,
        theme: preset.theme,
        launch: preset.launch.clone(),
        network: preset.network.clone(),
        filesystem: preset.filesystem.clone(),
        portals: preset.portals.clone(),
        dbus: preset.dbus.clone(),
        desktop: preset.desktop.clone(),
        preset: Some(PresetProvenance {
            name: definition.name.clone(),
            version: definition.version,
            source_hash: *preset_hash,
            applied_at: now,
        }),
    };
    if let Some(candidate) =
        first_present(&config.launch.executable, &definition.executable_candidates)
    {
        config.launch.executable = candidate;
    }
    if let Some(source) = &config.desktop.source
        && let Some(candidate) = first_present(source, &definition.desktop_candidates)
    {
        config.desktop.source = Some(candidate);
    }
    Some(config)
}

pub fn uncertain(paths: &Paths, config: &InstanceConfig) -> Vec<String> {
    let Some(provenance) = &config.preset else {
        return Vec::new();
    };
    let Ok((preset, _)) = load(paths, &provenance.name, provenance.version) else {
        return Vec::new();
    };
    preset
        .preset
        .map(|definition| definition.uncertain)
        .unwrap_or_default()
}

pub fn divergence(paths: &Paths, config: &InstanceConfig) -> Result<Option<Divergence>, Error> {
    let Some(provenance) = &config.preset else {
        return Ok(None);
    };
    let (preset, hash) = load(paths, &provenance.name, provenance.version)?;
    let definition = preset.preset.as_ref().ok_or_else(|| {
        Error::Schema(SchemaError::PresetTableMissing {
            path: paths.preset_file(&provenance.name, provenance.version),
        })
    })?;

    let mut comparable = preset.clone();
    if definition
        .executable_candidates
        .contains(&config.launch.executable)
    {
        comparable.launch.executable = config.launch.executable.clone();
    }
    if let Some(source) = &config.desktop.source
        && definition.desktop_candidates.contains(source)
    {
        comparable.desktop.source = Some(source.clone());
    }

    let newer =
        latest_version(paths, &provenance.name)?.filter(|latest| *latest > provenance.version);
    Ok(Some(Divergence {
        sections: changed_sections(config, &comparable),
        preset_file_changed: hash != provenance.source_hash,
        newer_version_available: newer,
    }))
}

fn first_present(primary: &ConfigPath, candidates: &[ConfigPath]) -> Option<ConfigPath> {
    if primary.is_home_relative() || Path::new(primary.as_str()).exists() {
        return None;
    }
    candidates
        .iter()
        .find(|candidate| !candidate.is_home_relative() && Path::new(candidate.as_str()).exists())
        .cloned()
}

fn split_file_name(name: &str) -> Option<(PresetName, u32)> {
    let stem = name.strip_suffix(".toml")?;
    let (name, version) = stem.rsplit_once(".v")?;
    Some((PresetName::parse(name).ok()?, version.parse().ok()?))
}
