use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::time::{Duration, Instant};

use wrappings_core::config::{InstanceConfig, NetworkMode, Windowing};
use wrappings_core::dbus::BusName;
use wrappings_core::desktop::{self, Manager, Source};
use wrappings_core::doctor::{Doctor, Report};
use wrappings_core::entry::{self, Entry};
use wrappings_core::env::Env;
use wrappings_core::exec::{HostRunner, Runner};
use wrappings_core::hiding::{self, Menu};
use wrappings_core::lock;
use wrappings_core::migrate::{self, Candidate};
use wrappings_core::name::InstanceName;
use wrappings_core::paths::Paths;
use wrappings_core::preset;
use wrappings_core::sandbox::NO_WAYLAND;
use wrappings_core::setup::{self, Advice, Session};
use wrappings_core::single_file;
use wrappings_core::state::{self, LaunchOutcome};
use wrappings_core::store::Store;
use wrappings_core::system::System;
use wrappings_core::update;
use wrappings_core::value::ConfigPath;

const EARLY_EXIT: Duration = Duration::from_secs(20);
const DEFAULT_ICON: &str = "application-x-executable";
const CHROMIUM_FEATURES: &str = "--enable-features=";
const PORTAL_CAMERA: &str = "WebRtcPipeWireCamera";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

#[derive(Debug)]
pub(crate) struct Engine {
    store: Store,
    runner: HostRunner,
    env: Env,
    program: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sandbox {
    pub(crate) name: InstanceName,
    pub(crate) title: String,
    pub(crate) icon: String,
    pub(crate) running: bool,
    pub(crate) needs_restart: bool,
    pub(crate) config: Option<InstanceConfig>,
    pub(crate) problem: Option<String>,
    pub(crate) menu: Menu,
    pub(crate) original: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bubble {
    pub(crate) candidate: Candidate,
    pub(crate) title: String,
    pub(crate) icon: String,
    pub(crate) running: bool,
    pub(crate) taken: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) sandboxes: Vec<Sandbox>,
    pub(crate) bubbles: Vec<Bubble>,
}

#[derive(Debug, Clone)]
pub(crate) struct Preview {
    pub(crate) network: NetworkMode,
    pub(crate) folders: Vec<String>,
    pub(crate) left_behind: Vec<String>,
    pub(crate) bytes: u64,
    pub(crate) shared: bool,
    pub(crate) fits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct App {
    pub(crate) name: String,
    pub(crate) icon: String,
    pub(crate) entry: PathBuf,
    program: PathBuf,
    arguments: Vec<String>,
    preset: Option<String>,
    pub(crate) network: NetworkMode,
}

impl App {
    pub(crate) fn has_preset(&self) -> bool {
        self.preset.is_some()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Creation {
    pub(crate) app: App,
    pub(crate) title: String,
    pub(crate) network: NetworkMode,
    pub(crate) hide_installed: bool,
}

type Outcome<T> = Result<T, String>;

impl Engine {
    pub(crate) fn new() -> Outcome<Self> {
        let env = Env::from_process();
        let paths = Paths::from_env(&env).map_err(|error| error.to_string())?;
        let program = std::env::current_exe()
            .ok()
            .and_then(|here| Some(here.parent()?.join("wrappings")))
            .into_iter()
            .chain(
                env.path
                    .iter()
                    .flatten()
                    .map(|directory| directory.join("wrappings")),
            )
            .find(|candidate| candidate.is_file())
            .ok_or("The wrappings command was not found next to this window or on PATH")?;
        Ok(Self {
            runner: HostRunner::new(&env),
            env,
            store: Store::new(paths),
            program,
        })
    }

    pub(crate) fn paths(&self) -> &Paths {
        self.store.paths()
    }

    pub(crate) fn window_program(&self) -> PathBuf {
        self.program.with_file_name(single_file::WINDOW)
    }

    pub(crate) fn examine(&self) -> Report {
        Doctor {
            env: &self.env,
            paths: self.paths(),
            runner: &self.runner,
            root: Path::new("/"),
            program: &self.program,
        }
        .examine()
    }

    pub(crate) fn install_missing(&self) -> Outcome<()> {
        let root = Path::new("/");
        let system = System::read(root);
        let desktop = self.env.xdg_current_desktop.as_deref().unwrap_or_default();
        let plain = setup::advice(root, &system, desktop);
        let whole = setup::with_rule(plain, root, self.paths(), &self.runner)
            .map_err(|error| error.to_string())?;
        let plan = match whole {
            Advice::Install(plan) => plan,
            Advice::ByHand(what) => return Err(what),
            Advice::Unknown => {
                return Err(format!(
                    "Wrappings does not know how to install packages on {}. It needs:\n{}",
                    system.name,
                    setup::COMPONENTS.join("\n")
                ));
            }
        };
        let session = Session {
            unattended: true,
            terminal: false,
        };
        let commands = setup::as_administrator(&plan, session, &self.runner)
            .ok_or("Your system has no way to ask for the administrator password here")?;
        for command in commands {
            let outcome = self
                .runner
                .run(&command)
                .map_err(|error| error.to_string())?;
            if outcome.succeeded() {
                continue;
            }
            if matches!(outcome.status, Some(126 | 127)) {
                return Err("The password was not given.".to_owned());
            }
            let said = outcome.stderr_text();
            let last: Vec<&str> = said.lines().rev().take(4).collect();
            return Err(plan
                .if_it_fails
                .clone()
                .unwrap_or_else(|| last.into_iter().rev().collect::<Vec<_>>().join("\n")));
        }
        Ok(())
    }

    pub(crate) fn updates_itself(&self) -> bool {
        single_file::updates_itself(self.paths(), &self.program)
    }

    pub(crate) fn checks_daily(&self) -> bool {
        update::checks_daily(self.paths())
    }

    pub(crate) fn set_checks_daily(&self, on: bool) -> Outcome<()> {
        update::set_checks_daily(self.paths(), on)
    }

    pub(crate) fn newest(&self, asked: bool) -> Outcome<Option<String>> {
        let good_for = if asked { Duration::ZERO } else { update::DAY };
        update::newest(self.paths(), &self.runner, good_for)
    }

    pub(crate) fn update(&self, version: &str) -> Outcome<()> {
        update::install(self.paths(), &self.runner, version)
    }

    fn manager(&self) -> Manager<'_> {
        Manager {
            store: &self.store,
            runner: &self.runner,
            program: &self.program,
        }
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let sandboxes: Vec<Sandbox> = self
            .store
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|name| self.sandbox(name))
            .collect();
        let mut bubbles: Vec<Bubble> = migrate::detect(&migrate::root_of(self.paths()))
            .unwrap_or_default()
            .into_iter()
            .filter(|candidate| {
                !sandboxes
                    .iter()
                    .any(|held| held.original.as_ref() == Some(&candidate.directory))
            })
            .map(|candidate| self.bubble(candidate, &sandboxes))
            .collect();
        bubbles.sort_by_key(|bubble| bubble.title.to_lowercase());
        Snapshot { sandboxes, bubbles }
    }

