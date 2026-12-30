//! Fixed A/B workload copied unchanged into both revisions by performance_report.py.
//! CPU preparation only; no native window, ConPTY session or presentation latency.
use harbor_terminal::{
    Terminal, TerminalAppearance, TerminalSize,
    literal_search::{LiteralSearch, SearchStatus},
    read_model::{ReadBudget, ReadScope},
    render::{
        RenderViewport, TerminalGpuAccess, TerminalRenderPipeline, TextMetrics, layers::Text,
        load_system_fonts,
    },
    snapshot::Cell,
};
use std::hint::black_box;
use std::time::Instant;

fn terminal(rows: usize, cols: usize, history: usize) -> Terminal {
    Terminal::builder(TerminalSize { rows, cols })
        .appearance(TerminalAppearance::default())
        .history(harbor_config::HistoryLimits {
            max_rows: history,
            max_bytes: 4 * 1024 * 1024,
        })
        .build()
}

fn emit(case: &str, samples: &[f64]) {
    println!("HARBOR_PERF {{\"case\":\"{case}\",\"samples_ns\":{samples:?}}}");
}

fn emit_bytes(case: &str, bytes: usize) {
    println!("HARBOR_PERF {{\"case\":\"{case}\",\"bytes\":{bytes}}}");
}

fn ingest() {
    for (case, rows, cols, line) in [
        (
            "ingest_ascii",
            24usize,
            80usize,
            "status task abcdefghijklmnopqrstuvwxyz 0123456789\r\n",
        ),
        (
            "ingest_ansi",
            24usize,
            80usize,
            "\x1b[36mstatus\x1b[0m task abcdefghijklmnopqrstuvwxyz\r\n",
        ),
        (
            "ingest_unicode",
            24usize,
            80usize,
            "界面 e\u{301} ❤\u{fe0f} 👩\u{200d}💻 😀 status\r\n",
        ),
        (
            "ingest_ascii_wide",
            50usize,
            200usize,
            "status task abcdefghijklmnopqrstuvwxyz 0123456789 abcdefghijklmnopqrstuvwxyz 012\r\n",
        ),
        (
            "ingest_ansi_wide",
            50usize,
            200usize,
            "\x1b[36mstatus\x1b[0m task \x1b[32mabcdefghijklmnopqrstuvwxyz\x1b[0m 0123456789\r\n",
        ),
    ] {
        let input = line.repeat(2000);
        let mut samples = Vec::new();
        for iteration in 0..14 {
            let mut engine = terminal(rows, cols, 4000);
            let start = Instant::now();
            for chunk in input.as_bytes().chunks(4096) {
                engine.put_bytes(black_box(chunk));
            }
            let elapsed = start.elapsed().as_nanos() as f64;
            black_box(engine.screen());
            if iteration >= 3 {
                samples.push(elapsed);
            }
        }
        emit(case, &samples);
    }
}

fn updates() {
    for sessions in [1, 8] {
        for mode in ["clean", "local"] {
            let mut engines: Vec<_> = (0..sessions).map(|_| terminal(24, 80, 0)).collect();
            let now = Instant::now();
            for engine in &mut engines {
                let update = engine.read_update(now);
                assert!(engine.acknowledge_update(&update));
            }
            // Exercise copy-on-write with a retained, old projection.
            let old: Vec<_> = engines.iter().map(|e| e.read_update(now)).collect();
            let mut samples = Vec::new();
            let iterations = 2000;
            for sample in 0..14 {
                let start = Instant::now();
                for i in 0..iterations {
                    for engine in &mut engines {
                        if mode == "local" {
                            engine.put_bytes(black_box(if i % 2 == 0 {
                                b"\x1b[1;1HA"
                            } else {
                                b"\x1b[1;1HB"
                            }));
                        }
                        let update = black_box(engine.read_update(now));
                        assert!(engine.acknowledge_update(&update));
                    }
                }
                let elapsed = start.elapsed().as_nanos() as f64 / (iterations * sessions) as f64;
                if sample >= 3 {
                    samples.push(elapsed);
                }
            }
            assert!(old.iter().all(|update| update.snapshot.cells[0].ch == ' '));
            emit(&format!("update_{mode}_{sessions}"), &samples);
        }
    }
}

