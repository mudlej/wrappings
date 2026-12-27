#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use wrappings_tui::layout::{
    self, Arrangement, MIN_HEIGHT, MIN_WIDTH, TWO_PANE_MIN, arrangement, columns, frame, one_pane,
    truncate_left, truncate_right, wrap,
};
use wrappings_tui::theme::Glyphs;

#[test]
fn the_two_pane_threshold_is_the_sum_of_the_two_minimums() {
    assert_eq!(
        TWO_PANE_MIN,
        1 + layout::LIST_MIN + 1 + layout::DETAIL_MIN + 1
    );
    assert_eq!(layout::LIST_MIN, 26);
    assert_eq!(
        usize::from(layout::STRIP),
        wrappings_tui::model::Alerts::LETTERS.len() * 2 - 1
    );
    assert_eq!(TWO_PANE_MIN, 75);
    assert_eq!(arrangement(TWO_PANE_MIN, 20), Arrangement::TwoPanes);
    assert_eq!(arrangement(TWO_PANE_MIN - 1, 20), Arrangement::OnePane);
}

#[test]
fn below_the_minimum_neither_arrangement_is_offered() {
    assert_eq!(arrangement(MIN_WIDTH, MIN_HEIGHT), Arrangement::OnePane);
    assert_eq!(
        arrangement(MIN_WIDTH - 1, MIN_HEIGHT),
        Arrangement::TooSmall
    );
    assert_eq!(
        arrangement(MIN_WIDTH, MIN_HEIGHT - 1),
        Arrangement::TooSmall
    );
}

#[test]
fn the_frame_stops_growing_once_both_panes_have_what_they_need() {
    let wide = frame(200, 12, true);
    let wider = frame(400, 12, true);
    assert_eq!(wide.detail, wider.detail);
    assert_eq!(wide.detail, layout::DETAIL_MEASURE + 2 * layout::PAD);
    assert!(wide.width < 200, "the frame filled the terminal");
    assert_eq!(
        one_pane(400, layout::DETAIL_PANE),
        layout::DETAIL_PANE + 2,
        "the detail pane stops at its measure"
    );
    assert_eq!(one_pane(60, layout::DETAIL_PANE), 60);
}

#[test]
fn one_pane_is_sized_to_the_pane_it_is_showing() {
    let short = layout::list_preferred(9, false);
    assert_eq!(
        short,
        layout::LIST_MIN,
        "a short list floors at the minimum"
    );
    let long = layout::list_preferred(30, true);
    assert_eq!(long, layout::fixed_columns(true) + 30);
    assert!(
        one_pane(120, long) < one_pane(120, layout::DETAIL_PANE),
        "the list box is not sized for the detail measure"
    );
    assert_eq!(one_pane(120, long), long + 2);
}

#[test]
fn the_list_takes_its_preferred_width_within_its_bounds() {
    let narrow = frame(TWO_PANE_MIN, 4, false);
    assert_eq!(narrow.list, layout::LIST_MIN);
    let long = frame(200, 71, true);
    assert!(long.list <= 200 * layout::LIST_SHARE / 100, "{long:?}");
    assert!(long.list >= layout::LIST_MIN);
}

#[test]
fn the_strip_takes_room_only_when_something_needs_it() {
    let bare = columns(layout::LIST_MIN, 12, false);
    let with_strip = columns(layout::LIST_MIN, 12, true);
    assert!(bare.name > with_strip.name, "{bare:?} {with_strip:?}");
    assert!(!bare.strip && with_strip.strip);
}

#[test]
fn truncation_reserves_the_width_of_the_ellipsis_in_use() {
    for glyphs in [Glyphs::UNICODE, Glyphs::ASCII] {
        let width = 8;
        let right = truncate_right("android-studio", width, glyphs);
        assert_eq!(right.chars().count(), width, "{right}");
        assert!(right.ends_with(glyphs.ellipsis), "{right}");
        let left = truncate_left("/home/dev/projects/wrappings", width, glyphs);
        assert_eq!(left.chars().count(), width, "{left}");
        assert!(left.starts_with(glyphs.ellipsis), "{left}");
        assert!(left.ends_with("ings"), "{left}");
        assert_eq!(truncate_right("short", width, glyphs), "short");
        assert_eq!(truncate_left("short", width, glyphs), "short");
    }
}

#[test]
fn wrapping_never_exceeds_the_width_it_was_given() {
    let text = "the document portal did not answer, so the file picker returns paths the sandbox cannot open";
    for width in 8usize..=90 {
        for line in wrap(text, width) {
            assert!(
                line.chars().count() <= width,
                "width {width} produced {line}"
            );
        }
    }
    assert_eq!(wrap("one two", 20), vec!["one two".to_owned()]);
    assert_eq!(
        wrap("supercalifragilistic", 8),
        vec![
            "supercal".to_owned(),
            "ifragili".to_owned(),
            "stic".to_owned()
        ]
    );
}

#[test]
fn wide_characters_count_as_the_columns_they_take() {
    let path = "~/\u{6587}\u{6863}/\u{9879}\u{76ee}/\u{8bbe}\u{8ba1}\u{6587}\u{6863}";
    assert_eq!(layout::display_width("\u{6587}\u{6863}"), 4);
    assert_eq!(layout::display_width(path), 20);
    for glyphs in [Glyphs::UNICODE, Glyphs::ASCII] {
        for width in 4usize..=19 {
            let left = truncate_left(path, width, glyphs);
            let drawn = layout::display_width(&left);
            assert!(drawn <= width, "{drawn} columns for a budget of {width}");
            assert!(
                drawn + 1 >= width,
                "{left} wasted room at a budget of {width}"
            );
            assert!(left.starts_with(glyphs.ellipsis), "{left}");
            assert!(
                path.ends_with(left.trim_start_matches(glyphs.ellipsis)),
                "{left}"
            );
            let right = truncate_right(path, width, glyphs);
            let drawn = layout::display_width(&right);
            assert!(drawn <= width, "{drawn} columns for a budget of {width}");
            assert!(right.ends_with(glyphs.ellipsis), "{right}");
        }
    }
    for width in 4usize..=20 {
        for line in wrap(&format!("{path} {path}"), width) {
            assert!(
                layout::display_width(&line) <= width,
                "{line} overflowed {width}"
            );
        }
    }
}
