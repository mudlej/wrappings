use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader, PipeReader, Read};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, poll};
use rustix::time::{ClockId, Timespec, clock_gettime};

use crate::bridge::{self, InstanceId, Marker};
use crate::config::{InstanceConfig, NetworkMode, Portal};
use crate::dbuslog::{Finding, LogMode, Parser, Report};
use crate::desktop;
use crate::env::Env;
use crate::error::{Error, IoAction, IoResultExt, LaunchError, SchemaError};
use crate::exec::{Program, Runner};
use crate::fsatomic;
use crate::host::{self, Found, Host, Kind};
use crate::lock::Lock;
use crate::name::InstanceName;
use crate::network::{self, Isolation};
use crate::paths::Paths;
use crate::portal::PortalIdentity;
use crate::proxy;
use crate::sandbox::{self, Request, Seccomp};
use crate::seccomp;
use crate::state::{DegradedItem, DegradedKind, LaunchOutcome, LaunchRecord};
use crate::store::Store;
use crate::theme::Theme;
use crate::value::{ContentHash, Timestamp};

pub const RECORD_NAME: &str = "last-launch.toml";
pub const READY_BUDGET: Duration = Duration::from_secs(2);
pub const DRAIN_BUDGET: Duration = Duration::from_secs(1);
pub const NOTIFIER: &str = "notify-send";
pub const BWRAP: &str = "bwrap";
pub const AGENT: &str = "wrappings-agent";

#[derive(Debug)]
pub struct Launch<'a> {
    pub store: &'a Store,
    pub runner: &'a dyn Runner,
    pub env: &'a Env,
    pub name: &'a InstanceName,
    pub config: &'a InstanceConfig,
    pub arguments: &'a [OsString],
    pub root: &'a Path,
    pub started_at: u64,
    pub timing: bool,
    pub dbus_log: Option<LogMode>,
    pub already_degraded: Vec<DegradedItem>,
    pub announce: bool,
}

pub fn monotonic_nanos() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    let seconds = u64::try_from(now.tv_sec).unwrap_or(0);
    let nanos = u64::try_from(now.tv_nsec).unwrap_or(0);
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}

pub fn describe(item: &DegradedItem) -> String {
    format!("{}: {}", item.kind, item.detail)
}

pub fn hold(paths: &Paths, name: &InstanceName) -> Result<Lock, Error> {
    let path = paths.instance_runtime_lock(name)?;
    if let Some(parent) = path.parent() {
        fsatomic::create_dir_all(parent)?;
    }
    let mut lock = match Lock::acquire(&path, Duration::ZERO) {
        Ok(lock) => lock,
        Err(Error::Store(_)) => {
            return Err(Error::Launch(LaunchError::AlreadyRunning {
                name: name.as_str().to_owned(),
            }));
        }
        Err(other) => return Err(other),
    };
    if !lock.still_current(&path)? {
        return Err(Error::Launch(LaunchError::AlreadyRunning {
            name: name.as_str().to_owned(),
        }));
    }
    lock.note_holder(&path)?;
    Ok(lock)
}

pub fn record_hash(paths: &Paths, name: &InstanceName) -> Option<ContentHash> {
    std::fs::read(paths.instance_launch_record(name))
        .ok()
        .map(|bytes| ContentHash::of_bytes(&bytes))
}

pub fn write_record(paths: &Paths, name: &InstanceName, record: &LaunchRecord) {
    let path = paths.instance_launch_record(name);
    let Some(directory) = path.parent() else {
        return;
    };
    if let Err(error) = fsatomic::remove_abandoned_temporaries_for(directory, RECORD_NAME) {
        eprintln!("warning: {error}");
    }
    match crate::state::render_record(record) {
        Ok(text) => {
            if let Err(error) = fsatomic::write_replacing(&path, &text) {
                eprintln!("warning: {error}");
            }
        }
        Err(error) => eprintln!("warning: {error}"),
    }
}

pub fn remove_record(paths: &Paths, name: &InstanceName, inherited: Option<ContentHash>) {
    let path = paths.instance_launch_record(name);
    if let Some(directory) = path.parent()
        && let Err(error) = fsatomic::remove_abandoned_temporaries_for(directory, RECORD_NAME)
    {
        eprintln!("warning: {error}");
    }
    if record_hash(paths, name) != inherited {
        return;
    }
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => eprintln!("warning: cannot remove {}, {error}", path.display()),
    }
}