    fn sandbox(&self, name: InstanceName) -> Sandbox {
        let loaded = self.store.load(&name).map(|loaded| loaded.config);
        let problem = match &loaded {
            Err(error) => Some(error.to_string()),
            Ok(config) => self.first_problem(config),
        };
        let config = loaded.ok();
        let state = self
            .store
            .state(&name)
            .map(|held| held.state)
            .unwrap_or_default();
        let running = self.is_running(&name);
        let written = |path: &Path| {
            std::fs::metadata(path)
                .and_then(|data| data.modified())
                .ok()
        };
        let changed = written(&self.paths().instance_config(&name));
        let started = self
            .paths()
            .instance_runtime_lock(&name)
            .ok()
            .and_then(|path| written(&path));
        let manager = self.manager();
        let icon = config
            .as_ref()
            .and_then(|config| manager.source_of(&name, config))
            .and_then(|path| icon_of(&path));
        Sandbox {
            title: config
                .as_ref()
                .map(|config| manager.title(&name, config))
                .unwrap_or_else(|| name.as_str().to_owned()),
            icon: icon.unwrap_or_else(|| DEFAULT_ICON.to_owned()),
            running,
            needs_restart: running && changed > started && started.is_some(),
            problem,
            menu: manager.menu(&name).unwrap_or_default(),
            original: state.adopted_from.map(|record| record.source),
            config,
            name,
        }
    }

    fn first_problem(&self, config: &InstanceConfig) -> Option<String> {
        let issues = config.validate(self.paths()).err()?;
        issues.first().map(|issue| issue.message.clone())
    }

