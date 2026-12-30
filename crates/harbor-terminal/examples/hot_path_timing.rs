//! Release CPU timings, not UI/frame latency.
//! cargo run --release -p harbor-terminal --example hot_path_timing -- engine
//! cargo run --release -p harbor-terminal --example hot_path_timing -- sequence 24
use harbor_terminal::render::layers::Text;
use harbor_terminal::render::{
    RenderViewport, TerminalGpuAccess, TerminalRenderPipeline, TextMetrics,
};
use harbor_terminal::snapshot::Cell;
use harbor_terminal::{Terminal, TerminalAppearance};
use std::hint::black_box;
use std::time::Instant;

fn engine() {
    for (rows, cols) in [(24, 80), (80, 240)] {
        for sessions in [1, 8] {
            for mode in ["unchanged", "local"] {
                let mut engines: Vec<_> = (0..sessions)
                    .map(|_| {
                        Terminal::builder(harbor_terminal::TerminalSize { rows, cols })
                            .appearance(TerminalAppearance::default())
                            .history(harbor_config::HistoryLimits {
                                max_rows: 0,
                                max_bytes: 0,
                            })
                            .build()
                    })
                    .collect();
                let now = Instant::now();
                for engine in &mut engines {
                    let first = engine.read_update(now);
                    assert!(engine.acknowledge_update(&first));
                }
                // Keep an old projection alive throughout the measurement.
                let old: Vec<_> = engines.iter().map(|e| e.read_update(now)).collect();
                let iterations = if sessions == 1 { 10_000 } else { 2_000 };
                let mut samples = Vec::new();
                for sample in 0..14 {
                    let start = Instant::now();
                    for i in 0..iterations {
                        for engine in &mut engines {
                            if mode == "local" {
                                engine.process_output(black_box(if i % 2 == 0 {
                                    b"\x1b[1;1HA"
                                } else {
                                    b"\x1b[1;1HB"
                                }));
                            }
                            let update = black_box(engine.read_update(now));
                            if mode == "local" {
                                assert!(engine.acknowledge_update(&update));
                            }
                            black_box(update);
                        }
                    }
                    let ns = start.elapsed().as_nanos() as f64 / (iterations * sessions) as f64;
                    if sample >= 3 {
                        samples.push(ns);
                    }
                }
                assert!(old.iter().all(|u| u.snapshot.cells[0].ch == ' '));
                samples.sort_by(f64::total_cmp);
                println!(
                    "TIMING engine rows={rows} cols={cols} sessions={sessions} mode={mode} batch_iterations={iterations} samples=11 median_ns={:.3} batch_p95_ns={:.3} samples_ns={samples:?}",
                    samples[5], samples[10]
                );
            }
        }
    }
}

fn sequence(rows: usize) -> anyhow::Result<()> {
    anyhow::ensure!(rows >= 2, "at least two rows required");
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    println!("adapter={:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    for fixture in ["ordinary", "persistent_emoji"] {
        let fonts = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
        })?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let viewport = RenderViewport::with_surface(
            metrics.cell_width,
            metrics.line_height,
            (1024, 8192),
            (1024, 8192),
        );
        let mut engine = Terminal::builder(harbor_terminal::TerminalSize { rows, cols: 80 })
            .appearance(TerminalAppearance::default())
            .history(harbor_config::HistoryLimits {
                max_rows: 0,
                max_bytes: 0,
            })
            .build();
        engine.put_str("xy");
        if fixture == "persistent_emoji" {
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
        for mode in ["clean", "bounded", "sequence_churn"] {
            // Independent timer per prepare; GPU completion is deliberately outside it.
            let mut times = Vec::with_capacity(700);
            for i in 0..800 {
                match mode {
                    "bounded" => engine.put_str(if i % 2 == 0 {
                        "\x1b[1;1Hx"
                    } else {
                        "\x1b[1;1Hy"
                    }),
                    "sequence_churn" => engine.put_str(if i % 2 == 0 {
                        "\x1b[1;1H😀"
                    } else {
                        "\x1b[1;1H👩‍💻"
                    }),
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
                let ns = start.elapsed().as_nanos();
                if i >= 100 {
                    times.push(ns);
                }
                queue.submit([]);
                device.poll(wgpu::PollType::wait_indefinitely())?;
                assert!(engine.acknowledge_update(&update));
            }
            times.sort_unstable();
            println!(
                "TIMING sequence rows={rows} cols=80 fixture={fixture} mode={mode} samples=700 median_ns={} p95_ns={} samples_ns={times:?}",
                times[350], times[665]
            );
        }
    }
    Ok(())
}

