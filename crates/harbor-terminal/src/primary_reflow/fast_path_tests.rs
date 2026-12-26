use super::*;
use crate::content_anchor::ContentProjection;
use crate::model::{CellAttrs, HyperlinkId};
use proptest::prelude::*;
use std::num::NonZeroU32;

fn mixed_source(data: &[u8], cols: usize, scrolls: usize) -> NormalBuf {
    let mut normal = NormalBuf::new_for_test(8, cols, 4);
    for row in 0..8 {
        let mut col = 0;
        while col < cols {
            let value = data
                .get((row * cols + col) % data.len().max(1))
                .copied()
                .unwrap_or(0);
            let mut cell = Cell {
                ch: (b'a' + value % 26) as char,
                ..Cell::default()
            };
            match value % 12 {
                0 => cell = Cell::default(),
                1 => {
                    cell.ch = ' ';
                    cell.attrs.set(CellAttrs::OVERLINE);
                }
                2 => cell.attrs.set(CellAttrs::BOLD),
                3 => {
                    cell.ch = 'e';
                    cell.set_suffix("\u{301}".to_owned());
                }
                4 if col + 1 < cols => {
                    cell.ch = '界';
                    cell.width = 2;
                }
                5 if col + 1 < cols => {
                    cell.ch = '👩';
                    cell.set_suffix("\u{200d}💻".to_owned());
                    cell.width = 2;
                }
                6 => {
                    cell.set_hyperlink(Some(HyperlinkId::from_nonzero(NonZeroU32::new(1).unwrap())))
                }
                7 => cell.protected = true,
                8 => {
                    cell.ch = '\u{301}';
                    cell.isolated_mark = true;
                }
                _ => {}
            }
            let width = usize::from(cell.grid_width());
            if value % 12 == 1 {
                normal.erase_cell(row, col, cell.clone());
            } else {
                normal.write_meaningful_cell(row, col, cell.clone());
            }
            if width == 2 {
                normal.write_meaningful_cell(row, col + 1, Cell::wide_continuation_of(&cell));
            }
            col += width;
        }
        if row > 0 && data.get(row % data.len().max(1)).is_none_or(|v| v % 2 == 0) {
            normal.continue_logical_line(
                row,
                normal.live_row_metadata(row - 1),
                normal.live_row_logical_atom_count(row - 1),
            );
        }
    }
    for _ in 0..scrolls {
        normal.scroll_up_full_screen(1, Cell::default());
    }
    normal
}

