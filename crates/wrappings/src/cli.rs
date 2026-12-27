use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use wrappings_core::config::{self, InstanceConfig};
use wrappings_core::dbuslog::LogMode;
use wrappings_core::desktop;
use wrappings_core::env::Env;
use wrappings_core::error::{Error, LaunchError, PresetError, SchemaError};
use wrappings_core::exec::{HostRunner, Program, Runner};
use wrappings_core::fsatomic;
use wrappings_core::handoff;
use wrappings_core::launch as core_launch;
use wrappings_core::migrate;
use wrappings_core::name::{InstanceName, PresetName};
use wrappings_core::paths::Paths;
use wrappings_core::preset::{self, BUILTIN};
use wrappings_core::scope;
use wrappings_core::state::{DegradedItem, DegradedKind, LaunchOutcome, LaunchRecord};
use wrappings_core::store::{LoadedState, Store};
use wrappings_core::value::{ConfigPath, Timestamp};

use crate::{computer, render};

#[derive(Debug, Parser)]
#[command(
    name = "wrappings",
    version,
    about = "sandbox manager for desktop applications",
    disable_help_subcommand = true
)]
pub(crate) struct Cli {
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) config_home: Option<PathBuf>,
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) data_home: Option<PathBuf>,
    #[arg(long, global = true, value_name = "DIR")]
    pub(crate) runtime_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    pub(crate) timing: bool,
    #[arg(long, global = true, help = "draw the interface without colour")]
    pub(crate) no_color: bool,
    #[arg(long, global = true, help = "draw the interface with ascii only")]
    pub(crate) ascii: bool,
    #[arg(long, global = true, value_name = "MODE", num_args = 0..=1, require_equals = true, default_missing_value = "parsed")]
    pub(crate) dbus_log: Option<LogMode>,
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    #[command(about = "list the instances that exist")]
    List,
    #[command(about = "print one instance and what it is allowed to reach")]
    Show { name: String },
    #[command(about = "create an instance from a preset or from an executable")]
    Create {
        name: String,
        #[arg(long, value_name = "PATH")]
        executable: Option<String>,
        #[arg(long, value_name = "NAME")]
        preset: Option<String>,
        #[arg(long, value_name = "N", requires = "preset")]
        preset_version: Option<u32>,
    },
    #[command(about = "delete an instance and everything it owns")]
    Delete {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    #[command(about = "edit the configuration of an instance in an editor")]
    Edit {
        name: String,
        #[arg(long, value_name = "PROGRAM")]
        editor: Option<String>,
    },
    #[command(about = "report the problems in one instance or in all of them")]
    Validate { name: Option<String> },
    #[command(about = "launch an instance in its sandbox")]
    Run {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<OsString>,
    },
    #[command(hide = true)]
    SandboxExec {
        #[arg(long, hide = true, value_name = "NS")]
        started_at: Option<u64>,
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<OsString>,
    },
    #[command(about = "work with the preset files")]
    Preset {
        #[command(subcommand)]
        command: PresetCommand,
    },
    #[command(about = "generate, inspect and shadow the desktop launchers")]
    Desktop {
        #[command(subcommand)]
        command: DesktopCommand,
    },
    #[command(about = "adopt the instances of an existing bubblejail setup")]
    Migrate {
        #[command(subcommand)]
        command: MigrateCommand,
    },
    #[command(about = "check that this computer can run apps in sandboxes")]
    Doctor,
    #[command(about = "install what wrappings needs from the packages of this system")]
    Setup {
        #[arg(long, help = "do not ask before installing")]
        yes: bool,
    },
    #[command(about = "replace this wrappings with the newest release")]
    Update,
    #[command(hide = true)]
    Place,
    #[command(hide = true)]
    Trial,
}

