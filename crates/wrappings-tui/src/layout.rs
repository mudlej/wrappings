use unicode_width::UnicodeWidthStr;

use crate::theme::Glyphs;

pub const PAD: u16 = 1;
pub const CARET: u16 = 1;
pub const DOT: u16 = 1;
pub const AFTER_DOT: u16 = 1;
pub const SEPARATOR: u16 = 1;
pub const STRIP: u16 = 9;

pub const LIST_MIN: u16 = 26;
pub const DETAIL_MIN: u16 = 46;
pub const DETAIL_MEASURE: u16 = 64;
pub const TWO_PANE_MIN: u16 = 1 + LIST_MIN + 1 + DETAIL_MIN + 1;
pub const MIN_WIDTH: u16 = 50;
pub const MIN_HEIGHT: u16 = 10;
pub const LIST_SHARE: u16 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrangement {
    TooSmall,
    OnePane,
    TwoPanes,
}

pub fn arrangement(width: u16, height: u16) -> Arrangement {
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        return Arrangement::TooSmall;
    }
    if width < TWO_PANE_MIN {
        return Arrangement::OnePane;
    }
    Arrangement::TwoPanes
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    pub name: u16,
    pub strip: bool,
}

pub fn fixed_columns(strip: bool) -> u16 {
    PAD + CARET + DOT + AFTER_DOT + PAD + if strip { SEPARATOR + STRIP } else { 0 }
}

pub fn list_preferred(longest: u16, strip: bool) -> u16 {
    fixed_columns(strip).saturating_add(longest).max(LIST_MIN)
}

pub fn columns(inner: u16, longest: u16, strip: bool) -> Columns {
    let fixed = fixed_columns(strip);
    let available = inner.saturating_sub(fixed);
    Columns {
        name: longest.min(available),
        strip,
    }
}

pub fn list_inner(frame: u16, longest: u16, strip: bool) -> u16 {
    let preferred = list_preferred(longest, strip);
    let cap = frame.saturating_mul(LIST_SHARE) / 100;
    preferred.clamp(LIST_MIN, cap.max(LIST_MIN))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub width: u16,
    pub list: u16,
    pub detail: u16,
}

pub fn frame(width: u16, longest: u16, strip: bool) -> Frame {
    let list = list_inner(width, longest, strip);
    let rest = width.saturating_sub(3 + list);
    let detail = rest.min(DETAIL_MEASURE + 2 * PAD);
    Frame {
        width: 1 + list + 1 + detail + 1,
        list,
        detail,
    }
}

pub const DETAIL_PANE: u16 = DETAIL_MEASURE + 2 * PAD;

pub fn one_pane(width: u16, wanted: u16) -> u16 {
    width.min(wanted.saturating_add(2))
}

pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn head(text: &str, width: usize) -> String {
    let mut kept = String::new();
    let mut used = 0;
    for letter in text.chars() {
        let step = display_width(letter.encode_utf8(&mut [0u8; 4]));
        if used + step > width {
            break;
        }
        used += step;
        kept.push(letter);
    }
    kept
}

fn tail(text: &str, width: usize) -> String {
    let mut kept = String::new();
    let mut used = 0;
    for letter in text.chars().rev() {
        let step = display_width(letter.encode_utf8(&mut [0u8; 4]));
        if used + step > width {
            break;
        }
        used += step;
        kept.insert(0, letter);
    }
    kept
}

pub fn truncate_right(text: &str, width: usize, glyphs: Glyphs) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }
    let ellipsis = glyphs.ellipsis_width();
    if width <= ellipsis {
        return head(text, width);
    }
    format!("{}{}", head(text, width - ellipsis), glyphs.ellipsis)
}

pub fn truncate_left(text: &str, width: usize, glyphs: Glyphs) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }
    let ellipsis = glyphs.ellipsis_width();
    if width <= ellipsis {
        return tail(text, width);
    }
    format!("{}{}", glyphs.ellipsis, tail(text, width - ellipsis))
}

pub fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_owned()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let extra = if current.is_empty() {
            display_width(word)
        } else {
            display_width(word) + 1
        };
        if !current.is_empty() && display_width(&current) + extra > width {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        while display_width(&current) > width {
            let first = head(&current, width);
            let rest: String = current.chars().skip(first.chars().count()).collect();
            lines.push(first);
            current = rest;
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}
