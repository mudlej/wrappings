use std::collections::BTreeSet;

use wrappings_core::config::{ConfigSection, InstanceConfig, NetworkMode, Windowing};
use wrappings_core::desktop::{self, Drift, Note, Status};
use wrappings_core::error::{Error, SchemaError, ValidationIssue};
use wrappings_core::launch;
use wrappings_core::migrate::{Adopted, Reflink};
use wrappings_core::name::InstanceName;
use wrappings_core::preset::Divergence;
use wrappings_core::state::InstanceState;
use wrappings_core::store::{LoadedState, StateFault};

pub(crate) fn failure(error: &anyhow::Error) {
    eprintln!("error: {error}");
    let mut source = error.source();
    while let Some(inner) = source {
        eprintln!("  caused by: {inner}");
        source = inner.source();
    }

    let typed = error.chain().find_map(|link| link.downcast_ref::<Error>());
    if let Some(Error::Schema(SchemaError::Invalid { path, issues, .. })) = typed {
        eprintln!("  {}", path.display());
        for issue in issues {
            eprint!("{}", issue_lines(issue, "  "));
        }
    }
    if let Some(remedy) = typed.and_then(Error::remedy) {
        eprintln!("  hint: {remedy}");
    }
}

pub(crate) fn issue_lines(issue: &ValidationIssue, indent: &str) -> String {
    let mut text = format!("{indent}{}: {}\n", issue.field, issue.message);
    if let Some(remedy) = &issue.remedy {
        text.push_str(&format!("{indent}  hint: {remedy}\n"));
    }
    text
}

pub(crate) fn state_fault(name: &InstanceName, fault: &StateFault) {
    match fault {
        StateFault::FromNewerVersion { path, .. } => {
            eprintln!(
                "warning: the recorded state of {name} was written by a newer wrappings, so it is being ignored"
            );
            eprintln!("  hint: {} is left as it is", path.display());
        }
        StateFault::Unreadable { path, detail } => {
            eprintln!(
                "warning: the recorded state of {name} cannot be read, so it is being ignored"
            );
            if let Some(first) = detail.lines().next() {
                eprintln!("  caused by: {first}");
            }
            eprintln!(
                "  hint: correct {}, or remove it and let wrappings write it again",
                path.display()
            );
        }
    }
}

pub(crate) fn list_line(name: &InstanceName, loaded: &LoadedState) -> String {
    let mut markers = Vec::new();
    if let Some(pending) = &loaded.state.pending {
        markers.push(format!("pending changes {}", sections(&pending.sections)));
    }
    if !loaded.state.degraded.is_empty() {
        markers.push(format!("degraded {}", loaded.state.degraded.len()));
    }
    match &loaded.fault {
        Some(StateFault::FromNewerVersion { .. }) => {
            markers.push("state from a newer wrappings".to_owned());
        }
        Some(StateFault::Unreadable { .. }) => markers.push("unreadable state".to_owned()),
        None => {}
    }
    if markers.is_empty() {
        name.to_string()
    } else {
        format!("{name}  {}", markers.join(", "))
    }
}

pub(crate) fn show(
    name: &InstanceName,
    config: &InstanceConfig,
    state: &InstanceState,
    divergence: Option<&Divergence>,
    uncertain: &[String],
) -> String {
    let mut text = format!("{name}\n");
    text.push_str(&format!("  executable {}\n", config.launch.executable));
    text.push_str(&format!("  windowing {}\n", windowing(config.windowing)));
    text.push_str(&format!("  network {}\n", network(config.network.mode)));
    if config.gpu {
        text.push_str("  gpu\n");
    }
    if config.audio {
        text.push_str("  audio, including the microphone\n");
    }
    if !config.portals.grants.is_empty() {
        let grants: Vec<String> = config
            .portals
            .grants
            .iter()
            .map(|grant| grant.interface().as_str().to_owned())
            .collect();
        text.push_str(&format!("  portals {}\n", grants.join(", ")));
    }
    for entry in &config.filesystem.read_write {
        text.push_str(&format!("  read write {entry}\n"));
    }
    for entry in &config.filesystem.read_only {
        text.push_str(&format!("  read only {entry}\n"));
    }
    if let Some(provenance) = &config.preset {
        text.push_str(&format!(
            "  preset {} v{}\n",
            provenance.name, provenance.version
        ));
    }
    if let Some(divergence) = divergence {
        if !divergence.sections.is_empty() {
            text.push_str(&format!(
                "  diverged from the preset in {}\n",
                sections(&divergence.sections)
            ));
        }
        if divergence.preset_file_changed {
            text.push_str("  the preset file changed since it was applied\n");
        }
        if let Some(version) = divergence.newer_version_available {
            text.push_str(&format!("  preset version {version} is available\n"));
        }
    }
    for note in uncertain {
        text.push_str(&format!("  worth checking, {note}\n"));
    }
    if let Some(pending) = &state.pending {
        text.push_str(&format!(
            "  pending changes {}\n",
            sections(&pending.sections)
        ));
    }
    for item in &state.degraded {
        text.push_str(&format!("  degraded {}\n", launch::describe(item)));
    }
    text
}

