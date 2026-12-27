#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::str::FromStr;

use ratatui::style::{Color, Modifier};
use support::{Fixture, ascii, plain, realistic, render, text_of, view};
use wrappings_core::config::NetworkMode;
use wrappings_core::value::ConfigPath;
use wrappings_tui::layout::{self, Arrangement};
use wrappings_tui::model::{Alerts, Snapshot};
use wrappings_tui::theme::{Glyphs, Theme};
use wrappings_tui::view::Focus;
use wrappings_tui::view::modal::Modal;

const TWO_PANE_MINIMUM: u16 = layout::TWO_PANE_MIN;
const ONE_COLUMN_BELOW: u16 = layout::TWO_PANE_MIN - 1;
const COMFORTABLE: u16 = 120;
const GOLDEN_HEIGHT: u16 = 18;

fn shape(snapshot: &Snapshot, width: u16) -> layout::Frame {
    layout::frame(width, snapshot.longest_name(), snapshot.needs_strip())
}

fn columns_of(snapshot: &Snapshot, width: u16) -> layout::Columns {
    let shape = shape(snapshot, width);
    layout::columns(shape.list, snapshot.longest_name(), snapshot.needs_strip())
}

fn name_start() -> usize {
    usize::from(layout::PAD + layout::CARET + layout::DOT + layout::AFTER_DOT) + 1
}

fn strip_start(snapshot: &Snapshot, width: u16) -> usize {
    let columns = columns_of(snapshot, width);
    let after_name = name_start() + usize::from(columns.name);
    after_name + 1
}

fn cell(line: &str, at: usize) -> char {
    line.chars().nth(at).unwrap_or(' ')
}

fn strip_of(line: &str, snapshot: &Snapshot, width: u16) -> String {
    let start = strip_start(snapshot, width);
    line.chars()
        .skip(start)
        .take(usize::from(layout::STRIP))
        .collect()
}

fn row_named<'a>(lines: &'a [String], name: &str) -> &'a String {
    lines
        .iter()
        .find(|line| {
            let opens = line.starts_with('\u{2502}') || line.starts_with('|');
            opens && line.contains(name)
        })
        .unwrap_or_else(|| panic!("no row for {name} in\n{}", text_of(lines)))
}

fn detail_region(lines: &[String], snapshot: &Snapshot, width: u16) -> Vec<String> {
    if layout::arrangement(width, GOLDEN_HEIGHT) == Arrangement::TwoPanes {
        let at = usize::from(shape(snapshot, width).list) + 2;
        lines
            .iter()
            .map(|line| line.chars().skip(at).collect())
            .collect()
    } else {
        lines.to_vec()
    }
}

#[test]
fn each_alert_kind_shows_its_letter_in_its_own_cell() {
    let fixture = Fixture::new();
    let degraded = fixture.create("degraded");
    fixture.degrade(&degraded, "a path was missing");
    let pending = fixture.create("pending");
    fixture.pend(&pending);
    fixture.diverge("diverged");
    let drifted = fixture.create("drifted");
    fixture.drift(&drifted);
    let broken = fixture.create("broken");
    fixture.configure(&broken, |config| {
        config.launch.executable = ConfigPath::from_str("/opt/nothing/here").unwrap();
    });
    let every = fixture.diverge("every");
    fixture.degrade(&every, "a path was missing");
    fixture.pend(&every);
    fixture.drift(&every);
    fixture.configure(&every, |config| {
        config.launch.executable = ConfigPath::from_str("/opt/nothing/here").unwrap();
    });

    let snapshot = fixture.snapshot();
    let lines = plain(&snapshot, COMFORTABLE, GOLDEN_HEIGHT, Focus::List);
    for (name, wanted) in [
        ("degraded", "d        "),
        ("pending", "  p      "),
        ("diverged", "    v    "),
        ("drifted", "      a  "),
        ("broken", "        i"),
        ("every", "d p v a i"),
    ] {
        assert_eq!(
            strip_of(row_named(&lines, name), &snapshot, COMFORTABLE),
            wanted,
            "{name} in\n{}",
            text_of(&lines)
        );
    }
}