fn resize() {
    for (kind, line) in [
        ("ascii", format!("{}\r\n", "abcdefghij".repeat(14))),
        ("unicode", format!("{}\r\n", "界e\u{301}😀".repeat(24))),
    ] {
        for cols in [80, 200] {
            let mut samples = Vec::new();
            for iteration in 0..14 {
                let mut engine = terminal(24, 160, 4000);
                engine.put_str(&line.repeat(4024));
                let start = Instant::now();
                engine.resize(24, cols);
                let elapsed = start.elapsed().as_nanos() as f64;
                assert_eq!(engine.screen().cols(), cols);
                black_box(engine.screen());
                if iteration >= 3 {
                    samples.push(elapsed);
                }
            }
            emit(&format!("resize_{kind}_{cols}"), &samples);
        }
    }
    let mut samples = Vec::new();
    for iteration in 0..14 {
        let mut engine = terminal(24, 160, 4000);
        engine.put_str("\x1b[?1049h");
        engine.put_str(&"alternate 界 😀\r\n".repeat(24));
        let start = Instant::now();
        engine.resize(40, 80);
        let elapsed = start.elapsed().as_nanos() as f64;
        assert_eq!(engine.screen().cols(), 80);
        if iteration >= 3 {
            samples.push(elapsed);
        }
    }
    emit("resize_alternate", &samples);
    let ascii_4k = format!("{}\r\n", "abcdefghij".repeat(14)).repeat(4024);
    for (case, start_rows, target_rows) in [
        ("resize_height_only_40_160", 24usize, 40usize),
        ("resize_height_only_16_160", 40usize, 16usize),
    ] {
        let mut samples = Vec::new();
        for iteration in 0..14 {
            let mut engine = terminal(start_rows, 160, 4000);
            engine.put_str(&ascii_4k);
            let start = Instant::now();
            engine.resize(target_rows, 160);
            let elapsed = start.elapsed().as_nanos() as f64;
            assert_eq!(engine.screen().rows(), target_rows);
            assert_eq!(engine.screen().cols(), 160);
            black_box(engine.screen());
            if iteration >= 3 {
                samples.push(elapsed);
            }
        }
        emit(case, &samples);
    }
    let ascii_16k = format!("{}\r\n", "abcdefghij".repeat(14)).repeat(16024);
    let mut samples_16k = Vec::new();
    for iteration in 0..14 {
        let mut engine = terminal(24, 160, 16000);
        engine.put_str(&ascii_16k);
        let start = Instant::now();
        engine.resize(24, 80);
        let elapsed = start.elapsed().as_nanos() as f64;
        assert_eq!(engine.screen().cols(), 80);
        black_box(engine.screen());
        if iteration >= 3 {
            samples_16k.push(elapsed);
        }
    }
    emit("resize_ascii_16000_80", &samples_16k);
}

