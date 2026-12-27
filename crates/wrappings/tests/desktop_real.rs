#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WRAPPER: &str = r#"#!/bin/sh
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

const PROXY: &str = r#"#!/bin/sh
exec 2>/dev/null
for a in "$@"; do case "$a" in --fd=*) fd=${a#--fd=} ;; esac; done
printf x > /proc/self/fd/$fd
sleep 5
"#;

struct Desktop {
    root: tempfile::TempDir,
    glib: Option<PathBuf>,
}

fn tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .map(|directory| Path::new(directory).join(name))
        .find(|candidate| candidate.is_file())
}

impl Desktop {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for directory in [
            "config",
            "data/applications",
            "system/applications",
            "home",
            "run",
            "bin",
        ] {
            std::fs::create_dir_all(root.path().join(directory)).unwrap();
        }
        let desktop = Self { root, glib: None };
        desktop.stub("bwrap", WRAPPER);
        desktop.stub("xdg-dbus-proxy", PROXY);
        Self {
            glib: desktop.build_glib(),
            ..desktop
        }
    }

    fn build_glib(&self) -> Option<PathBuf> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/glib_launcher.c");
        let binary = self.path("bin/glib_launcher");
        let flags = Command::new("pkg-config")
            .args(["--cflags", "--libs", "gio-unix-2.0"])
            .output()
            .ok()?;
        if !flags.status.success() {
            return None;
        }
        let flags = String::from_utf8_lossy(&flags.stdout);
        let built = Command::new("gcc")
            .arg("-o")
            .arg(&binary)
            .arg(&source)
            .args(flags.split_whitespace())
            .output()
            .ok()?;
        if !built.status.success() {
            println!("{}", String::from_utf8_lossy(&built.stderr));
            return None;
        }
        Some(binary)
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    fn stub(&self, name: &str, body: &str) {
        let path = self.path("bin").join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn install(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path("system/applications").join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn install_real(&self, name: &str) -> Option<PathBuf> {
        let text = std::fs::read_to_string(PathBuf::from("/usr/share/applications").join(name))
            .or_else(|_| {
                std::fs::read_to_string(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../wrappings-core/tests/entries")
                        .join(name),
                )
            })
            .ok()?;
        Some(self.install(name, &text))
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wrappings"));
        command
            .args(arguments)
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_DATA_DIRS", self.path("system"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env(
                "PATH",
                format!("{}:{}", self.path("bin").display(), env_path()),
            )
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env_remove("XAUTHORITY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS");
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    fn create(&self, instance: &str, source: Option<&Path>, autostart: bool) {
        let created = self.run(&["create", instance, "--executable", "/bin/sh"]);
        assert!(created.status.success(), "{}", stderr(&created));
        let path = self.instance_file(instance, "instance.toml");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("windowing = \"wayland\"", "windowing = \"none\"");
        let mut desktop = String::from("\n[desktop]\ngenerate = true\n");
        if autostart {
            desktop.push_str("autostart = true\n");
        }
        if let Some(source) = source {
            desktop.push_str(&format!("source = \"{}\"\n", source.display()));
        }
        std::fs::write(&path, format!("{text}{desktop}")).unwrap();
    }

    fn instance_file(&self, instance: &str, file: &str) -> PathBuf {
        self.path("data")
            .join("wrappings/instances")
            .join(instance)
            .join(file)
    }

    fn generated(&self, instance: &str) -> PathBuf {
        self.path("data/applications")
            .join(format!("com.mudlej.wrappings.{instance}.desktop"))
    }

    fn state(&self, instance: &str) -> String {
        std::fs::read_to_string(self.instance_file(instance, "state.toml")).unwrap_or_default()
    }

    fn mimeapps(&self) -> PathBuf {
        self.path("config/mimeapps.list")
    }

    fn glib(&self, mode: &str, argument: &str) -> Option<String> {
        let binary = self.glib.as_ref()?;
        let output = Command::new(binary)
            .args([mode, argument])
            .env("HOME", self.path("home"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_DATA_DIRS", self.path("system"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .output()
            .unwrap();
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn validate(&self, path: &Path) -> Option<String> {
        let program = tool("desktop-file-validate")?;
        let output = Command::new(program).arg(path).output().unwrap();
        Some(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

fn env_path() -> String {
    std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned())
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn every_generated_entry_validates() {
    let desktop = Desktop::new();
    let Some(_) = tool("desktop-file-validate") else {
        println!("desktop-file-validate is not on PATH, this test is skipped");
        return;
    };
    let sources = [
        "nvim.desktop",
        "x11vnc.desktop",
        "brave.desktop",
        "vim.desktop",
        "hostile.desktop",
    ];
    let mut checked = 0;
    for (index, name) in sources.iter().enumerate() {
        let Some(path) = desktop.install_real(name) else {
            continue;
        };
        let instance = format!("case{index}");
        desktop.create(&instance, Some(&path), false);
        let synced = desktop.run(&["desktop", "sync", &instance]);
        assert!(synced.status.success(), "{name}, {}", stderr(&synced));
        let reported = desktop.validate(&desktop.generated(&instance)).unwrap();
        assert!(reported.trim().is_empty(), "{name}, {reported}");
        checked += 1;
    }
    assert!(checked >= 3, "only {checked} sources were derived");
}

#[test]
fn glib_accepts_the_generated_entry() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        println!("the glib harness could not be built, this test is skipped");
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());

    let verdict = desktop
        .glib("from-file", desktop.generated("nvim").to_str().unwrap())
        .unwrap();
    assert!(verdict.starts_with("accepted "), "{verdict}");
    assert!(verdict.contains("run nvim %F"), "{verdict}");
}

#[test]
fn the_generated_entry_becomes_the_handler() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());

    let handlers = desktop.glib("handlers", "text/plain").unwrap();
    assert_eq!(
        handlers.lines().next(),
        Some("com.mudlej.wrappings.nvim.desktop"),
        "{handlers}"
    );
    assert_eq!(
        desktop.glib("default", "text/plain").unwrap(),
        "com.mudlej.wrappings.nvim.desktop"
    );
}

#[test]
fn a_new_sandbox_leaves_what_another_app_opens() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let entry = |name: &str| {
        format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec=true %f\nMimeType=text/plain;\n"
        )
    };
    desktop.install("editor.desktop", &entry("Editor"));
    let source = desktop.install("viewer.desktop", &entry("Viewer"));
    let offer = |order: &str| {
        std::fs::write(
            desktop.path("system/applications/mimeinfo.cache"),
            format!("[MIME Cache]\ntext/plain={order}\n"),
        )
        .unwrap();
    };
    offer("editor.desktop;viewer.desktop;");
    desktop.create("viewer", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "viewer"]).status.success());
    assert_eq!(
        desktop.glib("default", "text/plain").unwrap(),
        "editor.desktop"
    );

    std::fs::remove_file(desktop.mimeapps()).unwrap();
    offer("viewer.desktop;editor.desktop;");
    desktop.create("second", Some(&source), false);
    assert!(
        desktop
            .run(&["desktop", "remove", "viewer"])
            .status
            .success()
    );
    assert!(desktop.run(&["desktop", "sync", "second"]).status.success());
    assert_eq!(
        desktop.glib("default", "text/plain").unwrap(),
        "com.mudlej.wrappings.second.desktop"
    );
}

