#[path = "box_drawing_tests/gpu.rs"]
mod gpu;

use super::*;
use crate::Terminal;
use crate::ext::{Screen, TerminalParser};
use crate::snapshot::Color;
use std::time::Instant;

fn viewport() -> RenderViewport {
    RenderViewport {
        padding: 0.0,
        ..RenderViewport::with_surface(16.0, 24.0, (256, 256), (256, 256))
    }
}

fn cell(ch: char) -> Cell {
    Cell {
        ch,
        fg: Color::Rgb(255, 0, 0),
        ..Cell::default()
    }
}

fn snapshot(stream: &str, rows: usize, cols: usize) -> TerminalSnapshot {
    let mut screen = Screen::new(rows, cols);
    TerminalParser::default().put_bytes(&mut screen, stream.as_bytes());
    screen.terminal_snapshot()
}

fn vertices(
    ch: char,
    view: &RenderViewport,
    row: usize,
    col: usize,
) -> [ColoredVertex; BOX_VERTICES_PER_CELL] {
    cell_vertices(&cell(ch), view, &Palette::default(), row, col)
}

fn covers(vertices: &[ColoredVertex], view: &RenderViewport, x: f64, y: f64) -> bool {
    let p = [
        x / f64::from(view.surface_size.0) * 2.0 - 1.0,
        1.0 - y / f64::from(view.surface_size.1) * 2.0,
    ];
    vertices.as_chunks::<3>().0.iter().any(|tri| {
        if tri[0].color[3] == 0.0 {
            return false;
        }
        let points = std::array::from_fn::<Point, 3, _>(|i| tri[i].position.map(f64::from));
        let cross = |a: Point, b: Point, c: Point| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        if cross(points[0], points[1], points[2]).abs() < 1e-12 {
            return false;
        }
        let signs = [
            cross(points[0], points[1], p),
            cross(points[1], points[2], p),
            cross(points[2], points[0], p),
        ];
        signs.iter().all(|s| *s >= -1e-9) || signs.iter().all(|s| *s <= 1e-9)
    })
}

#[test]
fn complete_repertoire_has_expected_direction_weight_and_special_forms() {
    // L/R/U/D digit oracle, transcribed in Unicode scalar order. Unlike the
    // implementation it has no constructors/kinds or geometry control flow.
    let groups = [
        "1100 2200 0011 0022 1100 2200 0011 0022 1100 2200 0011 0022 0101 0201 0102 0202",
        "1001 2001 1002 2002 0110 0210 0120 0220 1010 2010 1020 2020 0111 0211 0121 0112",
        "0122 0221 0212 0222 1011 2011 1021 1012 1022 2021 2012 2022 1101 2101 1201 2201",
        "1102 2102 1202 2202 1110 2110 1210 2210 1120 2120 1220 2220 1111 2111 1211 2211",
        "1121 1112 1122 2121 1221 2112 1212 2221 2212 2122 1222 2222 1100 2200 0011 0022",
        "3300 0033 0301 0103 0303 3001 1003 3003 0310 0130 0330 3010 1030 3030 0311 0133",
        "0333 3011 1033 3033 3301 1103 3303 3310 1130 3330 3311 1133 3333 0101 1001 1010",
        "0110 0000 0000 0000 1000 0010 0100 0001 2000 0020 0200 0002 1200 0012 2100 0021",
    ];
    let oracle: Vec<_> = groups.iter().flat_map(|s| s.split_whitespace()).collect();
    assert_eq!(oracle.len(), 128);
    let view = viewport();
    for (i, expected) in oracle.iter().enumerate() {
        let ch = char::from_u32(0x2500 + i as u32).unwrap();
        let descriptor = shape(ch).unwrap();
        assert_eq!(
            descriptor.arms,
            std::array::from_fn(|i| expected.as_bytes()[i] - b'0'),
            "U+{:04X}",
            ch as u32
        );
        let output = vertices(ch, &view, 0, 0);
        assert!(
            output.iter().any(|v| v.color[3] != 0.0),
            "U+{:04X} emitted geometry",
            ch as u32
        );
        assert!(output.iter().all(|v| {
            v.position
                .iter()
                .chain(v.color.iter())
                .all(|x| x.is_finite())
        }));
        // No cell can exceed its independently bounded fixed slot.
        assert_eq!(output.len(), BOX_VERTICES_PER_CELL);
    }
    for (range, kind) in [
        (0x2504..=0x2507, Kind::Dash3),
        (0x2508..=0x250b, Kind::Dash4),
        (0x254c..=0x254f, Kind::Dash2),
        (0x256d..=0x2570, Kind::Round),
    ] {
        for n in range {
            assert_eq!(shape(char::from_u32(n).unwrap()).unwrap().kind, kind);
        }
    }
    for (ch, kind) in [
        ('╱', Kind::Slash),
        ('╲', Kind::Backslash),
        ('╳', Kind::Cross),
    ] {
        assert_eq!(shape(ch).unwrap().kind, kind);
    }
    for ch in ['A', ' ', '▀', '⠿', '\u{24ff}', '\u{2580}'] {
        assert!(shape(ch).is_none());
    }
    for n in 0x2500..=0x259f {
        assert!(is_procedural(char::from_u32(n).unwrap()), "U+{n:04X}");
    }
    for ch in ['A', ' ', '⠿', '\u{24ff}', '\u{25a0}'] {
        assert!(!is_procedural(ch), "U+{:04X}", ch as u32);
    }
}

