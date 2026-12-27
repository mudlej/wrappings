use std::path::Path;

use crate::error::Error;
use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::paths::Paths;
use crate::system::System;

pub const COMPONENTS: &[&str] = &[
    "bubblewrap, which provides bwrap",
    "xdg-dbus-proxy",
    "passt, which provides pasta",
    "xdg-desktop-portal, with the part for your desktop",
    "the D-Bus tools, which provide dbus-send",
    "libnotify, which provides notify-send",
    "desktop-file-utils",
    "GTK 4.14 or newer and libadwaita 1.5 or newer, for the window",
    "curl, for updates",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub command: Vec<String>,
    pub unattended: Vec<String>,
}

impl Step {
    fn new(start: &[&str], unattended: &[&str], packages: &[&str]) -> Self {
        let line = |start: &[&str]| {
            start
                .iter()
                .chain(packages)
                .map(|word| (*word).to_owned())
                .collect()
        };
        Self {
            command: line(start),
            unattended: line(unattended),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub notes: Vec<String>,
    pub if_it_fails: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Advice {
    Install(Plan),
    ByHand(String),
    Unknown,
}

const ARCH: &[&str] = &[
    "bubblewrap",
    "xdg-dbus-proxy",
    "passt",
    "xdg-desktop-portal",
    "dbus",
    "libnotify",
    "desktop-file-utils",
    "gtk4",
    "libadwaita",
    "curl",
];
const FEDORA: &[&str] = &[
    "bubblewrap",
    "xdg-dbus-proxy",
    "passt",
    "xdg-desktop-portal",
    "dbus-tools",
    "libnotify",
    "desktop-file-utils",
    "gtk4",
    "libadwaita",
    "curl",
];
const SUSE: &[&str] = &[
    "bubblewrap",
    "xdg-dbus-proxy",
    "passt",
    "xdg-desktop-portal",
    "dbus-1-tools",
    "libnotify-tools",
    "desktop-file-utils",
    "libgtk-4-1",
    "libadwaita-1-0",
    "curl",
];
const APT: &[&str] = &[
    "bubblewrap",
    "xdg-dbus-proxy",
    "passt",
    "xdg-desktop-portal",
    "dbus-bin",
    "libnotify-bin",
    "desktop-file-utils",
    "libgtk-4-1",
    "libadwaita-1-0",
    "adwaita-icon-theme",
    "librsvg2-common",
    "curl",
];

const APT_INSTALL: &[&str] = &[
    "apt-get",
    "install",
    "--no-install-recommends",
    "--no-remove",
    "--no-upgrade",
    "-o",
    "DPkg::Lock::Timeout=120",
];
const APT_INSTALL_UNATTENDED: &[&str] = &[
    "env",
    "DEBIAN_FRONTEND=noninteractive",
    "apt-get",
    "install",
    "-y",
    "--no-install-recommends",
    "--no-remove",
    "--no-upgrade",
    "-o",
    "DPkg::Lock::Timeout=120",
];

fn portal_part(desktop: &str) -> &'static str {
    let is = |name: &str| {
        desktop
            .split(':')
            .any(|part| part.eq_ignore_ascii_case(name))
    };
    if is("KDE") {
        "xdg-desktop-portal-kde"
    } else if is("GNOME") {
        "xdg-desktop-portal-gnome"
    } else {
        "xdg-desktop-portal-gtk"
    }
}

const RULE: &str = include_str!("../../../packaging/apparmor-rule");
const RULE_PLACE: &str = "/etc/apparmor.d/wrappings";

pub fn limits_sandboxes(root: &Path) -> bool {
    std::fs::read_to_string(root.join("proc/sys/kernel/apparmor_restrict_unprivileged_userns"))
        .is_ok_and(|text| text.trim() == "1")
}

pub fn with_rule(
    advice: Advice,
    root: &Path,
    paths: &Paths,
    runner: &dyn Runner,
) -> Result<Advice, Error> {
    let (Advice::Install(mut plan), true) = (advice.clone(), limits_sandboxes(root)) else {
        return Ok(advice);
    };
    let Some(parser) = runner.locate("apparmor_parser").or_else(|| {
        Some("/usr/sbin/apparmor_parser".into()).filter(|path: &std::path::PathBuf| path.is_file())
    }) else {
        return Ok(advice);
    };
    let written = paths.data_dir().join("apparmor-rule");
    fsatomic::create_dir_all(paths.data_dir())?;
    fsatomic::write_atomic(&written, RULE)?;
    let step = |words: &[&str]| Step::new(words, words, &[]);
    let written = written.to_string_lossy();
    plan.steps
        .push(step(&[&parser.to_string_lossy(), "-r", &written]));
    plan.steps
        .push(step(&["install", "-m644", &written, RULE_PLACE]));
    plan.notes.push(
        "This system stops programs from creating sandboxes. The last two commands add a rule that allows it for Wrappings and the apps it runs."
            .to_owned(),
    );
    Ok(Advice::Install(plan))
}

pub fn advice(root: &Path, system: &System, desktop: &str) -> Advice {
    let portal = portal_part(desktop);
    let with = |packages: &[&'static str]| -> Vec<&'static str> {
        packages.iter().copied().chain([portal]).collect()
    };
    if system.is_like("arch") {
        let step = Step::new(
            &["pacman", "-Syu", "--needed"],
            &["pacman", "-Syu", "--needed", "--noconfirm"],
            &with(ARCH),
        );
        return Advice::Install(Plan {
            if_it_fails: Some(format!(
                "If pacman stopped at a question, run this in a terminal to answer it:\n  sudo {}",
                step.command.join(" ")
            )),
            steps: vec![step],
            notes: vec![
                "Arch-based systems only install packages reliably together with a full update, so this updates everything else too. Restart the computer afterwards if it brings a new kernel."
                    .to_owned(),
            ],
        });
    }
    if system.is_like("fedora") {
        let packages = with(FEDORA);
        if root.join("run/ostree-booted").exists() {
            return Advice::ByHand(format!(
                "Packages on this system are added to the system image and need a restart:\n  sudo rpm-ostree install --idempotent --allow-inactive {}",
                packages.join(" ")
            ));
        }
        return Advice::Install(Plan {
            steps: vec![Step::new(
                &["dnf", "install"],
                &["dnf", "install", "-y"],
                &packages,
            )],
            ..Plan::default()
        });
    }
    if system.is_like("suse") {
        let packages = with(SUSE);
        if system.variant == "transactional" || system.is_like("opensuse-microos") {
            return Advice::ByHand(format!(
                "Packages on this system are added to a new snapshot and need a restart:\n  sudo transactional-update pkg install {}",
                packages.join(" ")
            ));
        }
        return Advice::Install(Plan {
            steps: vec![Step::new(
                &["zypper", "install"],
                &["zypper", "--non-interactive", "install"],
                &packages,
            )],
            ..Plan::default()
        });
    }
    if system.is_like("debian") || system.is_like("ubuntu") {
        return Advice::Install(Plan {
            steps: vec![
                Step::new(&["apt-get", "update"], &["apt-get", "update"], &[]),
                Step::new(APT_INSTALL, APT_INSTALL_UNATTENDED, &with(APT)),
            ],
            ..Plan::default()
        });
    }
    Advice::Unknown
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub unattended: bool,
    pub terminal: bool,
}

pub fn as_administrator(
    plan: &Plan,
    session: Session,
    runner: &dyn Runner,
) -> Option<Vec<Program>> {
    let steps: Vec<&Vec<String>> = plan
        .steps
        .iter()
        .map(|step| {
            if session.unattended {
                &step.unattended
            } else {
                &step.command
            }
        })
        .collect();
    let sudo = runner.locate("sudo").filter(|sudo| {
        session.terminal
            || runner
                .run(&Program::new(sudo, ["-n", "true"]))
                .is_ok_and(|outcome| outcome.succeeded())
    });
    if let Some(sudo) = sudo {
        return Some(
            steps
                .iter()
                .map(|step| Program::new(&sudo, step.iter()))
                .collect(),
        );
    }
    let pkexec = runner.locate("pkexec")?;
    let script = steps
        .iter()
        .map(|step| {
            step.iter()
                .map(|word| format!("'{}'", word.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join(" && ");
    Some(vec![Program::new(pkexec, ["/bin/sh", "-c", &script])])
}