#[test]
fn shadowing_hides_the_original() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(
        desktop
            .glib("lookup", "nvim.desktop")
            .unwrap()
            .starts_with("found "),
        "the original was not findable before the shadow"
    );

    let shadowed = desktop.run(&["desktop", "shadow", "nvim"]);
    assert!(shadowed.status.success(), "{}", stderr(&shadowed));
    assert_eq!(desktop.glib("lookup", "nvim.desktop").unwrap(), "missing");
    assert!(desktop.state("nvim").contains("[[shadowed]]"));
}

#[test]
fn unshadowing_restores_it() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(desktop.run(&["desktop", "shadow", "nvim"]).status.success());

    let undone = desktop.run(&["desktop", "unshadow", "nvim"]);
    assert!(undone.status.success(), "{}", stderr(&undone));
    assert!(
        desktop
            .glib("lookup", "nvim.desktop")
            .unwrap()
            .starts_with("found "),
        "the original did not come back"
    );
    let listed = std::fs::read_to_string(desktop.mimeapps()).unwrap();
    assert!(listed.contains("text/plain=nvim.desktop"), "{listed}");
    assert!(!desktop.state("nvim").contains("[[shadowed]]"));
}

#[test]
fn a_dangling_default_is_repaired() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert_eq!(
        desktop.glib("default", "text/plain").unwrap(),
        "nvim.desktop",
        "the recorded default was not the original before the shadow"
    );

    let shadowed = desktop.run(&["desktop", "shadow", "nvim"]);
    assert!(shadowed.status.success(), "{}", stderr(&shadowed));
    assert!(
        stdout(&shadowed).contains("text/plain was opening with nvim.desktop"),
        "{}",
        stdout(&shadowed)
    );
    assert_eq!(
        desktop.glib("default", "text/plain").unwrap(),
        "com.mudlej.wrappings.nvim.desktop",
        "the type still resolves to an entry that cannot launch"
    );
}

