#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use support::TestEnv;
use wrappings_core::config::{NetworkMode, Windowing};
use wrappings_core::env::Env;
use wrappings_core::host::{self, Found, GpuHost, Kind, Probe, RootEntry};
use wrappings_core::paths::Paths;

struct Fixture {
    env: TestEnv,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let env = TestEnv::new();
        let root = env.root().join("root");
        std::fs::create_dir_all(root.join("usr")).unwrap();
        Self { env, root }
    }

    fn directory(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn file(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, "content").unwrap();
        path
    }

    fn link(&self, relative: &str, target: &str) -> PathBuf {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::os::unix::fs::symlink(target, &path).unwrap();
        path
    }

    fn runtime_socket(&self, relative: &str) -> PathBuf {
        let path = self.env.root().join("runtime").join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let listener = UnixListener::bind(&path).unwrap();
        std::mem::forget(listener);
        path
    }

    fn paths(&self) -> Paths {
        self.env.paths()
    }

    fn probe(&self, env: &Env, paths: &Paths, request: Request) -> host::Host {
        host::probe(&Probe {
            root: &self.root,
            env,
            paths,
            windowing: request.windowing,
            gpu: request.gpu,
            audio: request.audio,
            network: request.network,
        })
    }
}

struct Request {
    windowing: Windowing,
    gpu: bool,
    audio: bool,
    network: NetworkMode,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            windowing: Windowing::None,
            gpu: false,
            audio: false,
            network: NetworkMode::None,
        }
    }
}

#[test]
fn a_merged_usr_root_becomes_symlinks() {
    let fixture = Fixture::new();
    fixture.link("bin", "usr/bin");
    fixture.link("lib", "usr/lib");
    fixture.link("lib64", "usr/lib64");
    fixture.link("sbin", "usr/sbin");
    fixture.directory("home");

    let paths = fixture.paths();
    let host = fixture.probe(&fixture.env.env(), &paths, Request::default());
    assert_eq!(
        host.root_entries,
        vec![
            RootEntry::Symlink {
                name: "bin".to_owned(),
                target: PathBuf::from("usr/bin")
            },
            RootEntry::Symlink {
                name: "lib".to_owned(),
                target: PathBuf::from("usr/lib")
            },
            RootEntry::Symlink {
                name: "lib64".to_owned(),
                target: PathBuf::from("usr/lib64")
            },
            RootEntry::Symlink {
                name: "sbin".to_owned(),
                target: PathBuf::from("usr/sbin")
            },
        ]
    );
}

#[test]
fn a_split_root_becomes_directories() {
    let fixture = Fixture::new();
    fixture.directory("bin");
    fixture.directory("lib");
    fixture.directory("sbin");
    fixture.directory("var");

    let paths = fixture.paths();
    let host = fixture.probe(&fixture.env.env(), &paths, Request::default());
    assert_eq!(
        host.root_entries,
        vec![
            RootEntry::Directory {
                name: "bin".to_owned()
            },
            RootEntry::Directory {
                name: "lib".to_owned()
            },
            RootEntry::Directory {
                name: "sbin".to_owned()
            },
        ]
    );
}

#[test]
fn optional_directories_are_reported_as_booleans() {
    let fixture = Fixture::new();
    let paths = fixture.paths();
    let bare = fixture.probe(&fixture.env.env(), &paths, Request::default());
    assert!(!bare.opt);
    assert!(!bare.cpu_topology);

    fixture.directory("opt");
    fixture.directory("sys/devices/system/cpu");
    let full = fixture.probe(&fixture.env.env(), &paths, Request::default());
    assert!(full.opt);
    assert!(full.cpu_topology);
}

