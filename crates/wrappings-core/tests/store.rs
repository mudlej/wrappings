#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use support::TestEnv;
use wrappings_core::error::{Error, SchemaError, StoreError};
use wrappings_core::lock::{LOCK_BUDGET, Lock};
use wrappings_core::name::{INSTANCE_NAME_MAX, InstanceName};
use wrappings_core::state::{DegradedItem, DegradedKind, STATE_SCHEMA_VERSION};
use wrappings_core::store::{StateFault, Store};
use wrappings_core::value::Timestamp;

fn name(text: &str) -> InstanceName {
    InstanceName::parse(text).unwrap()
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn degrade(detail: &str) -> impl FnOnce(&mut wrappings_core::state::InstanceState) {
    let detail = detail.to_owned();
    move |state: &mut wrappings_core::state::InstanceState| {
        state.degraded.push(DegradedItem {
            at: Timestamp::from_secs(1),
            kind: DegradedKind::MissingPath,
            detail,
        });
    }
}

#[test]
fn create_read_modify_delete() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");

    assert!(!store.exists(&brave).unwrap());
    let created = store.create(&brave, &TestEnv::config()).unwrap();
    assert_eq!(created.name, brave);
    assert!(store.exists(&brave).unwrap());
    assert_eq!(store.list().unwrap(), vec![brave.clone()]);

    let mut loaded = store.load(&brave).unwrap();
    assert!(!loaded.config.audio);
    loaded.config.audio = true;
    store.save(&mut loaded).unwrap();

    let reloaded = store.load(&brave).unwrap();
    assert!(reloaded.config.audio);
    assert_eq!(reloaded.config, loaded.config);

    store.delete(&brave).unwrap();
    assert!(store.list().unwrap().is_empty());
    assert!(!store.exists(&brave).unwrap());
    assert!(!store.paths().instance_dir(&brave).exists());
}

#[test]
fn maximum_length_name_survives_the_lifecycle() {
    let env = TestEnv::new();
    let store = env.store();
    let longest = name(&"a".repeat(INSTANCE_NAME_MAX));
    let paths = env.paths();

    let mut loaded = store.create(&longest, &TestEnv::config()).unwrap();
    loaded.config.gpu = true;
    store.save(&mut loaded).unwrap();

    let derived: Vec<String> = vec![
        paths.instance_dir(&longest),
        paths.instance_config(&longest),
        paths.instance_state(&longest),
        paths.instance_config_lock(&longest),
        paths.instance_state_lock(&longest),
        paths.instance_home(&longest),
        paths.instance_runtime_dir(&longest).unwrap(),
        paths.document_dir(&longest.identity()).unwrap(),
    ]
    .into_iter()
    .filter_map(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
    })
    .chain([
        format!("{}.desktop", longest.identity()),
        format!("wrappings-{longest}.scope"),
        longest.identity().as_str().to_owned(),
    ])
    .collect();
    for component in &derived {
        assert!(component.len() <= 255, "{component} is {}", component.len());
    }

    let socket = format!("/run/user/1000/wrappings/{longest}/agent.sock");
    assert!(socket.len() <= 107, "{} bytes", socket.len());

    store.delete(&longest).unwrap();
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn create_twice_is_rejected() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    let mut first = TestEnv::config();
    first.audio = true;
    store.create(&brave, &first).unwrap();

    let mut second = TestEnv::config();
    second.gpu = true;
    let outcome = store.create(&brave, &second);
    assert!(
        matches!(outcome, Err(Error::Store(StoreError::AlreadyExists { .. }))),
        "{outcome:?}"
    );
    let loaded = store.load(&brave).unwrap();
    assert!(loaded.config.audio);
    assert!(!loaded.config.gpu);
}