#[test]
fn the_detail_pane_spells_out_every_letter_shown() {
    let fixture = Fixture::new();
    let every = fixture.diverge("every");
    fixture.degrade(&every, "the camera portal answered nothing");
    fixture.pend(&every);
    fixture.drift(&every);
    fixture.configure(&every, |config| {
        config.launch.executable = ConfigPath::from_str("/opt/nothing/here").unwrap();
    });
    let snapshot = fixture.selected("every");
    let lines = plain(&snapshot, COMFORTABLE, 30, Focus::List);
    let pane = text_of(&detail_region(&lines, &snapshot, COMFORTABLE));
    assert!(pane.contains("attention"), "{pane}");
    for letter in Alerts::LETTERS {
        let marked: Vec<&str> = pane
            .lines()
            .filter(|line| line.trim_start().starts_with(&format!("{letter}  ")))
            .collect();
        assert_eq!(marked.len(), 1, "{letter} in\n{pane}");
    }
    assert!(pane.contains("camera portal answered nothing"), "{pane}");
    assert!(pane.contains("restart the instance"), "{pane}");
    assert!(pane.contains("preset"), "{pane}");
    assert!(pane.contains("since the launcher was generated"), "{pane}");
}

#[test]
fn audio_is_labelled_as_including_the_microphone() {
    let fixture = Fixture::new();
    let loud = fixture.create("loud");
    fixture.configure(&loud, |config| config.audio = true);
    fixture.create("quiet");
    for (name, wanted) in [
        ("loud", "audio   on, including the microphone"),
        ("quiet", "audio   off, and the microphone with it"),
    ] {
        let snapshot = fixture.selected(name);
        let lines = plain(&snapshot, COMFORTABLE, GOLDEN_HEIGHT, Focus::List);
        assert!(
            text_of(&lines).contains(wanted),
            "{name} wanted {wanted} in\n{}",
            text_of(&lines)
        );
    }
}

#[test]
fn the_layout_is_what_it_was() {
    let realistic = realistic();
    let busy = realistic.selected("librewolf");
    let empty = Fixture::new();
    let nothing = empty.snapshot();
    let wide = support::wide();
    let characters = wide.selected("documents");
    let help = Modal::Help { offset: 0 };

    struct Case<'a> {
        name: &'a str,
        snapshot: &'a Snapshot,
        width: u16,
        height: u16,
        focus: Focus,
        modal: Option<&'a Modal>,
    }

    let cases = [
        Case {
            name: "two-pane-minimum",
            snapshot: &busy,
            width: TWO_PANE_MINIMUM,
            height: GOLDEN_HEIGHT,
            focus: Focus::List,
            modal: None,
        },
        Case {
            name: "one-column-below",
            snapshot: &busy,
            width: ONE_COLUMN_BELOW,
            height: GOLDEN_HEIGHT,
            focus: Focus::List,
            modal: None,
        },
        Case {
            name: "one-column-below-detail",
            snapshot: &busy,
            width: ONE_COLUMN_BELOW,
            height: GOLDEN_HEIGHT,
            focus: Focus::Detail,
            modal: None,
        },
        Case {
            name: "comfortable",
            snapshot: &busy,
            width: COMFORTABLE,
            height: GOLDEN_HEIGHT,
            focus: Focus::List,
            modal: None,
        },
        Case {
            name: "empty-store",
            snapshot: &nothing,
            width: 90,
            height: 14,
            focus: Focus::List,
            modal: None,
        },
        Case {
            name: "wide-characters",
            snapshot: &characters,
            width: 100,
            height: GOLDEN_HEIGHT,
            focus: Focus::List,
            modal: None,
        },
        Case {
            name: "help-clipped",
            snapshot: &busy,
            width: 100,
            height: 20,
            focus: Focus::List,
            modal: Some(&help),
        },
    ];

    for Case {
        name,
        snapshot,
        width,
        height,
        focus,
        modal,
    } in cases
    {
        for (theme, suffix) in [(Theme::default(), "unicode"), (ascii(), "ascii")] {
            let mut view = view(snapshot, theme, focus);
            view.modal = modal;
            let lines = render(&view, width, height);
            let path = format!(
                "{}/tests/goldens/{name}-{width}x{height}-{suffix}.txt",
                env!("CARGO_MANIFEST_DIR")
            );
            let drawn = format!("{}\n", text_of(&lines));
            if std::env::var_os("WRAPPINGS_BLESS").is_some() {
                std::fs::write(&path, &drawn).unwrap();
            }
            let held = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{path} cannot be read, {error}"));
            assert_eq!(drawn, held, "{path} differs, drawn:\n{drawn}");
        }
    }
}

