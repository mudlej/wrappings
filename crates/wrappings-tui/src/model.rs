use std::path::PathBuf;

use wrappings_core::bridge;
use wrappings_core::config::{InstanceConfig, NetworkMode, Portal, Windowing};
use wrappings_core::desktop::{self, Drift};
use wrappings_core::error::ValidationIssue;
use wrappings_core::lock;
use wrappings_core::name::InstanceName;
use wrappings_core::paths::Paths;
use wrappings_core::preset::{self, Divergence};
use wrappings_core::state::{self, InstanceState, LaunchOutcome};
use wrappings_core::store::Store;
use wrappings_core::value::Timestamp;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Alerts {
    pub degraded: bool,
    pub pending: bool,
    pub preset: bool,
    pub associations: bool,
    pub invalid: bool,
}

impl Alerts {
    pub const LETTERS: [char; 5] = ['d', 'p', 'v', 'a', 'i'];
    pub const MEANINGS: [&'static str; 5] = [
        "the last launch was degraded",
        "changes are waiting for a restart",
        "the configuration diverged from its preset",
        "the desktop association drifted",
        "a problem in the configuration stops it starting",
    ];

    pub fn cells(self) -> [Option<char>; 5] {
        [
            self.degraded.then_some('d'),
            self.pending.then_some('p'),
            self.preset.then_some('v'),
            self.associations.then_some('a'),
            self.invalid.then_some('i'),
        ]
    }

