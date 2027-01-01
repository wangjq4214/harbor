use super::*;

fn copy_fixture(rows: usize, cols: usize) -> NormalBuf {
    let mut buf = NormalBuf::with_max_scrollback(rows, cols, 0);
    let mut prev_cell = Cell::default();
    for row in 0..rows {
        let idx = buf.live_row_idx(row);
        let (page_idx, row_in_page) = NormalBuf::page_coords(idx);
        for col in 0..cols {
            let index = row * cols + col;
            let mut cell = match index % 5 {
                0 => {
                    let mut cell = Cell {
                        ch: '界',
                        width: 2,
                        protected: true,
                        ..Cell::default()
                    };
                    cell.set_suffix(format!("\u{301}{index}\u{200d}\u{1f680}"));
                    cell
                }
                1 => Cell::wide_continuation_of(&prev_cell),
                2 => {
                    let mut cell = Cell {
                        ch: '\u{301}',
                        isolated_mark: true,
                        ..Cell::default()
                    };
                    cell.set_suffix(format!("\u{fe0f}{index}"));
                    cell
                }
                3 => {
                    let mut cell = Cell::default();
                    cell.apply_sgr(41);
                    cell.apply_sgr(4);
                    cell.set_hyperlink(Some(crate::model::HyperlinkId::from_nonzero(
                        std::num::NonZeroU32::new(index as u32 + 1).unwrap(),
                    )));
                    cell
                }
                _ => Cell::default(),
            };
            if index.is_multiple_of(3) {
                cell.discard_text_extension('\u{200d}');
            }
            prev_cell = cell.clone();
            let state = if index % 5 == 4 {
                CellState::erase(&cell)
            } else {
                CellState::explicit(&cell)
            };
            let cell_offset = row_in_page * cols + col;
            buf.pages[page_idx].cell_state[cell_offset] = state;
            buf.pages[page_idx].cells[cell_offset] = cell;
        }
        let meta = &mut buf.pages[page_idx].meta.row_metadata[row_in_page];
        meta.logical_start = row * 10;
        meta.logical_atom_start = row * 7;
        meta.soft_wrapped = row % 2 != 0;
        meta.head_truncated = row % 3 == 0;
        buf.recompute_row_extent_at(idx);
    }
    buf.clear_dirty();
    buf
}

fn live_row_snapshot(
    buf: &NormalBuf,
    display_row: usize,
) -> (Vec<Cell>, Vec<CellState>, RowMetadata, u64) {
    let idx = buf.live_row_idx(display_row);
    let (page_idx, row_in_page) = NormalBuf::page_coords(idx);
    let page = &buf.pages[page_idx];
    let start = row_in_page * buf.cols;
    (
        page.cells[start..start + buf.cols].to_vec(),
        page.cell_state[start..start + buf.cols].to_vec(),
        page.meta.row_metadata[row_in_page],
        page.meta.row_versions[row_in_page],
    )
}

#[test]
fn copy_row_cols_matches_snapshot_in_both_directions_and_preserves_state() {
    let base = copy_fixture(2, 6);
    let old_snapshot = base.snapshot_cells();
    let cols = base.cols();
    for target_row in 0..base.rows() {
        for start in 0..=cols {
            for end in start..=cols {
                let count = end - start;
                for dst in 0..=cols - count {
                    let mut actual = base.clone();
                    let (mut expected_cells, mut expected_state, mut expected_meta, _) =
                        live_row_snapshot(&base, target_row);
                    let src_cells = expected_cells[start..end].to_vec();
                    let src_state = expected_state[start..end].to_vec();
                    expected_cells[dst..dst + count].clone_from_slice(&src_cells);
                    expected_state[dst..dst + count].copy_from_slice(&src_state);
                    if count > 0 {
                        expected_meta.meaningful_extent = expected_state
                            .iter()
                            .rposition(|state| state.is_meaningful())
                            .map_or(0, |col| col + 1);
                    }

                    actual.copy_row_cols(target_row, start..end, dst);

                    let snapshot = actual.snapshot_cells();
                    let mut revision = base.content_revision;
                    for row in 0..base.rows() {
                        let touched = count > 0 && row == target_row;
                        let (actual_cells, actual_state, actual_meta, actual_ver) =
                            live_row_snapshot(&actual, row);
                        let (base_cells, base_state, base_meta, base_ver) =
                            live_row_snapshot(&base, row);
                        if touched {
                            revision += 1;
                            assert_eq!(actual_cells, expected_cells);
                            assert_eq!(actual_state, expected_state);
                            assert_eq!(actual_meta, expected_meta);
                            assert_eq!(actual_ver, revision);
                        } else {
                            assert_eq!(actual_cells, base_cells);
                            assert_eq!(actual_state, base_state);
                            assert_eq!(actual_meta, base_meta);
                            assert_eq!(actual_ver, base_ver);
                        }
                        for col in 0..cols {
                            assert_eq!(snapshot[row * cols + col], actual_cells[col]);
                            assert_eq!(old_snapshot[row * cols + col], base_cells[col]);
                        }
                    }
                    assert_eq!(actual.content_revision, revision);
                    assert_eq!(actual.dirty_ranges(), base.dirty_ranges());
                }
            }
        }
    }
}

