#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use support::{at, canonical_config, canonical_env, canonical_host, demo, words};
use wrappings_core::config::{InstanceConfig, NetworkMode, Portal, Windowing};
use wrappings_core::env::Env;
use wrappings_core::host::{Found, GpuHost, Host, Kind, RootEntry};
use wrappings_core::name::InstanceName;
use wrappings_core::owned;
use wrappings_core::paths::Paths;
use wrappings_core::sandbox::{self, Agent, Buses, Op, Request, Sandbox, Seccomp};
use wrappings_core::state::DegradedKind;
use wrappings_core::theme::Theme;
use wrappings_core::value::{ConfigPath, EnvVarName};

struct Case {
    buses: Buses,
    name: InstanceName,
    config: InstanceConfig,
    host: Host,
    env: Env,
    read_write: Vec<Found>,
    read_only: Vec<Found>,
    theme: Option<Theme>,
    openers: Option<PathBuf>,
    documents: Option<Found>,
    app_marker: Option<i32>,
    resolv_conf: Option<i32>,
    isolated: bool,
    json_status: Option<i32>,
    agent: Option<Agent>,
    arguments: Vec<OsString>,
    seccomp: Seccomp,
}

impl Case {
    fn canonical() -> Self {
        Self {
            buses: Buses {
                session: Some(PathBuf::from("/rt/wrappings/demo/bus")),
                system: Some(PathBuf::from("/rt/wrappings/demo/system-bus")),
            },
            name: demo(),
            config: canonical_config(),
            host: canonical_host(),
            env: canonical_env(),
            read_write: vec![Found::Present(PathBuf::from("/h/Downloads"))],
            read_only: vec![Found::Absent(PathBuf::from("/h/Documents"))],
            theme: None,
            openers: None,
            documents: None,
            app_marker: None,
            resolv_conf: None,
            isolated: false,
            json_status: None,
            agent: Some(Agent {
                program: PathBuf::from("/usr/bin/wrappings-agent"),
                socket_fd: 9,
                lifeline_fd: 10,
            }),
            arguments: Vec::new(),
            seccomp: Seccomp::Descriptor(3),
        }
    }

    fn bare() -> Self {
        let mut case = Self::canonical();
        case.config.audio = false;
        case.config.windowing = Windowing::None;
        case.config.launch.flags.clear();
        case.config.launch.environment.clear();
        case.config.filesystem.read_write.clear();
        case.config.filesystem.read_only.clear();
        case.read_write.clear();
        case.read_only.clear();
        case
    }

    fn paths(&self) -> Paths {
        Paths::from_env(&self.env).unwrap()
    }

    fn resolve(&self) -> Sandbox {
        let paths = self.paths();
        sandbox::resolve(&Request {
            buses: &self.buses,
            name: &self.name,
            config: &self.config,
            host: &self.host,
            paths: &paths,
            env: &self.env,
            read_write: &self.read_write,
            read_only: &self.read_only,
            theme: self.theme.as_ref(),
            openers: self.openers.as_deref(),
            documents: self.documents.as_ref(),
            app_marker: self.app_marker,
            resolv_conf: self.resolv_conf,
            isolated: self.isolated,
            json_status: self.json_status,
            agent: self.agent.as_ref(),
            arguments: &self.arguments,
            seccomp: &self.seccomp,
            at: at(),
        })
    }

    fn rendered(&self) -> Vec<String> {
        words(&sandbox::render(&self.resolve()))
    }
}

fn index_of(rendered: &[String], value: &str) -> usize {
    rendered
        .iter()
        .position(|argument| argument == value)
        .unwrap_or_else(|| panic!("{value} is not in {rendered:?}"))
}

fn operand_index(sandbox: &Sandbox, wanted: &Op) -> usize {
    sandbox
        .ops
        .iter()
        .position(|op| op == wanted)
        .unwrap_or_else(|| panic!("{wanted:?} is not in {:?}", sandbox.ops))
}