    pub fn any(self) -> bool {
        self.cells().iter().any(Option::is_some)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRow {
    pub name: String,
    pub running: bool,
    pub starting: bool,
    pub alerts: Alerts,
    pub detail: Detail,
    pub home: PathBuf,
    pub last_run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub warning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub label: String,
    pub value: String,
    pub note: Option<Note>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attention {
    pub letter: char,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub name: String,
    pub values: Vec<Value>,
    pub attention: Vec<Attention>,
    pub paths: Vec<(String, String)>,
    pub grants: Vec<String>,
    pub checks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub rows: Vec<InstanceRow>,
    pub selected: usize,
    pub message: Option<String>,
    pub job: Option<String>,
    pub spinner: usize,
    pub filter: Option<String>,
}

impl Snapshot {
    pub fn longest_name(&self) -> u16 {
        let longest = self
            .rows
            .iter()
            .map(|row| row.name.chars().count())
            .max()
            .unwrap_or(0);
        u16::try_from(longest).unwrap_or(u16::MAX)
    }

    pub fn needs_strip(&self) -> bool {
        self.rows.iter().any(|row| row.alerts.any())
    }

    pub fn selected_row(&self) -> Option<&InstanceRow> {
        self.rows.get(self.selected)
    }

    pub fn detail(&self) -> Option<&Detail> {
        self.selected_row().map(|row| &row.detail)
    }
}

pub fn refresh(store: &Store, selected: Option<&str>) -> Snapshot {
    let names = store.list().unwrap_or_default();
    let mut rows = Vec::new();
    for name in &names {
        rows.push(row_of(store, name));
    }
    let selected = selected
        .and_then(|wanted| rows.iter().position(|row| row.name == wanted))
        .unwrap_or(0);
    Snapshot {
        rows,
        selected,
        ..Snapshot::default()
    }
}

fn state_of(store: &Store, name: &InstanceName) -> InstanceState {
    store
        .state(name)
        .map(|loaded| loaded.state)
        .unwrap_or_default()
}

pub fn is_running(paths: &Paths, name: &InstanceName) -> bool {
    let Ok(path) = paths.instance_runtime_lock(name) else {
        return false;
    };
    lock::is_held(&path)
}

fn row_of(store: &Store, name: &InstanceName) -> InstanceRow {
    let paths = store.paths();
    let config = store.load(name).map(|loaded| loaded.config).ok();
    let state = state_of(store, name);
    let preset_alert = config
        .as_ref()
        .and_then(|config| diverged(paths, config))
        .is_some();
    let association_alert = state
        .desktop_entry
        .as_ref()
        .is_some_and(|record| !matches!(desktop::drift(record), Drift::Current))
        || !desktop::lost_defaults(paths, &state.shadowed).is_empty();
    let invalid = config.is_none() || !problems_of(config.as_ref(), paths).is_empty();
    InstanceRow {
        name: name.as_str().to_owned(),
        running: is_running(paths, name),
        starting: false,
        alerts: Alerts {
            degraded: !state.degraded.is_empty(),
            pending: state.pending.is_some(),
            preset: preset_alert,
            associations: association_alert,
            invalid,
        },
        detail: detail_of(store, paths, name),
        home: paths.instance_home(name),
        last_run: last_run_of(paths, name),
    }
}

pub fn last_run_of(paths: &Paths, name: &InstanceName) -> Option<String> {
    let path = paths.instance_launch_record(name);
    let text = std::fs::read_to_string(&path).ok()?;
    let record = state::parse_record(&path, &text)?;
    Some(format!(
        "{} {}",
        outcome_word(record.outcome),
        elapsed_words(record.at, Timestamp::now())
    ))
}

pub fn outcome_word(outcome: LaunchOutcome) -> &'static str {
    match outcome {
        LaunchOutcome::Degraded => "last run degraded",
        LaunchOutcome::Refused => "last run refused",
        LaunchOutcome::HandedToScope => "last run",
    }
}

pub fn elapsed_words(then: Timestamp, now: Timestamp) -> String {
    let seconds = now.as_secs().saturating_sub(then.as_secs());
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => plural(seconds / 60, "minute"),
        3600..86400 => plural(seconds / 3600, "hour"),
        _ => plural(seconds / 86400, "day"),
    }
}

pub fn diverged(paths: &Paths, config: &InstanceConfig) -> Option<Divergence> {
    preset::divergence(paths, config)
        .ok()
        .flatten()
        .filter(Divergence::matters)
}

fn divergence_words(divergence: &Divergence) -> String {
    let mut said = Vec::new();
    match divergence.sections.len() {
        0 => {}
        1 => said.push("1 setting differs".to_owned()),
        many => said.push(format!("{many} settings differ")),
    }
    if divergence.preset_file_changed {
        said.push("the preset file changed since it was applied".to_owned());
    }
    if let Some(version) = divergence.newer_version_available {
        said.push(format!("version {version} is available"));
    }
    said.join(", ")
}

fn plural(count: u64, unit: &str) -> String {
    if count == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{count} {unit}s ago")
    }
}

pub fn problems_of(config: Option<&InstanceConfig>, paths: &Paths) -> Vec<ValidationIssue> {
    match config {
        Some(config) => config.validate(paths).err().unwrap_or_default(),
        None => Vec::new(),
    }
}

fn problem_words(issue: &ValidationIssue) -> String {
    match &issue.remedy {
        Some(remedy) => format!("{}: {}, {remedy}", issue.field, issue.message),
        None => format!("{}: {}", issue.field, issue.message),
    }
}

