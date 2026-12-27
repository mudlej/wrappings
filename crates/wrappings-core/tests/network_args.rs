#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use wrappings_core::exec::Program;
use wrappings_core::network::{self, Isolation};

fn isolation(forward_dns: bool) -> Isolation {
    Isolation {
        program: std::path::PathBuf::from("/usr/bin/pasta"),
        forward_dns,
    }
}

fn words(arguments: &[std::ffi::OsString]) -> Vec<String> {
    arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn the_invocation_renders_exactly() {
    assert_eq!(
        words(&network::arguments(&isolation(false))),
        [
            "--config-net",
            "--no-map-gw",
            "-t",
            "none",
            "-u",
            "none",
            "-T",
            "none",
            "-U",
            "none",
            "--ns-ifname",
            "wrap0",
            "--quiet",
            "--",
        ]
    );
}

#[test]
fn nothing_is_forwarded_to_this_computer() {
    for forward_dns in [false, true] {
        let rendered = words(&network::arguments(&isolation(forward_dns)));
        assert!(
            rendered.iter().any(|word| word == "--no-map-gw"),
            "{rendered:?}"
        );
        for flag in ["-t", "-u", "-T", "-U"] {
            let at = rendered.iter().position(|word| word == flag).unwrap();
            assert_eq!(rendered[at + 1], "none", "{flag} in {rendered:?}");
        }
    }
}

#[test]
fn config_net_is_always_present() {
    for forward_dns in [false, true] {
        assert!(
            words(&network::arguments(&isolation(forward_dns)))
                .iter()
                .any(|word| word == "--config-net")
        );
    }
}

#[test]
fn port_forwarding_is_disabled() {
    for forward_dns in [false, true] {
        let rendered = words(&network::arguments(&isolation(forward_dns)));
        for flag in ["-t", "-u"] {
            let at = rendered
                .iter()
                .position(|word| word == flag)
                .unwrap_or_else(|| panic!("{flag} is missing from {rendered:?}"));
            assert_eq!(rendered[at + 1], "none", "{rendered:?}");
        }
    }
}

#[test]
fn dns_forward_appears_only_for_a_loopback_resolver() {
    let loopback = [
        "nameserver 127.0.0.53\n",
        "search example.invalid\nnameserver 127.0.0.1\n",
        "nameserver ::1\n",
        "nameserver 127.0.0.53 # systemd-resolved\n",
    ];
    let reachable = [
        "nameserver 1.1.1.1\n",
        "nameserver 192.168.1.1\nnameserver 8.8.8.8\n",
        "nameserver 2606:4700:4700::1111\n",
        "",
        "options edns0\n",
    ];
    for text in loopback {
        assert!(network::forwards_dns(text), "{text}");
        let rendered = words(&network::arguments(&isolation(true)));
        let at = rendered
            .iter()
            .position(|word| word == "--dns-forward")
            .unwrap_or_else(|| panic!("{rendered:?}"));
        assert_eq!(rendered[at + 1], "169.254.1.1");
    }
    for text in reachable {
        assert!(!network::forwards_dns(text), "{text}");
    }
    assert!(
        !words(&network::arguments(&isolation(false)))
            .iter()
            .any(|word| word == "--dns-forward")
    );
}

#[test]
fn resolv_conf_is_written_exactly_when_dns_forward_is_passed() {
    for forward_dns in [false, true] {
        let held = isolation(forward_dns);
        let passed = words(&network::arguments(&held))
            .iter()
            .any(|word| word == "--dns-forward");
        assert_eq!(
            passed,
            held.resolv_conf().is_some(),
            "the flag and the file came apart for forward_dns {forward_dns}"
        );
    }
}

#[test]
fn the_written_resolv_conf_names_the_forwarded_address() {
    let held = isolation(true);
    let rendered = words(&network::arguments(&held));
    let at = rendered
        .iter()
        .position(|word| word == "--dns-forward")
        .unwrap();
    let address = rendered[at + 1].clone();
    let written = held.resolv_conf().unwrap();
    assert_eq!(written, format!("nameserver {address}\n"));
    assert_eq!(written.lines().count(), 1, "{written}");
}

#[test]
fn wrapping_prefixes_the_sandbox_and_changes_nothing_else() {
    let sandbox = Program::new(
        "/usr/bin/bwrap",
        [
            "--unshare-user",
            "--ro-bind",
            "/usr",
            "/usr",
            "--",
            "/bin/sh",
        ],
    );
    let wrapped = network::wrap(&isolation(false), &sandbox);
    assert_eq!(wrapped.name, "/usr/bin/pasta");
    let rendered = words(&wrapped.args);
    let end = rendered.iter().position(|word| word == "--").unwrap();
    assert_eq!(rendered[end + 1], "/usr/bin/bwrap");
    assert_eq!(rendered[end + 2..], words(&sandbox.args)[..]);
}

#[test]
fn relaying_places_the_agent_inside_pasta_and_preserves_the_sandbox() {
    let sandbox = Program::new(
        "/usr/bin/bwrap",
        [
            "--json-status-fd",
            "9",
            "--seccomp",
            "10",
            "--",
            "/bin/true",
        ],
    );
    let wrapped = network::wrap_relayed(
        &isolation(false),
        &sandbox,
        std::path::Path::new("/usr/bin/wrappings-agent"),
        std::path::Path::new("/run/relay"),
        &[9, 10],
    );
    assert_eq!(wrapped.name, "/usr/bin/pasta");
    let rendered = words(&wrapped.args);
    let end = rendered.iter().position(|word| word == "--").unwrap();
    assert_eq!(
        rendered[end + 1..end + 9],
        [
            "/bin/sh",
            "-c",
            "exec \"$0\" \"$@\"",
            "/usr/bin/wrappings-agent",
            "--relay-fds",
            "/run/relay",
            "9,10",
            "--"
        ]
    );
    assert_eq!(rendered[end + 9], "/usr/bin/bwrap");
    assert_eq!(rendered[end + 10..], words(&sandbox.args));
}

#[test]
fn a_nameserver_line_is_read_the_way_the_resolver_reads_it() {
    assert_eq!(
        network::nameservers("nameserver 1.1.1.1\n#nameserver 8.8.8.8\nnameserver\t9.9.9.9\n"),
        ["1.1.1.1", "9.9.9.9"]
    );
    assert!(network::is_loopback("127.0.0.53"));
    assert!(network::is_loopback("::1"));
    assert!(!network::is_loopback("1.1.1.1"));
    assert!(!network::is_loopback("nonsense"));
}

#[test]
fn the_denied_syscalls_do_not_intersect_networking() {
    let networking = [
        "socket",
        "bind",
        "connect",
        "listen",
        "accept4",
        "sendto",
        "recvfrom",
        "sendmsg",
        "recvmsg",
        "getsockopt",
        "setsockopt",
        "socketpair",
        "poll",
    ];
    let denied: Vec<&str> = wrappings_core::seccomp::DENIED
        .iter()
        .map(|(name, _)| *name)
        .collect();
    for call in networking {
        assert!(
            !denied.contains(&call),
            "the syscall filter denies {call}, which every isolated instance needs"
        );
    }
    assert!(
        denied.len() > 30,
        "the denied table shrank to {}",
        denied.len()
    );
}