#[test]
fn unshadowing_removes_a_default_it_cannot_restore() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(desktop.run(&["desktop", "shadow", "nvim"]).status.success());

    std::fs::remove_file(&source).unwrap();
    let undone = desktop.run(&["desktop", "unshadow", "nvim"]);
    assert!(undone.status.success(), "{}", stderr(&undone));
    assert!(
        stdout(&undone).contains("text/plain has no default now"),
        "{}",
        stdout(&undone)
    );

    let listed = std::fs::read_to_string(desktop.mimeapps()).unwrap();
    assert!(!listed.contains("text/plain="), "{listed}");
    let resolved = desktop.glib("default", "text/plain").unwrap();
    assert_eq!(
        resolved, "com.mudlej.wrappings.nvim.desktop",
        "the type resolves to {resolved}, which is not an entry that exists"
    );
}

#[test]
fn a_hidden_recorded_value_is_not_restored() {
    let desktop = Desktop::new();
    if desktop.glib.is_none() {
        return;
    }
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(desktop.run(&["desktop", "shadow", "nvim"]).status.success());

    let installed = std::fs::read_to_string(&source).unwrap();
    std::fs::write(
        &source,
        installed.replace("[Desktop Entry]", "[Desktop Entry]\nHidden=true"),
    )
    .unwrap();

    let undone = desktop.run(&["desktop", "unshadow", "nvim"]);
    assert!(undone.status.success(), "{}", stderr(&undone));
    assert!(
        stdout(&undone).contains("text/plain has no default now"),
        "a value naming a hidden entry was put back, {}",
        stdout(&undone)
    );
    let listed = std::fs::read_to_string(desktop.mimeapps()).unwrap();
    assert!(!listed.contains("text/plain=nvim.desktop"), "{listed}");
}

#[test]
fn a_lost_default_reaches_the_launch() {
    let desktop = Desktop::new();
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(desktop.run(&["desktop", "shadow", "nvim"]).status.success());

    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();
    let launched = desktop.run(&["run", "nvim", "-c", "true"]);
    assert!(launched.status.success(), "{}", stderr(&launched));

    let state = desktop.state("nvim");
    assert!(state.contains("default_handler_lost"), "{state}");
    assert!(state.contains("text/plain"), "{state}");
    assert!(
        state.contains("wrappings desktop shadow nvim"),
        "the repair is not named, {state}"
    );
}

#[test]
fn status_reports_a_lost_default_with_detail() {
    let desktop = Desktop::new();
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(desktop.run(&["desktop", "shadow", "nvim"]).status.success());
    std::fs::write(
        desktop.mimeapps(),
        "[Default Applications]\ntext/plain=nvim.desktop\n",
    )
    .unwrap();

    let reported = stdout(&desktop.run(&["desktop", "status", "nvim"]));
    assert!(
        reported.contains("lost      text/plain opens with nvim.desktop"),
        "{reported}"
    );
    assert!(
        reported.contains("which is hidden and cannot launch"),
        "{reported}"
    );
    assert!(
        reported.contains("com.mudlej.wrappings.nvim.desktop"),
        "{reported}"
    );
}

#[test]
fn a_local_edit_is_not_destroyed() {
    let desktop = Desktop::new();
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());

    let generated = desktop.generated("nvim");
    let mine = std::fs::read_to_string(&generated).unwrap() + "X-Mine=kept\n";
    std::fs::write(&generated, &mine).unwrap();

    let refused = desktop.run(&["desktop", "sync", "nvim"]);
    assert_eq!(refused.status.code(), Some(1), "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("has changed since wrappings wrote it"),
        "{}",
        stderr(&refused)
    );
    assert!(stderr(&refused).contains("--force"), "{}", stderr(&refused));
    assert_eq!(std::fs::read_to_string(&generated).unwrap(), mine);

    let forced = desktop.run(&["desktop", "sync", "nvim", "--force"]);
    assert!(forced.status.success(), "{}", stderr(&forced));
    assert!(
        !std::fs::read_to_string(&generated)
            .unwrap()
            .contains("X-Mine")
    );
}