fn detail_of(store: &Store, paths: &Paths, name: &InstanceName) -> Detail {
    let config = store.load(name).map(|loaded| loaded.config).ok();
    let state = state_of(store, name);
    let mut values = Vec::new();
    let mut attention = Vec::new();
    let mut paths_shown = Vec::new();

    if let Some(config) = &config {
        values.push(Value {
            label: "preset".to_owned(),
            value: match &config.preset {
                Some(provenance) => format!("{} v{}", provenance.name, provenance.version),
                None => "none".to_owned(),
            },
            note: diverged(paths, config).map(|divergence| Note {
                text: divergence_words(&divergence),
                warning: true,
            }),
        });
        values.push(Value {
            label: "window".to_owned(),
            value: windowing_word(config.windowing).to_owned(),
            note: None,
        });
        values.push(Value {
            label: "net".to_owned(),
            value: network_word(config.network.mode).to_owned(),
            note: (config.network.mode == NetworkMode::Full).then(|| Note {
                text: "host loopback reachable".to_owned(),
                warning: true,
            }),
        });
        values.push(Value {
            label: "audio".to_owned(),
            value: if config.audio {
                "on, including the microphone".to_owned()
            } else {
                "off, and the microphone with it".to_owned()
            },
            note: None,
        });
        values.push(Value {
            label: "camera".to_owned(),
            value: if config.portals.grants.contains(&Portal::Camera) {
                "through the camera portal".to_owned()
            } else {
                "off".to_owned()
            },
            note: None,
        });
        values.push(Value {
            label: "picker".to_owned(),
            value: if config.document_bridge_required() {
                "portal and document bridge".to_owned()
            } else {
                "not granted".to_owned()
            },
            note: None,
        });
        for entry in &config.filesystem.read_write {
            paths_shown.push(("rw".to_owned(), entry.as_str().to_owned()));
        }
        for entry in &config.filesystem.read_only {
            paths_shown.push(("ro".to_owned(), entry.as_str().to_owned()));
        }
    }

    for item in &state.degraded {
        attention.push(Attention {
            letter: 'd',
            text: item.detail.clone(),
        });
    }
    if let Some(pending) = &state.pending {
        let sections: Vec<String> = pending
            .sections
            .iter()
            .map(|section| format!("{section:?}").to_lowercase())
            .collect();
        attention.push(Attention {
            letter: 'p',
            text: format!(
                "{} changed, restart the instance to apply",
                sections.join(", ")
            ),
        });
    }
    if let Some(divergence) = config.as_ref().and_then(|config| diverged(paths, config)) {
        attention.push(Attention {
            letter: 'v',
            text: format!(
                "{}, against the preset this instance came from",
                divergence_words(&divergence)
            ),
        });
    }
    if let Some(record) = &state.desktop_entry {
        match desktop::drift(record) {
            Drift::Current => {}
            Drift::SourceChanged | Drift::Both => attention.push(Attention {
                letter: 'a',
                text: format!(
                    "{} changed since the launcher was generated",
                    record.source_path.display()
                ),
            }),
            Drift::LocalEdit => attention.push(Attention {
                letter: 'a',
                text: format!("{} was edited by hand", record.generated_path.display()),
            }),
            Drift::SourceGone => attention.push(Attention {
                letter: 'a',
                text: format!("{} is gone", record.source_path.display()),
            }),
        }
    }
    for issue in problems_of(config.as_ref(), paths) {
        attention.push(Attention {
            letter: 'i',
            text: problem_words(&issue),
        });
    }
    if config.is_none() {
        attention.push(Attention {
            letter: 'i',
            text: format!(
                "{} cannot be read, so nothing here describes it",
                name.as_str()
            ),
        });
    }
    for (mime_type, took_it, _) in desktop::lost_defaults(paths, &state.shadowed) {
        attention.push(Attention {
            letter: 'a',
            text: format!("{took_it} took {mime_type} back"),
        });
    }

    Detail {
        name: name.as_str().to_owned(),
        values,
        attention,
        paths: paths_shown,
        grants: grants_of(paths, name),
        checks: config
            .as_ref()
            .map(|config| preset::uncertain(paths, config))
            .unwrap_or_default(),
    }
}

pub fn grants_of(paths: &Paths, name: &InstanceName) -> Vec<String> {
    bridge::grants(paths, name)
        .unwrap_or_default()
        .into_iter()
        .map(|grant| grant.file)
        .collect()
}

fn windowing_word(windowing: Windowing) -> &'static str {
    match windowing {
        Windowing::None => "none",
        Windowing::Wayland => "wayland",
    }
}

fn network_word(mode: NetworkMode) -> &'static str {
    match mode {
        NetworkMode::None => "none",
        NetworkMode::Isolated => "isolated",
        NetworkMode::Full => "full",
    }
}
