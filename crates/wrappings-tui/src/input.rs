use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

pub const ACTIONS: [(char, &str, &str); 13] = [
    ('e', "edit", "edit this instance in your editor"),
    ('r', "run", "run it"),
    ('s', "stop", "stop it"),
    ('n', "new", "create a new instance"),
    ('x', "delete", "delete it and everything it owns"),
    ('l', "launchers", "the launchers menu"),
    ('b', "bus", "audit its bus traffic, which launches it again"),
    ('t', "presets", "the presets menu"),
    ('c', "clear", "clear the document grants it accumulated"),
    (
        'm',
        "migrate",
        "adopt what an existing bubblejail setup holds",
    ),
    ('R', "reread", "read everything again"),
    ('?', "keys", "this list"),
    ('q', "quit", "leave, running instances keep running"),
];

pub fn word_of(key: char) -> &'static str {
    ACTIONS
        .iter()
        .find(|(letter, _, _)| *letter == key)
        .map_or("", |(_, word, _)| *word)
}

pub const NAVIGATION: [(char, &str); 4] =
    [('j', "down"), ('k', "up"), ('g', "first"), ('G', "last")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Filter,
    Menu,
    Confirm,
    Typing,
    Reading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Ignored,
    Quit,
    Refresh,
    Help,
    Edit,
    Run,
    Stop,
    Create,
    Delete,
    Launchers,
    Bus,
    Presets,
    ClearGrants,
    Migrate,
    Up,
    Down,
    Top,
    Bottom,
    PageUp,
    PageDown,
    ToggleFocus,
    FocusList,
    FocusDetail,
    StartFilter,
    Push(char),
    Erase,
    Submit,
    Cancel,
    Yes,
    No,
}

pub fn action(mode: Mode, key: KeyEvent) -> Action {
    if key.kind == KeyEventKind::Release {
        return Action::Ignored;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('c') => Action::Cancel,
            _ => Action::Ignored,
        };
    }
    match mode {
        Mode::Normal => normal(key),
        Mode::Filter => typing(key, Action::Cancel),
        Mode::Typing => typing(key, Action::Cancel),
        Mode::Menu => menu(key),
        Mode::Confirm => confirm(key),
        Mode::Reading => reading(key),
    }
}

fn normal(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Char('q') => Action::Quit,
        KeyCode::Char('R') => Action::Refresh,
        KeyCode::Char('?') => Action::Help,
        KeyCode::Char('e') => Action::Edit,
        KeyCode::Char('r') => Action::Run,
        KeyCode::Char('s') => Action::Stop,
        KeyCode::Char('n') => Action::Create,
        KeyCode::Char('x') => Action::Delete,
        KeyCode::Char('l') => Action::Launchers,
        KeyCode::Char('b') => Action::Bus,
        KeyCode::Char('t') => Action::Presets,
        KeyCode::Char('c') => Action::ClearGrants,
        KeyCode::Char('m') => Action::Migrate,
        KeyCode::Char('/') => Action::StartFilter,
        KeyCode::Esc => Action::Cancel,
        _ => motion(key),
    }
}

fn motion(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => Action::Down,
        KeyCode::Char('k') | KeyCode::Up => Action::Up,
        KeyCode::Char('g') | KeyCode::Home => Action::Top,
        KeyCode::Char('G') | KeyCode::End => Action::Bottom,
        KeyCode::PageUp => Action::PageUp,
        KeyCode::PageDown => Action::PageDown,
        KeyCode::Tab | KeyCode::BackTab => Action::ToggleFocus,
        KeyCode::Left => Action::FocusList,
        KeyCode::Right => Action::FocusDetail,
        _ => Action::Ignored,
    }
}

fn typing(key: KeyEvent, escape: Action) -> Action {
    match key.code {
        KeyCode::Char(letter) => Action::Push(letter),
        KeyCode::Backspace => Action::Erase,
        KeyCode::Enter => Action::Submit,
        KeyCode::Esc => escape,
        _ => Action::Ignored,
    }
}

fn menu(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Enter => Action::Submit,
        KeyCode::Esc => Action::Cancel,
        _ => motion(key),
    }
}

fn confirm(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Char('y') => Action::Yes,
        KeyCode::Char('n') | KeyCode::Esc => Action::No,
        _ => Action::Ignored,
    }
}

fn reading(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => Action::Cancel,
        KeyCode::Enter => Action::Submit,
        _ => motion(key),
    }
}