fn compare_preparation(
    normal: &NormalBuf,
    rows: usize,
    cols: usize,
    retain: bool,
    limits: harbor_config::HistoryLimits,
) {
    let before = normal.clone();
    let revision = normal.content_revision();
    let generation = normal.history_start() + normal.scroll_count() as u64;
    let position = GenPos::new(generation, normal.cols() - 1);
    let projection = ContentProjection::build(normal).unwrap();
    let mut cursors = Vec::new();
    if retain {
        cursors.push(CursorRetention::Position(position));
        if let Some(anchor) = projection.cursor_anchor(position, true) {
            cursors.push(CursorRetention::Anchor(anchor));
        }
    }
    for viewport in [ReflowViewport::PullHistory, ReflowViewport::PreserveLiveTop] {
        let expected = reference::prepare_geometry_with_limits(
            normal, rows, cols, None, viewport, &cursors, limits,
        );
        let actual = PreparedPrimaryResize::prepare_geometry_with_limits(
            normal, rows, cols, None, viewport, &cursors, limits,
        );
        assert_eq!(
            actual, expected,
            "rows={rows} cols={cols} viewport={viewport:?} retain={retain}"
        );
        if let (Ok(actual), Ok(expected)) = (actual, expected) {
            // Compare consumers too, including before/after affinities and wrap.
            for source in normal.retained_rows() {
                for col in 0..normal.cols() {
                    let pos = GenPos::new(source.generation, col);
                    for affinity in [Affinity::Before, Affinity::After] {
                        let anchor = expected.source_anchor(pos, affinity);
                        assert_eq!(actual.source_anchor(pos, affinity), anchor);
                        if let Some(anchor) = anchor {
                            assert_eq!(
                                actual.project_selection(anchor),
                                expected.project_selection(anchor)
                            );
                            assert_eq!(
                                actual.project_cursor(anchor),
                                expected.project_cursor(anchor)
                            );
                        }
                    }
                    for pending in [false, true] {
                        let anchor = expected.source_cursor_anchor(pos, pending);
                        assert_eq!(actual.source_cursor_anchor(pos, pending), anchor);
                        if let Some(anchor) = anchor {
                            assert_eq!(
                                actual.project_cursor(anchor),
                                expected.project_cursor(anchor)
                            );
                        }
                    }
                }
            }
        }
    }
    assert_eq!(normal, &before);
    assert_eq!(normal.content_revision(), revision);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn batched_preparation_matches_scalar_reference(
        data in prop::collection::vec(any::<u8>(), 0..256),
        source_cols in 2usize..25,
        target_cols in 0usize..33,
        target_rows in 1usize..12,
        scrolls in 0usize..13,
        retain in any::<bool>(),
        max_rows in 0usize..9,
        max_bytes in 0usize..300,
    ) {
        let normal = mixed_source(&data, source_cols, scrolls);
        let count = normal.scroll_count() + normal.rows();
        prop_assert_eq!(logical_content::decode_lines_active(&normal, count), reference::decode_lines_active(&normal, count));
        compare_preparation(&normal, target_rows, target_cols, retain, harbor_config::HistoryLimits { max_rows, max_bytes });
    }
}

#[test]
fn long_runs_and_complex_boundaries_match_scalar_reference() {
    // Long simple runs, short runs, alternating styles, complex payloads, and
    // entirely blank lines, each with/without cursor retention.
    for data in [
        &[9][..],
        &[2][..],
        &[0][..],
        &[9, 10, 11, 3, 9, 9, 9, 4, 9, 9, 6][..],
    ] {
        for scrolls in [0, 3, 7, 12] {
            let normal = mixed_source(data, 80, scrolls);
            for cols in [2, 3, 7, 40, 79, 80, 160] {
                for retain in [false, true] {
                    compare_preparation(&normal, 8, cols, retain, normal.history_limits());
                }
            }
        }
    }
}

#[test]
fn malformed_input_retains_decode_errors_and_does_not_mutate_source() {
    for corrupt in 0..3 {
        let mut normal = mixed_source(&[9], 8, 0);
        match corrupt {
            0 => normal.cell_mut(7, 3).ch = '界',
            1 => normal.cell_mut(7, 3).wide_continuation = true,
            _ => normal.set_wrapped(0, true),
        }
        for count in [0, 1, 7, 8] {
            assert_eq!(
                logical_content::decode_lines_active(&normal, count),
                reference::decode_lines_active(&normal, count)
            );
        }
        assert_eq!(
            logical_content::visit(&normal, |_| Ok(())),
            logical_content::decode(&normal).map(|_| ())
        );
        for count in [0, 1, 7, 8] {
            assert_eq!(
                logical_content::project_lines_active(&normal, count).map(|_| ()),
                reference::decode_lines_active(&normal, count).map(|_| ())
            );
        }
        let before = normal.clone();
        for viewport in [ReflowViewport::PullHistory, ReflowViewport::PreserveLiveTop] {
            assert_eq!(
                PreparedPrimaryResize::prepare_geometry_with_limits(
                    &normal,
                    8,
                    4,
                    None,
                    viewport,
                    &[],
                    normal.history_limits()
                ),
                reference::prepare_geometry_with_limits(
                    &normal,
                    8,
                    4,
                    None,
                    viewport,
                    &[],
                    normal.history_limits()
                )
            );
        }
        assert_eq!(normal, before);
    }
}

