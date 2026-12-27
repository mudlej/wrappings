#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use support::bubblejail::{Bubblejail, FULL, LIST_FORM, MINIMAL, UNKNOWN, X11, tree_of};
use support::{RecordingRunner, TestEnv};
use wrappings_core::config::{NetworkMode, Portal, Windowing};
use wrappings_core::error::{Error, MigrateError};
use wrappings_core::migrate::{self, Candidate, Note, Outcome, Reflink, Request};
use wrappings_core::name::InstanceName;
use wrappings_core::value::Timestamp;

fn runner() -> RecordingRunner {
    RecordingRunner::new().locating("cp", "/usr/bin/cp")
}

fn real_runner() -> wrappings_core::exec::HostRunner {
    wrappings_core::exec::HostRunner::new(&wrappings_core::env::Env {
        path: Some(vec![
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
            PathBuf::from("/usr/local/bin"),
        ]),
        ..wrappings_core::env::Env::default()
    })
}

fn candidate(directory: &Path) -> Candidate {
    Candidate {
        name: directory
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        services: directory.join(migrate::SERVICES),
        home: directory.join(migrate::HOME),
        directory: directory.to_path_buf(),
    }
}

fn translated(text: &str) -> wrappings_core::migrate::Translated {
    migrate::translate(text, Path::new("services.toml")).unwrap()
}

fn became(lines: &[wrappings_core::migrate::Line], source: &str) -> String {
    lines
        .iter()
        .find(|line| line.source == source)
        .map(|line| match &line.outcome {
            Outcome::Became(text) => text.clone(),
            Outcome::NotTranslated(reason) => panic!("{source} was not translated, {reason}"),
        })
        .unwrap_or_else(|| panic!("{source} produced no line"))
}

#[test]
fn every_service_in_the_users_script_translates() {
    let out = translated(FULL);
    for (section, wanted) in [
        (
            "common.executable_name",
            "launch.executable = /usr/bin/obsidian",
        ),
        ("wayland", "windowing = wayland"),
        ("network", "network.mode = full"),
        ("pulse_audio", "audio = true"),
        ("pipewire", "audio = true"),
        ("direct_rendering", "gpu = true"),
        ("notify", "org.freedesktop.Notifications"),
        ("systray", "org.kde.StatusNotifierWatcher"),
        (
            "xdg_desktop_portal",
            "file_chooser, file_transfer, open_uri, settings",
        ),
        ("v4l", "camera"),
        ("home_share.home_paths", "~/Documents/vault"),
    ] {
        assert!(
            became(&out.lines, section).contains(wanted),
            "{section} became {}",
            became(&out.lines, section)
        );
    }
    assert!(out.untranslated().is_empty(), "{:?}", out.untranslated());

    let config = out.config;
    assert_eq!(config.windowing, Windowing::Wayland);
    assert!(config.audio);
    assert!(config.gpu);
    assert_eq!(config.network.mode, NetworkMode::Full);
    assert!(config.portals.grants.contains(&Portal::Camera));
    assert!(config.portals.grants.contains(&Portal::FileChooser));
    assert_eq!(
        config
            .filesystem
            .read_write
            .iter()
            .map(|path| path.as_str().to_owned())
            .collect::<Vec<_>>(),
        vec!["~/Documents/vault".to_owned(), "~/Downloads".to_owned()]
    );
    assert!(config.validate_values().is_empty());
}

#[test]
fn an_unknown_section_is_reported() {
    let out = translated(UNKNOWN);
    let missed: Vec<&str> = out
        .untranslated()
        .iter()
        .map(|line| line.source.as_str())
        .collect();
    assert_eq!(missed, vec!["namespaces", "seccomp"], "{missed:?}");
    for line in out.untranslated() {
        assert!(
            format!("{line}").contains("not translated"),
            "{}",
            format!("{line}")
        );
    }
}