pub fn refusal(paths: &Paths, name: &InstanceName, error: &Error) {
    let mut detail = vec![error.to_string()];
    match error {
        Error::Schema(SchemaError::Invalid { issues, .. }) => {
            for issue in issues {
                detail.push(format!("{}: {}", issue.field, issue.message));
                if let Some(remedy) = &issue.remedy {
                    detail.push(format!("hint: {remedy}"));
                }
            }
        }
        _ => {
            if let Some(remedy) = error.remedy() {
                detail.push(remedy);
            }
        }
    }
    write_record(
        paths,
        name,
        &LaunchRecord::new(LaunchOutcome::Refused, Timestamp::now(), detail),
    );
}

pub fn supervise(request: &Launch<'_>) -> Result<i32, Error> {
    let paths = request.store.paths();
    let name = request.name;
    let config = request.config;

    let lock = hold(paths, name)?;
    let inherited = record_hash(paths, name);

    let host = host::probe(&host::Probe {
        root: request.root,
        env: request.env,
        paths,
        windowing: config.windowing,
        gpu: config.gpu,
        audio: config.audio,
        network: config.network.mode,
    });
    let read_write: Vec<Found> = config
        .filesystem
        .read_write
        .iter()
        .map(|entry| host::exists(entry.resolve(paths)))
        .collect();
    let read_only: Vec<Found> = config
        .filesystem
        .read_only
        .iter()
        .map(|entry| host::exists(entry.resolve(paths)))
        .collect();

    let filter = seccomp::build();
    let descriptor = match &filter {
        seccomp::Filter::Built { program, .. } => match seccomp::to_memfd(program) {
            Ok(file) => Some(file),
            Err(error) => {
                eprintln!("warning: {error}");
                None
            }
        },
        seccomp::Filter::Unsupported { .. } => None,
    };
    let seccomp = match (&filter, &descriptor) {
        (_, Some(file)) => Seccomp::Descriptor(std::os::fd::AsRawFd::as_raw_fd(file)),
        (seccomp::Filter::Unsupported { arch }, None) => {
            Seccomp::Unavailable(format!("wrappings builds no syscall filter on {arch}"))
        }
        (seccomp::Filter::Built { .. }, None) => {
            Seccomp::Unavailable("the filter could not be given to bwrap".to_owned())
        }
    };

    let bwrap = match request.runner.locate(BWRAP) {
        Some(path) => path,
        None => {
            let error = Error::Launch(LaunchError::MissingProgram { name: BWRAP });
            refusal(paths, name, &error);
            return Err(error);
        }
    };

    let at = Timestamp::now();
    let mut proxy_degraded = Vec::new();
    launcher_notes(request, &mut proxy_degraded, at);
    let agent = agent_beside_us().or_else(|| request.runner.locate(AGENT));
    let handoff = open_handoff(request, agent.as_deref(), &mut proxy_degraded, at);
    let mut isolation = isolate(request, &mut proxy_degraded, at);
    if isolation.is_some() && agent.is_none() {
        proxy_degraded.push(DegradedItem {
            at,
            kind: DegradedKind::NetworkHelperUnavailable,
            detail: format!(
                "{AGENT} is unavailable, so inherited sandbox descriptors cannot cross pasta and this instance starts with no network at all"
            ),
        });
        isolation = None;
    }
    let resolver = resolver_file(isolation.as_ref(), &mut proxy_degraded, at);
    let started = match std::io::pipe() {
        Ok(pipe) => Some(pipe),
        Err(error) => {
            eprintln!("warning: cannot watch the sandbox for a start, {error}");
            None
        }
    };
    let documents = documents(request, &mut proxy_degraded, at);
    let theme = theme(request);
    let openers = openers(request);
    let marker = bridge::marker(name);
    let app_marker = app_marker(request, &marker, &mut proxy_degraded, at);
    let running = start_proxy(
        request,
        &Wrapping {
            bwrap: &bwrap,
            host: &host,
            marker: &marker,
        },
        &mut proxy_degraded,
        at,
    );
    let buses = running
        .as_ref()
        .map(|proxy| proxy.buses.clone())
        .unwrap_or_default();

    let sandbox = sandbox::resolve(&Request {
        name,
        buses: &buses,
        config,
        host: &host,
        paths,
        env: request.env,
        read_write: &read_write,
        read_only: &read_only,
        theme: theme.as_ref(),
        openers: openers.as_deref(),
        documents: documents.as_ref(),
        app_marker: app_marker.as_ref().map(AsRawFd::as_raw_fd),
        resolv_conf: resolver.as_ref().map(AsRawFd::as_raw_fd),
        isolated: isolation.is_some(),
        json_status: started.as_ref().map(|(_, writer)| writer.as_raw_fd()),
        agent: handoff.as_ref().map(|handoff| &handoff.agent),
        arguments: request.arguments,
        seccomp: &seccomp,
        at,
    });

    let mut degraded = request.already_degraded.clone();
    degraded.extend(proxy_degraded);
    degraded.extend(sandbox.degraded.iter().cloned());
    let died_before_the_sandbox = running.as_ref().is_some_and(|proxy| proxy.watch().died());
    if died_before_the_sandbox {
        degraded.push(proxy_gone(Timestamp::now()));
    }
    let lines: Vec<String> = degraded.iter().map(describe).collect();

    if degraded.is_empty() {
        remove_record(paths, name, inherited);
    } else {
        write_record(
            paths,
            name,
            &LaunchRecord::new(LaunchOutcome::Degraded, Timestamp::now(), lines.clone()),
        );
    }

    record_state(request, &degraded);

    if request.announce && !degraded.is_empty() {
        notify(request, &lines);
    }

    if let Some(file) = &descriptor {
        seccomp::make_inheritable(file)?;
    }
    if let Some(file) = &app_marker {
        seccomp::make_inheritable(file)?;
    }
    if let Some(file) = &resolver {
        seccomp::make_inheritable(file)?;
    }
    if let Some((_, writer)) = &started {
        seccomp::clear_close_on_exec(writer)?;
    }
    if request.timing {
        let elapsed = monotonic_nanos().saturating_sub(request.started_at);
        eprintln!("timing: {} us to bwrap", elapsed / 1_000);
    }

    let mut passed = Vec::new();
    let mut targets = Vec::new();
    if isolation.is_some() {
        for file in [&descriptor, &app_marker, &resolver].into_iter().flatten() {
            passed.push(duplicate_for_relay(file)?);
            targets.push(file.as_raw_fd());
        }
        if let Some((_, writer)) = &started {
            passed.push(duplicate_for_relay(writer)?);
            targets.push(writer.as_raw_fd());
        }
        if let Some(handoff) = &handoff {
            passed.push(duplicate_for_relay(&handoff.listener)?);
            targets.push(handoff.listener.as_raw_fd());
            passed.push(duplicate_for_relay(&handoff.lifeline)?);
            targets.push(handoff.lifeline.as_raw_fd());
        }
    }
    let (mut inherited, socket, held) = match handoff {
        Some(handoff) => (
            vec![
                OwnedFd::from(handoff.listener),
                OwnedFd::from(handoff.lifeline),
            ],
            Some(handoff.socket),
            Some(handoff.held),
        ),
        None => (Vec::new(), None, None),
    };
    let sandbox_program = Program {
        name: bwrap.into(),
        args: sandbox::render(&sandbox),
    };
    let outcome = match (isolation.as_ref(), agent.as_deref()) {
        (Some(isolation), Some(relay)) => {
            let socket = paths.instance_relay_socket(name).map_err(Error::Env)?;
            let program =
                network::wrap_relayed(isolation, &sandbox_program, relay, &socket, &targets);
            request.runner.run_attached_passing(
                &program,
                &socket,
                passed,
                std::mem::take(&mut inherited),
            )
        }
        _ => request
            .runner
            .run_attached_closing(&sandbox_program, std::mem::take(&mut inherited)),
    };
    let mut never_started = None;
    let began = started.map(|(reader, writer)| {
        drop(writer);
        sandbox_started(reader)
    });
    if began.is_some_and(|status| status.ran) {
        note_started(request, Timestamp::now());
    }
    if began.is_some_and(|status| !status.forked) && isolation.is_some() {
        {
            degraded.push(DegradedItem {
                at: Timestamp::now(),
                kind: DegradedKind::NetworkHelperUnavailable,
                detail: format!(
                    "{} exited before the sandbox started, so the application never ran, and its own message is on the terminal above",
                    network::PROGRAM
                ),
            });
            let lines: Vec<String> = degraded.iter().map(describe).collect();
            write_record(
                paths,
                name,
                &LaunchRecord::new(LaunchOutcome::Refused, Timestamp::now(), lines),
            );
            record_state(request, &degraded);
            let error = Error::Launch(LaunchError::HelperFailed {
                name: name.as_str().to_owned(),
                program: network::PROGRAM,
            });
            eprintln!("error: {error}");
            if let Some(remedy) = error.remedy() {
                eprintln!("  hint: {remedy}");
            }
            never_started = Some(error);
        }
    }
    drop(held);
    if let Some(socket) = &socket {
        let _ = std::fs::remove_file(socket);
    }

    if let Some(ended) = running.map(Proxy::finish) {
        if ended.died && !died_before_the_sandbox {
            degraded.push(proxy_gone(Timestamp::now()));
            let lines: Vec<String> = degraded.iter().map(describe).collect();
            write_record(
                paths,
                name,
                &LaunchRecord::new(LaunchOutcome::Degraded, Timestamp::now(), lines),
            );
            record_state(request, &degraded);
        }
        summarise(name.as_str(), &ended.report);
    }
    drop(app_marker);
    drop(descriptor);
    drop(lock);

    if let Some(error) = never_started {
        return Err(error);
    }
    match outcome?.status {
        Some(status) => Ok(status),
        None => Err(Error::Launch(LaunchError::Signalled {
            name: name.as_str().to_owned(),
        })),
    }
}