fn search() {
    let mut engine = terminal(24, 80, 4000);
    for i in 0..4024usize {
        if i % 10 == 0 {
            engine.put_str(&format!(
                "\x1b[36m[INFO]\x1b[0m row {i:05} NEEDLE_HIT abcdefghijklmnopqrstuvwxyz\r\n"
            ));
        } else {
            engine.put_str(&format!(
                "\x1b[32m[ OK ]\x1b[0m row {i:05} ordinary log payload 0123456789\r\n"
            ));
        }
    }
    let scope = ReadScope::Retained {
        start_row: 0,
        row_count: usize::MAX,
    };
    let budget = ReadBudget::default();
    for (case, query, expect_matches) in [
        ("search_literal_hit_4000", "NEEDLE_HIT", true),
        ("search_literal_miss_4000", "NO_SUCH_TOKEN_ZZZZ", false),
    ] {
        let mut samples = Vec::new();
        for iteration in 0..14 {
            let mut searcher = LiteralSearch::default();
            let start = Instant::now();
            let mut job = searcher
                .start(&engine, query, scope, budget)
                .expect("valid search query");
            while job.step(&engine) == SearchStatus::Running {}
            let results = searcher
                .accept(&engine, job.into_results())
                .expect("accepted search");
            let elapsed = start.elapsed().as_nanos() as f64;
            if expect_matches {
                assert!(!results.ranges().is_empty());
            } else {
                assert!(results.ranges().is_empty());
            }
            black_box(results.ranges().len());
            if iteration >= 3 {
                samples.push(elapsed);
            }
        }
        emit(case, &samples);
    }
}

fn multipane() {
    let chunks: [&[u8]; 4] = [
        b"\x1b[36m[pane0]\x1b[0m build step ok 0123456789 abcdefghijklmnopqrstuvwxyz\r\n",
        b"\x1b[33m[pane1]\x1b[0m test output running 0123456789 abcdefghijklmnopqrstuvwxyz\r\n",
        b"\x1b[32m[pane2]\x1b[0m watcher idle event 0123456789 abcdefghijklmnopqrstuvwxyz\r\n",
        b"\x1b[35m[pane3]\x1b[0m metrics tick delta 0123456789 abcdefghijklmnopqrstuvwxyz\r\n",
    ];
    let mut samples = Vec::new();
    for iteration in 0..14 {
        let mut engines: Vec<_> = (0..4).map(|_| terminal(24, 80, 4000)).collect();
        let now = Instant::now();
        let start = Instant::now();
        for _round in 0..250 {
            for (idx, engine) in engines.iter_mut().enumerate() {
                engine.put_bytes(black_box(chunks[idx]));
                let update = black_box(engine.read_update(now));
                assert!(engine.acknowledge_update(&update));
            }
        }
        let elapsed = start.elapsed().as_nanos() as f64;
        for engine in &engines {
            black_box(engine.screen());
        }
        if iteration >= 3 {
            samples.push(elapsed);
        }
    }
    emit("multipane_ingest_4", &samples);
}

fn probe_font_settings() -> harbor_config::FontSettings {
    let mut settings = harbor_config::FontSettings::default();
    settings.family = Some("Consolas".into());
    settings.size = 16.0;
    settings
}

fn prepare() -> anyhow::Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: true,
        ..Default::default()
    }))?;
    println!("WARP adapter: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    for fixture in ["ordinary", "emoji"] {
        for mode in ["clean", "local", "churn", "full"] {
            let fonts = load_system_fonts(&probe_font_settings())?;
            let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
            let viewport = RenderViewport::with_surface(
                metrics.cell_width,
                metrics.line_height,
                (1024, 768),
                (1024, 768),
            );
            let mut engine = terminal(24, 80, 0);
            engine.put_str("xy");
            if fixture == "emoji" {
                engine.put_str("\r\n😀");
            }
            let initial = engine.read_update(Instant::now());
            let mut text = Text::new(
                gpu,
                fonts,
                metrics,
                &initial.snapshot,
                &viewport,
                Default::default(),
            )?;
            assert!(engine.acknowledge_update(&initial));
            drop(initial);
            let mut samples = Vec::new();
            for i in 0..121 {
                match mode {
                    "local" => engine.put_str(if i % 2 == 0 {
                        "\x1b[1;1Hx"
                    } else {
                        "\x1b[1;1Hy"
                    }),
                    "churn" => engine.put_str(if i % 2 == 0 {
                        "\x1b[1;1H😀"
                    } else {
                        "\x1b[1;1H👩‍💻"
                    }),
                    "full" => text.invalidate_projection(),
                    _ => {}
                }
                let update = engine.read_update(Instant::now());
                let start = Instant::now();
                text.prepare_with_dirty(
                    gpu,
                    &update.snapshot,
                    &update.snapshot.dirty_ranges,
                    &viewport,
                    None,
                );
                let elapsed = start.elapsed().as_nanos() as f64;
                if i >= 20 {
                    samples.push(elapsed);
                }
                // GPU completion and engine acknowledgement are outside the timer.
                queue.submit([]);
                device.poll(wgpu::PollType::wait_indefinitely())?;
                assert!(engine.acknowledge_update(&update));
            }
            emit(&format!("prepare_{fixture}_{mode}"), &samples);
        }
    }
    scroll_prepare(&device, &queue, gpu)?;
    Ok(())
}

