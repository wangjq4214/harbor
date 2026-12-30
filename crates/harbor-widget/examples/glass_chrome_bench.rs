//! Local hardware GPU & WARP benchmark for ADR 0147 (Overlay-Only Liquid Glass).
//!
//! Compares opaque/Acrylic-equivalent flat docked chrome (`0` glass passes, `0` VRAM)
//! against transient floating Liquid Glass overlays and concurrent `floating_overlays_sim`
//! (flat docked rail + floating rail overlay + two multi-pane `GlassGroup` control islands,
//! Command Palette with `ProgressiveBlur`, and Notification overlay) against ADR 0147's
//! soft targets (`<= 2.5 ms` p95 added GPU frame time and `<= 64 MiB` offscreen VRAM at
//! `2560x1440@2.0x` live).
//!
//! This example is intentionally standalone and NOT wired into CI PR comments,
//! because hosted runners lack a physical GPU, interactive DWM, and displays.

use harbor_widget::layout::{Insets, Size};
use harbor_widget::renderer::{FrameTarget, Viewport};
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::primitive::{Color, ExternalDrawGpu};
use harbor_widget::widgets::{Column, Row, Stack};
use harbor_widget::{
    Align, Alignment2D, BackdropFilter, Border, BorderRadius, BoxDecoration, ClipBehavior,
    DecoratedBox, GlassGroup, GlassStyle, Padding, PositionAlignment, ProgressiveBlur, SizedBox,
};
use std::time::Instant;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const DEFAULT_WARMUP_FRAMES: usize = 10;
const DEFAULT_TIMED_FRAMES: usize = 60;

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
    FloatingOverlaysSim,
}

