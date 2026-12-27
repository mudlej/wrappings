use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::bridge::{DOCUMENTS_BUS, DOCUMENTS_OBJECT};
use crate::dbus::{BusName, InterfaceName, MemberName, ObjectPath, ObjectPathPattern, OwnPattern};
use crate::error::{SchemaError, ValidationIssue};
use crate::name::PresetName;
use crate::paths::Paths;
use crate::portal::{
    PORTAL_BUS, PORTAL_NAME_PREFIX, PORTAL_OBJECT, PORTAL_REQUEST_SUBTREE, PORTAL_SESSION_SUBTREE,
};
use crate::value::{ConfigPath, ContentHash, EnvVarName, Timestamp};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile<P> {
    pub schema_version: u32,
    pub windowing: Windowing,
    #[serde(default, skip_serializing_if = "is_false")]
    pub gpu: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub audio: bool,
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    pub theme: bool,
    pub launch: Launch,
    #[serde(default, skip_serializing_if = "Network::is_default")]
    pub network: Network,
    #[serde(default, skip_serializing_if = "Filesystem::is_default")]
    pub filesystem: Filesystem,
    #[serde(default, skip_serializing_if = "Portals::is_default")]
    pub portals: Portals,
    #[serde(default, skip_serializing_if = "Dbus::is_default")]
    pub dbus: Dbus,
    #[serde(default, skip_serializing_if = "Desktop::is_default")]
    pub desktop: Desktop,
    #[serde(default = "Option::default", skip_serializing_if = "Option::is_none")]
    pub preset: Option<P>,
}

pub type InstanceConfig = ConfigFile<PresetProvenance>;

impl InstanceConfig {
    pub fn desktop_application(executable: ConfigPath) -> Self {
        let mut config = Self::new(CONFIG_SCHEMA_VERSION, executable);
        config.gpu = true;
        config.portals.grants = BTreeSet::from([
            Portal::FileChooser,
            Portal::FileTransfer,
            Portal::OpenUri,
            Portal::Settings,
            Portal::Notification,
        ]);
        config
            .dbus
            .session
            .talk
            .push(BusName::from_known("org.freedesktop.Notifications"));
        config
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Windowing {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "wayland")]
    Wayland,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub executable: ConfigPath,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environment: BTreeMap<EnvVarName, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    #[serde(default)]
    pub mode: NetworkMode,
}

impl Network {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetworkMode {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "isolated")]
    Isolated,
    #[serde(rename = "full")]
    Full,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filesystem {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_write: Vec<ConfigPath>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only: Vec<ConfigPath>,
}

impl Filesystem {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Portals {
    #[serde(default, skip_serializing_if = "is_false")]
    pub app_marker: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub grants: BTreeSet<Portal>,
}

impl Portals {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn rules(&self) -> PortalRules {
        let mut rules = PortalRules {
            calls: Vec::new(),
            broadcasts: Vec::new(),
        };
        if self.grants.is_empty() {
            return rules;
        }

        let bus = BusName::from_known(PORTAL_BUS);
        let portal_object = ObjectPathPattern::Exact(ObjectPath::from_known(PORTAL_OBJECT));
        let request_subtree =
            ObjectPathPattern::Subtree(ObjectPath::from_known(PORTAL_REQUEST_SUBTREE));
        let session_subtree =
            ObjectPathPattern::Subtree(ObjectPath::from_known(PORTAL_SESSION_SUBTREE));