#[test]
fn malformed_glyphs_cannot_hide_inside_simple_runs() {
    let normal = mixed_source(&[9], 16, 0);
    for corrupt in 0..3 {
        let mut line = logical_content::decode_lines_active(&normal, 8)
            .unwrap()
            .remove(0);
        let glyph = &mut line.glyphs[5];
        match corrupt {
            0 => glyph.atom_offset.0 += 1,
            1 => glyph.glyph.width = 0,
            _ => glyph.glyph.cell.width = 2,
        }
        let mut expected_rows = Vec::new();
        let expected = reference::pack_line(&line, 7, None, None, &[], &mut expected_rows);
        let mut actual_rows = FlatProjectedRows::with_capacity_rows(7, 4).unwrap();
        assert_eq!(
            pack_line(
                &borrow_line(&line),
                7,
                None,
                None,
                &[],
                true,
                &mut actual_rows
            )
            .map(|packed| (packed.atoms, packed.rejoined_live)),
            expected
        );
        assert!(expected.is_err());
    }
}

fn borrow_line(line: &LogicalLine) -> LogicalLine<&Cell> {
    LogicalLine {
        line_id: line.line_id,
        head_truncated: line.head_truncated,
        atom_start: line.atom_start,
        cell_start: line.cell_start,
        generations: line.generations.clone(),
        glyphs: line
            .glyphs
            .iter()
            .map(|logical| crate::logical_content::LogicalLineGlyph {
                atom_offset: logical.atom_offset,
                source_span: logical.source_span,
                glyph: LogicalGlyph {
                    cell: &logical.glyph.cell,
                    width: logical.glyph.width,
                    cell_state: logical.glyph.cell_state,
                    continuation_state: logical.glyph.continuation_state,
                },
            })
            .collect(),
    }
}

