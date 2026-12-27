use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use wrappings_core::config::{InstanceConfig, NetworkMode, Windowing};
use wrappings_core::doctor::{self, Doctor, Report, Status};
use wrappings_core::env::Env;
use wrappings_core::error::Error;
use wrappings_core::exec::{HostRunner, Program, Runner};
use wrappings_core::launch;
use wrappings_core::name::InstanceName;
use wrappings_core::paths::Paths;
use wrappings_core::setup::{self, Advice, Plan, Session};
use wrappings_core::single_file::{self, COMMAND, VERSION, WINDOW};
use wrappings_core::store::Store;
use wrappings_core::system::System;
use wrappings_core::update;
use wrappings_core::value::ConfigPath;

use crate::cli::Start;

const ROOT: &str = "/";
const PACKAGED: &str = "/usr/bin/wrappings";

fn examine(env: &Env, paths: &Paths, program: &Path) -> Report {
    let runner = HostRunner::new(env);
    Doctor {
        env,
        paths,
        runner: &runner,
        root: Path::new(ROOT),
        program,
    }
    .examine()
}

fn show(report: &Report) {
    let colour = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    for line in report.text().lines() {
        let painted = [
            (Status::Ok, "32"),
            (Status::Limited, "33"),
            (Status::Failed, "31"),
            (Status::Skipped, "90"),
        ]
        .iter()
        .find_map(|(status, code)| {
            let tag = format!("[{}]", status.tag());
            line.strip_prefix(&tag)
                .filter(|_| colour)
                .map(|rest| format!("\x1b[{code}m{tag}\x1b[0m{rest}"))
        });
        println!("{}", painted.as_deref().unwrap_or(line));
    }
}

fn code_for(report: &Report) -> ExitCode {
    ExitCode::from(u8::from(!report.works()))
}

pub(crate) fn doctor(env: &Env, paths: &Paths, start: &Start) -> ExitCode {
    let report = examine(env, paths, &start.executable);
    show(&report);
    if report.setup_helps() {
        println!(
            "Run {} to install what is missing.",
            command(start, "setup")
        );
    }
    code_for(&report)
}

fn command(start: &Start, what: &str) -> String {
    let program = &start.executable;
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| Some(folder.as_path()) == program.parent())
    });
    if on_path {
        format!("{COMMAND} {what}")
    } else {
        format!("{} {what}", program.display())
    }
}

pub(crate) fn set_up(env: &Env, paths: &Paths, start: &Start, yes: bool) -> ExitCode {
    println!("Checking this computer...\n");
    let before = examine(env, paths, &start.executable);
    show(&before);
    if !before.setup_helps() {
        return code_for(&before);
    }
    let system = System::read(Path::new(ROOT));
    let plan = match advice(env, paths, &system) {
        Advice::Install(plan) => plan,
        Advice::ByHand(what) => {
            println!("\n{what}");
            return ExitCode::from(2);
        }
        Advice::Unknown => {
            println!(
                "\nWrappings does not know how to install packages on {}. Install these yourself:",
                system.name
            );
            for component in setup::COMPONENTS {
                println!("  {component}");
            }
            return ExitCode::from(2);
        }
    };
    println!("\nThese commands install what is missing, as administrator:");
    for step in &plan.steps {
        println!("  {}", step.command.join(" "));
    }
    for note in &plan.notes {
        println!("{note}");
    }
    if !yes && !confirmed() {
        println!("Nothing was changed.");
        return ExitCode::from(2);
    }
    if let Err(reason) = install(env, &plan, yes) {
        println!("\n{reason}");
        return ExitCode::from(2);
    }
    println!("\nChecking again...\n");
    let again = Command::new(&start.executable).arg("doctor").status();
    ExitCode::from(u8::from(!again.is_ok_and(|status| status.success())))
}

fn advice(env: &Env, paths: &Paths, system: &System) -> Advice {
    let root = Path::new(ROOT);
    let desktop = env.xdg_current_desktop.as_deref().unwrap_or_default();
    let plain = setup::advice(root, system, desktop);
    setup::with_rule(plain.clone(), root, paths, &HostRunner::new(env)).unwrap_or(plain)
}

fn install(env: &Env, plan: &Plan, unattended: bool) -> Result<(), String> {
    let session = Session {
        unattended,
        terminal: std::fs::File::open("/dev/tty").is_ok(),
    };
    let runner = HostRunner::new(env);
    let commands = setup::as_administrator(plan, session, &runner)
        .ok_or("Neither sudo nor pkexec was found. Run the commands above as root.")?;
    for command in commands {
        let outcome = runner
            .run_attached(&command)
            .map_err(|error| error.to_string())?;
        if !outcome.succeeded() {
            return Err(plan.if_it_fails.clone().unwrap_or_else(|| {
                "The package manager did not finish. Its messages are above.".to_owned()
            }));
        }
    }
    Ok(())
}