#[test]
fn the_letter_alphabets_are_disjoint() {
    let actions: Vec<char> = wrappings_tui::input::ACTIONS
        .iter()
        .map(|(key, _, _)| *key)
        .collect();
    let navigation: Vec<char> = wrappings_tui::input::NAVIGATION
        .iter()
        .map(|(key, _)| *key)
        .collect();
    let alerts = Alerts::LETTERS.to_vec();
    for (left, right, what) in [
        (&actions, &navigation, "actions and navigation"),
        (&actions, &alerts, "actions and alerts"),
        (&navigation, &alerts, "navigation and alerts"),
    ] {
        for letter in left {
            assert!(!right.contains(letter), "{letter} is in both {what}");
        }
    }
    let mut all: Vec<char> = actions
        .iter()
        .chain(&navigation)
        .chain(&alerts)
        .copied()
        .collect();
    let count = all.len();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), count, "a letter is used twice");
}

#[test]
fn nothing_explanatory_is_truncated() {
    let fixture = Fixture::new();
    let name = fixture.create("wordy");
    fixture.degrade(
        &name,
        "the document portal did not answer, so the file picker returns paths the sandbox cannot open",
    );
    fixture.pend(&name);
    let snapshot = fixture.selected("wordy");
    for width in layout::MIN_WIDTH..=140 {
        let lines = plain(&snapshot, width, 24, Focus::Detail);
        for line in detail_region(&lines, &snapshot, width) {
            let text = line.trim_end();
            assert!(
                !text.ends_with(Glyphs::UNICODE.ellipsis),
                "width {width} cut off: {text}"
            );
        }
    }
    let help = Modal::Help { offset: 0 };
    for width in layout::MIN_WIDTH..=140 {
        let mut view = view(&snapshot, Theme::default(), Focus::List);
        view.modal = Some(&help);
        for line in render(&view, width, 40) {
            let text = line.trim_end();
            assert!(
                !text.ends_with(Glyphs::UNICODE.ellipsis),
                "the help was cut off at width {width}: {text}"
            );
        }
    }
}

#[test]
fn no_colour_changes_no_text() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    for width in [ONE_COLUMN_BELOW, TWO_PANE_MINIMUM, COMFORTABLE] {
        let coloured = render(
            &view(&snapshot, Theme::default(), Focus::List),
            width,
            GOLDEN_HEIGHT,
        );
        let bare = render(
            &view(
                &snapshot,
                Theme {
                    colour: false,
                    unicode: true,
                },
                Focus::List,
            ),
            width,
            GOLDEN_HEIGHT,
        );
        assert_eq!(coloured, bare, "width {width}");
    }
}

#[test]
fn ascii_mode_renders_only_ascii() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    for width in [ONE_COLUMN_BELOW, TWO_PANE_MINIMUM, COMFORTABLE] {
        for focus in [Focus::List, Focus::Detail] {
            let lines = render(&view(&snapshot, ascii(), focus), width, GOLDEN_HEIGHT);
            for line in &lines {
                assert!(line.is_ascii(), "width {width}: {line}");
            }
        }
    }
}