#[test]
fn drift_reaches_the_launch() {
    let desktop = Desktop::new();
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());

    let clean = desktop.run(&["run", "nvim", "-c", "true"]);
    assert!(clean.status.success(), "{}", stderr(&clean));
    assert!(
        !desktop.state("nvim").contains("desktop_entry_drift"),
        "a launch before any change reported drift, {}",
        desktop.state("nvim")
    );

    let upstream = std::fs::read_to_string(&source).unwrap();
    std::fs::write(&source, upstream.replace("Name=Neovim", "Name=Neovim 2")).unwrap();

    let after = desktop.run(&["run", "nvim", "-c", "true"]);
    assert!(after.status.success(), "{}", stderr(&after));
    let state = desktop.state("nvim");
    assert!(state.contains("desktop_entry_drift"), "{state}");
    assert!(state.contains("wrappings desktop sync nvim"), "{state}");
}

#[test]
fn removing_takes_the_entry_the_autostart_and_the_mask_with_it() {
    let desktop = Desktop::new();
    let Some(source) = desktop.install_real("nvim.desktop") else {
        return;
    };
    desktop.create("nvim", Some(&source), true);
    assert!(desktop.run(&["desktop", "sync", "nvim"]).status.success());
    assert!(desktop.run(&["desktop", "shadow", "nvim"]).status.success());
    let autostart = desktop.path("config/autostart/com.mudlej.wrappings.nvim.desktop");
    let mask = desktop.path("data/applications/nvim.desktop");
    assert!(autostart.is_file());
    assert!(mask.is_file());

    let removed = desktop.run(&["desktop", "remove", "nvim"]);
    assert!(removed.status.success(), "{}", stderr(&removed));
    assert!(!desktop.generated("nvim").exists());
    assert!(!autostart.exists());
    assert!(!mask.exists());
    let state = desktop.state("nvim");
    assert!(!state.contains("[[shadowed]]"), "{state}");
    assert!(!state.contains("[desktop_entry]"), "{state}");
}

#[test]
fn the_autostart_copy_is_written_and_stripped() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "agent.desktop",
        "[Desktop Entry]\nType=Application\nName=Agent\nExec=/usr/bin/agent %f\nHidden=true\nX-GNOME-Autostart-enabled=false\n",
    );
    desktop.create("agent", Some(&source), true);
    assert!(desktop.run(&["desktop", "sync", "agent"]).status.success());

    let autostart = std::fs::read_to_string(
        desktop.path("config/autostart/com.mudlej.wrappings.agent.desktop"),
    )
    .unwrap();
    assert!(!autostart.contains("Hidden"), "{autostart}");
    assert!(
        !autostart.contains("X-GNOME-Autostart-enabled"),
        "{autostart}"
    );
    assert!(autostart.contains("run agent %f"), "{autostart}");
    let generated = std::fs::read_to_string(desktop.generated("agent")).unwrap();
    assert!(generated.contains("Hidden=true"), "{generated}");
}

#[test]
fn a_source_inside_the_applications_directory_refuses_to_be_masked() {
    let desktop = Desktop::new();
    let source = desktop.path("data/applications/local.desktop");
    std::fs::write(
        &source,
        "[Desktop Entry]\nType=Application\nName=Local\nExec=/bin/sh %f\n",
    )
    .unwrap();
    desktop.create("local", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "local"]).status.success());

    let refused = desktop.run(&["desktop", "shadow", "local"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        stderr(&refused).contains("is already in"),
        "{}",
        stderr(&refused)
    );
    assert!(
        stderr(&refused).contains("directory precedence"),
        "{}",
        stderr(&refused)
    );
}

#[test]
fn the_flags_of_the_installed_entry_are_reported_and_not_copied() {
    let desktop = Desktop::new();
    let Some(source) = desktop.install_real("brave.desktop") else {
        return;
    };
    desktop.create("brave", Some(&source), false);
    let synced = desktop.run(&["desktop", "sync", "brave"]);
    assert!(synced.status.success(), "{}", stderr(&synced));
    let reported = stdout(&synced);
    assert!(reported.contains("--ozone-platform=wayland"), "{reported}");
    assert!(
        reported.contains(
            "flags = [\"--enable-features=UseOzonePlatform\", \"--ozone-platform=wayland\"]"
        ),
        "{reported}"
    );
    let generated = std::fs::read_to_string(desktop.generated("brave")).unwrap();
    assert!(!generated.contains("ozone"), "{generated}");
}

