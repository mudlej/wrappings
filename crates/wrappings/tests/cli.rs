#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wrappings_core::error::{
    EnvError, Error, IoAction, IoError, NameError, PresetError, SchemaError, StoreError,
    ValidationIssue,
};

struct Sandbox {
    root: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self::hold(tempfile::tempdir().unwrap())
    }

    fn in_the_workspace() -> Self {
        let holding = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/cli-tests");
        std::fs::create_dir_all(&holding).unwrap();
        let holding = holding.canonicalize().unwrap();
        Self::hold(tempfile::TempDir::new_in(holding).unwrap())
    }

    fn hold(root: tempfile::TempDir) -> Self {
        for directory in ["config", "data", "run"] {
            std::fs::create_dir(root.path().join(directory)).unwrap();
        }
        Self { root }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    fn stub_bwrap(&self) {
        use std::os::unix::fs::PermissionsExt;
        let bin = self.path("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("bwrap");
        std::fs::write(
            &stub,
            r#"#!/bin/sh
prev=
json=
for a in "$@"; do
  if [ "$prev" = --json-status-fd ]; then json=$a; fi
  prev=$a
done
while [ "$1" != "--" ]; do shift; done
shift
if [ -n "$json" ]; then
  printf '{ "child-pid": %d, "mnt-namespace": 4026534020 }
' $$ > /proc/self/fd/$json
fi
for a in "$@"; do
  shift
  case $a in /run/wrappings/agent) a=$AGENT ;; esac
  set -- "$@" "$a"
done
"$@"
code=$?
if [ -n "$json" ]; then
  printf '{ "exit-code": %d }
' $code > /proc/self/fd/$json
fi
exit $code
"#,
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn run(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wrappings"))
            .arg("--config-home")
            .arg(self.path("config"))
            .arg("--data-home")
            .arg(self.path("data"))
            .arg("--runtime-dir")
            .arg(self.path("run"))
            .args(arguments)
            .env(
                "AGENT",
                Path::new(env!("CARGO_BIN_EXE_wrappings")).with_file_name("wrappings-agent"),
            )
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env_remove("VISUAL")
            .env_remove("EDITOR")
            .output()
            .unwrap()
    }

    fn spawn(&self, arguments: &[&str]) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_wrappings"))
            .arg("--config-home")
            .arg(self.path("config"))
            .arg("--data-home")
            .arg(self.path("data"))
            .arg("--runtime-dir")
            .arg(self.path("run"))
            .args(arguments)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    fn preset_file(&self, name: &str, version: u32) -> PathBuf {
        self.path("config")
            .join("wrappings/presets")
            .join(format!("{name}.v{version}.toml"))
    }

    fn instance_file(&self, name: &str, file: &str) -> PathBuf {
        self.path("data")
            .join("wrappings/instances")
            .join(name)
            .join(file)
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

fn write_editor(directory: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = directory.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn no_arguments_into_a_pipe_names_the_subcommands_and_exits_2() {
    let output = Command::new(env!("CARGO_BIN_EXE_wrappings"))
        .output()
        .unwrap();
    assert_eq!(code(&output), 2);
    let text = stderr(&output);
    assert!(text.contains("stdout is not a terminal"), "{text}");
    assert!(text.contains("Usage: wrappings"), "{text}");
    for command in ["list", "create", "run", "desktop", "preset"] {
        assert!(text.contains(command), "{command} missing from {text}");
    }
}

#[test]
fn create_list_show_delete() {
    let sandbox = Sandbox::new();

    let created = sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    assert_eq!(code(&created), 0, "{}", stderr(&created));
    assert!(stdout(&created).contains("created brave"));

    let listed = sandbox.run(&["list"]);
    assert_eq!(code(&listed), 0);
    assert_eq!(stdout(&listed).trim(), "brave");

    let shown = sandbox.run(&["show", "brave"]);
    assert_eq!(code(&shown), 0);
    assert!(
        stdout(&shown).contains("executable /bin/sh"),
        "{}",
        stdout(&shown)
    );

    let deleted = sandbox.run(&["delete", "brave", "--yes"]);
    assert_eq!(code(&deleted), 0, "{}", stderr(&deleted));
    assert_eq!(stdout(&sandbox.run(&["list"])).trim(), "");
}

#[test]
fn delete_requires_yes() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);

    let refused = sandbox.run(&["delete", "brave"]);
    assert_eq!(code(&refused), 1);
    assert!(stderr(&refused).contains("--yes"), "{}", stderr(&refused));
    assert_eq!(stdout(&sandbox.run(&["list"])).trim(), "brave");
}

#[test]
fn unknown_key_error_is_rendered() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    let path = sandbox.instance_file("brave", "instance.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("[launch]", "netwrok = true\n\n[launch]"),
    )
    .unwrap();

    let output = sandbox.run(&["show", "brave"]);
    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains(path.to_str().unwrap()), "{text}");
    assert!(text.contains("netwrok"), "{text}");
    assert!(text.contains("caused by:"), "{text}");
    assert!(text.contains("hint:"), "{text}");
}

#[test]
fn validate_reports_issues_and_exits_1() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    let path = sandbox.instance_file("brave", "instance.toml");
    let text =
        "schema_version = 1\nwindowing = \"wayland\"\n\n[launch]\nexecutable = \"/bin/sh\"\n";
    std::fs::write(
        &path,
        format!("{text}\n[desktop]\nautostart = true\nshadow_source = true\n"),
    )
    .unwrap();

    let output = sandbox.run(&["validate"]);
    assert_eq!(code(&output), 1);
    let text = stdout(&output);
    assert!(text.contains("desktop.autostart"), "{text}");
    assert!(text.contains("desktop.shadow_source"), "{text}");
    assert!(
        text.contains("hint: set generate = true, or clear autostart"),
        "{text}"
    );
}