fn suite_ingest() {
    let cases = [
        (
            "ingest_ascii_24x80",
            24usize,
            80usize,
            "status task abcdefghijklmnopqrstuvwxyz 0123456789 abcdefghijklmnopqrstuvwxyz 012\r\n",
        ),
        (
            "ingest_ascii_50x200",
            50usize,
            200usize,
            "status task abcdefghijklmnopqrstuvwxyz 0123456789 abcdefghijklmnopqrstuvwxyz 012\r\n",
        ),
        (
            "ingest_ansi_50x200",
            50usize,
            200usize,
            "\x1b[36mstatus\x1b[0m task \x1b[32mabcdefghijklmnopqrstuvwxyz\x1b[0m 0123456789\r\n",
        ),
        (
            "ingest_unicode_24x80",
            24usize,
            80usize,
            "界面 e\u{301} ❤\u{fe0f} 👩\u{200d}💻 😀 status\r\n",
        ),
    ];
    for (case, rows, cols, line) in cases {
        let input = line.repeat(2000);
        let total_bytes = input.len() as f64;
        let mut samples_ns = Vec::with_capacity(11);
        for iteration in 0..14 {
            let mut engine = Terminal::builder(harbor_terminal::TerminalSize { rows, cols })
                .appearance(TerminalAppearance::default())
                .history(harbor_config::HistoryLimits {
                    max_rows: 4000,
                    max_bytes: 4 * 1024 * 1024,
                })
                .build();
            let start = Instant::now();
            for chunk in input.as_bytes().chunks(4096) {
                engine.process_output(black_box(chunk));
            }
            let elapsed = start.elapsed().as_nanos() as f64;
            black_box(engine.screen());
            if iteration >= 3 {
                samples_ns.push(elapsed);
            }
        }
        samples_ns.sort_by(f64::total_cmp);
        let median_ns = samples_ns[5];
        let p95_ns = samples_ns[10];
        let median_ms = median_ns / 1e6;
        let mb_per_sec = (total_bytes / (1024.0 * 1024.0)) / (median_ns / 1e9);
        println!(
            "SUITE ingest case={case} bytes={} median_ms={median_ms:.3} p95_ms={:.3} throughput_mb_s={mb_per_sec:.2}",
            input.len(),
            p95_ns / 1e6
        );
    }
}

fn suite_scroll_frame() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    println!("adapter={:?}", adapter.get_info());
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);

    for (rows, cols) in [(24usize, 80usize), (50usize, 200usize)] {
        let fonts = harbor_terminal::render::load_system_fonts(&harbor_config::FontSettings {
            family: Some("Consolas".into()),
            size: 16.0,
            ..harbor_config::FontSettings::default()
        })?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let surf_w = (cols as f32 * metrics.cell_width).ceil() as u32 + 32;
        let surf_h = (rows as f32 * metrics.line_height).ceil() as u32 + 32;

        let mut engine = Terminal::builder(harbor_terminal::TerminalSize { rows, cols })
            .appearance(TerminalAppearance::default())
            .history(harbor_config::HistoryLimits {
                max_rows: 4000,
                max_bytes: 4 * 1024 * 1024,
            })
            .build();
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

        let mut read_samples = Vec::with_capacity(400);
        let mut prepare_samples = Vec::with_capacity(400);
        let lines = [
            "\x1b[36m[INFO]\x1b[0m frame A abcdefghijklmnopqrstuvwxyz 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n",
            "\x1b[33m[WARN]\x1b[0m frame B 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n",
        ];
        for i in 0..500 {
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

            if i >= 100 {
                read_samples.push(read_ns);
                prepare_samples.push(prep_ns);
            }
        }
        read_samples.sort_unstable();
        prepare_samples.sort_unstable();
        let n = read_samples.len();
        println!(
            "SUITE scroll_read_update grid={rows}x{cols} samples={n} median_us={:.3} p95_us={:.3}",
            read_samples[n / 2] as f64 / 1e3,
            read_samples[(n * 95) / 100] as f64 / 1e3
        );
        println!(
            "SUITE scroll_gpu_prepare grid={rows}x{cols} samples={n} median_us={:.3} p95_us={:.3}",
            prepare_samples[n / 2] as f64 / 1e3,
            prepare_samples[(n * 95) / 100] as f64 / 1e3
        );
    }
    Ok(())
}

fn suite_memory() {
    let cell_size = std::mem::size_of::<Cell>();
    println!("SUITE memory size_of_cell={cell_size}");
    for (history, cols) in [(4000usize, 80usize), (16000usize, 160usize)] {
        let total_rows = history + 24;
        let bytes = total_rows * cols * cell_size;
        println!(
            "SUITE memory grid={total_rows}x{cols} cells_bytes={bytes} cells_mb={:.2}",
            bytes as f64 / (1024.0 * 1024.0)
        );
    }
}

fn suite() -> anyhow::Result<()> {
    suite_ingest();
    suite_scroll_frame()?;
    suite_memory();
    Ok(())
}

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("engine") => engine(),
        Some("sequence") => sequence(
            std::env::args()
                .nth(2)
                .unwrap_or_else(|| "24".into())
                .parse()?,
        )?,
        Some("suite") => suite()?,
        _ => anyhow::bail!("usage: hot_path_timing engine | sequence ROWS | suite"),
    }
    Ok(())
}
