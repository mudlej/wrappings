use std::fmt;

pub const DESKTOP_ENTRY: &str = "Desktop Entry";
pub const ACTION_PREFIX: &str = "Desktop Action ";
pub const RESERVED: &[char] = &[
    ' ', '\t', '\n', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(', ')',
    '`',
];
pub const FILE_CODES: &[char] = &['U', 'F', 'u', 'f'];
pub const PASSED_TO_APPLICATION: &[char] = &['i', 'c', 'k'];
pub const DEPRECATED_CODES: &[char] = &['d', 'D', 'n', 'N', 'v', 'm'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryError {
    pub line: usize,
    pub reason: String,
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, {}", self.line, self.reason)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub name: String,
    pub locale: Option<String>,
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.locale {
            Some(locale) => write!(f, "{}[{locale}]", self.name),
            None => f.write_str(&self.name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Verbatim(String),
    Group {
        name: String,
        raw: String,
    },
    Pair {
        key: Key,
        value: String,
        raw: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    lines: Vec<Line>,
    trailing_newline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keys {
    DesktopEntry,
    Associations,
}

impl Entry {
    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            trailing_newline: true,
        }
    }

    pub fn parse(text: &str) -> Result<Self, EntryError> {
        Self::parse_with(text, Keys::DesktopEntry)
    }

    pub fn parse_associations(text: &str) -> Result<Self, EntryError> {
        Self::parse_with(text, Keys::Associations)
    }

    pub fn parse_with(text: &str, keys: Keys) -> Result<Self, EntryError> {
        let trailing_newline = text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        let mut lines = Vec::new();
        let mut groups: Vec<String> = Vec::new();
        let mut open = false;
        for (index, raw) in body.split('\n').enumerate() {
            let number = index + 1;
            if text.is_empty() {
                break;
            }
            let trimmed = raw.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                lines.push(Line::Verbatim(raw.to_owned()));
                continue;
            }
            if raw.starts_with('[') {
                let name = group_name(raw, number)?;
                if groups.contains(&name) {
                    return Err(EntryError {
                        line: number,
                        reason: format!("the group {name} appears twice"),
                    });
                }
                groups.push(name.clone());
                open = true;
                lines.push(Line::Group {
                    name,
                    raw: raw.to_owned(),
                });
                continue;
            }
            let Some((left, right)) = raw.split_once('=') else {
                return Err(EntryError {
                    line: number,
                    reason: "expected a group header, a comment or a key and a value".to_owned(),
                });
            };
            if !open {
                return Err(EntryError {
                    line: number,
                    reason: "a key and a value before any group header".to_owned(),
                });
            }
            let key = parse_key(left.trim_end(), number, keys)?;
            lines.push(Line::Pair {
                key,
                value: right.trim_start().to_owned(),
                raw: raw.to_owned(),
            });
        }
        Ok(Self {
            lines,
            trailing_newline,
        })
    }

    pub fn render(&self) -> String {
        let mut text = String::new();
        for (index, line) in self.lines.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(match line {
                Line::Verbatim(raw) | Line::Group { raw, .. } | Line::Pair { raw, .. } => raw,
            });
        }
        if self.trailing_newline {
            text.push('\n');
        }
        text
    }

    pub fn groups(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter_map(|line| match line {
                Line::Group { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn action_groups(&self) -> Vec<String> {
        self.groups()
            .into_iter()
            .filter(|name| name.starts_with(ACTION_PREFIX))
            .map(str::to_owned)
            .collect()
    }

    pub fn has_group(&self, group: &str) -> bool {
        self.groups().contains(&group)
    }

    pub fn value(&self, group: &str, key: &str) -> Option<&str> {
        self.position(group, key)
            .map(|index| match &self.lines[index] {
                Line::Pair { value, .. } => value.as_str(),
                _ => "",
            })
    }

    pub fn unescaped(&self, group: &str, key: &str) -> Option<String> {
        self.value(group, key).map(unescape_value)
    }

    pub fn list(&self, group: &str, key: &str) -> Vec<String> {
        let Some(value) = self.unescaped(group, key) else {
            return Vec::new();
        };
        split_list(&value)
    }

    pub fn keys(&self, group: &str) -> Vec<Key> {
        let mut inside = false;
        let mut found = Vec::new();
        for line in &self.lines {
            match line {
                Line::Group { name, .. } => inside = name == group,
                Line::Pair { key, .. } if inside => found.push(key.clone()),
                _ => {}
            }
        }
        found
    }

    pub fn set(&mut self, group: &str, key: &str, value: &str) {
        let raw = format!("{key}={value}");
        match self.position(group, key) {
            Some(index) => {
                self.lines[index] = Line::Pair {
                    key: Key {
                        name: key.to_owned(),
                        locale: None,
                    },
                    value: value.to_owned(),
                    raw,
                };
            }
            None => {
                let line = Line::Pair {
                    key: Key {
                        name: key.to_owned(),
                        locale: None,
                    },
                    value: value.to_owned(),
                    raw,
                };
                match self.end_of(group) {
                    Some(index) => self.lines.insert(index, line),
                    None => {
                        self.lines.push(Line::Group {
                            name: group.to_owned(),
                            raw: format!("[{group}]"),
                        });
                        self.lines.push(line);
                    }
                }
            }
        }
    }

    pub fn remove(&mut self, group: &str, key: &str) -> usize {
        let mut inside = false;
        let mut removed = 0;
        self.lines.retain(|line| match line {
            Line::Group { name, .. } => {
                inside = name == group;
                true
            }
            Line::Pair { key: held, .. } if inside && held.name == key => {
                removed += 1;
                false
            }
            _ => true,
        });
        removed
    }

    fn position(&self, group: &str, key: &str) -> Option<usize> {
        let (name, locale) = split_key(key);
        let mut inside = false;
        for (index, line) in self.lines.iter().enumerate() {
            match line {
                Line::Group { name: held, .. } => inside = held == group,
                Line::Pair { key: held, .. }
                    if inside && held.name == name && held.locale.as_deref() == locale =>
                {
                    return Some(index);
                }
                _ => {}
            }
        }
        None
    }

    fn end_of(&self, group: &str) -> Option<usize> {
        let start = self.lines.iter().position(|line| match line {
            Line::Group { name, .. } => name == group,
            _ => false,
        })?;
        let mut end = self.lines.len();
        for (index, line) in self.lines.iter().enumerate().skip(start + 1) {
            if matches!(line, Line::Group { .. }) {
                end = index;
                break;
            }
        }
        while end > start + 1 && matches!(self.lines.get(end - 1), Some(Line::Verbatim(_))) {
            end -= 1;
        }
        Some(end)
    }
}

fn split_key(key: &str) -> (&str, Option<&str>) {
    match key.split_once('[') {
        Some((name, rest)) => (name, rest.strip_suffix(']')),
        None => (key, None),
    }
}

fn group_name(raw: &str, line: usize) -> Result<String, EntryError> {
    let inner = raw
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    let Some(name) = inner else {
        return Err(EntryError {
            line,
            reason: "a group header must end with a closing bracket".to_owned(),
        });
    };
    if name.is_empty() || name.chars().any(|c| c.is_control() || c == '[' || c == ']') {
        return Err(EntryError {
            line,
            reason: "a group name may not be empty or contain brackets or control characters"
                .to_owned(),
        });
    }
    Ok(name.to_owned())
}

fn parse_key(text: &str, line: usize, rule: Keys) -> Result<Key, EntryError> {
    let (name, locale) = match text.split_once('[') {
        Some((name, rest)) => match rest.strip_suffix(']') {
            Some(locale) => (name, Some(locale.to_owned())),
            None => {
                return Err(EntryError {
                    line,
                    reason: "a localised key must end with a closing bracket".to_owned(),
                });
            }
        },
        None => (text, None),
    };
    let allowed = |byte: u8| match rule {
        Keys::DesktopEntry => byte.is_ascii_alphanumeric() || byte == b'-',
        Keys::Associations => !byte.is_ascii_whitespace() && !byte.is_ascii_control(),
    };
    if name.is_empty() || !name.bytes().all(allowed) {
        return Err(EntryError {
            line,
            reason: format!("{name} is not a key name"),
        });
    }
    Ok(Key {
        name: name.to_owned(),
        locale,
    })
}

pub fn unescape_value(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            text.push(character);
            continue;
        }
        match characters.next() {
            Some('s') => text.push(' '),
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('r') => text.push('\r'),
            Some('\\') => text.push('\\'),
            Some(other) => {
                text.push('\\');
                text.push(other);
            }
            None => text.push('\\'),
        }
    }
    text
}

pub fn escape_value(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\t' => text.push_str("\\t"),
            '\r' => text.push_str("\\r"),
            other => text.push(other),
        }
    }
    text
}

pub fn split_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' if characters.peek() == Some(&';') => {
                characters.next();
                current.push(';');
            }
            ';' => items.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        items.push(current);
    }
    items
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecError {
    UnterminatedQuote,
    Empty,
    UnknownFieldCode(char),
    TrailingPercent,
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnterminatedQuote => f.write_str("a quoted argument is not closed"),
            Self::Empty => f.write_str("the command line is empty"),
            Self::UnknownFieldCode(code) => write!(f, "%{code} is not a field code"),
            Self::TrailingPercent => f.write_str("the command line ends in a percent sign"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    Field(char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    pub pieces: Vec<Piece>,
}

impl Arg {
    pub fn text(literal: &str) -> Self {
        Self {
            pieces: vec![Piece::Text(literal.to_owned())],
        }
    }

    pub fn field(code: char) -> Self {
        Self {
            pieces: vec![Piece::Field(code)],
        }
    }

    pub fn is_field(&self) -> bool {
        matches!(self.pieces.as_slice(), [Piece::Field(_)])
    }

    pub fn literal(&self) -> Option<&str> {
        match self.pieces.as_slice() {
            [Piece::Text(text)] => Some(text),
            _ => None,
        }
    }

    pub fn codes(&self) -> Vec<char> {
        self.pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Field(code) => Some(*code),
                Piece::Text(_) => None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exec {
    pub args: Vec<Arg>,
}

impl Exec {
    pub fn parse(command: &str) -> Result<Self, ExecError> {
        let mut args = Vec::new();
        let mut characters = command.chars().peekable();
        loop {
            while characters.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
                characters.next();
            }
            if characters.peek().is_none() {
                break;
            }
            args.push(parse_arg(&mut characters)?);
        }
        if args.is_empty() {
            return Err(ExecError::Empty);
        }
        Ok(Self { args })
    }

    pub fn codes(&self) -> Vec<char> {
        self.args.iter().flat_map(Arg::codes).collect()
    }

    pub fn file_codes(&self) -> Vec<char> {
        self.codes()
            .into_iter()
            .filter(|code| FILE_CODES.contains(code))
            .collect()
    }

    pub fn best_file_code(&self) -> Option<char> {
        let held = self.file_codes();
        FILE_CODES.iter().find(|code| held.contains(code)).copied()
    }

    pub fn program(&self) -> Option<&Arg> {
        self.args.first()
    }

    pub fn flags(&self) -> Vec<String> {
        self.args
            .iter()
            .skip(1)
            .filter(|arg| !arg.is_field())
            .filter_map(|arg| arg.literal().map(str::to_owned))
            .collect()
    }

    pub fn text(&self) -> String {
        self.args
            .iter()
            .map(render_arg)
            .collect::<Vec<String>>()
            .join(" ")
    }

    pub fn render(&self) -> String {
        escape_value(&self.text())
    }
}

fn parse_arg(characters: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<Arg, ExecError> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut text = String::new();
    let mut quoted = false;
    loop {
        let Some(character) = characters.next() else {
            if quoted {
                return Err(ExecError::UnterminatedQuote);
            }
            break;
        };
        match character {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => break,
            '\\' if quoted => match characters.next() {
                Some(escaped @ ('"' | '`' | '$' | '\\')) => text.push(escaped),
                Some(other) => {
                    text.push('\\');
                    text.push(other);
                }
                None => return Err(ExecError::UnterminatedQuote),
            },
            '\\' => match characters.next() {
                Some(escaped) => text.push(escaped),
                None => text.push('\\'),
            },
            '%' => match characters.next() {
                Some('%') => text.push('%'),
                Some(code) if is_field_code(code) => {
                    if !text.is_empty() {
                        pieces.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(Piece::Field(code));
                }
                Some(code) => return Err(ExecError::UnknownFieldCode(code)),
                None => return Err(ExecError::TrailingPercent),
            },
            other => text.push(other),
        }
    }
    if !text.is_empty() || pieces.is_empty() {
        pieces.push(Piece::Text(text));
    }
    Ok(Arg { pieces })
}

fn is_field_code(code: char) -> bool {
    FILE_CODES.contains(&code)
        || PASSED_TO_APPLICATION.contains(&code)
        || DEPRECATED_CODES.contains(&code)
}

fn render_arg(arg: &Arg) -> String {
    let mut plain = String::new();
    for piece in &arg.pieces {
        match piece {
            Piece::Text(text) => plain.push_str(&text.replace('%', "%%")),
            Piece::Field(code) => {
                plain.push('%');
                plain.push(*code);
            }
        }
    }
    if arg.is_field() || !plain.chars().any(|c| RESERVED.contains(&c)) {
        return plain;
    }
    let mut quoted = String::from("\"");
    for character in plain.chars() {
        if matches!(character, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}
