use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::config::InstanceConfig;
use crate::desktop::{
    self, Associations, DEFAULT_APPLICATIONS, Manager, Source, mask_for, mask_text, names,
    redirect, restore, update_database, write_text,
};
use crate::entry::{self, Arg, Entry, Exec};
use crate::error::{DesktopError, Error, IoAction, IoResultExt};
use crate::fsatomic;
use crate::handlers::{self, Handlers};
use crate::migrate;
use crate::name::InstanceName;
use crate::paths::{Paths, entry_name};
use crate::state::{KeptEntry, Redirected, ShadowedEntry};
use crate::value::{ConfigPath, Timestamp};

pub const KEPT_ENTRIES: &str = "hidden-entries";
pub const WEB_LINKS: [&str; 2] = ["x-scheme-handler/http", "x-scheme-handler/https"];

const BUBBLEJAIL: &str = "bubblejail";
const EXTRA_BINDS: &str = "--debug-bwrap-args";
const OLD_NAME_MARKS: [&str; 2] = [" (bubble)", " (bubblejail)"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub name: String,
    pub path: PathBuf,
    pub hidden: bool,
    pub covered: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menu {
    pub installed: Option<MenuEntry>,
    pub bubblejail: Vec<MenuEntry>,
    pub web_links: Option<bool>,
}

pub fn is_mask(path: &Path) -> bool {
    let Some(parsed) = read_entry(path) else {
        return false;
    };
    let set = |key| parsed.value(entry::DESKTOP_ENTRY, key) == Some("true");
    set("NoDisplay") && set("Hidden") && parsed.value(entry::DESKTOP_ENTRY, "Exec").is_none()
}

pub fn bubblejail_instance(text: &str) -> Option<String> {
    named_in(&bubblejail_words(text)?).map(str::to_owned)
}

pub fn named_in(words: &[String]) -> Option<&str> {
    if words.first().map(String::as_str) != Some("run") {
        return None;
    }
    match words.iter().position(|word| word == "--") {
        Some(at) => words.get(at + 1),
        None => words.iter().skip(1).find(|word| !word.starts_with('-')),
    }
    .map(String::as_str)
}

pub fn extra_binds(text: &str) -> Vec<ConfigPath> {
    let Some(words) = bubblejail_words(text) else {
        return Vec::new();
    };
    words
        .iter()
        .enumerate()
        .filter(|(_, word)| *word == EXTRA_BINDS)
        .filter_map(|(at, _)| {
            let kind = words.get(at + 1)?;
            let from = words.get(at + 2)?;
            let to = words.get(at + 3)?;
            (matches!(kind.as_str(), "bind" | "dev-bind") && from == to)
                .then(|| ConfigPath::from_str(from).ok())
                .flatten()
        })
        .collect()
}

pub fn bubblejail_entries(paths: &Paths, name: &str) -> Vec<Source> {
    let Ok(entries) = std::fs::read_dir(paths.applications_dir()) else {
        return Vec::new();
    };
    let mut found: Vec<Source> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "desktop"))
        .filter_map(|path| Source::read(&path).ok())
        .filter(|source| bubblejail_instance(&source.text).as_deref() == Some(name))
        .collect();
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found
}

pub fn name_from_bubblejail(paths: &Paths, name: &str) -> Option<String> {
    let source = bubblejail_entries(paths, name).into_iter().next()?;
    let mut shown = shown_name(&source.text)?;
    for mark in OLD_NAME_MARKS {
        if let Some(stem) = shown.strip_suffix(mark) {
            shown = stem.to_owned();
        }
    }
    (!shown.trim().is_empty()).then_some(shown)
}

fn bubblejail_words(text: &str) -> Option<Vec<String>> {
    let exec = Entry::parse(text)
        .ok()?
        .unescaped(entry::DESKTOP_ENTRY, "Exec")
        .and_then(|exec| Exec::parse(&exec).ok())?;
    let program = exec.program().and_then(Arg::literal)?;
    if Path::new(program).file_name()? != BUBBLEJAIL {
        return None;
    }
    let words: Vec<String> = exec
        .args
        .iter()
        .skip(1)
        .filter_map(Arg::literal)
        .map(str::to_owned)
        .collect();
    (words.first().map(String::as_str) == Some("run")).then_some(words)
}

fn read_entry(path: &Path) -> Option<Entry> {
    Entry::parse(&std::fs::read_to_string(path).ok()?).ok()
}

fn shown_name(text: &str) -> Option<String> {
    Entry::parse(text)
        .ok()?
        .unescaped(entry::DESKTOP_ENTRY, "Name")
}