#[test]
fn two_concurrent_creates_one_wins() {
    let env = TestEnv::new();
    let paths = env.paths();
    let brave = name("brave");

    let mut winners = 0;
    let mut losers = 0;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|index| {
                let paths = paths.clone();
                let brave = brave.clone();
                scope.spawn(move || {
                    let store = Store::new(paths);
                    let mut config = TestEnv::config();
                    config.audio = index == 0;
                    store.create(&brave, &config).map(|loaded| loaded.config)
                })
            })
            .collect();
        for handle in handles {
            match handle.join().unwrap() {
                Ok(_) => winners += 1,
                Err(Error::Store(StoreError::AlreadyExists { .. } | StoreError::Locked { .. })) => {
                    losers += 1;
                }
                Err(other) => panic!("unexpected {other:?}"),
            }
        }
    });
    assert_eq!(winners, 1);
    assert_eq!(losers, 1);

    let store = Store::new(paths);
    store.load(&brave).unwrap();
    store.state(&brave).unwrap();
}

#[test]
fn create_holds_the_config_lock() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");

    std::fs::create_dir_all(paths.instance_dir(&brave)).unwrap();
    let held = Lock::acquire(&paths.instance_config_lock(&brave), LOCK_BUDGET).unwrap();

    let outcome = store.create(&brave, &TestEnv::config());
    assert!(
        matches!(outcome, Err(Error::Store(StoreError::Locked { .. }))),
        "{outcome:?}"
    );
    assert!(!paths.instance_config(&brave).exists());
    drop(held);
}

#[test]
fn create_takes_over_a_crashed_reservation() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");

    std::fs::create_dir_all(paths.instance_dir(&brave)).unwrap();
    assert!(store.list().unwrap().is_empty());

    store.create(&brave, &TestEnv::config()).unwrap();
    assert_eq!(store.list().unwrap(), vec![brave]);
}

#[test]
fn create_validates_before_writing() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    let mut config = TestEnv::config();
    config.desktop.autostart = true;

    let outcome = store.create(&brave, &config);
    assert!(
        matches!(
            outcome,
            Err(Error::Schema(SchemaError::Invalid { count: 1, .. }))
        ),
        "{outcome:?}"
    );
    assert!(!env.paths().instance_dir(&brave).exists());
}

#[test]
fn list_ignores_directories_without_a_config() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    store.create(&name("brave"), &TestEnv::config()).unwrap();
    std::fs::create_dir_all(paths.instance_dir(&name("reserved"))).unwrap();
    std::fs::create_dir_all(paths.instances_dir().join("Not A Name")).unwrap();

    assert_eq!(store.list().unwrap(), vec![name("brave")]);
}

