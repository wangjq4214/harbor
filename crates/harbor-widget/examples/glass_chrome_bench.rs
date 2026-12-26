//! Local hardware GPU & WARP benchmark for Issue #248 ([N14]).
//!
//! Compares opaque/Acrylic-equivalent baseline chrome against floating liquid-glass
//! overlays and simulated persistent whole-chrome `BackdropFilter` regions using
//! Harbor's native `GlassAppearance` material parameters (`BackdropMaterial`,
//! `EdgeRefraction`, `BackdropFilter`).
//!
//! This example is intentionally standalone and NOT wired into CI PR comments,
//! because hosted runners lack a physical GPU, interactive DWM, and displays.

use harbor_widget::layout::{Insets, Point, Size};
use harbor_widget::renderer::{FrameTarget, Viewport};
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::{Color, ExternalDrawGpu};
use harbor_widget::widgets::{Column, Row, Stack};
use harbor_widget::{
    Align, Alignment2D, BackdropFilter, BackdropMaterial, BackdropRim, BackdropTone, Border,
    BorderRadius, BoxDecoration, ClipBehavior, DecoratedBox, EdgeRefraction, GradientStop,
    LinearGradient, Padding, Paint, PositionAlignment, SizedBox,
};
use std::time::Instant;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const DEFAULT_WARMUP_FRAMES: usize = 10;
const DEFAULT_TIMED_FRAMES: usize = 60;
const BLUR_SIGMA: f32 = 8.0;
const FROST_SIGMA: f32 = 21.8;
const FROST_MIX: f32 = -0.25;
const BYTES_PER_PIXEL: u64 = 4;

#[derive(Clone, Copy)]
enum AdapterMode {
    Hardware,
    Warp,
}

#[derive(Clone, Copy)]
enum Scenario {
    OpaqueBaseline,
    OverlaySingle,
    OverlayDual,
    WholeChromeSim,
}

impl Scenario {
    fn as_str(self) -> &'static str {
        match self {
            Self::OpaqueBaseline => "opaque_baseline",
            Self::OverlaySingle => "overlay_single",
            Self::OverlayDual => "overlay_dual",
            Self::WholeChromeSim => "whole_chrome_sim",
        }
    }
}

#[derive(Clone, Copy)]
struct ViewportCase {
    label: &'static str,
    logical_w: u32,
    logical_h: u32,
    scale: f32,
}

const VIEWPORTS: [ViewportCase; 3] = [
    ViewportCase {
        label: "1280x800@1.0x",
        logical_w: 1280,
        logical_h: 800,
        scale: 1.0,
    },
    ViewportCase {
        label: "1920x1080@1.5x",
        logical_w: 1920,
        logical_h: 1080,
        scale: 1.5,
    },
    ViewportCase {
        label: "2560x1440@2.0x",
        logical_w: 2560,
        logical_h: 1440,
        scale: 2.0,
    },
];

struct Args {
    mode: AdapterMode,
    warmup: usize,
    frames: usize,
    viewport_filter: Option<String>,
}

fn parse_args() -> Args {
    let mut mode = AdapterMode::Hardware;
    let mut warmup = DEFAULT_WARMUP_FRAMES;
    let mut frames = DEFAULT_TIMED_FRAMES;
    let mut viewport_filter = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--adapter" => match args.next().as_deref() {
                Some("hardware") => mode = AdapterMode::Hardware,
                Some("warp") => mode = AdapterMode::Warp,
                other => {
                    eprintln!("unexpected --adapter value: {other:?}; expected hardware|warp");
                    std::process::exit(2);
                }
            },
            "--warmup" => {
                warmup = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("expected integer for --warmup");
            }
            "--frames" => {
                frames = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|&v: &usize| v > 0)
                    .expect("expected positive integer for --frames");
            }
            "--viewport" => {
                viewport_filter = Some(args.next().expect("expected label for --viewport"));
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    Args {
        mode,
        warmup,
        frames,
        viewport_filter,
    }
}