#[test]
fn sync_without_a_name_takes_every_instance_that_asked_for_a_launcher() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "one.desktop",
        "[Desktop Entry]\nType=Application\nName=One\nExec=/usr/bin/one %f\n",
    );
    desktop.create("one", Some(&source), false);
    let created = desktop.run(&["create", "two", "--executable", "/bin/sh"]);
    assert!(created.status.success(), "{}", stderr(&created));

    let synced = desktop.run(&["desktop", "sync"]);
    assert!(synced.status.success(), "{}", stderr(&synced));
    assert!(desktop.generated("one").is_file());
    assert!(
        !desktop.generated("two").exists(),
        "an instance without desktop.generate was given a launcher"
    );

    let reported = stdout(&desktop.run(&["desktop", "status"]));
    assert!(reported.contains("one\n"), "{reported}");
    assert!(reported.contains("two\n"), "{reported}");
    assert!(
        reported.contains("none, run wrappings desktop sync"),
        "{reported}"
    );
}

#[test]
fn a_source_that_stops_parsing_leaves_the_last_good_entry_alone() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "one.desktop",
        "[Desktop Entry]\nType=Application\nName=One\nExec=/usr/bin/one %f\n",
    );
    desktop.create("one", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "one"]).status.success());
    let good = std::fs::read_to_string(desktop.generated("one")).unwrap();

    std::fs::write(&source, "[Desktop Entry]\nName One\n").unwrap();
    let refused = desktop.run(&["desktop", "sync", "one"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("line 2"), "{}", stderr(&refused));
    assert_eq!(
        std::fs::read_to_string(desktop.generated("one")).unwrap(),
        good
    );
}

fn flags_from(reported: &str) -> Vec<String> {
    let line = reported
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("flags = "))
        .unwrap_or_else(|| panic!("no flags line in {reported}"));
    let parsed: toml::Table = line.parse().unwrap_or_else(|error| {
        panic!("the line we told the user to paste does not parse, {error}, {line}")
    });
    parsed["flags"]
        .as_array()
        .unwrap_or_else(|| panic!("flags is not an array in {line}"))
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap_or_else(|| panic!("a flag is not a string in {line}"))
                .to_owned()
        })
        .collect()
}

#[test]
fn the_flags_line_parses_as_toml_and_says_what_the_arguments_are() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "odd.desktop",
        "[Desktop Entry]\nType=Application\nName=Odd\nExec=\"/opt/some app/bin/prog\" --flag=\"a b\" --quote=\\\"q\\\" --back=\"one\\\\\\\\two\" 50%% %U\n",
    );
    desktop.create("odd", Some(&source), false);
    let synced = desktop.run(&["desktop", "sync", "odd"]);
    assert!(synced.status.success(), "{}", stderr(&synced));

    assert_eq!(
        flags_from(&stdout(&synced)),
        ["--flag=a b", "--quote=\"q\"", "--back=one\\two", "50%"]
    );
}

#[test]
fn a_local_edit_names_only_what_the_user_changed() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "one.desktop",
        "[Desktop Entry]\nType=Application\nName=One\nName[de]=Eins\nComment=First\nExec=/usr/bin/one %f\nIcon=one\nTerminal=false\n",
    );
    desktop.create("one", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "one"]).status.success());

    let generated = desktop.generated("one");
    let written = std::fs::read_to_string(&generated).unwrap();
    std::fs::write(&generated, written.replace("Icon=one", "Icon=changed")).unwrap();

    let refused = desktop.run(&["desktop", "sync", "one"]);
    assert_eq!(refused.status.code(), Some(1), "{}", stdout(&refused));
    let hint = stderr(&refused);
    assert!(hint.contains("Desktop Entry/Icon"), "{hint}");
    for untouched in ["Name", "Comment", "Terminal", "Type", "Exec"] {
        assert!(
            !hint.contains(&format!("Desktop Entry/{untouched}")),
            "{untouched} was named as edited, {hint}"
        );
    }
}