#[test]
fn resolv_conf_has_three_cases() {
    let plain = Fixture::new();
    plain.file("etc/resolv.conf");
    let paths = plain.paths();
    let host = plain.probe(
        &plain.env.env(),
        &paths,
        Request {
            network: NetworkMode::Full,
            ..Request::default()
        },
    );
    assert_eq!(host.resolv_conf_target, None);

    let resolved = Fixture::new();
    resolved.file("run/systemd/resolve/stub-resolv.conf");
    resolved.link("etc/resolv.conf", "../run/systemd/resolve/stub-resolv.conf");
    let paths = resolved.paths();
    let host = resolved.probe(
        &resolved.env.env(),
        &paths,
        Request {
            network: NetworkMode::Full,
            ..Request::default()
        },
    );
    assert_eq!(
        host.resolv_conf_target,
        Some(
            std::fs::canonicalize(resolved.root.join("run/systemd/resolve/stub-resolv.conf"))
                .unwrap()
        )
    );

    let dangling = Fixture::new();
    dangling.link("etc/resolv.conf", "../run/nothing/here.conf");
    let paths = dangling.paths();
    let host = dangling.probe(
        &dangling.env.env(),
        &paths,
        Request {
            network: NetworkMode::Full,
            ..Request::default()
        },
    );
    assert_eq!(host.resolv_conf_target, None);

    let host = resolved.probe(
        &resolved.env.env(),
        &resolved.paths(),
        Request {
            network: NetworkMode::None,
            ..Request::default()
        },
    );
    assert_eq!(host.resolv_conf_target, None);
}

#[test]
fn the_wayland_socket_has_four_states() {
    let fixture = Fixture::new();
    let paths = fixture.paths();
    let request = || Request {
        windowing: Windowing::Wayland,
        ..Request::default()
    };
    let with = |display: Option<&str>| Env {
        wayland_display: display.map(str::to_owned),
        ..fixture.env.env()
    };

    let host = fixture.probe(&with(None), &paths, request());
    assert_eq!(host.wayland_socket, Found::Absent(PathBuf::new()));
    assert_eq!(host.wayland_socket.state(), "not set");

    let host = fixture.probe(&with(Some("wayland-1")), &paths, request());
    assert_eq!(
        host.wayland_socket,
        Found::Absent(fixture.env.root().join("runtime/wayland-1"))
    );

    let present = fixture.runtime_socket("wayland-1");
    let host = fixture.probe(&with(Some("wayland-1")), &paths, request());
    assert_eq!(host.wayland_socket, Found::Present(present));

    let dangling = fixture.env.root().join("runtime/wayland-2");
    std::os::unix::fs::symlink("/nowhere/at/all", &dangling).unwrap();
    let host = fixture.probe(&with(Some("wayland-2")), &paths, request());
    assert_eq!(host.wayland_socket, Found::Absent(dangling));

    let regular = fixture.env.root().join("runtime/wayland-3");
    std::fs::write(&regular, "not a socket").unwrap();
    let host = fixture.probe(&with(Some("wayland-3")), &paths, request());
    assert_eq!(
        host.wayland_socket,
        Found::WrongKind {
            path: regular,
            expected: Kind::Socket
        }
    );
    assert_eq!(host.wayland_socket.state(), "not a socket");

    let absolute = fixture.runtime_socket("elsewhere/wayland-9");
    let host = fixture.probe(&with(Some(absolute.to_str().unwrap())), &paths, request());
    assert_eq!(host.wayland_socket, Found::Present(absolute));

    let host = fixture.probe(&with(Some("wayland-1")), &paths, Request::default());
    assert_eq!(host.wayland_socket, Found::Absent(PathBuf::new()));
}

#[test]
fn the_audio_sockets_have_their_own_states() {
    let fixture = Fixture::new();
    let paths = fixture.paths();
    let request = || Request {
        audio: true,
        ..Request::default()
    };

    let host = fixture.probe(&fixture.env.env(), &paths, request());
    assert!(host.pipewire_socket.present().is_none());
    assert!(host.pulse_socket.present().is_none());

    let pipewire = fixture.runtime_socket("pipewire-0");
    let pulse = fixture.runtime_socket("pulse/native");
    let host = fixture.probe(&fixture.env.env(), &paths, request());
    assert_eq!(host.pipewire_socket, Found::Present(pipewire));
    assert_eq!(host.pulse_socket, Found::Present(pulse));

    let host = fixture.probe(&fixture.env.env(), &paths, Request::default());
    assert_eq!(host.pipewire_socket, Found::Absent(PathBuf::new()));
}