fn scroll_prepare(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    gpu: TerminalGpuAccess<'_>,
) -> anyhow::Result<()> {
    for (rows, cols) in [(24usize, 80usize), (50usize, 200usize)] {
        let fonts = load_system_fonts(&probe_font_settings())?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let surf_w = (cols as f32 * metrics.cell_width).ceil() as u32 + 32;
        let surf_h = (rows as f32 * metrics.line_height).ceil() as u32 + 32;

        let mut engine = terminal(rows, cols, 4000);
        let fill_line = "\x1b[36m[INFO]\x1b[0m 2026-12-17 status task abcdefghijklmnopqrstuvwxyz 0123456789 \x1b[32mOK\x1b[0m\r\n";
        for _ in 0..rows {
            engine.put_str(fill_line);
        }
        let initial = engine.read_update(Instant::now());
        let mut pipeline =
            TerminalRenderPipeline::new(gpu, (surf_w, surf_h), fonts, metrics, &initial)?;
        assert!(pipeline.prepare(gpu, &initial, false));
        assert!(engine.acknowledge_update(&initial));
        drop(initial);

        let mut read_samples = Vec::with_capacity(101);
        let mut prepare_samples = Vec::with_capacity(101);
        let lines = [
            "\x1b[36m[INFO]\x1b[0m frame A abcdefghijklmnopqrstuvwxyz 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n",
            "\x1b[33m[WARN]\x1b[0m frame B 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n",
        ];
        for i in 0..121 {
            let now = Instant::now();
            let t0 = Instant::now();
            engine.put_str(black_box(lines[i % 2]));
            let update = engine.read_update(now);
            let read_ns = t0.elapsed().as_nanos() as u64;

            let t1 = Instant::now();
            let ok = pipeline.prepare(gpu, &update, false);
            let prep_ns = t1.elapsed().as_nanos() as u64;
            assert!(ok);

            queue.submit([]);
            device.poll(wgpu::PollType::wait_indefinitely())?;
            assert!(engine.acknowledge_update(&update));

            if i >= 20 {
                read_samples.push(read_ns.max(1) as f64);
                prepare_samples.push(prep_ns.max(1) as f64);
            }
        }
        emit(&format!("scroll_read_{rows}x{cols}"), &read_samples);
        emit(&format!("scroll_prepare_{rows}x{cols}"), &prepare_samples);
    }
    Ok(())
}

fn memory() {
    let cell_size = std::mem::size_of::<Cell>();
    emit_bytes("cell_size_bytes", cell_size);
    emit_bytes("grid_4024x80_bytes", (4000 + 24) * 80 * cell_size);
    emit_bytes("grid_16024x160_bytes", (16000 + 24) * 160 * cell_size);
    emit_bytes("grid_4pane_4024x80_bytes", 4 * (4000 + 24) * 80 * cell_size);
}

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("core") => {
            ingest();
            updates();
            resize();
            search();
            multipane();
        }
        Some("prepare") => prepare()?,
        Some("memory") => memory(),
        _ => anyhow::bail!("usage: pr_performance core | prepare | memory"),
    }
    Ok(())
}
