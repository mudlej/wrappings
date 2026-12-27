use std::fmt::Write as _;
use std::path::Path;

use crate::env::Env;
use crate::exec::{Outcome, Program, Runner};
use crate::launch::{BWRAP, NOTIFIER};
use crate::network::{self, Isolation};
use crate::paths::Paths;
use crate::portal::{PORTAL_BUS, PORTAL_OBJECT};
use crate::single_file::{VERSION, WINDOW};
use crate::system::System;
use crate::{bridge, desktop, proxy, scope, setup};

pub const TRIAL: &str = "trial";
pub const PROBE: &str = "--probe";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Limited,
    Failed,
    Skipped,
}

impl Status {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Ok => " OK ",
            Self::Limited => "WARN",
            Self::Failed => "FAIL",
            Self::Skipped => "SKIP",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub title: &'static str,
    pub status: Status,
    pub summary: String,
    pub fix: Option<String>,
    pub setup_helps: bool,
    pub output: Option<String>,
}

impl Check {
    fn new(title: &'static str, status: Status, summary: impl Into<String>) -> Self {
        Self {
            title,
            status,
            summary: summary.into(),
            fix: None,
            setup_helps: false,
            output: None,
        }
    }

    fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    fn setup_helps(mut self) -> Self {
        self.setup_helps = true;
        self
    }

    fn output(mut self, output: impl Into<String>) -> Self {
        let output = output.into();
        self.output = (!output.trim().is_empty()).then_some(output);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub facts: Vec<(&'static str, String)>,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn count(&self, status: Status) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == status)
            .count()
    }

    pub fn works(&self) -> bool {
        self.count(Status::Failed) == 0
    }

    pub fn setup_helps(&self) -> bool {
        self.checks.iter().any(|check| check.setup_helps)
    }

    pub fn verdict(&self) -> String {
        let number = |count: usize, word: &str| {
            format!("{count} {word}{}", if count == 1 { "" } else { "s" })
        };
        match (self.count(Status::Failed), self.count(Status::Limited)) {
            (0, 0) => "Everything Wrappings needs is working.".to_owned(),
            (0, limited) => format!(
                "Apps can run in sandboxes, with {}.",
                number(limited, "limit")
            ),
            (failed, _) => format!(
                "Apps cannot run in sandboxes properly yet, {} to fix.",
                number(failed, "problem")
            ),
        }
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (name, value) in &self.facts {
            let _ = writeln!(out, "{:<16}{value}", format!("{name}:"));
        }
        out.push('\n');
        for check in &self.checks {
            let _ = writeln!(
                out,
                "[{}] {}: {}",
                check.status.tag(),
                check.title,
                check.summary
            );
            for line in check.fix.iter().flat_map(|fix| fix.lines()) {
                let _ = writeln!(out, "       {line}");
            }
            for line in check.output.iter().flat_map(|output| output.lines()) {
                let _ = writeln!(out, "       | {line}");
            }
        }
        let _ = writeln!(out, "\n{}", self.verdict());
        out
    }
}

#[derive(Debug)]
pub struct Doctor<'a> {
    pub env: &'a Env,
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub root: &'a Path,
    pub program: &'a Path,
}

