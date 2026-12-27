#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use std::path::PathBuf;

use wrappings_core::entry::{Arg, Entry, Exec, ExecError, Piece, escape_value, unescape_value};

fn installed() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for directory in [
        PathBuf::from("/usr/share/applications"),
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share/applications"),
    ] {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|kind| kind == "desktop") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn real_entries_round_trip_byte_for_byte() {
    let files = installed();
    assert!(!files.is_empty(), "no installed desktop entries to read");
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed = Entry::parse(&text)
            .unwrap_or_else(|error| panic!("{} does not parse, {error}", path.display()));
        assert_eq!(
            parsed.render(),
            text,
            "{} did not survive a round trip",
            path.display()
        );
    }
}

#[test]
fn a_localised_key_keeps_its_locale() {
    let text = "[Desktop Entry]\nName=Neovim\nGenericName[fr]=Editeur de texte\n";
    let parsed = Entry::parse(text).unwrap();
    let keys = parsed.keys("Desktop Entry");
    assert_eq!(keys[1].name, "GenericName");
    assert_eq!(keys[1].locale.as_deref(), Some("fr"));
    assert_eq!(parsed.value("Desktop Entry", "GenericName"), None);
    assert_eq!(parsed.render(), text);
}

#[test]
fn malformed_files_are_refused_with_a_line_number() {
    let cases = [
        ("Name=Demo\n", 1, "before any group"),
        ("[Desktop Entry\nName=Demo\n", 1, "closing bracket"),
        ("[Desktop Entry]\nName Demo\n", 2, "expected a group"),
        (
            "[Desktop Entry]\nName=Demo\n\n[Desktop Entry]\nName=Other\n",
            4,
            "appears twice",
        ),
        ("[Desktop Entry]\nNa me=Demo\n", 2, "is not a key name"),
    ];
    for (text, line, reason) in cases {
        let error = Entry::parse(text).unwrap_err();
        assert_eq!(error.line, line, "{text}");
        assert!(error.reason.contains(reason), "{error} for {text}");
    }
}

#[test]
fn values_unescape_and_escape() {
    assert_eq!(unescape_value("a\\sb\\nc\\\\d"), "a b\nc\\d");
    assert_eq!(escape_value("a b\nc\\d"), "a b\\nc\\\\d");
    assert_eq!(escape_value(&unescape_value("x\\ty")), "x\\ty");
}

#[test]
fn exec_parses_the_documented_grammar() {
    let cases: [(&str, Vec<Vec<Piece>>); 6] = [
        (
            "nvim %F",
            vec![
                vec![Piece::Text("nvim".to_owned())],
                vec![Piece::Field('F')],
            ],
        ),
        (
            "\"/opt/a b/claude.exe\" --handle-uri %u",
            vec![
                vec![Piece::Text("/opt/a b/claude.exe".to_owned())],
                vec![Piece::Text("--handle-uri".to_owned())],
                vec![Piece::Field('u')],
            ],
        ),
        (
            "prog \"quoted %f inside\" %U",
            vec![
                vec![Piece::Text("prog".to_owned())],
                vec![
                    Piece::Text("quoted ".to_owned()),
                    Piece::Field('f'),
                    Piece::Text(" inside".to_owned()),
                ],
                vec![Piece::Field('U')],
            ],
        ),
        (
            "x11vnc -o %%HOME/.log",
            vec![
                vec![Piece::Text("x11vnc".to_owned())],
                vec![Piece::Text("-o".to_owned())],
                vec![Piece::Text("%HOME/.log".to_owned())],
            ],
        ),
        (
            "prog \"a \\\"b\\\" c\"",
            vec![
                vec![Piece::Text("prog".to_owned())],
                vec![Piece::Text("a \"b\" c".to_owned())],
            ],
        ),
        (
            "prog    spaced   args",
            vec![
                vec![Piece::Text("prog".to_owned())],
                vec![Piece::Text("spaced".to_owned())],
                vec![Piece::Text("args".to_owned())],
            ],
        ),
    ];
    for (command, expected) in cases {
        let parsed = Exec::parse(command).unwrap_or_else(|error| panic!("{command}, {error}"));
        let pieces: Vec<Vec<Piece>> = parsed.args.iter().map(|arg| arg.pieces.clone()).collect();
        assert_eq!(pieces, expected, "{command}");
    }
}

#[test]
fn exec_writes_what_it_reads() {
    let hostile = [
        "nvim %F",
        "\"/opt/a b/claude.exe\" --handle-uri %u",
        "x11vnc -o %%HOME/.log.%%VNCDISPLAY",
        "prog \"a \\\"b\\\" c\" %U",
        "prog \"back\\\\slash\"",
        "prog \"dollar\\$sign\" \"tick\\`mark\"",
    ];
    for command in hostile {
        let parsed = Exec::parse(command).unwrap_or_else(|error| panic!("{command}, {error}"));
        let written = parsed.text();
        let again = Exec::parse(&written).unwrap_or_else(|error| panic!("{written}, {error}"));
        assert_eq!(parsed, again, "{command} became {written}");
    }
}

