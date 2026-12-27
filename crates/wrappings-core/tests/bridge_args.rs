#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::str::FromStr;

use support::{TestEnv, canonical_host, demo, words};
use wrappings_core::bridge::{self, InstanceId, Verdict};
use wrappings_core::config::{ConfigFile, InstanceConfig, Portal, Windowing};
use wrappings_core::name::InstanceName;
use wrappings_core::paths::Paths;
use wrappings_core::portal::PortalIdentity;
use wrappings_core::proxy::{self, Bus};
use wrappings_core::value::ConfigPath;

fn picker() -> InstanceConfig {
    let mut config = support::TestEnv::config();
    config.windowing = Windowing::None;
    config.portals.grants = [Portal::FileChooser].into_iter().collect();
    config
}

fn session() -> Bus {
    Bus {
        address: "unix:path=/run/host-bus,guid=abc".to_owned(),
        socket: PathBuf::from("/rt/wrappings/demo/bus"),
    }
}

fn system() -> Bus {
    Bus {
        address: "unix:path=/run/dbus/system_bus_socket".to_owned(),
        socket: PathBuf::from("/rt/wrappings/demo/system-bus"),
    }
}

#[test]
fn the_proxy_wrapper_renders_exactly() {
    let host = canonical_host();
    let session = session();
    let system = system();
    let rendered = words(&proxy::wrapper(&proxy::Wrapper {
        bwrap: Path::new("/usr/bin/bwrap"),
        host: &host,
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        runtime_dir: Path::new("/rt/wrappings/demo"),
        session: Some(&session),
        system: Some(&system),
        marker_fd: 7,
        status_fd: 9,
    }));

    let expected: Vec<String> = "/usr/bin/bwrap
--ro-bind /usr /usr
--symlink usr/bin /bin
--symlink usr/lib /lib
--symlink usr/lib64 /lib64
--symlink usr/sbin /sbin
--ro-bind /etc /etc
--proc /proc
--dev /dev
--dir /tmp
--ro-bind /usr/bin/xdg-dbus-proxy /usr/bin/xdg-dbus-proxy
--bind /rt/wrappings/demo /rt/wrappings/demo
--ro-bind /run/host-bus /run/host-bus
--ro-bind /run/dbus/system_bus_socket /run/dbus/system_bus_socket
--perms 0600 --file 7 /.flatpak-info
--die-with-parent
--json-status-fd 9
--"
    .split_whitespace()
    .map(str::to_owned)
    .collect();
    assert_eq!(rendered, expected);
}

#[test]
fn the_wrapper_becomes_the_program_the_launch_starts() {
    let host = canonical_host();
    let config = picker();
    let session = session();
    let mut invocation = proxy::invocation(&proxy::Request {
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        config: &config,
        session: Some(&session),
        system: None,
        ready_fd: 5,
        log: false,
    });
    invocation.wrapper = proxy::wrapper(&proxy::Wrapper {
        bwrap: Path::new("/usr/bin/bwrap"),
        host: &host,
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        runtime_dir: Path::new("/rt/wrappings/demo"),
        session: Some(&session),
        system: None,
        marker_fd: 7,
        status_fd: 9,
    });

    let program = invocation.program();
    assert_eq!(program.name, "/usr/bin/bwrap");
    let args = words(&program.args);
    let end = args.iter().position(|word| word == "--").unwrap();
    assert_eq!(args[end + 1], "/usr/bin/xdg-dbus-proxy");
    assert_eq!(args[end + 2], "--fd=5");
    assert!(args[end + 3..].iter().any(|word| word == "--filter"));
}

#[test]
fn an_address_with_no_path_binds_nothing() {
    let host = canonical_host();
    let abstract_bus = Bus {
        address: "unix:abstract=/tmp/dbus-abc".to_owned(),
        socket: PathBuf::from("/rt/wrappings/demo/bus"),
    };
    let rendered = words(&proxy::wrapper(&proxy::Wrapper {
        bwrap: Path::new("/usr/bin/bwrap"),
        host: &host,
        program: Path::new("/usr/bin/xdg-dbus-proxy"),
        runtime_dir: Path::new("/rt/wrappings/demo"),
        session: Some(&abstract_bus),
        system: None,
        marker_fd: 7,
        status_fd: 9,
    }));
    assert!(
        !rendered.iter().any(|word| word.contains("abstract")),
        "{rendered:?}"
    );
    assert_eq!(
        rendered.iter().filter(|word| *word == "--ro-bind").count(),
        3,
        "{rendered:?}"
    );
}