#[test]
fn executable_name_as_a_list_becomes_args() {
    let out = translated(LIST_FORM);
    assert_eq!(out.config.launch.executable.as_str(), "/usr/bin/brave");
    assert_eq!(
        out.config.launch.flags,
        vec!["--profile-directory=Default".to_owned()]
    );
    assert!(became(&out.lines, "common.executable_name").contains("--profile-directory=Default"));
    assert_eq!(out.config.network.mode, NetworkMode::Isolated);
    let owned: Vec<String> = out
        .config
        .dbus
        .session
        .own
        .iter()
        .map(|own| own.as_str().to_owned())
        .collect();
    assert!(
        owned.contains(&"org.mpris.MediaPlayer2.brave.*".to_owned()),
        "{owned:?}"
    );
    assert!(
        owned.contains(&"org.mpris.MediaPlayer2.brave".to_owned()),
        "{owned:?}"
    );
    assert!(became(&out.lines, "mpris").contains("derived from the executable name"));
}

#[test]
fn an_x11_sandbox_moves_to_wayland_and_says_so() {
    let out = translated(X11);
    assert_eq!(out.config.windowing, Windowing::Wayland);
    assert!(
        out.untranslated()
            .iter()
            .any(|line| line.to_string().contains("only use wayland"))
    );
}

#[test]
fn v4l_becomes_a_camera_grant() {
    let out = translated(FULL);
    assert!(out.config.portals.grants.contains(&Portal::Camera));
    assert!(
        out.config
            .filesystem
            .read_write
            .iter()
            .all(|path| { !path.as_str().contains("/dev/video") })
    );
    assert!(became(&out.lines, "v4l").contains("rather than a device bind"));
}

#[test]
fn detect_finds_the_instances_and_skips_what_is_not_one() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    jail.instance("obsidian", FULL);
    jail.instance("keepassxc", UNKNOWN);
    std::fs::create_dir_all(root.join("not-an-instance")).unwrap();
    let found = migrate::detect(&root).unwrap();
    assert_eq!(
        found
            .iter()
            .map(|one| one.name.as_str())
            .collect::<Vec<_>>(),
        vec!["keepassxc", "obsidian"]
    );
    assert!(found[1].services.is_file());
    assert!(
        migrate::detect(&root.join("nothing-here"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_symlinked_home_is_refused_and_the_refusal_offers_the_resolved_path() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let elsewhere = env.root().join("mnt/profiles/obsidian");
    let directory = jail.with_symlinked_home("obsidian", FULL, &elsewhere);

    let store = env.store();
    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::SymlinkedHome { target, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(target, &elsewhere);
    let remedy = error.remedy().unwrap();
    assert!(remedy.contains("--home"), "{remedy}");
    assert!(
        remedy.contains(&elsewhere.display().to_string()),
        "{remedy}"
    );
    assert!(
        !store
            .exists(&InstanceName::parse("obsidian").unwrap())
            .unwrap()
    );
    assert!(
        recorded.calls().is_empty(),
        "something ran before the refusal"
    );
}

#[test]
fn a_link_into_the_bubblejail_root_is_refused() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.with_absolute_link_inside("obsidian", FULL);
    let store = env.store();
    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::LinkIntoRoot { link, target }) = &error else {
        panic!("{error:?}");
    };
    assert!(link.ends_with("shared"), "{link:?}");
    assert!(target.starts_with(&root), "{target:?}");
    assert!(
        !store
            .exists(&InstanceName::parse("obsidian").unwrap())
            .unwrap()
    );
    assert!(recorded.calls().is_empty());
}

#[test]
fn a_relative_link_into_the_tree_is_reported_not_refused() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.with_relative_link_inside("obsidian", FULL);
    let clone = env.root().join("clone/home");
    let notes = migrate::inspect(&directory.join(migrate::HOME), &clone, &root).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let Note::Dangling { link, .. } = &notes[0] else {
        panic!("{notes:?}");
    };
    assert!(link.ends_with("shared"), "{link:?}");
    assert!(format!("{}", notes[0]).contains("does not exist from the clone"));
}

