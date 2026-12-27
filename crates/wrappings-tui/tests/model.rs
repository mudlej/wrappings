#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use support::Fixture;
use wrappings_core::config::{NetworkMode, Portal};
use wrappings_tui::model::{self, Alerts};

#[test]
fn a_real_store_of_three_instances_produces_three_rows() {
    let fixture = Fixture::new();
    fixture.create("quiet");
    let degraded = fixture.create("degraded");
    fixture.degrade(&degraded, "a path was missing");
    let pending = fixture.create("pending");
    fixture.pend(&pending);

    let snapshot = model::refresh(&fixture.store(), None);
    let names: Vec<&str> = snapshot.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, vec!["degraded", "pending", "quiet"]);
    assert_eq!(
        snapshot.rows[0].alerts,
        Alerts {
            degraded: true,
            ..Alerts::default()
        }
    );
    assert_eq!(
        snapshot.rows[1].alerts,
        Alerts {
            pending: true,
            ..Alerts::default()
        }
    );
    assert_eq!(snapshot.rows[2].alerts, Alerts::default());
    assert_eq!(snapshot.selected, 0);
    assert_eq!(
        snapshot.detail().map(|detail| detail.name.as_str()),
        Some("degraded")
    );
    assert!(!snapshot.rows.iter().any(|row| row.running));
}

#[test]
fn the_selected_instance_is_the_one_asked_for() {
    let fixture = Fixture::new();
    for name in ["brave", "librewolf", "obsidian"] {
        fixture.create(name);
    }
    let snapshot = model::refresh(&fixture.store(), Some("obsidian"));
    assert_eq!(snapshot.selected, 2);
    assert_eq!(
        snapshot.detail().map(|detail| detail.name.as_str()),
        Some("obsidian")
    );
    let missing = model::refresh(&fixture.store(), Some("nothing-like-that"));
    assert_eq!(missing.selected, 0);
}

#[test]
fn the_detail_carries_what_the_configuration_says() {
    let fixture = Fixture::new();
    let name = fixture.create("librewolf");
    fixture.configure(&name, |config| {
        config.audio = true;
        config.network.mode = NetworkMode::Full;
        config.portals.grants = [Portal::FileChooser, Portal::Camera].into_iter().collect();
    });
    fixture.grant(&name, "1a2b3c", "notes.pdf");
    let snapshot = model::refresh(&fixture.store(), Some("librewolf"));
    let detail = snapshot.detail().unwrap();
    let value = |label: &str| {
        detail
            .values
            .iter()
            .find(|value| value.label == label)
            .unwrap_or_else(|| panic!("no {label} row"))
    };
    assert_eq!(value("window").value, "wayland");
    assert_eq!(value("net").value, "full");
    assert_eq!(value("audio").value, "on, including the microphone");
    assert_eq!(value("camera").value, "through the camera portal");
    assert_eq!(value("picker").value, "portal and document bridge");
    assert_eq!(detail.grants, vec!["notes.pdf".to_owned()]);
}

#[test]
fn a_held_runtime_lock_is_what_running_means() {
    let fixture = Fixture::new();
    let name = fixture.create("librewolf");
    assert!(!model::is_running(&fixture.paths(), &name));
    let held = fixture.hold(&name);
    assert!(model::is_running(&fixture.paths(), &name));
    let snapshot = model::refresh(&fixture.store(), None);
    assert!(snapshot.rows[0].running);
    drop(held);
    assert!(!model::is_running(&fixture.paths(), &name));
}

#[test]
fn an_instance_straight_from_its_preset_has_not_diverged() {
    let fixture = Fixture::new();
    fixture.write_preset(
        "demo",
        1,
        concat!(
            "schema_version = 1\n",
            "windowing = \"wayland\"\n\n",
            "[launch]\nexecutable = \"/bin/sh\"\n\n",
            "[preset]\nname = \"demo\"\nversion = 1\n",
            "display_name = \"Demo\"\nsummary = \"a preset to create from\"\n",
        ),
    );
    let fresh = fixture.instantiate("fresh", "demo");
    let snapshot = model::refresh(&fixture.store(), Some("fresh"));
    assert!(
        !snapshot.rows[0].alerts.preset,
        "a fresh instance was marked as diverged"
    );
    let detail = snapshot.detail().unwrap();
    assert!(
        !detail.attention.iter().any(|item| item.letter == 'v'),
        "{:?}",
        detail.attention
    );
    let preset_row = detail
        .values
        .iter()
        .find(|value| value.label == "preset")
        .unwrap();
    assert_eq!(preset_row.value, "demo v1");
    assert!(preset_row.note.is_none(), "{:?}", preset_row.note);

    fixture.configure(&fresh, |config| config.audio = !config.audio);
    let changed = model::refresh(&fixture.store(), Some("fresh"));
    assert!(
        changed.rows[0].alerts.preset,
        "a real change went unnoticed"
    );
    let note = changed
        .detail()
        .unwrap()
        .values
        .iter()
        .find(|value| value.label == "preset")
        .and_then(|value| value.note.clone())
        .unwrap();
    assert_eq!(note.text, "1 setting differs");
}