#[test]
fn every_size_renders() {
    let fixture = Fixture::new();
    let named = fixture.create("librewolf");
    fixture.configure(&named, |config| {
        config.network.mode = NetworkMode::Full;
    });
    fixture.degrade(&named, "the last launch could not reach the camera portal");
    fixture.create("obsidian");
    let snapshot = fixture.selected("librewolf");
    let mut sizes: Vec<(u16, u16)> = Vec::new();
    for width in 20u16..=200 {
        for height in [4u16, 9, 10, 11, 17, 24, 60] {
            sizes.push((width, height));
        }
    }
    for height in 4u16..=60 {
        for width in [
            20u16,
            layout::MIN_WIDTH - 1,
            layout::MIN_WIDTH,
            layout::MIN_WIDTH + 1,
            layout::TWO_PANE_MIN - 1,
            layout::TWO_PANE_MIN,
            layout::TWO_PANE_MIN + 1,
            200,
        ] {
            sizes.push((width, height));
        }
    }
    for (width, height) in sizes {
        let lines = render(
            &view(&snapshot, Theme::default(), Focus::List),
            width,
            height,
        );
        let text = text_of(&lines);
        match layout::arrangement(width, height) {
            Arrangement::TooSmall => {
                let said = format!(
                    "wrappings needs at least {} by {}.",
                    layout::MIN_WIDTH,
                    layout::MIN_HEIGHT
                );
                let wanted: String = said.chars().take(usize::from(width)).collect();
                assert_eq!(
                    lines.first().map(String::as_str),
                    Some(wanted.trim_end()),
                    "{width}x{height}\n{text}"
                );
            }
            Arrangement::OnePane => {
                assert!(text.contains("instances"), "{width}x{height}\n{text}");
            }
            Arrangement::TwoPanes => {
                assert!(text.contains("instances"), "{width}x{height}\n{text}");
                assert!(text.contains("librewolf"), "{width}x{height}\n{text}");
            }
        }
        for line in &lines {
            assert!(
                line.chars().count() <= usize::from(width),
                "{width}x{height} overflowed: {line}"
            );
        }
    }
}

#[test]
fn the_detail_pane_says_when_it_is_cut_off() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    for (width, focus) in [
        (COMFORTABLE, Focus::List),
        (TWO_PANE_MINIMUM, Focus::List),
        (ONE_COLUMN_BELOW, Focus::Detail),
    ] {
        let short = plain(&snapshot, width, 12, focus);
        let last = short.last().cloned().unwrap_or_default();
        let region = detail_region(&short, &snapshot, width);
        let marks = region
            .iter()
            .filter(|line| line.contains(Theme::default().glyphs().scroll_thumb))
            .count();
        assert!(
            marks > 0,
            "nothing marked the cut off detail at {width}, footer {last}\n{}",
            text_of(&short)
        );
        let tall = plain(&snapshot, width, 24, focus);
        let quiet = detail_region(&tall, &snapshot, width)
            .iter()
            .filter(|line| line.contains(Theme::default().glyphs().scroll_thumb))
            .count();
        assert_eq!(
            quiet,
            0,
            "a whole pane was marked as cut off\n{}",
            text_of(&tall)
        );
    }
}

#[test]
fn the_list_says_when_it_is_cut_off() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    let thumb = Theme::default().glyphs().scroll_thumb;
    let short = plain(&snapshot, COMFORTABLE, 12, Focus::List);
    let shape = shape(&snapshot, COMFORTABLE);
    let divider = usize::from(shape.list) + 1;
    let marked = short
        .iter()
        .filter(|line| cell(line, divider).to_string() == thumb)
        .count();
    assert!(
        marked > 0,
        "the list did not say it was cut off\n{}",
        text_of(&short)
    );
}

#[test]
fn a_running_instance_is_marked() {
    let fixture = Fixture::new();
    let name = fixture.create("running");
    fixture.create("idle");
    let held = fixture.hold(&name);
    let snapshot = fixture.snapshot();
    let lines = plain(&snapshot, COMFORTABLE, GOLDEN_HEIGHT, Focus::List);
    let dot = usize::from(layout::PAD + layout::CARET) + 1;
    assert_eq!(
        cell(row_named(&lines, "running"), dot).to_string(),
        Theme::default().glyphs().dot
    );
    assert_eq!(cell(row_named(&lines, "idle"), dot), ' ');
    drop(held);
}