#[test]
fn a_link_outside_the_tree_is_reported_and_an_internal_one_is_not() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let outside = env.root().join("elsewhere/shared");
    let directory = jail.with_link_outside("obsidian", FULL, &outside);
    let clone = env.root().join("clone/home");
    let notes = migrate::inspect(&directory.join(migrate::HOME), &clone, &root).unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(matches!(notes[0], Note::Outside { .. }), "{notes:?}");

    let internal = jail.with_internal_link("keepassxc", MINIMAL);
    let quiet = migrate::inspect(&internal.join(migrate::HOME), &clone, &root).unwrap();
    assert!(quiet.is_empty(), "{quiet:?}");
}

#[test]
fn a_mount_point_home_is_refused_before_cloning() {
    use std::os::unix::fs::MetadataExt;
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    Bubblejail::at(&root);
    let clone = env.root().join("clone/home");

    let boundary = ["/tmp", "/dev/shm", "/run"]
        .iter()
        .map(PathBuf::from)
        .find(|path| {
            let (Ok(here), Some(Ok(above))) = (
                std::fs::metadata(path),
                path.parent().map(std::fs::metadata),
            ) else {
                return false;
            };
            here.dev() != above.dev()
        })
        .expect("this machine has no mount point to drive the check with");

    let error = migrate::inspect(&boundary, &clone, &root).unwrap_err();
    let Error::Migrate(MigrateError::MountPoint { path }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(path, &boundary);
    assert!(error.remedy().unwrap().contains("another filesystem"));

    let ordinary = env.root().join("bubblejail/instances/plain/home");
    std::fs::create_dir_all(&ordinary).unwrap();
    assert!(
        migrate::inspect(&ordinary, &clone, &root).is_ok(),
        "an ordinary directory was taken for a mount point"
    );
}

#[test]
fn a_running_source_is_refused() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);
    let held = std::fs::File::open(directory.join(migrate::HOME).join("prefs.js")).unwrap();

    let store = env.store();
    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::Running { pid, path, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*pid, std::process::id());
    assert!(path.starts_with(&directory), "{path:?}");
    assert!(error.remedy().unwrap().contains("close the application"));
    assert!(recorded.calls().is_empty());
    drop(held);
}

fn in_the_workspace() -> tempfile::TempDir {
    let holding = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(|root| root.join("target/migrate-tests"))
        .expect("the workspace root");
    std::fs::create_dir_all(&holding).unwrap();
    tempfile::TempDir::new_in(&holding).unwrap()
}

struct Cloned {
    _holding: tempfile::TempDir,
    env: TestEnv,
    root: PathBuf,
    directory: PathBuf,
}

fn adopted(services: &str) -> (Cloned, wrappings_core::migrate::Adopted) {
    let holding = in_the_workspace();
    let env = TestEnv::in_directory(holding.path());
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", services);
    let store = env.store();
    let host = real_runner();
    let request = Request {
        runner: &host,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Auto,
        now: Timestamp::from_secs(10),
    };
    let adopted = migrate::adopt(&request).unwrap();
    (
        Cloned {
            _holding: holding,
            env,
            root,
            directory,
        },
        adopted,
    )
}

#[test]
fn the_original_is_untouched() {
    let holding = in_the_workspace();
    let env = TestEnv::in_directory(holding.path());
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);

    let before = tree_of(&directory);
    assert!(before.len() >= 4, "{before:?}");
    let store = env.store();
    let host = real_runner();
    let request = Request {
        runner: &host,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Auto,
        now: Timestamp::from_secs(10),
    };
    let adopted = migrate::adopt(&request).unwrap();
    let after = tree_of(&directory);

    assert_eq!(before, after, "the source changed under the adoption");
    for (path, inode, _, _, _) in &before {
        let cloned = adopted
            .home
            .join(path.strip_prefix(migrate::HOME).unwrap_or(path));
        if !cloned.is_file() {
            continue;
        }
        let held = std::fs::metadata(&cloned).unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_ne!(
            held.ino(),
            *inode,
            "{cloned:?} is the same inode as its source"
        );
    }
    let source_blob = directory.join("home/storage/default/data.sqlite");
    let clone_blob = adopted.home.join("storage/default/data.sqlite");
    assert_eq!(
        std::fs::read(&source_blob).unwrap(),
        std::fs::read(&clone_blob).unwrap(),
        "the clone is not byte identical"
    );
    assert!(adopted.bytes > 4096, "{} bytes cloned", adopted.bytes);
    assert!(
        store
            .exists(&InstanceName::parse("obsidian").unwrap())
            .unwrap()
    );
}

