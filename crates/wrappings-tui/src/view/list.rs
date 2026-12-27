use crate::layout::{self, Columns};
use crate::model::InstanceRow;
use crate::theme::Role;
use crate::view::{View, footer};

pub fn row_spans(
    view: &View<'_>,
    row: &InstanceRow,
    selected: bool,
    columns: Columns,
) -> Vec<(String, Role)> {
    let glyphs = view.glyphs();
    let mut spans = Vec::new();
    spans.push((" ".to_owned(), Role::Content));
    spans.push((
        if selected {
            glyphs.caret.to_owned()
        } else {
            " ".to_owned()
        },
        Role::Content,
    ));
    let (mark, role) = if row.running {
        (glyphs.dot.to_owned(), Role::Active)
    } else if row.starting {
        let spinner = footer::SPINNER[view.snapshot.spinner % footer::SPINNER.len()];
        (spinner.to_string(), Role::Attention)
    } else {
        (" ".to_owned(), Role::Content)
    };
    spans.push((mark, role));
    spans.push((" ".to_owned(), Role::Content));

    let name = layout::truncate_right(&row.name, usize::from(columns.name), glyphs);
    let padding = usize::from(columns.name).saturating_sub(name.chars().count());
    spans.push((name, Role::Content));
    spans.push((" ".repeat(padding), Role::Content));

    if columns.strip {
        spans.push((" ".to_owned(), Role::Content));
        let cells = row.alerts.cells();
        for (index, cell) in cells.iter().enumerate() {
            if index > 0 {
                spans.push((" ".to_owned(), Role::Content));
            }
            match cell {
                Some(letter) => spans.push((letter.to_string(), Role::Attention)),
                None => spans.push((" ".to_owned(), Role::Content)),
            }
        }
    }
    spans.push((" ".to_owned(), Role::Content));
    spans
}