        for interface in [PROPERTIES_INTERFACE, INTROSPECTION_INTERFACE] {
            rules.calls.push(CallRule {
                name: bus.clone(),
                interface: InterfaceName::from_known(interface),
                member: None,
                object_path: Some(portal_object.clone()),
            });
        }
        if self.grants.contains(&Portal::FileTransfer) {
            let documents = BusName::from_known(DOCUMENTS_BUS);
            let object = ObjectPathPattern::Exact(ObjectPath::from_known(DOCUMENTS_OBJECT));
            for interface in [
                Portal::FileTransfer.interface(),
                InterfaceName::from_known(PROPERTIES_INTERFACE),
                InterfaceName::from_known(INTROSPECTION_INTERFACE),
            ] {
                rules.calls.push(CallRule {
                    name: documents.clone(),
                    interface,
                    member: None,
                    object_path: Some(object.clone()),
                });
            }
            rules.broadcasts.push(BroadcastRule {
                name: documents,
                interface: Portal::FileTransfer.interface(),
                member: Some(MemberName::from_known("TransferClosed")),
                object_path: object,
            });
        }
        for grant in &self.grants {
            if *grant == Portal::FileTransfer {
                continue;
            }
            rules.calls.push(CallRule {
                name: bus.clone(),
                interface: grant.interface(),
                member: None,
                object_path: Some(portal_object.clone()),
            });
        }
        rules.calls.push(CallRule {
            name: bus.clone(),
            interface: InterfaceName::from_known(REQUEST_INTERFACE),
            member: Some(MemberName::from_known("Close")),
            object_path: Some(request_subtree.clone()),
        });
        rules.calls.push(CallRule {
            name: bus.clone(),
            interface: InterfaceName::from_known(SESSION_INTERFACE),
            member: Some(MemberName::from_known("Close")),
            object_path: Some(session_subtree.clone()),
        });

        rules.broadcasts.push(BroadcastRule {
            name: bus.clone(),
            interface: InterfaceName::from_known(REQUEST_INTERFACE),
            member: Some(MemberName::from_known("Response")),
            object_path: request_subtree,
        });
        if self.grants.contains(&Portal::Settings) {
            rules.broadcasts.push(BroadcastRule {
                name: bus.clone(),
                interface: InterfaceName::from_known("org.freedesktop.portal.Settings"),
                member: Some(MemberName::from_known("SettingChanged")),
                object_path: portal_object,
            });
        }
        if self
            .grants
            .iter()
            .any(|grant| grant.uses_session_lifecycle())
        {
            rules.broadcasts.push(BroadcastRule {
                name: bus,
                interface: InterfaceName::from_known(SESSION_INTERFACE),
                member: Some(MemberName::from_known("Closed")),
                object_path: session_subtree,
            });
        }
        rules
    }
}

const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTION_INTERFACE: &str = "org.freedesktop.DBus.Introspectable";
const REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";
const SESSION_INTERFACE: &str = "org.freedesktop.portal.Session";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Portal {
    #[serde(rename = "file_chooser")]
    FileChooser,
    #[serde(rename = "file_transfer")]
    FileTransfer,
    #[serde(rename = "open_uri")]
    OpenUri,
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "notification")]
    Notification,
    #[serde(rename = "camera")]
    Camera,
    #[serde(rename = "screen_cast")]
    ScreenCast,
    #[serde(rename = "inhibit")]
    Inhibit,
    #[serde(rename = "global_shortcuts")]
    GlobalShortcuts,
    #[serde(rename = "trash")]
    Trash,
    #[serde(rename = "print")]
    Print,
    #[serde(rename = "background")]
    Background,
    #[serde(rename = "secret")]
    Secret,
}