#[test]
fn the_clone_command_is_read_only() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);
    let store = env.store();
    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    migrate::adopt(&request).unwrap();

    let calls = recorded.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let words: Vec<String> = std::iter::once(calls[0].name.clone())
        .chain(calls[0].args.iter().cloned())
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    assert_eq!(words[0], "/usr/bin/cp");
    assert!(words.contains(&"--reflink=always".to_owned()), "{words:?}");
    let source = directory.join(migrate::HOME).display().to_string();
    let at = words
        .iter()
        .position(|word| *word == source)
        .unwrap_or_else(|| panic!("the source is not an argument, {words:?}"));
    assert_eq!(words[at - 1], "--", "{words:?}");
    assert_eq!(
        words.iter().filter(|word| **word == source).count(),
        1,
        "the source is named more than once, {words:?}"
    );
    assert!(at + 1 < words.len(), "the source is the last argument");
    for word in &words {
        for destructive in [
            "--remove-destination",
            "-f",
            "--force",
            "mv",
            "rm",
            "--link",
            "-l",
        ] {
            assert_ne!(word, destructive, "{words:?}");
        }
    }
}

#[test]
fn adoption_commits_a_working_instance_and_reports_what_it_did() {
    let (state, adopted) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();
    let loaded = store.load(&name).unwrap();
    assert_eq!(
        loaded.config.launch.executable.as_str(),
        "/usr/bin/obsidian"
    );
    assert!(loaded.config.audio);
    assert_eq!(loaded.config.network.mode, NetworkMode::Full);

    let recorded = store.state(&name).unwrap().state;
    let record = recorded.adopted_from.unwrap();
    assert_eq!(record.source, state.directory);
    assert_eq!(
        record.source_kind,
        wrappings_core::state::AdoptionKind::Bubblejail
    );
    assert_eq!(record.adopted_at, Timestamp::from_secs(10));

    assert!(adopted.lines.iter().any(|line| line.source == "v4l"));
    assert!(
        !state
            .env
            .paths()
            .instances_dir()
            .join(format!(
                "obsidian{}{}",
                migrate::RESERVED,
                std::process::id()
            ))
            .exists(),
        "the reserved directory survived the commit"
    );
    assert!(
        migrate::interrupted(&state.env.paths()).unwrap().is_empty(),
        "the committed instance is reported as interrupted"
    );
    assert!(state.root.join("obsidian/services.toml").is_file());
}

#[test]
fn a_failed_copy_is_fatal_and_commits_nothing() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);
    let store = env.store();
    let recorded = runner().returning(wrappings_core::exec::Outcome {
        status: Some(1),
        stdout: Vec::new(),
        stderr: b"cp: cannot open 'home/private' for reading: Permission denied\n".to_vec(),
    });
    let name = InstanceName::parse("obsidian").unwrap();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: name.clone(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::CopyFailed {
        status,
        detail,
        reserved,
        ..
    }) = &error
    else {
        panic!("{error:?}");
    };
    assert_eq!(*status, Some(1));
    assert!(detail.contains("Permission denied"), "{detail}");
    assert!(
        !store.exists(&name).unwrap(),
        "a holed profile was committed"
    );
    assert!(!env.paths().instance_dir(&name).exists());
    assert!(
        reserved.exists(),
        "the copied bytes were thrown away silently"
    );

    let listed = migrate::interrupted(&env.paths()).unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].path, *reserved);
    assert_eq!(
        listed[0].source.as_deref(),
        Some(directory.join(migrate::HOME).display().to_string().as_str())
    );
    assert_eq!(store.reap().unwrap(), 0);
    assert!(reserved.exists(), "reap removed an interrupted adoption");
}