fn confirmed() -> bool {
    if !std::io::stdin().is_terminal() {
        println!("Add --yes to run them without being asked.");
        return false;
    }
    print!("Run them now? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

pub(crate) fn update(env: &Env, paths: &Paths, start: &Start) -> anyhow::Result<ExitCode> {
    if !single_file::updates_itself(paths, &start.executable) {
        println!(
            "This copy did not come from the single file. Update it the way you installed it."
        );
        return Ok(ExitCode::from(2));
    }
    let runner = HostRunner::new(env);
    let newest = update::newest(paths, &runner, Duration::ZERO)
        .map_err(|reason| anyhow::anyhow!("cannot look for a new version, {reason}"))?;
    let Some(version) = newest else {
        println!("Wrappings {VERSION} is the newest version.");
        return Ok(ExitCode::SUCCESS);
    };
    println!("Updating Wrappings {VERSION} to {version}...");
    update::install(paths, &runner, &version)
        .map_err(|reason| anyhow::anyhow!("cannot update, {reason}"))?;
    println!(
        "Wrappings is now {version}. Open apps keep running and use it from their next start."
    );
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn place(env: &Env, paths: &Paths, start: &Start) -> anyhow::Result<ExitCode> {
    let from = start.executable.parent().unwrap_or(Path::new(ROOT));
    single_file::place(paths, &HostRunner::new(env), from)?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn trial(env: &Env, store: &Store, start: &Start) -> anyhow::Result<ExitCode> {
    let name = InstanceName::parse("wrappings-check").map_err(Error::Name)?;
    let mut config = InstanceConfig::desktop_application("/usr/bin/true".parse::<ConfigPath>()?);
    config.audio = true;
    config.network.mode = NetworkMode::Isolated;
    config.desktop.generate = false;
    if env.wayland_display.is_none() {
        config.windowing = Windowing::None;
    }
    let loaded = store.create(&name, &config)?;
    let status = launch::supervise(&launch::Launch {
        store,
        runner: &HostRunner::new(env),
        env,
        name: &name,
        config: &loaded.config,
        arguments: &[],
        root: Path::new(ROOT),
        started_at: start.at,
        timing: false,
        dbus_log: None,
        already_degraded: Vec::new(),
        announce: false,
    });
    let _ = std::fs::remove_dir_all(
        store
            .paths()
            .instance_runtime_dir(&name)
            .map_err(Error::Env)?,
    );
    let _ = std::fs::remove_file(
        store
            .paths()
            .instance_runtime_lock(&name)
            .map_err(Error::Env)?,
    );
    for item in store.state(&name)?.state.degraded {
        println!("{}", launch::describe(&item));
    }
    Ok(ExitCode::from(u8::try_from(status?).unwrap_or(1)))
}

pub(crate) fn from_single_file(
    env: &Env,
    paths: &Paths,
    from: &Path,
    arguments: &[OsString],
) -> anyhow::Result<ExitCode> {
    let runner = HostRunner::new(env);
    let folder = if Path::new(PACKAGED).is_file() {
        Path::new(PACKAGED).with_file_name("")
    } else {
        let first = single_file::placed_version(paths).is_none();
        single_file::place(paths, &runner, from)?;
        if first {
            eprintln!(
                "Wrappings is now in your application menu. You can delete the downloaded file."
            );
        }
        single_file::folder(paths)
    };
    if !arguments.is_empty() {
        return Err(become_program(&folder.join(COMMAND), arguments).into());
    }
    open_window(env, paths, &runner, &folder)
}

fn become_program(program: &Path, arguments: &[OsString]) -> std::io::Error {
    Command::new(program)
        .args(arguments)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("ARGV0")
        .env_remove("OWD")
        .exec()
}

fn open_window(
    env: &Env,
    paths: &Paths,
    runner: &HostRunner,
    folder: &Path,
) -> anyhow::Result<ExitCode> {
    let window = folder.join(WINDOW);
    let opens = || {
        runner
            .run(&Program::new(&window, [doctor::PROBE]))
            .is_ok_and(|outcome| outcome.succeeded())
    };
    if !opens() {
        let installed = std::io::stdin().is_terminal() || offer(env, paths, runner);
        if !installed || !opens() {
            eprintln!("The window needs GTK 4.14 or newer and libadwaita 1.5 or newer.");
            eprintln!(
                "Run {} setup to install what is missing.",
                folder.join(COMMAND).display()
            );
            return Ok(ExitCode::from(1));
        }
    }
    Err(become_program(&window, &[]).into())
}

fn offer(env: &Env, paths: &Paths, runner: &HostRunner) -> bool {
    let Advice::Install(plan) = advice(env, paths, &System::read(Path::new(ROOT))) else {
        return false;
    };
    let question = "Wrappings needs a few packages from your system. Install them now?";
    let asks: [(&str, &[&str]); 2] = [
        ("kdialog", &["--title", "Wrappings", "--yesno", question]),
        (
            "zenity",
            &["--question", "--title", "Wrappings", "--text", question],
        ),
    ];
    let Some((program, words)) = asks
        .iter()
        .find_map(|(name, words)| Some((runner.locate(name)?, words)))
    else {
        return false;
    };
    let agreed = runner
        .run(&Program::new(program, words.iter()))
        .is_ok_and(|outcome| outcome.succeeded());
    agreed && install(env, &plan, true).is_ok()
}

pub(crate) fn runs_in_place(start: &Start) -> Option<PathBuf> {
    let from = single_file::running_from()?;
    (start.executable.parent() == Some(&from)).then_some(from)
}