#[test]
fn every_error_a_subcommand_reaches_carries_a_hint() {
    type Prepare = Box<dyn Fn(&Sandbox) -> Vec<String>>;
    let cases: Vec<(&str, Prepare)> = vec![
        (
            "missing instance",
            Box::new(|_| vec!["show".into(), "absent".into()]),
        ),
        (
            "unusable name",
            Box::new(|_| {
                vec![
                    "create".into(),
                    "Not A Name".into(),
                    "--executable".into(),
                    "/bin/sh".into(),
                ]
            }),
        ),
        (
            "already exists",
            Box::new(|sandbox| {
                sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
                vec![
                    "create".into(),
                    "brave".into(),
                    "--executable".into(),
                    "/bin/sh".into(),
                ]
            }),
        ),
        (
            "unknown key",
            Box::new(|sandbox| {
                sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
                let path = sandbox.instance_file("brave", "instance.toml");
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::write(
                    &path,
                    text.replace("[launch]", "netwrok = true\n\n[launch]"),
                )
                .unwrap();
                vec!["show".into(), "brave".into()]
            }),
        ),
        (
            "version too new",
            Box::new(|sandbox| {
                sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
                let path = sandbox.instance_file("brave", "instance.toml");
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::write(
                    &path,
                    text.replace("schema_version = 1", "schema_version = 2"),
                )
                .unwrap();
                vec!["show".into(), "brave".into()]
            }),
        ),
        (
            "version missing",
            Box::new(|sandbox| {
                sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
                let path = sandbox.instance_file("brave", "instance.toml");
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::write(&path, text.replace("schema_version = 1\n", "")).unwrap();
                vec!["show".into(), "brave".into()]
            }),
        ),
        (
            "no preset installed",
            Box::new(|_| {
                vec![
                    "create".into(),
                    "pdfarranger".into(),
                    "--preset".into(),
                    "nothing-by-this-name".into(),
                ]
            }),
        ),
        (
            "preset version absent",
            Box::new(|sandbox| {
                sandbox.run(&["preset", "sync"]);
                vec![
                    "create".into(),
                    "pdfarranger".into(),
                    "--preset".into(),
                    "pdfarranger".into(),
                    "--preset-version".into(),
                    "7".into(),
                ]
            }),
        ),
        (
            "preset declares another version",
            Box::new(|sandbox| {
                sandbox.run(&["preset", "sync"]);
                let path = sandbox.preset_file("pdfarranger", 2);
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::write(&path, text.replace("\nversion = 2\n", "\nversion = 3\n")).unwrap();
                vec![
                    "create".into(),
                    "pdfarranger".into(),
                    "--preset".into(),
                    "pdfarranger".into(),
                    "--preset-version".into(),
                    "2".into(),
                ]
            }),
        ),
        (
            "preset table is provenance",
            Box::new(|sandbox| {
                sandbox.run(&["preset", "sync"]);
                let path = sandbox.preset_file("pdfarranger", 2);
                let text = std::fs::read_to_string(&path).unwrap();
                let provenance = text.replace(
                    "display_name = \"PDF Arranger\"",
                    "source_hash = \"sha256:0000000000000000000000000000000000000000000000000000000000000000\"\napplied_at = 1",
                );
                std::fs::write(
                    &path,
                    provenance.replace("summary = \"Rearranges PDF pages. No network, and files arrive through the file picker.\"\n", ""),
                )
                .unwrap();
                vec![
                    "create".into(),
                    "pdfarranger".into(),
                    "--preset".into(),
                    "pdfarranger".into(),
                ]
            }),
        ),
    ];

    for (label, prepare) in cases {
        let sandbox = Sandbox::new();
        let arguments = prepare(&sandbox);
        let borrowed: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let output = sandbox.run(&borrowed);
        assert_eq!(code(&output), 1, "{label}: {}", stderr(&output));
        assert!(
            stderr(&output).contains("hint: "),
            "{label} has no hint: {}",
            stderr(&output)
        );
    }
}