#[test]
fn render_does_not_read_the_store() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    let root = fixture.root.path().to_path_buf();
    drop(fixture);
    assert!(!root.exists(), "the store is still there");
    let lines = plain(&snapshot, COMFORTABLE, GOLDEN_HEIGHT, Focus::List);
    let text = text_of(&lines);
    assert!(text.contains("librewolf"), "{text}");
    assert!(text.contains("thunderbird"), "{text}");
    assert!(text.contains("host loopback reachable"), "{text}");
}

#[test]
fn a_broken_instance_is_marked_in_the_list_and_explained_in_the_pane() {
    let fixture = Fixture::new();
    fixture.create("healthy");
    let broken = fixture.create("broken");
    fixture.configure(&broken, |config| {
        config.launch.executable = ConfigPath::from_str("/opt/steam/does-not-exist").unwrap();
        config.filesystem.read_only = vec![ConfigPath::from_str("/proc").unwrap()];
    });
    let snapshot = fixture.selected("broken");
    let lines = plain(&snapshot, COMFORTABLE, 24, Focus::List);

    assert_eq!(
        strip_of(row_named(&lines, "broken"), &snapshot, COMFORTABLE),
        "        i",
        "the broken instance carries no letter in\n{}",
        text_of(&lines)
    );
    assert_eq!(
        strip_of(row_named(&lines, "healthy"), &snapshot, COMFORTABLE),
        "         ",
        "{}",
        text_of(&lines)
    );

    let pane = text_of(&detail_region(&lines, &snapshot, COMFORTABLE));
    assert!(pane.contains("attention"), "{pane}");
    assert!(
        pane.contains("/opt/steam/does-not-exist does not exist"),
        "the pane does not say what the engine says\n{pane}"
    );
    assert!(
        pane.contains("/proc"),
        "the second problem is missing\n{pane}"
    );
    assert!(
        pane.contains("install the application"),
        "the remedy the engine offers is missing\n{pane}"
    );
}

#[test]
fn a_wide_path_is_shown_whole_and_keeps_the_box_square() {
    let fixture = support::wide();
    let snapshot = fixture.selected("documents");
    for width in [90u16, 100, 140] {
        let lines = plain(&snapshot, width, GOLDEN_HEIGHT, Focus::List);
        let text = text_of(&lines);
        assert!(
            text.contains(support::WIDE_PATH),
            "the path lost characters at {width}\n{text}"
        );
        let edges: Vec<usize> = lines
            .iter()
            .filter(|line| line.starts_with('\u{2502}'))
            .map(|line| layout::display_width(line))
            .collect();
        assert!(!edges.is_empty(), "{text}");
        assert!(
            edges.iter().all(|drawn| *drawn == edges[0]),
            "the right border moved at {width}: {edges:?}\n{text}"
        );
        for line in &lines {
            assert!(
                layout::display_width(line) <= usize::from(width),
                "{line} overflowed {width}"
            );
        }
    }
}

#[test]
fn an_empty_store_says_what_to_press() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    for (width, height) in [(120u16, 24u16), (74, 20), (50, 10)] {
        let lines = plain(&snapshot, width, height, Focus::List);
        let text = text_of(&lines);
        assert!(
            text.contains("no instances yet"),
            "{width}x{height}\n{text}"
        );
        assert!(
            text.contains("press n to create one"),
            "{width}x{height}\n{text}"
        );
        let footer = lines.last().cloned().unwrap_or_default();
        assert!(footer.contains("[n]ew"), "{width}x{height} footer {footer}");
        assert!(
            footer.contains("[?] keys"),
            "{width}x{height} footer {footer}"
        );
    }
}