#[test]
fn a_second_adoption_of_the_same_name_is_refused() {
    let (state, _) = adopted(FULL);
    let store = state.env.store();
    let host = real_runner();
    let request = Request {
        runner: &host,
        store: &store,
        root: state.root.clone(),
        candidate: candidate(&state.directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(20),
    };
    let error = migrate::adopt(&request).unwrap_err();
    assert!(
        matches!(error, Error::Migrate(MigrateError::AlreadyHere { .. })),
        "{error:?}"
    );
    assert!(error.remedy().unwrap().contains("delete obsidian first"));
}

fn ran_once(env: &TestEnv, name: &InstanceName, at: u64) {
    let after = env
        .store()
        .update_state(name, |state| {
            state.last_started = Some(Timestamp::from_secs(at))
        })
        .unwrap();
    assert_eq!(after.fault, None, "the state could not be updated");
    assert_eq!(after.state.last_started, Some(Timestamp::from_secs(at)));
}

#[test]
fn cleanup_renames_and_does_not_delete() {
    use std::os::unix::fs::MetadataExt;
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();
    ran_once(&state.env, &name, 20);

    let before = std::fs::metadata(&state.directory).unwrap().ino();
    let moved = migrate::cleanup(&store, &state.root, &name).unwrap();

    assert_eq!(moved.from, state.directory);
    assert!(
        !state.directory.exists(),
        "the original is still where bubblejail looks"
    );
    assert!(moved.to.is_dir(), "the original is gone rather than moved");
    assert_eq!(std::fs::metadata(&moved.to).unwrap().ino(), before);
    assert!(moved.to.join("services.toml").is_file());
    assert!(moved.to.join("home/prefs.js").is_file());
    assert_eq!(
        moved.to.parent().unwrap().file_name().unwrap(),
        migrate::REMOVED
    );
    let recorded = store.state(&name).unwrap().state.adopted_from.unwrap();
    assert_eq!(recorded.source, moved.to);
}

#[test]
fn cleanup_refuses_what_it_did_not_adopt() {
    let holding = in_the_workspace();
    let env = TestEnv::in_directory(holding.path());
    let root = env.root().join("bubblejail/instances");
    Bubblejail::at(&root);
    let name = InstanceName::parse("byhand").unwrap();
    env.store().create(&name, &TestEnv::config()).unwrap();
    let error = migrate::cleanup(&env.store(), &root, &name).unwrap_err();
    assert!(
        matches!(error, Error::Migrate(MigrateError::NotAdopted { .. })),
        "{error:?}"
    );
}

#[test]
fn cleanup_refuses_a_source_outside_the_bubblejail_root() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();
    ran_once(&state.env, &name, 20);
    let elsewhere = state.env.root().join("somewhere/else");
    std::fs::create_dir_all(&elsewhere).unwrap();
    store
        .update_state(&name, |held| {
            if let Some(record) = &mut held.adopted_from {
                record.source = elsewhere.clone();
            }
        })
        .unwrap();
    let error = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    let Error::Migrate(MigrateError::SourceOutside { path, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(path, &elsewhere);
    assert!(elsewhere.is_dir(), "the refusal moved it anyway");
}

#[test]
fn cleanup_refuses_when_the_clone_is_missing() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();
    ran_once(&state.env, &name, 20);
    std::fs::remove_dir_all(state.env.paths().instance_home(&name)).unwrap();
    let error = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    assert!(
        matches!(error, Error::Migrate(MigrateError::NoClone { .. })),
        "{error:?}"
    );
    assert!(
        state.directory.is_dir(),
        "the original was moved with no clone to fall back on"
    );
}

#[test]
fn cleanup_refuses_until_the_instance_has_run() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();

    let error = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    assert!(
        matches!(error, Error::Migrate(MigrateError::NeverRan { .. })),
        "{error:?}"
    );

    for outcome in [
        wrappings_core::state::LaunchOutcome::Refused,
        wrappings_core::state::LaunchOutcome::Degraded,
        wrappings_core::state::LaunchOutcome::HandedToScope,
    ] {
        let record =
            wrappings_core::state::LaunchRecord::new(outcome, Timestamp::from_secs(20), Vec::new());
        std::fs::write(
            state.env.paths().instance_launch_record(&name),
            wrappings_core::state::render_record(&record).unwrap(),
        )
        .unwrap();
        let refused = migrate::cleanup(&store, &state.root, &name).unwrap_err();
        assert!(
            matches!(refused, Error::Migrate(MigrateError::NeverRan { .. })),
            "a {outcome:?} record on its own counted as a working instance, {refused:?}"
        );
    }

    ran_once(&state.env, &name, 5);
    let stale = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    assert!(
        matches!(stale, Error::Migrate(MigrateError::NeverRan { .. })),
        "a start from before the adoption counted, {stale:?}"
    );

    ran_once(&state.env, &name, 20);
    let held = store.state(&name).unwrap().state;
    assert_eq!(
        (
            held.last_started,
            held.adopted_from.clone().map(|r| r.adopted_at)
        ),
        (
            Some(Timestamp::from_secs(20)),
            Some(Timestamp::from_secs(10))
        ),
        "state {held:?}"
    );
    assert!(migrate::cleanup(&store, &state.root, &name).is_ok());
}