#[test]
fn variants_no_subcommand_reaches_still_carry_a_remedy() {
    let path = PathBuf::from("/home/dev/.local/share/wrappings/instances/brave/instance.toml");
    let with_remedy: Vec<Error> = vec![
        Error::Io(IoError {
            action: IoAction::Read,
            path: path.clone(),
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        }),
        Error::Io(IoError {
            action: IoAction::Create,
            path: path.clone(),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        }),
        Error::Env(EnvError::MissingHome),
        Error::Env(EnvError::NoRuntimeDir),
        Error::Name(NameError::Empty),
        Error::Name(NameError::TooLong { len: 99, max: 71 }),
        Error::Name(NameError::BadStart { ch: '9' }),
        Error::Name(NameError::BadCharacter { ch: ' ', index: 2 }),
        Error::Name(NameError::TrailingDash),
        Error::Name(NameError::DoubledDash),
        Error::Name(NameError::Unusable {
            input: "!!".to_owned(),
        }),
        Error::Schema(wrappings_core::config::parse_instance(&path, "not toml").unwrap_err()),
        Error::Schema(SchemaError::VersionTooNew {
            path: path.clone(),
            found: 2,
            supported: 1,
        }),
        Error::Schema(SchemaError::VersionInvalid {
            path: path.clone(),
            found: 0,
            supported: 1,
        }),
        Error::Schema(SchemaError::VersionMissing {
            path: path.clone(),
            supported: 1,
        }),
        Error::Schema(SchemaError::PresetTableIsProvenance { path: path.clone() }),
        Error::Schema(SchemaError::PresetTableMissing { path: path.clone() }),
        Error::Schema(SchemaError::NonUtf8Path { path: path.clone() }),
        Error::Store(StoreError::AlreadyExists {
            name: "brave".to_owned(),
        }),
        Error::Store(StoreError::NotFound {
            name: "brave".to_owned(),
        }),
        Error::Store(StoreError::Locked { path: path.clone() }),
        Error::Store(StoreError::ConcurrentModification { path: path.clone() }),
        Error::Preset(PresetError::NotFound {
            name: "pdfarranger".to_owned(),
        }),
        Error::Preset(PresetError::VersionNotFound {
            name: "pdfarranger".to_owned(),
            version: 2,
        }),
        Error::Preset(PresetError::NameMismatch {
            path: path.clone(),
            declared: "pdfarranger".to_owned(),
            declared_version: 2,
            expected: "pdfarranger".to_owned(),
            expected_version: 1,
        }),
    ];
    for error in &with_remedy {
        assert!(error.remedy().is_some(), "{error:?} has no remedy");
    }

    let carries_its_own = Error::Schema(SchemaError::Invalid {
        path,
        count: 1,
        issues: vec![ValidationIssue {
            field: "desktop.autostart",
            message: "autostart is set but generate is not".to_owned(),
            remedy: Some("set generate = true, or clear autostart".to_owned()),
        }],
    });
    assert!(carries_its_own.remedy().is_none());
    let Error::Schema(SchemaError::Invalid { issues, .. }) = &carries_its_own else {
        panic!("the variant changed");
    };
    assert!(issues.iter().all(|issue| issue.remedy.is_some()));
}

