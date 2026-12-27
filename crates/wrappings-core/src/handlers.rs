use std::path::{Path, PathBuf};

use crate::desktop::{self, DEFAULT_APPLICATIONS};
use crate::entry::{self, Entry};
use crate::error::{DesktopError, Error};
use crate::fsatomic;
use crate::paths::{MIMEAPPS_LIST, Paths};

const CACHE: &str = "mimeinfo.cache";
const CACHED: &str = "MIME Cache";

#[derive(Debug, Clone)]
pub struct Handlers {
    chosen: Vec<Entry>,
    offered: Vec<Entry>,
}

impl Handlers {
    pub fn read(paths: &Paths) -> Self {
        let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .filter(|name| !name.is_empty())
            .map(str::to_lowercase)
            .collect();
        let mut settings = vec![paths.config_home().to_path_buf()];
        settings.extend(match std::env::var_os("XDG_CONFIG_DIRS") {
            Some(value) => std::env::split_paths(&value).collect(),
            None => vec![PathBuf::from("/etc/xdg")],
        });
        let mut applications = vec![paths.applications_dir().to_path_buf()];
        applications.extend(
            paths
                .data_dirs()
                .iter()
                .map(|directory| directory.join("applications")),
        );
        let read = |path: PathBuf| {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|text| Entry::parse_associations(&text).ok())
        };
        let lists = |directory: &Path| {
            desktops
                .iter()
                .map(|desktop| directory.join(format!("{desktop}-{MIMEAPPS_LIST}")))
                .chain([directory.join(MIMEAPPS_LIST)])
                .collect::<Vec<_>>()
        };
        Self {
            chosen: settings
                .iter()
                .chain(&applications)
                .flat_map(|directory| lists(directory))
                .filter_map(read)
                .collect(),
            offered: applications
                .iter()
                .map(|directory| directory.join(CACHE))
                .filter_map(read)
                .collect(),
        }
    }

    pub fn opens(&self, paths: &Paths, kind: &str) -> Option<String> {
        self.opens_without(paths, kind, "")
    }

    pub fn opens_without(&self, paths: &Paths, kind: &str, ignored: &str) -> Option<String> {
        let named = |files: &[Entry], group: &str| {
            files
                .iter()
                .filter_map(|file| file.value(group, kind))
                .flat_map(entry::split_list)
                .find(|name| {
                    !name.is_empty() && name != ignored && desktop::launchable(paths, name)
                })
        };
        named(&self.chosen, DEFAULT_APPLICATIONS).or_else(|| named(&self.offered, CACHED))
    }
}

pub fn choose(paths: &Paths, wanted: &[(String, String)]) -> Result<(), Error> {
    if wanted.is_empty() {
        return Ok(());
    }
    let path = paths.mimeapps_list();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut parsed =
        Entry::parse_associations(&text).map_err(|error| DesktopError::Unparseable {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    for (kind, name) in wanted {
        parsed.set(DEFAULT_APPLICATIONS, kind, name);
    }
    fsatomic::create_dir_all(paths.config_home())?;
    fsatomic::write_atomic(&path, &parsed.render())?;
    Ok(())
}