fn basename_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn installed_twin(paths: &Paths, basename: &str) -> Option<PathBuf> {
    paths
        .data_dirs()
        .iter()
        .map(|directory| directory.join("applications").join(basename))
        .find(|candidate| {
            candidate.is_file() && candidate.parent() != Some(paths.applications_dir())
        })
}

fn remember(opened: &mut Vec<Redirected>, more: impl IntoIterator<Item = Redirected>) {
    for record in more {
        if !opened.iter().any(|held| held.mime_type == record.mime_type) {
            opened.push(record);
        }
    }
}

impl Manager<'_> {
    fn bubblejail_name(&self, name: &InstanceName) -> Result<String, Error> {
        let held = self.store.state(name)?.state;
        Ok(held
            .adopted_from
            .as_ref()
            .map(|record| basename_of(&record.source))
            .filter(|found| !found.is_empty())
            .unwrap_or_else(|| name.as_str().to_owned()))
    }

    pub fn installed_entry(
        &self,
        name: &InstanceName,
        config: &InstanceConfig,
    ) -> Result<Option<PathBuf>, Error> {
        Ok(self
            .store
            .state(name)?
            .state
            .desktop_entry
            .map(|record| record.source_path)
            .filter(|path| path.is_file())
            .or_else(|| self.source_of(name, config))
            .filter(|path| path.parent() != Some(self.paths().applications_dir())))
    }

    pub fn menu(&self, name: &InstanceName) -> Result<Menu, Error> {
        let config = self.store.load(name)?.config;
        let held = self.store.state(name)?.state;
        let source = self.installed_entry(name, &config)?;
        let ours = entry_name(&self.identity(name));

        let installed = source.as_ref().and_then(|path| {
            let mask = mask_for(self.paths(), path).ok()?;
            let covered = mask.is_file() && !is_mask(&mask);
            Some(MenuEntry {
                name: shown_name(&std::fs::read_to_string(path).ok()?)?,
                path: path.clone(),
                hidden: mask.is_file(),
                covered,
            })
        });

        let mut bubblejail: Vec<MenuEntry> =
            bubblejail_entries(self.paths(), &self.bubblejail_name(name)?)
                .into_iter()
                .map(|source| MenuEntry {
                    name: shown_name(&source.text).unwrap_or_default(),
                    path: source.path,
                    hidden: false,
                    covered: false,
                })
                .collect();
        for kept in held.kept.iter().filter(|kept| kept.bubblejail) {
            if !bubblejail.iter().any(|shown| shown.path == kept.path) {
                bubblejail.push(MenuEntry {
                    name: std::fs::read_to_string(&kept.kept)
                        .ok()
                        .and_then(|text| shown_name(&text))
                        .unwrap_or_default(),
                    path: kept.path.clone(),
                    hidden: true,
                    covered: false,
                });
            }
        }

        let web_links = source.as_deref().and_then(read_entry).and_then(|parsed| {
            parsed
                .list(entry::DESKTOP_ENTRY, "MimeType")
                .iter()
                .any(|kind| kind == WEB_LINKS[1])
                .then(|| {
                    let handlers = Handlers::read(self.paths());
                    WEB_LINKS
                        .iter()
                        .all(|kind| handlers.opens(self.paths(), kind).as_ref() == Some(&ours))
                })
        });

        Ok(Menu {
            installed,
            bubblejail,
            web_links,
        })
    }

    pub(crate) fn keep(&self, path: &Path, bubblejail: bool) -> Result<KeptEntry, Error> {
        let directory = self.paths().data_dir().join(KEPT_ENTRIES);
        fsatomic::create_dir_all(&directory)?;
        let basename = basename_of(path);
        let kept = (0_u32..)
            .map(|number| directory.join(format!("{number}-{basename}")))
            .find(|candidate| !candidate.exists())
            .unwrap_or_else(|| directory.join(&basename));
        std::fs::rename(path, &kept).at(IoAction::Rename, path)?;
        Ok(KeptEntry {
            path: path.to_path_buf(),
            kept,
            bubblejail,
            written_at: Timestamp::now(),
            redirected: Vec::new(),
        })
    }

    pub(crate) fn put_back(&self, kept: &KeptEntry) -> Result<bool, Error> {
        if !kept.kept.is_file() || (kept.path.exists() && !is_mask(&kept.path)) {
            return Ok(false);
        }
        std::fs::rename(&kept.kept, &kept.path).at(IoAction::Rename, &kept.kept)?;
        Ok(true)
    }

    pub(crate) fn masked_by_another(&self, name: &InstanceName, mask: &Path) -> bool {
        self.store
            .list()
            .unwrap_or_default()
            .iter()
            .filter(|other| *other != name)
            .any(|other| {
                self.store.state(other).is_ok_and(|held| {
                    held.state
                        .shadowed
                        .iter()
                        .any(|record| record.masking_path == mask)
                })
            })
    }

    pub fn hide_installed(&self, name: &InstanceName) -> Result<(), Error> {
        self.shadow(name).map(|_| ())
    }

    pub fn show_installed(&self, name: &InstanceName) -> Result<(), Error> {
        let config = self.store.load(name)?.config;
        let source =
            self.installed_entry(name, &config)?
                .ok_or_else(|| DesktopError::NotGenerated {
                    name: name.as_str().to_owned(),
                })?;
        let mask = mask_for(self.paths(), &source)?;
        if mask.is_file() && !is_mask(&mask) {
            return Err(Error::Desktop(DesktopError::Covered { path: mask }));
        }
        if mask.is_file() {
            std::fs::remove_file(&mask).at(IoAction::Remove, &mask)?;
        }
        for holder in self.store.list()? {
            let held = self.store.state(&holder)?.state;
            let mut back = Vec::new();
            for kept in held
                .kept
                .iter()
                .filter(|kept| !kept.bubblejail && kept.path == mask)
            {
                if self.put_back(kept)? {
                    back.push(kept.kept.clone());
                }
            }
            if back.is_empty() && !held.shadowed.iter().any(|one| one.masking_path == mask) {
                continue;
            }
            self.store.update_state(&holder, |state| {
                for record in &state.shadowed {
                    if record.masking_path == mask {
                        remember(&mut state.opened, record.redirected.clone());
                    }
                }
                state.shadowed.retain(|record| record.masking_path != mask);
                state.kept.retain(|kept| !back.contains(&kept.kept));
            })?;
        }
        let _ = update_database(self.runner, self.paths());
        Ok(())
    }

    pub fn hide_bubblejail(&self, name: &InstanceName) -> Result<usize, Error> {
        let ours = entry_name(&self.identity(name));
        let found = bubblejail_entries(self.paths(), &self.bubblejail_name(name)?);
        for source in &found {
            let basename = basename_of(&source.path);
            let mut kept = self.keep(&source.path, true)?;
            let twin = installed_twin(self.paths(), &basename);
            if let Some(twin) = &twin {
                let shown = std::fs::read_to_string(twin)
                    .ok()
                    .and_then(|text| shown_name(&text))
                    .unwrap_or_else(|| basename.clone());
                write_text(&source.path, &mask_text(&shown))?;
            }
            kept.redirected = redirect(self.paths(), &basename, &ours)?;
            let mask = source.path.clone();
            self.store.update_state(name, move |state| {
                if let Some(twin) = twin
                    && !state
                        .shadowed
                        .iter()
                        .any(|record| record.masking_path == mask)
                {
                    state.shadowed.push(ShadowedEntry {
                        original_path: twin,
                        masking_path: mask,
                        written_at: kept.written_at,
                        redirected: Vec::new(),
                    });
                }
                state.kept.push(kept);
            })?;
        }
        let _ = update_database(self.runner, self.paths());
        Ok(found.len())
    }

    pub fn show_bubblejail(&self, name: &InstanceName) -> Result<usize, Error> {
        let held = self.store.state(name)?.state;
        let mut back = Vec::new();
        for kept in held.kept.iter().filter(|kept| kept.bubblejail) {
            if self.put_back(kept)? {
                back.push(kept.clone());
            }
        }
        let count = back.len();
        self.store.update_state(name, move |state| {
            for kept in back {
                remember(&mut state.opened, kept.redirected.clone());
                state.kept.retain(|held| held.kept != kept.kept);
            }
        })?;
        let _ = update_database(self.runner, self.paths());
        Ok(count)
    }

    pub fn set_web_links(&self, name: &InstanceName, open_here: bool) -> Result<(), Error> {
        let ours = entry_name(&self.identity(name));
        if !open_here {
            self.give_up_defaults(name, &WEB_LINKS)?;
            let handlers = Handlers::read(self.paths());
            let others: Vec<(String, String)> = WEB_LINKS
                .iter()
                .filter(|kind| handlers.opens(self.paths(), kind).as_ref() == Some(&ours))
                .filter_map(|kind| {
                    let other = handlers.opens_without(self.paths(), kind, &ours)?;
                    Some(((*kind).to_owned(), other))
                })
                .collect();
            return handlers::choose(self.paths(), &others);
        }
        let path = self.paths().mimeapps_list();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut parsed =
            Entry::parse_associations(&text).map_err(|error| DesktopError::Unparseable {
                path: path.clone(),
                reason: error.to_string(),
            })?;
        let mut taken = Vec::new();
        for kind in WEB_LINKS {
            let previous = parsed
                .value(DEFAULT_APPLICATIONS, kind)
                .unwrap_or_default()
                .to_owned();
            if names(&previous, &ours) {
                continue;
            }
            taken.push(Redirected {
                mime_type: kind.to_owned(),
                previous,
            });
            parsed.set(DEFAULT_APPLICATIONS, kind, &ours);
        }
        if taken.is_empty() {
            return Ok(());
        }
        write_text(&path, &parsed.render())?;
        self.store.update_state(name, move |state| {
            state
                .opened
                .retain(|held| !taken.iter().any(|new| new.mime_type == held.mime_type));
            state.opened.extend(taken);
        })?;
        Ok(())
    }

    fn give_up_defaults(&self, name: &InstanceName, kinds: &[&str]) -> Result<(), Error> {
        let ours = entry_name(&self.identity(name));
        let held = self.store.state(name)?.state;
        let mut recorded = Vec::new();
        remember(&mut recorded, held.opened.clone());
        for record in &held.kept {
            remember(&mut recorded, record.redirected.clone());
        }
        for record in &held.shadowed {
            remember(&mut recorded, record.redirected.clone());
        }
        for (mime_type, _) in Associations::read(self.paths()).naming(&ours) {
            remember(
                &mut recorded,
                [Redirected {
                    mime_type,
                    previous: String::new(),
                }],
            );
        }
        recorded.retain(|record| kinds.is_empty() || kinds.contains(&record.mime_type.as_str()));
        for record in &mut recorded {
            if !self.returnable(name, &record.previous) {
                record.previous.clear();
            }
        }
        restore(self.paths(), &ours, &recorded)?;
        self.store.update_state(name, move |state| {
            state.opened.retain(|held| {
                !recorded
                    .iter()
                    .any(|given| given.mime_type == held.mime_type)
            });
        })?;
        Ok(())
    }

    fn returnable(&self, name: &InstanceName, previous: &str) -> bool {
        !previous.is_empty()
            && !names(previous, &entry_name(&self.identity(name)))
            && desktop::launchable(self.paths(), previous)
    }

    pub(crate) fn put_everything_back(&self, name: &InstanceName) -> Result<(), Error> {
        let held = self.store.state(name)?.state;
        let original_exists = held
            .adopted_from
            .as_ref()
            .is_some_and(|record| record.source.is_dir());
        if original_exists {
            self.show_bubblejail(name)?;
        }
        self.give_up_defaults(name, &[])
    }

    pub fn set_title(&self, name: &InstanceName, title: Option<String>) -> Result<(), Error> {
        let mut loaded = self.store.load(name)?;
        loaded.config.desktop.name = title;
        self.store.save(&mut loaded)?;
        if loaded.config.desktop.generate {
            self.sync(name, false)?;
        }
        Ok(())
    }

    pub fn title(&self, name: &InstanceName, config: &InstanceConfig) -> String {
        config
            .desktop
            .name
            .clone()
            .or_else(|| {
                let generated = self.paths().applications_entry(&self.identity(name));
                shown_name(&std::fs::read_to_string(generated).ok()?)
            })
            .unwrap_or_else(|| name.as_str().to_owned())
    }
}

