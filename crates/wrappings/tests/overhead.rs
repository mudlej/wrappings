#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use wrappings_core::config::{NetworkMode, Windowing};
use wrappings_core::env::Env;
use wrappings_core::host;
use wrappings_core::paths::Paths;

const BARE: &str = "schema_version = 1
windowing = \"wayland\"

[launch]
executable = \"/bin/sh\"
";

const BWRAP: &str = r#"#!/bin/sh
prev=
json=
wrapper=
for a in "$@"; do
  if [ "$prev" = --json-status-fd ]; then json=$a; fi
  case $a in *xdg-dbus-proxy) wrapper=yes ;; esac
  prev=$a
done
if [ -n "$wrapper" ]; then
  while [ "$1" != "--" ]; do shift; done
  shift
  printf '{ "child-pid": %d, "mnt-namespace": 4026534020 }\n' $$ > /proc/self/fd/$json
  exec "$@"
fi
exit 0
"#;

const RUNS: usize = 20;
const BUDGET_MICROS: u64 = 30_000;
const SCAN_ENTRIES: usize = 300;

struct Bench {
    root: tempfile::TempDir,
    buses: tempfile::TempDir,
    listening: Vec<std::os::unix::net::UnixListener>,
}

impl Bench {
    fn new() -> Self {
        let holder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/overhead");
        std::fs::create_dir_all(&holder).unwrap();
        let holder = std::fs::canonicalize(&holder).unwrap();
        let root = tempfile::TempDir::new_in(&holder).unwrap();
        for directory in ["config", "data", "run", "bin", "home"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        let mut bench = Self {
            root,
            buses: tempfile::tempdir().unwrap(),
            listening: Vec::new(),
        };
        bench.stub("bwrap", BWRAP);
        bench.stub(
            "xdg-dbus-proxy",
            "#!/bin/sh\nexec 2>/dev/null\nfor a in \"$@\"; do case \"$a\" in --fd=*) fd=${a#--fd=} ;; esac; done\nprintf x > /proc/self/fd/$fd\nsleep 5\n",
        );
        bench.stub("dbus-send", "#!/bin/sh\nexit 0\n");
        for name in ["bus-real", "system-bus-real"] {
            let path = bench.bus(name);
            bench
                .listening
                .push(std::os::unix::net::UnixListener::bind(&path).unwrap());
        }
        bench
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    fn bus(&self, name: &str) -> PathBuf {
        self.buses.path().join(name)
    }

    fn stub(&self, name: &str, body: &str) {
        let path = self.path("bin").join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn create(&self, name: &str, windowing: &str) {
        let created = self.command(&["create", name, "--executable", "/bin/sh"], None);
        assert!(created.status.success());
        let path = self
            .path("data")
            .join("wrappings/instances")
            .join(name)
            .join("instance.toml");
        let text = BARE.to_owned();
        std::fs::write(
            &path,
            text.replace(
                "windowing = \"wayland\"",
                &format!("windowing = \"{windowing}\""),
            ),
        )
        .unwrap();
    }

    fn grant_portals(&self, name: &str) {
        let path = self
            .path("data")
            .join("wrappings/instances")
            .join(name)
            .join("instance.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            format!("{text}\n[portals]\ngrants = [\"file_chooser\", \"open_uri\", \"settings\", \"print\"]\napp_marker = true\n"),
        )
        .unwrap();
        std::fs::create_dir_all(
            self.path("run/doc/by-app")
                .join(format!("com.mudlej.wrappings.{name}")),
        )
        .unwrap();
    }

    fn command(&self, arguments: &[&str], wayland: Option<String>) -> std::process::Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wrappings"));
        command
            .args(arguments)
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", self.bus("bus-real").display()),
            )
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", self.bus("system-bus-real").display()),
            )
            .env_remove("DISPLAY")
            .env_remove("XAUTHORITY");
        match wayland {
            Some(value) => command.env("WAYLAND_DISPLAY", value),
            None => command.env_remove("WAYLAND_DISPLAY"),
        };
        command.output().unwrap()
    }

