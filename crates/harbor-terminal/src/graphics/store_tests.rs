use std::time::Instant;

use harbor_config::HistoryLimits;

use super::*;
use crate::Terminal;
use crate::screen::Screen;

fn make_image(width: u32, height: u32, fill: u8) -> DecodedImage {
    DecodedImage {
        width,
        height,
        rgba: vec![fill; (width as usize) * (height as usize) * 4],
    }
}

fn feed_kitty_cmd(screen: &mut Screen, cmd: &str) {
    let mut parser = crate::ext::TerminalParser::default();
    let seq = format!("\x1b_G{cmd}\x1b\\");
    parser.put_bytes(screen, seq.as_bytes());
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[test]
fn image_store_enforces_64_mib_and_128_image_lru_budgets_with_cascade_cleanup() {
    // 1. 64 MiB byte budget: five 16 MiB images -> oldest evicted; touch() preserves MRU.
    let mut store = ImageStore::default();
    for id in 1..=4 {
        let res = store
            .insert(Some(id), None, make_image(2048, 2048, id as u8))
            .unwrap();
        assert!(res.evicted_ids.is_empty());
    }
    assert_eq!(store.len(), 4);
    assert_eq!(store.total_bytes(), MAX_SESSION_IMAGE_BYTES);

    // Touch image 1 so image 2 becomes least-recently-used.
    assert!(store.touch(1).is_some());
    let res5 = store
        .insert(Some(5), None, make_image(2048, 2048, 5))
        .unwrap();
    assert_eq!(res5.evicted_ids, vec![2]);
    assert!(store.get(1).is_some());
    assert!(store.get(2).is_none());
    assert!(store.get(5).is_some());
    assert_eq!(store.total_bytes(), MAX_SESSION_IMAGE_BYTES);

    // 2. 128-image count cap: insert 129 small images via Screen and verify cascade deletion.
    let mut screen = Screen::new(24, 80);
    for id in 1..=128 {
        screen.apply_graphics_action(GraphicsAction::Transmit {
            image: make_image(2, 2, id as u8),
            id: Some(id),
            image_number: None,
            quiet: QuietMode::SuppressOk,
            display: Some(PlacementSpec {
                cols: Some(2),
                rows: Some(2),
                cursor_movement: CursorMovement::Stay,
                ..PlacementSpec::default()
            }),
        });
    }
    assert_eq!(screen.image_store_stats().0, MAX_SESSION_IMAGES);
    assert_eq!(screen.active_placement_count(), 128);

    // Insert image 129 -> evicts image 1 and cascades its placement.
    screen.apply_graphics_action(GraphicsAction::Transmit {
        image: make_image(2, 2, 129),
        id: Some(129),
        image_number: None,
        quiet: QuietMode::SuppressOk,
        display: Some(PlacementSpec {
            cols: Some(2),
            rows: Some(2),
            cursor_movement: CursorMovement::Stay,
            ..PlacementSpec::default()
        }),
    });
    assert_eq!(screen.image_store_stats().0, MAX_SESSION_IMAGES);
    assert!(screen.image_data(1).is_none());
    assert!(screen.image_data(129).is_some());
    assert_eq!(screen.active_placement_count(), 128);
    assert!(
        screen
            .image_placement_descriptors()
            .iter()
            .all(|d| d.image_id != 1)
    );
}

#[test]
fn placement_model_caps_256_placements_and_place_missing_emits_enoent() {
    let mut screen = Screen::new(24, 80);
    screen.apply_graphics_action(GraphicsAction::Transmit {
        image: make_image(4, 4, 7),
        id: Some(10),
        image_number: None,
        quiet: QuietMode::SuppressOk,
        display: None,
    });

    for order in 1..=260 {
        screen.apply_graphics_action(GraphicsAction::Place {
            id: Some(10),
            image_number: None,
            placement: PlacementSpec {
                placement_id: Some(order),
                cols: Some(1),
                rows: Some(1),
                cursor_movement: CursorMovement::Stay,
                ..PlacementSpec::default()
            },
            quiet: QuietMode::SuppressOk,
        });
    }
    assert_eq!(screen.active_placement_count(), MAX_ACTIVE_PLACEMENTS);
    let descs = screen.image_placement_descriptors();
    assert_eq!(descs.len(), MAX_ACTIVE_PLACEMENTS);
    assert!(descs.iter().all(|d| d.placement_id > 4));

    // Missing image emits ENOENT unless q=2
    screen.apply_graphics_action(GraphicsAction::Place {
        id: Some(999),
        image_number: None,
        placement: PlacementSpec::default(),
        quiet: QuietMode::SuppressOk,
    });
    let reply = String::from_utf8(screen.drain_replies()).unwrap();
    assert!(reply.contains("i=999;ENOENT"));

    screen.apply_graphics_action(GraphicsAction::Place {
        id: Some(999),
        image_number: None,
        placement: PlacementSpec::default(),
        quiet: QuietMode::SuppressAll,
    });
    assert!(screen.drain_replies().is_empty());
}

#[test]
fn z_order_bands_deterministic_sorting_and_viewport_clipping() {
    let mut screen = Screen::new(10, 20);
    screen.apply_graphics_action(GraphicsAction::Transmit {
        image: make_image(16, 16, 255),
        id: Some(1),
        image_number: None,
        quiet: QuietMode::SuppressOk,
        display: None,
    });

    // Place at (row=8, col=18) with size 4x4 so it clips against 10x20 viewport
    screen.set_cursor_position(9, 19); // 1-based -> (row=8, col=18)
    for (pid, z) in [(1, 10), (2, -5), (3, 0), (4, -5)] {
        screen.apply_graphics_action(GraphicsAction::Place {
            id: Some(1),
            image_number: None,
            placement: PlacementSpec {
                placement_id: Some(pid),
                cols: Some(4),
                rows: Some(4),
                z_index: z,
                cursor_movement: CursorMovement::Stay,
                ..PlacementSpec::default()
            },
            quiet: QuietMode::SuppressOk,
        });
    }

    let descs = screen.image_placement_descriptors();
    let order: Vec<(u32, PlacementZBand, i32)> = descs
        .iter()
        .map(|d| (d.placement_id, d.z_band, d.z_index))
        .collect();
    assert_eq!(
        order,
        vec![
            (2, PlacementZBand::BelowText, -5),
            (4, PlacementZBand::BelowText, -5),
            (3, PlacementZBand::AboveText, 0),
            (1, PlacementZBand::AboveText, 10),
        ]
    );
    assert_eq!(
        (
            descs[0].row,
            descs[0].col,
            descs[0].cols,
            descs[0].rows,
            descs[0].clip_row_start,
            descs[0].clip_row_end,
            descs[0].clip_col_start,
            descs[0].clip_col_end,
        ),
        (8, 18, 4, 4, 8, 10, 18, 20)
    );
}

#[test]
fn primary_placements_track_content_anchor_across_scroll_reflow_and_eviction() {
    let limits = HistoryLimits {
        max_rows: 5,
        max_bytes: 64 * 1024,
    };
    let mut screen = Screen::with_palette_and_history(4, 10, Default::default(), limits);

    // Put text and place an image at row 0, col 2
    for ch in "hello".chars() {
        screen.write_char(ch);
    }
    screen.set_cursor_position(1, 3); // 1-based -> row 0, col 2
    screen.apply_graphics_action(GraphicsAction::Transmit {
        image: make_image(8, 16, 9),
        id: Some(1),
        image_number: None,
        quiet: QuietMode::SuppressOk,
        display: Some(PlacementSpec {
            cols: Some(6),
            rows: Some(2),
            cursor_movement: CursorMovement::Stay,
            ..PlacementSpec::default()
        }),
    });
    assert_eq!(screen.image_placement_descriptors()[0].row, 0);

    // Scroll content up by 2 rows into scrollback
    screen.set_cursor_position(4, 1);
    screen.newline();
    screen.newline();
    let scrolled = screen.image_placement_descriptors();
    assert!(scrolled.is_empty());
    assert_eq!(screen.active_placement_count(), 1);
    // Scroll viewport up 1 row to reveal it
    screen.scroll_up(1);
    let revealed = screen.image_placement_descriptors();
    assert_eq!(revealed.len(), 1);
    assert_eq!(revealed[0].row, -1);
    assert_eq!(revealed[0].clip_row_start, 0);
    assert_eq!(revealed[0].clip_row_end, 1);

    // Width reflow (narrow to 5 cols) keeps logical anchor unstretched and clips horizontal overflow
    screen.scroll_to_bottom();
    screen.scroll_up(2);
    screen.resize(4, 5);
    let reflowed = screen.image_placement_descriptors();
    assert_eq!(reflowed.len(), 1);
    assert_eq!(reflowed[0].cols, 6);
    assert_eq!(reflowed[0].rows, 2);
    assert_eq!(reflowed[0].clip_col_start, 2);
    assert_eq!(reflowed[0].clip_col_end, 5);

    // Push enough lines to evict the anchor line past max_rows=5 -> placement reclaimed!
    screen.scroll_to_bottom();
    for _ in 0..10 {
        screen.newline();
    }
    assert_eq!(screen.active_placement_count(), 0);
    assert!(screen.image_placement_descriptors().is_empty());
}

#[test]
fn alternate_screen_isolates_and_clears_on_exit_and_rectangular_resize() {
    let mut screen = Screen::new(6, 12);
    screen.apply_graphics_action(GraphicsAction::Transmit {
        image: make_image(8, 16, 1),
        id: Some(1),
        image_number: None,
        quiet: QuietMode::SuppressOk,
        display: Some(PlacementSpec {
            cols: Some(2),
            rows: Some(2),
            cursor_movement: CursorMovement::Stay,
            ..PlacementSpec::default()
        }),
    });
    assert_eq!(screen.active_placement_count(), 1);

    // Enter alt screen: primary stays saved, alt starts empty
    screen.enter_alt(true);
    assert_eq!(screen.saved_primary_placement_count(), 1);
    assert_eq!(screen.active_placement_count(), 0);

    // Place two alt-screen placements: one at (0,0), one at (4,10)
    screen.apply_graphics_action(GraphicsAction::Place {
        id: Some(1),
        image_number: None,
        placement: PlacementSpec {
            placement_id: Some(10),
            cols: Some(2),
            rows: Some(2),
            cursor_movement: CursorMovement::Stay,
            ..PlacementSpec::default()
        },
        quiet: QuietMode::SuppressOk,
    });
    screen.set_cursor_position(5, 11); // (row=4, col=10)
    screen.apply_graphics_action(GraphicsAction::Place {
        id: Some(1),
        image_number: None,
        placement: PlacementSpec {
            placement_id: Some(11),
            cols: Some(2),
            rows: Some(2),
            cursor_movement: CursorMovement::Stay,
            ..PlacementSpec::default()
        },
        quiet: QuietMode::SuppressOk,
    });
    assert_eq!(screen.active_placement_count(), 2);

    // Rectangular shrink drops (4,10) while keeping (0,0)
    screen.resize(4, 8);
    assert_eq!(screen.active_placement_count(), 1);
    assert_eq!(screen.image_placement_descriptors()[0].placement_id, 10);

    // Exit alt screen: alt placements clear immediately; primary placement restored intact
    screen.exit_alt();
    assert_eq!(screen.active_placement_count(), 1);
    assert_eq!(screen.image_placement_descriptors()[0].image_id, 1);

    // Re-enter alt screen without clear: parked alt has 0 placements
    screen.enter_alt(false);
    assert_eq!(screen.active_placement_count(), 0);
}

#[test]
fn delete_erase_ris_and_retire_session_reclaim_all_graphics_resources() {
    let mut screen = Screen::new(6, 12);
    for id in [1, 2, 3] {
        screen.apply_graphics_action(GraphicsAction::Transmit {
            image: make_image(8, 16, id as u8),
            id: Some(id),
            image_number: None,
            quiet: QuietMode::SuppressOk,
            display: Some(PlacementSpec {
                cols: Some(2),
                rows: Some(1),
                cursor_movement: CursorMovement::Move,
                ..PlacementSpec::default()
            }),
        });
    }
    assert_eq!(screen.image_store_stats().0, 3);
    assert_eq!(screen.active_placement_count(), 3);

    // Lowercase d=i removes placement 1, keeps image 1
    feed_kitty_cmd(&mut screen, "a=d,d=i,i=1");
    assert_eq!(screen.active_placement_count(), 2);
    assert!(screen.image_data(1).is_some());

    // Uppercase d=I frees unreferenced image 1
    feed_kitty_cmd(&mut screen, "a=d,d=I,i=1");
    assert!(screen.image_data(1).is_none());
    assert_eq!(screen.image_store_stats().0, 2);

    // ED 2 clears visible placements
    screen.erase_display(2);
    assert_eq!(screen.active_placement_count(), 0);
    assert_eq!(screen.image_store_stats().0, 2);

    // RIS (`ESC c`) clears remaining images and placements
    let mut parser = crate::ext::TerminalParser::default();
    parser.put_bytes(&mut screen, b"\x1bc");
    assert_eq!(screen.image_store_stats(), (0, 0));
    assert_eq!(screen.active_placement_count(), 0);

    // TerminalProjection & retire_session lifecycle
    let mut terminal = Terminal::new_headless(6, 20);
    let initial = terminal.read_update(Instant::now());
    assert!(initial.image_placements.is_empty());
    assert_eq!(initial.image_inventory_revision, 0);
    assert!(terminal.acknowledge_update(&initial));

    let payload = encode_base64(&[1, 2, 3, 4]);
    let cmd = format!("\x1b_Ga=T,i=5,f=32,s=1,v=1,c=2,r=2;{payload}\x1b\\");
    terminal.put_bytes(cmd.as_bytes());
    let updated = terminal.read_update(Instant::now());
    assert_eq!(updated.image_placements.len(), 1);
    assert_eq!(updated.image_placements[0].image_id, 5);
    assert!(updated.image_inventory_revision > initial.image_inventory_revision);
    assert!(!terminal.acknowledge_update(&initial));
    assert!(terminal.acknowledge_update(&updated));

    terminal.retire_session();
    assert!(terminal.image_revisions().is_empty());
    assert!(
        terminal
            .read_update(Instant::now())
            .image_placements
            .is_empty()
    );
}
