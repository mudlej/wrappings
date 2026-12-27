#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};

use wrappings_core::env::Env;
use wrappings_core::error::EnvError;
use wrappings_core::name::{INSTANCE_NAME_MAX, InstanceName};
use wrappings_core::paths::Paths;

const SOCKET_BUDGET: usize = 107;

fn home_only() -> Env {
    Env {
        home: Some(PathBuf::from("/home/dev")),
        ..Env::default()
    }
}

fn with_runtime() -> Env {
    Env {
        runtime_dir: Some(PathBuf::from("/run/user/1000")),
        ..home_only()
    }
}

#[test]
fn defaults_when_variables_absent() {
    let paths = Paths::from_env(&home_only()).unwrap();
    assert_eq!(paths.home(), Path::new("/home/dev"));
    assert_eq!(paths.config_dir(), Path::new("/home/dev/.config/wrappings"));
    assert_eq!(
        paths.presets_dir(),
        Path::new("/home/dev/.config/wrappings/presets")
    );
    assert_eq!(
        paths.instances_dir(),
        Path::new("/home/dev/.local/share/wrappings/instances")
    );
    assert_eq!(
        paths.applications_dir(),
        Path::new("/home/dev/.local/share/applications")
    );
    assert_eq!(
        paths.autostart_dir(),
        Path::new("/home/dev/.config/autostart")
    );
    assert_eq!(
        paths.data_dirs(),
        [
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share")
        ]
    );
}

#[test]
fn explicit_variables_used() {
    let env = Env {
        home: Some(PathBuf::from("/home/dev")),
        config_home: Some(PathBuf::from("/tmp/cfg")),
        data_home: Some(PathBuf::from("/tmp/data")),
        runtime_dir: Some(PathBuf::from("/tmp/run")),
        data_dirs: Some(vec![PathBuf::from("/opt/share")]),
        ..Env::default()
    };
    let paths = Paths::from_env(&env).unwrap();
    assert_eq!(paths.config_dir(), Path::new("/tmp/cfg/wrappings"));
    assert_eq!(paths.presets_dir(), Path::new("/tmp/cfg/wrappings/presets"));
    assert_eq!(paths.autostart_dir(), Path::new("/tmp/cfg/autostart"));
    assert_eq!(paths.data_dir(), Path::new("/tmp/data/wrappings"));
    assert_eq!(
        paths.instances_dir(),
        Path::new("/tmp/data/wrappings/instances")
    );
    assert_eq!(
        paths.applications_dir(),
        Path::new("/tmp/data/applications")
    );
    assert_eq!(paths.runtime_root().unwrap(), Path::new("/tmp/run"));
    assert_eq!(paths.data_dirs(), [PathBuf::from("/opt/share")]);
}

#[test]
fn relative_variables_ignored() {
    let env = Env {
        config_home: Some(PathBuf::from("relative/config")),
        data_dirs: Some(vec![PathBuf::from("also/relative")]),
        ..home_only()
    };
    let paths = Paths::from_env(&env).unwrap();
    assert_eq!(paths.config_dir(), Path::new("/home/dev/.config/wrappings"));
    assert_eq!(
        paths.data_dirs(),
        [
            PathBuf::from("/usr/local/share"),
            PathBuf::from("/usr/share")
        ]
    );
}

#[test]
fn missing_home_is_an_error() {
    let outcome = Paths::from_env(&Env::default());
    assert!(matches!(outcome, Err(EnvError::MissingHome)), "{outcome:?}");

    let relative = Env {
        home: Some(PathBuf::from("dev")),
        ..Env::default()
    };
    assert!(matches!(
        Paths::from_env(&relative),
        Err(EnvError::MissingHome)
    ));
}

#[test]
fn runtime_dir_absent_errors_only_when_used() {
    let paths = Paths::from_env(&home_only()).unwrap();
    assert_eq!(paths.config_dir(), Path::new("/home/dev/.config/wrappings"));
    let outcome = paths.runtime_dir();
    if let Ok(found) = &outcome {
        assert!(found.starts_with("/run/user"), "{found:?}");
        return;
    }
    assert!(
        matches!(outcome, Err(EnvError::NoRuntimeDir)),
        "{outcome:?}"
    );
}

#[test]
fn runtime_paths_are_namespaced_once() {
    let paths = Paths::from_env(&with_runtime()).unwrap();
    let name = InstanceName::parse("brave").unwrap();
    assert_eq!(
        paths.runtime_dir().unwrap(),
        PathBuf::from("/run/user/1000/wrappings")
    );
    assert_eq!(
        paths.instance_runtime_dir(&name).unwrap(),
        PathBuf::from("/run/user/1000/wrappings/brave")
    );
}

#[test]
fn document_dir_is_not_namespaced() {
    let paths = Paths::from_env(&with_runtime()).unwrap();
    let name = InstanceName::parse("brave").unwrap();
    assert_eq!(
        paths.document_dir(&name.identity()).unwrap(),
        PathBuf::from("/run/user/1000/doc/by-app/com.mudlej.wrappings.brave")
    );
}

#[test]
fn socket_budget_holds_at_the_name_limit() {
    let paths = Paths::from_env(&with_runtime()).unwrap();
    let longest = InstanceName::parse(&"a".repeat(INSTANCE_NAME_MAX)).unwrap();
    let socket = paths
        .instance_runtime_dir(&longest)
        .unwrap()
        .join("agent.sock");
    let length = socket.as_os_str().len();
    assert_eq!(length, SOCKET_BUDGET);
    assert!(length <= SOCKET_BUDGET);

    let one_longer = format!(
        "/run/user/1000/wrappings/{}/agent.sock",
        "a".repeat(INSTANCE_NAME_MAX + 1)
    );
    assert!(one_longer.len() > SOCKET_BUDGET);
}

#[test]
fn construction_touches_no_filesystem() {
    let env = Env {
        home: Some(PathBuf::from("/nowhere/at/all")),
        config_home: Some(PathBuf::from("/nowhere/at/all/config")),
        data_home: Some(PathBuf::from("/nowhere/at/all/data")),
        runtime_dir: Some(PathBuf::from("/nowhere/at/all/run")),
        ..Env::default()
    };
    let paths = Paths::from_env(&env).unwrap();
    assert!(!paths.instances_dir().exists());
    assert_eq!(
        paths.instances_dir(),
        Path::new("/nowhere/at/all/data/wrappings/instances")
    );
}
