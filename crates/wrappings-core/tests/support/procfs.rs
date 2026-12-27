use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use wrappings_core::exec::{Program, Runner};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcfsMode {
    Fresh,
    BindHost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Available(ProcfsMode),
    NoBwrap,
    Unexpected(String),
}

pub const ARGUMENTS: &[&str] = &[
    "--unshare-user",
    "--unshare-pid",
    "--ro-bind",
    "/usr",
    "/usr",
    "--ro-bind-try",
    "/bin",
    "/bin",
    "--ro-bind-try",
    "/lib",
    "/lib",
    "--ro-bind-try",
    "/lib64",
    "/lib64",
    "--ro-bind-try",
    "/sbin",
    "/sbin",
    "--proc",
    "/proc",
    "/bin/true",
];

static CACHED: OnceLock<Probe> = OnceLock::new();
static INVOCATIONS: AtomicUsize = AtomicUsize::new(0);

pub fn probe(runner: &dyn Runner) -> Probe {
    CACHED
        .get_or_init(|| {
            INVOCATIONS.fetch_add(1, Ordering::SeqCst);
            probe_with(runner)
        })
        .clone()
}

pub fn probe_invocations() -> usize {
    INVOCATIONS.load(Ordering::SeqCst)
}

pub fn probe_with(runner: &dyn Runner) -> Probe {
    let Some(bwrap) = runner.locate("bwrap") else {
        return Probe::NoBwrap;
    };
    let outcome = match runner.run(&Program::new(bwrap, ARGUMENTS)) {
        Ok(outcome) => outcome,
        Err(error) => return Probe::Unexpected(error.to_string()),
    };
    if outcome.succeeded() {
        return Probe::Available(ProcfsMode::Fresh);
    }
    let stderr = outcome.stderr_text();
    let refused = stderr.contains("mount proc")
        && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied"));
    if refused {
        Probe::Available(ProcfsMode::BindHost)
    } else {
        Probe::Unexpected(stderr)
    }
}
