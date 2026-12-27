use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::name::InstanceName;
use crate::paths::Paths;
use crate::portal::{self, PortalIdentity};

pub const ID_PREFIX: &str = "wrappings-";
pub const MARKER_PATH: &str = "/.flatpak-info";
pub const MARKER_MEMFD: &str = "wrappings-flatpak-info";
pub const APPLICATION_GROUP: &str = "Application";
pub const RUNTIME_GROUP: &str = "Runtime";
pub const INSTANCE_GROUP: &str = "Instance";
pub const NAME_KEY: &str = "name";
pub const INSTANCE_ID_KEY: &str = "instance-id";
pub const CHILD_PID_KEY: &str = "child-pid";
pub const EXIT_CODE_KEY: &str = "exit-code";
pub const DESKTOP_ENTRY_GROUP: &str = "Desktop Entry";
pub const FLATPAK_KEY: &str = "X-Flatpak";
pub const DBUS_SEND: &str = "dbus-send";
pub const DOCUMENTS_BUS: &str = "org.freedesktop.portal.Documents";
pub const DOCUMENTS_OBJECT: &str = "/org/freedesktop/portal/documents";
pub const DOCUMENTS_MOUNT_POINT: &str = "org.freedesktop.portal.Documents.GetMountPoint";
pub const DOCUMENTS_REVOKE: &str = "org.freedesktop.portal.Documents.RevokePermissions";
pub const PERMISSIONS: [&str; 4] = ["read", "write", "grant-permissions", "delete"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId(String);

impl InstanceId {
    pub fn for_instance(name: &InstanceName) -> Self {
        Self(format!("{ID_PREFIX}{}", name.as_str()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Sandboxed {
        group: String,
        identity: String,
        instance: String,
    },
    Unreadable {
        line: String,
    },
    NoName {
        group: String,
    },
    InvalidName {
        name: String,
    },
    NoInstanceId,
    EmptyInstanceId,
}

impl Verdict {
    pub fn accepted(&self) -> bool {
        matches!(self, Self::Sandboxed { .. })
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sandboxed {
                group,
                identity,
                instance,
            } => write!(f, "[{group}] names {identity} as instance {instance}"),
            Self::Unreadable { line } => {
                write!(
                    f,
                    "the line {line} is neither a group nor a key and a value"
                )
            }
            Self::NoName { group } => write!(f, "[{group}] has no {NAME_KEY}"),
            Self::InvalidName { name } => {
                write!(f, "{name} is not a name the desktop portal accepts")
            }
            Self::NoInstanceId => write!(f, "[{INSTANCE_GROUP}] has no {INSTANCE_ID_KEY}"),
            Self::EmptyInstanceId => write!(f, "[{INSTANCE_GROUP}] has an empty {INSTANCE_ID_KEY}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub text: String,
    pub verdict: Verdict,
}

pub fn marker(name: &InstanceName) -> Marker {
    let text = marker_text(
        &PortalIdentity::for_instance(name),
        &InstanceId::for_instance(name),
    );
    let verdict = verdict_of(&text);
    Marker { text, verdict }
}

pub fn marker_text(identity: &PortalIdentity, instance: &InstanceId) -> String {
    format!(
        "[{APPLICATION_GROUP}]\n{NAME_KEY}={identity}\n\n[{INSTANCE_GROUP}]\n{INSTANCE_ID_KEY}={instance}\n"
    )
}

pub fn verdict_of(text: &str) -> Verdict {
    let mut values: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut groups: Vec<String> = Vec::new();
    let mut group: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(named) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            group = Some(named.to_owned());
            groups.push(named.to_owned());
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            return Verdict::Unreadable {
                line: trimmed.to_owned(),
            };
        };
        let Some(group) = &group else {
            return Verdict::Unreadable {
                line: trimmed.to_owned(),
            };
        };
        values.insert(
            (group.clone(), key.trim_end().to_owned()),
            value.trim_start().to_owned(),
        );
    }

    let group = if groups.iter().any(|named| named == RUNTIME_GROUP) {
        RUNTIME_GROUP
    } else {
        APPLICATION_GROUP
    };
    let Some(identity) = values.get(&(group.to_owned(), NAME_KEY.to_owned())) else {
        return Verdict::NoName {
            group: group.to_owned(),
        };
    };
    if !portal::is_valid_app_name(identity) {
        return Verdict::InvalidName {
            name: identity.clone(),
        };
    }
    let Some(instance) = values.get(&(INSTANCE_GROUP.to_owned(), INSTANCE_ID_KEY.to_owned()))
    else {
        return Verdict::NoInstanceId;
    };
    if instance.is_empty() {
        return Verdict::EmptyInstanceId;
    }
    Verdict::Sandboxed {
        group: group.to_owned(),
        identity: identity.clone(),
        instance: instance.clone(),
    }
}

pub fn bwrapinfo_text(child_pid: u32) -> String {
    format!("{{\"{CHILD_PID_KEY}\": {child_pid}}}\n")
}

pub fn child_pid_of(line: &str) -> Option<u32> {
    let quoted = format!("\"{CHILD_PID_KEY}\"");
    let rest = line.split_once(&quoted)?.1;
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|pid| *pid != 0)
}

#[derive(Debug)]
pub struct Published {
    path: PathBuf,
}

impl Published {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(directory) = self.path.parent() {
            let _ = std::fs::remove_dir(directory);
        }
    }
}

pub fn publish(paths: &Paths, id: &InstanceId, child_pid: u32) -> Result<Published, Error> {
    let path = paths.instance_bwrapinfo(id)?;
    if let Some(directory) = path.parent() {
        fsatomic::create_dir_all(directory)?;
    }
    fsatomic::write_replacing(&path, &bwrapinfo_text(child_pid))?;
    Ok(Published { path })
}

pub fn activation(program: &Path, address: &str) -> Program {
    Program::new(
        program,
        [
            format!("--bus={address}"),
            "--print-reply".to_owned(),
            format!("--dest={DOCUMENTS_BUS}"),
            DOCUMENTS_OBJECT.to_owned(),
            DOCUMENTS_MOUNT_POINT.to_owned(),
        ],
    )
}

pub fn activate(runner: &dyn Runner, address: &str) -> Result<(), String> {
    let Some(program) = runner.locate(DBUS_SEND) else {
        return Err(format!(
            "the document portal could not be activated, {DBUS_SEND} is not on PATH"
        ));
    };
    match runner.run(&activation(&program, address)) {
        Ok(outcome) if outcome.succeeded() => Ok(()),
        Ok(outcome) => Err(format!(
            "the document portal could not be started, {DOCUMENTS_BUS} answered {}",
            first_line(&outcome.stderr_text())
        )),
        Err(error) => Err(format!("the document portal could not be started, {error}")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Grant {
    pub id: String,
    pub file: String,
}

pub fn grants(paths: &Paths, name: &InstanceName) -> Result<Vec<Grant>, Error> {
    let identity = PortalIdentity::for_instance(name);
    let directory = paths.document_dir(&identity)?;
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        let file = std::fs::read_dir(entry.path())
            .ok()
            .and_then(|mut held| held.next())
            .and_then(Result::ok)
            .map(|held| held.file_name().to_string_lossy().into_owned())
            .unwrap_or_else(|| id.clone());
        found.push(Grant { id, file });
    }
    found.sort();
    Ok(found)
}

pub fn revocation(program: &Path, address: &str, identity: &PortalIdentity, id: &str) -> Program {
    Program::new(
        program,
        [
            format!("--bus={address}"),
            "--print-reply".to_owned(),
            format!("--dest={DOCUMENTS_BUS}"),
            DOCUMENTS_OBJECT.to_owned(),
            DOCUMENTS_REVOKE.to_owned(),
            format!("string:{id}"),
            format!("string:{}", identity.as_str()),
            format!("array:string:{}", PERMISSIONS.join(",")),
        ],
    )
}

pub fn clear_grants(
    runner: &dyn Runner,
    paths: &Paths,
    address: &str,
    name: &InstanceName,
) -> Result<usize, String> {
    let held = grants(paths, name).map_err(|error| error.to_string())?;
    if held.is_empty() {
        return Ok(0);
    }
    let Some(program) = runner.locate(DBUS_SEND) else {
        return Err(format!(
            "the grants could not be cleared, {DBUS_SEND} is not on PATH"
        ));
    };
    let identity = PortalIdentity::for_instance(name);
    let mut cleared = 0;
    for grant in &held {
        match runner.run(&revocation(&program, address, &identity, &grant.id)) {
            Ok(outcome) if outcome.succeeded() => cleared += 1,
            Ok(outcome) => {
                return Err(format!(
                    "{} kept {}, {DOCUMENTS_BUS} answered {}",
                    identity.as_str(),
                    grant.file,
                    first_line(&outcome.stderr_text())
                ));
            }
            Err(error) => {
                return Err(format!(
                    "{} kept {}, {error}",
                    identity.as_str(),
                    grant.file
                ));
            }
        }
    }
    Ok(cleared)
}

pub fn entry_claims_flatpak(text: &str) -> bool {
    let mut group = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(named) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            group = Some(named.to_owned());
            continue;
        }
        if group.as_deref() != Some(DESKTOP_ENTRY_GROUP) {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=')
            && key.trim_end() == FLATPAK_KEY
            && !value.trim().is_empty()
        {
            return true;
        }
    }
    false
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("nothing")
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> InstanceName {
        InstanceName::parse("demo").unwrap()
    }

    #[test]
    fn the_marker_is_two_groups_in_a_fixed_order() {
        let marker = marker(&demo());
        assert_eq!(
            marker.text,
            "[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=wrappings-demo\n"
        );
        assert_eq!(
            marker.verdict,
            Verdict::Sandboxed {
                group: "Application".to_owned(),
                identity: "com.mudlej.wrappings.demo".to_owned(),
                instance: "wrappings-demo".to_owned(),
            }
        );
    }

    #[test]
    fn the_identifier_is_the_prefix_and_the_instance_name() {
        assert_eq!(InstanceId::for_instance(&demo()).as_str(), "wrappings-demo");
    }

    #[test]
    fn a_runtime_group_wins_and_is_reported() {
        let verdict = verdict_of(
            "[Runtime]\nname=org.other.Runtime\n\n[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=wrappings-demo\n",
        );
        assert_eq!(
            verdict,
            Verdict::Sandboxed {
                group: "Runtime".to_owned(),
                identity: "org.other.Runtime".to_owned(),
                instance: "wrappings-demo".to_owned(),
            }
        );
    }

    #[test]
    fn every_missing_part_is_named() {
        assert_eq!(
            verdict_of("[Application]\nname=com.mudlej.wrappings.demo\n"),
            Verdict::NoInstanceId
        );
        assert_eq!(
            verdict_of(
                "[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=\n"
            ),
            Verdict::EmptyInstanceId
        );
        assert_eq!(
            verdict_of("[Instance]\ninstance-id=wrappings-demo\n"),
            Verdict::NoName {
                group: "Application".to_owned()
            }
        );
        assert_eq!(
            verdict_of("[Application]\nname=wrappings\n\n[Instance]\ninstance-id=x\n"),
            Verdict::InvalidName {
                name: "wrappings".to_owned()
            }
        );
        assert_eq!(
            verdict_of("[Application]\ncom.mudlej.wrappings.demo\n"),
            Verdict::Unreadable {
                line: "com.mudlej.wrappings.demo".to_owned()
            }
        );
    }

    #[test]
    fn the_bwrapinfo_text_carries_one_member() {
        assert_eq!(bwrapinfo_text(4184126), "{\"child-pid\": 4184126}\n");
    }

    #[test]
    fn the_child_pid_is_read_out_of_the_status_line() {
        assert_eq!(
            child_pid_of("{ \"child-pid\": 4184126, \"mnt-namespace\": 4026534020 }"),
            Some(4184126)
        );
        assert_eq!(child_pid_of("{\"child-pid\":7}"), Some(7));
        assert_eq!(child_pid_of("{ \"child-pid\": 0 }"), None);
        assert_eq!(child_pid_of("{ \"exit-code\": 0 }"), None);
        assert_eq!(child_pid_of(""), None);
    }

    #[test]
    fn the_flatpak_key_is_read_only_in_the_desktop_entry_group() {
        assert!(entry_claims_flatpak(
            "[Desktop Entry]\nName=Demo\nX-Flatpak=org.example.Demo\n"
        ));
        assert!(!entry_claims_flatpak(
            "[Desktop Entry]\nName=Demo\nX-Flatpak-RenamedFrom=org.example.Old;\n"
        ));
        assert!(!entry_claims_flatpak(
            "[Desktop Entry]\nName=Demo\n\n[Desktop Action new]\nX-Flatpak=org.example.Demo\n"
        ));
        assert!(!entry_claims_flatpak("[Desktop Entry]\nX-Flatpak=\n"));
    }
}
