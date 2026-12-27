use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::error::Error;
use crate::fsatomic;
use crate::name::InstanceName;
use crate::paths::Paths;

const ENTRY: &str = "wrappings-open.desktop";
const CACHE: &str = "mimeinfo.cache";
const ALWAYS: &[&str] = &[
    "application/octet-stream",
    "inode/directory",
    "text/plain",
    "x-scheme-handler/http",
    "x-scheme-handler/https",
    "x-scheme-handler/mailto",
];

pub fn write(paths: &Paths, name: &InstanceName) -> Result<PathBuf, Error> {
    let directory = paths.instance_runtime_dir(name)?.join("applications");
    fsatomic::create_dir_all(&directory)?;
    let mut types: BTreeSet<String> = ALWAYS.iter().map(|kind| (*kind).to_owned()).collect();
    let mut sources = vec![paths.applications_dir().to_path_buf()];
    sources.extend(
        paths
            .data_dirs()
            .iter()
            .map(|held| held.join("applications")),
    );
    for source in sources {
        if let Ok(text) = std::fs::read_to_string(source.join(CACHE)) {
            types.extend(types_in(&text));
        }
    }
    let types: Vec<String> = types.into_iter().collect();
    for (file, text) in [
        (ENTRY, entry(&types)),
        (CACHE, associations("MIME Cache", &types)),
        (
            "mimeapps.list",
            associations("Default Applications", &types),
        ),
    ] {
        fsatomic::write_replacing(&directory.join(file), &text)?;
    }
    Ok(directory)
}

fn types_in(cache: &str) -> impl Iterator<Item = String> {
    cache
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(kind, _)| kind.trim().to_owned())
}

fn entry(types: &[String]) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Open outside the sandbox\nExec=xdg-open %u\nNoDisplay=true\nMimeType={};\n",
        types.join(";")
    )
}

fn associations(group: &str, types: &[String]) -> String {
    let mut text = format!("[{group}]\n");
    for kind in types {
        text.push_str(&format!("{kind}={ENTRY};\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_the_host_knows_goes_to_the_one_opener() {
        let types: Vec<String> =
            types_in("[MIME Cache]\nx-scheme-handler/obsidian=obsidian.desktop;\nimage/png=a;b;\n")
                .collect();
        assert_eq!(types, ["x-scheme-handler/obsidian", "image/png"]);
        assert_eq!(
            associations("MIME Cache", &types),
            "[MIME Cache]\nx-scheme-handler/obsidian=wrappings-open.desktop;\nimage/png=wrappings-open.desktop;\n"
        );
        assert!(entry(&types).contains("MimeType=x-scheme-handler/obsidian;image/png;\n"));
    }
}