#[test]
fn intermediate_projections_borrow_payloads_and_materialize_independent_cells() {
    use projection::SOURCE_COPIES;

    let normal = mixed_source(&[3, 5, 2, 9, 1, 0, 6, 7], 16, 3);
    SOURCE_COPIES.set(0);
    let lines =
        logical_content::project_lines_active(&normal, normal.scroll_count() + normal.rows())
            .unwrap();
    let mut rows = FlatProjectedRows::with_capacity_rows(3, 16).unwrap();
    for line in &lines {
        for logical in &line.glyphs {
            let source = normal.retained_row(logical.source_span.generation).unwrap();
            assert!(std::ptr::eq(
                logical.glyph.cell,
                &source.cells[logical.source_span.start_col]
            ));
        }
        pack_line(line, 3, None, None, &[], true, &mut rows).unwrap();
    }
    assert_eq!(SOURCE_COPIES.get(), 0);
    let source_count = rows
        .cells
        .iter()
        .filter(|cell| matches!(cell, ProjectedCell::Source(_)))
        .count();
    assert!(source_count > 0);
    let mut detached = NormalBuf::from_prepared_flat(crate::normal_buf::PreparedFlatBuffer {
        cells: &rows.cells,
        cell_state: &rows.cell_state,
        row_offsets: &rows.row_offsets,
        metadata: &rows.metadata,
        visible_rows: rows.len(),
        cols: 3,
        limits: harbor_config::HistoryLimits {
            max_rows: 0,
            max_bytes: 0,
        },
        next_logical_line_id: normal.next_logical_line_id(),
        history_start: normal.newest_generation_exclusive().unwrap(),
        view_offset: 0,
        precomputed_history_bytes: None,
    })
    .unwrap();
    assert_eq!(SOURCE_COPIES.get(), source_count);
    let mut suffixes = 0;
    let mut first_suffix_pos: Option<(usize, usize)> = None;
    for (row_idx, retained) in detached.retained_rows().enumerate() {
        let start = rows.row_offsets[row_idx];
        let projected_meta = rows.metadata[row_idx];
        let extent = projected_meta.meaningful_extent;
        let projected_cells = &rows.cells[start..start + extent];
        let projected_state = &rows.cell_state[start..start + extent];
        assert_eq!(projected_meta, retained.metadata);
        assert_eq!(projected_state, &retained.cell_state[..extent]);
        assert_eq!(
            NormalBuf::row_source_bytes(projected_cells, extent),
            NormalBuf::row_source_bytes(retained.cells, retained.metadata.meaningful_extent)
        );
        for (col_idx, (location, cell)) in projected_cells
            .iter()
            .zip(&retained.cells[..extent])
            .enumerate()
        {
            match location {
                ProjectedCell::Source(source) => {
                    assert_eq!(cell, *source);
                    if !source.suffix().is_empty() {
                        suffixes += 1;
                        assert_eq!(cell.suffix().as_ptr(), source.suffix().as_ptr());
                        if first_suffix_pos.is_none() {
                            first_suffix_pos = Some((row_idx, col_idx));
                        }
                    }
                }
                ProjectedCell::Continuation(lead) => {
                    assert_eq!(*cell, Cell::wide_continuation_of(lead))
                }
                ProjectedCell::Padding => assert_eq!(*cell, Cell::default()),
            }
        }
        assert!(
            retained.cells[extent..]
                .iter()
                .all(|c| *c == Cell::default())
        );
    }
    assert!(suffixes > 0);
    // Verify COW mutation isolation on a reflowed cell sharing Arc<CellExtra>.
    let (mut_row, mut_col) = first_suffix_pos.unwrap();
    let ProjectedCell::Source(orig_cell) = rows.cells[rows.row_offsets[mut_row] + mut_col] else {
        panic!("expected source cell");
    };
    let orig_suffix = orig_cell.suffix().to_owned();
    detached.cell_mut(mut_row, mut_col).push_suffix('!');
    assert_eq!(orig_cell.suffix(), orig_suffix);
    assert_eq!(
        detached.cell(mut_row, mut_col).suffix(),
        format!("{orig_suffix}!")
    );
    drop(rows);
    drop(lines);
    drop(normal);
    assert_eq!(
        detached
            .retained_rows()
            .flat_map(|row| row.cells)
            .filter(|cell| !cell.suffix().is_empty())
            .count(),
        suffixes
    );
}

#[test]
fn final_copy_excludes_trimmed_clipped_and_evicted_payloads() {
    use harbor_config::HistoryLimits;
    use projection::SOURCE_COPIES;

    for (data, scrolls, rows, cols, viewport, limits) in [
        (
            0,
            0,
            8,
            3,
            ReflowViewport::PullHistory,
            HistoryLimits {
                max_rows: 4,
                max_bytes: 64,
            },
        ),
        (
            1,
            0,
            8,
            3,
            ReflowViewport::PreserveLiveTop,
            HistoryLimits {
                max_rows: 4,
                max_bytes: 64,
            },
        ),
        (
            3,
            7,
            2,
            3,
            ReflowViewport::PullHistory,
            HistoryLimits {
                max_rows: 1,
                max_bytes: 4,
            },
        ),
        (
            5,
            3,
            2,
            3,
            ReflowViewport::PullHistory,
            HistoryLimits {
                max_rows: 1,
                max_bytes: 4,
            },
        ),
    ] {
        let normal = mixed_source(&[data], 16, scrolls);
        let source_count: usize = normal
            .retained_rows()
            .map(|row| {
                row.cells[..row.metadata.meaningful_extent]
                    .iter()
                    .filter(|cell| !cell.wide_continuation)
                    .count()
            })
            .sum();
        let expected = reference::prepare_geometry_with_limits(
            &normal,
            rows,
            cols,
            None,
            viewport,
            &[],
            limits,
        )
        .unwrap();
        SOURCE_COPIES.set(0);
        let actual = PreparedPrimaryResize::prepare_geometry_with_limits(
            &normal,
            rows,
            cols,
            None,
            viewport,
            &[],
            limits,
        )
        .unwrap();
        assert_eq!(actual, expected);
        let retained_count: usize = actual
            .normal()
            .retained_rows()
            .map(|row| {
                row.cells[..row.metadata.meaningful_extent]
                    .iter()
                    .filter(|cell| !cell.wide_continuation)
                    .count()
            })
            .sum();
        assert_eq!(SOURCE_COPIES.get(), retained_count);
        assert!(retained_count < source_count);
    }
}