#[test]
fn the_document_bind_targets_the_mount_not_the_by_app_path() {
    let env = TestEnv::new();
    let paths = env.paths();
    let identity = PortalIdentity::for_instance(&demo());
    let source = paths.document_dir(&identity).unwrap();
    let destination = paths.documents_dir().unwrap();

    assert_eq!(
        source,
        destination.join("by-app").join("com.mudlej.wrappings.demo"),
        "the source is the access controlled view for our identity"
    );
    assert_ne!(
        source, destination,
        "the destination is the mountpoint the portal names in the uri it returns"
    );
    assert!(destination.ends_with("doc"));
}

#[test]
fn the_bwrapinfo_text_is_what_the_portal_parses() {
    let text = bridge::bwrapinfo_text(4184126);
    assert_eq!(text, "{\"child-pid\": 4184126}\n");
    assert_eq!(bridge::child_pid_of(&text), Some(4184126));
}

#[test]
fn an_invalid_identity_is_refused_before_launch() {
    let refused = [
        ("[Instance]\ninstance-id=wrappings-demo\n", "no name"),
        (
            "[Application]\nname=wrappings\n\n[Instance]\ninstance-id=wrappings-demo\n",
            "one element",
        ),
        (
            "[Application]\nname=com.mudlej.wrappings.de mo\n\n[Instance]\ninstance-id=wrappings-demo\n",
            "a space",
        ),
        (
            "[Application]\nname=com.mudlej.wrappings.demo\n",
            "no instance-id",
        ),
        (
            "[Application]\nname=com.mudlej.wrappings.demo\n\n[Instance]\ninstance-id=\n",
            "an empty instance-id",
        ),
        ("just a line\n", "not a key file"),
    ];
    for (text, why) in refused {
        assert!(!bridge::verdict_of(text).accepted(), "{why}");
    }
    assert!(bridge::marker(&demo()).verdict.accepted());
}

#[test]
fn the_instance_id_is_the_directory_name() {
    let env = TestEnv::new();
    let id = InstanceId::for_instance(&demo());
    let path = env.paths().instance_bwrapinfo(&id).unwrap();
    let marker = bridge::marker(&demo());

    let directory = path.parent().unwrap().file_name().unwrap();
    assert_eq!(directory, id.as_str());
    assert!(
        marker
            .text
            .contains(&format!("instance-id={}\n", id.as_str())),
        "{}",
        marker.text
    );
    assert_eq!(
        path.parent().unwrap().parent().unwrap(),
        env.paths().runtime_root().unwrap().join(".flatpak")
    );
    assert_eq!(path.file_name().unwrap(), "bwrapinfo.json");
}

#[test]
fn the_bwrapinfo_file_is_written_and_removed_where_the_portal_looks() {
    let env = TestEnv::new();
    let paths = env.paths();
    let id = InstanceId::for_instance(&demo());
    let published = bridge::publish(&paths, &id, 4242).unwrap();
    let written = published.path().to_path_buf();
    assert_eq!(
        std::fs::read_to_string(&written).unwrap(),
        "{\"child-pid\": 4242}\n"
    );

    drop(published);
    assert!(
        !written.exists(),
        "the file outlived the value that owns it"
    );
    assert!(!written.parent().unwrap().exists());
}

#[test]
fn the_activation_names_the_document_portal_on_the_bus_we_proxy() {
    let program = bridge::activation(Path::new("/usr/bin/dbus-send"), "unix:path=/run/host-bus");
    assert_eq!(program.name, "/usr/bin/dbus-send");
    assert_eq!(
        words(&program.args),
        [
            "--bus=unix:path=/run/host-bus",
            "--print-reply",
            "--dest=org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.Documents.GetMountPoint",
        ]
    );
}

#[test]
fn the_marker_and_the_document_path_agree_on_the_identity() {
    let name = InstanceName::parse("obsidian").unwrap();
    let paths = Paths::from_env(&support::canonical_env()).unwrap();
    let identity = PortalIdentity::for_instance(&name);
    let marker = bridge::marker(&name);

    assert!(marker.text.contains(&format!("name={identity}\n")));
    assert_eq!(
        paths.document_dir(&identity).unwrap(),
        PathBuf::from("/rt/doc/by-app/com.mudlej.wrappings.obsidian")
    );
    assert_eq!(
        marker.verdict,
        Verdict::Sandboxed {
            group: "Application".to_owned(),
            identity: identity.as_str().to_owned(),
            instance: "wrappings-obsidian".to_owned(),
        }
    );
}