impl Portal {
    pub const ALL: &'static [Self] = &[
        Self::FileChooser,
        Self::FileTransfer,
        Self::OpenUri,
        Self::Settings,
        Self::Notification,
        Self::Camera,
        Self::ScreenCast,
        Self::Inhibit,
        Self::GlobalShortcuts,
        Self::Trash,
        Self::Print,
        Self::Background,
        Self::Secret,
    ];

    pub fn keyword(self) -> &'static str {
        match self {
            Self::FileChooser => "file_chooser",
            Self::OpenUri => "open_uri",
            Self::Settings => "settings",
            Self::Notification => "notification",
            Self::Camera => "camera",
            Self::ScreenCast => "screen_cast",
            Self::Inhibit => "inhibit",
            Self::GlobalShortcuts => "global_shortcuts",
            Self::Trash => "trash",
            Self::Print => "print",
            Self::Background => "background",
            Self::Secret => "secret",
            Self::FileTransfer => "file_transfer",
        }
    }

    pub fn interface(self) -> InterfaceName {
        InterfaceName::from_known(match self {
            Self::FileChooser => "org.freedesktop.portal.FileChooser",
            Self::OpenUri => "org.freedesktop.portal.OpenURI",
            Self::Settings => "org.freedesktop.portal.Settings",
            Self::Notification => "org.freedesktop.portal.Notification",
            Self::Camera => "org.freedesktop.portal.Camera",
            Self::ScreenCast => "org.freedesktop.portal.ScreenCast",
            Self::Inhibit => "org.freedesktop.portal.Inhibit",
            Self::GlobalShortcuts => "org.freedesktop.portal.GlobalShortcuts",
            Self::Trash => "org.freedesktop.portal.Trash",
            Self::Print => "org.freedesktop.portal.Print",
            Self::Background => "org.freedesktop.portal.Background",
            Self::Secret => "org.freedesktop.portal.Secret",
            Self::FileTransfer => "org.freedesktop.portal.FileTransfer",
        })
    }

    fn uses_session_lifecycle(self) -> bool {
        matches!(
            self,
            Self::ScreenCast | Self::GlobalShortcuts | Self::Inhibit
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalRules {
    pub calls: Vec<CallRule>,
    pub broadcasts: Vec<BroadcastRule>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dbus {
    #[serde(default, skip_serializing_if = "BusPolicy::is_default")]
    pub session: BusPolicy,
    #[serde(default, skip_serializing_if = "BusPolicy::is_default")]
    pub system: BusPolicy,
}

impl Dbus {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusPolicy {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own: Vec<OwnPattern>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub talk: Vec<BusName>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub call: Vec<CallRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broadcast: Vec<BroadcastRule>,
}

impl BusPolicy {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallRule {
    pub name: BusName,
    pub interface: InterfaceName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<MemberName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_path: Option<ObjectPathPattern>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BroadcastRule {
    pub name: BusName,
    pub interface: InterfaceName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<MemberName>,
    pub object_path: ObjectPathPattern,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desktop {
    #[serde(default, skip_serializing_if = "is_false")]
    pub generate: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub autostart: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shadow_source: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ConfigPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Desktop {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetProvenance {
    pub name: PresetName,
    pub version: u32,
    pub source_hash: ContentHash,
    pub applied_at: Timestamp,
}

impl<P> ConfigFile<P> {
    pub fn portal_machinery_required(&self) -> bool {
        !self.portals.grants.is_empty()
    }

    pub fn sandbox_marker_required(&self) -> bool {
        self.portals.app_marker || self.portals.grants.contains(&Portal::OpenUri)
    }

    pub fn document_bridge_required(&self) -> bool {
        self.portals.grants.contains(&Portal::FileChooser)
            || self.portals.grants.contains(&Portal::FileTransfer)
    }

    pub fn validate_values(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();

        for (name, value) in &self.launch.environment {
            if value.contains('\0') {
                issues.push(ValidationIssue {
                    field: "launch.environment",
                    message: format!("the value of {name} contains a NUL byte"),
                    remedy: Some("remove the NUL byte from the value".to_owned()),
                });
            }
        }

        for (field, entries) in [
            ("filesystem.read_write", &self.filesystem.read_write),
            ("filesystem.read_only", &self.filesystem.read_only),
        ] {
            for entry in entries {
                if entry.as_str() == "/" {
                    issues.push(ValidationIssue {
                        field,
                        message: "/ is the whole filesystem".to_owned(),
                        remedy: Some(
                            "bind the specific directories the application needs".to_owned(),
                        ),
                    });
                }
            }
        }

        for entry in &self.filesystem.read_write {
            if self.filesystem.read_only.contains(entry) {
                issues.push(ValidationIssue {
                    field: "filesystem",
                    message: format!("{entry} appears in read_write and read_only"),
                    remedy: Some("keep the entry in one list".to_owned()),
                });
            }
        }

        check_bus_policy(&self.dbus.session, SESSION_FIELDS, &mut issues);
        check_bus_policy(&self.dbus.system, SYSTEM_FIELDS, &mut issues);

        if self.desktop.autostart && !self.desktop.generate {
            issues.push(ValidationIssue {
                field: "desktop.autostart",
                message: "autostart is set but generate is not".to_owned(),
                remedy: Some("set generate = true, or clear autostart".to_owned()),
            });
        }
        if self.desktop.shadow_source && !self.desktop.generate {
            issues.push(ValidationIssue {
                field: "desktop.shadow_source",
                message: "shadow_source is set but generate is not".to_owned(),
                remedy: Some("set generate = true, or clear shadow_source".to_owned()),
            });
        }

        issues
    }

    pub fn validate(&self, paths: &Paths) -> Result<(), Vec<ValidationIssue>> {
        let mut issues = self.validate_values();

        let executable = self.launch.executable.resolve(paths);
        if !executable.is_absolute() {
            issues.push(ValidationIssue {
                field: "launch.executable",
                message: format!("{} is not an absolute path", executable.display()),
                remedy: Some("give the full path of the installed binary".to_owned()),
            });
        } else if !executable.exists() {
            issues.push(ValidationIssue {
                field: "launch.executable",
                message: format!("{} does not exist", executable.display()),
                remedy: Some(
                    "install the application, or point launch.executable at the installed binary"
                        .to_owned(),
                ),
            });
        }

        for (field, entries) in [
            ("filesystem.read_write", &self.filesystem.read_write),
            ("filesystem.read_only", &self.filesystem.read_only),
        ] {
            for entry in entries {
                let resolved = entry.resolve(paths);
                if let Some(swallowed) = crate::owned::swallowed_by(paths, &resolved) {
                    let description = swallowed.description;
                    let (verb, remedy) = if swallowed.is_the_entry {
                        (
                            "is",
                            "remove this entry, the sandbox provides that path itself".to_owned(),
                        )
                    } else {
                        (
                            "contains",
                            format!(
                                "bind the subdirectories the application needs, so that {description} is left alone"
                            ),
                        )
                    };
                    issues.push(ValidationIssue {
                        field,
                        message: format!(
                            "{} {verb} {description}, which the sandbox replaces with its own",
                            resolved.display()
                        ),
                        remedy: Some(remedy),
                    });
                } else if resolved.starts_with(paths.instances_dir()) {
                    issues.push(ValidationIssue {
                        field,
                        message: format!(
                            "{} is inside the wrappings instances directory",
                            resolved.display()
                        ),
                        remedy: Some(
                            "the instance already has a private home, so it needs no bind"
                                .to_owned(),
                        ),
                    });
                }
            }
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues)
        }
    }
}

struct BusFields {
    own: &'static str,
    talk: &'static str,
    call: &'static str,
    broadcast: &'static str,
}

const SESSION_FIELDS: BusFields = BusFields {
    own: "dbus.session.own",
    talk: "dbus.session.talk",
    call: "dbus.session.call",
    broadcast: "dbus.session.broadcast",
};

const SYSTEM_FIELDS: BusFields = BusFields {
    own: "dbus.system.own",
    talk: "dbus.system.talk",
    call: "dbus.system.call",
    broadcast: "dbus.system.broadcast",
};

fn check_bus_policy(policy: &BusPolicy, fields: BusFields, issues: &mut Vec<ValidationIssue>) {
    for pattern in &policy.own {
        if is_portal_name(pattern.as_str()) {
            issues.push(portal_name_issue(fields.own, pattern.as_str()));
        }
    }
    for name in &policy.talk {
        if is_portal_name(name.as_str()) {
            issues.push(portal_name_issue(fields.talk, name.as_str()));
        }
    }
    for rule in &policy.call {
        if is_portal_name(rule.name.as_str()) {
            issues.push(portal_name_issue(fields.call, rule.name.as_str()));
        } else if rule.interface.is_portal() {
            issues.push(portal_name_issue(fields.call, rule.interface.as_str()));
        }
    }
    for rule in &policy.broadcast {
        if is_portal_name(rule.name.as_str()) {
            issues.push(portal_name_issue(fields.broadcast, rule.name.as_str()));
        } else if rule.interface.is_portal() {
            issues.push(portal_name_issue(fields.broadcast, rule.interface.as_str()));
        }
    }
}

fn is_portal_name(name: &str) -> bool {
    name.starts_with(PORTAL_NAME_PREFIX)
}

fn portal_name_issue(field: &'static str, name: &str) -> ValidationIssue {
    ValidationIssue {
        field,
        message: format!("{name} belongs to the desktop portal"),
        remedy: Some("grant portal access through portals.grants".to_owned()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ConfigSection {
    Windowing,
    Gpu,
    Audio,
    Launch,
    Network,
    Filesystem,
    Portals,
    Dbus,
    Desktop,
}

impl ConfigSection {
    pub fn applies_live(self) -> bool {
        matches!(self, Self::Desktop)
    }
}

pub fn changed_sections<A, B>(a: &ConfigFile<A>, b: &ConfigFile<B>) -> BTreeSet<ConfigSection> {
    let mut changed = BTreeSet::new();
    if a.windowing != b.windowing {
        changed.insert(ConfigSection::Windowing);
    }
    if a.gpu != b.gpu {
        changed.insert(ConfigSection::Gpu);
    }
    if a.audio != b.audio {
        changed.insert(ConfigSection::Audio);
    }
    if a.launch != b.launch {
        changed.insert(ConfigSection::Launch);
    }
    if a.network != b.network {
        changed.insert(ConfigSection::Network);
    }
    if a.filesystem != b.filesystem {
        changed.insert(ConfigSection::Filesystem);
    }
    if a.portals != b.portals {
        changed.insert(ConfigSection::Portals);
    }
    if a.dbus != b.dbus {
        changed.insert(ConfigSection::Dbus);
    }
    if a.desktop != b.desktop {
        changed.insert(ConfigSection::Desktop);
    }
    changed
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn enabled() -> bool {
    true
}

fn is_enabled(value: &bool) -> bool {
    *value
}

#[derive(Debug, Deserialize)]
struct VersionProbe {
    schema_version: Option<u32>,
}

pub fn probe_version(path: &Path, text: &str, supported: u32) -> Result<u32, SchemaError> {
    let probe: VersionProbe = toml::from_str(text).map_err(|source| SchemaError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    match probe.schema_version {
        None => Err(SchemaError::VersionMissing {
            path: path.to_path_buf(),
            supported,
        }),
        Some(0) => Err(SchemaError::VersionInvalid {
            path: path.to_path_buf(),
            found: 0,
            supported,
        }),
        Some(found) => Ok(found),
    }
}

pub fn check_version(path: &Path, text: &str, supported: u32) -> Result<u32, SchemaError> {
    let found = probe_version(path, text, supported)?;
    if found > supported {
        return Err(SchemaError::VersionTooNew {
            path: path.to_path_buf(),
            found,
            supported,
        });
    }
    Ok(found)
}

pub fn parse<P: DeserializeOwned>(
    path: &Path,
    text: &str,
    supported: u32,
) -> Result<ConfigFile<P>, SchemaError> {
    check_version(path, text, supported)?;
    toml::from_str(text).map_err(|source| SchemaError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

pub fn parse_instance(path: &Path, text: &str) -> Result<InstanceConfig, SchemaError> {
    parse(path, text, CONFIG_SCHEMA_VERSION)
}

pub fn render<P: Serialize>(config: &ConfigFile<P>) -> Result<String, SchemaError> {
    toml::to_string(config).map_err(|source| SchemaError::Serialize { source })
}

impl<P> ConfigFile<P> {
    pub fn new(schema_version: u32, executable: ConfigPath) -> Self {
        Self {
            schema_version,
            windowing: Windowing::Wayland,
            gpu: false,
            audio: false,
            theme: true,
            launch: Launch {
                executable,
                flags: Vec::new(),
                args: Vec::new(),
                environment: BTreeMap::new(),
            },
            network: Network::default(),
            filesystem: Filesystem::default(),
            portals: Portals::default(),
            dbus: Dbus::default(),
            desktop: Desktop::default(),
            preset: None,
        }
    }
}
