use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::config::ConfigSection;
use crate::error::SchemaError;
use crate::value::{ContentHash, Timestamp, ValueError};

pub const STATE_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceState {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_started: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingChanges>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_entry: Option<DesktopEntryRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart_entry: Option<AutostartRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adopted_from: Option<AdoptionRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub degraded: Vec<DegradedItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadowed: Vec<ShadowedEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<KeptEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened: Vec<Redirected>,
}

impl Default for InstanceState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            last_started: None,
            pending: None,
            desktop_entry: None,
            autostart_entry: None,
            adopted_from: None,
            degraded: Vec::new(),
            shadowed: Vec::new(),
            kept: Vec::new(),
            opened: Vec::new(),
        }
    }
}

impl InstanceState {
    pub fn paths(&self) -> Vec<&Path> {
        let mut paths = Vec::new();
        if let Some(entry) = &self.desktop_entry {
            paths.push(entry.source_path.as_path());
            paths.push(entry.generated_path.as_path());
        }
        if let Some(entry) = &self.autostart_entry {
            paths.push(entry.generated_path.as_path());
        }
        if let Some(record) = &self.adopted_from {
            paths.push(record.source.as_path());
        }
        for entry in &self.shadowed {
            paths.push(entry.original_path.as_path());
            paths.push(entry.masking_path.as_path());
        }
        for entry in &self.kept {
            paths.push(entry.path.as_path());
            paths.push(entry.kept.as_path());
        }
        paths
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingChanges {
    pub since: Timestamp,
    pub sections: BTreeSet<ConfigSection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopEntryRecord {
    pub source_path: PathBuf,
    pub source_hash: ContentHash,
    pub generated_path: PathBuf,
    pub generated_hash: ContentHash,
    pub written_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutostartRecord {
    pub generated_path: PathBuf,
    pub generated_hash: ContentHash,
    pub written_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdoptionRecord {
    pub source: PathBuf,
    pub source_kind: AdoptionKind,
    pub adopted_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdoptionKind {
    #[serde(rename = "bubblejail")]
    Bubblejail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DegradedItem {
    pub at: Timestamp,
    pub kind: DegradedKind,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedKind {
    MissingPath,
    MissingExecutable,
    MissingRuntimeSocket,
    ProxyUnavailable,
    PortalUnavailable,
    NetworkHelperUnavailable,
    SeccompUnavailable,
    ScopeUnavailable,
    DesktopEntryDrift,
    DefaultHandlerLost,
    AgentUnavailable,
    Other(String),
}

impl DegradedKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::MissingPath => "missing_path",
            Self::MissingExecutable => "missing_executable",
            Self::MissingRuntimeSocket => "missing_runtime_socket",
            Self::ProxyUnavailable => "proxy_unavailable",
            Self::PortalUnavailable => "portal_unavailable",
            Self::NetworkHelperUnavailable => "network_helper_unavailable",
            Self::SeccompUnavailable => "seccomp_unavailable",
            Self::ScopeUnavailable => "scope_unavailable",
            Self::DesktopEntryDrift => "desktop_entry_drift",
            Self::DefaultHandlerLost => "default_handler_lost",
            Self::AgentUnavailable => "agent_unavailable",
            Self::Other(text) => text,
        }
    }
}

impl fmt::Display for DegradedKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DegradedKind {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let known = [
            Self::MissingPath,
            Self::MissingExecutable,
            Self::MissingRuntimeSocket,
            Self::ProxyUnavailable,
            Self::PortalUnavailable,
            Self::NetworkHelperUnavailable,
            Self::SeccompUnavailable,
            Self::ScopeUnavailable,
            Self::DesktopEntryDrift,
            Self::DefaultHandlerLost,
            Self::AgentUnavailable,
        ];
        if let Some(matched) = known.into_iter().find(|kind| kind.as_str() == s) {
            return Ok(matched);
        }
        let mut characters = s.chars();
        let Some(first) = characters.next() else {
            return Err(ValueError::new(
                "degraded cause",
                s,
                "a cause cannot be empty",
            ));
        };
        if !first.is_ascii_lowercase()
            || !characters.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(ValueError::new(
                "degraded cause",
                s,
                "a cause holds lowercase letters, digits and underscores and begins with a letter",
            ));
        }
        Ok(Self::Other(s.to_owned()))
    }
}

impl Serialize for DegradedKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for DegradedKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadowedEntry {
    pub original_path: PathBuf,
    pub masking_path: PathBuf,
    pub written_at: Timestamp,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirected: Vec<Redirected>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptEntry {
    pub path: PathBuf,
    pub kept: PathBuf,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bubblejail: bool,
    pub written_at: Timestamp,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirected: Vec<Redirected>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Redirected {
    pub mime_type: String,
    pub previous: String,
}

pub const LAUNCH_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchRecord {
    pub schema_version: u32,
    pub at: Timestamp,
    pub outcome: LaunchOutcome,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<String>,
}

impl LaunchRecord {
    pub fn new(outcome: LaunchOutcome, at: Timestamp, detail: Vec<String>) -> Self {
        Self {
            schema_version: LAUNCH_SCHEMA_VERSION,
            at,
            outcome,
            detail,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaunchOutcome {
    #[serde(rename = "degraded")]
    Degraded,
    #[serde(rename = "refused")]
    Refused,
    #[serde(rename = "handed_to_scope")]
    HandedToScope,
}

pub fn parse_record(path: &Path, text: &str) -> Option<LaunchRecord> {
    let found = crate::config::probe_version(path, text, LAUNCH_SCHEMA_VERSION).ok()?;
    if found > LAUNCH_SCHEMA_VERSION {
        return None;
    }
    toml::from_str(text).ok()
}

pub fn render_record(record: &LaunchRecord) -> Result<String, SchemaError> {
    toml::to_string(record).map_err(|source| SchemaError::Serialize { source })
}

pub fn parse(path: &Path, text: &str) -> Result<InstanceState, SchemaError> {
    toml::from_str(text).map_err(|source| SchemaError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

pub fn render(state: &InstanceState) -> Result<String, SchemaError> {
    for recorded in state.paths() {
        if recorded.to_str().is_none() {
            return Err(SchemaError::NonUtf8Path {
                path: recorded.to_path_buf(),
            });
        }
    }
    toml::to_string(state).map_err(|source| SchemaError::Serialize { source })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_causes_round_trip_through_their_spelling() {
        for kind in [
            DegradedKind::MissingPath,
            DegradedKind::MissingExecutable,
            DegradedKind::MissingRuntimeSocket,
            DegradedKind::ProxyUnavailable,
            DegradedKind::PortalUnavailable,
            DegradedKind::NetworkHelperUnavailable,
            DegradedKind::SeccompUnavailable,
            DegradedKind::DesktopEntryDrift,
        ] {
            let text = kind.to_string();
            assert_eq!(DegradedKind::from_str(&text).unwrap(), kind);
        }
    }

    #[test]
    fn an_unknown_cause_is_preserved() {
        let kind = DegradedKind::from_str("future_cause").unwrap();
        assert_eq!(kind, DegradedKind::Other("future_cause".to_owned()));
        assert_eq!(kind.to_string(), "future_cause");
    }

    #[test]
    fn an_unknown_cause_must_look_like_a_cause() {
        for rejected in ["", "missing_path ", "Missing_Path", "9x", "a-b"] {
            assert!(DegradedKind::from_str(rejected).is_err(), "{rejected:?}");
        }
    }

    #[test]
    fn the_default_state_carries_the_current_version() {
        assert_eq!(
            InstanceState::default().schema_version,
            STATE_SCHEMA_VERSION
        );
    }
}
