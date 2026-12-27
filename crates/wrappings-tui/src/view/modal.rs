use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::input::ACTIONS;
use crate::layout;
use crate::model::Alerts;
use crate::theme::Role;
use crate::view::{View, fill, frame, write};
use crate::work::Job;

pub const MARGIN: u16 = 4;
pub const WIDEST: u16 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub job: Option<Job>,
    pub confirm: Option<String>,
}

impl Row {
    pub fn new(text: impl Into<String>, job: Option<Job>) -> Self {
        Self {
            text: text.into(),
            job,
            confirm: None,
        }
    }

    pub fn asking(text: impl Into<String>, job: Job, question: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            job: Some(job),
            confirm: Some(question.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modal {
    Help {
        offset: usize,
    },
    Confirm {
        title: String,
        lines: Vec<String>,
        danger: bool,
        then: Job,
    },
    Delete {
        name: String,
        home: String,
        size: Option<u64>,
        last: Option<String>,
        typed: String,
    },
    Menu {
        title: String,
        rows: Vec<Row>,
        selected: usize,
    },
    Report {
        title: String,
        lines: Vec<String>,
        offset: usize,
        then: Option<Job>,
    },
    Create {
        typed: String,
        presets: Vec<String>,
        selected: usize,
        naming: bool,
    },
}

impl Modal {
    pub fn offset(&self) -> usize {
        match self {
            Self::Help { offset } | Self::Report { offset, .. } => *offset,
            _ => 0,
        }
    }

    pub fn scroll(&mut self, to: usize) {
        match self {
            Self::Help { offset } | Self::Report { offset, .. } => *offset = to,
            _ => {}
        }
    }

    pub fn scrollable(&self) -> bool {
        matches!(self, Self::Help { .. } | Self::Report { .. })
    }

    pub fn title(&self) -> String {
        match self {
            Self::Help { .. } => "keys".to_owned(),
            Self::Confirm { title, .. } => title.clone(),
            Self::Delete { name, .. } => format!("delete {name}"),
            Self::Menu { title, .. } => title.clone(),
            Self::Report { title, .. } => title.clone(),
            Self::Create { .. } => "new instance".to_owned(),
        }
    }

    pub fn danger(&self) -> bool {
        match self {
            Self::Confirm { danger, .. } => *danger,
            Self::Delete { .. } => true,
            _ => false,
        }
    }
}

fn hanging(line: &str) -> usize {
    let mut letters = line.chars();
    let Some(first) = letters.next() else {
        return 0;
    };
    if first == ' ' {
        return 0;
    }
    let spaces = letters.take_while(|letter| *letter == ' ').count();
    if spaces == 0 { 0 } else { 1 + spaces }
}

pub fn laid_out(lines: Vec<(String, Role)>, width: usize) -> Vec<(String, Role)> {
    let mut out = Vec::new();
    for (line, role) in lines {
        if line.is_empty() || layout::display_width(&line) <= width {
            out.push((line, role));
            continue;
        }
        let indent = hanging(&line);
        let prefix: String = line.chars().take(indent).collect();
        let rest: String = line.chars().skip(indent).collect();
        for (index, wrapped) in layout::wrap(&rest, width.saturating_sub(indent))
            .into_iter()
            .enumerate()
        {
            let head = if index == 0 {
                prefix.clone()
            } else {
                " ".repeat(indent)
            };
            out.push((format!("{head}{wrapped}"), role));
        }
    }
    out
}

pub fn body(view: &View<'_>, modal: &Modal, width: usize) -> Vec<(String, Role)> {
    match modal {
        Modal::Help { .. } => help(),
        Modal::Confirm { lines, .. } => {
            let mut out: Vec<(String, Role)> = lines
                .iter()
                .flat_map(|line| layout::wrap(line, width))
                .map(|line| (line, Role::Content))
                .collect();
            out.push((String::new(), Role::Content));
            out.push(("y or n".to_owned(), Role::Chrome));
            out
        }
        Modal::Delete {
            home,
            size,
            last,
            typed,
            ..
        } => {
            let mut out = vec![(
                layout::truncate_left(home, width, view.glyphs()),
                Role::Content,
            )];
            let measured = match size {
                Some(bytes) => crate::work::size_words(*bytes),
                None => "measuring".to_owned(),
            };
            let when = last.clone().unwrap_or_else(|| "never run".to_owned());
            out.push((format!("{measured}, {when}"), Role::Content));
            out.push((String::new(), Role::Content));
            out.push(("this cannot be undone".to_owned(), Role::Danger));
            out.push((
                format!("type the name to confirm:  {typed}_"),
                Role::Content,
            ));
            out
        }
        Modal::Menu { rows, selected, .. } => {
            let mut out = Vec::new();
            if rows.is_empty() {
                out.push(("there is nothing here".to_owned(), Role::Content));
                return out;
            }
            for (index, row) in rows.iter().enumerate() {
                let caret = if index == *selected {
                    view.glyphs().caret
                } else {
                    " "
                };
                let role = if row.job.is_some() {
                    Role::Content
                } else {
                    Role::Chrome
                };
                out.push((format!("{caret} {}", row.text), role));
            }
            out.push((String::new(), Role::Content));
            out.push(("enter to choose, esc to close".to_owned(), Role::Chrome));
            out
        }
        Modal::Report { lines, then, .. } => {
            let mut out: Vec<(String, Role)> = lines
                .iter()
                .flat_map(|line| layout::wrap(line, width))
                .map(|line| (line, Role::Content))
                .collect();
            if then.is_some() {
                out.push((String::new(), Role::Content));
                out.push((
                    "enter, run it again and show the raw log".to_owned(),
                    Role::Chrome,
                ));
            }
            out
        }
        Modal::Create {
            typed,
            presets,
            selected,
            naming,
        } => {
            let mut out = vec![(format!("name:  {typed}{}", cursor(*naming)), Role::Content)];
            out.push((String::new(), Role::Content));
            if presets.is_empty() {
                out.push(("no preset is installed yet".to_owned(), Role::Content));
                out.push((String::new(), Role::Content));
                out.push((
                    "enter, install the built in presets".to_owned(),
                    Role::Chrome,
                ));
                return out;
            }
            out.push(("preset:".to_owned(), Role::Chrome));
            for (index, preset) in presets.iter().enumerate() {
                let caret = if index == *selected && !naming {
                    view.glyphs().caret
                } else {
                    " "
                };
                out.push((format!("{caret} {preset}"), Role::Content));
            }
            out
        }
    }
}

fn cursor(naming: bool) -> &'static str {
    if naming { "_" } else { "" }
}

fn help() -> Vec<(String, Role)> {
    let mut out = Vec::new();
    for (key, _, what) in ACTIONS {
        out.push((format!("{key}  {what}"), Role::Content));
    }
    out.push((String::new(), Role::Content));
    out.push((
        "j k g G page tab arrows  move, and / filters by name".to_owned(),
        Role::Chrome,
    ));
    out.push((String::new(), Role::Content));
    for (letter, what) in Alerts::LETTERS.iter().zip(Alerts::MEANINGS) {
        out.push((format!("{letter}  {what}"), Role::Attention));
    }
    out
}

fn behind(view: &View<'_>, area: Rect) -> u16 {
    let snapshot = view.snapshot;
    match layout::arrangement(area.width, area.height) {
        layout::Arrangement::TwoPanes => {
            layout::frame(area.width, snapshot.longest_name(), snapshot.needs_strip()).width
        }
        _ => layout::one_pane(area.width, crate::view::frame::wanted_width(view)),
    }
}

pub fn draw(view: &View<'_>, modal: &Modal, area: Rect, buffer: &mut Buffer) {
    let band = behind(view, area);
    let room = band.saturating_sub(MARGIN * 2);
    let width = room.min(WIDEST).max(layout::MIN_WIDTH.min(room));
    let text_width = usize::from(width.saturating_sub(4));
    let lines = laid_out(body(view, modal, text_width), text_width);
    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(4)
        .min(area.height);
    let x = area.x + (band.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let box_area = Rect {
        x,
        y,
        width,
        height,
    };
    fill(
        buffer,
        Rect {
            x: area.x,
            y,
            width: band,
            height,
        },
        view.style(Role::Content),
    );
    for row in y..y + height {
        write(
            buffer,
            area.x,
            row,
            view.glyphs().vertical,
            view.style(Role::Chrome),
            1,
        );
        write(
            buffer,
            area.x + band - 1,
            row,
            view.glyphs().vertical,
            view.style(Role::Chrome),
            1,
        );
    }
    fill(buffer, box_area, view.style(Role::Content));
    let role = if modal.danger() {
        Role::Danger
    } else {
        Role::Focus
    };
    let glyphs = view.glyphs();
    let style = view.style(role);
    let right = x + width - 1;
    let bottom = y + height - 1;
    for column in x..=right {
        write(buffer, column, y, glyphs.horizontal, style, 1);
        write(buffer, column, bottom, glyphs.horizontal, style, 1);
    }
    for row in y..=bottom {
        write(buffer, x, row, glyphs.vertical, style, 1);
        write(buffer, right, row, glyphs.vertical, style, 1);
    }
    write(buffer, x, y, glyphs.top_left, style, 1);
    write(buffer, right, y, glyphs.top_right, style, 1);
    write(buffer, x, bottom, glyphs.bottom_left, style, 1);
    write(buffer, right, bottom, glyphs.bottom_right, style, 1);
    let title = layout::truncate_right(
        &format!(" {} ", modal.title()),
        usize::from(width.saturating_sub(4)),
        glyphs,
    );
    write(buffer, x + 1, y, &title, style, width.saturating_sub(2));
    let rows = usize::from(height.saturating_sub(3));
    let offset = modal.offset().min(lines.len().saturating_sub(rows));
    for (index, (line, role)) in lines.iter().skip(offset).take(rows).enumerate() {
        let row = y + 2 + u16::try_from(index).unwrap_or(0);
        if row >= bottom {
            break;
        }
        write(
            buffer,
            x + 2,
            row,
            line,
            view.style(*role),
            width.saturating_sub(4),
        );
    }
    if let Some((start, length)) = frame::thumb(lines.len(), rows, offset) {
        for step in start..start.saturating_add(length) {
            write(buffer, right, y + 2 + step, glyphs.scroll_thumb, style, 1);
        }
    }
}
