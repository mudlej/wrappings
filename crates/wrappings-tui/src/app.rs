use std::time::{Duration, Instant};

use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::Rect;

use crate::input::{self, Action, Mode};
use crate::layout::{self, Arrangement};
use crate::model::{InstanceRow, Snapshot};
use crate::theme::Theme;
use crate::view::modal::{Modal, Row};
use crate::view::{Focus, View};
use crate::work::{Done, Job, Launcher, Worker};

pub const TICK: Duration = Duration::from_millis(100);
pub const IDLE: Duration = Duration::from_secs(30);
pub const LAUNCH_DEADLINE: Duration = Duration::from_secs(10);
pub const WATCH_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub struct App {
    pub snapshot: Snapshot,
    pub all: Vec<InstanceRow>,
    pub theme: Theme,
    pub focus: Focus,
    pub list_offset: usize,
    pub detail_offset: usize,
    pub modal: Option<Modal>,
    pub filter: Option<String>,
    pub typing_filter: bool,
    pub job: Option<Job>,
    pub spinner: usize,
    pub quitting: bool,
    pub leaving: bool,
    pub edit: Option<String>,
    pub area: Rect,
    starting: Vec<(String, Instant)>,
    watched: Option<Instant>,
}

impl App {
    pub fn new(theme: Theme) -> Self {
        Self {
            snapshot: Snapshot::default(),
            all: Vec::new(),
            theme,
            focus: Focus::List,
            list_offset: 0,
            detail_offset: 0,
            modal: None,
            filter: None,
            typing_filter: false,
            job: None,
            spinner: 0,
            quitting: false,
            leaving: false,
            edit: None,
            area: Rect::new(0, 0, 80, 24),
            starting: Vec::new(),
            watched: None,
        }
    }

