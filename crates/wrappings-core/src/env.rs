use std::path::PathBuf;

const SESSION_VARIABLES: &[&str] = &[
    "KDE_FULL_SESSION",
    "KDE_SESSION_VERSION",
    "XCURSOR_THEME",
    "XCURSOR_SIZE",
    "GTK_THEME",
    "QT_QPA_PLATFORMTHEME",
    "QT_STYLE_OVERRIDE",
    "LANGUAGE",
    "LC_ALL",
    "LC_ADDRESS",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_MEASUREMENT",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NAME",
    "LC_NUMERIC",
    "LC_PAPER",
    "LC_TELEPHONE",
    "LC_TIME",
    "TZ",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Env {
    pub home: Option<PathBuf>,
    pub config_home: Option<PathBuf>,
    pub data_home: Option<PathBuf>,
    pub runtime_dir: Option<PathBuf>,
    pub data_dirs: Option<Vec<PathBuf>>,
    pub path: Option<Vec<PathBuf>>,
    pub wayland_display: Option<String>,
    pub session_bus_address: Option<String>,
    pub system_bus_address: Option<String>,
    pub user: Option<String>,
    pub logname: Option<String>,
    pub lang: Option<String>,
    pub xdg_current_desktop: Option<String>,
    pub xdg_session_type: Option<String>,
    pub xdg_session_desktop: Option<String>,
    pub desktop_session: Option<String>,
    pub config_dirs: Option<Vec<PathBuf>>,
    pub session: Vec<(String, String)>,
}

impl Env {
    pub fn from_process() -> Self {
        Self {
            home: path_var("HOME"),
            config_home: path_var("XDG_CONFIG_HOME"),
            data_home: path_var("XDG_DATA_HOME"),
            runtime_dir: path_var("XDG_RUNTIME_DIR"),
            data_dirs: path_list_var("XDG_DATA_DIRS"),
            path: path_list_var("PATH"),
            wayland_display: string_var("WAYLAND_DISPLAY"),
            session_bus_address: string_var("DBUS_SESSION_BUS_ADDRESS"),
            system_bus_address: string_var("DBUS_SYSTEM_BUS_ADDRESS"),
            user: string_var("USER"),
            logname: string_var("LOGNAME"),
            lang: string_var("LANG"),
            xdg_current_desktop: string_var("XDG_CURRENT_DESKTOP"),
            xdg_session_type: string_var("XDG_SESSION_TYPE"),
            xdg_session_desktop: string_var("XDG_SESSION_DESKTOP"),
            desktop_session: string_var("DESKTOP_SESSION"),
            config_dirs: path_list_var("XDG_CONFIG_DIRS"),
            session: SESSION_VARIABLES
                .iter()
                .filter_map(|name| string_var(name).map(|value| ((*name).to_owned(), value)))
                .collect(),
        }
    }
}

fn path_var(key: &str) -> Option<PathBuf> {
    let value = PathBuf::from(std::env::var_os(key)?);
    if value.is_absolute() {
        Some(value)
    } else {
        None
    }
}

fn path_list_var(key: &str) -> Option<Vec<PathBuf>> {
    let value = std::env::var_os(key)?;
    let entries: Vec<PathBuf> = std::env::split_paths(&value)
        .filter(|entry| entry.is_absolute())
        .collect();
    if entries.is_empty() {
        None
    } else {
        Some(entries)
    }
}

fn string_var(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}
