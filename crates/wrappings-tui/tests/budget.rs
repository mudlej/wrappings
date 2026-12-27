#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::time::Instant;

use support::{Fixture, render, view};
use wrappings_tui::theme::Theme;
use wrappings_tui::view::Focus;

const COMFORTABLE: u16 = 120;

#[test]
fn fifty_instances_render_within_budget() {
    let fixture = Fixture::new();
    for index in 0..50 {
        let name = fixture.create(&format!("instance-{index:02}"));
        if index % 3 == 0 {
            fixture.degrade(&name, "a path was missing");
        }
    }
    let snapshot = fixture.selected("instance-00");
    assert_eq!(snapshot.rows.len(), 50);
    let view = view(&snapshot, Theme::default(), Focus::List);
    render(&view, COMFORTABLE, 40);
    let start = Instant::now();
    for _ in 0..100 {
        render(&view, COMFORTABLE, 40);
    }
    let each = start.elapsed() / 100;
    assert!(each.as_millis() < 16, "a redraw took {each:?}");
}
