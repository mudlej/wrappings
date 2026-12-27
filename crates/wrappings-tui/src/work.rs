use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use wrappings_core::bridge;
use wrappings_core::exec::{Program, Runner};
use wrappings_core::lock;
use wrappings_core::migrate;
use wrappings_core::name::InstanceName;
use wrappings_core::preset;
use wrappings_core::store::Store;

use crate::model::{self, Snapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Sync,
    Force,
    Remove,
    Shadow,
    Unshadow,
}

impl Launcher {
    pub const ALL: [Self; 5] = [
        Self::Sync,
        Self::Force,
        Self::Remove,
        Self::Shadow,
        Self::Unshadow,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Force => "sync",
            Self::Remove => "remove",
            Self::Shadow => "shadow",
            Self::Unshadow => "unshadow",
        }
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Self::Sync => "sync, write the launcher again",
            Self::Force => "sync --force, discard a hand edit and write it again",
            Self::Remove => "remove, delete the launcher and autostart entry",
            Self::Shadow => "shadow, hide the installed entry and its defaults",
            Self::Unshadow => "unshadow, put the installed entry and defaults back",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Refresh { selected: Option<String> },
    Run(String),
    Stop(String),
    Delete(String),
    Create { name: String, preset: String },
    Measure(String),
    ClearGrants(String),
    Bus(String),
    BusRaw(String),
    Launchers { action: Launcher, name: String },
    LauncherStatus,
    PresetList,
    PresetSync,
    PresetInstall,
    Detect,
    Adopt(String),
    Cleanup(String),
}

impl Job {
    pub fn word(&self) -> String {
        match self {
            Self::Refresh { .. } => "reading the instances".to_owned(),
            Self::Run(name) => format!("starting {name}"),
            Self::Stop(name) => format!("stopping {name}"),
            Self::Delete(name) => format!("deleting {name}"),
            Self::Create { name, .. } => format!("creating {name}"),
            Self::Measure(name) => format!("measuring {name}"),
            Self::ClearGrants(name) => format!("clearing the grants of {name}"),
            Self::Bus(name) => format!("auditing the bus of {name}"),
            Self::BusRaw(name) => format!("logging the raw bus of {name}"),
            Self::Launchers { action, name } => format!("{} {name}", action.word()),
            Self::LauncherStatus => "reading the launchers".to_owned(),
            Self::PresetList => "reading the presets".to_owned(),
            Self::PresetSync => "writing the presets".to_owned(),
            Self::PresetInstall => "installing the built in presets".to_owned(),
            Self::Detect => "reading the bubblejail instances".to_owned(),
            Self::Adopt(name) => format!("adopting {name}"),
            Self::Cleanup(name) => format!("moving the original of {name} aside"),
        }
    }

