#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use support::{FakeRunner, Fixture, boot, text_of};
use wrappings_tui::input::{Action, Mode, action};
use wrappings_tui::view::modal::Modal;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn one(name: &str) -> Fixture {
    let fixture = Fixture::new();
    fixture.create(name);
    fixture
}

#[test]
fn keys_produce_the_expected_action() {
    for (code, wanted) in [
        (KeyCode::Char('e'), Action::Edit),
        (KeyCode::Char('r'), Action::Run),
        (KeyCode::Char('s'), Action::Stop),
        (KeyCode::Char('n'), Action::Create),
        (KeyCode::Char('x'), Action::Delete),
        (KeyCode::Char('l'), Action::Launchers),
        (KeyCode::Char('b'), Action::Bus),
        (KeyCode::Char('t'), Action::Presets),
        (KeyCode::Char('c'), Action::ClearGrants),
        (KeyCode::Char('R'), Action::Refresh),
        (KeyCode::Char('?'), Action::Help),
        (KeyCode::Char('q'), Action::Quit),
        (KeyCode::Char('j'), Action::Down),
        (KeyCode::Char('k'), Action::Up),
        (KeyCode::Char('g'), Action::Top),
        (KeyCode::Char('G'), Action::Bottom),
        (KeyCode::Down, Action::Down),
        (KeyCode::Up, Action::Up),
        (KeyCode::PageDown, Action::PageDown),
        (KeyCode::PageUp, Action::PageUp),
        (KeyCode::Tab, Action::ToggleFocus),
        (KeyCode::Char('/'), Action::StartFilter),
    ] {
        assert_eq!(action(Mode::Normal, key(code)), wanted, "{code:?}");
    }
    assert_eq!(action(Mode::Confirm, key(KeyCode::Char('y'))), Action::Yes);
    assert_eq!(action(Mode::Confirm, key(KeyCode::Char('n'))), Action::No);
    assert_eq!(
        action(Mode::Typing, key(KeyCode::Char('y'))),
        Action::Push('y')
    );
    assert_eq!(action(Mode::Typing, key(KeyCode::Enter)), Action::Submit);
}

#[test]
fn run_invokes_the_production_command() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('r');
    assert_eq!(
        running.runner.words(),
        vec![vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "run".to_owned(),
            "librewolf".to_owned(),
        ]]
    );
}

#[test]
fn editing_asks_the_loop_to_leave_the_interface() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('e');
    assert_eq!(running.app.take_edit().as_deref(), Some("librewolf"));
    assert!(running.runner.words().is_empty());
}

#[test]
fn stopping_asks_before_it_closes_the_windows() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('s');
    let asked = running.app.modal.clone().unwrap();
    assert_eq!(asked.title(), "stop librewolf");
    assert!(asked.danger());
    running.letter('n');
    assert!(running.app.modal.is_none());
    assert!(running.runner.words().is_empty());
}

#[test]
fn delete_requires_the_typed_name() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('x');
    assert!(matches!(running.app.modal, Some(Modal::Delete { .. })));

    running.press(KeyCode::Enter);
    assert!(running.runner.words().is_empty(), "an empty field deleted");
    running.letter('y');
    running.press(KeyCode::Enter);
    assert!(running.runner.words().is_empty(), "y deleted");
    running.press(KeyCode::Backspace);
    running.type_out("librewolf ");
    running.press(KeyCode::Enter);
    assert!(
        running.runner.words().is_empty(),
        "a trailing space deleted"
    );
    running.press(KeyCode::Backspace);
    running.press(KeyCode::Enter);
    assert_eq!(
        running.runner.words(),
        vec![vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "delete".to_owned(),
            "librewolf".to_owned(),
            "--yes".to_owned(),
        ]]
    );
}

#[test]
fn the_launchers_menu_runs_the_desktop_command() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('l');
    assert!(matches!(running.app.modal, Some(Modal::Menu { .. })));
    running.press(KeyCode::Enter);
    assert_eq!(
        running.runner.words(),
        vec![vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "desktop".to_owned(),
            "status".to_owned(),
        ]],
        "the first row is the status the menu opens on"
    );
    running.press(KeyCode::Esc);
    running.letter('l');
    running.press(KeyCode::Down);
    running.press(KeyCode::Enter);
    assert_eq!(
        running.runner.words()[1],
        vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "desktop".to_owned(),
            "sync".to_owned(),
            "librewolf".to_owned(),
        ]
    );
}

