#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use ratatui::crossterm::event::KeyCode;
use support::{FakeRunner, boot, realistic};
use wrappings_tui::view::Focus;

#[test]
#[ignore = "a viewer, run it with --ignored"]
fn look() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    for (width, height, focus) in [
        (120u16, 18u16, Focus::List),
        (120, 12, Focus::Detail),
        (75, 18, Focus::List),
        (74, 18, Focus::List),
        (74, 18, Focus::Detail),
        (74, 12, Focus::Detail),
        (60, 14, Focus::List),
        (50, 10, Focus::List),
        (49, 12, Focus::List),
    ] {
        println!("=== {width} x {height} {focus:?}");
        for line in support::plain(&snapshot, width, height, focus) {
            println!("{line}");
        }
        println!();
    }

    let empty = support::Fixture::new();
    let nothing = empty.snapshot();
    for (width, height) in [(90u16, 14u16), (70, 14)] {
        println!("=== empty store at {width} x {height}");
        for line in support::plain(&nothing, width, height, Focus::List) {
            println!("{line}");
        }
        println!();
    }

    let mut running = boot(&fixture, FakeRunner::new());
    running.select("librewolf");
    for (name, key, width, height) in [
        ("help", '?', 120u16, 30u16),
        ("delete", 'x', 120, 18),
        ("stop", 's', 74, 18),
        ("launchers", 'l', 120, 18),
    ] {
        running.letter(key);
        println!("=== {name} at {width} x {height}");
        for line in running.drawn(width, height) {
            println!("{line}");
        }
        println!();
        running.press(KeyCode::Esc);
    }
}