#[test]
fn load_missing_is_rejected() {
    let env = TestEnv::new();
    let outcome = env.store().load(&name("absent"));
    match outcome {
        Err(Error::Store(StoreError::NotFound { name })) => assert_eq!(name, "absent"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn create_makes_home_directory() {
    let env = TestEnv::new();
    let brave = name("brave");
    env.store().create(&brave, &TestEnv::config()).unwrap();
    assert!(env.paths().instance_home(&brave).is_dir());
}

#[test]
fn modes_are_private() {
    let env = TestEnv::new();
    let paths = env.paths();
    let brave = name("brave");
    let store = env.store();
    store.create(&brave, &TestEnv::config()).unwrap();
    store
        .update_state(&brave, degrade("writes the state file"))
        .unwrap();

    assert_eq!(mode_of(paths.instances_dir()), 0o700);
    assert_eq!(mode_of(&paths.instance_dir(&brave)), 0o700);
    assert_eq!(mode_of(&paths.instance_home(&brave)), 0o700);
    assert_eq!(mode_of(&paths.instance_config(&brave)), 0o600);
    assert_eq!(mode_of(&paths.instance_state(&brave)), 0o600);
    assert_eq!(mode_of(&paths.instance_config_lock(&brave)), 0o600);
}

#[test]
fn optimistic_save_conflict_detected() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    let mut first = store.load(&brave).unwrap();
    let mut second = store.load(&brave).unwrap();
    first.config.audio = true;
    second.config.gpu = true;

    store.save(&mut first).unwrap();
    let outcome = store.save(&mut second);
    assert!(
        matches!(
            outcome,
            Err(Error::Store(StoreError::ConcurrentModification { .. }))
        ),
        "{outcome:?}"
    );

    let reloaded = store.load(&brave).unwrap();
    assert!(reloaded.config.audio);
    assert!(!reloaded.config.gpu);
}

#[test]
fn state_update_merges_degraded_items() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    store.update_state(&brave, degrade("first")).unwrap();
    let loaded = store.update_state(&brave, degrade("second")).unwrap();
    assert_eq!(loaded.state.degraded.len(), 2);
    assert_eq!(store.state(&brave).unwrap().state.degraded.len(), 2);
}

#[test]
fn concurrent_state_updates_both_survive() {
    let env = TestEnv::new();
    let paths = env.paths();
    let brave = name("brave");
    env.store().create(&brave, &TestEnv::config()).unwrap();

    std::thread::scope(|scope| {
        for worker in 0..2 {
            let paths = paths.clone();
            let brave = brave.clone();
            scope.spawn(move || {
                let store = Store::new(paths);
                for round in 0..10 {
                    store
                        .update_state(&brave, degrade(&format!("{worker}-{round}")))
                        .unwrap();
                }
            });
        }
    });

    let store = Store::new(paths);
    assert_eq!(store.state(&brave).unwrap().state.degraded.len(), 20);
}

#[test]
fn config_and_state_locks_are_independent() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    let held = Lock::acquire(&paths.instance_config_lock(&brave), LOCK_BUDGET).unwrap();
    let start = std::time::Instant::now();
    store
        .update_state(&brave, degrade("while config held"))
        .unwrap();
    assert!(start.elapsed() < LOCK_BUDGET);
    drop(held);

    let held = Lock::acquire(&paths.instance_state_lock(&brave), LOCK_BUDGET).unwrap();
    let start = std::time::Instant::now();
    let mut loaded = store.load(&brave).unwrap();
    loaded.config.gpu = true;
    store.save(&mut loaded).unwrap();
    assert!(start.elapsed() < LOCK_BUDGET);
    drop(held);
}

#[test]
fn lock_contention_reports_locked() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    let mut loaded = store.load(&brave).unwrap();
    loaded.config.audio = true;

    let held = Lock::acquire(&paths.instance_config_lock(&brave), LOCK_BUDGET).unwrap();
    let outcome = store.save(&mut loaded);
    assert!(
        matches!(outcome, Err(Error::Store(StoreError::Locked { .. }))),
        "{outcome:?}"
    );
    drop(held);

    store.save(&mut loaded).unwrap();
}

#[test]
fn delete_blocks_until_a_state_writer_finishes() {
    let env = TestEnv::new();
    let paths = env.paths();
    let brave = name("brave");
    env.store().create(&brave, &TestEnv::config()).unwrap();

    let held = Lock::acquire(&paths.instance_state_lock(&brave), LOCK_BUDGET).unwrap();
    let (sender, receiver) = mpsc::channel();
    let deleting = {
        let paths = paths.clone();
        let brave = brave.clone();
        std::thread::spawn(move || {
            let outcome = Store::new(paths).delete(&brave);
            sender.send(()).unwrap();
            outcome
        })
    };

    std::thread::sleep(Duration::from_millis(200));
    assert!(receiver.try_recv().is_err());
    assert!(paths.instance_config(&brave).is_file());
    drop(held);

    deleting.join().unwrap().unwrap();
    assert!(!paths.instance_dir(&brave).exists());
}

#[test]
fn write_after_delete_reports_not_found() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    let mut loaded = store.load(&brave).unwrap();
    loaded.config.audio = true;

    std::fs::rename(
        paths.instance_dir(&brave),
        paths.instances_dir().join("moved-away"),
    )
    .unwrap();

    let saved = store.save(&mut loaded);
    assert!(
        matches!(saved, Err(Error::Store(StoreError::NotFound { .. }))),
        "{saved:?}"
    );
    let updated = store.update_state(&brave, degrade("gone"));
    assert!(
        matches!(updated, Err(Error::Store(StoreError::NotFound { .. }))),
        "{updated:?}"
    );
}

