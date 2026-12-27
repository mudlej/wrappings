#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

mod support;

use std::collections::{BTreeSet, HashMap};

use wrappings_core::sandbox::{self, Request, Seccomp};
use wrappings_core::seccomp::{self as filter, DENIED, DENIED_ERRNO, Filter};

const EXPECTED: &[(&str, i64)] = &[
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

const BPF_JEQ_K: u16 = 0x15;
const BPF_RET_K: u16 = 0x06;
const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const RET_KILL_PROCESS: u32 = 0x8000_0000;
const RET_ERRNO: u32 = 0x0005_0000;
const RET_ALLOW: u32 = 0x7fff_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Instruction {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

fn program() -> Vec<u8> {
    match filter::build() {
        Filter::Built { program, denied } => {
            assert_eq!(denied, DENIED.len());
            program
        }
        Filter::Unsupported { arch } => panic!("no filter on {arch}"),
    }
}

fn decode(bytes: &[u8]) -> Vec<Instruction> {
    assert_eq!(bytes.len() % 8, 0);
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| Instruction {
            code: u16::from_ne_bytes([chunk[0], chunk[1]]),
            jt: chunk[2],
            jf: chunk[3],
            k: u32::from_ne_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
        })
        .collect()
}

#[test]
fn the_table_is_exactly_what_was_reviewed() {
    assert_eq!(DENIED.len(), EXPECTED.len());
    for (index, (expected, actual)) in EXPECTED.iter().zip(DENIED.iter()).enumerate() {
        assert_eq!(actual.0, expected.0, "name at {index}");
        assert_eq!(actual.1, expected.1, "number of {}", expected.0);
    }
    assert_eq!(DENIED, EXPECTED);
}

#[test]
fn the_table_is_sorted_and_unique() {
    let names: Vec<&str> = DENIED.iter().map(|(name, _)| *name).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "the table is not sorted by name");

    let unique_names: BTreeSet<&str> = names.into_iter().collect();
    assert_eq!(unique_names.len(), DENIED.len(), "a name appears twice");
    let unique_numbers: BTreeSet<i64> = DENIED.iter().map(|(_, number)| *number).collect();
    assert_eq!(unique_numbers.len(), DENIED.len(), "a number appears twice");
}

#[test]
fn the_compiled_filter_matches_the_table_and_the_actions() {
    let instructions = decode(&program());
    assert!(instructions.len() > 4);

    let architecture = instructions[1];
    assert_eq!(architecture.code, BPF_JEQ_K);
    assert_eq!(architecture.k, AUDIT_ARCH_X86_64);

    let compared: BTreeSet<u32> = instructions
        .iter()
        .enumerate()
        .filter(|(index, instruction)| *index != 1 && instruction.code == BPF_JEQ_K)
        .map(|(_, instruction)| instruction.k)
        .collect();
    let tabled: BTreeSet<u32> = DENIED
        .iter()
        .map(|(_, number)| u32::try_from(*number).unwrap())
        .collect();
    assert_eq!(compared, tabled);

    let mut returns: HashMap<u32, usize> = HashMap::new();
    for instruction in &instructions {
        if instruction.code == BPF_RET_K {
            *returns.entry(instruction.k).or_default() += 1;
        }
    }
    let errno = RET_ERRNO | DENIED_ERRNO;
    assert_eq!(returns.get(&RET_KILL_PROCESS), Some(&1));
    assert_eq!(returns.get(&errno), Some(&DENIED.len()));
    assert_eq!(returns.get(&RET_ALLOW), Some(&(DENIED.len() + 1)));
    assert_eq!(returns.len(), 3, "an unexpected return value {returns:?}");

    let last = instructions[instructions.len() - 1];
    assert_eq!(last.code, BPF_RET_K);
    assert_eq!(last.k, RET_ALLOW);

    for (index, instruction) in instructions.iter().enumerate() {
        if index == 1 || instruction.code != BPF_JEQ_K {
            continue;
        }
        let action = instructions[index + 3];
        assert_eq!(action.code, BPF_RET_K, "at {index}");
        assert_eq!(action.k, errno, "at {index}");
    }
}

#[test]
fn the_program_is_a_whole_number_of_instructions() {
    assert_eq!(program().len() % 8, 0);
}

#[test]
fn an_unsupported_architecture_degrades() {
    let config = support::canonical_config();
    let host = support::canonical_host();
    let env = support::canonical_env();
    let paths = wrappings_core::paths::Paths::from_env(&env).unwrap();
    let name = support::demo();
    let unavailable = Seccomp::Unavailable("wrappings does not build a filter on m68k".to_owned());
    let resolved = sandbox::resolve(&Request {
        name: &name,
        buses: &wrappings_core::sandbox::Buses::default(),
        config: &config,
        host: &host,
        paths: &paths,
        env: &env,
        read_write: &[],
        read_only: &[],
        theme: None,
        openers: None,
        documents: None,
        app_marker: None,
        resolv_conf: None,
        isolated: false,
        json_status: None,
        agent: None,
        arguments: &[],
        seccomp: &unavailable,
        at: support::at(),
    });

    let rendered = support::words(&sandbox::render(&resolved));
    assert!(!rendered.contains(&"--seccomp".to_owned()), "{rendered:?}");
    let item = resolved
        .degraded
        .iter()
        .find(|item| item.kind == wrappings_core::state::DegradedKind::SeccompUnavailable)
        .unwrap();
    assert!(item.detail.contains("m68k"), "{}", item.detail);
}