#[test]
fn copy_live_rows_matches_snapshot_for_all_small_overlaps() {
    for rows in 1..=8 {
        let base = copy_fixture(rows, 3);
        let old_snapshot = base.snapshot_cells();
        for src in 0..rows {
            for count in 0..=(rows - src) {
                for dst in 0..=(rows - count) {
                    let mut actual = base.clone();
                    let mut expected: Vec<_> =
                        (0..rows).map(|r| live_row_snapshot(&base, r)).collect();
                    let src_rows: Vec<_> = (0..count)
                        .map(|offset| live_row_snapshot(&base, src + offset))
                        .collect();
                    for (offset, (cells, states, meta, _)) in src_rows.into_iter().enumerate() {
                        expected[dst + offset].0 = cells;
                        expected[dst + offset].1 = states;
                        expected[dst + offset].2 = meta;
                        if src != dst {
                            expected[dst + offset].3 = base.content_revision + offset as u64 + 1;
                        }
                    }

                    actual.copy_live_rows(src, count, dst);

                    for (r, expected_row) in expected.iter().enumerate().take(rows) {
                        let got = live_row_snapshot(&actual, r);
                        assert_eq!(&got, expected_row);
                    }
                    let expected_rev = if count > 0 && src != dst {
                        base.content_revision + count as u64
                    } else {
                        base.content_revision
                    };
                    assert_eq!(actual.content_revision, expected_rev);
                    assert_eq!(actual.content_generation, base.content_generation);
                    assert_eq!(actual.dirty_ranges(), base.dirty_ranges());
                    assert_eq!(actual.history_content_bytes(), base.history_content_bytes());
                    assert_eq!(actual.history_start(), base.history_start());
                    let snapshot = actual.snapshot_cells();
                    for r in 0..rows {
                        let (base_cells, _, _, _) = live_row_snapshot(&base, r);
                        for col in 0..3 {
                            assert_eq!(snapshot[r * 3 + col], expected[r].0[col]);
                            assert_eq!(old_snapshot[r * 3 + col], base_cells[col]);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn new_creates_blank_grid() {
    let buf = NormalBuf::new(3, 4);
    assert_eq!(buf.rows(), 3);
    assert_eq!(buf.cols(), 4);
    for row in 0..3 {
        for col in 0..4 {
            assert_eq!(buf.cell(row, col).ch, ' ');
        }
    }
}

#[test]
fn write_and_read_cells() {
    let mut buf = NormalBuf::new(2, 3);
    buf.cell_mut(0, 0).ch = 'a';
    buf.cell_mut(0, 1).ch = 'b';
    buf.cell_mut(0, 2).ch = 'c';
    assert_eq!(buf.cell(0, 0).ch, 'a');
    assert_eq!(buf.cell(0, 1).ch, 'b');
    assert_eq!(buf.cell(0, 2).ch, 'c');
}

#[test]
fn cell_mut_writes_through_ring() {
    let mut buf = NormalBuf::new(2, 3);
    buf.cell_mut(0, 0).ch = 'x';
    assert_eq!(buf.cell(0, 0).ch, 'x');
}

#[test]
fn cells_iter_yields_row_major() {
    let mut buf = NormalBuf::new(2, 3);
    for i in 0..6 {
        let ch = (b'a' + i as u8) as char;
        buf.cell_mut(i / 3, i % 3).ch = ch;
    }
    let collected: Vec<(usize, usize, char)> = buf.cells().collect();
    assert_eq!(collected.len(), 6);
    assert_eq!(collected[0], (0, 0, 'a'));
    assert_eq!(collected[1], (0, 1, 'b'));
    assert_eq!(collected[2], (0, 2, 'c'));
    assert_eq!(collected[3], (1, 0, 'd'));
    assert_eq!(collected[4], (1, 1, 'e'));
    assert_eq!(collected[5], (1, 2, 'f'));
}

#[test]
fn scroll_up_full_screen_advances_ring() {
    let mut buf = NormalBuf::new(2, 3);
    let old_start = buf.live_row_idx(0);
    buf.scroll_up_full_screen(1, Cell::default());
    assert_eq!(
        buf.live_row_idx(0),
        old_start + 1,
        "live start should advance by 1"
    );
    assert!(buf.scroll_count >= 1, "scrollback should increase");
    assert_eq!(buf.dirty_rows().len(), 2, "all rows should be dirty");
}

#[test]
fn viewport_scroll_marks_all_dirty() {
    let mut buf = NormalBuf::new(3, 4);
    buf.clear_dirty();
    buf.scroll_count = 5;
    buf.scroll_up(2);
    assert_eq!(buf.view_offset, 2);
    assert_eq!(buf.dirty_rows().len(), 3);
}

#[test]
fn dirty_rows_returns_all_when_scrolled_back() {
    let mut buf = NormalBuf::new(3, 4);
    buf.clear_dirty();
    buf.scroll_count = 5;
    buf.scroll_up(1);
    let dirty = buf.dirty_rows();
    assert_eq!(dirty.len(), 3, "all rows dirty when scrolled back");
}

#[test]
fn resize_preserves_scrollback_generations() {
    let mut buf = NormalBuf::new(2, 3);
    for ch in ['A', 'B', 'C'] {
        buf.write_meaningful_cell(
            0,
            0,
            Cell {
                ch,
                ..Cell::default()
            },
        );
        buf.scroll_up_full_screen(1, Cell::default());
    }
    buf.write_meaningful_cell(
        0,
        0,
        Cell {
            ch: 'D',
            ..Cell::default()
        },
    );
    buf.scroll_up(2);
    let displayed = buf.row_text(0);
    let history_start = buf.history_start();

    buf.resize(3, 5);

    assert_eq!(buf.rows(), 3);
    assert_eq!(buf.cols(), 5);
    assert_eq!(buf.scroll_count, 3);
    assert_eq!(buf.view_offset, 2);
    assert_eq!(buf.history_start, history_start);
    assert_eq!(buf.row_text(0), format!("{displayed}  "));
    assert_eq!(
        buf.cell_at_generation(history_start, 0)
            .expect("oldest retained generation")
            .ch,
        'A'
    );
    assert_eq!(
        buf.cell_at_generation(history_start + 2, 0)
            .expect("latest retained history generation")
            .ch,
        'C'
    );
    assert_eq!(buf.dirty_rows().len(), 3);
}

#[test]
fn cells_iter_exact_size() {
    let buf = NormalBuf::new(2, 3);
    let iter = buf.cells();
    assert_eq!(iter.len(), 6);
    assert_eq!(iter.size_hint(), (6, Some(6)));
}

// ── generation stability ───────────────────────────────────────

#[test]
fn history_storage_tracks_retained_rows_not_the_configured_limit() {
    let mut buf = NormalBuf::with_max_scrollback(4, 80, 4000);
    assert!(buf.allocated_cell_capacity() < 400 * 80);
    assert_eq!(buf.history_start(), 0);
    assert_eq!(buf.scroll_count(), 0);
    assert_eq!(buf.live_top_generation(), 0);
    assert_eq!(
        buf.live_row_metadata(0).logical_line_id,
        LogicalLineId(4000)
    );
    for n in 0..120 {
        buf.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: char::from(b'A' + n % 26),
                ..Cell::default()
            },
        );
        buf.scroll_up_full_screen(1, Cell::default());
        assert_eq!(buf.live_top_generation(), u64::from(n) + 1);
    }
    assert_eq!(buf.scroll_count(), 120);
    for n in 0..120 {
        assert_eq!(
            buf.cell_at_generation(n, 0).unwrap().ch,
            char::from(b'A' + (n % 26) as u8)
        );
    }
    buf.resize(6, 100);
    assert!(buf.allocated_cell_capacity() < 400 * 100);
    let prepared = buf.prepare_history_limits(buf.history_limits()).unwrap();
    assert!(prepared.allocated_cell_capacity() < 400 * 100);
    assert_eq!(prepared.scroll_count(), 120);
}

#[test]
fn growing_a_rotated_ring_preserves_reviewed_rows_and_snapshots() {
    let mut buf = NormalBuf::with_max_scrollback(3, 8, 300);
    buf.scroll_up_full_screen(2, Cell::default());
    buf.clear_scrollback();
    for n in 0..180 {
        buf.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: char::from(b'a' + n % 26),
                ..Cell::default()
            },
        );
        buf.scroll_up_full_screen(1, Cell::default());
        buf.scroll_up(1);
        assert_eq!(buf.snapshot_cells()[0].ch, 'a');
    }
    assert_eq!(buf.view_offset(), 180);
    assert_eq!(buf.history_start(), 2);
}

#[test]
fn batched_and_single_row_scrolls_produce_equal_buffers() {
    let mut batch = NormalBuf::with_max_scrollback(80, 3, 4000);
    let mut single = batch.clone();
    batch.scroll_up_full_screen(80, Cell::default());
    for _ in 0..80 {
        single.scroll_up_full_screen(1, Cell::default());
    }
    assert!(batch == single);
    single.cell_mut(0, 0).ch = 'x';
    assert!(batch != single);
}

#[test]
fn clear_scrollback_shrinks_storage_while_preserving_live_rows_and_ids() {
    let mut buf = NormalBuf::with_max_scrollback(4, 80, 4000);
    let initial_capacity = buf.allocated_cell_capacity();
    for _ in 0..(PAGE_ROWS + 60) {
        buf.scroll_up_full_screen(1, Cell::default());
    }
    assert!(buf.allocated_cell_capacity() > initial_capacity);

    for row in 0..4 {
        buf.write_meaningful_cell(
            row,
            0,
            Cell {
                ch: char::from(b'0' + row as u8),
                ..Cell::default()
            },
        );
    }
    let live_ids: Vec<_> = (0..4)
        .map(|row| buf.live_row_metadata(row).logical_line_id)
        .collect();
    let expected_history_start = buf.history_start() + buf.scroll_count() as u64;
    let expected_live_top = buf.live_top_generation();

    buf.clear_scrollback();

    assert_eq!(buf.scroll_count(), 0);
    assert_eq!(buf.history_start(), expected_history_start);
    assert_eq!(buf.live_top_generation(), expected_live_top);
    assert!(buf.allocated_cell_capacity() <= initial_capacity);
    for (row, &expected_id) in live_ids.iter().enumerate().take(4) {
        assert_eq!(buf.cell(row, 0).ch, char::from(b'0' + row as u8));
        assert_eq!(buf.live_row_metadata(row).logical_line_id, expected_id);
    }

    buf.scroll_up_full_screen(2, Cell::default());
    assert_eq!(buf.scroll_count(), 2);
    assert_eq!(
        buf.cell_at_generation(expected_history_start, 0)
            .unwrap()
            .ch,
        '0'
    );
}

#[test]
fn reset_all_retained_shrinks_storage_and_keeps_logical_id_sequence() {
    let mut buf = NormalBuf::with_max_scrollback(4, 80, 4000);
    let initial_capacity = buf.allocated_cell_capacity();
    for _ in 0..(PAGE_ROWS + 60) {
        buf.scroll_up_full_screen(1, Cell::default());
    }
    assert!(buf.allocated_cell_capacity() > initial_capacity);
    let base_id = buf.live_row_metadata(3).logical_line_id.0 + 1;

    buf.reset_all_retained();

    assert!(buf.allocated_cell_capacity() <= initial_capacity);
    assert_eq!(buf.scroll_count(), 0);
    assert_eq!(buf.history_start(), 0);
    assert_eq!(buf.live_top_generation(), 0);
    assert_eq!(
        buf.live_row_metadata(0).logical_line_id,
        LogicalLineId(base_id + 4000)
    );
}

#[test]
fn history_starts_at_zero() {
    let buf = NormalBuf::new(5, 10);
    assert_eq!(buf.history_start(), 0);
}

#[test]
fn scroll_up_full_screen_eviction_increments_history_start() {
    let mut buf = NormalBuf::new(5, 3);
    let max = buf.max_scrollback();
    for _ in 0..max + 10 {
        buf.scroll_up_full_screen(1, Cell::default());
    }
    assert_eq!(buf.history_start(), 10);
    assert_eq!(buf.scroll_count(), max);
}

#[test]
fn resize_after_ring_wrap_preserves_generation_coordinates() {
    let mut buf = NormalBuf::new(2, 2);
    let max = buf.max_scrollback();
    for index in 0..max + 7 {
        buf.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: (b'a' + (index % 26) as u8) as char,
                ..Cell::default()
            },
        );
        buf.scroll_up_full_screen(1, Cell::default());
    }
    buf.scroll_up(1);
    let displayed = buf.row_text(0);
    let history_start = buf.history_start();

    buf.resize(2, 4);

    assert_eq!(buf.history_start(), history_start);
    assert_eq!(buf.scroll_count(), max);
    assert_eq!(buf.view_offset(), 1);
    assert_eq!(buf.row_text(0), format!("{displayed}  "));
    assert_eq!(
        buf.cell_at_generation(history_start, 0)
            .expect("oldest retained generation")
            .ch,
        (b'a' + 7) as char
    );
    assert!(buf.cell_at_generation(history_start - 1, 0).is_none());
}

#[test]
fn cell_at_generation_returns_none_for_evicted() {
    let mut buf = NormalBuf::new(5, 3);
    let max = buf.max_scrollback();
    for _ in 0..max + 1 {
        buf.scroll_up_full_screen(1, Cell::default());
    }
    assert!(
        buf.cell_at_generation(0, 0).is_none(),
        "evicted gen should be None"
    );
    assert!(
        buf.cell_at_generation(buf.history_start(), 0).is_some(),
        "oldest valid gen should be Some"
    );
}

#[test]
fn cell_at_generation_returns_correct_content() {
    let mut buf = NormalBuf::new(5, 3);
    buf.write_meaningful_cell(
        0,
        0,
        Cell {
            ch: 'X',
            ..Cell::default()
        },
    );
    let cell = buf
        .cell_at_generation(0, 0)
        .expect("valid gen should return cell");
    assert_eq!(cell.ch, 'X');
}

#[test]
fn cell_at_generation_out_of_range_returns_none() {
    let buf = NormalBuf::new(5, 3);
    let max_gen = buf.scroll_count() + buf.rows();
    assert!(
        buf.cell_at_generation(max_gen as u64, 0).is_none(),
        "gen past end should be None"
    );
}

// ── per-row soft-wrap flags ───────────────────────────────────

#[test]
fn should_roundtrip_wrapped_flag_through_set_and_get() {
    // Arrange
    let mut buf = NormalBuf::new(3, 4);
    // Act
    buf.set_wrapped(1, true);
    // Assert
    assert!(!buf.is_wrapped(0), "unset rows default to unwrapped");
    assert!(buf.is_wrapped(1), "set_wrapped must persist the flag");
    assert!(!buf.is_wrapped(2), "unset rows default to unwrapped");
    buf.set_wrapped(1, false);
    assert!(!buf.is_wrapped(1), "set_wrapped(false) must clear the flag");
}

#[test]
fn should_clear_wrapped_flag_when_fill_row_with() {
    // Arrange
    let mut buf = NormalBuf::new(2, 3);
    buf.set_wrapped(0, true);
    buf.set_wrapped(1, true);
    // Act
    buf.fill_row_with(0, Cell::default());
    // Assert
    assert!(!buf.is_wrapped(0), "filled row must clear its wrap flag");
    assert!(buf.is_wrapped(1), "untouched row must keep its wrap flag");
}

#[test]
fn should_fill_every_visible_row_with_supplied_cell_and_clear_wrap_flags() {
    // Arrange
    let mut buf = NormalBuf::new(3, 2);
    for row in 0..buf.rows() {
        buf.set_wrapped(row, true);
    }
    let cell = Cell {
        ch: 'E',
        ..Cell::default()
    };

    // Act
    buf.fill_all_with(cell.clone());

    // Assert
    for row in 0..buf.rows() {
        for col in 0..buf.cols() {
            assert_eq!(buf.cell(row, col), &cell);
        }
        assert!(!buf.is_wrapped(row));
    }
}

#[test]
fn should_keep_default_blank_behavior_for_fill_all() {
    // Arrange
    let mut buf = NormalBuf::new(1, 2);
    buf.cell_mut(0, 0).ch = 'X';

    // Act
    buf.fill_all_with(Cell::default());

    // Assert
    assert_eq!(buf.row_text(0), "  ");
}

#[test]
fn should_preserve_wrapped_flags_on_surviving_rows_and_blank_new_rows_when_resize() {
    // Arrange
    let mut buf = NormalBuf::new(2, 3);
    buf.set_wrapped(0, true);
    buf.set_wrapped(1, true);
    // Act
    buf.resize(4, 5);
    // Assert
    assert!(buf.is_wrapped(0), "surviving row 0 keeps its flag");
    assert!(buf.is_wrapped(1), "surviving row 1 keeps its flag");
    assert!(!buf.is_wrapped(2), "newly exposed row 2 is unwrapped");
    assert!(!buf.is_wrapped(3), "newly exposed row 3 is unwrapped");
}

#[test]
fn should_clear_wrapped_flags_on_blanked_rows_when_scroll_up_full_screen() {
    // Arrange
    let mut buf = NormalBuf::new(2, 3);
    buf.set_wrapped(0, true);
    buf.set_wrapped(1, true);
    // Act
    buf.scroll_up_full_screen(1, Cell::default());
    // Assert: ring advanced — old row 1 is now display row 0 (flag kept),
    // the newly blanked bottom row is unwrapped.
    assert!(buf.is_wrapped(0), "scrolled-up row keeps its flag");
    assert!(!buf.is_wrapped(1), "blanked bottom row is unwrapped");
}

#[test]
fn copy_live_rows_snapshots_source_across_page_boundary() {
    let mut buf = NormalBuf::with_max_scrollback(6, 3, PAGE_ROWS + 100);
    for _ in 0..(PAGE_ROWS - 2) {
        buf.scroll_up_full_screen(1, Cell::default());
    }
    assert_eq!(
        buf.page_count(),
        2,
        "live rows must straddle page 0 and page 1"
    );
    for row in 0..6 {
        let mut cell = Cell {
            ch: char::from(b'a' + row as u8),
            ..Cell::default()
        };
        cell.set_suffix(format!("\u{301}{row}"));
        buf.write_meaningful_cell(row, row % 3, cell);
        let idx = buf.live_row_idx(row);
        buf.row_metadata_mut(idx).logical_start = 10 + row;
        buf.row_metadata_mut(idx).soft_wrapped = row % 2 != 0;
    }

    // Upward overlapping move across page boundary (page 1 -> page 0).
    let mut upward = buf.clone();
    let expected_up: Vec<_> = (1..5).map(|r| live_row_snapshot(&upward, r)).collect();
    let base_rev = upward.content_revision;
    upward.copy_live_rows(1, 4, 0);
    for (offset, (cells, states, meta, _)) in expected_up.into_iter().enumerate() {
        let got = live_row_snapshot(&upward, offset);
        assert_eq!(got.0, cells);
        assert_eq!(got.1, states);
        assert_eq!(got.2, meta);
        assert_eq!(got.3, base_rev + offset as u64 + 1);
    }

    // Downward overlapping move across page boundary (page 0 -> page 1).
    let mut downward = buf;
    let expected_down: Vec<_> = (0..4).map(|r| live_row_snapshot(&downward, r)).collect();
    let base_rev = downward.content_revision;
    downward.copy_live_rows(0, 4, 2);
    for (offset, (cells, states, meta, _)) in expected_down.into_iter().enumerate() {
        let got = live_row_snapshot(&downward, 2 + offset);
        assert_eq!(got.0, cells);
        assert_eq!(got.1, states);
        assert_eq!(got.2, meta);
        assert_eq!(got.3, base_rev + offset as u64 + 1);
    }
}

#[test]
fn retained_metadata_initializes_with_distinct_independent_rows() {
    let buf = NormalBuf::new(3, 4);
    let metadata: Vec<_> = (0..buf.rows()).map(|row| buf.row_metadata(row)).collect();

    assert_ne!(metadata[0].logical_line_id, metadata[1].logical_line_id);
    assert_ne!(metadata[1].logical_line_id, metadata[2].logical_line_id);
    for row in 0..buf.rows() {
        let metadata = buf.row_metadata(row);
        assert_eq!(metadata.logical_start, 0);
        assert_eq!(metadata.meaningful_extent, 0);
        assert!(!metadata.soft_wrapped);
        assert!(!metadata.head_truncated);
        for col in 0..buf.cols() {
            assert!(!buf.cell_is_meaningful(row, col));
        }
    }
}

#[test]
fn attribute_mutation_preserves_explicit_provenance_and_recomputes_style_visibility() {
    let mut buf = NormalBuf::new(1, 4);

    buf.write_meaningful_cell(0, 0, Cell::default());
    buf.mutate_cell_semantics(0, 0, |cell| cell.apply_sgr(41));
    assert!(buf.cell_is_meaningful(0, 0));
    buf.mutate_cell_semantics(0, 0, |cell| cell.apply_sgr(49));
    assert!(
        buf.cell_is_meaningful(0, 0),
        "a printed default blank remains explicit after background removal"
    );

    buf.mutate_cell_semantics(0, 1, |cell| cell.apply_sgr(41));
    assert!(buf.cell_is_meaningful(0, 1));
    buf.mutate_cell_semantics(0, 1, |cell| cell.apply_sgr(49));
    assert!(
        !buf.cell_is_meaningful(0, 1),
        "an unused blank is meaningful only while its background is visible"
    );

    buf.mutate_cell_semantics(0, 2, |cell| cell.apply_sgr(7));
    assert!(buf.cell_is_meaningful(0, 2));
    buf.mutate_cell_semantics(0, 2, |cell| cell.apply_sgr(27));
    assert!(
        !buf.cell_is_meaningful(0, 2),
        "an unused blank is meaningful only while inverse is active"
    );

    let hyperlink = crate::model::HyperlinkId::from_nonzero(
        std::num::NonZeroU32::new(1).expect("non-zero hyperlink ID"),
    );
    let mut linked = Cell::default();
    linked.set_hyperlink(Some(hyperlink));
    buf.write_meaningful_cell(0, 3, linked);
    buf.mutate_cell_semantics(0, 3, |cell| cell.apply_sgr(49));
    assert!(
        buf.cell_is_meaningful(0, 3),
        "a hyperlinked printed blank retains explicit provenance"
    );
    assert_eq!(buf.row_metadata(0).meaningful_extent, 4);
}

#[test]
fn fresh_row_identity_repairs_a_three_row_soft_wrapped_chain() {
    let mut buf = NormalBuf::new(3, 4);
    for (row, col) in [(0, 3), (1, 1), (2, 2)] {
        buf.write_meaningful_cell(
            row,
            col,
            Cell {
                ch: 'x',
                ..Cell::default()
            },
        );
    }
    let first = buf.live_row_metadata(0);
    let first_atoms = buf.live_row_logical_atom_count(0);
    buf.continue_logical_line(1, first, first_atoms);
    let second = buf.live_row_metadata(1);
    let second_atoms = buf.live_row_logical_atom_count(1);
    buf.continue_logical_line(2, second, second_atoms);

    buf.begin_hard_line(0);

    let head = buf.live_row_metadata(0);
    let middle = buf.live_row_metadata(1);
    let tail = buf.live_row_metadata(2);
    assert!(!head.soft_wrapped);
    assert_eq!(middle.logical_line_id, head.logical_line_id);
    assert_eq!(middle.logical_start, head.meaningful_extent);
    assert_eq!(tail.logical_line_id, head.logical_line_id);
    assert_eq!(
        tail.logical_start,
        middle.logical_start + middle.meaningful_extent
    );

    buf.fill_row_with(0, Cell::default());

    let blank = buf.live_row_metadata(0);
    let middle = buf.live_row_metadata(1);
    let tail = buf.live_row_metadata(2);
    assert!(!blank.soft_wrapped, "fresh blank row is a hard boundary");
    assert!(middle.soft_wrapped);
    assert_eq!(middle.logical_line_id, blank.logical_line_id);
    assert_eq!(middle.logical_start, blank.meaningful_extent);
    assert_eq!(tail.logical_line_id, blank.logical_line_id);
    assert_eq!(
        tail.logical_start,
        middle.logical_start + middle.meaningful_extent
    );
    assert!(tail.soft_wrapped);
}

#[test]
fn sever_soft_wrap_changes_only_a_continuation_identity() {
    let mut buf = NormalBuf::new(3, 4);
    let hard_id = buf.live_row_metadata(0).logical_line_id;

    buf.sever_soft_wrap(0);
    assert_eq!(
        buf.live_row_metadata(0).logical_line_id,
        hard_id,
        "an existing hard line must keep its anchor identity"
    );

    let source = buf.live_row_metadata(0);
    let source_atoms = buf.live_row_logical_atom_count(0);
    buf.continue_logical_line(1, source, source_atoms);
    let old_continuation_id = buf.live_row_metadata(1).logical_line_id;
    buf.sever_soft_wrap(1);

    let severed = buf.live_row_metadata(1);
    assert!(!severed.soft_wrapped);
    assert_ne!(severed.logical_line_id, old_continuation_id);
}

#[test]
fn resize_clears_a_wide_glyph_when_its_continuation_is_clipped() {
    let mut buf = NormalBuf::new(1, 3);
    let base = Cell {
        ch: '界',
        ..Cell::default()
    };
    let continuation = Cell {
        wide_continuation: true,
        ..Cell::default()
    };
    buf.write_meaningful_cell(0, 1, base);
    buf.write_meaningful_cell(0, 2, continuation);

    buf.resize(1, 2);

    assert_eq!(buf.cell(0, 1), &Cell::default());
    assert!(!buf.cell_is_meaningful(0, 1));
    assert_eq!(buf.live_row_metadata(0).meaningful_extent, 0);
}

#[test]
fn reset_allocates_fresh_ids_and_resize_preserves_surviving_metadata() {
    let mut buf = NormalBuf::new(2, 4);
    buf.write_meaningful_cell(
        0,
        3,
        Cell {
            ch: 'x',
            ..Cell::default()
        },
    );
    let before_resize = buf.row_metadata(0);

    buf.resize(3, 2);
    let after_resize = buf.row_metadata(0);
    assert_eq!(after_resize.logical_line_id, before_resize.logical_line_id);
    assert_eq!(
        after_resize.meaningful_extent, 0,
        "clipped meaning repairs extent"
    );
    assert!(!after_resize.head_truncated);
    let ids_before_reset: Vec<_> = (0..buf.rows())
        .map(|row| buf.row_metadata(row).logical_line_id)
        .collect();

    buf.reset_all_retained();
    for row in 0..buf.rows() {
        let metadata = buf.row_metadata(row);
        assert!(!ids_before_reset.contains(&metadata.logical_line_id));
        assert_eq!(metadata.meaningful_extent, 0);
        assert!(!metadata.head_truncated);
    }
}

#[test]
fn retained_rows_are_bounded_and_generation_ordered_after_rotation() {
    let mut buf = NormalBuf::new(3, 2);
    buf.write_meaningful_cell(
        1,
        0,
        Cell {
            ch: 'Z',
            ..Cell::default()
        },
    );
    for _ in 0..=buf.max_scrollback() {
        buf.scroll_up_full_screen(1, Cell::default());
    }

    let rows: Vec<_> = buf.retained_rows().collect();
    assert_eq!(rows.len(), buf.max_scrollback() + buf.rows());
    assert_eq!(rows[0].generation, buf.history_start());
    assert_eq!(rows[0].generation, 1);
    assert_eq!(rows[0].cells[0].ch, 'Z');
    assert!(rows[0].cell_state[0].is_meaningful());
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.generation, buf.history_start() + index as u64);
        assert_eq!(row.cells.len(), buf.cols());
        assert_eq!(row.cell_state.len(), buf.cols());
    }
}