#[test]
fn anchor_tracking_only_matches_full_tracking() {
    let normal = mixed_source(&[1, 2, 3, 4, 5, 6, 7, 8, 9], 16, 4);
    let source_projection = ContentProjection::build(&normal).unwrap();
    let live_top = normal.history_start() + normal.scroll_count() as u64;
    let live_pos = GenPos::new(live_top + 3, 3);
    let saved_pos = GenPos::new(live_top + 2, 5);
    let review_pos = GenPos::new(normal.history_start() + 1, 0);
    let saved_anchor = source_projection.cursor_anchor(saved_pos, false).unwrap();
    let review_anchor = source_projection
        .to_anchor(review_pos, Affinity::Before)
        .unwrap();
    let cursors = [
        CursorRetention::Position(live_pos),
        CursorRetention::Anchor(saved_anchor),
    ];
    let tracked_gens = [live_pos.generation];
    let tracked_lines = [saved_anchor.line_id, review_anchor.line_id];

    for viewport in [ReflowViewport::PullHistory, ReflowViewport::PreserveLiveTop] {
        for cols in [8, 24] {
            let full = PreparedPrimaryResize::prepare_geometry_with_tracking(
                &normal,
                (8, cols),
                None,
                viewport,
                &cursors,
                normal.history_limits(),
                AnchorTracking::All,
            )
            .unwrap();
            let full_live = full.source_cursor_anchor(live_pos, false).unwrap();
            let full = full
                .attach_screen_anchors(
                    full_live,
                    PreparedProjection::Projected(saved_anchor),
                    PreparedProjection::Projected(review_anchor),
                )
                .unwrap();

            let only = PreparedPrimaryResize::prepare_geometry_with_tracking(
                &normal,
                (8, cols),
                None,
                viewport,
                &cursors,
                normal.history_limits(),
                AnchorTracking::Only {
                    generations: &tracked_gens,
                    line_ids: &tracked_lines,
                },
            )
            .unwrap();
            let only_live = only.source_cursor_anchor(live_pos, false).unwrap();
            let only = only
                .attach_screen_anchors(
                    only_live,
                    PreparedProjection::Projected(saved_anchor),
                    PreparedProjection::Projected(review_anchor),
                )
                .unwrap();

            assert_eq!(only.into_screen_parts(), full.into_screen_parts());
        }
    }
}

#[test]
fn failed_projection_does_not_copy_payloads_or_mutate_source() {
    use projection::SOURCE_COPIES;

    let mut normal = mixed_source(&[3], 16, 0);
    for cols in [usize::MAX, 3] {
        if cols == 3 {
            normal.cell_mut(7, 3).wide_continuation = true;
        }
        let before = normal.clone();
        SOURCE_COPIES.set(0);
        assert!(
            PreparedPrimaryResize::prepare_geometry_with_limits(
                &normal,
                8,
                cols,
                None,
                ReflowViewport::PullHistory,
                &[],
                normal.history_limits()
            )
            .is_err()
        );
        assert_eq!(SOURCE_COPIES.get(), 0);
        assert_eq!(normal, before);
    }
}