#[test]
fn stale_lock_is_detected_after_recreate() {
    let env = TestEnv::new();
    let path = env.root().join("data").join("some.lock");
    let lock = Lock::acquire(&path, LOCK_BUDGET).unwrap();
    assert!(lock.still_current(&path).unwrap());

    std::fs::remove_file(&path).unwrap();
    assert!(!lock.still_current(&path).unwrap());

    std::fs::write(&path, "").unwrap();
    assert!(!lock.still_current(&path).unwrap());
}

#[test]
fn leftover_temporary_is_ignored_and_cleaned() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    let leftover = paths.instance_dir(&brave).join(".instance.toml.tmp.1.1");
    std::fs::write(&leftover, "garbage").unwrap();

    assert_eq!(store.list().unwrap(), vec![brave.clone()]);
    let mut loaded = store.load(&brave).unwrap();
    assert_eq!(loaded.config, store.load(&brave).unwrap().config);

    loaded.config.audio = true;
    store.save(&mut loaded).unwrap();
    assert!(!leftover.exists());
}

#[test]
fn temporary_sweep_never_touches_locks() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    store.update_state(&brave, degrade("one")).unwrap();

    let config_lock = paths.instance_config_lock(&brave);
    let state_lock = paths.instance_state_lock(&brave);
    let before = (
        std::fs::metadata(&config_lock).unwrap().ino(),
        std::fs::metadata(&state_lock).unwrap().ino(),
    );

    let mut loaded = store.load(&brave).unwrap();
    loaded.config.audio = true;
    store.save(&mut loaded).unwrap();
    store.update_state(&brave, degrade("two")).unwrap();

    assert!(config_lock.is_file());
    assert!(state_lock.is_file());
    assert_eq!(
        before,
        (
            std::fs::metadata(&config_lock).unwrap().ino(),
            std::fs::metadata(&state_lock).unwrap().ino()
        )
    );
}

#[test]
fn truncated_config_is_an_error_naming_the_file() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    let path = env.paths().instance_config(&brave);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, &text[..text.len() / 2]).unwrap();

    let outcome = store.load(&brave);
    match outcome {
        Err(Error::Schema(error @ SchemaError::Parse { .. })) => {
            assert!(error.to_string().contains("instance.toml"), "{error}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn missing_state_is_default() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    assert!(!env.paths().instance_state(&brave).exists());
    store
        .update_state(&brave, degrade("writes the state file"))
        .unwrap();
    std::fs::remove_file(env.paths().instance_state(&brave)).unwrap();

    let loaded = store.state(&brave).unwrap();
    assert_eq!(
        loaded.state,
        wrappings_core::state::InstanceState::default()
    );
    assert!(loaded.fault.is_none());
}

#[test]
fn corrupt_state_degrades_loudly() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    let path = env.paths().instance_state(&brave);
    std::fs::write(&path, "not toml at all").unwrap();

    let loaded = store.state(&brave).unwrap();
    assert_eq!(
        loaded.state,
        wrappings_core::state::InstanceState::default()
    );
    match loaded.fault {
        Some(StateFault::Unreadable {
            path: reported,
            detail,
        }) => {
            assert_eq!(reported, path);
            assert!(detail.contains("TOML"), "{detail}");
        }
        other => panic!("{other:?}"),
    }

    store.load(&brave).unwrap();
    let updated = store.update_state(&brave, degrade("ignored")).unwrap();
    assert!(matches!(updated.fault, Some(StateFault::Unreadable { .. })));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not toml at all");

    std::fs::remove_file(&path).unwrap();
    store.update_state(&brave, degrade("recovered")).unwrap();
    let recovered = store.state(&brave).unwrap();
    assert!(recovered.fault.is_none());
    assert_eq!(recovered.state.degraded.len(), 1);
}

#[test]
fn state_from_newer_version_degrades_loudly() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    let path = env.paths().instance_state(&brave);
    std::fs::write(
        &path,
        format!(
            "schema_version = {}\nfrom_the_future = true\n",
            STATE_SCHEMA_VERSION + 1
        ),
    )
    .unwrap();

    let loaded = store.state(&brave).unwrap();
    assert_eq!(
        loaded.state,
        wrappings_core::state::InstanceState::default()
    );
    match loaded.fault {
        Some(StateFault::FromNewerVersion {
            found, supported, ..
        }) => {
            assert_eq!(found, STATE_SCHEMA_VERSION + 1);
            assert_eq!(supported, STATE_SCHEMA_VERSION);
        }
        other => panic!("{other:?}"),
    }
    store.load(&brave).unwrap();
}