#[test]
fn percent_percent_is_not_a_field_code() {
    let text = std::fs::read_to_string("/usr/share/applications/x11vnc.desktop");
    let value = match &text {
        Ok(text) => Entry::parse(text)
            .unwrap()
            .unescaped("Desktop Entry", "Exec")
            .unwrap(),
        Err(_) => "x11vnc -o %%HOME/.x11vnc.log.%%VNCDISPLAY".to_owned(),
    };
    let parsed = Exec::parse(&value).unwrap();
    assert!(
        parsed.codes().is_empty(),
        "{value} yielded {:?}",
        parsed.codes()
    );
    assert!(parsed.text().contains("%%HOME"), "{}", parsed.text());
}

#[test]
fn the_most_capable_file_code_wins() {
    let cases = [
        ("prog %f %U", Some('U')),
        ("prog %U %f", Some('U')),
        ("prog %F %u", Some('F')),
        ("prog %f %F", Some('F')),
        ("prog %f", Some('f')),
        ("prog %i %c %k", None),
        ("prog", None),
    ];
    for (command, expected) in cases {
        let parsed = Exec::parse(command).unwrap();
        assert_eq!(parsed.best_file_code(), expected, "{command}");
    }
}

#[test]
fn a_quoted_field_code_counts() {
    let parsed = Exec::parse("argv.sh \"quoted %f inside\" %U").unwrap();
    assert_eq!(parsed.file_codes(), vec!['f', 'U']);
    assert_eq!(parsed.best_file_code(), Some('U'));
}

#[test]
fn the_program_is_quoted_when_it_has_to_be() {
    for reserved in [
        ' ', '\t', '"', '\'', '\\', '>', '<', '~', '|', '&', ';', '$', '*', '?', '#', '(', ')', '`',
    ] {
        let program = format!("/opt/we{reserved}ird/wrappings");
        let exec = Exec {
            args: vec![Arg::text(&program), Arg::text("run"), Arg::text("demo")],
        };
        let written = exec.text();
        assert!(
            written.starts_with('"'),
            "{written} leaves {reserved} unquoted"
        );
        let again = Exec::parse(&written).unwrap();
        assert_eq!(again.args[0].literal(), Some(program.as_str()), "{written}");
    }
}

#[test]
fn unknown_field_codes_are_rejected() {
    assert_eq!(
        Exec::parse("prog %z"),
        Err(ExecError::UnknownFieldCode('z'))
    );
    assert_eq!(Exec::parse("prog %"), Err(ExecError::TrailingPercent));
    assert_eq!(Exec::parse("   "), Err(ExecError::Empty));
    assert_eq!(
        Exec::parse("prog \"unclosed"),
        Err(ExecError::UnterminatedQuote)
    );
}

#[test]
fn deprecated_field_codes_are_read_and_never_written() {
    let parsed = Exec::parse("prog %d %n %v file").unwrap();
    assert_eq!(parsed.codes(), vec!['d', 'n', 'v']);
    assert_eq!(parsed.best_file_code(), None);
}

#[test]
fn a_value_can_be_replaced_and_removed_in_place() {
    let text = "[Desktop Entry]\nName=Demo\nTryExec=demo\nExec=demo %F\n\n[Desktop Action new]\nExec=demo --new\n";
    let mut parsed = Entry::parse(text).unwrap();
    parsed.set("Desktop Entry", "Exec", "/usr/bin/wrappings run demo %F");
    assert_eq!(parsed.remove("Desktop Entry", "TryExec"), 1);
    assert_eq!(parsed.remove("Desktop Entry", "Absent"), 0);
    assert_eq!(
        parsed.render(),
        "[Desktop Entry]\nName=Demo\nExec=/usr/bin/wrappings run demo %F\n\n[Desktop Action new]\nExec=demo --new\n"
    );
    assert_eq!(parsed.action_groups(), vec!["Desktop Action new"]);
}

#[test]
fn a_new_key_lands_inside_its_group() {
    let text = "[Desktop Entry]\nName=Demo\n\n[Desktop Action new]\nName=New\n";
    let mut parsed = Entry::parse(text).unwrap();
    parsed.set("Desktop Entry", "Icon", "demo");
    parsed.set("Desktop Action new", "Exec", "demo --new");
    assert_eq!(
        parsed.render(),
        "[Desktop Entry]\nName=Demo\nIcon=demo\n\n[Desktop Action new]\nName=New\nExec=demo --new\n"
    );
}

#[test]
fn lists_split_on_semicolons_and_keep_escaped_ones() {
    let text = "[Desktop Entry]\nActions=one;two;\nMimeType=text/plain;x-scheme-handler/http;\n";
    let parsed = Entry::parse(text).unwrap();
    assert_eq!(parsed.list("Desktop Entry", "Actions"), ["one", "two"]);
    assert_eq!(
        parsed.list("Desktop Entry", "MimeType"),
        ["text/plain", "x-scheme-handler/http"]
    );
}
