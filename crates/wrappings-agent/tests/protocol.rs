#![allow(clippy::unwrap_used)]
#![allow(dead_code)]
#![allow(clippy::expect_used)]

#[path = "../src/protocol.rs"]
mod protocol;

use protocol::{HEADER, MAX_PAYLOAD, Refusal};

fn framed(arguments: &[&str]) -> Vec<u8> {
    protocol::request(
        &arguments
            .iter()
            .map(|argument| argument.as_bytes().to_vec())
            .collect::<Vec<Vec<u8>>>(),
    )
}

fn header_of(frame: &[u8]) -> Result<protocol::Header, Refusal> {
    let mut bytes = [0u8; HEADER];
    bytes.copy_from_slice(&frame[..HEADER]);
    protocol::header(&bytes)
}

#[test]
fn a_request_round_trips() {
    for arguments in [
        vec![],
        vec!["https://example.invalid"],
        vec!["--new-window", "https://example.invalid"],
        vec!["a space", "a\ttab", "a\nnewline", "a\"quote"],
    ] {
        let frame = framed(&arguments);
        let header = header_of(&frame).unwrap();
        assert_eq!(header.length as usize, frame.len() - HEADER);
        let parsed = protocol::arguments(&frame[HEADER..]).unwrap();
        let text: Vec<String> = parsed
            .iter()
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect();
        assert_eq!(text, arguments);
    }
}

#[test]
fn an_argument_may_hold_any_byte_but_nul() {
    let odd: Vec<u8> = (1u8..=255).collect();
    let frame = protocol::request(std::slice::from_ref(&odd));
    let parsed = protocol::arguments(&frame[HEADER..]).unwrap();
    assert_eq!(parsed, vec![odd]);
}

#[test]
fn every_malformed_header_is_named() {
    let mut frame = framed(&["x"]);
    frame[0] = b'x';
    assert_eq!(header_of(&frame), Err(Refusal::NotOurs));

    let mut frame = framed(&["x"]);
    frame[4] = 2;
    assert_eq!(header_of(&frame), Err(Refusal::Version(2)));

    let mut frame = framed(&["x"]);
    frame[6] = 9;
    assert_eq!(header_of(&frame), Err(Refusal::Kind(9)));

    let mut frame = framed(&["x"]);
    frame[8..12].copy_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
    assert_eq!(header_of(&frame), Err(Refusal::TooLong(MAX_PAYLOAD + 1)));

    let mut frame = framed(&["x"]);
    frame[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(header_of(&frame), Err(Refusal::TooLong(u32::MAX)));
}

#[test]
fn a_payload_must_be_terminated_and_carry_no_empty_argument() {
    assert_eq!(protocol::arguments(b"one"), Err(Refusal::Unterminated));
    assert_eq!(
        protocol::arguments(&[0u8; 100]),
        Err(Refusal::EmptyArgument)
    );
    assert_eq!(
        protocol::arguments(b"one\0\0two\0"),
        Err(Refusal::EmptyArgument)
    );
    assert_eq!(protocol::arguments(b""), Ok(Vec::new()));
    assert_eq!(protocol::arguments(b"one\0"), Ok(vec![b"one".to_vec()]));
}

#[test]
fn the_version_refusal_names_both_versions_and_the_remedy() {
    let reported = Refusal::Version(2).to_string();
    assert!(reported.contains("version 1"), "{reported}");
    assert!(reported.contains("version 2"), "{reported}");
    assert!(reported.contains("restart the instance"), "{reported}");
}

#[test]
fn a_result_carries_its_outcome_byte_and_text() {
    let frame = protocol::result(protocol::REJECTED, "no");
    let header = header_of(&frame).unwrap_err();
    assert_eq!(header, Refusal::Kind(protocol::KIND_RESULT));
    assert_eq!(frame[HEADER], protocol::REJECTED);
    assert_eq!(&frame[HEADER + 1..], b"no");
}