impl Doctor<'_> {
    pub fn examine(&self) -> Report {
        let system = System::read(self.root);
        let kernel = self.read("proc/sys/kernel/osrelease");
        let desktop = format!(
            "{} on {}",
            self.env
                .xdg_current_desktop
                .as_deref()
                .unwrap_or("no desktop"),
            self.env.xdg_session_type.as_deref().unwrap_or("no display")
        );
        let mut facts = vec![
            ("Wrappings", VERSION.to_owned()),
            ("System", system.name.clone()),
            ("Kernel", kernel),
            ("Desktop", desktop),
        ];
        for name in [BWRAP, network::PROGRAM, proxy::PROGRAM] {
            if let Some(version) = self.version(name) {
                facts.push((name, version));
            }
        }
        let sandbox = self.sandbox();
        let mut checks = Vec::new();
        if sandbox.status == Status::Ok {
            checks.extend([
                sandbox,
                self.nested(),
                self.network(),
                self.filter(),
                self.portal(),
            ]);
            let blocked = checks.iter().any(|check| check.status == Status::Failed);
            checks.push(if blocked {
                Check::new(LAUNCH, Status::Skipped, "not tried until the above works")
            } else {
                self.launch()
            });
        } else {
            checks.push(sandbox);
            for title in [NESTED, NETWORK, FILTER, PORTAL, LAUNCH] {
                checks.push(Check::new(
                    title,
                    Status::Skipped,
                    "not tried, because sandboxes do not work yet",
                ));
            }
        }
        checks.extend([self.session(), self.manager(), self.tools(), self.window()]);
        Report { facts, checks }
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.root.join(file))
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    fn limited(
        &self,
        seconds: &str,
        program: &Path,
        arguments: Vec<String>,
    ) -> Result<Outcome, String> {
        let mut words = vec![seconds.to_owned(), program.to_string_lossy().into_owned()];
        words.extend(arguments);
        self.runner
            .run(&Program::new("timeout", words))
            .map_err(|error| error.to_string())
    }

    fn version(&self, name: &str) -> Option<String> {
        let outcome = self
            .limited(
                "5",
                &self.runner.locate(name)?,
                vec!["--version".to_owned()],
            )
            .ok()?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&outcome.stdout),
            outcome.stderr_text()
        );
        let line = text.lines().next()?.trim();
        Some(
            line.trim_start_matches(name)
                .trim_start_matches("bubblewrap")
                .trim()
                .to_owned(),
        )
        .filter(|version| !version.is_empty())
    }

    fn sandbox(&self) -> Check {
        let Some(bwrap) = self.runner.locate(BWRAP) else {
            return missing(SANDBOX, Status::Failed, "bubblewrap");
        };
        match self.limited("10", &bwrap, plain_sandbox()) {
            Ok(outcome) if outcome.succeeded() => {
                Check::new(SANDBOX, Status::Ok, "an empty sandbox opens")
            }
            Ok(outcome) => {
                let check = Check::new(SANDBOX, Status::Failed, "an empty sandbox does not open")
                    .output(outcome.stderr_text());
                self.explain_refusal(check)
            }
            Err(reason) => Check::new(SANDBOX, Status::Failed, reason),
        }
    }

    fn explain_refusal(&self, check: Check) -> Check {
        if self.read("proc/sys/user/max_user_namespaces") == "0"
            || self.read("proc/sys/kernel/unprivileged_userns_clone") == "0"
        {
            return check.fix(
                "This system does not let users create sandboxes. The setting is user.max_user_namespaces or kernel.unprivileged_userns_clone, and bwrap needs it switched on.",
            );
        }
        if setup::limits_sandboxes(self.root) {
            return check
                .fix("AppArmor on this system stops programs from creating sandboxes. Wrappings needs a rule that allows it.")
                .setup_helps();
        }
        check
    }

    fn nested(&self) -> Check {
        let (Some(bwrap), Some(unshare)) =
            (self.runner.locate(BWRAP), self.runner.locate("unshare"))
        else {
            return Check::new(NESTED, Status::Skipped, "not tried, unshare is missing");
        };
        let mut words = plain_sandbox();
        words.pop();
        words.extend([unshare.to_string_lossy().into_owned(), "-Ur".to_owned()]);
        words.push("/usr/bin/true".to_owned());
        match self.limited("10", &bwrap, words) {
            Ok(outcome) if outcome.succeeded() => Check::new(
                NESTED,
                Status::Ok,
                "browsers can use their own protection inside a sandbox",
            ),
            Ok(outcome) => {
                let check = Check::new(
                    NESTED,
                    Status::Failed,
                    "browsers and apps built like them will not start",
                )
                .output(outcome.stderr_text());
                self.explain_refusal(check)
            }
            Err(reason) => Check::new(NESTED, Status::Failed, reason),
        }
    }

    fn network(&self) -> Check {
        let (Some(pasta), Some(bwrap)) = (
            self.runner.locate(network::PROGRAM),
            self.runner.locate(BWRAP),
        ) else {
            return missing(NETWORK, Status::Failed, "passt");
        };
        let sandbox = Program::new(bwrap, plain_sandbox());
        let whole = network::wrap(
            &Isolation {
                program: pasta.clone(),
                forward_dns: network::forwards_dns(&self.read("etc/resolv.conf")),
            },
            &sandbox,
        );
        let words = whole
            .args
            .iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect();
        match self.limited("15", &pasta, words) {
            Ok(outcome) if outcome.succeeded() => Check::new(
                NETWORK,
                Status::Ok,
                "apps can have internet through a network of their own",
            ),
            Ok(outcome) => Check::new(NETWORK, Status::Failed, "pasta could not set up a network")
                .output(outcome.stderr_text()),
            Err(reason) => Check::new(NETWORK, Status::Failed, reason),
        }
    }

    fn filter(&self) -> Check {
        if self.runner.locate(proxy::PROGRAM).is_none() {
            return missing(FILTER, Status::Failed, proxy::PROGRAM);
        }
        match self
            .env
            .session_bus_address
            .as_deref()
            .map(proxy::reachable)
        {
            Some(Ok(())) => Check::new(
                FILTER,
                Status::Ok,
                "apps can talk to the desktop through a filter",
            ),
            Some(Err(reason)) => Check::new(FILTER, Status::Failed, reason),
            None => Check::new(FILTER, Status::Failed, "this session has no D-Bus address")
                .fix("Run this from your desktop, not from a plain text login."),
        }
    }

    fn portal(&self) -> Check {
        let Some(program) = self.runner.locate(bridge::DBUS_SEND) else {
            return missing(PORTAL, Status::Limited, "the D-Bus tools");
        };
        let ask = |interface: &str| {
            self.limited(
                "30",
                &program,
                vec![
                    "--session".to_owned(),
                    "--print-reply".to_owned(),
                    "--reply-timeout=25000".to_owned(),
                    format!("--dest={PORTAL_BUS}"),
                    PORTAL_OBJECT.to_owned(),
                    "org.freedesktop.DBus.Properties.Get".to_owned(),
                    format!("string:org.freedesktop.portal.{interface}"),
                    "string:version".to_owned(),
                ],
            )
        };
        match ask("FileChooser") {
            Ok(outcome) if outcome.succeeded() => {}
            Ok(outcome) => {
                return Check::new(
                    PORTAL,
                    Status::Limited,
                    "the desktop's file dialog cannot be used from a sandbox",
                )
                .fix("The desktop portal for your desktop is missing. After installing it, log out and in again.")
                .setup_helps()
                .output(outcome.stderr_text());
            }
            Err(reason) => return Check::new(PORTAL, Status::Limited, reason),
        }
        let address = self.env.session_bus_address.as_deref().unwrap_or_default();
        match bridge::activate(self.runner, address) {
            Ok(()) => Check::new(PORTAL, Status::Ok, "apps can open files you choose"),
            Err(reason) => Check::new(PORTAL, Status::Limited, reason),
        }
    }

    fn launch(&self) -> Check {
        let Ok(runtime) = self.paths.runtime_root() else {
            return Check::new(LAUNCH, Status::Failed, "this session has no runtime folder");
        };
        let folder = runtime.join(format!("wrappings-check-{}", std::process::id()));
        let place = folder.to_string_lossy().into_owned();
        let tried = self.limited(
            "40",
            self.program,
            vec![
                "--config-home".to_owned(),
                format!("{place}/config"),
                "--data-home".to_owned(),
                format!("{place}/data"),
                TRIAL.to_owned(),
            ],
        );
        let _ = std::fs::remove_dir_all(&folder);
        match tried {
            Ok(outcome) if outcome.succeeded() => {
                let limits = String::from_utf8_lossy(&outcome.stdout).trim().to_owned();
                if limits.is_empty() {
                    Check::new(
                        LAUNCH,
                        Status::Ok,
                        "a small program ran in a complete sandbox",
                    )
                } else {
                    Check::new(
                        LAUNCH,
                        Status::Limited,
                        "a small program ran, but parts of the sandbox are missing",
                    )
                    .output(limits)
                }
            }
            Ok(outcome) => Check::new(LAUNCH, Status::Failed, "a small program did not run")
                .output(what_went_wrong(&outcome)),
            Err(reason) => Check::new(LAUNCH, Status::Failed, reason),
        }
    }

    fn session(&self) -> Check {
        if self.env.wayland_display.is_some() {
            return Check::new(SESSION, Status::Ok, "the desktop runs on Wayland");
        }
        Check::new(SESSION, Status::Failed, "the desktop does not run on Wayland").fix(
            "Apps in a sandbox need Wayland to show a window, because it keeps them from watching each other. Choose a Wayland session when you log in.",
        )
    }

    fn manager(&self) -> Check {
        if self.runner.locate(scope::PROGRAM).is_some() && scope::reachable(self.paths) {
            return Check::new(MANAGER, Status::Ok, "systemd looks after each sandbox");
        }
        Check::new(
            MANAGER,
            Status::Limited,
            "systemd does not run for this user, so a crashed app may leave processes behind",
        )
    }

    fn tools(&self) -> Check {
        let absent: Vec<&str> = [
            (NOTIFIER, "libnotify"),
            (desktop::UPDATE_DATABASE, "desktop-file-utils"),
            ("curl", "curl"),
        ]
        .into_iter()
        .filter(|(program, _)| self.runner.locate(program).is_none())
        .map(|(_, package)| package)
        .collect();
        if absent.is_empty() {
            return Check::new(
                TOOLS,
                Status::Ok,
                "notifications, menu entries and updates work",
            );
        }
        missing(TOOLS, Status::Limited, &absent.join(", "))
    }

    fn window(&self) -> Check {
        let program = self.program.with_file_name(WINDOW);
        if !program.is_file() {
            return Check::new(
                WINDOW_TITLE,
                Status::Limited,
                format!("{WINDOW} is not installed"),
            );
        }
        match self.limited("15", &program, vec![PROBE.to_owned()]) {
            Ok(outcome) if outcome.succeeded() => {
                Check::new(WINDOW_TITLE, Status::Ok, "the window can open")
            }
            Ok(outcome) => Check::new(WINDOW_TITLE, Status::Limited, "the window cannot open")
                .fix("It needs GTK 4.14 or newer and libadwaita 1.5 or newer.")
                .setup_helps()
                .output(outcome.stderr_text()),
            Err(reason) => Check::new(WINDOW_TITLE, Status::Limited, reason),
        }
    }
}

const SANDBOX: &str = "Sandboxes";
const NESTED: &str = "Browsers";
const NETWORK: &str = "Separate network";
const FILTER: &str = "Desktop filter";
const PORTAL: &str = "File dialog";
const LAUNCH: &str = "Opening an app";
const SESSION: &str = "Screen";
const MANAGER: &str = "Clean closing";
const TOOLS: &str = "Small tools";
const WINDOW_TITLE: &str = "Wrappings window";

fn plain_sandbox() -> Vec<String> {
    [
        "--unshare-user",
        "--unshare-pid",
        "--ro-bind",
        "/",
        "/",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--",
        "/usr/bin/true",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn what_went_wrong(outcome: &Outcome) -> String {
    let said = format!(
        "{}{}",
        outcome.stderr_text(),
        String::from_utf8_lossy(&outcome.stdout)
    );
    let mut lines: Vec<&str> = Vec::new();
    for line in said.lines() {
        if !line.trim_start().starts_with("hint:") && !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

fn missing(title: &'static str, status: Status, what: &str) -> Check {
    Check::new(title, status, format!("missing {what}")).setup_helps()
}