fn theme(request: &Launch<'_>) -> Option<Theme> {
    if !request.config.theme {
        return None;
    }
    match crate::theme::gather(request.store.paths(), request.env, request.name) {
        Ok(theme) => {
            crate::theme::follow(
                request.store.paths().clone(),
                request.env.clone(),
                request.name.clone(),
            );
            Some(theme)
        }
        Err(error) => {
            eprintln!("warning: the desktop theme could not be shared, {error}");
            None
        }
    }
}

fn openers(request: &Launch<'_>) -> Option<PathBuf> {
    if !request.config.portals.grants.contains(&Portal::OpenUri) {
        return None;
    }
    match crate::openers::write(request.store.paths(), request.name) {
        Ok(directory) => Some(directory),
        Err(error) => {
            eprintln!("warning: links may open inside the sandbox, {error}");
            None
        }
    }
}

fn note_started(request: &Launch<'_>, at: Timestamp) {
    if let Err(error) = request
        .store
        .update_state(request.name, |state| state.last_started = Some(at))
    {
        eprintln!(
            "warning: {} started and the state could not record it, {error}",
            request.name
        );
    }
}

fn record_state(request: &Launch<'_>, degraded: &[DegradedItem]) {
    let current = match request.store.state(request.name) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("warning: {error}");
            return;
        }
    };
    let unchanged = current.state.degraded.len() == degraded.len()
        && current
            .state
            .degraded
            .iter()
            .zip(degraded)
            .all(|(left, right)| left.kind == right.kind && left.detail == right.detail);
    if unchanged {
        return;
    }
    let wanted: Vec<DegradedItem> = degraded.to_vec();
    match request
        .store
        .update_state(request.name, move |state| state.degraded = wanted)
    {
        Ok(loaded) => {
            if loaded.fault.is_some() {
                eprintln!(
                    "warning: the recorded state of {} could not be updated",
                    request.name
                );
            }
        }
        Err(error) => eprintln!("warning: {error}"),
    }
}

