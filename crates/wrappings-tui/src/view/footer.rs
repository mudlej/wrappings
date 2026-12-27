use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::input::word_of;
use crate::layout::{self, Arrangement};
use crate::theme::Role;
use crate::view::{Focus, View, write};

pub const SPINNER: [char; 4] = ['|', '/', '-', '\\'];
pub const WIDE: [char; 5] = ['e', 'r', 'l', 'b', 'q'];
pub const NARROW: [char; 4] = ['e', 'r', '?', 'q'];
pub const EMPTY: [char; 3] = ['n', '?', 'q'];

pub fn draw(view: &View<'_>, area: Rect, buffer: &mut Buffer) {
    let y = area.y + area.height - 1;
    let snapshot = view.snapshot;
    if let Some(job) = &snapshot.job {
        let spinner = SPINNER[snapshot.spinner % SPINNER.len()];
        write(
            buffer,
            area.x,
            y,
            &format!(" {job} {spinner}"),
            view.style(Role::Content),
            area.width,
        );
        return;
    }
    if let Some(message) = &snapshot.message {
        write(
            buffer,
            area.x,
            y,
            &format!(" {message}"),
            view.style(message_role(message)),
            area.width,
        );
        return;
    }
    let mut cursor = area.x;
    for (text, role) in spans(view, area) {
        let left = area.width.saturating_sub(cursor - area.x);
        cursor = write(buffer, cursor, y, &text, view.style(role), left);
    }
}

fn message_role(message: &str) -> Role {
    if message.starts_with("refused") || message.starts_with("could not") {
        Role::Danger
    } else {
        Role::Content
    }
}

pub fn keys(view: &View<'_>, area: Rect) -> &'static [char] {
    if view.snapshot.rows.is_empty() {
        return &EMPTY;
    }
    match layout::arrangement(area.width, area.height) {
        Arrangement::TwoPanes => &WIDE,
        _ => &NARROW,
    }
}

fn spans(view: &View<'_>, area: Rect) -> Vec<(String, Role)> {
    let mut out = Vec::new();
    if layout::arrangement(area.width, area.height) == Arrangement::OnePane
        && !view.snapshot.rows.is_empty()
    {
        let other = match view.focus {
            Focus::List => "detail",
            Focus::Detail => "instances",
        };
        out.push((" ".to_owned(), Role::Content));
        out.push(("[".to_owned(), Role::Chrome));
        out.push(("tab".to_owned(), Role::Content));
        out.push(("]".to_owned(), Role::Chrome));
        out.push((format!(" {other}"), Role::Content));
    }
    for key in keys(view, area) {
        let word = word_of(*key);
        let gap = if out.is_empty() { " " } else { "  " };
        out.push((gap.to_owned(), Role::Content));
        out.push(("[".to_owned(), Role::Chrome));
        out.push((key.to_string(), Role::Content));
        out.push(("]".to_owned(), Role::Chrome));
        match word.strip_prefix(*key) {
            Some(rest) => out.push((rest.to_owned(), Role::Content)),
            None => out.push((format!(" {word}"), Role::Content)),
        }
    }
    out
}
