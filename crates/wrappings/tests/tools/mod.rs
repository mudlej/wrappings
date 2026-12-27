use std::path::{Path, PathBuf};

const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "cp", "env", "head", "kill", "ls", "mkdir", "rm", "sed", "sleep", "touch",
    "true", "wc",
];

pub(crate) fn beside(root: &Path) -> PathBuf {
    let directory = root.join("tools");
    if std::fs::create_dir(&directory).is_ok() {
        for tool in TOOLS {
            let _ =
                std::os::unix::fs::symlink(Path::new("/usr/bin").join(tool), directory.join(tool));
        }
    }
    directory
}
