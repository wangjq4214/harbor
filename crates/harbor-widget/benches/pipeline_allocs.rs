mod trees;

use harbor_widget::__bench;
use trees::{BenchHarness, Topology, make_diff_inputs};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

const ITERS: u64 = 10;

fn measure_allocs(label: &str, mut f: impl FnMut()) {
    // Warm up caches/capacities once before counting.
    f();
    let before = dhat::HeapStats::get();
    for _ in 0..ITERS {
        f();
    }
    let after = dhat::HeapStats::get();
    let blocks = after.total_blocks.saturating_sub(before.total_blocks) / ITERS;
    let bytes = after.total_bytes.saturating_sub(before.total_bytes) / ITERS;
    println!("| {label} | {blocks} | {bytes} |");
}

fn main() {
    let _profiler = dhat::Profiler::builder().testing().build();
    println!("| Scenario | Allocs / iter (blocks) | Allocated / iter (bytes) |");
    println!("| --- | ---: | ---: |");

    for topology in Topology::ALL {
        let name = topology.name();

        let mut signal_harness = BenchHarness::new(topology);
        measure_allocs(&format!("{name}/update_signal"), || {
            signal_harness.step_signal();
        });

        let mut resize_harness = BenchHarness::new(topology);
        measure_allocs(&format!("{name}/update_resize"), || {
            resize_harness.step_resize();
        });

        let mut hover_harness = BenchHarness::new(topology);
        measure_allocs(&format!("{name}/update_hover"), || {
            hover_harness.step_hover();
        });

        let mut reconcile_harness = BenchHarness::new(topology);
        measure_allocs(&format!("{name}/stage_reconcile"), || {
            __bench::reconcile_only(&mut reconcile_harness.runtime);
        });

        let mut layout_harness = BenchHarness::new(topology);
        measure_allocs(&format!("{name}/stage_layout"), || {
            __bench::layout_only(&mut layout_harness.runtime);
        });

        let mut paint_harness = BenchHarness::new(topology);
        measure_allocs(&format!("{name}/stage_paint"), || {
            let items = __bench::paint_only(&mut paint_harness.runtime);
            std::hint::black_box(items);
        });

        let mut diff_harness = BenchHarness::new(topology);
        let items = diff_harness.snapshot_scene();
        let (mut graph, unchanged, one_modified, initial_delta, second_delta) =
            make_diff_inputs(&items);
        measure_allocs(&format!("{name}/stage_scene_diff_unchanged"), || {
            let input = unchanged.clone();
            std::hint::black_box(graph.diff(input));
        });
        measure_allocs(&format!("{name}/stage_scene_diff_one_modified"), || {
            let input = one_modified.clone();
            std::hint::black_box(graph.diff(input));
        });
        measure_allocs(&format!("{name}/stage_scene_coalesce"), || {
            let a = initial_delta.clone();
            let b = second_delta.clone();
            std::hint::black_box(__bench::scene_coalesce(a, b));
        });
    }
}
