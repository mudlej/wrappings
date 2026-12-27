#![forbid(unsafe_code)]

pub mod bridge;
pub mod config;
pub mod dbus;
pub mod dbuslog;
pub mod desktop;
pub mod doctor;
pub mod entry;
pub mod env;
pub mod error;
pub mod exec;
pub mod fsatomic;
pub mod handlers;
pub mod handoff;
pub mod hiding;
pub mod host;
pub mod launch;
pub mod lock;
pub mod migrate;
pub mod name;
pub mod network;
pub mod openers;
pub mod owned;
pub mod paths;
pub mod portal;
pub mod preset;
pub mod proxy;
pub mod sandbox;
pub mod scope;
pub mod seccomp;
pub mod setup;
pub mod single_file;
pub mod state;
pub mod store;
pub mod system;
pub mod theme;
pub mod update;
pub mod value;

pub use bridge::InstanceId;
pub use config::{ConfigFile, InstanceConfig, Portal, PortalRules, Windowing};
pub use env::Env;
pub use error::{
    DesktopError, EnvError, Error, IoAction, IoError, IoResultExt, NameError, PresetError,
    SchemaError, StoreError, ValidationIssue,
};
pub use exec::{HostRunner, Outcome, Program, Runner};
pub use name::{INSTANCE_NAME_MAX, InstanceName, PresetName};
pub use paths::Paths;
pub use portal::{PortalIdentity, is_valid_app_name};
pub use value::{ConfigPath, ContentHash, EnvVarName, Timestamp, ValueError};