#[test]
fn paged_steady_state_reuses_pages_across_multiple_boundaries() {
    let mut buf = NormalBuf::with_max_scrollback(4, 16, 100);
    let max_steady_pages = 104usize.div_ceil(PAGE_ROWS) + 1;
    for i in 0..500usize {
        buf.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: char::from(b'A' + (i % 26) as u8),
                ..Cell::default()
            },
        );
        buf.scroll_up_full_screen(1, Cell::default());
        assert!(
            buf.page_count() <= max_steady_pages,
            "page_count={} exceeded steady bound {max_steady_pages} at step {i}",
            buf.page_count()
        );
    }
    assert_eq!(buf.scroll_count(), 100);
    assert_eq!(buf.history_start(), 400);
    for offset in 0..100usize {
        let ch = char::from(b'A' + ((400 + offset) % 26) as u8);
        assert_eq!(
            buf.cell_at_generation(400 + offset as u64, 0).unwrap().ch,
            ch
        );
    }
}

#[test]
fn clear_scrollback_and_byte_eviction_shrink_pages_immediately() {
    let mut buf = NormalBuf::with_max_scrollback(4, 16, PAGE_ROWS * 4);
    for _ in 0..(PAGE_ROWS * 3 + 10) {
        buf.scroll_up_full_screen(1, Cell::default());
    }
    assert!(buf.page_count() >= 4);
    buf.clear_scrollback();
    assert_eq!(buf.scroll_count(), 0);
    assert!(buf.page_count() <= 2);

    let mut byte_capped = NormalBuf::with_history_limits(
        4,
        16,
        HistoryLimits {
            max_rows: PAGE_ROWS * 4,
            max_bytes: 64,
        },
    );
    for i in 0..(PAGE_ROWS * 3) {
        for col in 0..16 {
            byte_capped.write_meaningful_cell(
                0,
                col,
                Cell {
                    ch: char::from(b'a' + (i % 26) as u8),
                    ..Cell::default()
                },
            );
        }
        byte_capped.scroll_up_full_screen(1, Cell::default());
        assert!(
            byte_capped.page_count() <= 2,
            "byte-capped eviction should pop front pages immediately (got {} at step {i})",
            byte_capped.page_count()
        );
    }
    assert!(byte_capped.history_content_bytes() <= 64);
}

#[test]
fn scroll_up_with_single_visible_row_and_zero_scrollback_wraps_pages() {
    let mut buf = NormalBuf::with_max_scrollback(1, 4, 0);
    for i in 0..(PAGE_ROWS * 3) {
        let ch = char::from(b'0' + (i % 10) as u8);
        buf.write_meaningful_cell(
            0,
            0,
            Cell {
                ch,
                ..Cell::default()
            },
        );
        assert_eq!(buf.cell(0, 0).ch, ch);
        buf.scroll_up_full_screen(1, Cell::default());
        assert_eq!(buf.page_count(), 1);
        assert_eq!(buf.scroll_count(), 0);
        assert_eq!(buf.history_start(), (i + 1) as u64);
        assert_eq!(buf.cell(0, 0).ch, ' ');
    }
}