pub fn carry_over(paths: &Paths, candidate: &migrate::Candidate, config: &mut InstanceConfig) {
    for source in bubblejail_entries(paths, &candidate.name) {
        for path in extra_binds(&source.text) {
            if path.resolve(paths).exists() && !config.filesystem.read_write.contains(&path) {
                config.filesystem.read_write.push(path);
            }
        }
    }
    config.desktop.name = name_from_bubblejail(paths, &candidate.name);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(exec: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=App\nExec={exec}\n")
    }

    #[test]
    fn a_bubblejail_launcher_names_its_sandbox() {
        for (exec, expected) in [
            ("bubblejail run -- brave-llm brave %U", Some("brave-llm")),
            ("/usr/bin/bubblejail run obsidian %U", Some("obsidian")),
            (
                "bubblejail run --debug-bwrap-args dev-bind /dev/kvm /dev/kvm -- studio",
                Some("studio"),
            ),
            ("bubblejail create studio", None),
            ("brave --profile bubblejail run x", None),
        ] {
            assert_eq!(
                bubblejail_instance(&entry(exec)).as_deref(),
                expected,
                "{exec}"
            );
        }
    }

    #[test]
    fn only_paths_bound_onto_themselves_are_carried_over() {
        let found = extra_binds(&entry(
            "bubblejail run --debug-bwrap-args dev-bind /dev/kvm /dev/kvm --debug-bwrap-args bind /a /b -- studio",
        ));
        let found: Vec<&str> = found.iter().map(ConfigPath::as_str).collect();
        assert_eq!(found, ["/dev/kvm"]);
    }
}