#[test]
fn cleanup_stops_on_a_name_collision() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();
    ran_once(&state.env, &name, 20);
    let occupied = migrate::removed_dir(&state.root).join("obsidian");
    std::fs::create_dir_all(&occupied).unwrap();
    std::fs::write(occupied.join("older.txt"), "an earlier profile").unwrap();

    let error = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    let Error::Migrate(MigrateError::Collision { path }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(path, &occupied);
    assert!(
        state.directory.is_dir(),
        "the source moved into a collision"
    );
    assert_eq!(
        std::fs::read_to_string(occupied.join("older.txt")).unwrap(),
        "an earlier profile"
    );
}

#[test]
fn cleanup_requires_a_launch_that_started_the_sandbox() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();

    let failed = wrappings_core::state::LaunchRecord::new(
        wrappings_core::state::LaunchOutcome::Degraded,
        Timestamp::from_secs(20),
        vec!["bwrap: Can't mount proc on /newroot/proc".to_owned()],
    );
    std::fs::write(
        state.env.paths().instance_launch_record(&name),
        wrappings_core::state::render_record(&failed).unwrap(),
    )
    .unwrap();

    let error = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    assert!(
        matches!(error, Error::Migrate(MigrateError::NeverRan { .. })),
        "a launch that never started the sandbox counted as working, {error:?}"
    );
    assert!(
        state.directory.is_dir(),
        "the original moved on a failed launch"
    );

    store
        .update_state(&name, |held| {
            held.last_started = Some(Timestamp::from_secs(20))
        })
        .unwrap();
    assert!(
        migrate::cleanup(&store, &state.root, &name).is_ok(),
        "a launch that did start the sandbox was refused"
    );
}

#[test]
fn a_start_recorded_before_the_adoption_does_not_count() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let store = state.env.store();
    store
        .update_state(&name, |held| {
            held.last_started = Some(Timestamp::from_secs(5))
        })
        .unwrap();
    let error = migrate::cleanup(&store, &state.root, &name).unwrap_err();
    assert!(
        matches!(error, Error::Migrate(MigrateError::NeverRan { .. })),
        "a start from before the adoption counted, {error:?}"
    );
}

#[test]
fn a_failed_commit_leaves_a_clone_that_reports_itself() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);
    let store = env.store();
    let name = InstanceName::parse("obsidian").unwrap();

    let occupied = env.paths().instances_dir().join("obsidian");
    std::fs::create_dir_all(&occupied).unwrap();
    std::fs::write(occupied.join("something.txt"), "not an instance").unwrap();

    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: name.clone(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::CommitFailed { reserved, .. }) = &error else {
        panic!("{error:?}");
    };
    assert!(reserved.is_dir(), "the clone was thrown away");
    assert!(!store.exists(&name).unwrap());
    assert_eq!(
        std::fs::read_to_string(occupied.join("something.txt")).unwrap(),
        "not an instance",
        "the commit wrote over what was there"
    );

    let listed = migrate::interrupted(&env.paths()).unwrap();
    assert_eq!(
        listed.len(),
        1,
        "an unreported clone of a profile, {listed:?}"
    );
    assert_eq!(listed[0].path, *reserved);
    assert!(listed[0].bytes > 0, "{listed:?}");
    assert!(
        error.remedy().unwrap().contains("migrate discard"),
        "{error:?}"
    );
}

