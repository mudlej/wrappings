use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::layout;
use crate::theme::Role;
use crate::view::{Focus, Section, View, detail, fill, footer, list, write};

pub fn two_panes(view: &View<'_>, area: Rect, buffer: &mut Buffer) {
    let snapshot = view.snapshot;
    let shape = layout::frame(area.width, snapshot.longest_name(), snapshot.needs_strip());
    let height = area.height.saturating_sub(1);
    let box_area = Rect {
        x: area.x,
        y: area.y,
        width: shape.width,
        height,
    };
    fill(buffer, area, view.style(Role::Content));
    border(view, box_area, buffer, Some(shape.list));
    pane_title(view, box_area, buffer, 1, &list_title(view));
    pane_title(view, box_area, buffer, shape.list + 2, &detail_title(view));

    let rows = height.saturating_sub(2);
    draw_list(
        view,
        buffer,
        Rect {
            x: box_area.x + 1,
            y: box_area.y + 1,
            width: shape.list,
            height: rows,
        },
    );
    draw_detail(
        view,
        buffer,
        Rect {
            x: box_area.x + shape.list + 2,
            y: box_area.y + 1,
            width: shape.detail,
            height: rows,
        },
    );
    footer::draw(view, area, buffer);
}

pub fn wanted_width(view: &View<'_>) -> u16 {
    let snapshot = view.snapshot;
    match view.focus {
        Focus::List => layout::list_preferred(snapshot.longest_name(), snapshot.needs_strip()),
        Focus::Detail => layout::DETAIL_PANE,
    }
}

pub fn one_pane(view: &View<'_>, area: Rect, buffer: &mut Buffer) {
    let width = layout::one_pane(area.width, wanted_width(view));
    let height = area.height.saturating_sub(1);
    let box_area = Rect {
        x: area.x,
        y: area.y,
        width,
        height,
    };
    fill(buffer, area, view.style(Role::Content));
    border(view, box_area, buffer, None);
    let title = match view.focus {
        Focus::List => list_title(view),
        Focus::Detail => detail_title(view),
    };
    pane_title(view, box_area, buffer, 1, &title);
    let inner = Rect {
        x: box_area.x + 1,
        y: box_area.y + 1,
        width: width.saturating_sub(2),
        height: height.saturating_sub(2),
    };
    match view.focus {
        Focus::List => draw_list(view, buffer, inner),
        Focus::Detail => draw_detail(view, buffer, inner),
    }
    footer::draw(view, area, buffer);
}

fn list_title(view: &View<'_>) -> String {
    match &view.snapshot.filter {
        Some(filter) => format!("instances /{filter}"),
        None => "instances".to_owned(),
    }
}

fn detail_title(view: &View<'_>) -> String {
    view.snapshot
        .detail()
        .map(|detail| detail.name.clone())
        .unwrap_or_else(|| "no instance".to_owned())
}

fn border(view: &View<'_>, area: Rect, buffer: &mut Buffer, divider: Option<u16>) {
    let glyphs = view.glyphs();
    let chrome = view.style(Role::Chrome);
    let right = area.x + area.width - 1;
    let bottom = area.y + area.height - 1;
    let split = divider.map(|list| area.x + list + 1);
    let edge = |x: u16| match (split, view.focus) {
        (None, _) => view.style(Role::Focus),
        (Some(at), Focus::List) if x < at => view.style(Role::Focus),
        (Some(at), Focus::Detail) if x > at => view.style(Role::Focus),
        _ => chrome,
    };
    for x in area.x..=right {
        let style = edge(x);
        write(buffer, x, area.y, glyphs.horizontal, style, 1);
        write(buffer, x, bottom, glyphs.horizontal, style, 1);
    }
    for y in area.y..=bottom {
        write(buffer, area.x, y, glyphs.vertical, edge(area.x), 1);
        write(buffer, right, y, glyphs.vertical, edge(right), 1);
    }
    write(buffer, area.x, area.y, glyphs.top_left, edge(area.x), 1);
    write(buffer, right, area.y, glyphs.top_right, edge(right), 1);
    write(buffer, area.x, bottom, glyphs.bottom_left, edge(area.x), 1);
    write(buffer, right, bottom, glyphs.bottom_right, edge(right), 1);
    if let Some(x) = split {
        for y in area.y + 1..bottom {
            write(buffer, x, y, glyphs.vertical, chrome, 1);
        }
        write(buffer, x, area.y, glyphs.tee_down, chrome, 1);
        write(buffer, x, bottom, glyphs.tee_up, chrome, 1);
    }
}

fn pane_title(view: &View<'_>, area: Rect, buffer: &mut Buffer, offset: u16, title: &str) {
    let style = view.style(Role::Chrome);
    let x = area.x + offset;
    let room = area.width.saturating_sub(offset + 2);
    let text = layout::truncate_right(&format!(" {title} "), usize::from(room), view.glyphs());
    write(buffer, x, area.y, &text, style, room);
}