#[test]
fn a_configured_bind_of_the_document_directory_is_refused() {
    let paths = Paths::from_env(&support::canonical_env()).unwrap();
    let mut config: InstanceConfig = ConfigFile::new(
        wrappings_core::config::CONFIG_SCHEMA_VERSION,
        ConfigPath::from_str("/bin/sh").unwrap(),
    );
    config.filesystem.read_write = vec![ConfigPath::from_str("/rt/doc").unwrap()];
    let issues = config.validate(&paths).unwrap_err();
    assert!(
        issues.iter().any(|issue| issue
            .message
            .contains("the directory the file picker's results appear in")),
        "{issues:?}"
    );
}

fn grant_at(paths: &Paths, name: &InstanceName, id: &str, file: &str) {
    let identity = PortalIdentity::for_instance(name);
    let directory = paths.document_dir(&identity).unwrap().join(id);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(file), "held").unwrap();
}

#[test]
fn the_grants_are_the_documents_the_portal_left_for_the_instance() {
    let test = support::TestEnv::new();
    let paths = test.paths();
    let name = demo();
    assert_eq!(bridge::grants(&paths, &name).unwrap(), Vec::new());
    grant_at(&paths, &name, "1a2b3c", "notes.pdf");
    grant_at(&paths, &name, "0f9e8d", "budget.ods");
    let held = bridge::grants(&paths, &name).unwrap();
    assert_eq!(
        held,
        vec![
            bridge::Grant {
                id: "0f9e8d".to_owned(),
                file: "budget.ods".to_owned(),
            },
            bridge::Grant {
                id: "1a2b3c".to_owned(),
                file: "notes.pdf".to_owned(),
            },
        ]
    );
}

#[test]
fn clearing_a_grant_revokes_every_permission_for_this_instance_alone() {
    let test = support::TestEnv::new();
    let paths = test.paths();
    let name = demo();
    grant_at(&paths, &name, "1a2b3c", "notes.pdf");
    let runner = support::RecordingRunner::new().locating("dbus-send", "/usr/bin/dbus-send");
    let cleared = bridge::clear_grants(&runner, &paths, "unix:path=/run/host-bus", &name).unwrap();
    assert_eq!(cleared, 1);
    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].name,
        std::ffi::OsString::from("/usr/bin/dbus-send")
    );
    assert_eq!(
        words(&calls[0].args),
        vec![
            "--bus=unix:path=/run/host-bus",
            "--print-reply",
            "--dest=org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.Documents.RevokePermissions",
            "string:1a2b3c",
            "string:com.mudlej.wrappings.demo",
            "array:string:read,write,grant-permissions,delete",
        ]
    );
}

#[test]
fn clearing_reports_the_document_the_portal_refused_to_revoke() {
    let test = support::TestEnv::new();
    let paths = test.paths();
    let name = demo();
    grant_at(&paths, &name, "1a2b3c", "notes.pdf");
    let runner = support::RecordingRunner::new()
        .locating("dbus-send", "/usr/bin/dbus-send")
        .returning(wrappings_core::exec::Outcome {
            status: Some(1),
            stdout: Vec::new(),
            stderr: b"Error org.freedesktop.DBus.Error.AccessDenied: not yours\n".to_vec(),
        });
    let error =
        bridge::clear_grants(&runner, &paths, "unix:path=/run/host-bus", &name).unwrap_err();
    assert!(
        error.contains("com.mudlej.wrappings.demo kept notes.pdf"),
        "{error}"
    );
    assert!(error.contains("AccessDenied"), "{error}");
}

#[test]
fn clearing_nothing_asks_the_bus_for_nothing() {
    let test = support::TestEnv::new();
    let runner = support::RecordingRunner::new().locating("dbus-send", "/usr/bin/dbus-send");
    let cleared =
        bridge::clear_grants(&runner, &test.paths(), "unix:path=/run/host-bus", &demo()).unwrap();
    assert_eq!(cleared, 0);
    assert!(runner.calls().is_empty());
}
