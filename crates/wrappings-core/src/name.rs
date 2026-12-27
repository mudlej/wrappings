use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::NameError;
use crate::portal::PortalIdentity;

pub const INSTANCE_NAME_MAX: usize = 71;
pub const PRESET_NAME_MAX: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceName(String);

impl InstanceName {
    pub fn parse(input: &str) -> Result<Self, NameError> {
        check(input, INSTANCE_NAME_MAX, true)?;
        Ok(Self(input.to_owned()))
    }

    pub fn sanitise(input: &str) -> Result<Self, NameError> {
        let mut collapsed = String::with_capacity(input.len());
        for byte in input.as_bytes() {
            let lowered = byte.to_ascii_lowercase();
            if matches!(lowered, b'a'..=b'z' | b'0'..=b'9' | b'_') {
                collapsed.push(char::from(lowered));
            } else if !collapsed.ends_with('-') {
                collapsed.push('-');
            }
        }
        let trimmed = collapsed.trim_matches('-');
        if trimmed.is_empty() {
            return Err(NameError::Unusable {
                input: input.to_owned(),
            });
        }
        Self::parse(trimmed)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn identity(&self) -> PortalIdentity {
        PortalIdentity::for_instance(self)
    }
}

impl fmt::Display for InstanceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for InstanceName {
    type Err = NameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PresetName(String);

impl PresetName {
    pub fn parse(input: &str) -> Result<Self, NameError> {
        check(input, PRESET_NAME_MAX, false)?;
        Ok(Self(input.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PresetName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for PresetName {
    type Err = NameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for PresetName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PresetName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

fn check(input: &str, max: usize, underscore: bool) -> Result<(), NameError> {
    if input.is_empty() {
        return Err(NameError::Empty);
    }
    if input.len() > max {
        return Err(NameError::TooLong {
            len: input.len(),
            max,
        });
    }
    let mut characters = input.char_indices();
    let Some((_, first)) = characters.next() else {
        return Err(NameError::Empty);
    };
    let good_start = first.is_ascii_lowercase() || (underscore && first == '_');
    if !good_start {
        return Err(NameError::BadStart { ch: first });
    }
    for (index, character) in characters {
        let allowed = character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || character == '-'
            || (underscore && character == '_');
        if !allowed {
            return Err(NameError::BadCharacter {
                ch: character,
                index,
            });
        }
    }
    if input.ends_with('-') {
        return Err(NameError::TrailingDash);
    }
    if input.contains("--") {
        return Err(NameError::DoubledDash);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_the_documented_language() {
        for name in ["brave", "brave-browser", "b_rave", "brave2", "_brave"] {
            assert!(InstanceName::parse(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn sanitise_output_parses() {
        let sanitised = InstanceName::sanitise("Brave Web Browser").unwrap();
        assert_eq!(sanitised.as_str(), "brave-web-browser");
        assert_eq!(
            InstanceName::parse(sanitised.as_str()).unwrap(),
            sanitised.clone()
        );
    }

    #[test]
    fn preset_names_reject_underscores_and_dots() {
        assert!(PresetName::parse("pinta").is_ok());
        assert!(PresetName::parse("mullvad-browser").is_ok());
        assert!(PresetName::parse("pin_ta").is_err());
        assert!(PresetName::parse("pinta.v1").is_err());
    }
}
