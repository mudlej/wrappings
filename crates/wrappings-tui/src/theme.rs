use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub colour: bool,
    pub unicode: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            colour: true,
            unicode: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Chrome,
    Content,
    Attention,
    Danger,
    Active,
    Focus,
}

impl Theme {
    pub fn from_env(
        no_colour_flag: bool,
        ascii_flag: bool,
        get: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let term = get("TERM").unwrap_or_default();
        let colour = !no_colour_flag && get("NO_COLOR").is_none() && term != "dumb";
        let unicode = !ascii_flag
            && ["LC_ALL", "LC_CTYPE", "LANG"]
                .iter()
                .filter_map(|name| get(name))
                .find(|value| !value.is_empty())
                .is_some_and(|value| value.to_ascii_uppercase().contains("UTF-8"));
        Self { colour, unicode }
    }

    pub fn style(self, role: Role) -> Style {
        if !self.colour {
            return Style::default();
        }
        match role {
            Role::Chrome => Style::default().fg(Color::DarkGray),
            Role::Content => Style::default(),
            Role::Attention => Style::default().fg(Color::Yellow),
            Role::Danger => Style::default().fg(Color::Red),
            Role::Active => Style::default().fg(Color::Green),
            Role::Focus => Style::default().fg(Color::Cyan),
        }
    }

    pub fn selected(self) -> Style {
        Style::default().add_modifier(Modifier::REVERSED)
    }

    pub fn glyphs(self) -> Glyphs {
        if self.unicode {
            Glyphs::UNICODE
        } else {
            Glyphs::ASCII
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyphs {
    pub caret: &'static str,
    pub dot: &'static str,
    pub ellipsis: &'static str,
    pub warning: &'static str,
    pub top_left: &'static str,
    pub top_right: &'static str,
    pub bottom_left: &'static str,
    pub bottom_right: &'static str,
    pub horizontal: &'static str,
    pub vertical: &'static str,
    pub tee_down: &'static str,
    pub tee_up: &'static str,
    pub tee_right: &'static str,
    pub tee_left: &'static str,
    pub scroll_thumb: &'static str,
}

impl Glyphs {
    pub const UNICODE: Self = Self {
        caret: "\u{25b8}",
        dot: "\u{25cf}",
        ellipsis: "\u{2026}",
        warning: "\u{26a0}",
        top_left: "\u{250c}",
        top_right: "\u{2510}",
        bottom_left: "\u{2514}",
        bottom_right: "\u{2518}",
        horizontal: "\u{2500}",
        vertical: "\u{2502}",
        tee_down: "\u{252c}",
        tee_up: "\u{2534}",
        tee_right: "\u{251c}",
        tee_left: "\u{2524}",
        scroll_thumb: "\u{2588}",
    };

    pub const ASCII: Self = Self {
        caret: ">",
        dot: "*",
        ellipsis: "...",
        warning: "!",
        top_left: "+",
        top_right: "+",
        bottom_left: "+",
        bottom_right: "+",
        horizontal: "-",
        vertical: "|",
        tee_down: "+",
        tee_up: "+",
        tee_right: "+",
        tee_left: "+",
        scroll_thumb: "#",
    };

    pub fn ellipsis_width(self) -> usize {
        crate::layout::display_width(self.ellipsis)
    }
}