fn create_device(mode: AdapterMode) -> (wgpu::Device, wgpu::Queue, wgpu::AdapterInfo) {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(desc);
    let force_fallback_adapter = matches!(mode, AdapterMode::Warp);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .expect("requested DX12 adapter must be available");
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .expect("failed to create wgpu device");
    (device, queue, info)
}

/// Mirrors Harbor's default `GlassAppearance` material parameters in `harbor-app-ui`.
fn native_liquid_glass_material() -> BackdropMaterial {
    BackdropMaterial::new(
        FROST_SIGMA,
        FROST_MIX,
        BackdropTone {
            offset: 0.105 * 0.35,
            slope: 1.0 + (0.83 - 1.0) * 0.35,
            quadratic: -0.2091 * 0.35,
            saturation: 1.0648,
        },
        BackdropRim {
            highlight: 0.30,
            shade: 0.22,
        },
    )
    .expect("valid BackdropMaterial")
}

fn glass_panel(w: f32, h: f32, radius: f32) -> BackdropFilter {
    let surface = LinearGradient::new(
        Point::ZERO,
        Point::new(0.0, 1.0),
        &[
            GradientStop::new(
                0.0,
                Color {
                    a: 0.06,
                    ..Color::BLACK
                },
            ),
            GradientStop::new(
                0.48,
                Color {
                    a: 0.10,
                    ..Color::BLACK
                },
            ),
            GradientStop::new(
                1.0,
                Color {
                    a: 0.08,
                    ..Color::BLACK
                },
            ),
        ],
    )
    .unwrap();
    let br = BorderRadius::all(radius).unwrap();
    BackdropFilter::new(BLUR_SIGMA)
        .unwrap()
        .edge_refraction(EdgeRefraction::new(12.0, 10.0).unwrap())
        .border_radius(br)
        .material(Some(native_liquid_glass_material()))
        .child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::from(surface))
                    .unwrap()
                    .border(Border::all(Color::TRANSPARENT, 0.0).unwrap())
                    .border_radius(br),
            )
            .clip_behavior(ClipBehavior::AntiAlias)
            .child(SizedBox::new(Size::new(w, h)).unwrap()),
        )
}

fn opaque_panel(w: f32, h: f32, radius: f32, color: Color) -> DecoratedBox {
    let br = BorderRadius::all(radius).unwrap();
    DecoratedBox::new(
        BoxDecoration::new()
            .try_color(color)
            .unwrap()
            .border(
                Border::all(
                    Color {
                        r: 0.26,
                        g: 0.30,
                        b: 0.38,
                        a: 1.0,
                    },
                    1.0,
                )
                .unwrap(),
            )
            .border_radius(br),
    )
    .clip_behavior(ClipBehavior::AntiAlias)
    .child(SizedBox::new(Size::new(w, h)).unwrap())
}

