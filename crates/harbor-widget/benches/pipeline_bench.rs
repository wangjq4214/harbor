mod trees;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use harbor_widget::__bench;
use std::time::Instant;
use trees::{BenchHarness, ExternalBenchHarness, Topology, make_diff_inputs};

fn bench_topologies(c: &mut Criterion) {
    for topology in Topology::ALL {
        let mut group = c.benchmark_group(topology.name());

        let mut signal_harness = BenchHarness::new(topology);
        group.bench_function("update_signal", |b| {
            b.iter(|| {
                signal_harness.step_signal();
            });
        });

        let mut resize_harness = BenchHarness::new(topology);
        group.bench_function("update_resize", |b| {
            b.iter(|| {
                resize_harness.step_resize();
            });
        });

        let mut hover_harness = BenchHarness::new(topology);
        group.bench_function("update_hover", |b| {
            b.iter(|| {
                hover_harness.step_hover();
            });
        });

        let mut reconcile_harness = BenchHarness::new(topology);
        group.bench_function("stage_reconcile", |b| {
            b.iter(|| {
                __bench::reconcile_only(&mut reconcile_harness.runtime);
            });
        });

        let mut layout_harness = BenchHarness::new(topology);
        group.bench_function("stage_layout", |b| {
            b.iter(|| {
                __bench::layout_only(&mut layout_harness.runtime);
            });
        });

        let mut paint_harness = BenchHarness::new(topology);
        group.bench_function("stage_paint", |b| {
            b.iter(|| {
                black_box(__bench::paint_only(&mut paint_harness.runtime));
            });
        });

        let mut diff_harness = BenchHarness::new(topology);
        let items = diff_harness.snapshot_scene();
        let (mut graph, unchanged, one_modified, initial_delta, second_delta) =
            make_diff_inputs(&items);

        group.bench_function("stage_scene_diff_unchanged", |b| {
            b.iter(|| {
                black_box(graph.diff(unchanged.clone()));
            });
        });

        group.bench_function("stage_scene_diff_one_modified", |b| {
            b.iter(|| {
                black_box(graph.diff(one_modified.clone()));
            });
        });

        group.bench_function("stage_scene_coalesce", |b| {
            b.iter(|| {
                black_box(__bench::scene_coalesce(
                    initial_delta.clone(),
                    second_delta.clone(),
                ));
            });
        });

        group.finish();
    }
}

fn create_warp_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: true,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .ok()?;
    pollster::block_on(adapter.request_device(&Default::default())).ok()
}

fn bench_p0_terminal_hot_path(c: &mut Criterion) {
    let mut group = c.benchmark_group("p0_terminal_hot_path");

    let mut ext_1x = ExternalBenchHarness::new();
    let now = Instant::now();
    group.bench_function("external_output_1x", |b| {
        b.iter(|| {
            ext_1x.mark_external_dirty();
            black_box(ext_1x.runtime.notify_external_surface(now));
        });
    });

    let mut ext_10x = ExternalBenchHarness::new();
    group.bench_function("external_output_burst_10x", |b| {
        b.iter(|| {
            for _ in 0..10 {
                ext_10x.mark_external_dirty();
                black_box(ext_10x.runtime.notify_external_surface(now));
            }
        });
    });

    if let Some((device, queue)) = create_warp_device() {
        let mut harness = BenchHarness::new(Topology::WorkspaceChrome);
        harness
            .runtime
            .init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
        if harness
            .runtime
            .init_text_renderer(&device, &queue, wgpu::TextureFormat::Bgra8Unorm)
            .is_ok()
        {
            harness.runtime.update(now);
            harness.runtime.prepare_text(&queue);
            group.bench_function("prepare_text_steady_state", |b| {
                b.iter(|| {
                    harness.runtime.prepare_text(black_box(&queue));
                });
            });
        }
    }

    group.finish();
}

criterion_group!(benches, bench_topologies, bench_p0_terminal_hot_path);
criterion_main!(benches);