#[test]
fn the_canonical_instance_renders_exactly() {
    let case = Case::canonical();
    let home = case.paths().instance_home(&demo());
    let expected: Vec<String> = format!(
        "--unshare-user
--unshare-ipc
--unshare-pid
--unshare-uts
--unshare-cgroup-try
--unshare-net
--new-session
--die-with-parent
--as-pid-1
--ro-bind /usr /usr
--ro-bind /usr/bin/wrappings-agent /run/wrappings/agent
--ro-bind-try /opt /opt
--symlink usr/bin /bin
--symlink usr/lib /lib
--symlink usr/lib64 /lib64
--symlink usr/sbin /sbin
--ro-bind /etc /etc
--ro-bind-try /var/lib/ca-certificates /var/lib/ca-certificates
--proc /proc
--dev /dev
--dir /tmp
--dir /var
--perms 0700 --dir /sys
--perms 0755 --dir /sys/block
--perms 0755 --dir /sys/bus
--perms 0755 --dir /sys/class
--perms 0755 --dir /sys/dev
--perms 0755 --dir /sys/devices
--ro-bind-try /sys/devices/system/cpu /sys/devices/system/cpu
--perms 0700 --dir /rt
--ro-bind /rt/wrappings/demo/bus /rt/bus
--ro-bind /rt/wrappings/demo/system-bus /run/dbus/system_bus_socket
--ro-bind /rt/wayland-1 /rt/wayland-0
--ro-bind /rt/pipewire-0 /rt/pipewire-0
--bind {} /h
--bind /h/Downloads /h/Downloads
--clearenv
--setenv HOME /h
--setenv USER dev
--setenv LOGNAME dev
--setenv PATH /usr/local/bin:/usr/bin:/bin:/h/.local/bin
--setenv XDG_RUNTIME_DIR /rt
--setenv DBUS_SESSION_BUS_ADDRESS unix:path=/rt/bus
--setenv DBUS_SYSTEM_BUS_ADDRESS unix:path=/run/dbus/system_bus_socket
--setenv WRAPPINGS_INSTANCE demo
--setenv LANG en_GB.UTF-8
--setenv XDG_CURRENT_DESKTOP KDE
--setenv XDG_SESSION_TYPE wayland
--setenv WAYLAND_DISPLAY wayland-0
--setenv MOZ_ENABLE_WAYLAND 1
--chdir /h
--seccomp 3
--
/run/wrappings/agent --socket-fd 9 --lifeline-fd 10 --prefix 2 -- /usr/bin/demo-app --ozone-platform=wayland",
        home.display()
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect();

    assert_eq!(case.rendered(), expected);

    let resolved = case.resolve();
    assert_eq!(resolved.degraded.len(), 1);
    assert_eq!(resolved.degraded[0].kind, DegradedKind::MissingPath);
    assert!(resolved.degraded[0].detail.contains("/h/Documents"));
}

#[test]
fn the_canonical_picker_instance_renders_exactly() {
    let mut case = Case::canonical();
    case.config.portals.grants = [Portal::FileChooser].into_iter().collect();
    case.config.portals.app_marker = true;
    case.app_marker = Some(11);
    case.documents = Some(Found::Present(PathBuf::from(
        "/rt/doc/by-app/com.mudlej.wrappings.demo",
    )));
    let home = case.paths().instance_home(&demo());
    let expected: Vec<String> = format!(
        "--unshare-user
--unshare-ipc
--unshare-pid
--unshare-uts
--unshare-cgroup-try
--unshare-net
--new-session
--die-with-parent
--as-pid-1
--ro-bind /usr /usr
--ro-bind /usr/bin/wrappings-agent /run/wrappings/agent
--ro-bind-try /opt /opt
--symlink usr/bin /bin
--symlink usr/lib /lib
--symlink usr/lib64 /lib64
--symlink usr/sbin /sbin
--ro-bind /etc /etc
--ro-bind-try /var/lib/ca-certificates /var/lib/ca-certificates
--perms 0600 --file 11 /.flatpak-info
--proc /proc
--dev /dev
--dir /tmp
--dir /var
--perms 0700 --dir /sys
--perms 0755 --dir /sys/block
--perms 0755 --dir /sys/bus
--perms 0755 --dir /sys/class
--perms 0755 --dir /sys/dev
--perms 0755 --dir /sys/devices
--ro-bind-try /sys/devices/system/cpu /sys/devices/system/cpu
--perms 0700 --dir /rt
--symlink /.flatpak-info /rt/flatpak-info
--ro-bind /rt/wrappings/demo/bus /rt/bus
--ro-bind /rt/wrappings/demo/system-bus /run/dbus/system_bus_socket
--bind /rt/doc/by-app/com.mudlej.wrappings.demo /rt/doc
--ro-bind /rt/wayland-1 /rt/wayland-0
--ro-bind /rt/pipewire-0 /rt/pipewire-0
--bind {} /h
--bind /h/Downloads /h/Downloads
--clearenv
--setenv HOME /h
--setenv USER dev
--setenv LOGNAME dev
--setenv PATH /usr/local/bin:/usr/bin:/bin:/h/.local/bin
--setenv XDG_RUNTIME_DIR /rt
--setenv DBUS_SESSION_BUS_ADDRESS unix:path=/rt/bus
--setenv DBUS_SYSTEM_BUS_ADDRESS unix:path=/run/dbus/system_bus_socket
--setenv WRAPPINGS_INSTANCE demo
--setenv LANG en_GB.UTF-8
--setenv XDG_CURRENT_DESKTOP KDE
--setenv XDG_SESSION_TYPE wayland
--setenv WAYLAND_DISPLAY wayland-0
--setenv GTK_USE_PORTAL 1
--setenv GDK_DEBUG portals
--setenv PLASMA_INTEGRATION_USE_PORTAL 1
--setenv MOZ_ENABLE_WAYLAND 1
--chdir /h
--seccomp 3
--
/run/wrappings/agent --socket-fd 9 --lifeline-fd 10 --prefix 2 -- /usr/bin/demo-app --ozone-platform=wayland",
        home.display()
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect();

    assert_eq!(case.rendered(), expected);
}

#[test]
fn the_agent_prefixes_the_command_and_never_changes_it() {
    let mut case = Case::canonical();
    case.arguments = vec![OsString::from("https://example.invalid")];
    let wrapped = words(&case.resolve().command);
    case.agent = None;
    let bare = words(&case.resolve().command);

    assert_eq!(
        wrapped,
        [
            "/run/wrappings/agent",
            "--socket-fd",
            "9",
            "--lifeline-fd",
            "10",
            "--prefix",
            "2",
            "--",
            "/usr/bin/demo-app",
            "--ozone-platform=wayland",
            "https://example.invalid",
        ]
    );
    assert_eq!(wrapped[8..], bare[..], "the agent changed the command line");
    assert_eq!(
        wrapped[6].parse::<usize>().unwrap(),
        case.config.launch.flags.len() + 1,
        "the prefix length is not the executable and its flags"
    );
}

#[test]
fn without_an_agent_no_handoff_is_set_up() {
    let mut case = Case::canonical();
    case.agent = None;
    let rendered = case.rendered();
    assert!(
        !rendered.iter().any(|word| word == "--as-pid-1"),
        "{rendered:?}"
    );
    assert!(
        !rendered.iter().any(|word| word.contains("wrappings-agent")),
        "{rendered:?}"
    );
}

#[test]
fn isolated_does_not_unshare_net() {
    let mut case = Case::bare();
    case.config.network.mode = NetworkMode::Isolated;
    case.isolated = true;
    let rendered = case.rendered();
    assert!(
        !rendered.iter().any(|word| word == "--unshare-net"),
        "isolated mode unshared the network under pasta, which gives the application an empty namespace, {rendered:?}"
    );
    assert!(
        !case
            .resolve()
            .degraded
            .iter()
            .any(|item| item.kind == DegradedKind::NetworkHelperUnavailable),
        "a report about missing network isolation is given although it works"
    );

    case.config.network.mode = NetworkMode::None;
    assert!(
        case.rendered().iter().any(|word| word == "--unshare-net"),
        "none mode stopped unsharing the network"
    );
}

#[test]
fn none_and_isolated_differ_only_where_intended() {
    let mut case = Case::bare();
    case.config.network.mode = NetworkMode::None;
    let none: Vec<String> = case.rendered();
    case.config.network.mode = NetworkMode::Isolated;
    case.isolated = true;
    let mut isolated: Vec<String> = case.rendered();
    let identity = index_of(&isolated, "--uid");
    let removed: Vec<String> = isolated.drain(identity..identity + 4).collect();
    assert_eq!(removed[2], "--gid");

    let expected: Vec<String> = none
        .iter()
        .filter(|word| *word != "--unshare-net")
        .cloned()
        .collect();
    assert_eq!(isolated, expected);
}

#[test]
fn resolv_conf_comes_after_the_etc_bind() {
    let mut case = Case::bare();
    case.config.network.mode = NetworkMode::Isolated;
    case.isolated = true;
    case.resolv_conf = Some(12);
    case.config.filesystem.read_only = vec![ConfigPath::from_str("/etc").unwrap()];
    case.read_only = vec![Found::Present(PathBuf::from("/etc"))];
    case.config.filesystem.read_write = vec![ConfigPath::from_str("/etc/resolv.conf").unwrap()];
    case.read_write = vec![Found::Present(PathBuf::from("/etc/resolv.conf"))];
    let resolved = case.resolve();
    let configured = operand_index(
        &resolved,
        &Op::RoBind {
            source: PathBuf::from("/etc"),
            dest: PathBuf::from("/etc"),
        },
    );
    let over_the_file = operand_index(
        &resolved,
        &Op::Bind {
            source: PathBuf::from("/etc/resolv.conf"),
            dest: PathBuf::from("/etc/resolv.conf"),
        },
    );
    let etc = operand_index(
        &resolved,
        &Op::RoBind {
            source: PathBuf::from("/etc"),
            dest: PathBuf::from("/etc"),
        },
    );
    let written = operand_index(
        &resolved,
        &Op::RoBindData {
            fd: 12,
            dest: PathBuf::from("/etc/resolv.conf"),
        },
    );
    assert!(
        etc < written,
        "the resolver file is bound at {written} and the /etc bind at {etc}, so the bind covers it and the sandbox silently reads the host's resolver"
    );
    assert!(
        configured < written && over_the_file < written,
        "a configured bind of /etc at {configured} or of the file itself at {over_the_file} lands after the resolver file at {written}, so a user can silently take the host's resolver back"
    );
}

#[test]
fn the_resolver_file_is_written_only_when_asked_for() {
    let mut case = Case::bare();
    case.config.network.mode = NetworkMode::Isolated;
    case.isolated = true;
    assert!(
        !case.rendered().iter().any(|word| word == "--ro-bind-data"),
        "a resolver file was written without the forwarding flag"
    );
    case.resolv_conf = Some(12);
    let rendered = case.rendered();
    let at = rendered
        .iter()
        .position(|word| word == "--ro-bind-data")
        .unwrap_or_else(|| panic!("{rendered:?}"));
    assert_eq!(rendered[at + 1], "12");
    assert_eq!(rendered[at + 2], "/etc/resolv.conf");

    let linked = "/run/systemd/resolve/stub-resolv.conf";
    case.host.resolv_conf_target = Some(PathBuf::from(linked));
    let rendered = case.rendered();
    let at = rendered
        .iter()
        .position(|word| word == "--ro-bind-data")
        .unwrap();
    assert_eq!(rendered[at + 2], linked, "bwrap refuses to mount on a link");
}

#[test]
fn read_only_binds_follow_read_write_binds() {
    let mut case = Case::canonical();
    case.config.filesystem.read_write = vec![ConfigPath::from_str("~/Work").unwrap()];
    case.config.filesystem.read_only = vec![ConfigPath::from_str("~/Work/secrets").unwrap()];
    case.read_write = vec![Found::Present(PathBuf::from("/h/Work"))];
    case.read_only = vec![Found::Present(PathBuf::from("/h/Work/secrets"))];

    let resolved = case.resolve();
    let write = operand_index(
        &resolved,
        &Op::Bind {
            source: PathBuf::from("/h/Work"),
            dest: PathBuf::from("/h/Work"),
        },
    );
    let read = operand_index(
        &resolved,
        &Op::RoBind {
            source: PathBuf::from("/h/Work/secrets"),
            dest: PathBuf::from("/h/Work/secrets"),
        },
    );
    assert!(write < read, "{write} {read}");
}

#[test]
fn the_private_home_precedes_every_configured_bind() {
    let case = Case::canonical();
    let resolved = case.resolve();
    let home = operand_index(
        &resolved,
        &Op::Bind {
            source: case.paths().instance_home(&demo()),
            dest: PathBuf::from("/h"),
        },
    );
    let configured = operand_index(
        &resolved,
        &Op::Bind {
            source: PathBuf::from("/h/Downloads"),
            dest: PathBuf::from("/h/Downloads"),
        },
    );
    assert!(home < configured);
}

#[test]
fn dev_precedes_every_device_bind() {
    let mut case = Case::canonical();
    case.config.gpu = true;
    case.host.gpu = Some(GpuHost {
        dri: true,
        char_links: vec![(
            PathBuf::from("/sys/dev/char/226:0"),
            PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0/drm/card0"),
        )],
        device_dirs: vec![PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0")],
        nvidia_devices: vec![PathBuf::from("/dev/nvidia0")],
        nvidia_modules: vec![PathBuf::from("/sys/module/nvidia")],
    });

    let resolved = case.resolve();
    let dev = operand_index(
        &resolved,
        &Op::Dev {
            dest: PathBuf::from("/dev"),
        },
    );
    for (position, op) in resolved.ops.iter().enumerate() {
        if matches!(op, Op::DevBind { .. }) {
            assert!(dev < position, "{op:?}");
        }
    }

    let rendered = words(&sandbox::render(&resolved));
    assert!(rendered.contains(&"--dev-bind".to_owned()));
    assert_eq!(
        index_of(&rendered, "/sys/dev/char/226:0") - 1,
        index_of(&rendered, "/sys/devices/pci0000:00/0000:00:02.0/drm/card0")
    );
    assert!(rendered.contains(&"/dev/nvidia0".to_owned()));
    assert!(rendered.contains(&"/sys/module/nvidia".to_owned()));
    assert!(
        !resolved
            .degraded
            .iter()
            .any(|item| item.detail.contains("/dev/dri"))
    );
}

#[test]
fn the_sys_skeleton_precedes_the_cpu_bind_and_the_gpu_binds() {
    let mut case = Case::canonical();
    case.config.gpu = true;
    case.host.gpu = Some(GpuHost {
        dri: true,
        char_links: vec![(
            PathBuf::from("/sys/dev/char/226:0"),
            PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0/drm/card0"),
        )],
        device_dirs: vec![PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0")],
        nvidia_devices: Vec::new(),
        nvidia_modules: Vec::new(),
    });

    let resolved = case.resolve();
    let skeleton = operand_index(
        &resolved,
        &Op::Dir {
            dest: PathBuf::from("/sys/devices"),
            perms: Some(0o755),
        },
    );
    let cpu = operand_index(
        &resolved,
        &Op::RoBindTry {
            source: PathBuf::from("/sys/devices/system/cpu"),
            dest: PathBuf::from("/sys/devices/system/cpu"),
        },
    );
    let link = operand_index(
        &resolved,
        &Op::Symlink {
            target: PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0/drm/card0"),
            dest: PathBuf::from("/sys/dev/char/226:0"),
        },
    );
    assert!(skeleton < cpu);
    assert!(skeleton < link);
}

#[test]
fn clearenv_precedes_every_setenv() {
    let resolved = Case::canonical().resolve();
    let clear = operand_index(&resolved, &Op::ClearEnv);
    for (position, op) in resolved.ops.iter().enumerate() {
        if matches!(op, Op::SetEnv { .. }) {
            assert!(clear < position);
        }
    }
}

#[test]
fn launch_environment_is_emitted_last() {
    let mut case = Case::canonical();
    case.config.launch.environment = BTreeMap::from([(
        EnvVarName::from_str("HOME").unwrap(),
        "/somewhere/else".to_owned(),
    )]);

    let rendered = case.rendered();
    let positions: Vec<usize> = rendered
        .iter()
        .enumerate()
        .filter(|(_, argument)| *argument == "HOME")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(positions.len(), 2);
    assert_eq!(rendered[positions[0] + 1], "/h");
    assert_eq!(rendered[positions[1] + 1], "/somewhere/else");
    assert!(positions[1] > index_of(&rendered, "WAYLAND_DISPLAY"));
}

#[test]
fn windowing_none_emits_no_socket_and_no_display_variables() {
    let mut case = Case::bare();
    for (windowing, socket, variables) in [
        (Windowing::None, false, false),
        (Windowing::Wayland, true, true),
    ] {
        case.config.windowing = windowing;
        let rendered = case.rendered();
        assert_eq!(
            rendered.contains(&"/rt/wayland-0".to_owned()),
            socket,
            "{windowing:?}"
        );
        assert_eq!(
            rendered.contains(&"WAYLAND_DISPLAY".to_owned()),
            variables,
            "{windowing:?}"
        );
        assert!(!rendered.contains(&"DISPLAY".to_owned()), "{windowing:?}");
    }
}

#[test]
fn network_modes_emit_the_right_namespace_flags() {
    let mut case = Case::bare();
    case.host.resolv_conf_target = Some(PathBuf::from("/run/systemd/resolve/stub-resolv.conf"));

    case.isolated = true;
    for (mode, unshare, resolver) in [
        (NetworkMode::None, true, false),
        (NetworkMode::Isolated, false, true),
        (NetworkMode::Full, false, true),
    ] {
        case.config.network.mode = mode;
        let rendered = case.rendered();
        assert_eq!(
            rendered.contains(&"--unshare-net".to_owned()),
            unshare,
            "{mode:?}"
        );
        assert_eq!(
            rendered.contains(&"/run/systemd/resolve/stub-resolv.conf".to_owned()),
            resolver,
            "{mode:?}"
        );
    }
}

#[test]
fn a_missing_configured_path_is_dropped_and_recorded() {
    let mut case = Case::canonical();
    case.read_write = vec![Found::Absent(PathBuf::from("/h/Downloads"))];

    let resolved = case.resolve();
    let rendered = words(&sandbox::render(&resolved));
    assert!(!rendered.contains(&"/h/Downloads".to_owned()));
    assert_eq!(resolved.degraded.len(), 2);
    for item in &resolved.degraded {
        assert_eq!(item.kind, DegradedKind::MissingPath);
    }
    assert!(
        resolved.degraded[0]
            .detail
            .contains("filesystem.read_write")
    );
    assert!(resolved.degraded[0].detail.contains("absent"));
    assert!(resolved.degraded[1].detail.contains("filesystem.read_only"));
}

#[test]
fn a_wrong_kind_socket_is_dropped_and_recorded() {
    let mut case = Case::canonical();
    case.host.wayland_socket = Found::WrongKind {
        path: PathBuf::from("/rt/wayland-1"),
        expected: Kind::Socket,
    };

    let resolved = case.resolve();
    let rendered = words(&sandbox::render(&resolved));
    assert!(!rendered.contains(&"/rt/wayland-0".to_owned()));
    assert!(!rendered.contains(&"WAYLAND_DISPLAY".to_owned()));
    let item = resolved
        .degraded
        .iter()
        .find(|item| item.kind == DegradedKind::MissingRuntimeSocket)
        .unwrap();
    assert!(item.detail.contains("not a socket"), "{}", item.detail);
    assert!(item.detail.contains("/rt/wayland-1"));
}

#[test]
fn one_audio_socket_is_enough() {
    let case = Case::canonical();
    let resolved = case.resolve();
    let rendered = words(&sandbox::render(&resolved));
    assert!(rendered.contains(&"/rt/pipewire-0".to_owned()));
    assert!(!rendered.contains(&"/rt/pulse/native".to_owned()));
    assert!(
        !resolved
            .degraded
            .iter()
            .any(|item| item.kind == DegradedKind::MissingRuntimeSocket)
    );
}

#[test]
fn no_audio_socket_is_recorded() {
    let mut case = Case::canonical();
    case.host.pipewire_socket = Found::Absent(PathBuf::from("/rt/pipewire-0"));

    let resolved = case.resolve();
    let item = resolved
        .degraded
        .iter()
        .find(|item| item.kind == DegradedKind::MissingRuntimeSocket)
        .unwrap();
    assert!(item.detail.contains("/rt/pipewire-0"));
    assert!(item.detail.contains("/rt/pulse/native"));
}

#[test]
fn isolated_network_carries_no_placeholder_degradation() {
    let mut case = Case::bare();
    case.config.network.mode = NetworkMode::Isolated;
    assert!(
        case.resolve()
            .degraded
            .iter()
            .all(|item| item.kind != DegradedKind::NetworkHelperUnavailable),
        "the sandbox builder still reports the helper as unavailable, which is now the launch's decision"
    );
}

#[test]
fn the_path_variable_is_filtered() {
    let mut case = Case::bare();
    case.env.path = Some(
        [
            "/usr/local/bin",
            "/opt/tools/bin",
            "/bin",
            "/usr/bin",
            "/bin",
            "/h/.local/bin",
            "/srv/elsewhere",
        ]
        .iter()
        .map(PathBuf::from)
        .collect(),
    );
    let rendered = case.rendered();
    assert_eq!(
        rendered[index_of(&rendered, "PATH") + 1],
        "/usr/local/bin:/bin:/usr/bin:/h/.local/bin"
    );

    case.env.path = Some(vec![PathBuf::from("/srv/elsewhere")]);
    let rendered = case.rendered();
    assert_eq!(
        rendered[index_of(&rendered, "PATH") + 1],
        "/usr/local/bin:/usr/bin"
    );

    case.env.path = None;
    let rendered = case.rendered();
    assert_eq!(
        rendered[index_of(&rendered, "PATH") + 1],
        "/usr/local/bin:/usr/bin"
    );
}

#[test]
fn flags_precede_arguments_and_config_args_are_only_a_fallback() {
    let mut case = Case::canonical();
    case.agent = None;
    case.config.launch.args = vec!["--from-config".to_owned()];

    let resolved = case.resolve();
    assert_eq!(
        words(&resolved.command),
        [
            "/usr/bin/demo-app",
            "--ozone-platform=wayland",
            "--from-config"
        ]
    );

    case.arguments = vec![OsString::from("https://example.invalid")];
    let resolved = case.resolve();
    assert_eq!(
        words(&resolved.command),
        [
            "/usr/bin/demo-app",
            "--ozone-platform=wayland",
            "https://example.invalid"
        ]
    );

    case.config.launch.args.clear();
    case.arguments.clear();
    let resolved = case.resolve();
    assert_eq!(
        words(&resolved.command),
        ["/usr/bin/demo-app", "--ozone-platform=wayland"]
    );
}

#[test]
fn the_command_is_prefixable() {
    let case = Case::canonical();
    let mut resolved = case.resolve();
    let before = sandbox::render(&resolved);

    resolved
        .command
        .insert(0, OsString::from("/usr/lib/wrappings/agent"));
    let after = sandbox::render(&resolved);

    assert_eq!(after.len(), before.len() + 1);
    let split = before.len() - resolved.command.len() + 1;
    assert_eq!(before[..split], after[..split]);
    assert_eq!(after[split], OsString::from("/usr/lib/wrappings/agent"));
}

#[test]
fn the_root_entries_can_be_directories() {
    let mut case = Case::bare();
    case.host.root_entries = vec![
        RootEntry::Directory {
            name: "bin".to_owned(),
        },
        RootEntry::Symlink {
            name: "lib".to_owned(),
            target: PathBuf::from("usr/lib"),
        },
    ];
    let rendered = case.rendered();
    assert_eq!(rendered[index_of(&rendered, "/bin") - 1], "--ro-bind");
    assert_eq!(rendered[index_of(&rendered, "usr/lib") - 1], "--symlink");
}

#[test]
fn production_always_emits_a_fresh_procfs() {
    let rendered = Case::canonical().rendered();
    assert_eq!(
        index_of(&rendered, "--proc") + 1,
        index_of(&rendered, "/proc")
    );
    assert!(!rendered.contains(&"--dev-bind".to_owned()));
}

#[test]
fn a_runtime_directory_inside_the_home_is_recorded() {
    let mut case = Case::bare();
    case.env.runtime_dir = Some(PathBuf::from("/h/rt"));
    case.config.windowing = Windowing::Wayland;
    case.host.wayland_socket = Found::Present(PathBuf::from("/h/rt/wayland-1"));

    let resolved = case.resolve();
    let item = resolved
        .degraded
        .iter()
        .find(|item| item.detail.contains("runtime directory"))
        .unwrap_or_else(|| panic!("nothing recorded, {:?}", resolved.degraded));
    assert_eq!(item.kind, DegradedKind::MissingRuntimeSocket);
    assert!(item.detail.contains("/h/rt"), "{}", item.detail);
    assert!(item.detail.contains("/h"), "{}", item.detail);

    case.env.runtime_dir = Some(PathBuf::from("/rt"));
    case.host.wayland_socket = Found::Present(PathBuf::from("/rt/wayland-1"));
    let resolved = case.resolve();
    assert!(
        !resolved
            .degraded
            .iter()
            .any(|item| item.detail.contains("runtime directory")),
        "{:?}",
        resolved.degraded
    );
}

#[test]
fn every_relocated_bind_lands_in_a_registered_destination() {
    let mut case = Case::canonical();
    case.config.gpu = true;
    case.host.pulse_socket = Found::Present(PathBuf::from("/rt/pulse/native"));
    case.host.gpu = Some(GpuHost {
        dri: true,
        char_links: vec![(
            PathBuf::from("/sys/dev/char/226:0"),
            PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0/drm/card0"),
        )],
        device_dirs: vec![PathBuf::from("/sys/devices/pci0000:00/0000:00:02.0")],
        nvidia_devices: vec![PathBuf::from("/dev/nvidia0")],
        nvidia_modules: vec![PathBuf::from("/sys/module/nvidia")],
    });

    let paths = case.paths();
    let registry = owned::destinations(&paths);
    assert_eq!(registry.len(), owned::Owned::ALL.len());

    let mut relocations = 0;
    for op in &case.resolve().ops {
        let (source, dest) = match op {
            Op::Bind { source, dest }
            | Op::RoBind { source, dest }
            | Op::RoBindTry { source, dest }
            | Op::DevBind { source, dest } => (source, dest),
            _ => continue,
        };
        if source == dest {
            continue;
        }
        relocations += 1;
        assert!(
            registry.iter().any(|(_, owned)| dest.starts_with(owned)),
            "{} is written by the sandbox and is not a registered destination, {registry:?}",
            dest.display()
        );
    }
    assert_eq!(
        relocations, 5,
        "the relocations changed without the registry"
    );
}

#[test]
fn the_bus_sockets_are_registered_destinations() {
    let case = Case::bare();
    let paths = case.paths();
    for swallowing in ["/run", "/run/dbus", "/run/dbus/system_bus_socket"] {
        let reported = owned::swallowed_by(&paths, Path::new(swallowing));
        assert_eq!(
            reported.map(|swallowed| swallowed.description),
            Some("the system bus socket the sandbox talks to"),
            "{swallowing}"
        );
        assert_eq!(
            reported.map(|swallowed| swallowed.is_the_entry),
            Some(swallowing == "/run/dbus/system_bus_socket"),
            "{swallowing}"
        );
    }
    assert!(owned::swallowed_by(&paths, Path::new("/run/media")).is_none());
    assert_eq!(
        owned::swallowed_by(&paths, Path::new("/rt/bus")).map(|swallowed| swallowed.description),
        Some("the session bus socket the sandbox talks to")
    );
    assert_eq!(
        owned::swallowed_by(&paths, Path::new("/rt")).map(|swallowed| swallowed.description),
        Some("the runtime directory the sandbox binds its sockets into")
    );
}

#[test]
fn the_refusal_tells_a_directory_apart_from_the_path_itself() {
    let mut case = Case::bare();
    case.config.filesystem.read_write = vec![
        ConfigPath::from_str("/run/dbus/system_bus_socket").unwrap(),
        ConfigPath::from_str("/run/dbus").unwrap(),
    ];
    let paths = case.paths();
    let issues: Vec<_> = case
        .config
        .validate(&paths)
        .unwrap_err()
        .into_iter()
        .filter(|issue| issue.field == "filesystem.read_write")
        .collect();
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert!(
        issues[0]
            .message
            .contains("/run/dbus/system_bus_socket is the system bus socket"),
        "{:?}",
        issues[0]
    );
    assert_eq!(
        issues[0].remedy.as_deref(),
        Some("remove this entry, the sandbox provides that path itself")
    );
    assert!(
        issues[1]
            .message
            .contains("/run/dbus contains the system bus socket"),
        "{:?}",
        issues[1]
    );
    assert!(
        issues[1]
            .remedy
            .as_deref()
            .is_some_and(|remedy| remedy.starts_with("bind the subdirectories")),
        "{:?}",
        issues[1]
    );
}

#[test]
fn only_a_bind_that_covers_our_own_paths_is_refused() {
    let paths = Case::bare().paths();
    for covering in ["/h", "/rt"] {
        assert!(owned::swallowed_by(&paths, Path::new(covering)).is_some());
    }
    for harmless in ["/tmp", "/tmp/shared", "/h/Downloads"] {
        assert!(owned::swallowed_by(&paths, Path::new(harmless)).is_none());
    }
}

#[test]
fn the_theme_lands_over_the_private_home_and_under_the_users_own_binds() {
    let mut case = Case::canonical();
    let colours = PathBuf::from("/c/gtk-3.0");
    let seen = PathBuf::from("/h/.config/gtk-3.0");
    let bookmarks = seen.join("bookmarks");
    case.theme = Some(Theme {
        config: Some(PathBuf::from("/rt/wrappings/demo/xdg")),
        binds: vec![(colours.clone(), seen.clone())],
        hidden: vec![bookmarks.clone()],
        search: Vec::new(),
    });
    let sandbox = case.resolve();
    let at = |wanted: &Path| {
        sandbox
            .ops
            .iter()
            .position(|op| match op {
                Op::Bind { dest, .. } | Op::RoBind { dest, .. } | Op::RoBindTry { dest, .. } => {
                    dest == wanted
                }
                _ => false,
            })
            .unwrap()
    };
    assert!(at(Path::new("/h")) < at(&seen));
    assert!(at(&seen) < at(&bookmarks));
    assert!(at(&bookmarks) < at(Path::new("/h/Downloads")));
    assert!(sandbox.ops.contains(&Op::SetEnv {
        name: "XDG_CONFIG_DIRS".to_owned(),
        value: OsString::from("/run/wrappings/xdg:/etc/xdg"),
    }));
}

#[test]
fn an_isolated_sandbox_keeps_the_real_user() {
    let mut case = Case::canonical();
    let identity = |sandbox: &Sandbox| {
        sandbox
            .ops
            .iter()
            .any(|op| matches!(op, Op::Identity { .. }))
    };
    assert!(!identity(&case.resolve()));
    case.isolated = true;
    assert!(identity(&case.resolve()));
}

#[test]
fn the_full_marker_is_placed_only_when_asked_for() {
    let mut case = Case::canonical();
    case.app_marker = Some(9);
    let rendered = case.rendered();
    assert!(rendered.contains(&"/rt/flatpak-info".to_owned()));
    assert!(!rendered.contains(&"/.flatpak-info".to_owned()));
    case.config.portals.app_marker = true;
    assert!(case.rendered().contains(&"/.flatpak-info".to_owned()));
}

#[test]
fn links_go_through_the_one_opener() {
    let mut case = Case::canonical();
    case.host.launchers = vec![PathBuf::from("/usr/share/applications")];
    let bind = Op::RoBind {
        source: PathBuf::from("/rt/wrappings/demo/applications"),
        dest: PathBuf::from("/usr/share/applications"),
    };
    assert!(!case.resolve().ops.contains(&bind));
    case.openers = Some(PathBuf::from("/rt/wrappings/demo/applications"));
    assert!(case.resolve().ops.contains(&bind));
}