/// Synthetic 4-pane high-contrast terminal-like backdrop that shifts colors/bands
/// on live frames to defeat static-cache shortcuts.
fn build_terminal_backdrop(w: f32, h: f32, tick: usize) -> Stack {
    let phase = (tick % 8) as f32 / 8.0;
    let c0 = Color {
        r: 0.07 + 0.08 * phase,
        g: 0.10 + 0.12 * (1.0 - phase),
        b: 0.16 + 0.14 * phase,
        a: 1.0,
    };
    let c1 = Color {
        r: 0.14 + 0.18 * (1.0 - phase),
        g: 0.18 + 0.10 * phase,
        b: 0.12 + 0.20 * (1.0 - phase),
        a: 1.0,
    };
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let mut stack = Stack::new().push_child(
        Column::new()
            .push_child(
                Row::new()
                    .push_child(
                        SizedBox::new(Size::new(half_w, half_h))
                            .unwrap()
                            .background(c0)
                            .unwrap(),
                    )
                    .push_child(
                        SizedBox::new(Size::new(half_w, half_h))
                            .unwrap()
                            .background(c1)
                            .unwrap(),
                    ),
            )
            .push_child(
                Row::new()
                    .push_child(
                        SizedBox::new(Size::new(half_w, half_h))
                            .unwrap()
                            .background(c1)
                            .unwrap(),
                    )
                    .push_child(
                        SizedBox::new(Size::new(half_w, half_h))
                            .unwrap()
                            .background(c0)
                            .unwrap(),
                    ),
            ),
    );
    // High-contrast synthetic glyph-like bars across all 4 panes.
    let bar_count = 16usize;
    let step_y = (h - 40.0) / bar_count as f32;
    for i in 0..bar_count {
        let y = 20.0 + i as f32 * step_y;
        let x = 24.0 + (((i + tick) % 6) as f32) * 32.0;
        let bw = (w * 0.36).min(380.0);
        let color = if (i + tick).is_multiple_of(3) {
            Color {
                r: 0.35,
                g: 0.85,
                b: 0.72,
                a: 1.0,
            }
        } else if (i + tick) % 3 == 1 {
            Color {
                r: 0.92,
                g: 0.72,
                b: 0.32,
                a: 1.0,
            }
        } else {
            Color {
                r: 0.86,
                g: 0.89,
                b: 0.95,
                a: 1.0,
            }
        };
        stack = stack.push_child(
            Padding::new(Insets {
                top: y,
                left: x,
                right: 0.0,
                bottom: 0.0,
            })
            .unwrap()
            .child(
                SizedBox::new(Size::new(bw, 6.0))
                    .unwrap()
                    .background(color)
                    .unwrap(),
            ),
        );
    }
    stack
}

fn estimated_backdrop_bytes(vp: ViewportCase, scenario: Scenario) -> (usize, u64) {
    // Matches `BackdropRenderer::prepare` in crates/harbor-widget/src/renderer/backdrop.rs:
    // - 0 filters => 0 bytes.
    // - >=1 filters => 1 full-viewport target + 4 crop-sized textures per filter
    //   (snapshot, horizontal blur, frost fill_h, frost fill_v) when fill_sigma>0 & fill_mix!=0.
    //   Crop uses a blur pad of ceil(3 * max(BLUR_SIGMA, FROST_SIGMA)) logical px clamped to viewport.
    let w = vp.logical_w as f32;
    let h = vp.logical_h as f32;
    let rects: Vec<(f32, f32)> = match scenario {
        Scenario::OpaqueBaseline => vec![],
        Scenario::OverlaySingle => vec![(560.0_f32.min(w - 40.0), 340.0_f32.min(h - 60.0))],
        Scenario::OverlayDual => vec![
            (560.0_f32.min(w - 40.0), 340.0_f32.min(h - 60.0)),
            (340.0_f32.min(w - 40.0), 76.0),
        ],
        Scenario::WholeChromeSim => vec![
            (560.0_f32.min(w - 40.0), 340.0_f32.min(h - 60.0)),
            (w, 38.0),       // top tab rail
            (w, 26.0),       // bottom status bar
            (w * 0.5, 24.0), // pane 0 header
            (w * 0.5, 24.0), // pane 1 header
            (w * 0.5, 24.0), // pane 2 header
            (w * 0.5, 24.0), // pane 3 header
        ],
    };
    if rects.is_empty() {
        return (0, 0);
    }
    let phys_w = (w * vp.scale).round() as u64;
    let phys_h = (h * vp.scale).round() as u64;
    let full_target = phys_w * phys_h * BYTES_PER_PIXEL;
    // BackdropRenderer computes filter crop from physical rect + margin (bounded by viewport).
    let mut total = full_target;
    let pad = (FROST_SIGMA * 3.0).ceil();
    for (rw, rh) in &rects {
        let cw = ((rw + 2.0 * pad).min(w) * vp.scale).round() as u64;
        let ch = ((rh + 2.0 * pad).min(h) * vp.scale).round() as u64;
        total += 4 * cw * ch * BYTES_PER_PIXEL;
    }
    (rects.len(), total)
}