#[derive(Debug, Subcommand)]
pub(crate) enum MigrateCommand {
    #[command(about = "report what is there to adopt and what an adoption left behind")]
    Detect,
    #[command(about = "adopt one bubblejail instance, cloning its home directory")]
    Adopt {
        name: String,
        #[arg(long, value_name = "NAME", help = "call it something else here")]
        r#as: Option<String>,
        #[arg(long, value_name = "DIR", help = "adopt this directory as the home")]
        home: Option<PathBuf>,
        #[arg(
            long,
            help = "copy the bytes when the filesystem cannot share them, which is slow"
        )]
        copy: bool,
    },
    #[command(about = "move the bubblejail original aside once its instance works")]
    Cleanup { name: String },
    #[command(about = "remove a clone left behind by an interrupted adoption")]
    Discard {
        #[arg(help = "the reserved directory named by migrate detect")]
        directory: String,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum DesktopCommand {
    #[command(about = "report what exists, what drifted and what is shadowed")]
    Status { name: Option<String> },
    #[command(about = "generate or regenerate the launcher of an instance")]
    Sync {
        name: Option<String>,
        #[arg(long, help = "discard an edit made to the generated entry")]
        force: bool,
    },
    #[command(about = "delete the launcher and the autostart entry, and unshadow")]
    Remove { name: String },
    #[command(about = "hide the installed entry and take over its file type defaults")]
    Shadow { name: String },
    #[command(about = "put the installed entry and its file type defaults back")]
    Unshadow { name: String },
    #[command(about = "hide a menu entry, keeping a copy of it")]
    Hide {
        name: String,
        #[arg(value_enum)]
        which: MenuKind,
    },
    #[command(about = "show a menu entry again")]
    Show {
        name: String,
        #[arg(value_enum)]
        which: MenuKind,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum MenuKind {
    Installed,
    Bubblejail,
}

#[derive(Debug, Subcommand)]
pub(crate) enum PresetCommand {
    #[command(about = "list the presets that are installed")]
    List {
        #[arg(long, help = "resolve the executable of each preset on this machine")]
        paths: bool,
    },
    #[command(about = "write any built in preset version that is not installed yet")]
    Sync,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Editors {
    pub(crate) visual: Option<String>,
    pub(crate) editor: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Start {
    pub(crate) at: u64,
    pub(crate) executable: PathBuf,
}

pub(crate) fn run(
    cli: Cli,
    env: Env,
    editors: &Editors,
    start: &Start,
) -> anyhow::Result<ExitCode> {
    let mut forwarded: Vec<OsString> = Vec::new();
    for (flag, value) in [
        ("--config-home", cli.config_home.as_ref()),
        ("--data-home", cli.data_home.as_ref()),
        ("--runtime-dir", cli.runtime_dir.as_ref()),
    ] {
        if let Some(value) = value {
            forwarded.push(OsString::from(flag));
            forwarded.push(value.into());
        }
    }
    if cli.timing {
        forwarded.push(OsString::from("--timing"));
    }
    if let Some(mode) = cli.dbus_log {
        forwarded.push(OsString::from(match mode {
            LogMode::Parsed => "--dbus-log=parsed",
            LogMode::Raw => "--dbus-log=raw",
        }));
    }

    let env = Env {
        config_home: cli.config_home.or(env.config_home),
        data_home: cli.data_home.or(env.data_home),
        runtime_dir: cli.runtime_dir.or(env.runtime_dir),
        ..env
    };

    let in_place = matches!(cli.command, Some(Command::Place | Command::Trial));
    if let Some(from) = computer::runs_in_place(start)
        && !in_place
    {
        let paths = Paths::from_env(&env).map_err(Error::Env)?;
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        return computer::from_single_file(&env, &paths, &from, &arguments);
    }

    let Some(command) = cli.command else {
        if !wrappings_tui::is_terminal() {
            eprintln!(
                "wrappings: stdout is not a terminal, so the interface has nothing to draw on"
            );
            eprintln!();
            eprintln!("{}", Cli::command_help());
            return Ok(ExitCode::from(2));
        }
        return wrappings_tui::run(wrappings_tui::Options {
            env,
            executable: start.executable.clone(),
            forwarded,
            no_colour: cli.no_color,
            ascii: cli.ascii,
        });
    };

    let paths = Paths::from_env(&env).map_err(Error::Env)?;
    let store = Store::new(paths);

    match command {
        Command::Doctor => Ok(computer::doctor(&env, store.paths(), start)),
        Command::Setup { yes } => Ok(computer::set_up(&env, store.paths(), start, yes)),
        Command::Update => computer::update(&env, store.paths(), start),
        Command::Place => computer::place(&env, store.paths(), start),
        Command::Trial => computer::trial(&env, &store, start),
        Command::List => list(&store),
        Command::Show { name } => show(&store, &name),
        Command::Create {
            name,
            executable,
            preset,
            preset_version,
        } => {
            create(&store, &name, executable, preset, preset_version)?;
            let generates = store
                .load(&parse_name(&name)?)
                .map(|loaded| loaded.config.desktop.generate)
                .unwrap_or(false);
            if !generates {
                return Ok(ExitCode::SUCCESS);
            }
            let runner = HostRunner::new(&env);
            let manager = desktop::Manager {
                store: &store,
                runner: &runner,
                program: &start.executable,
            };
            desktop_sync(&manager, Some(&name), false)
        }
        Command::Delete { name, yes } => {
            let runner = HostRunner::new(&env);
            let manager = desktop::Manager {
                store: &store,
                runner: &runner,
                program: &start.executable,
            };
            delete(&manager, &name, yes)
        }
        Command::Edit { name, editor } => edit(&store, &env, editors, &name, editor.as_deref()),
        Command::Validate { name } => validate(&store, name.as_deref()),
        Command::Run { name, arguments } => launch(
            &store,
            &env,
            &name,
            &arguments,
            &Stage {
                timing: cli.timing,
                dbus_log: cli.dbus_log,
                started_at: start.at,
                executable: start.executable.clone(),
                scoped: true,
                forwarded,
            },
        ),
        Command::SandboxExec {
            started_at,
            name,
            arguments,
        } => launch(
            &store,
            &env,
            &name,
            &arguments,
            &Stage {
                timing: cli.timing,
                dbus_log: cli.dbus_log,
                started_at: started_at.unwrap_or(start.at),
                executable: start.executable.clone(),
                scoped: false,
                forwarded,
            },
        ),
        Command::Preset { command } => match command {
            PresetCommand::List { paths } => preset_list(&store, paths),
            PresetCommand::Sync => preset_sync(&store),
        },
        Command::Migrate { command } => {
            let runner = HostRunner::new(&env);
            let root = migrate::root_of(store.paths());
            match command {
                MigrateCommand::Detect => migrate_detect(&store, &root),
                MigrateCommand::Adopt {
                    name,
                    r#as,
                    home,
                    copy,
                } => migrate_adopt(
                    &desktop::Manager {
                        store: &store,
                        runner: &runner,
                        program: &start.executable,
                    },
                    &root,
                    &name,
                    r#as.as_deref(),
                    home,
                    copy,
                ),
                MigrateCommand::Cleanup { name } => migrate_cleanup(&store, &root, &name),
                MigrateCommand::Discard { directory } => migrate_discard(&store, &directory),
            }
        }
        Command::Desktop { command } => {
            let runner = HostRunner::new(&env);
            let manager = desktop::Manager {
                store: &store,
                runner: &runner,
                program: &start.executable,
            };
            match command {
                DesktopCommand::Status { name } => desktop_status(&manager, name.as_deref()),
                DesktopCommand::Sync { name, force } => {
                    desktop_sync(&manager, name.as_deref(), force)
                }
                DesktopCommand::Remove { name } => desktop_remove(&manager, &name),
                DesktopCommand::Shadow { name } => desktop_shadow(&manager, &name),
                DesktopCommand::Unshadow { name } => desktop_unshadow(&manager, &name),
                DesktopCommand::Hide { name, which } => desktop_menu(&manager, &name, which, true),
                DesktopCommand::Show { name, which } => desktop_menu(&manager, &name, which, false),
            }
        }
    }
}

fn desktop_names(
    manager: &desktop::Manager<'_>,
    name: Option<&str>,
) -> anyhow::Result<Vec<InstanceName>> {
    match name {
        Some(raw) => Ok(vec![parse_name(raw)?]),
        None => manager
            .store
            .list()
            .map_err(anyhow::Error::new)
            .context("cannot list the instances"),
    }
}

fn desktop_status(manager: &desktop::Manager<'_>, name: Option<&str>) -> anyhow::Result<ExitCode> {
    let mut failed = false;
    for name in desktop_names(manager, name)? {
        match manager.status(&name) {
            Ok(status) => print!("{}", render::desktop_status(&name, &status)),
            Err(error) => {
                failed = true;
                render::failure(&anyhow::Error::new(error).context(format!("cannot read {name}")));
            }
        }
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn desktop_sync(
    manager: &desktop::Manager<'_>,
    name: Option<&str>,
    force: bool,
) -> anyhow::Result<ExitCode> {
    let every = name.is_none();
    let mut failed = false;
    for name in desktop_names(manager, name)? {
        if every {
            let generates = manager
                .store
                .load(&name)
                .map(|loaded| loaded.config.desktop.generate)
                .unwrap_or(false);
            if !generates {
                continue;
            }
        }
        match manager.sync(&name, force) {
            Ok(synced) => {
                println!("{name}: wrote {}", synced.generated.display());
                if let Some(path) = &synced.autostart {
                    println!("{name}: wrote {}", path.display());
                }
                print!("{}", render::desktop_notes(&name, &synced.notes));
                if let Some(complaint) = synced.database {
                    eprintln!("warning: {complaint}");
                }
            }
            Err(error) => {
                failed = true;
                render::failure(
                    &anyhow::Error::new(error)
                        .context(format!("cannot generate the launcher for {name}")),
                );
            }
        }
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn desktop_remove(manager: &desktop::Manager<'_>, raw: &str) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let removed = manager
        .remove(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot remove the launcher for {name}"))?;
    report_removal(&name, &removed);
    Ok(ExitCode::SUCCESS)
}

fn desktop_shadow(manager: &desktop::Manager<'_>, raw: &str) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let shadowing = manager
        .shadow(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot shadow the installed entry for {name}"))?;
    println!(
        "{name}: {} is hidden by {}",
        shadowing.original.display(),
        shadowing.mask.display()
    );
    for redirected in &shadowing.redirected {
        println!(
            "{name}: {} was opening with {}, and now opens with this instance",
            redirected.mime_type, redirected.previous
        );
    }
    if let Some(complaint) = shadowing.database {
        eprintln!("warning: {complaint}");
    }
    Ok(ExitCode::SUCCESS)
}

fn desktop_unshadow(manager: &desktop::Manager<'_>, raw: &str) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let removed = manager
        .unshadow(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot unshadow the installed entry for {name}"))?;
    report_removal(&name, &removed);
    Ok(ExitCode::SUCCESS)
}

fn desktop_menu(
    manager: &desktop::Manager<'_>,
    raw: &str,
    which: MenuKind,
    hide: bool,
) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    match (which, hide) {
        (MenuKind::Installed, true) => manager.hide_installed(&name),
        (MenuKind::Installed, false) => manager.show_installed(&name),
        (MenuKind::Bubblejail, true) => manager.hide_bubblejail(&name).map(|_| ()),
        (MenuKind::Bubblejail, false) => manager.show_bubblejail(&name).map(|_| ()),
    }
    .map_err(anyhow::Error::new)
    .with_context(|| format!("cannot change the menu entries of {name}"))?;
    let menu = manager.menu(&name).map_err(anyhow::Error::new)?;
    let entries = menu
        .installed
        .iter()
        .map(|entry| ("installed", entry))
        .chain(menu.bubblejail.iter().map(|entry| ("bubblejail", entry)));
    for (kind, entry) in entries {
        println!(
            "{name}: {kind} {} is {}",
            entry.name,
            if entry.hidden { "hidden" } else { "shown" }
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn report_removal(name: &InstanceName, removed: &desktop::Removed) {
    for path in &removed.deleted {
        println!("{name}: removed {}", path.display());
    }
    for restored in &removed.restored {
        println!("{name}: {restored}");
    }
    if let Some(complaint) = &removed.database {
        eprintln!("warning: {complaint}");
    }
}

impl Cli {
    fn command_help() -> String {
        use clap::CommandFactory;
        Self::command().render_help().to_string()
    }
}

fn parse_name(raw: &str) -> anyhow::Result<InstanceName> {
    InstanceName::parse(raw)
        .map_err(Error::Name)
        .with_context(|| format!("{raw} is not a usable instance name"))
}

fn list(store: &Store) -> anyhow::Result<ExitCode> {
    let names = store
        .list()
        .map_err(anyhow::Error::new)
        .context("cannot list the instances")?;
    let mut unreadable = 0;
    for name in names {
        match describe(store, &name) {
            Ok((_, state)) => println!("{}", render::list_line(&name, &state)),
            Err(error) => {
                unreadable += 1;
                println!("{name}  unreadable");
                render::failure(&error);
            }
        }
    }
    Ok(if unreadable == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn describe(store: &Store, name: &InstanceName) -> anyhow::Result<(InstanceConfig, LoadedState)> {
    let loaded = store
        .load(name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot read instance {name}"))?;
    let state = read_state(store, name)?;
    Ok((loaded.config, state))
}

fn show(store: &Store, raw: &str) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let loaded = store
        .load(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot show instance {name}"))?;
    let state = read_state(store, &name)?;
    let divergence = match preset::divergence(store.paths(), &loaded.config) {
        Ok(divergence) => divergence,
        Err(error) => {
            eprintln!("warning: cannot compare {name} with its preset: {error}");
            None
        }
    };
    let uncertain = preset::uncertain(store.paths(), &loaded.config);
    print!(
        "{}",
        render::show(
            &name,
            &loaded.config,
            &state.state,
            divergence.as_ref(),
            &uncertain
        )
    );
    Ok(ExitCode::SUCCESS)
}

fn create(
    store: &Store,
    raw: &str,
    executable: Option<String>,
    preset_name: Option<String>,
    preset_version: Option<u32>,
) -> anyhow::Result<()> {
    let name = parse_name(raw)?;
    let config = match (&preset_name, &executable) {
        (Some(preset_name), _) => from_preset(store, preset_name, preset_version)?,
        (None, Some(executable)) => {
            let mut config = InstanceConfig::desktop_application(
                ConfigPath::from_str(executable)
                    .with_context(|| format!("{executable} is not a usable executable path"))?,
            );
            desktop::complete(store.paths(), &mut config);
            config
        }
        (None, None) => bail!("give --executable or --preset to say what {name} runs"),
    };

    store
        .create(&name, &config)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot create instance {name}"))?;
    println!("created {name}");
    if let Some(summary) = summary_of(store, &config) {
        println!("  {summary}");
    }
    for note in preset::uncertain(store.paths(), &config) {
        println!("  worth checking, {note}");
    }
    Ok(())
}

fn summary_of(store: &Store, config: &InstanceConfig) -> Option<String> {
    let provenance = config.preset.as_ref()?;
    let (preset, _) = preset::load(store.paths(), &provenance.name, provenance.version).ok()?;
    preset.preset.map(|definition| definition.summary)
}

fn from_preset(store: &Store, raw: &str, version: Option<u32>) -> anyhow::Result<InstanceConfig> {
    let preset_name = PresetName::parse(raw)
        .map_err(Error::Name)
        .with_context(|| format!("{raw} is not a usable preset name"))?;
    let installed = preset::latest_version(store.paths(), &preset_name)?;
    if BUILTIN.iter().any(|builtin| {
        builtin.name == raw && installed.is_none_or(|present| present < builtin.version)
    }) {
        preset::sync(store.paths(), BUILTIN)?;
    }
    let version = match version {
        Some(version) => version,
        None => match preset::latest_version(store.paths(), &preset_name)? {
            Some(version) => version,
            None => {
                return Err(Error::Preset(PresetError::NotFound {
                    name: preset_name.as_str().to_owned(),
                })
                .into());
            }
        },
    };
    let (preset, hash) = preset::load(store.paths(), &preset_name, version)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot read preset {preset_name} v{version}"))?;
    preset::instantiate(&preset, &hash, Timestamp::now())
        .with_context(|| format!("preset {preset_name} v{version} carries no definition"))
}

fn delete(manager: &desktop::Manager<'_>, raw: &str, yes: bool) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    if !yes {
        bail!("refusing to delete {name} without --yes");
    }
    if manager.store.exists(&name).map_err(anyhow::Error::new)? {
        manager
            .remove(&name)
            .map_err(anyhow::Error::new)
            .with_context(|| format!("cannot remove the launcher for {name}"))?;
    }
    manager
        .store
        .delete(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot delete instance {name}"))?;
    println!("deleted {name}");
    Ok(ExitCode::SUCCESS)
}

fn edit(
    store: &Store,
    env: &Env,
    editors: &Editors,
    raw: &str,
    chosen: Option<&str>,
) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let mut loaded = store
        .load(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot edit instance {name}"))?;

    let program = chosen
        .or(editors.visual.as_deref())
        .or(editors.editor.as_deref())
        .unwrap_or("vi")
        .to_owned();
    let runtime = store.paths().runtime_dir().map_err(Error::Env)?;
    let owned = format!("edit.{name}");
    let scratch = runtime.join(format!(
        ".{owned}.tmp.{}.{}.toml",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos()
    ));
    let text = config::render(&loaded.config).map_err(Error::Schema)?;
    fsatomic::create_dir_all(&runtime).map_err(Error::Io)?;
    fsatomic::remove_stale_temporaries_for(&runtime, &owned).map_err(Error::Io)?;
    fsatomic::write_atomic(&scratch, &text).map_err(Error::Io)?;

    let runner = HostRunner::new(env);
    let located = match runner.locate(&program) {
        Some(path) => path,
        None if program.contains('/') => PathBuf::from(&program),
        None => bail!("cannot find the editor {program} on PATH"),
    };
    let outcome = runner
        .run_attached(&Program::new(located, [scratch.as_os_str()]))
        .map_err(Error::Io)
        .with_context(|| format!("cannot run the editor {program}"))?;
    if !outcome.succeeded() {
        let _ = std::fs::remove_file(&scratch);
        bail!("the editor {program} exited without saving, {name} is unchanged");
    }

    let edited = std::fs::read_to_string(&scratch)
        .with_context(|| format!("cannot read {}", scratch.display()))?;
    let parsed = config::parse_instance(store.paths().instance_config(&name).as_path(), &edited)
        .map_err(Error::Schema)
        .with_context(|| format!("{name} is unchanged because the edit does not parse"));
    let _ = std::fs::remove_file(&scratch);
    loaded.config = parsed?;

    store
        .save(&mut loaded)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot save instance {name}"))?;
    println!("saved {name}");
    Ok(ExitCode::SUCCESS)
}

fn validate(store: &Store, raw: Option<&str>) -> anyhow::Result<ExitCode> {
    let names = match raw {
        Some(raw) => vec![parse_name(raw)?],
        None => store.list().map_err(anyhow::Error::new)?,
    };
    let mut clean = true;
    for name in names {
        let loaded = match store
            .load(&name)
            .map_err(anyhow::Error::new)
            .with_context(|| format!("cannot read instance {name}"))
        {
            Ok(loaded) => loaded,
            Err(error) => {
                clean = false;
                println!("{name} cannot be read");
                render::failure(&error);
                continue;
            }
        };
        match loaded.config.validate(store.paths()) {
            Ok(()) => println!("{name} is valid"),
            Err(issues) => {
                clean = false;
                let count = issues.len();
                let noun = if count == 1 { "problem" } else { "problems" };
                println!("{name} has {count} {noun}");
                for issue in &issues {
                    print!("{}", render::issue_lines(issue, "  "));
                }
            }
        }
    }
    Ok(if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn preset_list(store: &Store, paths: bool) -> anyhow::Result<ExitCode> {
    let mut missing = false;
    for (name, version) in preset::list(store.paths()).map_err(anyhow::Error::new)? {
        if !paths {
            println!("{name} v{version}");
            continue;
        }
        let (preset, hash) = preset::load(store.paths(), &name, version)?;
        let resolved = preset::instantiate(&preset, &hash, Timestamp::now());
        match resolved {
            Some(config) if Path::new(config.launch.executable.as_str()).exists() => {
                println!("{name} v{version}  {}", config.launch.executable);
            }
            Some(config) => {
                missing = true;
                println!(
                    "{name} v{version}  no candidate found, none of {} exists",
                    candidates(&preset, &config)
                );
            }
            None => {
                missing = true;
                println!("{name} v{version}  carries no preset table");
            }
        }
    }
    if missing {
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

fn candidates(preset: &preset::PresetFile, config: &InstanceConfig) -> String {
    let mut all = vec![config.launch.executable.to_string()];
    if let Some(definition) = &preset.preset {
        all.extend(
            definition
                .executable_candidates
                .iter()
                .map(ToString::to_string),
        );
    }
    all.join(", ")
}

fn migrate_detect(store: &Store, root: &Path) -> anyhow::Result<ExitCode> {
    let found = migrate::detect(root).map_err(anyhow::Error::new)?;
    if found.is_empty() {
        println!("nothing to adopt, {} holds no instances", root.display());
    }
    for candidate in &found {
        let here = InstanceName::parse(&candidate.name)
            .ok()
            .map(|name| store.exists(&name).unwrap_or(false))
            .unwrap_or(false);
        let text = std::fs::read_to_string(&candidate.services).unwrap_or_default();
        let translated = migrate::translate(&text, &candidate.services);
        let note = match (&translated, here) {
            (Err(error), _) => format!("cannot be read, {error}"),
            (Ok(_), true) => "already adopted".to_owned(),
            (Ok(one), false) => {
                let missed = one.untranslated().len();
                if missed == 0 {
                    "ready to adopt".to_owned()
                } else {
                    format!("ready to adopt, {missed} settings have no equivalent here")
                }
            }
        };
        println!(
            "{}  {}  {note}",
            candidate.name,
            candidate.directory.display()
        );
    }
    for held in migrate::interrupted(store.paths()).map_err(anyhow::Error::new)? {
        println!(
            "interrupted adoption at {}, {} bytes cloned from {}",
            held.path.display(),
            held.bytes,
            held.source
                .unwrap_or_else(|| "an unrecorded source".to_owned())
        );
        let directory = held
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "  it holds a copy of that profile and nothing else reads it, remove it with:  wrappings migrate discard {directory}"
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn migrate_adopt(
    manager: &desktop::Manager<'_>,
    root: &Path,
    raw: &str,
    called: Option<&str>,
    home: Option<PathBuf>,
    copy: bool,
) -> anyhow::Result<ExitCode> {
    let store = manager.store;
    let found = migrate::detect(root).map_err(anyhow::Error::new)?;
    let Some(candidate) = found.iter().find(|one| one.name == raw) else {
        bail!(
            "{raw} is not in {}, run wrappings migrate detect to see what is",
            root.display()
        );
    };
    let name = parse_name(called.unwrap_or(raw))?;
    let request = migrate::Request {
        runner: manager.runner,
        store,
        root: root.to_path_buf(),
        candidate: candidate.clone(),
        name,
        home,
        reflink: if copy {
            migrate::Reflink::Auto
        } else {
            migrate::Reflink::Always
        },
        now: Timestamp::now(),
    };
    let adopted = migrate::adopt(&request).map_err(anyhow::Error::new)?;
    print!("{}", render::adoption(&adopted));
    let generates = store
        .load(&adopted.name)
        .map(|loaded| loaded.config.desktop.generate)
        .unwrap_or(false);
    if !generates {
        return Ok(ExitCode::SUCCESS);
    }
    desktop_sync(manager, Some(adopted.name.as_str()), false)
}

fn migrate_discard(store: &Store, directory: &str) -> anyhow::Result<ExitCode> {
    let gone = migrate::discard(store.paths(), directory).map_err(anyhow::Error::new)?;
    println!("removed {}", gone.display());
    Ok(ExitCode::SUCCESS)
}

fn migrate_cleanup(store: &Store, root: &Path, raw: &str) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let moved = migrate::cleanup(store, root, &name).map_err(anyhow::Error::new)?;
    println!("moved {} to {}", moved.from.display(), moved.to.display());
    println!(
        "nothing else here reads that path, delete it yourself when you are ready:  rm -rf {}",
        moved.to.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn preset_sync(store: &Store) -> anyhow::Result<ExitCode> {
    let report = preset::sync(store.paths(), BUILTIN)
        .map_err(anyhow::Error::new)
        .context("cannot write the built in presets")?;
    for (name, version) in &report.written {
        println!("wrote {name} v{version}");
    }
    for (name, version) in &report.newer_than_in_use {
        println!("{name} v{version} is newer than the version in use");
    }
    if report.written.is_empty() {
        println!("every built in preset is already present");
    }
    Ok(ExitCode::SUCCESS)
}

fn read_state(store: &Store, name: &InstanceName) -> anyhow::Result<LoadedState> {
    let loaded = store
        .state(name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot read the recorded state of {name}"))?;
    if let Some(fault) = &loaded.fault {
        render::state_fault(name, fault);
    }
    Ok(loaded)
}

#[derive(Debug, Clone)]
struct Stage {
    timing: bool,
    dbus_log: Option<LogMode>,
    started_at: u64,
    executable: PathBuf,
    scoped: bool,
    forwarded: Vec<OsString>,
}

fn hand_over(
    paths: &Paths,
    name: &InstanceName,
    config: &InstanceConfig,
    arguments: &[OsString],
) -> anyhow::Result<Option<ExitCode>> {
    let socket = paths.instance_agent_socket(name).map_err(Error::Env)?;
    let forwarded: Vec<OsString> = if arguments.is_empty() {
        config.launch.args.iter().map(OsString::from).collect()
    } else {
        arguments.to_vec()
    };
    let reason = match handoff::attempt(&socket, &forwarded) {
        handoff::Outcome::Accepted(_) => return Ok(Some(ExitCode::SUCCESS)),
        handoff::Outcome::Rejected(text) => text,
        handoff::Outcome::Silent => format!(
            "its agent answered nothing within {} seconds",
            handoff::REPLY_BUDGET.as_secs()
        ),
        handoff::Outcome::Unreachable(detail) => {
            if core_launch::hold(paths, name).is_ok() {
                return Ok(None);
            }
            detail
        }
    };
    let error = Error::Launch(LaunchError::HandoffFailed {
        name: name.as_str().to_owned(),
        reason,
    });
    core_launch::refusal(paths, name, &error);
    Err(anyhow::Error::new(error).context(format!("cannot launch instance {name}")))
}

fn launch(
    store: &Store,
    env: &Env,
    raw: &str,
    arguments: &[OsString],
    stage: &Stage,
) -> anyhow::Result<ExitCode> {
    let name = parse_name(raw)?;
    let paths = store.paths();
    paths.runtime_dir().map_err(Error::Env)?;

    let loaded = store
        .load(&name)
        .map_err(anyhow::Error::new)
        .with_context(|| format!("cannot launch instance {name}"))?;
    if let Err(issues) = loaded.config.validate(paths) {
        let error = Error::Schema(SchemaError::Invalid {
            path: paths.instance_config(&name),
            count: issues.len(),
            issues,
        });
        core_launch::refusal(paths, &name, &error);
        return Err(anyhow::Error::new(error).context(format!("cannot launch instance {name}")));
    }

    let runner = HostRunner::new(env);
    let systemd = scope::reachable(paths);
    if stage.scoped {
        if let Err(error) = core_launch::hold(paths, &name) {
            if let Some(code) = hand_over(paths, &name, &loaded.config, arguments)? {
                return Ok(code);
            }
            core_launch::refusal(paths, &name, &error);
            return Err(anyhow::Error::new(error).context(format!("cannot launch instance {name}")));
        }
        if let Some(systemd_run) = runner.locate(scope::PROGRAM)
            && systemd
        {
            return hand_to_scope(paths, &name, &runner, &systemd_run, arguments, stage);
        }
    }

    let mut degraded = Vec::new();
    if stage.scoped {
        degraded.push(DegradedItem {
            at: Timestamp::now(),
            kind: DegradedKind::ScopeUnavailable,
            detail: if systemd {
                format!(
                    "{} was not created, {} is not on PATH",
                    scope::unit_name(&name),
                    scope::PROGRAM
                )
            } else {
                format!(
                    "{} was not created, no systemd user manager is running",
                    scope::unit_name(&name)
                )
            },
        });
    }

    let status = match core_launch::supervise(&core_launch::Launch {
        store,
        runner: &runner,
        env,
        name: &name,
        config: &loaded.config,
        arguments,
        root: Path::new("/"),
        started_at: stage.started_at,
        timing: stage.timing,
        dbus_log: stage.dbus_log,
        already_degraded: degraded,
        announce: true,
    }) {
        Ok(status) => status,
        Err(error) => {
            if !matches!(
                error,
                Error::Launch(
                    LaunchError::MissingProgram { .. } | LaunchError::HelperFailed { .. }
                )
            ) {
                core_launch::refusal(paths, &name, &error);
            }
            return Err(anyhow::Error::new(error).context(format!("cannot launch instance {name}")));
        }
    };
    Ok(ExitCode::from(u8::try_from(status).unwrap_or(1)))
}

fn hand_to_scope(
    paths: &Paths,
    name: &InstanceName,
    runner: &HostRunner,
    systemd_run: &Path,
    arguments: &[OsString],
    stage: &Stage,
) -> anyhow::Result<ExitCode> {
    let unit = scope::unit_name(name);
    core_launch::write_record(
        paths,
        name,
        &LaunchRecord::new(
            LaunchOutcome::HandedToScope,
            Timestamp::now(),
            vec![unit.clone()],
        ),
    );
    let program = scope::command(
        systemd_run,
        &stage.executable,
        name,
        stage.started_at,
        &stage.forwarded,
        arguments,
    );
    let failed = runner.exec(&program);
    let error = Error::Launch(LaunchError::ScopeFailed {
        unit,
        detail: failed.to_string(),
    });
    core_launch::refusal(paths, name, &error);
    Err(anyhow::Error::new(error).context(format!("cannot launch instance {name}")))
}
