use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::layout::{self, Arrangement};
use crate::model::Snapshot;
use crate::theme::{Glyphs, Role, Theme};
use crate::view::modal::Modal;

pub mod detail;
pub mod footer;
pub mod frame;
pub mod list;
pub mod modal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Detail,
}

#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    pub snapshot: &'a Snapshot,
    pub theme: Theme,
    pub focus: Focus,
    pub list_offset: usize,
    pub detail_offset: usize,
    pub modal: Option<&'a Modal>,
}

impl<'a> View<'a> {
    pub fn new(snapshot: &'a Snapshot, theme: Theme, focus: Focus) -> Self {
        Self {
            snapshot,
            theme,
            focus,
            list_offset: 0,
            detail_offset: 0,
            modal: None,
        }
    }
}

impl View<'_> {
    pub fn glyphs(&self) -> Glyphs {
        self.theme.glyphs()
    }

    pub fn style(&self, role: Role) -> Style {
        self.theme.style(role)
    }
}

pub fn draw(view: &View<'_>, area: Rect, buffer: &mut Buffer) {
    match layout::arrangement(area.width, area.height) {
        Arrangement::TooSmall => {
            too_small(view, area, buffer);
            return;
        }
        Arrangement::OnePane => frame::one_pane(view, area, buffer),
        Arrangement::TwoPanes => frame::two_panes(view, area, buffer),
    }
    if let Some(open) = view.modal {
        modal::draw(view, open, area, buffer);
    }
}

fn too_small(view: &View<'_>, area: Rect, buffer: &mut Buffer) {
    let lines = [
        format!(
            "wrappings needs at least {} by {}.",
            layout::MIN_WIDTH,
            layout::MIN_HEIGHT
        ),
        format!("This terminal is {} by {}.", area.width, area.height),
    ];
    for (index, line) in lines.iter().enumerate() {
        let y = area.y + u16::try_from(index).unwrap_or(0);
        if y >= area.y + area.height {
            break;
        }
        write(
            buffer,
            area.x,
            y,
            line,
            view.style(Role::Content),
            area.width,
        );
    }
}

pub fn write(buffer: &mut Buffer, x: u16, y: u16, text: &str, style: Style, limit: u16) -> u16 {
    if limit == 0 || x >= buffer.area.right() || y >= buffer.area.bottom() {
        return x;
    }
    let (cursor, _) = buffer.set_stringn(x, y, text, usize::from(limit), style);
    cursor
}

pub fn fill(buffer: &mut Buffer, area: Rect, style: Style) {
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            buffer[(x, y)].set_symbol(" ").set_style(style);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    Rule(String),
    Line(Vec<(String, Role)>),
}