    pub fn view(&self) -> View<'_> {
        View {
            snapshot: &self.snapshot,
            theme: self.theme,
            focus: self.focus,
            list_offset: self.list_offset,
            detail_offset: self.detail_offset,
            modal: self.modal.as_ref(),
        }
    }

    pub fn mode(&self) -> Mode {
        match &self.modal {
            Some(Modal::Help { .. }) => Mode::Reading,
            Some(Modal::Confirm { .. }) => Mode::Confirm,
            Some(Modal::Delete { .. }) => Mode::Typing,
            Some(Modal::Menu { .. }) => Mode::Menu,
            Some(Modal::Report { .. }) => Mode::Reading,
            Some(Modal::Create { naming, .. }) => {
                if *naming {
                    Mode::Typing
                } else {
                    Mode::Menu
                }
            }
            None if self.typing_filter => Mode::Filter,
            None => Mode::Normal,
        }
    }

    pub fn rows(&self) -> usize {
        let height = match layout::arrangement(self.area.width, self.area.height) {
            Arrangement::TooSmall => 0,
            _ => self.area.height.saturating_sub(3),
        };
        usize::from(height)
    }

    pub fn selected_name(&self) -> Option<String> {
        self.snapshot.selected_row().map(|row| row.name.clone())
    }

    pub fn key(&mut self, key: KeyEvent, worker: &Worker) {
        let action = input::action(self.mode(), key);
        if action != Action::Ignored {
            self.snapshot.message = None;
        }
        match self.mode() {
            Mode::Normal => self.normal(action, worker),
            Mode::Filter => self.filtering(action),
            _ => self.modal(action, worker),
        }
        self.publish();
    }

    pub fn resize(&mut self, area: Rect) {
        self.area = area;
        self.clamp();
    }

    pub fn animating(&self) -> bool {
        self.job.is_some() || !self.starting.is_empty()
    }

    pub fn tick(&mut self, worker: &Worker) -> bool {
        let mut moved = false;
        self.spinner = self.spinner.wrapping_add(1);
        while let Some(done) = worker.poll() {
            self.finished(done, worker);
            moved = true;
        }
        self.watch(worker);
        self.publish();
        moved
    }

    pub fn take_edit(&mut self) -> Option<String> {
        self.edit.take()
    }

    pub fn start(&mut self, worker: &Worker) {
        self.submit(Job::Refresh { selected: None }, worker);
    }

    pub fn finished(&mut self, done: Done, worker: &Worker) {
        let job = self.job.take();
        match done {
            Done::Refreshed(snapshot) => self.adopt(*snapshot),
            Done::Message(text) => {
                self.snapshot.message = Some(text);
                self.refresh(worker);
            }
            Done::Failed(text) => {
                self.snapshot.message = Some(text);
                self.refresh(worker);
            }
            Done::Measured { name, bytes } => {
                if let Some(Modal::Delete {
                    name: shown, size, ..
                }) = &mut self.modal
                    && *shown == name
                {
                    *size = Some(bytes);
                }
            }
            Done::Report { title, lines, then } => {
                self.modal = Some(Modal::Report {
                    title,
                    lines,
                    offset: 0,
                    then,
                });
            }
            Done::Presets(installed) => self.presets_arrived(installed),
            Done::Candidates(found) => self.candidates_arrived(found),
        }
        if self.leaving && job.is_some() {
            self.quitting = true;
        }
    }

    fn presets_arrived(&mut self, installed: Vec<String>) {
        if let Some(Modal::Create { presets, .. }) = &mut self.modal {
            *presets = installed;
            return;
        }
        let mut rows: Vec<Row> = installed
            .into_iter()
            .map(|preset| Row::new(preset, None))
            .collect();
        rows.push(Row::new(
            "write any built in preset that is not installed",
            Some(Job::PresetSync),
        ));
        self.modal = Some(Modal::Menu {
            title: "presets".to_owned(),
            rows,
            selected: 0,
        });
    }

    fn candidates_arrived(&mut self, found: Vec<(String, bool)>) {
        if found.is_empty() {
            self.snapshot.message =
                Some("there is no bubblejail instance here to adopt".to_owned());
            return;
        }
        let rows = found
            .into_iter()
            .map(|(name, here)| {
                if here {
                    Row::asking(
                        format!("{name}, adopted, move the original aside"),
                        Job::Cleanup(name.clone()),
                        format!(
                            "this moves the bubblejail directory of {name} out of where bubblejail looks for it, nothing is deleted and it is refused unless {name} has run here since it was adopted"
                        ),
                    )
                } else {
                    Row::new(format!("{name}, adopt it"), Some(Job::Adopt(name)))
                }
            })
            .collect();
        self.modal = Some(Modal::Menu {
            title: "bubblejail instances".to_owned(),
            rows,
            selected: 0,
        });
    }

    fn adopt(&mut self, snapshot: Snapshot) {
        let wanted = self.selected_name();
        self.all = snapshot.rows;
        for (name, _) in &self.starting {
            if let Some(row) = self.all.iter_mut().find(|row| &row.name == name) {
                row.starting = !row.running;
            }
        }
        self.snapshot.rows = self.filtered();
        if let Some(wanted) = wanted
            && let Some(at) = self.snapshot.rows.iter().position(|row| row.name == wanted)
        {
            self.snapshot.selected = at;
        }
        self.clamp();
        self.settled();
    }

    fn settled(&mut self) {
        let mut done = Vec::new();
        for (name, since) in &self.starting {
            let row = self.all.iter().find(|row| &row.name == name);
            if row.is_some_and(|row| row.running) {
                done.push((name.clone(), format!("{name} is running")));
            } else if since.elapsed() >= LAUNCH_DEADLINE {
                let said = row
                    .and_then(|row| row.last_run.clone())
                    .unwrap_or_else(|| "no launch record was written".to_owned());
                done.push((name.clone(), format!("{name} did not come up, {said}")));
            }
        }
        for (name, message) in done {
            self.starting.retain(|(held, _)| held != &name);
            self.snapshot.message = Some(message);
            if let Some(row) = self.all.iter_mut().find(|row| row.name == name) {
                row.starting = false;
            }
            if let Some(row) = self.snapshot.rows.iter_mut().find(|row| row.name == name) {
                row.starting = false;
            }
        }
    }

    fn watch(&mut self, worker: &Worker) {
        if self.starting.is_empty() || self.job.is_some() {
            return;
        }
        let due = self
            .watched
            .is_none_or(|last| last.elapsed() >= WATCH_INTERVAL);
        if due {
            self.watched = Some(Instant::now());
            self.refresh(worker);
        }
    }

    pub fn reread(&mut self, worker: &Worker) {
        self.refresh(worker);
    }

    fn refresh(&mut self, worker: &Worker) {
        let selected = self.selected_name();
        self.submit(Job::Refresh { selected }, worker);
    }

    fn submit(&mut self, job: Job, worker: &Worker) {
        if let Some(running) = &self.job {
            if !job.silent() {
                self.snapshot.message = Some(format!("{} first", running.word()));
            }
            return;
        }
        if worker.send(job.clone()) {
            self.job = Some(job);
        } else {
            self.snapshot.message = Some("the worker thread is gone".to_owned());
        }
        self.publish();
    }

    fn normal(&mut self, action: Action, worker: &Worker) {
        let name = self.selected_name();
        let needs_one = matches!(
            action,
            Action::Edit
                | Action::Run
                | Action::Stop
                | Action::Delete
                | Action::Launchers
                | Action::Bus
                | Action::ClearGrants
        );
        if needs_one && name.is_none() {
            self.snapshot.message = Some(if self.filter.is_some() {
                "no name matches the filter, esc clears it".to_owned()
            } else {
                "there is no instance yet, press n to create one".to_owned()
            });
            return;
        }
        match action {
            Action::Quit => {
                if self.job.is_some() {
                    self.leaving = true;
                    self.snapshot.message = self
                        .job
                        .as_ref()
                        .map(|job| format!("finishing {}", job.word()));
                } else {
                    self.quitting = true;
                }
            }
            Action::Refresh => self.refresh(worker),
            Action::Help => self.modal = Some(Modal::Help { offset: 0 }),
            Action::Edit => self.edit = name,
            Action::Run => {
                if let Some(name) = name {
                    self.starting.push((name.clone(), Instant::now()));
                    self.submit(Job::Run(name), worker);
                }
            }
            Action::Stop => {
                if let Some(name) = name {
                    self.modal = Some(Modal::Confirm {
                        title: format!("stop {name}"),
                        lines: vec![format!(
                            "this closes every window {name} has open, and anything it has not saved is lost"
                        )],
                        danger: true,
                        then: Job::Stop(name),
                    });
                }
            }
            Action::Create => {
                self.modal = Some(Modal::Create {
                    typed: String::new(),
                    presets: Vec::new(),
                    selected: 0,
                    naming: true,
                });
                self.submit(Job::PresetList, worker);
            }
            Action::Delete => {
                if let Some(row) = self.snapshot.selected_row() {
                    self.modal = Some(Modal::Delete {
                        name: row.name.clone(),
                        home: row.home.display().to_string(),
                        size: None,
                        last: row.last_run.clone(),
                        typed: String::new(),
                    });
                    let name = row.name.clone();
                    self.submit(Job::Measure(name), worker);
                }
            }
            Action::Launchers => {
                if let Some(name) = name {
                    let mut rows = vec![Row::new(
                        "status, what exists, what drifted and what is shadowed",
                        Some(Job::LauncherStatus),
                    )];
                    rows.extend(Launcher::ALL.iter().map(|action| {
                        Row::new(
                            action.sentence(),
                            Some(Job::Launchers {
                                action: *action,
                                name: name.clone(),
                            }),
                        )
                    }));
                    self.modal = Some(Modal::Menu {
                        title: format!("launchers of {name}"),
                        rows,
                        selected: 0,
                    });
                }
            }
            Action::Bus => {
                if let Some(name) = name {
                    self.snapshot.message =
                        Some(format!("{name} is being launched again to read its bus"));
                    self.submit(Job::Bus(name), worker);
                }
            }
            Action::Presets => self.submit(Job::PresetList, worker),
            Action::ClearGrants => self.clear_grants(),
            Action::Migrate => self.submit(Job::Detect, worker),
            Action::StartFilter => {
                self.typing_filter = true;
                self.filter = Some(String::new());
                self.refilter();
            }
            Action::Cancel => {
                if self.filter.is_some() {
                    self.filter = None;
                    self.refilter();
                }
            }
            other => self.motion(other),
        }
    }

    fn clear_grants(&mut self) {
        let Some(row) = self.snapshot.selected_row() else {
            return;
        };
        let name = row.name.clone();
        let held = row.detail.grants.len();
        if held == 0 {
            self.snapshot.message = Some(format!("{name} holds no grants"));
            return;
        }
        self.modal = Some(Modal::Confirm {
            title: format!("clear the grants of {name}"),
            lines: vec![format!(
                "the portal keeps {held} documents for {name}, and clearing them means it has to be given those files again"
            )],
            danger: true,
            then: Job::ClearGrants(name),
        });
    }

    fn motion(&mut self, action: Action) {
        let page = self.rows().max(1);
        match (action, self.focus) {
            (Action::ToggleFocus, _) => self.toggle_focus(),
            (Action::FocusList, _) => self.focus = Focus::List,
            (Action::FocusDetail, _) => self.focus = Focus::Detail,
            (Action::Down, Focus::List) => self.select(self.snapshot.selected.saturating_add(1)),
            (Action::Up, Focus::List) => self.select(self.snapshot.selected.saturating_sub(1)),
            (Action::Top, Focus::List) => self.select(0),
            (Action::Bottom, Focus::List) => self.select(usize::MAX),
            (Action::PageDown, Focus::List) => {
                self.select(self.snapshot.selected.saturating_add(page));
            }
            (Action::PageUp, Focus::List) => {
                self.select(self.snapshot.selected.saturating_sub(page));
            }
            (Action::Down, Focus::Detail) => self.detail_offset += 1,
            (Action::Up, Focus::Detail) => {
                self.detail_offset = self.detail_offset.saturating_sub(1);
            }
            (Action::Top, Focus::Detail) => self.detail_offset = 0,
            (Action::Bottom, Focus::Detail) => self.detail_offset = usize::MAX,
            (Action::PageDown, Focus::Detail) => self.detail_offset += page,
            (Action::PageUp, Focus::Detail) => {
                self.detail_offset = self.detail_offset.saturating_sub(page);
            }
            _ => {}
        }
        self.clamp();
    }

    fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            Focus::List => Focus::Detail,
            Focus::Detail => Focus::List,
        };
    }

    fn select(&mut self, wanted: usize) {
        let last = self.snapshot.rows.len().saturating_sub(1);
        self.snapshot.selected = wanted.min(last);
        self.detail_offset = 0;
        self.clamp();
    }

    fn clamp(&mut self) {
        let rows = self.rows();
        let selected = self.snapshot.selected;
        if rows == 0 {
            self.list_offset = 0;
            return;
        }
        if selected < self.list_offset {
            self.list_offset = selected;
        }
        if selected >= self.list_offset + rows {
            self.list_offset = selected + 1 - rows;
        }
        let longest = self.snapshot.rows.len().saturating_sub(rows);
        self.list_offset = self.list_offset.min(longest);
    }

    fn filtering(&mut self, action: Action) {
        match action {
            Action::Push(letter) => {
                if let Some(filter) = &mut self.filter {
                    filter.push(letter);
                }
                self.refilter();
            }
            Action::Erase => {
                if let Some(filter) = &mut self.filter {
                    filter.pop();
                }
                self.refilter();
            }
            Action::Submit => self.typing_filter = false,
            Action::Cancel => {
                self.typing_filter = false;
                self.filter = None;
                self.refilter();
            }
            _ => {}
        }
    }

    fn refilter(&mut self) {
        let wanted = self.selected_name();
        self.snapshot.rows = self.filtered();
        self.snapshot.selected = wanted
            .and_then(|name| self.snapshot.rows.iter().position(|row| row.name == name))
            .unwrap_or(0);
        self.clamp();
    }

    fn filtered(&self) -> Vec<InstanceRow> {
        match &self.filter {
            Some(needle) if !needle.is_empty() => self
                .all
                .iter()
                .filter(|row| row.name.contains(needle.as_str()))
                .cloned()
                .collect(),
            _ => self.all.clone(),
        }
    }

    fn modal(&mut self, action: Action, worker: &Worker) {
        match action {
            Action::Cancel => self.modal = None,
            Action::No => self.modal = None,
            Action::Yes => {
                if let Some(Modal::Confirm { then, .. }) = self.modal.take() {
                    self.submit(then, worker);
                }
            }
            Action::Up | Action::Down | Action::Top | Action::Bottom => self.in_menu(action),
            Action::Push(letter) => self.typed(letter),
            Action::Erase => self.erase(),
            Action::Submit => self.chose(worker),
            _ => {}
        }
    }

    fn in_menu(&mut self, action: Action) {
        let step = |selected: usize, count: usize| match action {
            Action::Down => (selected + 1).min(count.saturating_sub(1)),
            Action::Up => selected.saturating_sub(1),
            Action::Top => 0,
            _ => count.saturating_sub(1),
        };
        match &mut self.modal {
            Some(Modal::Menu { rows, selected, .. }) => *selected = step(*selected, rows.len()),
            Some(Modal::Create {
                presets, selected, ..
            }) => *selected = step(*selected, presets.len()),
            Some(open) if open.scrollable() => {
                let to = match action {
                    Action::Down => open.offset().saturating_add(1),
                    Action::Up => open.offset().saturating_sub(1),
                    Action::Top => 0,
                    _ => usize::MAX,
                };
                open.scroll(to);
            }
            _ => {}
        }
    }

    fn typed(&mut self, letter: char) {
        match &mut self.modal {
            Some(Modal::Delete { typed, .. }) => typed.push(letter),
            Some(Modal::Create { typed, naming, .. }) if *naming => typed.push(letter),
            _ => {}
        }
    }

    fn erase(&mut self) {
        match &mut self.modal {
            Some(Modal::Delete { typed, .. }) => {
                typed.pop();
            }
            Some(Modal::Create { typed, naming, .. }) if *naming => {
                typed.pop();
            }
            _ => {}
        }
    }

    fn chose(&mut self, worker: &Worker) {
        match self.modal.take() {
            Some(Modal::Delete {
                name,
                home,
                size,
                last,
                typed,
            }) => {
                if typed == name {
                    self.submit(Job::Delete(name), worker);
                } else {
                    self.snapshot.message =
                        Some(format!("that is not {name}, so nothing was deleted"));
                    self.modal = Some(Modal::Delete {
                        name,
                        home,
                        size,
                        last,
                        typed,
                    });
                }
            }
            Some(Modal::Menu {
                title,
                rows,
                selected,
            }) => match rows.get(selected).cloned() {
                Some(Row {
                    job: Some(job),
                    confirm: Some(question),
                    ..
                }) => {
                    self.modal = Some(Modal::Confirm {
                        title: title.clone(),
                        lines: vec![question],
                        danger: true,
                        then: job,
                    });
                }
                Some(Row { job: Some(job), .. }) => self.submit(job, worker),
                _ => {
                    self.modal = Some(Modal::Menu {
                        title,
                        rows,
                        selected,
                    });
                }
            },
            Some(Modal::Create {
                typed,
                presets,
                selected,
                naming,
            }) => {
                if naming {
                    self.modal = Some(Modal::Create {
                        typed,
                        presets,
                        selected,
                        naming: false,
                    });
                } else if presets.is_empty() {
                    self.modal = Some(Modal::Create {
                        typed,
                        presets,
                        selected,
                        naming: false,
                    });
                    self.submit(Job::PresetInstall, worker);
                } else if let Some(preset) = presets.get(selected) {
                    let preset = preset
                        .split_whitespace()
                        .next()
                        .unwrap_or(preset)
                        .to_owned();
                    self.submit(
                        Job::Create {
                            name: typed,
                            preset,
                        },
                        worker,
                    );
                }
            }
            Some(Modal::Report {
                title,
                lines,
                offset,
                then,
            }) => match then {
                Some(job) => self.submit(job, worker),
                None => {
                    self.modal = Some(Modal::Report {
                        title,
                        lines,
                        offset,
                        then,
                    });
                }
            },
            other => self.modal = other,
        }
    }

    fn publish(&mut self) {
        self.snapshot.job = self.job.as_ref().filter(|job| !job.silent()).map(Job::word);
        self.snapshot.spinner = self.spinner;
        self.snapshot.filter = self.filter.clone();
    }
}