#[test]
fn a_gpu_root_yields_links_and_device_directories() {
    let fixture = Fixture::new();
    let paths = fixture.paths();
    let request = || Request {
        gpu: true,
        ..Request::default()
    };

    let host = fixture.probe(&fixture.env.env(), &paths, request());
    assert_eq!(host.gpu, Some(GpuHost::default()));

    fixture.directory("sys/devices/pci0000:00/0000:00:02.0/drm/card0");
    fixture.directory("sys/devices/pci0000:00/0000:00:02.0/drm/renderD128");
    fixture.link(
        "sys/dev/char/226:0",
        "../../devices/pci0000:00/0000:00:02.0/drm/card0",
    );
    fixture.link(
        "sys/dev/char/226:128",
        "../../devices/pci0000:00/0000:00:02.0/drm/renderD128",
    );
    fixture.link("sys/dev/char/1:3", "../../devices/virtual/mem/null");
    fixture.directory("sys/devices/virtual/mem/null");
    fixture.directory("dev/dri");

    let without_devices = fixture.probe(&fixture.env.env(), &paths, request());
    assert_eq!(without_devices.gpu, Some(GpuHost::default()));

    fixture.link("dev/dri/card0", "/dev/null");
    fixture.link("dev/dri/renderD128", "/dev/zero");

    let gpu = fixture
        .probe(&fixture.env.env(), &paths, request())
        .gpu
        .unwrap();
    assert!(gpu.dri);
    assert_eq!(
        gpu.char_links,
        vec![
            (
                fixture.root.join("sys/dev/char/226:0"),
                std::fs::canonicalize(
                    fixture
                        .root
                        .join("sys/devices/pci0000:00/0000:00:02.0/drm/card0")
                )
                .unwrap()
            ),
            (
                fixture.root.join("sys/dev/char/226:128"),
                std::fs::canonicalize(
                    fixture
                        .root
                        .join("sys/devices/pci0000:00/0000:00:02.0/drm/renderD128")
                )
                .unwrap()
            ),
        ]
    );
    assert_eq!(gpu.device_dirs.len(), 1);
    assert!(gpu.device_dirs[0].ends_with("0000:00:02.0"));
    assert!(gpu.nvidia_devices.is_empty());
    assert!(gpu.nvidia_modules.is_empty());
}

#[test]
fn nvidia_entries_are_collected_and_sorted() {
    let fixture = Fixture::new();
    fixture.directory("dev/dri");
    fixture.file("dev/nvidiactl");
    fixture.file("dev/nvidia0");
    fixture.file("dev/null");
    fixture.directory("sys/module/nvidia_drm");
    fixture.directory("sys/module/nvidia");
    fixture.directory("sys/module/xfs");

    let paths = fixture.paths();
    let gpu = fixture
        .probe(
            &fixture.env.env(),
            &paths,
            Request {
                gpu: true,
                ..Request::default()
            },
        )
        .gpu
        .unwrap();
    assert_eq!(
        gpu.nvidia_devices,
        vec![
            fixture.root.join("dev/nvidia0"),
            fixture.root.join("dev/nvidiactl")
        ]
    );
    assert_eq!(
        gpu.nvidia_modules,
        vec![
            fixture.root.join("sys/module/nvidia"),
            fixture.root.join("sys/module/nvidia_drm")
        ]
    );
}

#[test]
fn nothing_is_probed_when_nothing_is_asked_for() {
    let fixture = Fixture::new();
    let paths = fixture.paths();
    let host = fixture.probe(&fixture.env.env(), &paths, Request::default());
    assert!(host.gpu.is_none());
    assert_eq!(host.wayland_socket, Found::Absent(PathBuf::new()));
    assert_eq!(host.pipewire_socket, Found::Absent(PathBuf::new()));
    assert_eq!(host.pulse_socket, Found::Absent(PathBuf::new()));
}