#[test]
fn a_committed_instance_is_not_an_interrupted_adoption() {
    let (state, _) = adopted(FULL);
    let name = InstanceName::parse("obsidian").unwrap();
    let paths = state.env.paths();
    std::fs::write(
        paths.instance_dir(&name).join(migrate::MARKER),
        "source = \"/x\"\nstarted_at = 1\npid = 1\n",
    )
    .unwrap();
    assert!(
        migrate::interrupted(&paths).unwrap().is_empty(),
        "a committed instance was reported as an interrupted adoption"
    );
}

#[test]
fn discarding_removes_only_a_reserved_clone_that_says_what_it_is() {
    let env = TestEnv::new();
    let paths = env.paths();
    let name = InstanceName::parse("obsidian").unwrap();
    env.store().create(&name, &TestEnv::config()).unwrap();

    let reserved = paths
        .instances_dir()
        .join(format!("obsidian{}4242", migrate::RESERVED));
    std::fs::create_dir_all(reserved.join("home")).unwrap();
    std::fs::write(reserved.join("home/prefs.js"), "a profile\n").unwrap();

    let bare = migrate::discard(&paths, "obsidian.reserved-4242").unwrap_err();
    assert!(
        matches!(bare, Error::Migrate(MigrateError::NotReserved { .. })),
        "a directory with no marker was removed, {bare:?}"
    );
    assert!(reserved.join("home/prefs.js").is_file());

    std::fs::write(
        reserved.join(migrate::MARKER),
        "source = \"/x\"\nstarted_at = 1\npid = 4242\n",
    )
    .unwrap();
    let committed = migrate::discard(&paths, "obsidian").unwrap_err();
    assert!(
        matches!(committed, Error::Migrate(MigrateError::NotReserved { .. })),
        "a committed instance was discardable, {committed:?}"
    );
    assert!(env.store().exists(&name).unwrap());

    let gone = migrate::discard(&paths, "obsidian.reserved-4242").unwrap();
    assert_eq!(gone, reserved);
    assert!(!reserved.exists());
    assert!(
        env.store().exists(&name).unwrap(),
        "discarding took the instance with it"
    );
}

#[test]
fn a_running_source_is_refused_through_the_home_the_tool_offers() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let elsewhere = env.root().join("mnt/profiles/obsidian");
    let directory = jail.with_symlinked_home("obsidian", FULL, &elsewhere);
    let held = std::fs::File::open(elsewhere.join("prefs.js")).unwrap();

    let store = env.store();
    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: Some(elsewhere.clone()),
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::Running { pid, path, .. }) = &error else {
        panic!("adopting a live profile through --home was not refused, {error:?}");
    };
    assert_eq!(*pid, std::process::id());
    assert!(path.starts_with(&elsewhere), "{path:?}");
    assert!(
        !store
            .exists(&InstanceName::parse("obsidian").unwrap())
            .unwrap()
    );
    assert!(recorded.calls().is_empty(), "a live profile was cloned");
    drop(held);
}

