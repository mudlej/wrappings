use std::collections::BTreeMap;
use std::ffi::OsString;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};

use rustix::fs::inotify;

use crate::env::Env;
use crate::error::Error;
use crate::fsatomic;
use crate::name::InstanceName;
use crate::paths::Paths;

pub const CONFIG_DIR: &str = "/run/wrappings/xdg";
const KDE_COLOURS: &str = "kdeglobals";
const KDE_POINTER: &str = "kcminputrc";
const CONFIG_ENTRIES: &[&str] = &[
    "gtk-3.0",
    "gtk-4.0",
    "fontconfig",
    "klassy",
    "Kvantum",
    "qt5ct",
    "qt6ct",
];
const DATA_ENTRIES: &[&str] = &["icons", "themes", "fonts", "color-schemes"];
const HOME_ENTRIES: &[&str] = &[".icons", ".themes", ".fonts"];
const PRIVATE_FILES: &[&str] = &["gtk-3.0/bookmarks", "gtk-4.0/bookmarks"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Theme {
    pub config: Option<PathBuf>,
    pub binds: Vec<(PathBuf, PathBuf)>,
    pub hidden: Vec<PathBuf>,
    pub search: Vec<PathBuf>,
}

pub fn gather(paths: &Paths, env: &Env, name: &InstanceName) -> Result<Theme, Error> {
    let home = paths.home();
    let mut theme = Theme::default();
    for (root, dest, entries) in [
        (
            paths.config_home().to_path_buf(),
            home.join(".config"),
            CONFIG_ENTRIES,
        ),
        (
            paths.data_home().to_path_buf(),
            home.join(".local/share"),
            DATA_ENTRIES,
        ),
        (home.to_path_buf(), home.to_path_buf(), HOME_ENTRIES),
    ] {
        for entry in entries {
            let source = root.join(entry);
            if source.is_dir() {
                theme.binds.push((source, dest.join(entry)));
            }
        }
    }
    for file in PRIVATE_FILES {
        if paths.config_home().join(file).is_file() {
            theme.hidden.push(home.join(".config").join(file));
        }
    }

    theme.search = configured(env)
        .into_iter()
        .filter(|directory| shared(directory))
        .collect();
    theme.config = refresh(paths, env, name)?;
    Ok(theme)
}

pub fn refresh(paths: &Paths, env: &Env, name: &InstanceName) -> Result<Option<PathBuf>, Error> {
    let layers = layers(paths, env);
    let directory = paths.instance_runtime_dir(name)?.join("xdg");
    let mut written = None;
    for (file, keep) in [
        (KDE_COLOURS, is_appearance as fn(&str) -> bool),
        (KDE_POINTER, |group| group == "Mouse"),
    ] {
        let texts: Vec<String> = layers
            .iter()
            .filter_map(|layer| std::fs::read_to_string(layer.join(file)).ok())
            .collect();
        if texts.is_empty() {
            continue;
        }
        fsatomic::create_dir_all(&directory)?;
        fsatomic::write_replacing(&directory.join(file), &merge(&texts, keep))?;
        written = Some(directory.clone());
    }
    Ok(written)
}

pub fn follow(paths: Paths, env: Env, name: InstanceName) {
    std::thread::spawn(move || {
        let Ok(watch) = inotify::init(inotify::CreateFlags::CLOEXEC) else {
            return;
        };
        for layer in layers(&paths, &env) {
            let _ = inotify::add_watch(
                &watch,
                &layer,
                inotify::WatchFlags::CLOSE_WRITE | inotify::WatchFlags::MOVED_TO,
            );
        }
        let mut space = [MaybeUninit::uninit(); 4096];
        let mut events = inotify::Reader::new(&watch, &mut space);
        while let Ok(event) = events.next() {
            let concerns_us = event
                .file_name()
                .and_then(|file| file.to_str().ok())
                .is_some_and(|file| file == KDE_COLOURS || file == KDE_POINTER);
            if concerns_us {
                let _ = refresh(&paths, &env, &name);
            }
        }
    });
}

fn configured(env: &Env) -> Vec<PathBuf> {
    env.config_dirs
        .clone()
        .unwrap_or_else(|| vec![PathBuf::from("/etc/xdg")])
}

fn layers(paths: &Paths, env: &Env) -> Vec<PathBuf> {
    let mut layers: Vec<PathBuf> = configured(env)
        .into_iter()
        .rev()
        .filter(|directory| !shared(directory))
        .collect();
    layers.push(paths.config_home().to_path_buf());
    layers
}

impl Theme {
    pub fn config_dirs(&self) -> OsString {
        let mut directories = Vec::new();
        if self.config.is_some() {
            directories.push(PathBuf::from(CONFIG_DIR));
        }
        if self.search.is_empty() {
            directories.push(PathBuf::from("/etc/xdg"));
        }
        directories.extend(self.search.iter().cloned());
        std::env::join_paths(directories).unwrap_or_else(|_| OsString::from("/etc/xdg"))
    }
}

fn shared(directory: &Path) -> bool {
    directory.starts_with("/etc") || directory.starts_with("/usr")
}

pub fn is_appearance(group: &str) -> bool {
    matches!(group, "General" | "KDE" | "Icons" | "WM" | "Toolbar style")
        || group.starts_with("Colors:")
        || group.starts_with("ColorEffects:")
}

pub fn merge(texts: &[String], keep: impl Fn(&str) -> bool) -> String {
    let mut groups: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for text in texts {
        let mut current: Option<String> = None;
        for line in text.lines() {
            let line = line.trim();
            if let Some(group) = group_of(line) {
                current = keep(group).then(|| group.to_owned());
                continue;
            }
            let (Some(group), Some((key, value))) = (&current, line.split_once('=')) else {
                continue;
            };
            groups
                .entry(group.clone())
                .or_default()
                .insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    let mut merged = String::new();
    for (group, keys) in groups {
        merged.push_str(&format!("[{group}]\n"));
        for (key, value) in keys {
            merged.push_str(&format!("{key}={value}\n"));
        }
        merged.push('\n');
    }
    merged
}

pub fn without_appearance(text: &str) -> String {
    let mut kept = String::new();
    let mut dropping = false;
    for line in text.lines() {
        if let Some(group) = group_of(line.trim()) {
            dropping = is_appearance(group);
        }
        if !dropping {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

fn group_of(line: &str) -> Option<&str> {
    line.strip_prefix('[')?.strip_suffix(']')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_layers_win_and_private_groups_are_dropped() {
        let merged = merge(
            &[
                "[General]\nColorScheme=Light\nfont=A\n".to_owned(),
                "[General]\nColorScheme=Dark\n\n[KFileDialog Settings]\nRecent=/secret\n\n[Colors:Header][Inactive]\nBackgroundNormal=1,2,3\n".to_owned(),
            ],
            is_appearance,
        );
        assert!(merged.contains("ColorScheme=Dark\n"));
        assert!(merged.contains("font=A\n"));
        assert!(merged.contains("[Colors:Header][Inactive]\nBackgroundNormal=1,2,3\n"));
        assert!(!merged.contains("secret"));
        assert!(!merged.contains("Light"));
    }

    #[test]
    fn a_stale_colour_copy_loses_only_its_appearance() {
        assert_eq!(
            without_appearance(
                "[Colors:View]\nBackgroundNormal=1,1,1\n\n[KFileDialog Settings]\nSort=1\n[Icons]\nTheme=x\n"
            ),
            "[KFileDialog Settings]\nSort=1\n"
        );
    }
}