fn notify(request: &Launch<'_>, lines: &[String]) {
    let summary = format!("{} started with limits", request.name);
    let body = lines.join("\n");
    let Some(notifier) = request.runner.locate(NOTIFIER) else {
        eprintln!("warning: {summary}");
        for line in lines {
            eprintln!("warning: {line}");
        }
        return;
    };
    let program = Program {
        name: notifier.into(),
        args: vec![
            OsString::from("--app-name=wrappings"),
            OsString::from("--urgency=normal"),
            OsString::from(summary),
            OsString::from(body),
        ],
    };
    if let Err(error) = request.runner.start(&program) {
        eprintln!("warning: {error}");
    }
}

#[derive(Debug)]
pub struct Wrapping<'a> {
    pub bwrap: &'a Path,
    pub host: &'a Host,
    pub marker: &'a Marker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    pub forked: bool,
    pub ran: bool,
}

pub fn read_status(text: &str) -> Started {
    Started {
        forked: text.contains(&format!("\"{}\"", bridge::CHILD_PID_KEY)),
        ran: text.contains(&format!("\"{}\"", bridge::EXIT_CODE_KEY)),
    }
}

fn duplicate_for_relay(fd: impl AsFd) -> Result<OwnedFd, Error> {
    let duplicate = rustix::io::dup(fd)
        .map_err(std::io::Error::from)
        .at(IoAction::Create, Path::new("descriptor relay"))?;
    rustix::io::fcntl_setfd(&duplicate, rustix::io::FdFlags::CLOEXEC)
        .map_err(std::io::Error::from)
        .at(IoAction::Write, Path::new("descriptor relay"))?;
    Ok(duplicate)
}

fn sandbox_started(reader: std::io::PipeReader) -> Started {
    let mut reported = String::new();
    let mut held = reader;
    let mut chunk = [0u8; 512];
    loop {
        match std::io::Read::read(&mut held, &mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => reported.push_str(&String::from_utf8_lossy(&chunk[..read])),
        }
    }
    read_status(&reported)
}

