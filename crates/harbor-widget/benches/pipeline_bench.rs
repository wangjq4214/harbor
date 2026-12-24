mod trees;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use harbor_widget::__bench;
use trees::{BenchHarness, Topology, make_diff_inputs};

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

criterion_group!(benches, bench_topologies);
criterion_main!(benches);