fn build_scene(vp: ViewportCase, scenario: Scenario, tick: usize) -> Stack {
    let w = vp.logical_w as f32;
    let h = vp.logical_h as f32;
    let palette_w = 560.0_f32.min(w - 40.0);
    let palette_h = 340.0_f32.min(h - 60.0);
    let notif_w = 340.0_f32.min(w - 40.0);
    let notif_h = 76.0_f32;
    let opaque_chrome = Color {
        r: 0.10,
        g: 0.12,
        b: 0.16,
        a: 1.0,
    };
    let opaque_overlay = Color {
        r: 0.13,
        g: 0.15,
        b: 0.20,
        a: 1.0,
    };

    let mut root = build_terminal_backdrop(w, h, tick);

    match scenario {
        Scenario::OpaqueBaseline => {
            root = root
                .push_child(opaque_panel(w, 38.0, 0.0, opaque_chrome))
                .push_child(
                    Align::new(Alignment2D::new(
                        PositionAlignment::Start,
                        PositionAlignment::End,
                    ))
                    .child(opaque_panel(w, 26.0, 0.0, opaque_chrome)),
                )
                .push_child(Align::new(Alignment2D::CENTER).child(opaque_panel(
                    palette_w,
                    palette_h,
                    12.0,
                    opaque_overlay,
                )));
        }
        Scenario::OverlaySingle => {
            root = root
                .push_child(opaque_panel(w, 38.0, 0.0, opaque_chrome))
                .push_child(
                    Align::new(Alignment2D::new(
                        PositionAlignment::Start,
                        PositionAlignment::End,
                    ))
                    .child(opaque_panel(w, 26.0, 0.0, opaque_chrome)),
                )
                .push_child(
                    Align::new(Alignment2D::CENTER).child(glass_panel(palette_w, palette_h, 12.0)),
                );
        }
        Scenario::OverlayDual => {
            root = root
                .push_child(opaque_panel(w, 38.0, 0.0, opaque_chrome))
                .push_child(
                    Align::new(Alignment2D::new(
                        PositionAlignment::Start,
                        PositionAlignment::End,
                    ))
                    .child(opaque_panel(w, 26.0, 0.0, opaque_chrome)),
                )
                .push_child(
                    Align::new(Alignment2D::CENTER).child(glass_panel(palette_w, palette_h, 12.0)),
                )
                .push_child(
                    Align::new(Alignment2D::BOTTOM_RIGHT).child(
                        Padding::all(16.0)
                            .unwrap()
                            .child(glass_panel(notif_w, notif_h, 12.0)),
                    ),
                );
        }
        Scenario::WholeChromeSim => {
            let half_w = w * 0.5;
            let half_h = h * 0.5;
            // Persistent chrome glass: top tab rail, bottom status bar, 4 pane headers.
            root = root
                .push_child(glass_panel(w, 38.0, 0.0))
                .push_child(
                    Align::new(Alignment2D::new(
                        PositionAlignment::Start,
                        PositionAlignment::End,
                    ))
                    .child(glass_panel(w, 26.0, 0.0)),
                )
                .push_child(
                    Padding::new(Insets {
                        top: 38.0,
                        left: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .unwrap()
                    .child(glass_panel(half_w, 24.0, 0.0)),
                )
                .push_child(
                    Padding::new(Insets {
                        top: 38.0,
                        left: half_w,
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .unwrap()
                    .child(glass_panel(half_w, 24.0, 0.0)),
                )
                .push_child(
                    Padding::new(Insets {
                        top: half_h,
                        left: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .unwrap()
                    .child(glass_panel(half_w, 24.0, 0.0)),
                )
                .push_child(
                    Padding::new(Insets {
                        top: half_h,
                        left: half_w,
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .unwrap()
                    .child(glass_panel(half_w, 24.0, 0.0)),
                )
                .push_child(
                    Align::new(Alignment2D::CENTER).child(glass_panel(palette_w, palette_h, 12.0)),
                );
        }
    }

    // Sharp foreground readability marker centered over the overlay.
    root.push_child(
        Align::new(Alignment2D::CENTER).child(
            SizedBox::new(Size::new(64.0, 12.0))
                .unwrap()
                .background(Color::WHITE)
                .unwrap(),
        ),
    )
}

fn encode_and_wait(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    runtime: &mut Runtime,
    target: &wgpu::Texture,
    view: &wgpu::TextureView,
    viewport: &Viewport,
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("glass_chrome_bench"),
    });
    runtime.encode_frame(
        ExternalDrawGpu::new(device, queue, FORMAT),
        &mut encoder,
        FrameTarget {
            view,
            clear_color: wgpu::Color::BLACK,
            copy_source: Some(target),
        },
        viewport.clone(),
        true,
    );
    queue.submit([encoder.finish()]);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("GPU poll failed");
}

fn percentile_sorted(samples: &[f64], p: f64) -> f64 {
    let idx = ((samples.len() as f64 * p).ceil() as usize)
        .saturating_sub(1)
        .min(samples.len() - 1);
    samples[idx]
}

fn main() {
    let args = parse_args();
    let mode = args.mode;
    let (device, queue, info) = create_device(mode);
    println!(
        "ADAPTER mode={} name=\"{}\" backend={:?} device_type={:?} driver=\"{}\" driver_info=\"{}\"",
        match mode {
            AdapterMode::Hardware => "hardware",
            AdapterMode::Warp => "warp",
        },
        info.name,
        info.backend,
        info.device_type,
        info.driver,
        info.driver_info
    );

    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, FORMAT);

    println!(
        "| Viewport | Background | Scenario | Passes | Actual Offscreen VRAM | Median (ms) | p95 (ms) | Max (ms) | Delta vs Opaque |"
    );
    println!("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |");

    for vp in VIEWPORTS {
        if let Some(filter) = args.viewport_filter.as_deref()
            && vp.label != filter
        {
            continue;
        }
        let phys_w = (vp.logical_w as f32 * vp.scale).round() as u32;
        let phys_h = (vp.logical_h as f32 * vp.scale).round() as u32;
        let viewport = Viewport::new(phys_w, phys_h, vp.scale);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glass_chrome_bench_target"),
            size: wgpu::Extent3d {
                width: phys_w,
                height: phys_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        runtime.set_viewport(viewport.clone());

        for live in [false, true] {
            let mut opaque_median = None;
            for scenario in [
                Scenario::OpaqueBaseline,
                Scenario::OverlaySingle,
                Scenario::OverlayDual,
                Scenario::WholeChromeSim,
            ] {
                if !live {
                    runtime.set_root(build_scene(vp, scenario, 0));
                    runtime.update(Instant::now());
                }
                for i in 0..args.warmup {
                    if live {
                        runtime.set_root(build_scene(vp, scenario, i));
                        runtime.update(Instant::now());
                    }
                    encode_and_wait(&device, &queue, &mut runtime, &target, &view, &viewport);
                }
                let mut samples_ms = Vec::with_capacity(args.frames);
                for i in 0..args.frames {
                    let start = Instant::now();
                    if live {
                        runtime.set_root(build_scene(vp, scenario, args.warmup + i));
                        runtime.update(Instant::now());
                    }
                    encode_and_wait(&device, &queue, &mut runtime, &target, &view, &viewport);
                    samples_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                }
                samples_ms.sort_by(|a, b| a.total_cmp(b));
                let med = percentile_sorted(&samples_ms, 0.50);
                let p95 = percentile_sorted(&samples_ms, 0.95);
                let max = *samples_ms.last().unwrap();
                if matches!(scenario, Scenario::OpaqueBaseline) {
                    opaque_median = Some(med);
                }
                let delta_str = match opaque_median {
                    Some(_) if matches!(scenario, Scenario::OpaqueBaseline) => {
                        "baseline".to_string()
                    }
                    Some(base) => format!(
                        "{:+.3} ms ({:+.1}%)",
                        med - base,
                        (med / base - 1.0) * 100.0
                    ),
                    None => "—".to_string(),
                };
                let (passes, _est_bytes) = estimated_backdrop_bytes(vp, scenario);
                let actual_bytes = harbor_widget::__bench::offscreen_vram_bytes(&runtime);
                println!(
                    "| {} | {} | {} | {} | {:.2} MiB | {:.3} | {:.3} | {:.3} | {} |",
                    vp.label,
                    if live { "live" } else { "static" },
                    scenario.as_str(),
                    passes,
                    actual_bytes as f64 / (1024.0 * 1024.0),
                    med,
                    p95,
                    max,
                    delta_str
                );
            }
        }
    }

    // Readability & opaque fallback sanity check (pixel readback at 1280x800@1.0x).
    let vp = VIEWPORTS[0];
    let viewport = Viewport::new(vp.logical_w, vp.logical_h, vp.scale);
    let bytes_per_row = (vp.logical_w * 4).div_ceil(256) * 256;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("readability_target"),
        size: wgpu::Extent3d {
            width: vp.logical_w,
            height: vp.logical_h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readability_readback"),
        size: u64::from(bytes_per_row) * u64::from(vp.logical_h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let view = target.create_view(&Default::default());
    runtime.set_viewport(viewport.clone());
    runtime.set_root(build_scene(vp, Scenario::WholeChromeSim, 2));
    runtime.update(Instant::now());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("readability_encode"),
    });
    runtime.encode_frame(
        ExternalDrawGpu::new(&device, &queue, FORMAT),
        &mut encoder,
        FrameTarget {
            view: &view,
            clear_color: wgpu::Color::BLACK,
            copy_source: Some(&target),
        },
        viewport.clone(),
        true,
    );
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(vp.logical_h),
            },
        },
        wgpu::Extent3d {
            width: vp.logical_w,
            height: vp.logical_h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |res| res.expect("map readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    let cx = (vp.logical_w / 2) as usize;
    let cy = (vp.logical_h / 2) as usize;
    let off = cy * bytes_per_row as usize + cx * 4;
    let fg = [data[off], data[off + 1], data[off + 2], data[off + 3]];
    // Sample glass edge region above center marker (inside overlay) to confirm refraction/blur runs.
    let gx = cx;
    let gy = (vp.logical_h / 2 - 140) as usize;
    let goff = gy * bytes_per_row as usize + gx * 4;
    let glass_sample = [data[goff], data[goff + 1], data[goff + 2], data[goff + 3]];
    drop(data);
    readback.unmap();
    let sharp_ok = fg == [255, 255, 255, 255];

    // Confirm opaque fallback renders cleanly with 0 BackdropFilter passes.
    runtime.set_root(build_scene(vp, Scenario::OpaqueBaseline, 2));
    runtime.update(Instant::now());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("opaque_readback_encode"),
    });
    runtime.encode_frame(
        ExternalDrawGpu::new(&device, &queue, FORMAT),
        &mut encoder,
        FrameTarget {
            view: &view,
            clear_color: wgpu::Color::BLACK,
            copy_source: Some(&target),
        },
        viewport,
        true,
    );
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(vp.logical_h),
            },
        },
        wgpu::Extent3d {
            width: vp.logical_w,
            height: vp.logical_h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |res| res.expect("map readback"));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range().unwrap();
    let opaque_sample = [data[goff], data[goff + 1], data[goff + 2], data[goff + 3]];
    drop(data);
    readback.unmap();
    let fallback_distinct = opaque_sample != glass_sample;
    println!(
        "READABILITY foreground_center_bgra={fg:?} sharp_white_exact={sharp_ok} glass_sample_bgra={glass_sample:?} opaque_sample_bgra={opaque_sample:?} fallback_distinct={fallback_distinct}"
    );
    assert!(
        sharp_ok,
        "foreground marker over glass must remain sharp pure white"
    );
    assert!(
        fallback_distinct,
        "glass overlay must differ from opaque fallback"
    );
}
