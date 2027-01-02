use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use harbor_config::{AppearanceSettings, Palette, RawKeybindings};
use harbor_terminal::Terminal;
use harbor_terminal::input::{
    TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};

use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::protocol::{
    ClientHello, ClientMessage, ConfigUpdateDto, ConnectMode, GroupIdDto, HandshakeOutcome,
    HostEffectDto, PaneActionDto, PaneIdDto, PaneNodeDto, PaneResizeDto, ProjectionCellsDto,
    RailItemDto, ServerHello, ServerMessage, SessionIdDto, SessionSnapshotDto, TabActionDto,
    TabGroupDto, TabIdDto, TabSummaryDto, TerminalProjectionDto, WorkspaceTopologyDto,
};
use harbor_ipc::transport::{
    PipeListener, PipeStream, client_handshake, server_read_hello, server_send_hello,
};
use harbor_ipc::{IpcError, PROTOCOL_VERSION};

static PIPE_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_pipe_name(label: &str) -> String {
    let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        r"\\.\pipe\harbor-ipc-test-{label}-{}-{seq}",
        std::process::id()
    )
}

#[test]
fn listener_rejects_duplicate_bind_on_same_pipe() {
    let pipe = unique_pipe_name("dup-bind");
    let _first = PipeListener::bind(&pipe).expect("first bind");
    let err = match PipeListener::bind(&pipe) {
        Ok(_) => panic!("second bind must fail"),
        Err(err) => err,
    };
    assert!(matches!(err, IpcError::ServerAlreadyRunning(_)));
}

#[test]
fn handshake_rejects_mismatched_protocol_version_without_hanging() {
    let pipe = unique_pipe_name("mismatch");
    let listener = PipeListener::bind(&pipe).expect("bind");

    let server = std::thread::spawn(move || {
        let mut stream = listener.accept().expect("accept");
        let hello = server_read_hello(&mut stream).expect("read hello");
        assert_eq!(hello.protocol_version, PROTOCOL_VERSION + 77);
        server_send_hello(
            &mut stream,
            HandshakeOutcome::VersionMismatch {
                server_version: PROTOCOL_VERSION,
            },
        )
        .expect("send mismatch");
    });

    let mut client = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("connect");
    write_message(
        &mut client,
        &ClientHello {
            protocol_version: PROTOCOL_VERSION + 77,
            client_pid: std::process::id(),
            mode: ConnectMode::Attach,
        },
    )
    .expect("write client hello");
    let reply: ServerHello = read_message(&mut client).expect("read mismatch reply");
    assert_eq!(
        reply.outcome,
        HandshakeOutcome::VersionMismatch {
            server_version: PROTOCOL_VERSION
        }
    );

    server.join().expect("server thread");
}