fn isolate(
    request: &Launch<'_>,
    degraded: &mut Vec<DegradedItem>,
    at: Timestamp,
) -> Option<Isolation> {
    if request.config.network.mode != NetworkMode::Isolated {
        return None;
    }
    let mut note = |detail: String| {
        degraded.push(DegradedItem {
            at,
            kind: DegradedKind::NetworkHelperUnavailable,
            detail,
        });
    };
    let Some(program) = request.runner.locate(network::PROGRAM) else {
        note(format!(
            "{} is not on PATH, so this instance asked to be isolated and starts with no network at all",
            network::PROGRAM
        ));
        return None;
    };
    let forward_dns = std::fs::read_to_string(network::RESOLV_CONF)
        .map(|text| network::forwards_dns(&text))
        .unwrap_or(false);
    Some(Isolation {
        program,
        forward_dns,
    })
}

fn resolver_file(
    isolation: Option<&Isolation>,
    degraded: &mut Vec<DegradedItem>,
    at: Timestamp,
) -> Option<File> {
    let text = isolation?.resolv_conf()?;
    match crate::fsatomic::memfd(network::RESOLV_MEMFD, text.as_bytes()) {
        Ok(file) => Some(file),
        Err(error) => {
            degraded.push(DegradedItem {
                at,
                kind: DegradedKind::NetworkHelperUnavailable,
                detail: format!(
                    "{error}, so the sandbox reads the host resolver and cannot resolve a name"
                ),
            });
            None
        }
    }
}

#[derive(Debug)]
struct Handoff {
    listener: UnixListener,
    socket: PathBuf,
    lifeline: std::io::PipeReader,
    held: std::io::PipeWriter,
    agent: sandbox::Agent,
}

fn agent_beside_us() -> Option<PathBuf> {
    let running = std::env::current_exe().ok()?;
    let beside = running.parent()?.join(AGENT);
    beside.is_file().then_some(beside)
}

fn open_handoff(
    request: &Launch<'_>,
    program: Option<&Path>,
    degraded: &mut Vec<DegradedItem>,
    at: Timestamp,
) -> Option<Handoff> {
    let mut note = |detail: String| {
        degraded.push(DegradedItem {
            at,
            kind: DegradedKind::AgentUnavailable,
            detail,
        });
    };
    let Some(program) = program else {
        note(format!(
            "{AGENT} is neither beside the running wrappings nor on PATH, so a second launch of this instance cannot hand its arguments over"
        ));
        return None;
    };
    let paths = request.store.paths();
    let socket = match paths.instance_agent_socket(request.name) {
        Ok(socket) => socket,
        Err(error) => {
            note(format!("{error}, so handoff is not available"));
            return None;
        }
    };
    if let Some(directory) = socket.parent()
        && let Err(error) = fsatomic::create_dir_all(directory)
    {
        note(format!("{error}, so handoff is not available"));
        return None;
    }
    let _ = std::fs::remove_file(&socket);
    let listener = match UnixListener::bind(&socket) {
        Ok(listener) => listener,
        Err(error) => {
            note(format!(
                "the handoff socket {} could not be created, {error}",
                socket.display()
            ));
            return None;
        }
    };
    if let Err(error) = seccomp::clear_close_on_exec(&listener) {
        note(format!("{error}, so handoff is not available"));
        let _ = std::fs::remove_file(&socket);
        return None;
    }
    let (lifeline, held) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(error) => {
            note(format!("cannot create the lifeline pipe, {error}"));
            let _ = std::fs::remove_file(&socket);
            return None;
        }
    };
    if let Err(error) = seccomp::clear_close_on_exec(&lifeline) {
        note(format!("{error}"));
        let _ = std::fs::remove_file(&socket);
        return None;
    }
    let socket_fd = listener.as_raw_fd();
    let lifeline_fd = lifeline.as_raw_fd();
    Some(Handoff {
        listener,
        socket,
        lifeline,
        held,
        agent: sandbox::Agent {
            program: program.to_path_buf(),
            socket_fd,
            lifeline_fd,
        },
    })
}

fn launcher_notes(request: &Launch<'_>, degraded: &mut Vec<DegradedItem>, at: Timestamp) {
    let name = request.name;
    let held = match request.store.state(name) {
        Ok(loaded) => loaded.state,
        Err(error) => {
            eprintln!("warning: {error}");
            return;
        }
    };
    if let Some(record) = &held.desktop_entry
        && desktop::source_drifted(record)
    {
        degraded.push(DegradedItem {
            at,
            kind: DegradedKind::DesktopEntryDrift,
            detail: format!(
                "{} changed since the launcher was generated, run wrappings desktop sync {name}",
                record.source_path.display()
            ),
        });
    }
    for (mime_type, took_it, _) in desktop::lost_defaults(request.store.paths(), &held.shadowed) {
        degraded.push(DegradedItem {
            at,
            kind: DegradedKind::DefaultHandlerLost,
            detail: format!(
                "{mime_type} opens with {took_it}, which is hidden and cannot launch, run wrappings desktop shadow {name}"
            ),
        });
    }
}

