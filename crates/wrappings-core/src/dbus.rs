use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::portal::PORTAL_NAME_PREFIX;
use crate::value::ValueError;

const NAME_MAX: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BusName(String);

impl BusName {
    pub(crate) fn from_known(text: &str) -> Self {
        Self(text.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BusName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for BusName {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        check_name(s, "bus name", true)?;
        Ok(Self(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OwnPattern(String);

impl OwnPattern {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn prefix(&self) -> &str {
        self.0.strip_suffix(".*").unwrap_or(&self.0)
    }

    pub fn is_wildcard(&self) -> bool {
        self.0.ends_with(".*")
    }
}

impl fmt::Display for OwnPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for OwnPattern {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let Some(prefix) = s.strip_suffix(".*") else {
            BusName::from_str(s).map_err(|error| ValueError {
                expected: "owned bus name",
                ..error
            })?;
            return Ok(Self(s.to_owned()));
        };
        let fail = |reason| Err(ValueError::new("owned bus name", s, reason));
        if check_name(prefix, "owned bus name", true).is_err() {
            return fail("the part before .* must itself be a bus name");
        }
        if prefix.split('.').count() < 3 {
            return fail("a wildcard needs a prefix of at least three elements");
        }
        if prefix.starts_with("org.freedesktop.") {
            return fail("a wildcard cannot cover the org.freedesktop namespace");
        }
        Ok(Self(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InterfaceName(String);

impl InterfaceName {
    pub(crate) fn from_known(text: &str) -> Self {
        Self(text.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_portal(&self) -> bool {
        self.0.starts_with(PORTAL_NAME_PREFIX)
    }
}

impl fmt::Display for InterfaceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for InterfaceName {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        check_name(s, "interface name", false)?;
        Ok(Self(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemberName(String);

impl MemberName {
    pub(crate) fn from_known(text: &str) -> Self {
        Self(text.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MemberName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for MemberName {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let fail = |reason| Err(ValueError::new("member name", s, reason));
        let mut characters = s.chars();
        let Some(first) = characters.next() else {
            return fail("a member name cannot be empty");
        };
        if !(first.is_ascii_alphabetic() || first == '_') {
            return fail("a member name begins with a letter or an underscore");
        }
        if !characters.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return fail("a member name holds letters, digits and underscores only");
        }
        Ok(Self(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectPath(String);

impl ObjectPath {
    pub(crate) fn from_known(text: &str) -> Self {
        Self(text.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ObjectPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ObjectPath {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let fail = |reason| Err(ValueError::new("object path", s, reason));
        let Some(rest) = s.strip_prefix('/') else {
            return fail("an object path begins with /");
        };
        if s == "/" {
            return Ok(Self(s.to_owned()));
        }
        for element in rest.split('/') {
            if element.is_empty() {
                return fail("an object path has no empty element and no trailing slash");
            }
            if !element
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return fail("an object path element holds letters, digits and underscores only");
            }
        }
        Ok(Self(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectPathPattern {
    Exact(ObjectPath),
    Subtree(ObjectPath),
}

impl ObjectPathPattern {
    pub fn path(&self) -> &ObjectPath {
        match self {
            Self::Exact(path) | Self::Subtree(path) => path,
        }
    }

    pub fn is_subtree(&self) -> bool {
        matches!(self, Self::Subtree(_))
    }
}

impl fmt::Display for ObjectPathPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(path) => f.write_str(path.as_str()),
            Self::Subtree(path) => write!(f, "{}/*", path.as_str()),
        }
    }
}

impl FromStr for ObjectPathPattern {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.strip_suffix("/*") {
            Some(prefix) => Ok(Self::Subtree(ObjectPath::from_str(prefix)?)),
            None => Ok(Self::Exact(ObjectPath::from_str(s)?)),
        }
    }
}

fn check_name(s: &str, expected: &'static str, dash: bool) -> Result<(), ValueError> {
    let fail = |reason| Err(ValueError::new(expected, s, reason));
    if s.is_empty() {
        return fail("a name cannot be empty");
    }
    if s.len() > NAME_MAX {
        return fail("a name is at most 255 bytes");
    }
    let elements: Vec<&str> = s.split('.').collect();
    if elements.len() < 2 {
        return fail("a name has at least two dot separated elements");
    }
    for element in elements {
        let mut characters = element.chars();
        let Some(first) = characters.next() else {
            return fail("a name has no empty element");
        };
        if first.is_ascii_digit() {
            return fail("an element cannot begin with a digit");
        }
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || (dash && c == '-');
        if !allowed(first) || !characters.all(allowed) {
            return if dash {
                fail("a name holds letters, digits, underscores and dashes only")
            } else {
                fail("a name holds letters, digits and underscores only")
            };
        }
    }
    Ok(())
}

macro_rules! string_serde {
    ($type:ty) => {
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.to_string())
            }
        }

        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                Self::from_str(&raw).map_err(serde::de::Error::custom)
            }
        }
    };
}

string_serde!(BusName);
string_serde!(OwnPattern);
string_serde!(InterfaceName);
string_serde!(MemberName);
string_serde!(ObjectPath);
string_serde!(ObjectPathPattern);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_names_need_two_elements() {
        assert!(BusName::from_str("org.freedesktop.Notifications").is_ok());
        assert!(BusName::from_str("org.mozilla").is_ok());
        assert!(BusName::from_str("Notifications").is_err());
        assert!(BusName::from_str("org..freedesktop").is_err());
        assert!(BusName::from_str("org.9freedesktop").is_err());
        assert!(BusName::from_str("org.free desktop").is_err());
    }

    #[test]
    fn own_patterns_are_exact_or_narrowly_scoped() {
        assert!(OwnPattern::from_str("org.mozilla.firefox").is_ok());
        assert!(OwnPattern::from_str("org.mozilla.firefox.*").is_ok());
        assert!(OwnPattern::from_str("org.mozilla.*").is_err());
        assert!(OwnPattern::from_str("org.freedesktop.portal.*").is_err());
        assert!(OwnPattern::from_str("*").is_err());
        assert!(OwnPattern::from_str("org.mozilla.*.firefox").is_err());
    }

    #[test]
    fn interface_names_admit_no_dash() {
        assert!(InterfaceName::from_str("org.freedesktop.portal.FileChooser").is_ok());
        assert!(InterfaceName::from_str("org.freedesktop.portal-x.FileChooser").is_err());
        assert!(InterfaceName::from_str("org.freedesktop.portal.*").is_err());
        assert!(InterfaceName::from_str("FileChooser").is_err());
    }

    #[test]
    fn object_path_patterns_round_trip() {
        let exact = ObjectPathPattern::from_str("/org/freedesktop/portal/desktop").unwrap();
        assert_eq!(exact.to_string(), "/org/freedesktop/portal/desktop");
        assert!(!exact.is_subtree());

        let subtree =
            ObjectPathPattern::from_str("/org/freedesktop/portal/desktop/request/*").unwrap();
        assert_eq!(
            subtree.to_string(),
            "/org/freedesktop/portal/desktop/request/*"
        );
        assert!(subtree.is_subtree());
        assert_eq!(
            subtree.path().as_str(),
            "/org/freedesktop/portal/desktop/request"
        );
    }

    #[test]
    fn object_paths_reject_bad_shapes() {
        assert!(ObjectPath::from_str("/").is_ok());
        assert!(ObjectPath::from_str("org/freedesktop").is_err());
        assert!(ObjectPath::from_str("/org//freedesktop").is_err());
        assert!(ObjectPath::from_str("/org/freedesktop/").is_err());
        assert!(ObjectPath::from_str("/org/free-desktop").is_err());
        assert!(ObjectPath::from_str("/org/freedesktop/*").is_err());
    }

    #[test]
    fn member_names_are_single_elements() {
        assert!(MemberName::from_str("Close").is_ok());
        assert!(MemberName::from_str("_Close").is_ok());
        assert!(MemberName::from_str("Close.Now").is_err());
        assert!(MemberName::from_str("9Close").is_err());
        assert!(MemberName::from_str("").is_err());
    }
}