#[test]
fn named_pipe_full_duplex_roundtrip_for_all_protocol_categories() {
    let pipe = unique_pipe_name("roundtrip");
    let listener = PipeListener::bind(&pipe).expect("bind");

    let mut term = Terminal::new_headless(4, 12);
    term.put_str("boot");
    let now = Instant::now();
    let initial_update = term.read_update(now);
    let initial_dto =
        TerminalProjectionDto::from_projection(initial_update.projection(), true, now);
    term.acknowledge_update(&initial_update);

    term.put_str("!");
    let delta_update = term.read_update(now);
    let delta_dto = TerminalProjectionDto::from_projection(delta_update.projection(), false, now);
    assert!(matches!(delta_dto.cells, ProjectionCellsDto::Delta(_)));

    let initial_dto_clone = initial_dto.clone();
    let delta_dto_clone = delta_dto.clone();

    let server = std::thread::spawn(move || {
        // 1. Primary attach client
        let mut stream = listener.accept().expect("accept attach");
        let hello = server_read_hello(&mut stream).expect("read hello");
        assert_eq!(hello.mode, ConnectMode::Attach);
        server_send_hello(&mut stream, HandshakeOutcome::Accepted).expect("accept");

        let (mut reader, mut writer) = stream.try_split().expect("split");

        let topology = WorkspaceTopologyDto {
            groups: vec![TabGroupDto {
                id: GroupIdDto(1),
                name: "Work".to_owned(),
                default_directory: None,
                color_tag: None,
                collapsed: false,
                persistent: false,
            }],
            rail_order: vec![RailItemDto::Tab(TabIdDto(1))],
            tabs: vec![TabSummaryDto {
                id: TabIdDto(1),
                group_id: None,
                title: "pwsh".to_owned(),
                custom_title: None,
                color_tag: Some(harbor_ipc::protocol::TabColorTagDto::Green),
                pinned: false,
                focused_pane: PaneIdDto(1),
                maximized_pane: None,
                unread: false,
                command_status: None,
                command_duration_ms: None,
                progress: harbor_terminal::events::ProgressState::Normal(Some(42)),
                program_status: Some(harbor_terminal::events::ProgramStatusKind::WaitingInput),
                pending_command_status: None,
                pending_program_status: Some(
                    harbor_terminal::events::ProgramStatusKind::WaitingInput,
                ),
                needs_attention: true,
                broadcast_input: false,
                tree: PaneNodeDto::Leaf {
                    pane_id: PaneIdDto(1),
                    session_id: SessionIdDto(1),
                    is_remote_ssh: false,
                    exit_state: None,
                },
            }],
            active_tab: Some(TabIdDto(1)),
            scratchpad: None,
        };

        write_message(
            &mut writer,
            &ServerMessage::WorkspaceSnapshot {
                topology: topology.clone(),
                sessions: vec![SessionSnapshotDto {
                    session_id: SessionIdDto(1),
                    update_id: 1,
                    projection: initial_dto_clone,
                }],
                config: ConfigUpdateDto {
                    font: harbor_config::FontSettings {
                        size: 14.0,
                        ..harbor_config::FontSettings::default()
                    },
                    palette: Palette::default(),
                    cursor: harbor_config::CursorSettings::default(),
                    gpu: harbor_config::GpuSettings::default(),
                    appearance: AppearanceSettings::default(),
                    raw_keybindings: RawKeybindings::default(),
                    profiles: std::collections::BTreeMap::new(),
                    paste_image_path: true,
                    editor: None,
                    diagnostics: Vec::new(),
                },
            },
        )
        .expect("send snapshot");

        // Receive input, resize, tab/pane command, ack
        let m1: ClientMessage = read_message(&mut reader).expect("m1");
        assert!(matches!(
            m1,
            ClientMessage::AcknowledgeUpdate { update_id: 1, .. }
        ));
        let m2: ClientMessage = read_message(&mut reader).expect("m2");
        assert!(matches!(m2, ClientMessage::TerminalInput { .. }));
        let m3: ClientMessage = read_message(&mut reader).expect("m3");
        assert!(matches!(m3, ClientMessage::ResizePanes(_)));
        let m4: ClientMessage = read_message(&mut reader).expect("m4");
        assert!(matches!(m4, ClientMessage::TabAction(TabActionDto::New)));
        let m5: ClientMessage = read_message(&mut reader).expect("m5");
        assert!(matches!(
            m5,
            ClientMessage::PaneAction(PaneActionDto::SplitVertical)
        ));

        // Send incremental delta + host effect + topology change
        write_message(
            &mut writer,
            &ServerMessage::TerminalUpdate {
                session_id: SessionIdDto(1),
                update_id: 2,
                projection: delta_dto_clone,
            },
        )
        .expect("send delta");
        write_message(
            &mut writer,
            &ServerMessage::HostEffect(HostEffectDto::SetWindowTitle("Harbor Test".to_owned())),
        )
        .expect("send host effect");
        write_message(
            &mut writer,
            &ServerMessage::WorkspaceTopologyChanged(topology),
        )
        .expect("send topology");

        // 2. Second client requesting focus handoff while first is attached
        let mut focus_stream = listener.accept().expect("accept focus client");
        let fhello = server_read_hello(&mut focus_stream).expect("focus hello");
        assert_eq!(fhello.mode, ConnectMode::FocusOnly);
        server_send_hello(&mut focus_stream, HandshakeOutcome::FocusedExisting)
            .expect("reply focused");
        write_message(&mut writer, &ServerMessage::FocusWindow).expect("forward focus");

        // Expect detach or quit from primary client
        let m6: ClientMessage = read_message(&mut reader).expect("m6");
        assert_eq!(m6, ClientMessage::Detach);
        write_message(&mut writer, &ServerMessage::ServerQuitting).expect("quit");
    });

    let mut client = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("connect");
    let hello = client_handshake(&mut client, ConnectMode::Attach).expect("handshake");
    assert_eq!(hello.outcome, HandshakeOutcome::Accepted);

    let (mut creader, mut cwriter) = client.try_split().expect("split client");

    let ServerMessage::WorkspaceSnapshot { sessions, .. } =
        read_message(&mut creader).expect("read snapshot")
    else {
        panic!("expected WorkspaceSnapshot");
    };
    let (full_proj, _) = sessions[0]
        .projection
        .clone()
        .into_projection(None, now)
        .expect("reconstruct full");
    assert_eq!(full_proj.snapshot.cell_char(0, 0), 'b');

    write_message(
        &mut cwriter,
        &ClientMessage::AcknowledgeUpdate {
            session_id: SessionIdDto(1),
            update_id: 1,
        },
    )
    .expect("ack");
    write_message(
        &mut cwriter,
        &ClientMessage::TerminalInput {
            session_id: SessionIdDto(1),
            event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                TerminalKey::Enter,
                TerminalModifiers::default(),
            )),
        },
    )
    .expect("input");
    write_message(
        &mut cwriter,
        &ClientMessage::ResizePanes(vec![PaneResizeDto {
            session_id: SessionIdDto(1),
            rows: 24,
            cols: 80,
        }]),
    )
    .expect("resize");
    write_message(&mut cwriter, &ClientMessage::TabAction(TabActionDto::New)).expect("tab");
    write_message(
        &mut cwriter,
        &ClientMessage::PaneAction(PaneActionDto::SplitVertical),
    )
    .expect("pane");

    let ServerMessage::TerminalUpdate {
        update_id,
        projection,
        ..
    } = read_message(&mut creader).expect("read delta")
    else {
        panic!("expected TerminalUpdate");
    };
    assert_eq!(update_id, 2);
    let (delta_proj, _) = projection
        .into_projection(Some(&full_proj.snapshot), now)
        .expect("apply delta");
    assert_eq!(delta_proj.snapshot.cell_char(0, 4), '!');

    assert_eq!(
        read_message::<_, ServerMessage>(&mut creader).expect("host effect"),
        ServerMessage::HostEffect(HostEffectDto::SetWindowTitle("Harbor Test".to_owned()))
    );
    assert!(matches!(
        read_message::<_, ServerMessage>(&mut creader).expect("topology"),
        ServerMessage::WorkspaceTopologyChanged(_)
    ));

    // Secondary focus handoff client
    let mut focus_client =
        PipeStream::connect(&pipe, Duration::from_secs(2)).expect("focus connect");
    let fhello =
        client_handshake(&mut focus_client, ConnectMode::FocusOnly).expect("focus handshake");
    assert_eq!(fhello.outcome, HandshakeOutcome::FocusedExisting);

    assert_eq!(
        read_message::<_, ServerMessage>(&mut creader).expect("focus window"),
        ServerMessage::FocusWindow
    );

    write_message(&mut cwriter, &ClientMessage::Detach).expect("detach");
    assert_eq!(
        read_message::<_, ServerMessage>(&mut creader).expect("quitting"),
        ServerMessage::ServerQuitting
    );

    server.join().expect("server thread");
}

#[test]
fn closing_writer_unblocks_concurrent_reader_without_deadlock() {
    let pipe = unique_pipe_name("close-unblocks-reader");
    let listener = PipeListener::bind(&pipe).expect("bind");
    let iterations = 50;

    let server = std::thread::spawn(move || {
        let mut streams = Vec::with_capacity(iterations);
        for _ in 0..iterations {
            streams.push(listener.accept().expect("accept"));
        }
        streams
    });

    for _ in 0..iterations {
        let stream = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("connect");
        let (mut reader, writer) = stream.try_split().expect("split");
        let reader_thread =
            std::thread::spawn(move || read_message::<_, ServerMessage>(&mut reader));
        writer.close();
        let res = reader_thread.join().expect("reader thread must not panic");
        assert!(res.is_err(), "closed reader should fail cleanly");
    }

    let _kept_alive = server.join().expect("server thread");
}