    fn is_running(&self, name: &InstanceName) -> bool {
        self.paths()
            .instance_runtime_lock(name)
            .is_ok_and(|path| lock::is_held(&path))
    }

    fn bubble(&self, candidate: Candidate, sandboxes: &[Sandbox]) -> Bubble {
        let entry = hiding::bubblejail_entries(self.paths(), &candidate.name)
            .into_iter()
            .next();
        Bubble {
            title: hiding::name_from_bubblejail(self.paths(), &candidate.name)
                .unwrap_or_else(|| candidate.name.clone()),
            icon: entry
                .and_then(|entry| icon_of(&entry.path))
                .unwrap_or_else(|| DEFAULT_ICON.to_owned()),
            running: migrate::is_running(&candidate),
            taken: sandboxes
                .iter()
                .any(|held| held.name.as_str() == candidate.name),
            candidate,
        }
    }

    pub(crate) fn start(&self, name: &InstanceName) -> Outcome<()> {
        if let Ok(loaded) = self.store.load(name) {
            if let Some(problem) = self.first_problem(&loaded.config) {
                return Err(problem);
            }
            if self.env.wayland_display.is_none() && loaded.config.windowing == Windowing::Wayland {
                return Err(NO_WAYLAND.to_owned());
            }
        }
        let began = Instant::now();
        let status = Command::new(&self.program)
            .args(["run", name.as_str()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| error.to_string())?;
        if status.success() || began.elapsed() > EARLY_EXIT {
            return Ok(());
        }
        let path = self.paths().instance_launch_record(name);
        let refused = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| state::parse_record(&path, &text))
            .filter(|record| record.outcome == LaunchOutcome::Refused);
        match refused {
            Some(record) => Err(record.detail.join("\n")),
            None => Ok(()),
        }
    }

    pub(crate) fn stop(&self, name: &InstanceName) -> Outcome<()> {
        let path = self
            .paths()
            .instance_runtime_lock(name)
            .map_err(|error| error.to_string())?;
        lock::stop_holder(&path).map_err(|reason| format!("{name} {reason}"))?;
        for _ in 0..100 {
            if !lock::is_held(&path) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!("{name} is still closing"))
    }