#[test]
fn update_state_does_not_overwrite_a_newer_file() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    let path = env.paths().instance_state(&brave);
    let text = format!(
        "schema_version = {}\nfrom_the_future = true\n",
        STATE_SCHEMA_VERSION + 1
    );
    std::fs::write(&path, &text).unwrap();

    let loaded = store.update_state(&brave, degrade("ignored")).unwrap();
    assert!(loaded.fault.is_some());
    assert_eq!(loaded.state.degraded.len(), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn delete_refuses_a_reservation() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let reserved = name("reserved");
    std::fs::create_dir_all(paths.instance_dir(&reserved)).unwrap();

    let outcome = store.delete(&reserved);
    assert!(
        matches!(outcome, Err(Error::Store(StoreError::NotFound { .. }))),
        "{outcome:?}"
    );
    assert!(paths.instance_dir(&reserved).is_dir());
}

#[test]
fn delete_moves_into_the_deleting_directory() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    let directory = paths.instance_dir(&brave);
    let home = paths.instance_home(&brave);
    std::fs::write(home.join("profile"), "data").unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o500)).unwrap();
    store.delete(&brave).unwrap();
    assert!(!directory.exists());

    let markers: Vec<String> = std::fs::read_dir(paths.deleting_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(markers.len(), 1, "{markers:?}");
    assert!(!markers[0].contains("brave"), "{markers:?}");
    let (nanos, pid) = markers[0].split_once('-').unwrap();
    assert!(nanos.chars().all(|c| c.is_ascii_digit()), "{markers:?}");
    assert!(pid.chars().all(|c| c.is_ascii_digit()), "{markers:?}");

    std::fs::set_permissions(
        paths.deleting_dir().join(&markers[0]).join("home"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert_eq!(store.reap().unwrap(), 1);
    assert_eq!(std::fs::read_dir(paths.deleting_dir()).unwrap().count(), 0);
}

#[test]
fn delete_succeeds_when_the_tree_is_already_gone() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    store.delete(&brave).unwrap();
    assert!(!env.paths().instance_dir(&brave).exists());
    assert_eq!(store.reap().unwrap(), 0);
}

#[test]
fn reap_removes_orphans() {
    let env = TestEnv::new();
    let store = env.store();
    let orphan = env.paths().deleting_dir().join("1-1");
    std::fs::create_dir_all(orphan.join("home")).unwrap();

    store.create(&name("brave"), &TestEnv::config()).unwrap();
    assert!(!orphan.exists());
    assert!(env.paths().deleting_dir().is_dir());
}

#[test]
fn reap_tolerates_a_concurrent_reaper() {
    let env = TestEnv::new();
    let store = env.store();
    std::fs::create_dir_all(env.paths().deleting_dir().join("2-2")).unwrap();

    assert_eq!(store.reap().unwrap(), 1);
    assert_eq!(store.reap().unwrap(), 0);
}

#[test]
fn delete_removes_home_and_state() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    store
        .update_state(&brave, degrade("writes the state file"))
        .unwrap();
    std::fs::write(paths.instance_home(&brave).join("profile"), "data").unwrap();
    assert!(paths.instance_state(&brave).is_file());

    store.delete(&brave).unwrap();
    assert!(!paths.instance_dir(&brave).exists());
    assert!(!paths.instance_state(&brave).exists());
    assert!(!paths.instance_home(&brave).exists());
    assert!(paths.instances_dir().is_dir());
}