    pub fn silent(&self) -> bool {
        matches!(self, Self::Refresh { .. } | Self::Measure(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Refreshed(Box<Snapshot>),
    Message(String),
    Failed(String),
    Measured {
        name: String,
        bytes: u64,
    },
    Report {
        title: String,
        lines: Vec<String>,
        then: Option<Job>,
    },
    Presets(Vec<String>),
    Candidates(Vec<(String, bool)>),
}

pub struct Context {
    pub store: Store,
    pub runner: Box<dyn Runner + Send>,
    pub executable: PathBuf,
    pub forwarded: Vec<OsString>,
    pub session_bus_address: Option<String>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("executable", &self.executable)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct Worker {
    jobs: Option<Sender<Job>>,
    done: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(context: Context) -> Self {
        let (jobs, orders) = channel::<Job>();
        let (finished, done) = channel::<Done>();
        let thread = std::thread::spawn(move || {
            while let Ok(job) = orders.recv() {
                let answer = perform(&context, job);
                if finished.send(answer).is_err() {
                    return;
                }
            }
        });
        Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        }
    }

    pub fn send(&self, job: Job) -> bool {
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(job).is_ok())
    }

    pub fn poll(&self) -> Option<Done> {
        self.done.try_recv().ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn perform(context: &Context, job: Job) -> Done {
    match job {
        Job::Refresh { selected } => Done::Refreshed(Box::new(model::refresh(
            &context.store,
            selected.as_deref(),
        ))),
        Job::Run(name) => spawn_run(context, &name),
        Job::Stop(name) => stop(context, &name),
        Job::Delete(name) => cli(
            context,
            ["delete", &name, "--yes"],
            &format!("{name} is gone"),
        ),
        Job::Create { name, preset } => cli(
            context,
            ["create", &name, "--preset", &preset],
            &format!("{name} was created from {preset}"),
        ),
        Job::Measure(name) => measure(context, &name),
        Job::ClearGrants(name) => clear_grants(context, &name),
        Job::Bus(name) => audit(context, &name, false),
        Job::BusRaw(name) => audit(context, &name, true),
        Job::Launchers { action, name } => {
            let mut words = vec!["desktop", action.word(), name.as_str()];
            if action == Launcher::Force {
                words.push("--force");
            }
            cli(
                context,
                words,
                &format!("{} of {name} is done", action.word()),
            )
        }
        Job::LauncherStatus => report(context, ["desktop", "status"], "launchers"),
        Job::PresetList => presets(context),
        Job::PresetSync => report(context, ["preset", "sync"], "presets"),
        Job::Detect => detect(context),
        Job::Adopt(name) => cli(
            context,
            ["migrate", "adopt", &name],
            &format!("{name} was adopted, run it before clearing the original"),
        ),
        Job::Cleanup(name) => cli(
            context,
            ["migrate", "cleanup", &name],
            &format!("the original of {name} was moved aside"),
        ),
        Job::PresetInstall => match context.runner.run(&program(context, ["preset", "sync"])) {
            Ok(outcome) if outcome.succeeded() => presets(context),
            Ok(outcome) => Done::Failed(first_line(&outcome.stderr_text())),
            Err(error) => Done::Failed(error.to_string()),
        },
    }
}

fn program<'a>(context: &Context, words: impl IntoIterator<Item = &'a str>) -> Program {
    let mut all = context.forwarded.clone();
    all.extend(words.into_iter().map(OsString::from));
    Program::new(&context.executable, all)
}

fn cli<'a>(context: &Context, words: impl IntoIterator<Item = &'a str>, done: &str) -> Done {
    match context.runner.run(&program(context, words)) {
        Ok(outcome) if outcome.succeeded() => Done::Message(done.to_owned()),
        Ok(outcome) => Done::Failed(first_line(&outcome.stderr_text())),
        Err(error) => Done::Failed(error.to_string()),
    }
}

fn report<'a>(context: &Context, words: impl IntoIterator<Item = &'a str>, title: &str) -> Done {
    match context.runner.run(&program(context, words)) {
        Ok(outcome) => {
            let text = String::from_utf8_lossy(&outcome.stdout).into_owned();
            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
            if !outcome.succeeded() {
                lines.extend(outcome.stderr_text().lines().map(str::to_owned));
            }
            Done::Report {
                title: title.to_owned(),
                lines,
                then: None,
            }
        }
        Err(error) => Done::Failed(error.to_string()),
    }
}

fn spawn_run(context: &Context, name: &str) -> Done {
    match context.runner.start(&program(context, ["run", name])) {
        Ok(()) => Done::Message(format!("{name} is starting")),
        Err(error) => Done::Failed(error.to_string()),
    }
}

fn audit(context: &Context, name: &str, raw: bool) -> Done {
    let mode = if raw {
        "--dbus-log=raw"
    } else {
        "--dbus-log=parsed"
    };
    let program = program(context, [mode, "run", name]);
    match context.runner.start_capturing(&program) {
        Ok(mut output) => {
            let mut lines = Vec::new();
            let mut line = String::new();
            while output.read_line(&mut line).is_ok_and(|read| read > 0) {
                lines.push(line.trim_end().to_owned());
                line.clear();
            }
            Done::Report {
                title: format!("bus audit of {name}"),
                lines,
                then: (!raw).then(|| Job::BusRaw(name.to_owned())),
            }
        }
        Err(error) => Done::Failed(error.to_string()),
    }
}

fn stop(context: &Context, name: &str) -> Done {
    let Ok(parsed) = InstanceName::parse(name) else {
        return Done::Failed(format!("{name} is not an instance name"));
    };
    let paths = context.store.paths();
    let Ok(path) = paths.instance_runtime_lock(&parsed) else {
        return Done::Failed(format!("the runtime directory of {name} is not reachable"));
    };
    match lock::stop_holder(&path) {
        Ok(()) => Done::Message(format!("{name} was asked to stop")),
        Err(reason) => Done::Failed(format!("{name} {reason}")),
    }
}

fn clear_grants(context: &Context, name: &str) -> Done {
    let Ok(parsed) = InstanceName::parse(name) else {
        return Done::Failed(format!("{name} is not an instance name"));
    };
    let Some(address) = &context.session_bus_address else {
        return Done::Failed(
            "DBUS_SESSION_BUS_ADDRESS is not set, so the document portal cannot be reached"
                .to_owned(),
        );
    };
    match bridge::clear_grants(
        context.runner.as_ref(),
        context.store.paths(),
        address,
        &parsed,
    ) {
        Ok(0) => Done::Message(format!("{name} holds no grants")),
        Ok(count) => Done::Message(format!("{count} grants of {name} were revoked")),
        Err(detail) => Done::Failed(detail),
    }
}

fn measure(context: &Context, name: &str) -> Done {
    let Ok(parsed) = InstanceName::parse(name) else {
        return Done::Failed(format!("{name} is not an instance name"));
    };
    let bytes = size_of(&context.store.paths().instance_home(&parsed));
    Done::Measured {
        name: name.to_owned(),
        bytes,
    }
}

fn detect(context: &Context) -> Done {
    let root = migrate::root_of(context.store.paths());
    match migrate::detect(&root) {
        Ok(found) => Done::Candidates(
            found
                .into_iter()
                .map(|candidate| {
                    let here = InstanceName::parse(&candidate.name)
                        .ok()
                        .and_then(|name| context.store.exists(&name).ok())
                        .unwrap_or(false);
                    (candidate.name, here)
                })
                .collect(),
        ),
        Err(error) => Done::Failed(error.to_string()),
    }
}

fn presets(context: &Context) -> Done {
    match preset::list(context.store.paths()) {
        Ok(found) => Done::Presets(
            found
                .into_iter()
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .map(|(name, version)| format!("{name} v{version}"))
                .collect(),
        ),
        Err(error) => Done::Failed(error.to_string()),
    }
}

pub fn size_of(directory: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            total += size_of(&entry.path());
        } else if let Ok(data) = entry.metadata() {
            total += data.len();
        }
    }
    total
}

pub fn size_words(bytes: u64) -> String {
    const KB: u64 = 1000;
    const MB: u64 = 1000 * KB;
    const GB: u64 = 1000 * MB;
    match bytes {
        0..KB => format!("{bytes} bytes"),
        KB..MB => format!("{} kB", bytes / KB),
        MB..GB => format!("{} MB", bytes / MB),
        _ => format!("{}.{} GB", bytes / GB, (bytes % GB) / (GB / 10)),
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it failed and said nothing")
        .trim()
        .to_owned()
}