#[test]
fn newer_state_is_reported_not_fatal() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    std::fs::write(
        sandbox.instance_file("brave", "state.toml"),
        "schema_version = 99\nfrom_the_future = true\n",
    )
    .unwrap();

    for arguments in [vec!["list"], vec!["show", "brave"]] {
        let output = sandbox.run(&arguments);
        assert_eq!(code(&output), 0, "{:?}", arguments);
        let text = stderr(&output);
        assert!(text.contains("warning:"), "{arguments:?}: {text}");
        assert!(text.contains("newer wrappings"), "{arguments:?}: {text}");
    }
}

#[test]
fn edit_rejects_invalid_edit() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    let path = sandbox.instance_file("brave", "instance.toml");
    let before = std::fs::read_to_string(&path).unwrap();

    let editor = write_editor(
        sandbox.root.path(),
        "wrecker",
        "#!/bin/sh\nprintf 'garbage' > \"$1\"\n",
    );
    let output = sandbox.run(&["edit", "brave", "--editor", editor.to_str().unwrap()]);
    assert_eq!(code(&output), 1, "{}", stderr(&output));
    assert!(
        stderr(&output).contains("does not parse"),
        "{}",
        stderr(&output)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    let editor = write_editor(
        sandbox.root.path(),
        "enabler",
        "#!/bin/sh\nprintf 'schema_version = 1\\naudio = true\\nwindowing = \"wayland\"\\n\\n[launch]\\nexecutable = \"/bin/sh\"\\n' > \"$1\"\n",
    );
    let output = sandbox.run(&["edit", "brave", "--editor", editor.to_str().unwrap()]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("audio = true")
    );
}

#[test]
fn preset_sync_is_idempotent() {
    let sandbox = Sandbox::new();
    let first = sandbox.run(&["preset", "sync"]);
    assert_eq!(code(&first), 0, "{}", stderr(&first));
    assert!(
        stdout(&first).contains("wrote pdfarranger v2"),
        "{}",
        stdout(&first)
    );

    let second = sandbox.run(&["preset", "sync"]);
    assert_eq!(code(&second), 0);
    assert!(!stdout(&second).contains("wrote"), "{}", stdout(&second));
    assert!(
        stdout(&second).contains("already present"),
        "{}",
        stdout(&second)
    );

    let listed = sandbox.run(&["preset", "list"]);
    let text = stdout(&listed);
    let rows: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(
        rows.len(),
        wrappings_core::preset::BUILTIN.len(),
        "{rows:?}"
    );
    assert!(rows.contains(&"pdfarranger v2"), "{rows:?}");
    assert!(rows.contains(&"keepassxc v2"), "{rows:?}");

    let created = sandbox.run(&["create", "pdfarranger", "--preset", "pdfarranger"]);
    assert_eq!(code(&created), 0, "{}", stderr(&created));
    let shown = sandbox.run(&["show", "pdfarranger"]);
    assert!(
        stdout(&shown).contains("preset pdfarranger v2"),
        "{}",
        stdout(&shown)
    );
}

const RACERS: usize = 24;
const ROUNDS: usize = 100;