#[test]
fn the_bus_audit_relaunches_the_instance_and_says_so() {
    let fixture = one("librewolf");
    let mut running = boot(
        &fixture,
        FakeRunner::new().capturing("2 calls were refused\norg.freedesktop.secrets\n"),
    );
    running.letter('b');
    assert_eq!(
        running.runner.words(),
        vec![vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "--dbus-log=parsed".to_owned(),
            "run".to_owned(),
            "librewolf".to_owned(),
        ]]
    );
    let shown = running.app.modal.clone().unwrap();
    assert_eq!(shown.title(), "bus audit of librewolf");
    let drawn = text_of(&running.drawn(120, 24));
    assert!(drawn.contains("2 calls were refused"), "{drawn}");
}

#[test]
fn clearing_grants_asks_first_and_then_revokes_them() {
    let fixture = one("librewolf");
    let name = wrappings_core::name::InstanceName::parse("librewolf").unwrap();
    fixture.grant(&name, "1a2b3c", "notes.pdf");
    let mut running = boot(
        &fixture,
        FakeRunner::new().locating("dbus-send", "/usr/bin/dbus-send"),
    );
    running.letter('c');
    let asked = running.app.modal.clone().unwrap();
    assert_eq!(asked.title(), "clear the grants of librewolf");
    assert!(asked.danger());
    running.letter('y');
    let called = running.runner.words();
    assert_eq!(called.len(), 1, "{called:?}");
    assert_eq!(called[0][0], "/usr/bin/dbus-send");
    assert!(
        called[0]
            .iter()
            .any(|word| word == "org.freedesktop.portal.Documents.RevokePermissions"),
        "{called:?}"
    );
    assert!(
        called[0].iter().any(|word| word == "string:1a2b3c"),
        "{called:?}"
    );
}

#[test]
fn an_instance_with_no_grants_says_so_rather_than_asking() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('c');
    assert!(running.app.modal.is_none());
    assert_eq!(
        running.app.snapshot.message.as_deref(),
        Some("librewolf holds no grants")
    );
    assert!(running.runner.words().is_empty());
}

#[test]
fn a_job_in_progress_still_draws() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.app.job = Some(wrappings_tui::work::Job::Run("librewolf".to_owned()));
    running.app.tick(&running.worker);
    let drawn = text_of(&running.drawn(120, 24));
    assert!(drawn.contains("starting librewolf"), "{drawn}");
    let spinner = wrappings_tui::view::footer::SPINNER;
    assert!(
        spinner.iter().any(|mark| drawn.contains(*mark)),
        "no spinner in\n{drawn}"
    );
    running.app.job = None;
}

#[test]
fn a_second_job_is_refused_while_one_is_running() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.app.job = Some(wrappings_tui::work::Job::Run("librewolf".to_owned()));
    running.app.key(key(KeyCode::Char('r')), &running.worker);
    assert_eq!(
        running.app.snapshot.message.as_deref(),
        Some("starting librewolf first")
    );
    running.app.job = None;
}

#[test]
fn quitting_during_a_job_waits_for_it() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.app.job = Some(wrappings_tui::work::Job::Run("librewolf".to_owned()));
    running.app.key(key(KeyCode::Char('q')), &running.worker);
    assert!(!running.app.quitting);
    assert_eq!(
        running.app.snapshot.message.as_deref(),
        Some("finishing starting librewolf")
    );
    running.app.job = None;
    running.app.key(key(KeyCode::Char('q')), &running.worker);
    assert!(running.app.quitting);
}

#[test]
fn the_filter_narrows_the_list_and_esc_puts_it_back() {
    let fixture = Fixture::new();
    for name in ["brave", "librewolf", "thunderbird"] {
        fixture.create(name);
    }
    let mut running = boot(&fixture, FakeRunner::new());
    assert_eq!(running.app.snapshot.rows.len(), 3);
    running.letter('/');
    running.type_out("wolf");
    assert_eq!(running.app.snapshot.rows.len(), 1);
    assert_eq!(running.app.selected_name().as_deref(), Some("librewolf"));
    running.press(KeyCode::Enter);
    running.press(KeyCode::Esc);
    assert_eq!(running.app.snapshot.rows.len(), 3);
}

#[test]
fn the_help_overlay_names_every_action() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('?');
    let drawn = text_of(&running.drawn(120, 40));
    for (letter, _, what) in wrappings_tui::input::ACTIONS {
        assert!(drawn.contains(what), "{letter} missing from\n{drawn}");
    }
    running.press(KeyCode::Esc);
    assert!(running.app.modal.is_none());
}

