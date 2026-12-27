use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;

use rustix::io::{FdFlags, fcntl_setfd};
use seccompiler::{BpfProgram, SeccompAction, SeccompFilter, SeccompRule, TargetArch};

use crate::error::{IoAction, IoError, IoResultExt};

pub const MEMFD_NAME: &str = "wrappings-seccomp";

#[cfg(target_arch = "x86_64")]
pub const DENIED: &[(&str, i64)] = &[
    ("acct", 163),
    ("add_key", 248),
    ("bpf", 321),
    ("clock_settime", 227),
    ("delete_module", 176),
    ("fanotify_init", 300),
    ("finit_module", 313),
    ("init_module", 175),
    ("io_pgetevents", 333),
    ("ioperm", 173),
    ("iopl", 172),
    ("kexec_file_load", 320),
    ("kexec_load", 246),
    ("keyctl", 250),
    ("lookup_dcookie", 212),
    ("migrate_pages", 256),
    ("modify_ldt", 154),
    ("move_pages", 279),
    ("nfsservctl", 180),
    ("perf_event_open", 298),
    ("query_module", 178),
    ("quotactl", 179),
    ("request_key", 249),
    ("setdomainname", 171),
    ("sethostname", 170),
    ("settimeofday", 164),
    ("swapoff", 168),
    ("swapon", 167),
    ("sysfs", 139),
    ("syslog", 103),
    ("uselib", 134),
    ("userfaultfd", 323),
    ("ustat", 136),
    ("vhangup", 153),
    ("vmsplice", 278),
];

pub const DENIED_ERRNO: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    Built { program: Vec<u8>, denied: usize },
    Unsupported { arch: String },
}

pub fn build() -> Filter {
    let arch = std::env::consts::ARCH;
    match TargetArch::try_from(arch) {
        Ok(TargetArch::x86_64) => denylist(arch),
        Ok(_) | Err(_) => Filter::Unsupported {
            arch: arch.to_owned(),
        },
    }
}

#[cfg(target_arch = "x86_64")]
fn denylist(arch: &str) -> Filter {
    let rules: BTreeMap<i64, Vec<SeccompRule>> = DENIED
        .iter()
        .map(|(_, number)| (*number, Vec::new()))
        .collect();
    let compiled = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(DENIED_ERRNO),
        TargetArch::x86_64,
    )
    .and_then(BpfProgram::try_from);
    match compiled {
        Ok(program) => Filter::Built {
            program: encode(&program),
            denied: DENIED.len(),
        },
        Err(_) => Filter::Unsupported {
            arch: arch.to_owned(),
        },
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn denylist(arch: &str) -> Filter {
    Filter::Unsupported {
        arch: arch.to_owned(),
    }
}

pub fn encode(program: &BpfProgram) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(program.len() * 8);
    for instruction in program {
        bytes.extend_from_slice(&instruction.code.to_ne_bytes());
        bytes.push(instruction.jt);
        bytes.push(instruction.jf);
        bytes.extend_from_slice(&instruction.k.to_ne_bytes());
    }
    bytes
}

pub fn to_memfd(program: &[u8]) -> Result<File, IoError> {
    crate::fsatomic::memfd(MEMFD_NAME, program)
}

pub fn make_inheritable(file: &File) -> Result<(), IoError> {
    clear_close_on_exec(file)
}

pub fn clear_close_on_exec<Fd: rustix::fd::AsFd>(held: &Fd) -> Result<(), IoError> {
    fcntl_setfd(held, FdFlags::empty())
        .map_err(std::io::Error::from)
        .at(IoAction::Write, Path::new(MEMFD_NAME))
}