impl Scenario {
    fn as_str(self) -> &'static str {
        match self {
            Self::OpaqueBaseline => "opaque_baseline",
            Self::OverlaySingle => "overlay_single",
            Self::OverlayDual => "overlay_dual",
            Self::FloatingOverlaysSim => "floating_overlays_sim",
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
    format: wgpu::TextureFormat,
}

fn parse_args() -> Args {
    let mut mode = AdapterMode::Hardware;
    let mut warmup = DEFAULT_WARMUP_FRAMES;
    let mut frames = DEFAULT_TIMED_FRAMES;
    let mut viewport_filter = None;
    let mut format = FORMAT;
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
            "--srgb" => {
                format = wgpu::TextureFormat::Bgra8UnormSrgb;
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
        format,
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

fn glass_panel(w: f32, h: f32, radius: f32) -> BackdropFilter {
    let br = BorderRadius::all(radius).unwrap();
    BackdropFilter::glass(GlassStyle::regular().dark(true))
        .border_radius(br)
        .child(SizedBox::new(Size::new(w, h)).unwrap())
}

fn glass_palette_with_progressive_blur(w: f32, h: f32, radius: f32) -> BackdropFilter {
    let br = BorderRadius::all(radius).unwrap();
    BackdropFilter::glass(GlassStyle::regular().dark(true))
        .border_radius(br)
        .child(
            ProgressiveBlur::vertical(24.0, 24.0)
                .unwrap()
                .border_radius(br)
                .child(SizedBox::new(Size::new(w, h)).unwrap()),
        )
}

fn pane_control_island(x: f32, y: f32) -> Padding {
    Padding::new(Insets {
        top: y,
        left: x,
        right: 0.0,
        bottom: 0.0,
    })
    .unwrap()
    .child(
        GlassGroup::new(GlassStyle::regular().dark(true))
            .melt(12.0)
            .unwrap()
            .child(
                Row::new()
                    .push_child(glass_panel(32.0, 28.0, 8.0))
                    .push_child(SizedBox::new(Size::new(4.0, 1.0)).unwrap())
                    .push_child(glass_panel(32.0, 28.0, 8.0)),
            ),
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

fn scenario_glass_passes(scenario: Scenario) -> usize {
    match scenario {
        // Flat docked Tab Rail + opaque overlays emit 0 glass/progressive-blur passes.
        Scenario::OpaqueBaseline => 0,
        Scenario::OverlaySingle => 1,
        Scenario::OverlayDual => 2,
        // Floating rail overlay (1) + two merged GlassGroup pane islands (2) +
        // palette glass (1) + palette ProgressiveBlur (1) + notification glass (1).
        Scenario::FloatingOverlaysSim => 6,
    }
}

fn build_scene(vp: ViewportCase, scenario: Scenario, tick: usize) -> Stack {
    let w = vp.logical_w as f32;
    let h = vp.logical_h as f32;
    let rail_w = 220.0_f32.min(w * 0.25);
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

    // Docked Tab Rail and status bar stay clean flat chrome (0 glass, 0 VRAM) in all scenarios.
    root = root
        .push_child(opaque_panel(rail_w, h, 0.0, opaque_chrome))
        .push_child(
            Align::new(Alignment2D::new(
                PositionAlignment::Start,
                PositionAlignment::End,
            ))
            .child(opaque_panel(w, 26.0, 0.0, opaque_chrome)),
        );

    match scenario {
        Scenario::OpaqueBaseline => {
            root = root.push_child(Align::new(Alignment2D::CENTER).child(opaque_panel(
                palette_w,
                palette_h,
                12.0,
                opaque_overlay,
            )));
        }
        Scenario::OverlaySingle => {
            root = root.push_child(
                Align::new(Alignment2D::CENTER).child(glass_panel(palette_w, palette_h, 12.0)),
            );
        }
        Scenario::OverlayDual => {
            root = root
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
        Scenario::FloatingOverlaysSim => {
            let flyout_h = 320.0_f32.min(h - 80.0);
            let pane0_island_x = (rail_w + (w - rail_w) * 0.5 - 84.0).max(rail_w + 12.0);
            let pane1_island_x = (w - 84.0).max(rail_w + 96.0);
            root = root
                // Floating rail overlay (`CompactFlyout` / `HiddenPopover` equivalent).
                .push_child(
                    Padding::new(Insets {
                        top: 24.0,
                        left: rail_w + 8.0,
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .unwrap()
                    .child(glass_panel(240.0, flyout_h, 12.0)),
                )
                // Two multi-pane hover-expanded `GlassGroup` control islands.
                .push_child(pane_control_island(pane0_island_x, 12.0))
                .push_child(pane_control_island(pane1_island_x, 12.0))
                // Active Command Palette with directional `ProgressiveBlur`.
                .push_child(Align::new(Alignment2D::CENTER).child(
                    glass_palette_with_progressive_blur(palette_w, palette_h, 12.0),
                ))
                // Active bottom-right Notification overlay.
                .push_child(
                    Align::new(Alignment2D::BOTTOM_RIGHT).child(
                        Padding::all(16.0)
                            .unwrap()
                            .child(glass_panel(notif_w, notif_h, 12.0)),
                    ),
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
    format: wgpu::TextureFormat,
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("glass_chrome_bench"),
    });
    runtime.encode_frame(
        ExternalDrawGpu::new(device, queue, format),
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
    runtime.init_renderer(&device, args.format);

    println!("format={:?}", args.format);
    println!(
        "| Viewport | Background | Scenario | Passes | Actual Offscreen VRAM | Median (ms) | p95 (ms) | Max (ms) | Delta Median | Delta p95 |"
    );
    println!("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");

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
            format: args.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        runtime.set_viewport(viewport.clone());

        for live in [false, true] {
            let mut opaque_median = None;
            let mut opaque_p95 = None;
            for scenario in [
                Scenario::OpaqueBaseline,
                Scenario::OverlaySingle,
                Scenario::OverlayDual,
                Scenario::FloatingOverlaysSim,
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
                    encode_and_wait(
                        &device,
                        &queue,
                        &mut runtime,
                        &target,
                        &view,
                        &viewport,
                        args.format,
                    );
                }
                let mut samples_ms = Vec::with_capacity(args.frames);
                for i in 0..args.frames {
                    let start = Instant::now();
                    if live {
                        runtime.set_root(build_scene(vp, scenario, args.warmup + i));
                        runtime.update(Instant::now());
                    }
                    encode_and_wait(
                        &device,
                        &queue,
                        &mut runtime,
                        &target,
                        &view,
                        &viewport,
                        args.format,
                    );
                    samples_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                }
                samples_ms.sort_by(|a, b| a.total_cmp(b));
                let med = percentile_sorted(&samples_ms, 0.50);
                let p95 = percentile_sorted(&samples_ms, 0.95);
                let max = *samples_ms.last().unwrap();
                if matches!(scenario, Scenario::OpaqueBaseline) {
                    opaque_median = Some(med);
                    opaque_p95 = Some(p95);
                }
                let delta_med_str = match opaque_median {
                    Some(_) if matches!(scenario, Scenario::OpaqueBaseline) => {
                        "baseline".to_string()
                    }
                    Some(base) => format!(
                        "{:+.3} ms ({:+.1}%)",
                        med - base,
                        (med / base - 1.0) * 100.0
                    ),
                    None => "-".to_string(),
                };
                let delta_p95_str = match opaque_p95 {
                    Some(_) if matches!(scenario, Scenario::OpaqueBaseline) => {
                        "baseline".to_string()
                    }
                    Some(base) => format!(
                        "{:+.3} ms ({:+.1}%)",
                        p95 - base,
                        (p95 / base - 1.0) * 100.0
                    ),
                    None => "-".to_string(),
                };
                let passes = scenario_glass_passes(scenario);
                let actual_bytes = harbor_widget::__bench::offscreen_vram_bytes(&runtime);
                if matches!(scenario, Scenario::OpaqueBaseline) {
                    assert_eq!(
                        actual_bytes, 0,
                        "docked rail and opaque baseline must allocate 0 offscreen backdrop VRAM"
                    );
                }
                println!(
                    "| {} | {} | {} | {} | {:.2} MiB | {:.3} | {:.3} | {:.3} | {} | {} |",
                    vp.label,
                    if live { "live" } else { "static" },
                    scenario.as_str(),
                    passes,
                    actual_bytes as f64 / (1024.0 * 1024.0),
                    med,
                    p95,
                    max,
                    delta_med_str,
                    delta_p95_str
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
        format: args.format,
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
    runtime.set_root(build_scene(vp, Scenario::FloatingOverlaysSim, 2));
    runtime.update(Instant::now());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("readability_encode"),
    });
    runtime.encode_frame(
        ExternalDrawGpu::new(&device, &queue, args.format),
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

    // Confirm opaque fallback / flat docked rail renders cleanly with 0 BackdropFilter VRAM.
    runtime.set_root(build_scene(vp, Scenario::OpaqueBaseline, 2));
    runtime.update(Instant::now());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("opaque_readback_encode"),
    });
    runtime.encode_frame(
        ExternalDrawGpu::new(&device, &queue, args.format),
        &mut encoder,
        FrameTarget {
            view: &view,
            clear_color: wgpu::Color::BLACK,
            copy_source: Some(&target),
        },
        viewport,
        true,
    );
    let opaque_vram_bytes = harbor_widget::__bench::offscreen_vram_bytes(&runtime);
    assert_eq!(
        opaque_vram_bytes, 0,
        "opaque baseline / resting flat docked rail must allocate 0 backdrop VRAM"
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
        "READABILITY foreground_center_bgra={fg:?} sharp_white_exact={sharp_ok} glass_sample_bgra={glass_sample:?} opaque_sample_bgra={opaque_sample:?} fallback_distinct={fallback_distinct} opaque_vram_bytes={opaque_vram_bytes}"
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
