use std::collections::BTreeSet;

use crate::config::Portal;
use crate::portal::PORTAL_NAME_PREFIX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogMode {
    Parsed,
    Raw,
}

impl std::str::FromStr for LogMode {
    type Err = crate::value::ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "parsed" => Ok(Self::Parsed),
            "raw" => Ok(Self::Raw),
            _ => Err(crate::value::ValueError::new(
                "dbus log mode",
                s,
                "the modes are parsed and raw",
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    WantsToOwn {
        name: String,
    },
    WantsToSee {
        name: String,
    },
    WantsToTalk {
        name: String,
    },
    BlockedCall {
        destination: String,
        interface: String,
        member: String,
        path: String,
        hidden: bool,
    },
    BlockedBroadcast {
        sender: String,
        interface: String,
        member: String,
        path: String,
    },
    ProxyGone,
}

impl Finding {
    pub fn lines(&self) -> Vec<String> {
        match self {
            Self::WantsToOwn { name } => vec![
                format!("own {name}"),
                "add it to instance.toml under [dbus.session]:".to_owned(),
                crate::value::toml_list("own", std::slice::from_ref(name)),
            ],
            Self::WantsToTalk { name } => vec![
                format!("talk {name}"),
                "add it to instance.toml under [dbus.session]:".to_owned(),
                crate::value::toml_list("talk", std::slice::from_ref(name)),
            ],
            Self::WantsToSee { name } => vec![
                format!("see {name}"),
                "add it to instance.toml under [dbus.session]:".to_owned(),
                crate::value::toml_list("talk", std::slice::from_ref(name)),
            ],
            Self::BlockedCall {
                destination,
                interface,
                member,
                path,
                hidden,
            } => {
                let call = format!("call {interface}.{member} at {path} on {destination}");
                if *hidden {
                    return vec![call, format!("add {destination} to dbus.session.talk")];
                }
                match grant_for(interface) {
                    Some(grant) => vec![call, format!("add {grant} to portals.grants")],
                    None => vec![
                        call,
                        format!("add a dbus.session.call entry for {interface} at {path}"),
                    ],
                }
            }
            Self::BlockedBroadcast {
                sender,
                interface,
                member,
                path,
            } => vec![
                format!("signal {interface}.{member} at {path} from {sender}"),
                format!("add {sender} to dbus.session.talk"),
            ],
            Self::ProxyGone => vec![
                "the bus proxy exited while the sandbox was running".to_owned(),
                "the session and system buses were lost from that moment".to_owned(),
            ],
        }
    }
}

fn grant_for(interface: &str) -> Option<&'static str> {
    if !interface.starts_with(PORTAL_NAME_PREFIX) {
        return None;
    }
    Portal::ALL
        .iter()
        .find(|grant| grant.interface().as_str() == interface)
        .map(|grant| grant.keyword())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    findings: BTreeSet<Finding>,
    pub unparsed: usize,
}

impl Report {
    pub fn findings(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn len(&self) -> usize {
        self.findings.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Header {
    Call {
        destination: String,
        interface: String,
        member: String,
        path: String,
    },
    IncomingSignal {
        sender: String,
        interface: String,
        member: String,
        path: String,
    },
    Other,
}

#[derive(Debug, Default)]
pub struct Parser {
    header: Option<Header>,
    filtering: Option<(String, u32)>,
    denied: bool,
    hidden: bool,
    filtered_in: bool,
    report: Report,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn push(&mut self, line: &str) -> Vec<Finding> {
        let line = line.trim_end_matches(['\n', '\r']);
        if let Some(header) = parse_header(line) {
            let found = self.close();
            self.header = Some(header);
            return found;
        }
        match line {
            "*DENIED*" | "*DENIED* (ping)" => self.denied = true,
            "*HIDDEN*" | "*HIDDEN* (ping)" => self.hidden = true,
            "*FILTERED IN*" => self.filtered_in = true,
            "*SKIPPED*" | "*REWRITTEN*" | "*Invalid reply*" | "*Unexpected reply*" => {}
            _ => match parse_filtering(line) {
                Some(filtering) => self.filtering = Some(filtering),
                None => self.report.unparsed += 1,
            },
        }
        Vec::new()
    }

    pub fn finish(&mut self) -> Vec<Finding> {
        self.close()
    }

    pub fn note(&mut self, finding: Finding) -> Vec<Finding> {
        self.remember(vec![finding])
    }

    fn close(&mut self) -> Vec<Finding> {
        let header = self.header.take();
        let filtering = self.filtering.take();
        let denied = std::mem::take(&mut self.denied);
        let hidden = std::mem::take(&mut self.hidden);
        let filtered_in = std::mem::take(&mut self.filtered_in);

        let mut found = Vec::new();
        if let Some((name, required)) = filtering {
            match required {
                3 => found.push(Finding::WantsToOwn { name }),
                2 => found.push(Finding::WantsToTalk { name }),
                _ => found.push(Finding::WantsToSee { name }),
            }
            return self.remember(found);
        }
        match header {
            Some(Header::Call {
                destination,
                interface,
                member,
                path,
            }) if denied || hidden => found.push(Finding::BlockedCall {
                destination,
                interface,
                member,
                path,
                hidden,
            }),
            Some(Header::IncomingSignal {
                sender,
                interface,
                member,
                path,
            }) if filtered_in => found.push(Finding::BlockedBroadcast {
                sender,
                interface,
                member,
                path,
            }),
            _ => {}
        }
        self.remember(found)
    }

    fn remember(&mut self, found: Vec<Finding>) -> Vec<Finding> {
        found
            .into_iter()
            .filter(|finding| self.report.findings.insert(finding.clone()))
            .collect()
    }
}

fn parse_header(line: &str) -> Option<Header> {
    let (incoming, rest) = match line.split_at_checked(1)? {
        ("C", rest) => (false, rest),
        ("B", rest) => (true, rest),
        _ => return None,
    };
    let (serial, rest) = rest.split_once(if incoming { ": <- " } else { ": -> " })?;
    let digits = serial.strip_prefix('-').unwrap_or(serial);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    for (verb, is_signal) in [(" call ", false), (" signal ", true)] {
        if let Some((peer, tail)) = rest.split_once(verb) {
            let (qualified, path) = match tail.rsplit_once(" at ") {
                Some((qualified, path)) => (qualified, path),
                None => (tail, ""),
            };
            let (interface, member) = split_qualified(qualified);
            if is_signal && incoming {
                return Some(Header::IncomingSignal {
                    sender: peer.to_owned(),
                    interface,
                    member,
                    path: path.to_owned(),
                });
            }
            if !is_signal && !incoming {
                return Some(Header::Call {
                    destination: peer.to_owned(),
                    interface,
                    member,
                    path: path.to_owned(),
                });
            }
            return Some(Header::Other);
        }
    }
    Some(Header::Other)
}

fn split_qualified(qualified: &str) -> (String, String) {
    match qualified.rsplit_once('.') {
        Some((interface, member)) => (interface.to_owned(), member.to_owned()),
        None => (String::new(), qualified.to_owned()),
    }
}

fn parse_filtering(line: &str) -> Option<(String, u32)> {
    let rest = line.strip_prefix("Filtering message due to arg0 ")?;
    let (name, rest) = rest.split_once(", policy: ")?;
    let required = rest.split_once("(required ")?.1;
    let required = required.strip_suffix(')')?;
    Some((name.to_owned(), required.parse().ok()?))
}
