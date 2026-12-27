use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::paths::Paths;
use crate::single_file::{self, VERSION};

pub const DAY: Duration = Duration::from_secs(24 * 3600);

const RELEASES: &str = "https://github.com/mudlej/wrappings/releases";
const FILE: &str = "wrappings-x86_64.AppImage";
const SUMS: &str = "SHA256SUMS";

fn answer(paths: &Paths) -> PathBuf {
    paths.data_dir().join("newest-release")
}

fn silenced(paths: &Paths) -> PathBuf {
    paths.config_dir().join("no-update-check")
}

pub fn checks_daily(paths: &Paths) -> bool {
    !silenced(paths).exists()
}

pub fn set_checks_daily(paths: &Paths, on: bool) -> Result<(), String> {
    let file = silenced(paths);
    if on {
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    } else {
        fsatomic::create_dir_all(paths.config_dir())
            .and_then(|()| fsatomic::write_atomic(&file, ""))
            .map_err(|error| error.to_string())
    }
}

fn curl(runner: &dyn Runner, arguments: &[&str]) -> Result<String, String> {
    let program = runner
        .locate("curl")
        .ok_or("curl is not installed, so releases cannot be downloaded")?;
    let common = ["-fsSL", "--proto", "=https", "--connect-timeout", "15"];
    let outcome = runner
        .run(&Program::new(program, common.iter().chain(arguments)))
        .map_err(|error| error.to_string())?;
    if !outcome.succeeded() {
        let said = outcome.stderr_text();
        return Err(said.trim().trim_start_matches("curl: ").to_owned());
    }
    Ok(String::from_utf8_lossy(&outcome.stdout).trim().to_owned())
}

pub fn newest(
    paths: &Paths,
    runner: &dyn Runner,
    good_for: Duration,
) -> Result<Option<String>, String> {
    let file = answer(paths);
    let recent = std::fs::metadata(&file)
        .and_then(|data| data.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_some_and(|age| age < good_for);
    let kept = recent
        .then(|| std::fs::read_to_string(&file).ok())
        .flatten()
        .map(|text| text.trim().to_owned());
    let version = match kept {
        Some(version) => version,
        None => {
            let page = curl(
                runner,
                &[
                    "-o",
                    "/dev/null",
                    "-w",
                    "%{url_effective}",
                    &format!("{RELEASES}/latest"),
                ],
            )?;
            let version = page
                .strip_prefix(&format!("{RELEASES}/tag/v"))
                .filter(|version| single_file::numbers(version).is_some())
                .ok_or_else(|| format!("the newest release has an unexpected address, {page}"))?;
            let _ = fsatomic::create_dir_all(paths.data_dir());
            let _ = fsatomic::write_replacing(&file, version);
            version.to_owned()
        }
    };
    Ok(single_file::is_newer(&version, VERSION).then_some(version))
}

pub fn install(paths: &Paths, runner: &dyn Runner, version: &str) -> Result<(), String> {
    let folder = paths
        .data_dir()
        .join(format!(".update-{}", std::process::id()));
    fsatomic::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let done = fetch_and_place(paths, runner, version, &folder);
    let _ = std::fs::remove_dir_all(&folder);
    done
}

fn fetch_and_place(
    paths: &Paths,
    runner: &dyn Runner,
    version: &str,
    folder: &Path,
) -> Result<(), String> {
    let file = folder.join(FILE);
    let from = format!("{RELEASES}/download/v{version}");
    let sums = curl(runner, &[&format!("{from}/{SUMS}")])?;
    let wanted = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim_start_matches([' ', '*']) == FILE)
        .map(|(sum, _)| sum.to_owned())
        .ok_or("the release has no checksum for its file")?;
    curl(
        runner,
        &["-o", &file.to_string_lossy(), &format!("{from}/{FILE}")],
    )?;
    let bytes = std::fs::read(&file).map_err(|error| error.to_string())?;
    let found: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if found != wanted {
        return Err("the downloaded file does not match its checksum".to_owned());
    }
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    let outcome = runner
        .run(&Program::new(
            "env",
            [
                "APPIMAGE_EXTRACT_AND_RUN=1".into(),
                file.into_os_string(),
                "place".into(),
            ],
        ))
        .map_err(|error| error.to_string())?;
    if !outcome.succeeded() || single_file::placed_version(paths).as_deref() != Some(version) {
        return Err(format!(
            "the new version could not be put in place, {}",
            outcome.stderr_text().trim()
        ));
    }
    Ok(())
}