fn portal_note(degraded: &mut Vec<DegradedItem>, at: Timestamp, detail: String) {
    degraded.push(DegradedItem {
        at,
        kind: DegradedKind::PortalUnavailable,
        detail,
    });
}

fn documents(
    request: &Launch<'_>,
    degraded: &mut Vec<DegradedItem>,
    at: Timestamp,
) -> Option<Found> {
    if !request.config.document_bridge_required() {
        return None;
    }
    let paths = request.store.paths();
    let identity = PortalIdentity::for_instance(request.name);
    if let Some(entry) = flatpak_entry(paths, &identity) {
        portal_note(
            degraded,
            at,
            format!(
                "{} sets {} in [{}], so a desktop portal from 1.23 onward hands the picker's results back under /run/flatpak/doc, which the sandbox does not have",
                entry.display(),
                bridge::FLATPAK_KEY,
                bridge::DESKTOP_ENTRY_GROUP
            ),
        );
    }
    let Some(address) = &request.env.session_bus_address else {
        portal_note(
            degraded,
            at,
            "DBUS_SESSION_BUS_ADDRESS is not set, so the document portal cannot be started and the file picker will return paths the sandbox cannot open".to_owned(),
        );
        return None;
    };
    if let Err(detail) = bridge::activate(request.runner, address) {
        portal_note(
            degraded,
            at,
            format!("{detail}, so the file picker will return paths the sandbox cannot open"),
        );
        return None;
    }
    match paths.document_dir(&identity) {
        Ok(path) => Some(host::look(path, Kind::Directory)),
        Err(error) => {
            portal_note(degraded, at, format!("{error}"));
            None
        }
    }
}

fn flatpak_entry(paths: &Paths, identity: &PortalIdentity) -> Option<PathBuf> {
    let path = paths.applications_dir().join(format!("{identity}.desktop"));
    let text = std::fs::read_to_string(&path).ok()?;
    bridge::entry_claims_flatpak(&text).then_some(path)
}

