use super::TerminalParser;
use crate::events::{ShellIntegrationMarker, TerminalOutputEvent, WorkingDirectoryMetadata};
use crate::screen::Screen;

fn observed(stream: &[u8], chunk_size: usize) -> (Vec<TerminalOutputEvent>, Vec<u8>, String) {
    let mut parser = TerminalParser::default();
    let mut screen = Screen::new(3, 80);
    for chunk in stream.chunks(chunk_size) {
        assert_eq!(parser.put_bytes(&mut screen, chunk).consumed, chunk.len());
    }
    (
        parser.drain_output_events(),
        screen.drain_replies(),
        screen.row_text(0),
    )
}

#[test]
fn all_builtins_keep_event_and_reply_order_for_bel_st_and_fragmented_bytes() {
    let stream = b"\x1b]0;first\x07\x1b]1;second\x1b\\\x1b]2;third\x07\
        \x1b]7;file:///tmp\x1b\\\x1b]8;id=tag;https://example.test\x07X\
        \x1b]8;;\x1b\\\x1b]10;#123456\x07\x1b]11;#abcdef\x1b\\\x1b]12;#445566\x07\
        \x1b]10;?\x07\x1b]11;?\x1b\\\x1b]12;?\x07\
        \x1b]110;\x07\x1b]111;\x1b\\\x1b]112;\x07\x1b]133;A\x1b\\\
        \x1b]999;ignored\x07Z";
    let expected_events = vec![
        TerminalOutputEvent::TitleChanged("first".into()),
        TerminalOutputEvent::TitleChanged("second".into()),
        TerminalOutputEvent::TitleChanged("third".into()),
        TerminalOutputEvent::WorkingDirectoryChanged(WorkingDirectoryMetadata {
            host: None,
            path: "/tmp".into(),
        }),
        TerminalOutputEvent::ShellIntegration(ShellIntegrationMarker::PromptStart),
    ];
    let bulk = observed(stream, stream.len());
    assert_eq!(bulk.0, expected_events);
    assert_eq!(bulk.1, b"\x1b]10;rgb:1212/3434/5656\x07\x1b]11;rgb:abab/cdcd/efef\x1b\\\x1b]12;rgb:4444/5555/6666\x07");
    assert!(bulk.2.starts_with("XZ"));
    for chunk in [1, 2, 3, 7, 31] {
        assert_eq!(observed(stream, chunk), bulk, "fragment size {chunk}");
    }
}

#[test]
fn empty_payloads_and_ris_keep_reset_order_across_terminators() {
    let stream = b"\x1b]0;\x07\x1b]7;\x1b\\\x1b]133;\x07\x1bcX";
    let (events, replies, text) = observed(stream, 1);
    assert_eq!(
        events,
        vec![
            TerminalOutputEvent::TitleReset,
            TerminalOutputEvent::WorkingDirectoryReset,
            TerminalOutputEvent::ShellIntegrationReset,
            TerminalOutputEvent::TitleReset,
            TerminalOutputEvent::WorkingDirectoryReset,
            TerminalOutputEvent::ShellIntegrationReset,
            TerminalOutputEvent::ProgressChanged(crate::events::ProgressState::Hidden),
            TerminalOutputEvent::ProgramStatusReset,
        ]
    );
    assert!(replies.is_empty());
    assert!(text.starts_with('X'));
}

#[test]
fn invalid_and_oversized_payloads_are_ignored_without_swallowing_later_text() {
    let mut stream = Vec::new();
    for command in [b"0".as_slice(), b"1", b"2"] {
        stream.extend_from_slice(b"\x1b]");
        stream.extend_from_slice(command);
        stream.extend_from_slice(b";bad\x00title\x07");
    }
    for (command, payload) in [
        (b"7".as_slice(), b"file:///bad%gg".as_slice()),
        (b"8", b"id;https://example.test"),
        (b"10", b"red"),
        (b"11", b"red"),
        (b"12", b"red"),
        (b"110", b"?"),
        (b"111", b"?"),
        (b"112", b"?"),
        (b"133", b"D;NaN"),
    ] {
        stream.extend_from_slice(b"\x1b]");
        stream.extend_from_slice(command);
        stream.extend_from_slice(b";");
        stream.extend_from_slice(payload);
        stream.extend_from_slice(b"\x1b\\");
    }
    for (command, count) in [
        (b"0".as_slice(), 257),
        (b"7", 2050),
        (b"8", 2050),
        (b"133", 1025),
    ] {
        stream.extend_from_slice(b"\x1b]");
        stream.extend_from_slice(command);
        stream.extend_from_slice(b";");
        match command {
            b"7" => stream.extend_from_slice(b"file:///"),
            b"8" => stream.extend_from_slice(b";"),
            _ => {}
        }
        stream.extend(std::iter::repeat_n(b'a', count));
        stream.push(0x07);
    }
    stream.extend_from_slice(b"\x1b]999;ignored\x07\x1b]0;");
    stream.extend(std::iter::repeat_n(b'a', 4097));
    stream.extend_from_slice(b"\x07OK");
    let (events, replies, text) = observed(&stream, 1);
    assert!(events.is_empty(), "events: {events:?}");
    assert!(replies.is_empty());
    assert!(text.starts_with("OK"), "text: {text:?}");
}