#[test]
fn the_single_pane_says_how_to_reach_the_other_one() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    for (focus, wanted) in [
        (Focus::List, "[tab] detail"),
        (Focus::Detail, "[tab] instances"),
    ] {
        let lines = plain(&snapshot, ONE_COLUMN_BELOW, GOLDEN_HEIGHT, focus);
        let footer = lines.last().cloned().unwrap_or_default();
        assert!(footer.contains(wanted), "{focus:?} footer {footer}");
        assert!(footer.contains("[?] keys"), "{focus:?} footer {footer}");
    }
    let listing = plain(&snapshot, ONE_COLUMN_BELOW, GOLDEN_HEIGHT, Focus::List);
    let detail = plain(&snapshot, ONE_COLUMN_BELOW, GOLDEN_HEIGHT, Focus::Detail);
    let box_width = |lines: &[String]| {
        lines
            .iter()
            .filter(|line| line.starts_with('\u{2502}'))
            .map(|line| layout::display_width(line))
            .max()
            .unwrap_or(0)
    };
    assert!(
        box_width(&listing) < box_width(&detail),
        "the list box is sized for the pane it is not showing, {} against {}",
        box_width(&listing),
        box_width(&detail)
    );
    assert!(
        box_width(&listing)
            <= usize::from(layout::list_preferred(
                snapshot.longest_name(),
                snapshot.needs_strip()
            )) + 2
    );
}

#[test]
fn a_modal_says_when_it_is_cut_off() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    let thumb = Theme::default().glyphs().scroll_thumb;
    let help = Modal::Help { offset: 0 };
    for height in [12u16, 16, 20] {
        let mut view = view(&snapshot, Theme::default(), Focus::List);
        view.modal = Some(&help);
        let lines = render(&view, 100, height);
        let marked = lines.iter().filter(|line| line.contains(thumb)).count();
        assert!(
            marked > 0,
            "the help said nothing about the lines it dropped at height {height}\n{}",
            text_of(&lines)
        );
    }
    let mut roomy = view(&snapshot, Theme::default(), Focus::List);
    roomy.modal = Some(&help);
    let lines = render(&roomy, 100, 40);
    assert!(
        !lines.iter().any(|line| line.contains(thumb)),
        "a modal that fits was marked as cut off\n{}",
        text_of(&lines)
    );
    for (letter, meaning) in Alerts::LETTERS.iter().zip(Alerts::MEANINGS) {
        let opening: Vec<&str> = meaning.split_whitespace().take(4).collect();
        assert!(
            text_of(&lines).contains(&opening.join(" ")),
            "{letter} is missing from the legend\n{}",
            text_of(&lines)
        );
    }
}

#[test]
fn without_colour_no_cell_carries_a_colour() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    let bare = Theme {
        colour: false,
        unicode: true,
    };
    let coloured = support::styles(&view(&snapshot, Theme::default(), Focus::List), 120, 24);
    let plain = support::styles(&view(&snapshot, bare, Focus::List), 120, 24);
    assert!(
        coloured
            .iter()
            .any(|style| style.fg.is_some_and(|colour| colour != Color::Reset)),
        "the coloured render carries no colour at all"
    );
    for style in &plain {
        assert_eq!(
            style.fg.unwrap_or(Color::Reset),
            Color::Reset,
            "a colour survived the no colour theme"
        );
        assert_eq!(
            style.bg.unwrap_or(Color::Reset),
            Color::Reset,
            "a background survived the no colour theme"
        );
    }
    assert!(
        plain
            .iter()
            .any(|style| style.add_modifier.contains(Modifier::REVERSED)),
        "the selection lost its reverse video"
    );
}

#[test]
fn the_footer_is_the_action_table() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    let lines = plain(&snapshot, COMFORTABLE, GOLDEN_HEIGHT, Focus::List);
    let footer = lines.last().cloned().unwrap_or_default();
    for key in wrappings_tui::view::footer::WIDE {
        let word = wrappings_tui::input::word_of(key);
        assert!(!word.is_empty(), "{key} is not in the action table");
        let shown = match word.strip_prefix(key) {
            Some(rest) => format!("[{key}]{rest}"),
            None => format!("[{key}] {word}"),
        };
        assert!(footer.contains(&shown), "{shown} is not in {footer}");
    }
}