#[test]
fn compatible_cpu_edges_match_exhaustively_at_fractional_origins_and_dimensions() {
    for (width, height, origin) in [
        (16.0, 24.0, (0.0, 0.0)),
        (9.3, 17.7, (3.35, 4.45)),
        (12.75, 21.25, (0.5, 1.5)),
    ] {
        let view = RenderViewport {
            cell_width: width,
            line_height: height,
            allocation_origin: origin,
            ..viewport()
        };
        for a in 0x2500..=0x257f {
            let ca = char::from_u32(a).unwrap();
            let sa = shape(ca).unwrap();
            if !matches!(sa.kind, Kind::Straight | Kind::Round) {
                continue;
            }
            for b in 0x2500..=0x257f {
                let cb = char::from_u32(b).unwrap();
                let sb = shape(cb).unwrap();
                if !matches!(sb.kind, Kind::Straight | Kind::Round) {
                    continue;
                }
                if sa.arms[1] != 0 && sa.arms[1] == sb.arms[0] {
                    let av = vertices(ca, &view, 1, 1);
                    let bv = vertices(cb, &view, 1, 2);
                    let edge = (f64::from(origin.0) + 2.0 * f64::from(width)).round();
                    for y in 0..64 {
                        let y = y as f64 + 0.5;
                        assert_eq!(
                            covers(&av, &view, edge - 0.01, y),
                            covers(&bv, &view, edge + 0.01, y),
                            "horizontal U+{a:04X}/U+{b:04X}"
                        );
                    }
                }
                if sa.arms[3] != 0 && sa.arms[3] == sb.arms[2] {
                    let av = vertices(ca, &view, 1, 1);
                    let bv = vertices(cb, &view, 2, 1);
                    let edge = (f64::from(origin.1) + 2.0 * f64::from(height)).round();
                    for x in 0..64 {
                        let x = x as f64 + 0.5;
                        assert_eq!(
                            covers(&av, &view, x, edge - 0.01),
                            covers(&bv, &view, x, edge + 0.01),
                            "vertical U+{a:04X}/U+{b:04X}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn stroke_distinctions_junctions_intentional_gaps_and_endpoints_are_preserved() {
    let view = viewport();
    let v = |ch, x, y| covers(&vertices(ch, &view, 0, 0), &view, x, y);
    assert!(v('─', 1.5, 12.5));
    assert!(!v('─', 1.5, 13.5));
    assert!(v('━', 1.5, 13.5));
    assert!(v('═', 1.5, 10.5));
    assert!(v('═', 1.5, 14.5));
    assert!(!v('═', 1.5, 12.5));
    assert!(v('┼', 8.5, 12.5));
    assert!(v('╔', 6.5, 14.5));
    assert!(v('╔', 10.5, 10.5));
    assert!(!v('╔', 8.5, 12.5));
    assert!(!v('╬', 8.5, 12.5));
    assert!(v('╬', 10.5, 14.5));
    assert!(v('╞', 8.5, 12.5));
    assert!(v('╞', 15.5, 10.5));
    for ch in ['╌', '╍', '┄', '┅', '┈', '┉'] {
        let count = (0..16).filter(|&x| v(ch, x as f64 + 0.5, 12.5)).count();
        assert!(count > 0 && count < 16, "intentional dash gaps {ch}");
    }
    assert!(v('╴', 0.5, 12.5));
    assert!(!v('╴', 12.5, 12.5));
    assert!(!v('╶', 1.5, 12.5));
    assert!(v('╶', 15.5, 12.5));
    assert!(!v('╭', 8.1, 12.1));
    assert!(v('╭', 15.5, 12.5));
    assert!(v('╱', 1.5, 21.5));
    assert!(!v('╱', 1.5, 1.5));
    assert!(v('╲', 1.5, 1.5));
    assert!(v('╳', 1.5, 21.5));
}

#[test]
fn invalid_extreme_and_clipped_geometry_is_finite_bounded_and_safe() {
    let base = viewport();
    for value in [
        0.0,
        -1.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MIN_POSITIVE,
        1e-20,
        0.3,
        1e20,
        f32::MAX,
    ] {
        for view in [
            RenderViewport {
                cell_width: value,
                ..base
            },
            RenderViewport {
                line_height: value,
                ..base
            },
            RenderViewport {
                allocation_origin: (value, value),
                ..base
            },
            RenderViewport {
                padding: value,
                ..base
            },
        ] {
            for n in 0x2500..=0x257f {
                for (row, col) in [(0, 0), (3, 7), (usize::MAX, usize::MAX)] {
                    let output = vertices(char::from_u32(n).unwrap(), &view, row, col);
                    assert!(output.iter().all(|v| {
                        v.position
                            .iter()
                            .chain(v.color.iter())
                            .all(|x| x.is_finite())
                    }));
                    for v in output.iter().filter(|v| v.color[3] != 0.0) {
                        assert!(v.position.iter().all(|x| (-1.0..=1.0).contains(x)));
                    }
                }
            }
        }
    }
    for view in [
        RenderViewport {
            surface_size: (0, 1),
            ..base
        },
        RenderViewport {
            allocation_size: (1, 0),
            ..base
        },
    ] {
        assert!(vertices('╳', &view, 0, 0).iter().all(|v| v.color[3] == 0.0));
    }
    let mut snap = snapshot("─", 1, 2);
    assert_eq!(slot_count(&snap, u64::MAX), Some(2 * BOX_VERTICES_PER_CELL));
    assert_eq!(slot_count(&snap, 1), None);
    let empty = snapshot("", 1, 2);
    let mut malformed = empty.clone();
    malformed.rows = usize::MAX;
    malformed.cols = 0;
    assert_eq!(slot_count(&malformed, u64::MAX), None);
    snap.cols = usize::MAX;
    assert_eq!(slot_count(&snap, u64::MAX), None);
    snap.rows = usize::MAX;
    assert_eq!(slot_count(&snap, u64::MAX), None);
    let mut concealed = cell('─');
    concealed.attrs.set(CellAttrs::CONCEAL);
    assert!(
        cell_vertices(&concealed, &base, &Palette::default(), 0, 0)
            .iter()
            .all(|v| v.color[3] == 0.0)
    );
    concealed.attrs = CellAttrs::default();
    concealed.wide_continuation = true;
    assert!(
        cell_vertices(&concealed, &base, &Palette::default(), 0, 0)
            .iter()
            .all(|v| v.color[3] == 0.0)
    );
}

#[test]
fn block_elements_partition_cells_join_seamlessly_and_respect_cell_attrs() {
    let base = viewport();
    for n in 0x2580..=0x259f {
        let ch = char::from_u32(n).unwrap();
        let output = vertices(ch, &base, 0, 0);
        assert!(
            output.iter().any(|v| v.color[3] != 0.0),
            "U+{n:04X} emitted geometry"
        );
        assert!(output.iter().all(|v| {
            v.position
                .iter()
                .chain(v.color.iter())
                .all(|x| x.is_finite())
        }));
        assert_eq!(output.len(), BOX_VERTICES_PER_CELL);
    }

    for (width, height, origin) in [(13.0, 30.0, (0.0, 0.0)), (9.3, 17.7, (3.35, 4.45))] {
        let view = RenderViewport {
            cell_width: width,
            line_height: height,
            allocation_origin: origin,
            ..base
        };
        let edge = |o: f32, size: f32, index: usize| {
            (f64::from(o) + index as f64 * f64::from(size)).round()
        };

        // Horizontal joins across col 1 | col 2 at row 1.
        let x_join = edge(origin.0, width, 2);
        let y0 = edge(origin.1, height, 1);
        let y1 = edge(origin.1, height, 2);
        for ch in ['▀', '▄', '█'] {
            let left = vertices(ch, &view, 1, 1);
            let right = vertices(ch, &view, 1, 2);
            for y_idx in (y0 as usize)..(y1 as usize) {
                let y = y_idx as f64 + 0.5;
                assert_eq!(
                    covers(&left, &view, x_join - 0.01, y),
                    covers(&right, &view, x_join + 0.01, y),
                    "horizontal seam U+{:04X} y={y}",
                    ch as u32
                );
            }
            assert!(
                ((y0 as usize)..(y1 as usize)).any(|y| covers(
                    &left,
                    &view,
                    x_join - 0.01,
                    y as f64 + 0.5
                )),
                "horizontal coverage U+{:04X}",
                ch as u32
            );
        }

        // Vertical joins across row 1 | row 2 at col 1.
        let y_join = edge(origin.1, height, 2);
        let x0 = edge(origin.0, width, 1);
        let x1 = edge(origin.0, width, 2);
        for (top_ch, bottom_ch) in [('▄', '▀'), ('█', '█')] {
            let top = vertices(top_ch, &view, 1, 1);
            let bottom = vertices(bottom_ch, &view, 2, 1);
            for x_idx in (x0 as usize)..(x1 as usize) {
                let x = x_idx as f64 + 0.5;
                assert!(
                    covers(&top, &view, x, y_join - 0.01)
                        && covers(&bottom, &view, x, y_join + 0.01),
                    "vertical seam U+{:04X}/U+{:04X} x={x}",
                    top_ch as u32,
                    bottom_ch as u32
                );
            }
        }

        // Complement pairs partition cell (1, 1) with zero overlap and zero gap.
        for (a, b) in [('▀', '▄'), ('▌', '▐'), ('▔', '▇'), ('▉', '▕'), ('▚', '▞')]
        {
            let va = vertices(a, &view, 1, 1);
            let vb = vertices(b, &view, 1, 1);
            for y_idx in (y0 as usize)..(y1 as usize) {
                for x_idx in (x0 as usize)..(x1 as usize) {
                    let x = x_idx as f64 + 0.5;
                    let y = y_idx as f64 + 0.5;
                    let ca = covers(&va, &view, x, y);
                    let cb = covers(&vb, &view, x, y);
                    assert_ne!(
                        ca, cb,
                        "complement U+{:04X}/U+{:04X} at ({x},{y}): ca={ca}, cb={cb}",
                        a as u32, b as u32
                    );
                }
            }
        }
    }

    // Shades cover the full cell with 0.25, 0.50, 0.75 alpha.
    for (ch, expected_alpha) in [('░', 0.25_f32), ('▒', 0.50), ('▓', 0.75)] {
        let output = vertices(ch, &base, 0, 0);
        let non_zero: Vec<_> = output.iter().filter(|v| v.color[3] != 0.0).collect();
        assert_eq!(non_zero.len(), 6, "shade U+{:04X}", ch as u32);
        for v in non_zero {
            assert!((v.color[3] - expected_alpha).abs() < 1e-6);
        }
        assert!(covers(&output, &base, 0.5, 0.5));
        assert!(covers(&output, &base, 15.5, 23.5));
    }

    // CONCEAL, wide_continuation, and INVERSE semantics.
    let mut concealed = cell('▀');
    concealed.attrs.set(CellAttrs::CONCEAL);
    assert!(
        cell_vertices(&concealed, &base, &Palette::default(), 0, 0)
            .iter()
            .all(|v| v.color[3] == 0.0)
    );
    let mut continuation = cell('▀');
    continuation.wide_continuation = true;
    assert!(
        cell_vertices(&continuation, &base, &Palette::default(), 0, 0)
            .iter()
            .all(|v| v.color[3] == 0.0)
    );
    let mut inverse = cell('▀');
    inverse.bg = Color::Rgb(10, 20, 30);
    inverse.attrs.set(CellAttrs::INVERSE);
    let palette = Palette::default();
    let expected_color = palette.resolve(Color::Rgb(10, 20, 30));
    let inv_verts = cell_vertices(&inverse, &base, &palette, 0, 0);
    let painted: Vec<_> = inv_verts.iter().filter(|v| v.color[3] != 0.0).collect();
    assert!(!painted.is_empty());
    assert!(painted.iter().all(|v| v.color == expected_color));
}

use crate::test_gpu::device as test_gpu;

fn raster(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    draw: impl FnOnce(&mut wgpu::RenderPass),
) -> Vec<u8> {
    let target = crate::test_gpu::readback::target(
        device,
        "box readback",
        256,
        256,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("box pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_scissor_rect(0, 0, 248, 248);
        let vp_layout = crate::render::gpu::create_viewport_bind_group_layout(device);
        let unclipped = crate::render::gpu::ViewportUniformBuffer::unclipped(device, &vp_layout);
        pass.set_bind_group(0, unclipped.bind_group(), &[]);
        draw(&mut pass);
    }
    crate::test_gpu::readback::read(
        device,
        queue,
        encoder,
        &target,
        crate::test_gpu::readback::Rows::Tight,
    )
}

fn pixel(pixels: &[u8], x: usize, y: usize) -> &[u8] {
    &pixels[(y * 256 + x) * 4..(y * 256 + x) * 4 + 4]
}

fn rebuilt_pixels(
    gpu: TerminalGpuAccess<'_>,
    pipeline: &Arc<wgpu::RenderPipeline>,
    snap: &TerminalSnapshot,
    view: &RenderViewport,
    palette: Palette,
) -> Vec<u8> {
    let mut fresh = BoxDrawing::new(Arc::clone(pipeline), palette);
    fresh.prepare_with_dirty(gpu, snap, &[], view);
    raster(gpu.device(), gpu.queue(), |p| fresh.draw(p))
}

fn components(mut mask: Vec<bool>, width: usize, height: usize) -> usize {
    let mut count = 0;
    for start in 0..mask.len() {
        if !mask[start] {
            continue;
        }
        count += 1;
        mask[start] = false;
        let mut stack = vec![start];
        while let Some(p) = stack.pop() {
            let (x, y) = (p % width, p / width);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx >= 0 && ny >= 0 && nx < width as isize && ny < height as isize {
                        let n = ny as usize * width + nx as usize;
                        if mask[n] {
                            mask[n] = false;
                            stack.push(n);
                        }
                    }
                }
            }
        }
    }
    count
}