#[test]
fn osc9_777_and_7501_coexist_with_harbor_project_events_and_reset_on_ris() {
    let mut parser = TerminalParser::default();
    let mut screen = Screen::new(3, 80);
    let stream = b"\x1b]9;4;1;45\x07\
        \x1b]9;4;5;99\x07\
        \x1b]9;Build complete\x1b\\\
        \x1b]777;notify;Agent;Waiting; yes?\x07\
        \x1b]777;vendor;hello;world\x07\
        \x1b]7501;waiting_input;Approve command\x1b\\\
        \x1b]7501;unknown_state;ignored\x07";
    assert_eq!(parser.put_bytes(&mut screen, stream).consumed, stream.len());
    assert_eq!(
        screen.progress_state(),
        crate::events::ProgressState::Normal(Some(45))
    );
    assert_eq!(
        screen.program_status(),
        Some(&crate::events::ProgramStatus {
            kind: crate::events::ProgramStatusKind::WaitingInput,
            message: Some("Approve command".to_owned()),
        })
    );

    let events = parser.drain_output_events();
    assert_eq!(
        events[0],
        TerminalOutputEvent::ProgressChanged(crate::events::ProgressState::Normal(Some(45)))
    );
    assert_eq!(
        events[1],
        TerminalOutputEvent::Notification(crate::events::TerminalNotification {
            title: None,
            body: "Build complete".to_owned(),
        })
    );
    assert_eq!(
        events[2],
        TerminalOutputEvent::Notification(crate::events::TerminalNotification {
            title: Some("Agent".to_owned()),
            body: "Waiting; yes?".to_owned(),
        })
    );
    assert_eq!(
        events[3],
        TerminalOutputEvent::Osc777Extension(b"vendor;hello;world".to_vec())
    );
    assert_eq!(
        events[4],
        TerminalOutputEvent::ProgramStatusChanged(crate::events::ProgramStatus {
            kind: crate::events::ProgramStatusKind::WaitingInput,
            message: Some("Approve command".to_owned()),
        })
    );
    assert_eq!(events.len(), 5);

    // RIS clears retained progress and OSC 7501 program status.
    parser.put_bytes(&mut screen, b"\x1bc");
    assert_eq!(
        screen.progress_state(),
        crate::events::ProgressState::Hidden
    );
    assert_eq!(screen.program_status(), None);
    let reset_events = parser.drain_output_events();
    assert!(reset_events.contains(&TerminalOutputEvent::ProgressChanged(
        crate::events::ProgressState::Hidden
    )));
    assert!(reset_events.contains(&TerminalOutputEvent::ProgramStatusReset));
}

#[test]
fn osc777_extension_bounds_payload_and_ignores_malformed_notify() {
    let mut parser = TerminalParser::default();
    let mut screen = Screen::new(3, 80);

    let malformed_notify = b"\x1b]777;notify;missing-separator\x07";
    let empty_ext = b"\x1b]777;\x07";
    // harbor-parser caps total OSC bytes (including "777;") at 4096 -> max 4092 payload bytes on the wire.
    let valid_ext = format!("\x1b]777;{}\x07", "a".repeat(4092));
    let oversized_ext = format!("\x1b]777;{}\x07", "b".repeat(4093));

    parser.put_bytes(&mut screen, malformed_notify);
    parser.put_bytes(&mut screen, empty_ext);
    parser.put_bytes(&mut screen, valid_ext.as_bytes());
    parser.put_bytes(&mut screen, oversized_ext.as_bytes());

    let events = parser.drain_output_events();
    assert_eq!(
        events,
        vec![TerminalOutputEvent::Osc777Extension(vec![b'a'; 4092])]
    );
}

#[test]
fn osc99_coexists_with_osc7_rejects_malformed_without_notification_and_resets_on_ris() {
    let stream = b"\x1b]9;9;C:\\Users\\Alice\x07\
        \x1b]9;9;\x07\
        \x1b]9;9;\"C:\\Program Files\\My;App\"\x1b\\\
        \x1b]7;file://localhost/C:/repo\x07\
        \x1b]9;9\x07\
        \x1b]9;9;\"\"\x07\
        \x1b]9;9;\\\\server\\share\x1b\\\
        \x1b]9;9;relative\\path\x07\
        \x1b]9;9;C:\\bad\x00nul\x07\
        \x1b]9;9;C:\\a\"b\x07\
        \x1b]9;9;C:\\Users\\Bob\x1b\\\
        \x1bc";
    let expected = vec![
        TerminalOutputEvent::WorkingDirectoryChanged(WorkingDirectoryMetadata {
            host: None,
            path: "/C:/Users/Alice".into(),
        }),
        TerminalOutputEvent::WorkingDirectoryReset,
        TerminalOutputEvent::WorkingDirectoryChanged(WorkingDirectoryMetadata {
            host: None,
            path: "/C:/Program Files/My;App".into(),
        }),
        TerminalOutputEvent::WorkingDirectoryChanged(WorkingDirectoryMetadata {
            host: Some("localhost".into()),
            path: "/C:/repo".into(),
        }),
        TerminalOutputEvent::WorkingDirectoryChanged(WorkingDirectoryMetadata {
            host: None,
            path: "/C:/Users/Bob".into(),
        }),
        TerminalOutputEvent::TitleReset,
        TerminalOutputEvent::WorkingDirectoryReset,
        TerminalOutputEvent::ShellIntegrationReset,
        TerminalOutputEvent::ProgressChanged(crate::events::ProgressState::Hidden),
        TerminalOutputEvent::ProgramStatusReset,
    ];
    let bulk = observed(stream, stream.len());
    assert_eq!(bulk.0, expected);
    assert!(
        !bulk
            .0
            .iter()
            .any(|event| matches!(event, TerminalOutputEvent::Notification(_)))
    );
    for chunk in [1, 2, 7] {
        assert_eq!(observed(stream, chunk), bulk, "fragment size {chunk}");
    }
}