    fn measure(&self, name: &str, label: &str, alternating: bool) -> u64 {
        let mut internal = Vec::new();
        let mut wall = Vec::new();
        for round in 0..RUNS {
            let wayland = alternating.then(|| format!("wayland-{round}"));
            let started = Instant::now();
            let output = self.command(&["--timing", "run", name, "-c", "true"], wayland);
            wall.push(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let reported = String::from_utf8_lossy(&output.stderr)
                .lines()
                .find(|line| line.starts_with("timing: "))
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("no timing line for {label}"));
            internal.push(
                reported
                    .trim_start_matches("timing: ")
                    .trim_end_matches(" us to bwrap")
                    .parse::<u64>()
                    .unwrap(),
            );
        }
        internal.sort_unstable();
        wall.sort_unstable();
        let median = internal[RUNS / 2];
        println!(
            "{label:<44} internal median {median:>6} us  max {:>6} us  wall median {:>6} us",
            internal[RUNS - 1],
            wall[RUNS / 2]
        );
        median
    }
}

fn build_gpu_root(root: &Path) -> PathBuf {
    let fabricated = root.join("gpuroot");
    std::fs::create_dir_all(fabricated.join("dev/dri")).unwrap();
    std::fs::create_dir_all(fabricated.join("sys/dev/char")).unwrap();
    let drm = fabricated.join("sys/devices/pci0000:00/0000:00:02.0/drm");
    std::fs::create_dir_all(drm.join("card0")).unwrap();
    std::os::unix::fs::symlink("/dev/null", fabricated.join("dev/dri/card0")).unwrap();
    std::os::unix::fs::symlink(drm.join("card0"), fabricated.join("sys/dev/char/226:0")).unwrap();
    for index in 1..SCAN_ENTRIES {
        let target = fabricated.join(format!("sys/devices/virtual/other{index}"));
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, fabricated.join(format!("sys/dev/char/1:{index}")))
            .unwrap();
    }
    fabricated
}

fn measure_scan(bench: &Bench) -> u64 {
    let fabricated = build_gpu_root(bench.root.path());
    let env = Env {
        home: Some(bench.path("home")),
        data_home: Some(bench.path("data")),
        config_home: Some(bench.path("config")),
        runtime_dir: Some(bench.path("run")),
        ..Env::default()
    };
    let paths = Paths::from_env(&env).unwrap();
    let mut taken = Vec::new();
    for _ in 0..RUNS {
        let started = Instant::now();
        let probed = host::probe(&host::Probe {
            root: &fabricated,
            env: &env,
            paths: &paths,
            windowing: Windowing::None,
            gpu: true,
            audio: false,
            network: NetworkMode::None,
        });
        taken.push(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
        let gpu = probed.gpu.unwrap();
        assert!(gpu.dri);
        assert_eq!(gpu.char_links.len(), 1);
    }
    taken.sort_unstable();
    let median = taken[RUNS / 2];
    println!(
        "{:<44} median          {median:>6} us  max {:>6} us",
        format!("the {SCAN_ENTRIES} entry gpu scan"),
        taken[RUNS - 1]
    );
    median
}

#[test]
#[ignore = "measures time, run just speed on a quiet computer"]
fn the_overhead_stays_inside_the_budget() {
    let bench = Bench::new();
    bench.create("clean", "none");
    bench.create("noisy", "wayland");
    bench.create("portals", "none");
    bench.grant_portals("portals");

    let scan = measure_scan(&bench);
    let mut medians = vec![
        (
            bench.measure("clean", "one stage, nothing changed", false),
            "one stage, nothing changed",
        ),
        (
            bench.measure("noisy", "one stage, every launch writes", true),
            "one stage, every launch writes",
        ),
    ];

    bench.stub(
        "systemd-run",
        "#!/bin/sh\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
    );
    medians.push((
        bench.measure("clean", "two stages, nothing changed", false),
        "two stages, nothing changed",
    ));
    let shipping = bench.measure("noisy", "two stages, every launch writes", true);
    medians.push((shipping, "two stages, every launch writes"));
    medians.push((
        bench.measure("portals", "two stages, the picker and the bridge", false),
        "two stages, the picker and the bridge",
    ));

    println!(
        "the shipping shape is the last row plus the scan: {} us",
        shipping + scan
    );
    println!(
        "the real systemd-run D-Bus round trip is not measurable here and is on the confirmation list"
    );

    for (median, label) in medians {
        let total = median + scan;
        assert!(
            total < BUDGET_MICROS,
            "{label} took {median} us and the scan {scan} us, the budget is {BUDGET_MICROS} us"
        );
    }
}