#[test]
fn the_thumb_reaches_the_end_of_what_it_measures() {
    for (content, viewport) in [(50usize, 17usize), (13, 12), (200, 5), (21, 20)] {
        let (top, length) = wrappings_tui::view::frame::thumb(content, viewport, 0)
            .unwrap_or_else(|| panic!("no thumb for {content} in {viewport}"));
        assert_eq!(top, 0, "the thumb did not start at the top");
        let last = content - viewport;
        let (bottom, also) = wrappings_tui::view::frame::thumb(content, viewport, last)
            .unwrap_or_else(|| panic!("no thumb for {content} in {viewport}"));
        assert_eq!(also, length);
        assert_eq!(
            usize::from(bottom) + usize::from(length),
            viewport,
            "the thumb stopped short of the end with {content} in {viewport}"
        );
    }
    assert_eq!(wrappings_tui::view::frame::thumb(10, 10, 0), None);
    assert_eq!(wrappings_tui::view::frame::thumb(4, 10, 0), None);
}

#[test]
fn a_section_rule_under_the_thumb_keeps_its_join() {
    let fixture = realistic();
    let snapshot = fixture.selected("librewolf");
    let glyphs = Theme::default().glyphs();
    for height in 11u16..=16 {
        let lines = plain(&snapshot, COMFORTABLE, height, Focus::List);
        for line in detail_region(&lines, &snapshot, COMFORTABLE) {
            if !line.contains(glyphs.tee_right) {
                continue;
            }
            let trimmed = line.trim_end();
            assert!(
                trimmed.ends_with(glyphs.tee_left) || trimmed.ends_with(glyphs.scroll_thumb),
                "a rule lost its end at height {height}: {trimmed}"
            );
            assert!(
                trimmed.contains(glyphs.tee_left),
                "a rule under the thumb lost its join at height {height}: {trimmed}"
            );
        }
    }
}

#[test]
fn the_detail_pane_says_what_a_preset_could_not_establish() {
    let fixture = Fixture::new();
    fixture.write_preset(
        "demo",
        1,
        concat!(
            "schema_version = 1\n",
            "windowing = \"wayland\"\n\n",
            "[launch]\nexecutable = \"/bin/sh\"\n\n",
            "[preset]\nname = \"demo\"\nversion = 1\n",
            "display_name = \"Demo\"\nsummary = \"a preset with a derivation in it\"\n",
            "uncertain = [\"the owned remote name is a derivation from the packaging and may be wrong\"]\n",
        ),
    );
    fixture.instantiate("derived", "demo");
    fixture.create("plain");

    let snapshot = fixture.selected("derived");
    let lines = plain(&snapshot, COMFORTABLE, 24, Focus::List);
    let pane = text_of(&detail_region(&lines, &snapshot, COMFORTABLE));
    assert!(pane.contains("worth checking"), "{pane}");
    assert!(
        pane.contains("the owned remote name is a derivation"),
        "{pane}"
    );

    let quiet = fixture.selected("plain");
    let other = text_of(&detail_region(
        &plain(&quiet, COMFORTABLE, 24, Focus::List),
        &quiet,
        COMFORTABLE,
    ));
    assert!(
        !other.contains("worth checking"),
        "an instance with nothing derived carries the section anyway\n{other}"
    );
}

#[test]
fn every_shipped_preset_says_what_it_could_not_establish() {
    let derived = [
        "brave",
        "librewolf",
        "waterfox",
        "mullvad-browser",
        "freetube",
        "obsidian",
        "bruno",
        "keepassxc",
        "pinta",
        "pdfarranger",
    ];
    for builtin in wrappings_core::preset::BUILTIN {
        let file: wrappings_core::preset::PresetFile = wrappings_core::config::parse(
            std::path::Path::new(builtin.name),
            builtin.content,
            wrappings_core::preset::PRESET_SCHEMA_VERSION,
        )
        .unwrap();
        let notes = file.preset.map(|one| one.uncertain).unwrap_or_default();
        if derived.contains(&builtin.name) {
            assert!(
                !notes.is_empty(),
                "{} carries derived values and says nothing about them",
                builtin.name
            );
            for note in &notes {
                assert!(note.len() > 20, "{} says {note}", builtin.name);
            }
        }
    }
}