fn app_marker(
    request: &Launch<'_>,
    marker: &Marker,
    degraded: &mut Vec<DegradedItem>,
    at: Timestamp,
) -> Option<File> {
    if !request.config.sandbox_marker_required() || !marker.verdict.accepted() {
        return None;
    }
    match crate::fsatomic::memfd(bridge::MARKER_MEMFD, marker.text.as_bytes()) {
        Ok(file) => Some(file),
        Err(error) => {
            portal_note(
                degraded,
                at,
                format!(
                    "{error}, so {} is not placed in the sandbox and the application may draw its own file dialog",
                    bridge::MARKER_PATH
                ),
            );
            None
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProxyWatch {
    died: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
}

impl ProxyWatch {
    pub fn died(&self) -> bool {
        self.died.load(Ordering::SeqCst)
    }

    pub fn stopping(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug)]
pub struct Proxy {
    ready: Option<PipeReader>,
    status: Option<BufReader<PipeReader>>,
    marker: Option<File>,
    published: Option<bridge::Published>,
    watch: ProxyWatch,
    finished: Receiver<Report>,
    reporting: bool,
    pub buses: sandbox::Buses,
}

#[derive(Debug, Default)]
pub struct Ended {
    pub died: bool,
    pub report: Report,
}

impl Proxy {
    pub fn watch(&self) -> &ProxyWatch {
        &self.watch
    }

    pub fn finish(mut self) -> Ended {
        let died = self.watch.died();
        self.watch.stopping();
        drop(self.ready.take());
        drop(self.marker.take());
        let report = if self.reporting {
            self.finished.recv_timeout(DRAIN_BUDGET).unwrap_or_default()
        } else {
            Report::default()
        };
        drop(self.status.take());
        drop(self.published.take());
        Ended { died, report }
    }
}

fn proxy_gone(at: Timestamp) -> DegradedItem {
    DegradedItem {
        at,
        kind: DegradedKind::ProxyUnavailable,
        detail: Finding::ProxyGone.lines().join(", "),
    }
}

pub fn start_proxy(
    request: &Launch<'_>,
    wrapping: &Wrapping<'_>,
    degraded: &mut Vec<DegradedItem>,
    at: Timestamp,
) -> Option<Proxy> {
    let paths = request.store.paths();
    let name = request.name;
    let mut note = |detail: String| {
        degraded.push(DegradedItem {
            at,
            kind: DegradedKind::ProxyUnavailable,
            detail,
        });
    };

    let session = match &request.env.session_bus_address {
        Some(address) => match proxy::reachable(address) {
            Ok(()) => Some(address.clone()),
            Err(detail) => {
                note(format!("no session bus for the sandbox, {detail}"));
                None
            }
        },
        None => {
            note(
                "DBUS_SESSION_BUS_ADDRESS is not set, so the sandbox gets no session bus"
                    .to_owned(),
            );
            None
        }
    };
    let system_address = proxy::system_address(request.env.system_bus_address.as_deref());
    let system = match proxy::reachable(&system_address) {
        Ok(()) => Some(system_address),
        Err(detail) => {
            note(format!("no system bus for the sandbox, {detail}"));
            None
        }
    };
    if session.is_none() && system.is_none() {
        return None;
    }

    let runtime_dir = match paths.instance_runtime_dir(name) {
        Ok(directory) => directory,
        Err(_) => {
            note("there is no runtime directory to put the bus sockets in".to_owned());
            return None;
        }
    };
    let (session_socket, system_socket) = match (
        paths.instance_session_socket(name),
        paths.instance_system_socket(name),
    ) {
        (Ok(session), Ok(system)) => (session, system),
        _ => {
            note("there is no runtime directory to put the bus sockets in".to_owned());
            return None;
        }
    };
    if let Some(directory) = session_socket.parent()
        && let Err(error) = fsatomic::create_dir_all(directory)
    {
        note(format!("{error}"));
        return None;
    }
    for socket in [&session_socket, &system_socket] {
        let _ = std::fs::remove_file(socket);
    }

    let program = match request.runner.locate(proxy::PROGRAM) {
        Some(program) => program,
        None => {
            note(format!(
                "{} is not on PATH, so the sandbox gets neither bus",
                proxy::PROGRAM
            ));
            return None;
        }
    };

    let (reader, writer) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(error) => {
            note(format!("cannot create the readiness pipe, {error}"));
            return None;
        }
    };
    if let Err(error) = seccomp::clear_close_on_exec(&writer) {
        note(format!("{error}"));
        return None;
    }

    if !wrapping.marker.verdict.accepted() {
        note(format!(
            "the bus proxy would be classified as an ordinary host application, {}",
            wrapping.marker.verdict
        ));
        return None;
    }
    let marker = match crate::fsatomic::memfd(bridge::MARKER_MEMFD, wrapping.marker.text.as_bytes())
    {
        Ok(file) => file,
        Err(error) => {
            note(format!(
                "{error}, so the bus proxy would be classified as an ordinary host application"
            ));
            return None;
        }
    };
    if let Err(error) = seccomp::clear_close_on_exec(&marker) {
        note(format!("{error}"));
        return None;
    }
    let (status_reader, status_writer) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(error) => {
            note(format!("cannot create the sandbox status pipe, {error}"));
            return None;
        }
    };
    if let Err(error) = seccomp::clear_close_on_exec(&status_writer) {
        note(format!("{error}"));
        return None;
    }

    let session_bus = session.map(|address| proxy::Bus {
        address,
        socket: session_socket,
    });
    let system_bus = system.map(|address| proxy::Bus {
        address,
        socket: system_socket,
    });
    let mut invocation = proxy::invocation(&proxy::Request {
        program: &program,
        config: request.config,
        session: session_bus.as_ref(),
        system: system_bus.as_ref(),
        ready_fd: writer.as_raw_fd(),
        log: request.dbus_log.is_some(),
    });
    invocation.wrapper = proxy::wrapper(&proxy::Wrapper {
        bwrap: wrapping.bwrap,
        host: wrapping.host,
        program: &program,
        runtime_dir: &runtime_dir,
        session: session_bus.as_ref(),
        system: system_bus.as_ref(),
        marker_fd: marker.as_raw_fd(),
        status_fd: status_writer.as_raw_fd(),
    });
    let captured = match request.runner.start_capturing(&invocation.program()) {
        Ok(captured) => captured,
        Err(error) => {
            note(format!("{error}"));
            return None;
        }
    };
    drop(writer);
    drop(status_writer);

    let mut status = BufReader::new(status_reader);
    let mut published = None;
    match await_child(&mut status) {
        Ok(child_pid) => match bridge::publish(paths, &InstanceId::for_instance(name), child_pid) {
            Ok(file) => published = Some(file),
            Err(error) => portal_note(
                degraded,
                at,
                format!("{error}, so every portal call from the sandbox will fail"),
            ),
        },
        Err(detail) => degraded.push(DegradedItem {
            at,
            kind: DegradedKind::ProxyUnavailable,
            detail,
        }),
    }

    if let Err(detail) = await_readiness(&reader) {
        degraded.push(DegradedItem {
            at,
            kind: DegradedKind::ProxyUnavailable,
            detail,
        });
        return None;
    }

    let watch = ProxyWatch::default();
    let reporting = request.dbus_log.is_some();
    let finished = spawn_log_thread(
        captured,
        watch.clone(),
        request.dbus_log.unwrap_or(LogMode::Parsed),
        reporting,
        request.name.to_string(),
    );

    Some(Proxy {
        ready: Some(reader),
        status: Some(status),
        marker: Some(marker),
        published,
        watch,
        finished,
        reporting,
        buses: sandbox::Buses {
            session: session_bus.map(|bus| bus.socket),
            system: system_bus.map(|bus| bus.socket),
        },
    })
}

fn await_child(status: &mut BufReader<PipeReader>) -> Result<u32, String> {
    wait_for_input(status.get_ref(), "the sandbox holding the bus proxy")?;
    let mut line = String::new();
    match status.read_line(&mut line) {
        Ok(0) => Err(
            "the sandbox holding the bus proxy exited without reporting a process to the portal"
                .to_owned(),
        ),
        Ok(_) => bridge::child_pid_of(&line).ok_or_else(|| {
            format!(
                "the sandbox holding the bus proxy reported {}, which names no process to the portal",
                line.trim()
            )
        }),
        Err(error) => Err(format!("cannot read from the sandbox holding the bus proxy, {error}")),
    }
}

fn wait_for_input(reader: &PipeReader, what: &str) -> Result<(), String> {
    let deadline = Instant::now() + READY_BUDGET;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!(
                "{what} said nothing within {} seconds",
                READY_BUDGET.as_secs()
            ));
        }
        let timeout = Timespec {
            tv_sec: i64::try_from(left.as_secs()).unwrap_or(0),
            tv_nsec: i64::from(left.subsec_nanos()),
        };
        let mut fds = [PollFd::new(reader, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => continue,
            Ok(_) => return Ok(()),
            Err(error) => return Err(format!("cannot wait for {what}, {error}")),
        }
    }
}