#[test]
fn a_key_that_needs_an_instance_says_so_when_there_is_none() {
    let fixture = Fixture::new();
    let mut running = boot(&fixture, FakeRunner::new());
    assert!(running.app.snapshot.rows.is_empty());
    for key in ['e', 'r', 's', 'x', 'l', 'b', 'c'] {
        running.app.snapshot.message = None;
        running.letter(key);
        assert_eq!(
            running.app.snapshot.message.as_deref(),
            Some("there is no instance yet, press n to create one"),
            "{key} said nothing"
        );
        assert!(running.app.modal.is_none(), "{key} opened a modal");
    }
    assert!(running.runner.words().is_empty());
    running.letter('n');
    assert!(
        matches!(running.app.modal, Some(Modal::Create { .. })),
        "n did not offer to create one"
    );
}

#[test]
fn the_audit_offers_the_raw_log_without_leaving_it() {
    let fixture = one("librewolf");
    let mut running = boot(
        &fixture,
        FakeRunner::new().capturing("2 calls were refused\n"),
    );
    running.letter('b');
    let drawn = text_of(&running.drawn(120, 24));
    assert!(drawn.contains("raw log"), "{drawn}");
    running.press(KeyCode::Enter);
    let called = running.runner.words();
    assert_eq!(called.len(), 2, "{called:?}");
    assert!(
        called[1].iter().any(|word| word == "--dbus-log=raw"),
        "{called:?}"
    );
    let shown = running.app.modal.clone().unwrap();
    assert_eq!(shown.title(), "bus audit of librewolf");
    let again = text_of(&running.drawn(120, 24));
    assert!(
        !again.contains("raw log"),
        "the raw log offered itself again"
    );
}

#[test]
fn the_launchers_menu_offers_the_force_flag() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('l');
    running.press(KeyCode::Down);
    running.press(KeyCode::Down);
    running.press(KeyCode::Enter);
    let called = running.runner.words();
    assert_eq!(
        called[0],
        vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "desktop".to_owned(),
            "sync".to_owned(),
            "librewolf".to_owned(),
            "--force".to_owned(),
        ]
    );
}

#[test]
fn the_help_scrolls_when_it_does_not_fit() {
    let fixture = one("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('?');
    let top = text_of(&running.drawn(100, 16));
    assert!(top.contains("edit this instance"), "{top}");
    for _ in 0..8 {
        running.press(KeyCode::Down);
    }
    let further = text_of(&running.drawn(100, 16));
    assert_ne!(top, further, "the help did not move");
    assert!(
        further.contains("the last launch was degraded"),
        "the legend is still out of reach\n{further}"
    );
}

#[test]
fn the_migration_menu_adopts_and_asks_before_moving_an_original() {
    let fixture = Fixture::new();
    fixture.bubblejail("obsidian");
    fixture.bubblejail("keepassxc");
    fixture.create("keepassxc");
    let mut running = boot(&fixture, FakeRunner::new());

    running.letter('m');
    let shown = running.app.modal.clone().unwrap();
    assert_eq!(shown.title(), "bubblejail instances");
    let drawn = text_of(&running.drawn(120, 24));
    assert!(drawn.contains("obsidian, adopt it"), "{drawn}");
    assert!(drawn.contains("keepassxc, adopted"), "{drawn}");

    running.press(KeyCode::Down);
    running.press(KeyCode::Enter);
    assert_eq!(
        running.runner.words(),
        vec![vec![
            "/usr/bin/wrappings".to_owned(),
            "--config-home".to_owned(),
            "/c".to_owned(),
            "migrate".to_owned(),
            "adopt".to_owned(),
            "obsidian".to_owned(),
        ]]
    );

    running.letter('m');
    running.press(KeyCode::Enter);
    let asked = running.app.modal.clone().unwrap();
    assert!(asked.danger(), "moving an original was not a red question");
    let question = text_of(&running.drawn(120, 24));
    assert!(question.contains("nothing is deleted"), "{question}");
    running.letter('n');
    assert_eq!(running.runner.words().len(), 1, "n moved it anyway");

    running.letter('m');
    running.press(KeyCode::Enter);
    running.letter('y');
    let called = running.runner.words();
    assert_eq!(called.len(), 2, "{called:?}");
    assert_eq!(
        called[1][3..],
        [
            "migrate".to_owned(),
            "cleanup".to_owned(),
            "keepassxc".to_owned()
        ]
    );
}

#[test]
fn an_empty_bubblejail_directory_says_so_rather_than_opening_a_menu() {
    let fixture = Fixture::new();
    fixture.create("librewolf");
    let mut running = boot(&fixture, FakeRunner::new());
    running.letter('m');
    assert!(running.app.modal.is_none());
    assert_eq!(
        running.app.snapshot.message.as_deref(),
        Some("there is no bubblejail instance here to adopt")
    );
}