fn sections(sections: &BTreeSet<ConfigSection>) -> String {
    let named: Vec<String> = sections
        .iter()
        .map(|section| format!("{section:?}").to_lowercase())
        .collect();
    named.join(", ")
}

fn windowing(windowing: Windowing) -> &'static str {
    match windowing {
        Windowing::None => "none",
        Windowing::Wayland => "wayland",
    }
}

fn network(mode: NetworkMode) -> &'static str {
    match mode {
        NetworkMode::None => "none",
        NetworkMode::Isolated => "isolated",
        NetworkMode::Full => "full",
    }
}

pub(crate) fn desktop_status(name: &InstanceName, status: &Status) -> String {
    let mut text = format!("{name}\n");
    match &status.generated {
        Some(path) => text.push_str(&format!("  entry     {}\n", path.display())),
        None => text.push_str("  entry     none, run wrappings desktop sync\n"),
    }
    match &status.source {
        Some(path) => text.push_str(&format!("  source    {}\n", path.display())),
        None => text.push_str("  source    none installed\n"),
    }
    if status.synthetic {
        text.push_str("  synthetic no installed entry was found, so there is no icon and no file type associations\n");
    }
    text.push_str(&format!(
        "  state     {}\n",
        drift_line(status.drift.as_ref())
    ));
    for difference in &status.differences {
        text.push_str(&format!("            {difference}\n"));
    }
    for record in &status.shadowed {
        text.push_str(&format!(
            "  shadowed  {} by {}\n",
            record.original_path.display(),
            record.masking_path.display()
        ));
        if !record.original_path.is_file() {
            text.push_str(
                "            the original is gone, run wrappings desktop unshadow to drop the mask\n",
            );
        }
        for redirected in &record.redirected {
            text.push_str(&format!(
                "            {} was opening with {}\n",
                redirected.mime_type, redirected.previous
            ));
        }
    }
    for lost in &status.lost {
        text.push_str(&format!(
            "  lost      {} opens with {}{}, ours is {}\n",
            lost.mime_type,
            lost.took_it,
            if lost.taker_is_hidden {
                ", which is hidden and cannot launch"
            } else {
                ""
            },
            lost.ours
        ));
        text.push_str(&format!(
            "            run wrappings desktop shadow {name} to take it back\n"
        ));
    }
    for note in &status.notes {
        text.push_str(&format!("  note      {note}\n"));
    }
    text
}

fn drift_line(drift: Option<&Drift>) -> String {
    match drift {
        None => "not generated yet".to_owned(),
        Some(Drift::Current) => "current".to_owned(),
        Some(Drift::SourceChanged) => {
            "the installed entry changed, run wrappings desktop sync".to_owned()
        }
        Some(Drift::LocalEdit) => {
            "edited by hand, sync would refuse without --force".to_owned()
        }
        Some(Drift::Both) => {
            "the installed entry changed and ours was edited by hand, sync would refuse without --force"
                .to_owned()
        }
        Some(Drift::SourceGone) => {
            "the installed entry is gone, the launcher still works".to_owned()
        }
    }
}

pub(crate) fn desktop_notes(name: &InstanceName, notes: &[Note]) -> String {
    let mut text = String::new();
    for note in notes {
        text.push_str(&format!("{name}: {note}\n"));
        if let Note::Flags(flags) = note {
            text.push_str("  to keep them, add to instance.toml under [launch]:\n");
            text.push_str(&format!("    {}\n", desktop::flags_line(flags)));
        }
    }
    text
}

pub(crate) fn adoption(adopted: &Adopted) -> String {
    let mut text = format!(
        "adopted {} from {}\n",
        adopted.name,
        adopted.source.display()
    );
    for line in &adopted.lines {
        text.push_str(&format!("  {line}\n"));
    }
    for note in &adopted.notes {
        text.push_str(&format!("  {note}\n"));
    }
    let how = match adopted.reflink {
        Reflink::Always => "shared extents",
        Reflink::Auto => "copied where the filesystem could not share them",
    };
    text.push_str(&format!(
        "home directory cloned, {} bytes, {how}, original untouched\n",
        adopted.bytes
    ));
    text.push_str(&format!(
        "check before cleanup:  wrappings run {}\n",
        adopted.name
    ));
    text
}