#[test]
fn a_translation_change_is_named_rather_than_silent() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "one.desktop",
        "[Desktop Entry]\nType=Application\nName=One\nName[de]=Eins\nComment=First\nExec=/usr/bin/one %f\n",
    );
    desktop.create("one", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "one"]).status.success());

    let installed = std::fs::read_to_string(&source).unwrap();
    std::fs::write(
        &source,
        installed.replace("Name[de]=Eins", "Name[de]=Einer"),
    )
    .unwrap();

    let reported = stdout(&desktop.run(&["desktop", "status", "one"]));
    assert!(
        reported.contains("the installed entry changed"),
        "{reported}"
    );
    assert!(
        reported.contains("Desktop Entry/Name[de]"),
        "a translation only change reported no key at all, {reported}"
    );
    assert!(
        !reported.contains("Desktop Entry/Comment"),
        "an untouched key was named, {reported}"
    );
}

const OBSIDIAN: &str = "[Desktop Entry]\nType=Application\nName=Obsidian\nName[de]=Obsidian\nExec=/bin/sh %U\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\n";
const OBSIDIAN_BUBBLE: &str = "[Desktop Entry]\nType=Application\nName=Obsidian (bubble)\nExec=bubblejail run --debug-bwrap-args dev-bind /dev/null /dev/null -- obsidian /bin/sh %U\n";

struct Moved {
    desktop: Desktop,
    entry: PathBuf,
}

impl Moved {
    fn new(old_file: &str) -> Self {
        let desktop = Desktop::new();
        desktop.install("obsidian.desktop", OBSIDIAN);
        let entry = desktop.path("data/applications").join(old_file);
        std::fs::write(&entry, OBSIDIAN_BUBBLE).unwrap();
        let original = desktop.path("data/bubblejail/instances/obsidian");
        std::fs::create_dir_all(original.join("home")).unwrap();
        std::fs::write(
            original.join("services.toml"),
            "[common]\nexecutable_name = [\"/bin/sh\"]\n\n[wayland]\n",
        )
        .unwrap();
        std::fs::write(
            desktop.mimeapps(),
            format!("[Default Applications]\nx-scheme-handler/http={old_file}\nx-scheme-handler/https={old_file}\ntext/plain=other.desktop\n"),
        )
        .unwrap();
        let moved = Self { desktop, entry };
        let adopted = moved
            .desktop
            .run(&["migrate", "adopt", "obsidian", "--copy"]);
        assert!(adopted.status.success(), "{}", stderr(&adopted));
        moved
    }

    fn menu(&self, action: &str, which: &str) -> String {
        let done = self.desktop.run(&["desktop", action, "obsidian", which]);
        assert!(done.status.success(), "{}", stderr(&done));
        stdout(&done)
    }

    fn defaults(&self) -> String {
        std::fs::read_to_string(self.desktop.mimeapps()).unwrap()
    }

    fn mask(&self) -> PathBuf {
        self.desktop.path("data/applications/obsidian.desktop")
    }
}

fn masked(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.contains("Hidden=true"))
}

#[test]
fn a_moved_sandbox_keeps_its_own_name_and_the_extra_device() {
    let moved = Moved::new("obsidian.desktop");
    let config =
        std::fs::read_to_string(moved.desktop.instance_file("obsidian", "instance.toml")).unwrap();
    assert!(config.contains("name = \"Obsidian\""), "{config}");
    assert!(config.contains("/dev/null"), "{config}");
    let launcher = std::fs::read_to_string(moved.desktop.generated("obsidian")).unwrap();
    assert!(launcher.contains("Name=Obsidian\n"), "{launcher}");
    assert!(!launcher.contains("Name[de]"), "{launcher}");
}

#[test]
fn hiding_a_bubblejail_launcher_never_uncovers_the_installed_app() {
    let moved = Moved::new("obsidian.desktop");
    let shown = moved.menu("hide", "bubblejail");
    assert!(
        shown.contains("bubblejail Obsidian (bubble) is hidden"),
        "{shown}"
    );
    assert!(shown.contains("installed Obsidian is hidden"), "{shown}");
    assert!(masked(&moved.mask()));
    assert!(
        moved
            .defaults()
            .contains("x-scheme-handler/http=com.mudlej.wrappings.obsidian.desktop"),
        "{}",
        moved.defaults()
    );
    assert!(moved.defaults().contains("text/plain=other.desktop"));

    moved.menu("show", "bubblejail");
    assert_eq!(
        std::fs::read_to_string(&moved.entry).unwrap(),
        OBSIDIAN_BUBBLE
    );
}

