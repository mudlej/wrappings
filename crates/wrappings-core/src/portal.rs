use std::fmt;

use crate::name::InstanceName;

pub const IDENTITY_PREFIX: &str = "com.mudlej.wrappings.";
pub const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
pub const PORTAL_OBJECT: &str = "/org/freedesktop/portal/desktop";
pub const PORTAL_REQUEST_SUBTREE: &str = "/org/freedesktop/portal/desktop/request";
pub const PORTAL_SESSION_SUBTREE: &str = "/org/freedesktop/portal/desktop/session";
pub const PORTAL_NAME_PREFIX: &str = "org.freedesktop.portal.";

const APP_NAME_MAX: usize = 255;

pub fn is_valid_app_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > APP_NAME_MAX {
        return false;
    }
    if bytes[0] == b'.' {
        return false;
    }
    let last_dot = bytes.iter().rposition(|byte| *byte == b'.');
    let mut last_element = false;
    if !is_valid_initial_character(bytes[0], last_element) {
        return false;
    }
    let mut separators = 0usize;
    let mut index = 1;
    while index < bytes.len() {
        if bytes[index] == b'.' {
            if Some(index) == last_dot {
                last_element = true;
            }
            index += 1;
            if index == bytes.len() {
                return false;
            }
            if !is_valid_initial_character(bytes[index], last_element) {
                return false;
            }
            separators += 1;
        } else if !is_valid_character(bytes[index], last_element) {
            return false;
        }
        index += 1;
    }
    separators >= 2
}

fn is_valid_initial_character(byte: u8, allow_dash: bool) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || (allow_dash && byte == b'-')
}

fn is_valid_character(byte: u8, allow_dash: bool) -> bool {
    is_valid_initial_character(byte, allow_dash) || byte.is_ascii_digit()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortalIdentity(String);

impl PortalIdentity {
    pub fn for_instance(name: &InstanceName) -> Self {
        Self(format!("{IDENTITY_PREFIX}{}", name.as_str()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PortalIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_the_prefix_and_the_name() {
        let name = InstanceName::parse("brave").unwrap();
        assert_eq!(
            PortalIdentity::for_instance(&name).as_str(),
            "com.mudlej.wrappings.brave"
        );
    }

    #[test]
    fn three_elements_are_required() {
        assert!(!is_valid_app_name("com.mudlej"));
        assert!(is_valid_app_name("com.mudlej.wrappings.brave"));
    }

    #[test]
    fn dash_is_confined_to_the_final_element() {
        assert!(is_valid_app_name("com.mudlej.wrappings.brave-browser"));
        assert!(!is_valid_app_name("com.mudlej.wrappings-x.brave"));
    }

    #[test]
    fn length_limit_is_measured_in_bytes() {
        let at_limit = format!("{IDENTITY_PREFIX}{}", "a".repeat(234));
        let over_limit = format!("{IDENTITY_PREFIX}{}", "a".repeat(235));
        assert_eq!(at_limit.len(), 255);
        assert!(is_valid_app_name(&at_limit));
        assert!(!is_valid_app_name(&over_limit));
    }
}