#[test]
fn concurrent_creates_leave_exactly_one_winner() {
    for round in 0..ROUNDS {
        let sandbox = Sandbox::new();
        let executables: Vec<String> = (0..RACERS)
            .map(|racer| format!("/usr/bin/creator-{racer}"))
            .collect();
        let children: Vec<std::process::Child> = executables
            .iter()
            .map(|executable| sandbox.spawn(&["create", "brave", "--executable", executable]))
            .collect();

        let winners: Vec<usize> = children
            .into_iter()
            .enumerate()
            .filter(|(_, child)| child.id() > 0)
            .map(|(racer, child)| (racer, child.wait_with_output().unwrap()))
            .filter(|(_, output)| output.status.success())
            .map(|(racer, _)| racer)
            .collect();
        assert_eq!(winners.len(), 1, "round {round} had winners {winners:?}");

        let config =
            std::fs::read_to_string(sandbox.instance_file("brave", "instance.toml")).unwrap();
        assert!(
            config.contains(&executables[winners[0]]),
            "round {round}: the committed configuration is not the winner's, {config}"
        );
        assert!(
            !sandbox.instance_file("brave", "state.toml").exists(),
            "round {round} left a state file behind"
        );
    }
}

#[test]
fn corrupt_state_does_not_hide_an_instance() {
    let sandbox = Sandbox::new();
    for name in ["aaa", "mmm", "zzz"] {
        sandbox.run(&["create", name, "--executable", "/bin/sh"]);
    }
    let path = sandbox.instance_file("mmm", "state.toml");
    std::fs::write(&path, "garbage!").unwrap();

    let output = sandbox.run(&["list"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let listed = stdout(&output);
    for name in ["aaa", "mmm", "zzz"] {
        assert!(listed.contains(name), "{name} is missing from {listed}");
    }
    assert!(listed.contains("unreadable state"), "{listed}");
    assert!(stderr(&output).contains("warning:"), "{}", stderr(&output));
    assert!(stderr(&output).contains("hint: "), "{}", stderr(&output));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "garbage!");

    let shown = sandbox.run(&["show", "mmm"]);
    assert_eq!(code(&shown), 0, "{}", stderr(&shown));
    assert!(stdout(&shown).contains("executable /bin/sh"));
}

#[test]
fn an_unreadable_instance_does_not_hide_the_others() {
    let sandbox = Sandbox::new();
    for name in ["aaa", "mmm", "zzz"] {
        sandbox.run(&["create", name, "--executable", "/bin/sh"]);
    }
    std::fs::write(
        sandbox.instance_file("mmm", "instance.toml"),
        "windowing = \"wayland\"\n",
    )
    .unwrap();

    for command in ["list", "validate"] {
        let output = sandbox.run(&[command]);
        assert_eq!(code(&output), 1, "{command}: {}", stderr(&output));
        let listed = stdout(&output);
        assert!(listed.contains("aaa"), "{command}: {listed}");
        assert!(listed.contains("zzz"), "{command}: {listed}");
        assert!(listed.contains("mmm"), "{command}: {listed}");
        let reported = stderr(&output);
        assert!(
            reported.contains("cannot read instance mmm"),
            "{command}: {reported}"
        );
        assert!(reported.contains("hint: "), "{command}: {reported}");
    }
}

#[test]
fn the_edit_scratch_file_is_private_and_outside_the_instance() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    let spy = write_editor(
        sandbox.root.path(),
        "spy",
        "#!/bin/sh\nstat -c '%a %n' \"$1\"\n",
    );

    let mut seen = Vec::new();
    for _ in 0..2 {
        let output = sandbox.run(&["edit", "brave", "--editor", spy.to_str().unwrap()]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let reported = stdout(&output);
        let line = reported.lines().next().unwrap_or_default().to_owned();
        let (mode, scratch) = line.split_once(' ').unwrap_or_default();
        assert_eq!(mode, "600", "{reported}");
        assert!(
            !Path::new(scratch).starts_with(sandbox.instance_file("brave", "")),
            "the scratch file is inside the instance directory: {scratch}"
        );
        assert!(!Path::new(scratch).exists(), "{scratch} was left behind");
        seen.push(scratch.to_owned());
    }
    assert_ne!(seen[0], seen[1], "two edits shared one scratch path");

    let leftovers: Vec<String> = std::fs::read_dir(sandbox.instance_file("brave", ""))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("edit"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn an_aborted_edit_is_swept_by_the_next_edit() {
    let sandbox = Sandbox::new();
    sandbox.run(&["create", "brave", "--executable", "/bin/sh"]);
    let sleeper = write_editor(sandbox.root.path(), "sleeper", "#!/bin/sh\nsleep 20\n");
    let quiet = write_editor(sandbox.root.path(), "quiet", "#!/bin/sh\nexit 0\n");
    let runtime = sandbox.path("run").join("wrappings");

    let mut abandoned = sandbox.spawn(&["edit", "brave", "--editor", sleeper.to_str().unwrap()]);
    let mut waited = 0;
    while copies(&runtime).is_empty() && waited < 5000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        waited += 1;
    }
    let stranded = copies(&runtime);
    assert_eq!(stranded.len(), 1, "no scratch file appeared");
    abandoned.kill().unwrap();
    abandoned.wait().unwrap();
    assert_eq!(
        copies(&runtime),
        stranded,
        "the scratch file did not survive"
    );

    let output = sandbox.run(&["edit", "brave", "--editor", quiet.to_str().unwrap()]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(copies(&runtime).is_empty(), "{:?}", copies(&runtime));
}

fn copies(runtime: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(runtime) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("edit.brave"))
        .collect();
    found.sort();
    found
}

fn bubblejail(sandbox: &Sandbox, name: &str, services: &str) -> PathBuf {
    let directory = sandbox.path("data").join("bubblejail/instances").join(name);
    let home = directory.join("home");
    std::fs::create_dir_all(home.join("storage")).unwrap();
    std::fs::write(directory.join("services.toml"), services).unwrap();
    std::fs::write(home.join("prefs.js"), "user_pref(\"a\", 1);\n").unwrap();
    std::fs::write(home.join("storage/data.sqlite"), vec![3u8; 8192]).unwrap();
    directory
}

const SERVICES: &str = "[common]\nexecutable_name = \"/bin/sh\"\n\n[wayland]\n\n[network]\n\n[xdg_desktop_portal]\n\n[seccomp]\n";

#[test]
fn migrate_detect_adopt_and_cleanup() {
    let sandbox = Sandbox::in_the_workspace();
    let source = bubblejail(&sandbox, "obsidian", SERVICES);

    let detected = sandbox.run(&["migrate", "detect"]);
    assert_eq!(code(&detected), 0, "{}", stderr(&detected));
    assert!(
        stdout(&detected).contains("obsidian"),
        "{}",
        stdout(&detected)
    );
    assert!(
        stdout(&detected).contains("1 settings have no equivalent here"),
        "{}",
        stdout(&detected)
    );

    let shares = Command::new("cp")
        .arg("--reflink=always")
        .arg(source.join("services.toml"))
        .arg(sandbox.path("shared"))
        .output()
        .is_ok_and(|output| output.status.success());
    let (arguments, how): (&[&str], _) = if shares {
        (&["migrate", "adopt", "obsidian"], "shared extents")
    } else {
        (
            &["migrate", "adopt", "obsidian", "--copy"],
            "copied where the filesystem could not share them",
        )
    };
    let adopted = sandbox.run(arguments);
    assert_eq!(code(&adopted), 0, "{}", stderr(&adopted));
    let report = stdout(&adopted);
    assert!(report.contains("adopted obsidian from"), "{report}");
    assert!(report.contains("seccomp  ->  not translated"), "{report}");
    assert!(
        report.contains(&format!("{how}, original untouched")),
        "{report}"
    );
    assert!(report.contains("wrappings run obsidian"), "{report}");
    assert!(sandbox.instance_file("obsidian", "instance.toml").is_file());
    assert!(
        sandbox
            .path("data")
            .join("wrappings/instances/obsidian/home/storage/data.sqlite")
            .is_file()
    );
    assert!(source.join("home/storage/data.sqlite").is_file());

    let again = sandbox.run(&["migrate", "adopt", "obsidian"]);
    assert_eq!(code(&again), 1);
    assert!(
        stderr(&again).contains("already exists here"),
        "{}",
        stderr(&again)
    );

    let early = sandbox.run(&["migrate", "cleanup", "obsidian"]);
    assert_eq!(code(&early), 1);
    assert!(
        stderr(&early).contains("has not run successfully since it was adopted"),
        "{}",
        stderr(&early)
    );
    assert!(
        source.is_dir(),
        "the original moved without a working instance"
    );

    sandbox.stub_bwrap();
    std::fs::write(sandbox.path("bin/bwrap"), "#!/bin/sh\nexit 1\n").unwrap();
    sandbox.run(&["run", "obsidian"]);
    let record = std::fs::read_to_string(sandbox.instance_file("obsidian", "last-launch.toml"))
        .expect("the launch wrote no record, so there is nothing to read");
    assert!(record.contains("outcome"), "{record}");
    let stalled = sandbox.run(&["migrate", "cleanup", "obsidian"]);
    assert_eq!(
        code(&stalled),
        1,
        "a launch that never started the sandbox let cleanup through"
    );
    assert!(source.is_dir());

    sandbox.stub_bwrap();
    let ran = sandbox.run(&["run", "obsidian"]);
    assert_eq!(code(&ran), 0, "{}", stderr(&ran));
    let started = std::fs::read_to_string(sandbox.instance_file("obsidian", "state.toml")).unwrap();
    assert!(
        started.contains("last_started"),
        "the launch recorded no start, {started}"
    );

    let cleaned = sandbox.run(&["migrate", "cleanup", "obsidian"]);
    assert_eq!(code(&cleaned), 0, "{}", stderr(&cleaned));
    assert!(
        stdout(&cleaned).contains("removed-by-wrappings"),
        "{}",
        stdout(&cleaned)
    );
    assert!(stdout(&cleaned).contains("rm -rf"), "{}", stdout(&cleaned));
    assert!(!source.exists());
    let moved = sandbox
        .path("data")
        .join("bubblejail/removed-by-wrappings/obsidian");
    assert!(moved.join("home/storage/data.sqlite").is_file());
}

#[test]
fn migrate_adopt_refuses_a_symlinked_home_and_names_the_flag() {
    let sandbox = Sandbox::new();
    let directory = sandbox.path("data").join("bubblejail/instances/waterfox");
    std::fs::create_dir_all(&directory).unwrap();
    let elsewhere = sandbox.path("mnt/waterfox");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(directory.join("services.toml"), SERVICES).unwrap();
    std::os::unix::fs::symlink(&elsewhere, directory.join("home")).unwrap();

    let refused = sandbox.run(&["migrate", "adopt", "waterfox"]);
    assert_eq!(code(&refused), 1);
    let text = stderr(&refused);
    assert!(text.contains("is a symlink to"), "{text}");
    assert!(text.contains("--home"), "{text}");
    assert!(text.contains(&elsewhere.display().to_string()), "{text}");
    assert!(!sandbox.instance_file("waterfox", "instance.toml").exists());
}

#[test]
fn preset_list_with_paths_reports_what_it_cannot_resolve() {
    let sandbox = Sandbox::new();
    assert_eq!(code(&sandbox.run(&["preset", "sync"])), 0);
    let listed = sandbox.run(&["preset", "list", "--paths"]);
    let text = stdout(&listed);
    assert_eq!(text.lines().count(), wrappings_core::preset::BUILTIN.len());
    for builtin in wrappings_core::preset::BUILTIN {
        assert!(
            text.contains(builtin.name),
            "{} missing from {text}",
            builtin.name
        );
    }
    let unresolved = text
        .lines()
        .filter(|line| line.contains("no candidate found"));
    if unresolved.count() > 0 {
        assert_eq!(code(&listed), 1, "an unresolved row exited 0");
    } else {
        assert_eq!(code(&listed), 0);
    }
}

#[test]
fn create_from_a_preset_says_what_the_preset_wanted_to_tell_you() {
    let sandbox = Sandbox::new();
    assert_eq!(code(&sandbox.run(&["preset", "sync"])), 0);
    let created = sandbox.run(&["create", "notes", "--preset", "obsidian"]);
    assert_eq!(code(&created), 0, "{}", stderr(&created));
    let text = stdout(&created);
    assert!(text.contains("created notes"), "{text}");
    assert!(text.contains("Add your vault directory"), "{text}");
    assert!(
        text.contains("worth checking, no vault directory is bound"),
        "{text}"
    );

    let plain = sandbox.run(&["create", "shell", "--executable", "/bin/sh"]);
    assert_eq!(code(&plain), 0, "{}", stderr(&plain));
    assert!(
        stdout(&plain).starts_with("created shell\n"),
        "{}",
        stdout(&plain)
    );
}

#[test]
fn show_reports_what_a_preset_could_not_establish() {
    let sandbox = Sandbox::new();
    assert_eq!(code(&sandbox.run(&["preset", "sync"])), 0);
    assert_eq!(
        code(&sandbox.run(&["create", "mb", "--preset", "mullvad-browser"])),
        0
    );
    let shown = sandbox.run(&["show", "mb"]);
    let text = stdout(&shown);
    assert!(
        text.contains("worth checking, the isolated network mode"),
        "{text}"
    );
}

#[test]
fn detect_reports_an_interrupted_adoption_rather_than_reclaiming_it() {
    let sandbox = Sandbox::new();
    bubblejail(&sandbox, "obsidian", SERVICES);
    let reserved = sandbox
        .path("data")
        .join("wrappings/instances/obsidian.reserved-4242");
    std::fs::create_dir_all(reserved.join("home")).unwrap();
    std::fs::write(reserved.join("home/prefs.js"), "a real profile\n").unwrap();
    std::fs::write(
        reserved.join("adoption-in-progress.toml"),
        "source = \"/somewhere/obsidian/home\"\nstarted_at = 1\npid = 4242\n",
    )
    .unwrap();

    let detected = sandbox.run(&["migrate", "detect"]);
    assert_eq!(code(&detected), 0, "{}", stderr(&detected));
    let text = stdout(&detected);
    assert!(text.contains("interrupted adoption at"), "{text}");
    assert!(text.contains("obsidian.reserved-4242"), "{text}");
    assert!(text.contains("/somewhere/obsidian/home"), "{text}");
    assert!(
        text.contains("wrappings migrate discard obsidian.reserved-4242"),
        "{text}"
    );

    assert_eq!(code(&sandbox.run(&["list"])), 0);
    assert_eq!(
        code(&sandbox.run(&["create", "other", "--executable", "/bin/sh"])),
        0
    );
    assert!(
        reserved.join("home/prefs.js").is_file(),
        "an ordinary command reclaimed a clone of a real profile"
    );

    let discarded = sandbox.run(&["migrate", "discard", "obsidian.reserved-4242"]);
    assert_eq!(code(&discarded), 0, "{}", stderr(&discarded));
    assert!(!reserved.exists());
    let after = sandbox.run(&["migrate", "detect"]);
    assert!(
        !stdout(&after).contains("interrupted adoption"),
        "{}",
        stdout(&after)
    );
    let again = sandbox.run(&["migrate", "discard", "obsidian.reserved-4242"]);
    assert_eq!(code(&again), 1);
    assert!(
        stderr(&again).contains("is not an interrupted adoption"),
        "{}",
        stderr(&again)
    );
}

#[test]
fn create_uses_a_newer_built_in_preset_over_an_installed_older_one() {
    let sandbox = Sandbox::new();
    assert_eq!(code(&sandbox.run(&["preset", "sync"])), 0);
    let newer = sandbox.preset_file("pdfarranger", 2);
    let older = sandbox.preset_file("pdfarranger", 1);
    let text = std::fs::read_to_string(&newer).unwrap();
    std::fs::write(&older, text.replace("\nversion = 2\n", "\nversion = 1\n")).unwrap();
    std::fs::remove_file(&newer).unwrap();
    assert_eq!(
        code(&sandbox.run(&["create", "pdfarranger", "--preset", "pdfarranger"])),
        0
    );
    assert!(stdout(&sandbox.run(&["show", "pdfarranger"])).contains("preset pdfarranger v2"));
}