#[test]
fn each_entry_can_be_shown_and_hidden_on_its_own() {
    for old_file in ["obsidian.desktop", "bubble_obsidian.desktop"] {
        let moved = Moved::new(old_file);
        moved.menu("hide", "bubblejail");
        moved.menu("hide", "installed");
        moved.menu("hide", "installed");
        assert!(masked(&moved.mask()), "{old_file}");

        let shown = moved.menu("show", "installed");
        assert!(shown.contains("installed Obsidian is shown"), "{shown}");
        assert!(shown.contains("(bubble) is hidden"), "{shown}");
        assert!(!moved.mask().exists(), "{old_file}");

        moved.menu("hide", "installed");
        moved.menu("show", "bubblejail");
        assert_eq!(
            std::fs::read_to_string(&moved.entry).unwrap(),
            OBSIDIAN_BUBBLE,
            "{old_file}"
        );
    }
}

#[test]
fn an_installed_app_covered_by_a_bubblejail_launcher_says_so() {
    let moved = Moved::new("obsidian.desktop");
    moved.menu("hide", "installed");
    assert_eq!(
        std::fs::read_to_string(&moved.entry).unwrap(),
        OBSIDIAN_BUBBLE
    );
    let refused = moved
        .desktop
        .run(&["desktop", "show", "obsidian", "installed"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("covers"), "{}", stderr(&refused));
    assert_eq!(
        std::fs::read_to_string(&moved.entry).unwrap(),
        OBSIDIAN_BUBBLE
    );
}

#[test]
fn deleting_a_moved_sandbox_puts_every_entry_and_default_back() {
    for old_file in ["obsidian.desktop", "bubble_obsidian.desktop"] {
        let moved = Moved::new(old_file);
        let before = moved.defaults();
        moved.menu("hide", "bubblejail");
        moved.menu("hide", "installed");
        let deleted = moved.desktop.run(&["delete", "obsidian", "--yes"]);
        assert!(deleted.status.success(), "{}", stderr(&deleted));
        assert_eq!(
            std::fs::read_to_string(&moved.entry).unwrap(),
            OBSIDIAN_BUBBLE,
            "{old_file}"
        );
        assert_eq!(moved.mask().exists(), old_file == "obsidian.desktop");
        assert!(!moved.desktop.generated("obsidian").exists());
        assert_eq!(moved.defaults(), before, "{old_file}");
    }
}

#[test]
fn a_launcher_the_user_wrote_survives_hiding_and_unhiding() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "tool.desktop",
        &OBSIDIAN.replace("/bin/sh", "/usr/bin/tool"),
    );
    let own = desktop.path("data/applications/tool.desktop");
    let text = "[Desktop Entry]\nType=Application\nName=My tool\nExec=/bin/sh --mine\n";
    std::fs::write(&own, text).unwrap();
    desktop.create("tool", Some(&source), false);
    assert!(desktop.run(&["desktop", "sync", "tool"]).status.success());
    for (hide, show) in [
        (
            vec!["desktop", "shadow", "tool"],
            vec!["desktop", "unshadow", "tool"],
        ),
        (
            vec!["desktop", "hide", "tool", "installed"],
            vec!["desktop", "show", "tool", "installed"],
        ),
    ] {
        assert!(desktop.run(&hide).status.success());
        assert!(masked(&own));
        let shown = desktop.run(&show);
        assert!(shown.status.success(), "{}", stderr(&shown));
        assert_eq!(std::fs::read_to_string(&own).unwrap(), text);
    }
}

#[test]
fn two_sandboxes_of_one_app_share_the_hidden_entry() {
    let desktop = Desktop::new();
    let source = desktop.install(
        "tool.desktop",
        &OBSIDIAN.replace("/bin/sh", "/usr/bin/tool"),
    );
    for name in ["one", "two"] {
        desktop.create(name, Some(&source), false);
        assert!(desktop.run(&["desktop", "sync", name]).status.success());
        assert!(
            desktop
                .run(&["desktop", "hide", name, "installed"])
                .status
                .success()
        );
    }
    let mask = desktop.path("data/applications/tool.desktop");
    assert!(desktop.run(&["delete", "one", "--yes"]).status.success());
    assert!(masked(&mask), "deleting one sandbox showed the app again");
    let shown = desktop.run(&["desktop", "show", "two", "installed"]);
    assert!(shown.status.success(), "{}", stderr(&shown));
    assert!(!mask.exists());
}