#[test]
fn simple_ascii_rows_bypass_glyph_decode_and_pack_compactly() {
    let mut normal = NormalBuf::new_for_test(24, 160, 64);
    for row_idx in 0..40 {
        for col in 0..144 {
            let mut cell = Cell {
                ch: (b'a' + (col % 26) as u8) as char,
                ..Cell::default()
            };
            if row_idx % 5 == 0 {
                cell.attrs.set(CellAttrs::BOLD);
            }
            normal.write_meaningful_cell(23, col, cell);
        }
        // Add trailing styled blank on live rows to exercise PreserveLiveTop clipping.
        if row_idx == 39 {
            let bg = Cell {
                bg: harbor_config::Color::Named(2),
                ..Cell::default()
            };
            normal.erase_cell(23, 159, bg);
        }
        normal.scroll_up_full_screen(1, Cell::default());
    }
    // Leave a simple ASCII live row with a trailing styled blank.
    for col in 0..82 {
        normal.write_meaningful_cell(
            23,
            col,
            Cell {
                ch: (b'A' + (col % 26) as u8) as char,
                ..Cell::default()
            },
        );
    }
    let mut styled_blank = Cell::default();
    styled_blank.attrs.set(CellAttrs::UNDERLINE);
    normal.erase_cell(23, 82, styled_blank);

    let tracked_gens = [normal.history_start() + normal.scroll_count() as u64 + 23];
    for target_cols in [80, 200] {
        for viewport in [ReflowViewport::PullHistory, ReflowViewport::PreserveLiveTop] {
            let expected = reference::prepare_geometry_with_limits(
                &normal,
                24,
                target_cols,
                None,
                viewport,
                &[],
                normal.history_limits(),
            )
            .unwrap();
            let actual = PreparedPrimaryResize::prepare_geometry_with_tracking(
                &normal,
                (24, target_cols),
                None,
                viewport,
                &[],
                normal.history_limits(),
                AnchorTracking::Only {
                    generations: &tracked_gens,
                    line_ids: &[],
                },
            )
            .unwrap();
            assert_eq!(actual.normal(), expected.normal());
            assert_eq!(
                actual.normal().history_content_bytes(),
                expected.normal().history_content_bytes()
            );
            assert_eq!(actual.dropped_rows(), expected.dropped_rows());
        }
    }

    // Verify compact FlatProjectedRows stores zero padding cells.
    let mut rows = FlatProjectedRows::with_capacity_rows(200, 16).unwrap();
    let sample = normal.retained_row(normal.history_start()).unwrap();
    assert!(logical_content::is_simple_ascii_row(sample));
    pack_simple_ascii_row(sample, 200, None, &mut rows).unwrap();
    let total_extent: usize = rows.metadata.iter().map(|m| m.meaningful_extent).sum();
    assert_eq!(rows.cells.len(), total_extent);
    assert_eq!(rows.cell_state.len(), total_extent);
    assert!(total_extent < 200);
}

