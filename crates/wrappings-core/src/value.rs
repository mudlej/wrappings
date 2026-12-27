use std::fmt;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

pub fn toml_list(key: &str, values: &[String]) -> String {
    let array = toml::Value::Array(
        values
            .iter()
            .map(|value| toml::Value::String(value.clone()))
            .collect(),
    );
    format!("{key} = {array}")
}

use crate::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{value:?} is not a valid {expected}, {reason}")]
pub struct ValueError {
    pub expected: &'static str,
    pub value: String,
    pub reason: &'static str,
}

impl ValueError {
    pub fn new(expected: &'static str, value: &str, reason: &'static str) -> Self {
        Self {
            expected,
            value: value.to_owned(),
            reason,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfigPath(String);

impl ConfigPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_home_relative(&self) -> bool {
        self.0.starts_with("~/")
    }

    pub fn resolve(&self, paths: &Paths) -> PathBuf {
        match self.0.strip_prefix("~/") {
            Some(rest) => paths.home().join(rest),
            None => PathBuf::from(&self.0),
        }
    }
}

impl fmt::Display for ConfigPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ConfigPath {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let fail = |reason| Err(ValueError::new("path", s, reason));
        if s.is_empty() {
            return fail("a path cannot be empty");
        }
        if s.contains('\0') {
            return fail("a path cannot contain a NUL byte");
        }
        if s == "/" {
            return Ok(Self(s.to_owned()));
        }
        let rest = match s.strip_prefix("~/") {
            Some(rest) => rest,
            None => match s.strip_prefix('/') {
                Some(rest) => rest,
                None => return fail("a path must begin with / or ~/"),
            },
        };
        if rest.is_empty() {
            return fail("a path must name something below its root");
        }
        for component in rest.split('/') {
            if component.is_empty() {
                return fail("a path cannot contain an empty component or a trailing slash");
            }
            if component == "." || component == ".." {
                return fail("a path cannot contain a . or .. component");
            }
        }
        Ok(Self(s.to_owned()))
    }
}

impl Serialize for ConfigPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ConfigPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const HASH_PREFIX: &str = "sha256:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let mut out = [0u8; 32];
        out.copy_from_slice(digest.as_slice());
        Self(out)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(HASH_PREFIX)?;
        for byte in &self.0 {
            f.write_char(char::from(HEX_DIGITS[usize::from(byte >> 4)]))?;
            f.write_char(char::from(HEX_DIGITS[usize::from(byte & 0x0f)]))?;
        }
        Ok(())
    }
}

impl FromStr for ContentHash {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let fail = |reason| Err(ValueError::new("content hash", s, reason));
        let Some(digits) = s.strip_prefix(HASH_PREFIX) else {
            return fail("a content hash begins with sha256:");
        };
        if digits.len() != 64 {
            return fail("a sha256 content hash has 64 hexadecimal digits");
        }
        let mut out = [0u8; 32];
        for (index, pair) in digits.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let (Some(high), Some(low)) = (nibble(pair[0]), nibble(pair[1])) else {
                return fail("a content hash uses lowercase hexadecimal digits only");
            };
            out[index] = (high << 4) | low;
        }
        Ok(Self(out))
    }
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Timestamp(u64);

impl Timestamp {
    pub fn now() -> Self {
        Self(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_secs(),
        )
    }

    pub fn from_secs(secs: u64) -> Self {
        Self(secs)
    }

    pub fn as_secs(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EnvVarName(String);

impl EnvVarName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EnvVarName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for EnvVarName {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let fail = |reason| Err(ValueError::new("environment variable name", s, reason));
        let mut characters = s.chars();
        let Some(first) = characters.next() else {
            return fail("a variable name cannot be empty");
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            return fail("a variable name begins with a letter or an underscore");
        }
        if !characters.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return fail("a variable name holds letters, digits and underscores only");
        }
        Ok(Self(s.to_owned()))
    }
}

impl Serialize for EnvVarName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for EnvVarName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Env;

    fn paths() -> Paths {
        Paths::from_env(&Env {
            home: Some(PathBuf::from("/home/dev")),
            ..Env::default()
        })
        .unwrap()
    }

    #[test]
    fn config_paths_accept_absolute_and_home_relative() {
        for accepted in ["/", "/usr/bin/pinta", "~/Downloads", "~/Code/wrappings"] {
            assert!(ConfigPath::from_str(accepted).is_ok(), "{accepted}");
        }
    }

    #[test]
    fn config_paths_reject_the_documented_shapes() {
        for rejected in [
            "",
            "~",
            "relative/path",
            "/trailing/",
            "//doubled",
            "/dot/./here",
            "/dot/../here",
            "~/",
            "/nul\0byte",
        ] {
            assert!(ConfigPath::from_str(rejected).is_err(), "{rejected}");
        }
    }

    #[test]
    fn resolve_expands_the_home_prefix() {
        let paths = paths();
        assert_eq!(
            ConfigPath::from_str("~/Downloads").unwrap().resolve(&paths),
            PathBuf::from("/home/dev/Downloads")
        );
        assert_eq!(
            ConfigPath::from_str("/usr/bin/pinta")
                .unwrap()
                .resolve(&paths),
            PathBuf::from("/usr/bin/pinta")
        );
    }

    #[test]
    fn content_hash_round_trips_through_its_canonical_text() {
        let hash = ContentHash::of_bytes(b"wrappings");
        let text = hash.to_string();
        assert!(text.starts_with("sha256:"));
        assert_eq!(text.len(), 71);
        assert_eq!(ContentHash::from_str(&text).unwrap(), hash);
    }

    #[test]
    fn content_hash_rejects_bad_shapes() {
        let good = ContentHash::of_bytes(b"wrappings").to_string();
        let uppercase = good.to_uppercase().replace("SHA256:", "sha256:");
        let wrong_algorithm = format!("md5:{}", &good[7..]);
        for rejected in [
            "",
            "wrappings",
            &good[7..],
            &good[..70],
            uppercase.as_str(),
            wrong_algorithm.as_str(),
        ] {
            assert!(ContentHash::from_str(rejected).is_err(), "{rejected}");
        }
    }

    #[test]
    fn environment_variable_names_follow_the_c_rule() {
        for accepted in ["MOZ_ENABLE_WAYLAND", "_private", "A1"] {
            assert!(EnvVarName::from_str(accepted).is_ok(), "{accepted}");
        }
        for rejected in ["", "1UP", "has-dash", "has space", "café"] {
            assert!(EnvVarName::from_str(rejected).is_err(), "{rejected}");
        }
    }

    #[test]
    fn timestamps_are_seconds() {
        assert_eq!(Timestamp::from_secs(17).as_secs(), 17);
        assert!(Timestamp::now().as_secs() > 1_700_000_000);
    }
}
