#![allow(dead_code)]
#![allow(unreachable_pub)]
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use wrappings_core::migrate;

pub const FULL: &str = r#"[common]
executable_name = "/usr/bin/obsidian"

[wayland]

[network]

# PulseAudio-compatible audio socket. Common path for normal app playback/mic.
[pulse_audio]

# Native PipeWire socket. Needed by PipeWire-native apps, pro-audio tools, and screencast flows.
[pipewire]

[direct_rendering]

[notify]

# XDG Desktop Portal D-Bus access. Enables portal APIs such as file chooser, open URI, and settings.
[xdg_desktop_portal]

[systray]

# Video capture through Video4Linux.
[v4l]

[home_share]
home_paths = [
    "Documents/vault",
    "Downloads",
]
"#;

pub const MINIMAL: &str = "[common]\nexecutable_name = \"/usr/bin/pdfarranger\"\n\n[wayland]\n";

pub const X11: &str =
    "[common]\nexecutable_name = \"/opt/android-studio/bin/studio.sh\"\n\n[x11]\n\n[network]\n";

pub const LIST_FORM: &str = r#"[common]
executable_name = ["/usr/bin/brave", "--profile-directory=Default"]
dbus_name = "org.mpris.MediaPlayer2.brave"

[wayland]

[mpris]

[pasta_network]
"#;

pub const UNKNOWN: &str = r#"[common]
executable_name = "/usr/bin/keepassxc"

[wayland]

[seccomp]

[namespaces]
"#;

pub struct Bubblejail {
    pub root: PathBuf,
}

impl Bubblejail {
    pub fn at(root: &Path) -> Self {
        std::fs::create_dir_all(root).unwrap();
        Self {
            root: root.to_path_buf(),
        }
    }

    pub fn instance(&self, name: &str, services: &str) -> PathBuf {
        let directory = self.root.join(name);
        let home = directory.join(migrate::HOME);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(directory.join(migrate::SERVICES), services).unwrap();
        std::fs::write(home.join("prefs.js"), "user_pref(\"a\", 1);\n").unwrap();
        std::fs::create_dir_all(home.join("storage/default")).unwrap();
        std::fs::write(home.join("storage/default/data.sqlite"), vec![7u8; 4096]).unwrap();
        directory
    }

    pub fn with_symlinked_home(&self, name: &str, services: &str, elsewhere: &Path) -> PathBuf {
        let directory = self.root.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir_all(elsewhere).unwrap();
        std::fs::write(elsewhere.join("prefs.js"), "user_pref(\"a\", 1);\n").unwrap();
        std::fs::write(directory.join(migrate::SERVICES), services).unwrap();
        symlink(elsewhere, directory.join(migrate::HOME)).unwrap();
        directory
    }

    pub fn with_absolute_link_inside(&self, name: &str, services: &str) -> PathBuf {
        let directory = self.instance(name, services);
        let target = self.root.join("sibling").join("profile");
        std::fs::create_dir_all(&target).unwrap();
        symlink(&target, directory.join(migrate::HOME).join("shared")).unwrap();
        directory
    }

    pub fn with_relative_link_inside(&self, name: &str, services: &str) -> PathBuf {
        let directory = self.instance(name, services);
        symlink(
            Path::new("../../../sibling/home"),
            directory.join(migrate::HOME).join("shared"),
        )
        .unwrap();
        directory
    }

    pub fn with_link_outside(&self, name: &str, services: &str, target: &Path) -> PathBuf {
        let directory = self.instance(name, services);
        std::fs::create_dir_all(target).unwrap();
        symlink(target, directory.join(migrate::HOME).join("elsewhere")).unwrap();
        directory
    }

    pub fn with_internal_link(&self, name: &str, services: &str) -> PathBuf {
        let directory = self.instance(name, services);
        let home = directory.join(migrate::HOME);
        symlink(Path::new("prefs.js"), home.join("prefs-link.js")).unwrap();
        directory
    }
}

pub fn tree_of(root: &Path) -> Vec<(PathBuf, u64, u64, std::time::SystemTime, Vec<u8>)> {
    let mut found = Vec::new();
    collect(root, root, &mut found);
    found.sort_by(|left, right| left.0.cmp(&right.0));
    found
}

fn collect(
    directory: &Path,
    root: &Path,
    found: &mut Vec<(PathBuf, u64, u64, std::time::SystemTime, Vec<u8>)>,
) {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let held = std::fs::symlink_metadata(&path).unwrap();
        let bytes = if held.file_type().is_file() {
            std::fs::read(&path).unwrap_or_default()
        } else if held.file_type().is_symlink() {
            std::fs::read_link(&path)
                .map(|target| target.as_os_str().as_encoded_bytes().to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        found.push((
            relative,
            held.ino(),
            held.dev(),
            held.modified().unwrap_or(std::time::UNIX_EPOCH),
            bytes,
        ));
        if held.file_type().is_dir() {
            collect(&path, root, found);
        }
    }
}