#[test]
fn bounded_pre_eviction_matches_reference_for_row_byte_and_split_head_limits() {
    use harbor_config::HistoryLimits;

    let mut normal = NormalBuf::new_for_test(24, 160, 1024);
    for row_idx in 0..600 {
        // Fill 140 ASCII chars so narrowing to 80 wraps every line to 2 rows (1200+ rows).
        let len = if row_idx % 7 == 0 { 155 } else { 140 };
        for col in 0..len {
            normal.write_meaningful_cell(
                23,
                col,
                Cell {
                    ch: (b'a' + ((row_idx + col) % 26) as u8) as char,
                    ..Cell::default()
                },
            );
        }
        normal.scroll_up_full_screen(1, Cell::default());
    }
    for col in 0..40 {
        normal.write_meaningful_cell(
            23,
            col,
            Cell {
                ch: (b'0' + (col % 10) as u8) as char,
                ..Cell::default()
            },
        );
    }

    let tracked_gens = [normal.history_start() + normal.scroll_count() as u64 + 23];
    for viewport in [ReflowViewport::PullHistory, ReflowViewport::PreserveLiveTop] {
        for limits in [
            // Odd max_rows forces a split logical line (`head_truncated == true`).
            HistoryLimits {
                max_rows: 101,
                max_bytes: 1024 * 1024,
            },
            // Even max_rows.
            HistoryLimits {
                max_rows: 200,
                max_bytes: 1024 * 1024,
            },
            // Byte-budget overflow before row-budget.
            HistoryLimits {
                max_rows: 2000,
                max_bytes: 2500,
            },
            // Both tight.
            HistoryLimits {
                max_rows: 50,
                max_bytes: 1200,
            },
        ] {
            let expected = reference::prepare_geometry_with_limits(
                &normal,
                24,
                80,
                None,
                viewport,
                &[],
                limits,
            )
            .unwrap();
            let actual = PreparedPrimaryResize::prepare_geometry_with_tracking(
                &normal,
                (24, 80),
                None,
                viewport,
                &[],
                limits,
                AnchorTracking::Only {
                    generations: &tracked_gens,
                    line_ids: &[],
                },
            )
            .unwrap();
            assert_eq!(
                actual.normal(),
                expected.normal(),
                "viewport={viewport:?} limits={limits:?}"
            );
            assert_eq!(
                actual.normal().history_content_bytes(),
                expected.normal().history_content_bytes()
            );
            assert_eq!(actual.dropped_rows(), expected.dropped_rows());
            assert_eq!(
                actual
                    .normal()
                    .retained_row(actual.normal().history_start())
                    .unwrap()
                    .metadata
                    .head_truncated,
                expected
                    .normal()
                    .retained_row(expected.normal().history_start())
                    .unwrap()
                    .metadata
                    .head_truncated
            );
            // Tracked live-cursor anchor projection must match reference even when pre_dropped_rows > 0.
            let live_pos = GenPos::new(tracked_gens[0], 10);
            let exp_anchor = expected.source_cursor_anchor(live_pos, false).unwrap();
            let act_anchor = actual.source_cursor_anchor(live_pos, false).unwrap();
            assert_eq!(act_anchor, exp_anchor);
            assert_eq!(
                actual.project_cursor(act_anchor),
                expected.project_cursor(exp_anchor)
            );
        }
    }

    // Verify pre-eviction actually saves temporary allocations under AnchorTracking::Only.
    let tight = HistoryLimits {
        max_rows: 100,
        max_bytes: 1024 * 1024,
    };
    let (_, ref_alloc) = allocation_probe::measure(|| {
        reference::prepare_geometry_with_limits(
            &normal,
            24,
            80,
            None,
            ReflowViewport::PullHistory,
            &[],
            tight,
        )
        .unwrap()
    });
    let (_, fast_alloc) = allocation_probe::measure(|| {
        PreparedPrimaryResize::prepare_geometry_with_tracking(
            &normal,
            (24, 80),
            None,
            ReflowViewport::PullHistory,
            &[],
            tight,
            AnchorTracking::Only {
                generations: &tracked_gens,
                line_ids: &[],
            },
        )
        .unwrap()
    });
    assert!(
        fast_alloc.allocated_bytes < ref_alloc.allocated_bytes / 4,
        "expected bounded pre-eviction to cut temporary allocations: fast={fast_alloc:?}, ref={ref_alloc:?}"
    );

    // Malformed wide continuation in the evicted prefix must still fail decoding.
    let mut corrupt = normal.clone();
    corrupt.cell_mut(0, 0).wide_continuation = true;
    let err = PreparedPrimaryResize::prepare_geometry_with_tracking(
        &corrupt,
        (24, 80),
        None,
        ReflowViewport::PullHistory,
        &[],
        tight,
        AnchorTracking::Only {
            generations: &tracked_gens,
            line_ids: &[],
        },
    )
    .unwrap_err();
    assert!(matches!(err, PreparationError::Decode(_)));
}