fn draw_list(view: &View<'_>, buffer: &mut Buffer, area: Rect) {
    let snapshot = view.snapshot;
    if snapshot.rows.is_empty() {
        let (first, second) = if snapshot.filter.is_some() {
            ("no name matches", "esc clears the filter")
        } else {
            ("no instances yet", "press n to create one")
        };
        write(
            buffer,
            area.x + 1,
            area.y,
            first,
            view.style(Role::Content),
            area.width,
        );
        write(
            buffer,
            area.x + 1,
            area.y + 1,
            second,
            view.style(Role::Chrome),
            area.width,
        );
        return;
    }
    let columns = layout::columns(area.width, snapshot.longest_name(), snapshot.needs_strip());
    let rows = usize::from(area.height);
    let offset = view
        .list_offset
        .min(snapshot.rows.len().saturating_sub(rows));
    for (index, row) in snapshot.rows.iter().skip(offset).take(rows).enumerate() {
        let y = area.y + u16::try_from(index).unwrap_or(0);
        let selected = offset + index == snapshot.selected;
        let mut cursor = area.x;
        for (text, role) in list::row_spans(view, row, selected, columns) {
            let style = if selected {
                view.theme.selected()
            } else {
                view.style(role)
            };
            let left = area.width.saturating_sub(cursor - area.x);
            cursor = write(buffer, cursor, y, &text, style, left);
        }
        if selected {
            let left = area.width.saturating_sub(cursor - area.x);
            write(
                buffer,
                cursor,
                y,
                &" ".repeat(usize::from(left)),
                view.theme.selected(),
                left,
            );
        }
    }
    scrollbar(
        view,
        buffer,
        Rect {
            width: area.width + 1,
            ..area
        },
        snapshot.rows.len(),
        offset,
    );
}

fn draw_detail(view: &View<'_>, buffer: &mut Buffer, area: Rect) {
    let Some(detail) = view.snapshot.detail() else {
        write(
            buffer,
            area.x + 1,
            area.y,
            "nothing to show until an instance exists",
            view.style(Role::Chrome),
            area.width.saturating_sub(1),
        );
        return;
    };
    let lines = detail::lines(view, detail, area.width.saturating_sub(2));
    let rows = usize::from(area.height);
    let offset = view.detail_offset.min(lines.len().saturating_sub(rows));
    let glyphs = view.glyphs();
    let marked = thumb(lines.len(), rows, offset);
    for (index, line) in lines.iter().skip(offset).take(rows).enumerate() {
        let step = u16::try_from(index).unwrap_or(0);
        let y = area.y + step;
        match line {
            Section::Rule(title) => {
                let style = view.style(Role::Chrome);
                let under = marked.is_some_and(|(start, length)| {
                    step >= start && step < start.saturating_add(length)
                });
                let end = if under {
                    area.width.saturating_sub(1)
                } else {
                    area.width
                };
                write(buffer, area.x - 1, y, glyphs.tee_right, style, 1);
                for x in area.x..area.x + end {
                    write(buffer, x, y, glyphs.horizontal, style, 1);
                }
                write(buffer, area.x + end, y, glyphs.tee_left, style, 1);
                write(buffer, area.x, y, &format!(" {title} "), style, area.width);
            }
            Section::Line(parts) => {
                let mut cursor = area.x + 1;
                for (text, role) in parts {
                    let left = area.width.saturating_sub(cursor - area.x + 1);
                    cursor = write(buffer, cursor, y, text, view.style(*role), left);
                }
            }
        }
    }
    scrollbar(
        view,
        buffer,
        Rect {
            width: area.width + 1,
            ..area
        },
        lines.len(),
        offset,
    );
}

pub fn thumb(content: usize, viewport: usize, offset: usize) -> Option<(u16, u16)> {
    if viewport == 0 || content <= viewport {
        return None;
    }
    let track = viewport;
    let length = (viewport * track / content).max(1);
    let span = track - length;
    let reach = content - viewport;
    let start = offset.min(reach) * span / reach;
    Some((
        u16::try_from(start).unwrap_or(0),
        u16::try_from(length).unwrap_or(1),
    ))
}

fn scrollbar(view: &View<'_>, buffer: &mut Buffer, area: Rect, content: usize, offset: usize) {
    let rows = usize::from(area.height);
    let Some((start, length)) = thumb(content, rows, offset) else {
        return;
    };
    let x = area.x + area.width - 1;
    for step in start..start.saturating_add(length) {
        write(
            buffer,
            x,
            area.y + step,
            view.glyphs().scroll_thumb,
            view.style(Role::Chrome),
            1,
        );
    }
}