    pub(crate) fn change(
        &self,
        name: &InstanceName,
        edit: impl FnOnce(&mut InstanceConfig),
    ) -> Outcome<()> {
        let mut loaded = self.store.load(name).map_err(|error| error.to_string())?;
        let before = loaded
            .config
            .validate(self.paths())
            .err()
            .unwrap_or_default();
        edit(&mut loaded.config);
        if let Err(issues) = loaded.config.validate(self.paths())
            && let Some(new) = issues.iter().find(|issue| !before.contains(issue))
        {
            return Err(new.message.clone());
        }
        self.store
            .save(&mut loaded)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn rename(&self, name: &InstanceName, title: &str) -> Outcome<()> {
        let title = title.trim();
        let title = (!title.is_empty()).then(|| title.to_owned());
        let path = self.paths().instance_config(name);
        let before = std::fs::metadata(&path).and_then(|data| data.modified());
        self.manager()
            .set_title(name, title)
            .map_err(|error| error.to_string())?;
        if let (Ok(before), Ok(file)) = (before, std::fs::File::open(&path)) {
            let _ = file.set_modified(before);
        }
        Ok(())
    }

    pub(crate) fn hide_installed(&self, name: &InstanceName, hide: bool) -> Outcome<()> {
        let manager = self.manager();
        if hide {
            manager.hide_installed(name)
        } else {
            manager.show_installed(name)
        }
        .map_err(|error| error.to_string())
    }

    pub(crate) fn hide_bubblejail(&self, name: &InstanceName, hide: bool) -> Outcome<()> {
        let manager = self.manager();
        if hide {
            manager.hide_bubblejail(name)
        } else {
            manager.show_bubblejail(name)
        }
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    pub(crate) fn web_links(&self, name: &InstanceName, here: bool) -> Outcome<()> {
        self.manager()
            .set_web_links(name, here)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn put_entries_back(&self, name: &InstanceName) -> Outcome<PathBuf> {
        if self.is_running(name) {
            return Err("Close it before deleting it".to_owned());
        }
        self.manager()
            .remove(name)
            .map_err(|error| error.to_string())?;
        Ok(self.paths().instance_dir(name))
    }

    pub(crate) fn preview(&self, candidate: &Candidate) -> Outcome<Preview> {
        let text =
            std::fs::read_to_string(&candidate.services).map_err(|error| error.to_string())?;
        let mut translated =
            migrate::translate(&text, &candidate.services).map_err(|error| error.to_string())?;
        let left_behind = translated
            .untranslated()
            .iter()
            .map(|line| line.to_string())
            .collect();
        hiding::carry_over(self.paths(), candidate, &mut translated.config);
        let bytes = migrate::size_of(&candidate.home);
        let shared = migrate::shares_space(&self.runner, self.paths());
        Ok(Preview {
            shared,
            fits: shared || migrate::free_space(self.paths()).is_none_or(|free| free > bytes),
            network: translated.config.network.mode,
            folders: translated
                .config
                .filesystem
                .read_write
                .iter()
                .chain(&translated.config.filesystem.read_only)
                .map(|path| short(path.as_str()))
                .collect(),
            left_behind,
            bytes,
        })
    }

    pub(crate) fn adopt(
        &self,
        candidate: &Candidate,
        hide_bubblejail: bool,
        hide_installed: bool,
    ) -> Outcome<InstanceName> {
        let mut words = vec!["migrate", "adopt", &candidate.name];
        if !migrate::shares_space(&self.runner, self.paths()) {
            words.push("--copy");
        }
        if let Err(reason) = self.command(&words) {
            self.discard_attempts(&candidate.directory.join("home"));
            return Err(reason);
        }
        let name = InstanceName::parse(&candidate.name).map_err(|error| error.to_string())?;
        if hide_bubblejail {
            self.hide_bubblejail(&name, true)?;
        }
        let menu = self
            .manager()
            .menu(&name)
            .map_err(|error| error.to_string())?;
        if let Some(installed) = menu.installed {
            if hide_installed {
                self.hide_installed(&name, true)?;
            } else if installed.hidden && !installed.covered {
                self.hide_installed(&name, false)?;
            }
        }
        Ok(name)
    }

    fn discard_attempts(&self, home: &Path) {
        for left in migrate::interrupted(self.paths()).unwrap_or_default() {
            if left.source.as_deref().map(Path::new) == Some(home)
                && let Some(name) = left.path.file_name().and_then(|name| name.to_str())
            {
                let _ = migrate::discard(self.paths(), name);
            }
        }
    }

    pub(crate) fn apps(&self) -> Vec<App> {
        let presets = self.presets();
        let mut found: Vec<App> = Vec::new();
        let mut seen: Vec<std::ffi::OsString> = Vec::new();
        for directory in self.paths().data_dirs() {
            let Ok(entries) = std::fs::read_dir(directory.join("applications")) else {
                continue;
            };
            for path in entries.flatten().map(|entry| entry.path()) {
                let Some(file) = path.file_name().map(ToOwned::to_owned) else {
                    continue;
                };
                if path.extension().is_none_or(|kind| kind != "desktop") || seen.contains(&file) {
                    continue;
                }
                seen.push(file);
                found.extend(self.app(&path, &presets));
            }
        }
        found.sort_by_key(|app| (app.preset.is_none(), app.name.to_lowercase()));
        found
    }

    fn app(&self, path: &Path, presets: &[(String, InstanceConfig, PathBuf)]) -> Option<App> {
        let text = Source::read(path).ok()?.text;
        let parsed = Entry::parse(&text).ok()?;
        let value = |key: &str| parsed.unescaped(entry::DESKTOP_ENTRY, key);
        let is_set = |key: &str| value(key).as_deref() == Some("true");
        if value("Type").as_deref() != Some("Application")
            || is_set("NoDisplay")
            || is_set("Hidden")
            || is_set("Terminal")
        {
            return None;
        }
        let (program, arguments) = desktop::command_words(&text)?;
        let program = self.locate(&program)?;
        let file = program.file_name()?.to_str()?.to_owned();
        let runs_snap = std::fs::canonicalize(&program)
            .is_ok_and(|real| real.file_name().is_some_and(|name| name == "snap"));
        if runs_snap {
            return None;
        }
        if matches!(
            file.as_str(),
            "flatpak" | "bubblejail" | "bubblejail-config" | "wrappings" | "wrappings-gui"
        ) {
            return None;
        }
        let preset = presets.iter().find(|(_, _, source)| source == path);
        let online = parsed
            .list(entry::DESKTOP_ENTRY, "Categories")
            .iter()
            .any(|category| category == "Network");
        Some(App {
            name: value("Name")?,
            icon: value("Icon").unwrap_or_else(|| DEFAULT_ICON.to_owned()),
            entry: path.to_path_buf(),
            program,
            arguments,
            network: match preset {
                Some((_, config, _)) => config.network.mode,
                None if online => NetworkMode::Isolated,
                None => NetworkMode::None,
            },
            preset: preset.map(|(name, _, _)| name.clone()),
        })
    }

    fn locate(&self, program: &str) -> Option<PathBuf> {
        use wrappings_core::exec::Runner;
        if program.starts_with('/') {
            let path = PathBuf::from(program);
            return path.is_file().then_some(path);
        }
        self.runner.locate(program)
    }

    fn presets(&self) -> Vec<(String, InstanceConfig, PathBuf)> {
        let _ = preset::sync(self.paths(), preset::BUILTIN);
        let mut latest = std::collections::BTreeMap::new();
        for (name, version) in preset::list(self.paths()).unwrap_or_default() {
            let held = latest.entry(name).or_insert(version);
            *held = version.max(*held);
        }
        latest
            .into_iter()
            .filter_map(|(name, version)| {
                let (file, hash) = preset::load(self.paths(), &name, version).ok()?;
                let now = wrappings_core::value::Timestamp::now();
                let config = preset::instantiate(&file, &hash, now)?;
                let source = config.desktop.source.as_ref()?.resolve(self.paths());
                config
                    .launch
                    .executable
                    .resolve(self.paths())
                    .is_file()
                    .then(|| (name.as_str().to_owned(), config, source))
            })
            .collect()
    }

    pub(crate) fn create(&self, wanted: &Creation) -> Outcome<InstanceName> {
        let name = self.free_name(&wanted.title, &wanted.app)?;
        let program = wanted.app.program.to_string_lossy().into_owned();
        match &wanted.app.preset {
            Some(preset) => self.command(&["create", name.as_str(), "--preset", preset])?,
            None => self.command(&["create", name.as_str(), "--executable", &program])?,
        }
        let entry = ConfigPath::from_str(&wanted.app.entry.to_string_lossy())
            .map_err(|error| error.to_string())?;
        self.change(&name, |config| {
            config.desktop.source = Some(entry);
            config.desktop.generate = true;
            config.desktop.name = Some(wanted.title.clone());
            config.network.mode = wanted.network;
            if wanted.app.preset.is_none() {
                config.launch.flags = wanted.app.arguments.clone();
            }
        })?;
        self.command(&["desktop", "sync", name.as_str(), "--force"])?;
        if wanted.hide_installed {
            self.hide_installed(&name, true)?;
        }
        Ok(name)
    }

    fn free_name(&self, title: &str, app: &App) -> Outcome<InstanceName> {
        let file = app
            .program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let base = [slug(title), slug(&file)]
            .into_iter()
            .find(|slug| InstanceName::parse(slug).is_ok())
            .unwrap_or_else(|| "app".to_owned());
        (1..)
            .map(|number| match number {
                1 => base.clone(),
                _ => format!("{base}-{number}"),
            })
            .filter_map(|text| InstanceName::parse(&text).ok())
            .find(|name| {
                !self.paths().instance_dir(name).exists()
                    && !migrate::root_of(self.paths()).join(name.as_str()).exists()
            })
            .ok_or_else(|| "No free name was found for this sandbox".to_owned())
    }

    fn command(&self, words: &[&str]) -> Outcome<()> {
        let output = Command::new(&self.program)
            .args(words)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| {
                !line.is_empty() && !line.starts_with("hint:") && !line.starts_with("warning:")
            })
            .map(|line| line.strip_prefix("error: ").unwrap_or(line))
            .collect();
        Err(lines.join("\n"))
    }
}

pub(crate) fn notifications(config: &InstanceConfig) -> bool {
    config
        .dbus
        .session
        .talk
        .iter()
        .any(|name| name.as_str() == NOTIFICATIONS)
        || config
            .portals
            .grants
            .contains(&wrappings_core::config::Portal::Notification)
}

pub(crate) fn set_notifications(config: &mut InstanceConfig, on: bool) {
    use wrappings_core::config::Portal;
    config
        .dbus
        .session
        .talk
        .retain(|name| name.as_str() != NOTIFICATIONS);
    config.portals.grants.remove(&Portal::Notification);
    if on {
        config.portals.grants.insert(Portal::Notification);
        config
            .dbus
            .session
            .talk
            .extend(BusName::from_str(NOTIFICATIONS).ok());
    }
}

pub(crate) fn use_portal_camera(config: &mut InstanceConfig) {
    let flags = &mut config.launch.flags;
    let features = flags
        .iter()
        .rposition(|flag| flag.starts_with(CHROMIUM_FEATURES));
    if let Some(at) = features {
        if !flags[at].contains(PORTAL_CAMERA) {
            flags[at].push(',');
            flags[at].push_str(PORTAL_CAMERA);
        }
    } else if flags
        .iter()
        .any(|flag| flag.starts_with("--ozone-platform"))
    {
        flags.push(format!("{CHROMIUM_FEATURES}{PORTAL_CAMERA}"));
    }
}

pub(crate) fn short(path: &str) -> String {
    path.strip_prefix("~/").unwrap_or(path).to_owned()
}

pub(crate) fn config_path(home: &Path, picked: &Path) -> Outcome<ConfigPath> {
    let text = match picked.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => {
            return Err("Sharing your whole home folder would undo the sandbox".to_owned());
        }
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => picked.display().to_string(),
    };
    ConfigPath::from_str(&text).map_err(|error| error.to_string())
}

pub(crate) fn size_words(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => "under 1 MB".to_owned(),
        1_000_000..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => format!(
            "{}.{} GB",
            bytes / 1_000_000_000,
            (bytes % 1_000_000_000) / 100_000_000
        ),
    }
}

fn icon_of(path: &Path) -> Option<String> {
    Entry::parse(&std::fs::read_to_string(path).ok()?)
        .ok()?
        .unescaped(entry::DESKTOP_ENTRY, "Icon")
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for character in text.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    out.trim_end_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_becomes_a_usable_name() {
        assert_eq!(slug("Brave Mudlej"), "brave-mudlej");
        assert_eq!(slug("  Zoom (work)  "), "zoom-work");
        assert_eq!(slug("متصفح"), "");
        assert!(InstanceName::parse(&slug("A very long application name, indeed")).is_ok());
    }

    #[test]
    fn the_whole_home_folder_is_refused() {
        let home = Path::new("/home/someone");
        assert!(config_path(home, home).is_err());
        assert_eq!(
            config_path(home, &home.join("Music")).unwrap().as_str(),
            "~/Music"
        );
        assert_eq!(
            config_path(home, Path::new("/mnt/disk")).unwrap().as_str(),
            "/mnt/disk"
        );
    }

    #[test]
    fn notifications_turn_off_and_on_again() {
        let mut config =
            InstanceConfig::desktop_application(ConfigPath::from_str("/usr/bin/true").unwrap());
        let before = config.clone();
        assert!(notifications(&config));
        set_notifications(&mut config, false);
        assert!(!notifications(&config));
        set_notifications(&mut config, true);
        assert_eq!(config.portals.grants, before.portals.grants);
        assert!(notifications(&config));
    }

    #[test]
    fn a_chromium_app_is_told_to_ask_the_desktop_for_the_camera() {
        for (before, after) in [
            (
                vec!["--ozone-platform=wayland", "--enable-features=A"],
                vec![
                    "--ozone-platform=wayland",
                    "--enable-features=A,WebRtcPipeWireCamera",
                ],
            ),
            (
                vec!["--ozone-platform=wayland"],
                vec![
                    "--ozone-platform=wayland",
                    "--enable-features=WebRtcPipeWireCamera",
                ],
            ),
            (vec!["--safe"], vec!["--safe"]),
        ] {
            let mut config =
                InstanceConfig::desktop_application(ConfigPath::from_str("/usr/bin/true").unwrap());
            config.launch.flags = before.into_iter().map(str::to_owned).collect();
            use_portal_camera(&mut config);
            use_portal_camera(&mut config);
            assert_eq!(config.launch.flags, after);
        }
    }
}