const WORKER_ROOT: &str = "WRAPPINGS_STORE_WORKER_ROOT";
const WORKER_ROLE: &str = "WRAPPINGS_STORE_WORKER_ROLE";
const HAMMER_ROUNDS: usize = 300;

#[test]
#[ignore = "spawned as a worker by concurrent_config_and_state_writers_do_not_collide"]
fn store_hammer_worker() {
    let Ok(root) = std::env::var(WORKER_ROOT) else {
        return;
    };
    let role = std::env::var(WORKER_ROLE).unwrap();
    let store = Store::new(support::env_paths(Path::new(&root)));
    let brave = name("brave");
    for round in 0..HAMMER_ROUNDS {
        if role == "config" {
            let mut loaded = store.load(&brave).unwrap();
            loaded.config.audio = round % 2 == 0;
            store.save(&mut loaded).unwrap();
        } else {
            store.update_state(&brave, degrade("hammer")).unwrap();
        }
    }
}

#[test]
fn concurrent_config_and_state_writers_do_not_collide() {
    let env = TestEnv::new();
    let store = env.store();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();
    store.update_state(&brave, degrade("prime")).unwrap();

    let mut children = Vec::new();
    for role in ["config", "state"] {
        children.push(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "store_hammer_worker", "--ignored"])
                .env(WORKER_ROOT, env.root())
                .env(WORKER_ROLE, role)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    for child in children {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    store.load(&brave).unwrap();
    let state = store.state(&brave).unwrap();
    assert!(state.fault.is_none());
    assert_eq!(state.state.degraded.len(), HAMMER_ROUNDS + 1);
}

#[test]
fn create_writes_no_state_file() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    store.create(&brave, &TestEnv::config()).unwrap();

    assert!(!paths.instance_state(&brave).exists());
    let leftovers: Vec<String> = std::fs::read_dir(paths.instance_dir(&brave))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|entry| entry.starts_with(".state.toml.tmp."))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let loaded = store.state(&brave).unwrap();
    assert_eq!(
        loaded.state,
        wrappings_core::state::InstanceState::default()
    );
    assert!(loaded.fault.is_none());

    let reserved = name("reserved");
    std::fs::create_dir_all(paths.instance_dir(&reserved)).unwrap();
    std::fs::create_dir(paths.instance_state(&reserved)).unwrap();
    store.create(&reserved, &TestEnv::config()).unwrap();
    assert_eq!(store.list().unwrap(), vec![brave, reserved]);
}

#[test]
fn create_does_not_wait_on_the_state_lock() {
    let env = TestEnv::new();
    let store = env.store();
    let paths = env.paths();
    let brave = name("brave");
    std::fs::create_dir_all(paths.instance_dir(&brave)).unwrap();
    let held = Lock::acquire(&paths.instance_state_lock(&brave), LOCK_BUDGET).unwrap();

    let start = std::time::Instant::now();
    store.create(&brave, &TestEnv::config()).unwrap();
    assert!(
        start.elapsed() < LOCK_BUDGET,
        "create waited for the state lock"
    );
    drop(held);
}

#[test]
fn a_recorded_start_survives_a_round_trip() {
    let env = TestEnv::new();
    let name = InstanceName::parse("demo").unwrap();
    env.store().create(&name, &TestEnv::config()).unwrap();
    env.store()
        .update_state(&name, |state| {
            state.last_started = Some(Timestamp::from_secs(42))
        })
        .unwrap();
    let text = std::fs::read_to_string(env.paths().instance_state(&name)).unwrap();
    assert!(text.contains("last_started = 42"), "{text}");
    assert_eq!(
        env.store().state(&name).unwrap().state.last_started,
        Some(Timestamp::from_secs(42))
    );
}
