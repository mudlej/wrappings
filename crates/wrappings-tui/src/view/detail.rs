use crate::layout;
use crate::model::Detail;
use crate::theme::Role;
use crate::view::{Section, View};

pub const LABEL: usize = 8;
pub const PREFIX: usize = 4;

pub fn lines(view: &View<'_>, detail: &Detail, width: u16) -> Vec<Section> {
    let width = usize::from(width);
    let glyphs = view.glyphs();
    let mut lines = Vec::new();

    for value in &detail.values {
        let label = format!("{:LABEL$}", value.label);
        let mut first = vec![(label, Role::Chrome), (value.value.clone(), Role::Content)];
        match &value.note {
            Some(note)
                if LABEL + value.value.chars().count() + 2 + note.text.chars().count() + 2
                    <= width =>
            {
                first.push(("  ".to_owned(), Role::Content));
                if note.warning {
                    first.push((format!("{} ", glyphs.warning), Role::Attention));
                }
                first.push((note.text.clone(), Role::Attention));
                lines.push(Section::Line(first));
            }
            Some(note) => {
                lines.push(Section::Line(first));
                let marker = if note.warning {
                    format!("{} {}", glyphs.warning, note.text)
                } else {
                    note.text.clone()
                };
                for wrapped in layout::wrap(&marker, width.saturating_sub(LABEL)) {
                    lines.push(Section::Line(vec![
                        (" ".repeat(LABEL), Role::Chrome),
                        (wrapped, Role::Attention),
                    ]));
                }
            }
            None => lines.push(Section::Line(first)),
        }
    }

    if !detail.attention.is_empty() {
        lines.push(Section::Rule("attention".to_owned()));
        for item in &detail.attention {
            let wrapped = layout::wrap(&item.text, width.saturating_sub(PREFIX));
            for (index, line) in wrapped.into_iter().enumerate() {
                let head = if index == 0 {
                    format!(" {}  ", item.letter)
                } else {
                    " ".repeat(PREFIX)
                };
                lines.push(Section::Line(vec![
                    (head, Role::Attention),
                    (line, Role::Content),
                ]));
            }
        }
    }

    if !detail.paths.is_empty() {
        lines.push(Section::Rule("paths".to_owned()));
        for (kind, path) in &detail.paths {
            let room = width.saturating_sub(PREFIX);
            lines.push(Section::Line(vec![
                (format!("{kind:PREFIX$}"), Role::Chrome),
                (layout::truncate_left(path, room, glyphs), Role::Content),
            ]));
        }
    }

    if !detail.checks.is_empty() {
        lines.push(Section::Rule("worth checking".to_owned()));
        for note in &detail.checks {
            for (index, wrapped) in layout::wrap(note, width.saturating_sub(PREFIX))
                .into_iter()
                .enumerate()
            {
                let head = if index == 0 {
                    format!("{:PREFIX$}", " -")
                } else {
                    " ".repeat(PREFIX)
                };
                lines.push(Section::Line(vec![
                    (head, Role::Chrome),
                    (wrapped, Role::Content),
                ]));
            }
        }
    }

    if !detail.grants.is_empty() {
        lines.push(Section::Rule("grants".to_owned()));
        for grant in &detail.grants {
            let room = width.saturating_sub(PREFIX);
            lines.push(Section::Line(vec![
                (" ".repeat(PREFIX), Role::Chrome),
                (layout::truncate_left(grant, room, glyphs), Role::Content),
            ]));
        }
    }

    lines
}