#[test]
fn an_unreadable_directory_is_refused_before_anything_is_cloned() {
    use std::os::unix::fs::PermissionsExt;
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);
    let closed = directory.join(migrate::HOME).join("private");
    std::fs::create_dir_all(&closed).unwrap();
    std::fs::write(closed.join("cookies.sqlite"), vec![1u8; 64]).unwrap();
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(
        std::fs::read_dir(&closed).is_err(),
        "this user can read the directory anyway, so the check is not being driven"
    );

    let store = env.store();
    let recorded = runner();
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let Error::Migrate(MigrateError::SourceUnreadable { path, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(path, &closed);
    assert!(recorded.calls().is_empty(), "a partial profile was cloned");
    assert!(
        !store
            .exists(&InstanceName::parse("obsidian").unwrap())
            .unwrap()
    );
    let remedy = error.remedy().unwrap();
    assert!(remedy.contains("nothing was cloned"), "{remedy}");
    assert!(remedy.contains("a profile with a hole in it"), "{remedy}");
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_filesystem_without_reflink_is_told_about_copy() {
    let env = TestEnv::new();
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("obsidian", FULL);
    let store = env.store();
    let recorded = runner().returning(wrappings_core::exec::Outcome {
        status: Some(1),
        stdout: Vec::new(),
        stderr: b"cp: failed to clone 'home' from 'source': Operation not supported\n".to_vec(),
    });
    let request = Request {
        runner: &recorded,
        store: &store,
        root: root.clone(),
        candidate: candidate(&directory),
        name: InstanceName::parse("obsidian").unwrap(),
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    };
    let error = migrate::adopt(&request).unwrap_err();
    let remedy = error.remedy().unwrap();
    assert!(remedy.contains("--copy"), "{remedy}");
    assert!(remedy.contains("share extents"), "{remedy}");
    assert!(!remedy.contains("cannot be read"), "{remedy}");
    assert!(remedy.contains("migrate discard"), "{remedy}");
}

#[test]
fn files_kept_out_of_copy_on_write_are_shared_and_stay_that_way() {
    let holding = in_the_workspace();
    let env = TestEnv::in_directory(holding.path());
    let root = env.root().join("bubblejail/instances");
    let jail = Bubblejail::at(&root);
    let directory = jail.instance("studio", FULL);
    let home = directory.join(migrate::HOME);
    let phone = home.join("avd/phone");
    std::fs::create_dir_all(&phone).unwrap();
    let marked = |path: &Path| {
        std::process::Command::new("lsattr")
            .arg("-d")
            .arg(path)
            .output()
            .is_ok_and(|out| {
                String::from_utf8_lossy(&out.stdout)
                    .split_whitespace()
                    .next()
                    .is_some_and(|flags| flags.contains('C'))
            })
    };
    let disk = phone.join("userdata.img");
    std::fs::write(&disk, "").unwrap();
    let set = std::process::Command::new("chattr")
        .arg("+C")
        .arg(&disk)
        .status()
        .is_ok_and(|status| status.success());
    if !set || !marked(&disk) {
        println!("this filesystem has no copy on write setting, this test is skipped");
        return;
    }
    std::fs::write(&disk, vec![7_u8; 1 << 20]).unwrap();
    std::fs::set_permissions(&disk, std::fs::Permissions::from_mode(0o440)).unwrap();
    std::fs::write(phone.join("plain.txt"), "plain").unwrap();
    std::fs::set_permissions(&phone, std::fs::Permissions::from_mode(0o750)).unwrap();
    let chosen = std::process::Command::new("chattr")
        .arg("+C")
        .arg(&phone)
        .status();
    assert!(chosen.is_ok_and(|status| status.success()));

    let store = env.store();
    let name = InstanceName::parse("studio").unwrap();
    let adopted = migrate::adopt(&Request {
        runner: &real_runner(),
        store: &store,
        root,
        candidate: candidate(&directory),
        name,
        home: None,
        reflink: Reflink::Always,
        now: Timestamp::from_secs(10),
    })
    .unwrap();

    let copied = adopted.home.join("avd/phone/userdata.img");
    assert_eq!(std::fs::read(&copied).unwrap(), vec![7_u8; 1 << 20]);
    assert!(marked(&copied));
    assert!(marked(copied.parent().unwrap()));
    assert!(!marked(&adopted.home.join("avd/phone/plain.txt")));
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&copied), 0o440);
    assert_eq!(mode(copied.parent().unwrap()), 0o750);
    let changed = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
    assert_eq!(changed(&copied), changed(&disk));
    assert_eq!(changed(copied.parent().unwrap()), changed(&phone));
}