fn await_readiness(reader: &PipeReader) -> Result<(), String> {
    let deadline = Instant::now() + READY_BUDGET;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!(
                "the bus proxy did not report itself ready within {} seconds",
                READY_BUDGET.as_secs()
            ));
        }
        let timeout = Timespec {
            tv_sec: i64::try_from(left.as_secs()).unwrap_or(0),
            tv_nsec: i64::from(left.subsec_nanos()),
        };
        let mut fds = [PollFd::new(reader, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => continue,
            Ok(_) => {}
            Err(error) => return Err(format!("cannot wait for the bus proxy, {error}")),
        }
        let mut byte = [0u8; 1];
        return match (&*reader).read(&mut byte) {
            Ok(0) => Err("the bus proxy exited before it was ready".to_owned()),
            Ok(_) => Ok(()),
            Err(error) => Err(format!("cannot read from the bus proxy, {error}")),
        };
    }
}

fn spawn_log_thread(
    mut captured: Box<dyn BufRead + Send>,
    watch: ProxyWatch,
    mode: LogMode,
    report: bool,
    name: String,
) -> Receiver<Report> {
    let (finished, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut parser = Parser::new();
        let mut line = String::new();
        loop {
            line.clear();
            match captured.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if !report {
                continue;
            }
            if mode == LogMode::Raw {
                eprint!("dbus: {line}");
                continue;
            }
            for finding in parser.push(&line) {
                report_finding(&finding);
            }
        }
        if !watch.stopping.load(Ordering::SeqCst) {
            watch.died.store(true, Ordering::SeqCst);
            eprintln!("warning: the bus proxy for {name} exited while the sandbox was running");
            parser.note(Finding::ProxyGone);
        }
        if report {
            for finding in parser.finish() {
                report_finding(&finding);
            }
        }
        let _ = finished.send(parser.report().clone());
    });
    receiver
}

fn report_finding(finding: &Finding) {
    let mut lines = finding.lines().into_iter();
    if let Some(first) = lines.next() {
        eprintln!("dbus: {first}");
    }
    for line in lines {
        eprintln!("dbus:      {line}");
    }
}

fn summarise(name: &str, report: &Report) {
    if report.is_empty() {
        return;
    }
    eprintln!("dbus: instance {name} asked for things it was not granted");
    for finding in report.findings() {
        let mut lines = finding.lines().into_iter();
        if let Some(first) = lines.next() {
            eprintln!("dbus:   {first}");
        }
        for line in lines {
            eprintln!("dbus:        {line}");
        }
    }
    if report.unparsed > 0 {
        eprintln!(
            "dbus: {} lines of proxy output were not understood",
            report.unparsed
        );
    }
}
