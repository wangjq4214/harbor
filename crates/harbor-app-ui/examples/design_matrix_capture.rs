//! Repeatable offscreen/WARP desktop-matrix screenshot capture utility for Issue #460.
//!
//! Run with:
//! ```powershell
//! $env:HARBOR_TEST_GPU = 'dx12-warp'
//! cargo run -p harbor-app-ui --example design_matrix_capture
//! ```
//! Output directory can be overridden via `HARBOR_MATRIX_OUT_DIR` (defaults to `target/design-matrix`).

#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use harbor_app::{
    overlay::confirmation::ConfirmationRequest,
    pane::layout::PaneLayout,
    tab_model::{
        CommandStatus, PaneBinding, PaneId, ProgramStatusKind, ProgressState, RailItem, SessionId,
        TabColorTag, TabGroupId, TabGroupSnapshot, TabId, TabSnapshot,
    },
    terminal_view::TerminalWidgetBridge,
    workspace::{RemotePanesSync, WorkspaceUiController},
};
use harbor_app_ui::workspace::tab_workspace;
use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
use harbor_widget::{
    ext::{ExternalDrawGpu, ExternalDrawId, FrameTarget, Viewport},
    prelude::{SplitAxis, SplitController},
    runtime::Runtime,
};

fn dummy_bridge(draw_id: u64) -> TerminalWidgetBridge {
    let (bridge, _handle) = TerminalWidgetBridge::new_remote(
        ExternalDrawId::new(draw_id),
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    bridge
}

fn realistic_fixture(logical_width: f64) -> WorkspaceUiController {
    let g1 = TabGroupId(10);
    let groups = vec![TabGroupSnapshot {
        id: g1,
        name: "Core Workspace · 项目核心".into(),
        default_directory: Some(r"D:\workspaces\harbor\crates\harbor-app-ui\src\appearance".into()),
        color_tag: Some(TabColorTag::Blue),
        collapsed: false,
        persistent: true,
    }];
    let tabs = vec![
        TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            title: "pwsh — D:\\workspaces\\harbor (release build)".into(),
            custom_title: Some("Main Shell · 主终端 🚀".into()),
            color_tag: Some(TabColorTag::Cyan),
            pinned: true,
            unread: false,
            draw_id: ExternalDrawId::new(1),
            working_directory: None,
            shell_integration: None,
            command_status: Some(CommandStatus::Finished(Some(0))),
            command_duration_ms: Some(1420),
            progress: ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            active: true,
            pane_count: 2,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
        },
        TabSnapshot {
            id: TabId(2),
            group_id: Some(g1),
            binding: PaneBinding {
                workspace: TabId(2),
                pane: PaneId(3),
                session: SessionId(3),
            },
            title: "cargo test --workspace --locked (running tests…)".into(),
            custom_title: None,
            color_tag: None,
            pinned: false,
            unread: true,
            draw_id: ExternalDrawId::new(3),
            working_directory: None,
            shell_integration: None,
            command_status: Some(CommandStatus::Running),
            command_duration_ms: None,
            progress: ProgressState::Normal(Some(68)),
            program_status: Some(ProgramStatusKind::Running),
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            active: false,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
        },
        TabSnapshot {
            id: TabId(3),
            group_id: Some(g1),
            binding: PaneBinding {
                workspace: TabId(3),
                pane: PaneId(4),
                session: SessionId(4),
            },
            title: "logs — tail -f /var/log/harbor/server-error.log (错误日志)".into(),
            custom_title: None,
            color_tag: None,
            pinned: false,
            unread: false,
            draw_id: ExternalDrawId::new(4),
            working_directory: None,
            shell_integration: None,
            command_status: Some(CommandStatus::Finished(Some(2))),
            command_duration_ms: Some(4820),
            progress: ProgressState::Error(Some(100)),
            program_status: Some(ProgramStatusKind::Error),
            pending_command_status: Some(CommandStatus::Finished(Some(2))),
            pending_program_status: Some(ProgramStatusKind::Error),
            needs_attention: true,
            active: false,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
        },
        TabSnapshot {
            id: TabId(4),
            group_id: None,
            binding: PaneBinding {
                workspace: TabId(4),
                pane: PaneId(5),
                session: SessionId(5),
            },
            title: "ssh prod-ap-east-01.internal — htop".into(),
            custom_title: Some("Prod Monitor".into()),
            color_tag: Some(TabColorTag::Purple),
            pinned: false,
            unread: false,
            draw_id: ExternalDrawId::new(5),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: ProgressState::Paused(Some(42)),
            program_status: Some(ProgramStatusKind::WaitingInput),
            pending_command_status: None,
            pending_program_status: Some(ProgramStatusKind::WaitingInput),
            needs_attention: false,
            active: false,
            pane_count: 1,
            maximized: false,
            broadcast_input: true,
            focused_pane_exited: false,
        },
    ];
    let b1 = dummy_bridge(1);
    let b2 = dummy_bridge(2);
    let layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.54),
        first: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
            exit_state: None,
        }),
    };
    let ui = WorkspaceUiController::new(tabs.clone(), Some(b1.clone()), logical_width);
    ui.sync_remote_panes(RemotePanesSync {
        snapshots: tabs,
        groups,
        rail_order: vec![
            RailItem::Tab(TabId(1)),
            RailItem::Group(g1),
            RailItem::Tab(TabId(4)),
        ],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[
            SessionId(1),
            SessionId(2),
            SessionId(3),
            SessionId(4),
            SessionId(5),
        ],
        logical_width,
    });
    ui
}

fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) {
    let file = std::fs::File::create(path).expect("create PNG file");
    let writer = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write PNG header");
    png_writer.write_image_data(rgba).expect("write PNG data");
}

struct CaptureSpec {
    name: &'static str,
    logical_width: u32,
    logical_height: u32,
    scale: f32,
    appearance: AppearanceSettings,
    window_active: bool,
    backdrop_available: bool,
    setup: fn(&WorkspaceUiController, &mut Runtime, Instant),
}

fn clear_color_for(mode: AppearanceMode) -> wgpu::Color {
    match mode {
        AppearanceMode::Light => wgpu::Color {
            r: 0.90,
            g: 0.92,
            b: 0.95,
            a: 1.0,
        },
        AppearanceMode::HighContrast => wgpu::Color::BLACK,
        _ => wgpu::Color {
            r: 0.04,
            g: 0.05,
            b: 0.08,
            a: 1.0,
        },
    }
}

fn main() {
    let out_dir = std::env::var_os("HARBOR_MATRIX_OUT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/design-matrix"));
    std::fs::create_dir_all(&out_dir).expect("create matrix output dir");

    let (device, queue) = test_gpu::device();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;

    let default_dark = AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    };
    let light = AppearanceSettings {
        mode: AppearanceMode::Light,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    };
    let hc = AppearanceSettings {
        mode: AppearanceMode::HighContrast,
        reduced_transparency: AccessibilityOverride::System,
        reduced_motion: AccessibilityOverride::Enabled,
    };
    let opaque = AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Enabled,
        reduced_motion: AccessibilityOverride::Enabled,
    };

    let matrix = [
        CaptureSpec {
            name: "wide-1920x1080-1.0x-dark.png",
            logical_width: 1920,
            logical_height: 1080,
            scale: 1.0,
            appearance: default_dark,
            window_active: true,
            backdrop_available: true,
            setup: |_, _, _| {},
        },
        CaptureSpec {
            name: "wide-2560x1440-1.5x-dark.png",
            logical_width: 1706,
            logical_height: 960,
            scale: 1.5,
            appearance: default_dark,
            window_active: true,
            backdrop_available: true,
            setup: |_, _, _| {},
        },
        CaptureSpec {
            name: "wide-1920x1080-2.0x-light.png",
            logical_width: 960,
            logical_height: 540,
            scale: 2.0,
            appearance: light,
            window_active: true,
            backdrop_available: true,
            setup: |_, _, _| {},
        },
        CaptureSpec {
            name: "compact-800x600-1.0x-dark-flyout.png",
            logical_width: 800,
            logical_height: 600,
            scale: 1.0,
            appearance: default_dark,
            window_active: true,
            backdrop_available: true,
            setup: |ui, rt, now| {
                ui.tabs().hover().set_trigger_hovered(true, now, false);
                ui.advance_rail_hover(now + Duration::from_millis(200));
                rt.update(now + Duration::from_millis(200));
            },
        },
        CaptureSpec {
            name: "wide-1920x1080-1.0x-high-contrast.png",
            logical_width: 1920,
            logical_height: 1080,
            scale: 1.0,
            appearance: hc,
            window_active: true,
            backdrop_available: false,
            setup: |_, _, _| {},
        },
        CaptureSpec {
            name: "wide-1920x1080-1.0x-opaque.png",
            logical_width: 1920,
            logical_height: 1080,
            scale: 1.0,
            appearance: opaque,
            window_active: true,
            backdrop_available: false,
            setup: |_, _, _| {},
        },
        CaptureSpec {
            name: "wide-1920x1080-1.0x-inactive.png",
            logical_width: 1920,
            logical_height: 1080,
            scale: 1.0,
            appearance: default_dark,
            window_active: false,
            backdrop_available: true,
            setup: |_, _, _| {},
        },
        CaptureSpec {
            name: "modal-confirmation-1280x800-1.0x-dark.png",
            logical_width: 1280,
            logical_height: 800,
            scale: 1.0,
            appearance: default_dark,
            window_active: true,
            backdrop_available: true,
            setup: |ui, rt, _| {
                let (_, focus) = ui.open_confirmation(ConfirmationRequest::paste(
                    6,
                    "echo 'Harbor paste preview — 中文与 emoji 🚀'\ncd D:\\workspaces\\harbor\\crates\\harbor-app-ui\ncargo test --workspace --locked\nrm -rf target/stale-cache\nexport RUST_LOG=info\ngit status --short".into(),
                ));
                rt.request_focus(&focus);
            },
        },
        CaptureSpec {
            name: "popup-tab-context-1280x800-1.0x-dark.png",
            logical_width: 1280,
            logical_height: 800,
            scale: 1.0,
            appearance: default_dark,
            window_active: true,
            backdrop_available: true,
            setup: |ui, rt, _| {
                let focus = ui.open_tab_context_menu(TabId(1), (120.0, 64.0));
                rt.request_focus(&focus);
            },
        },
        CaptureSpec {
            name: "overlay-palette-1280x800-1.0x-dark.png",
            logical_width: 1280,
            logical_height: 800,
            scale: 1.0,
            appearance: default_dark,
            window_active: true,
            backdrop_available: true,
            setup: |ui, rt, _| {
                let focus = ui.open_palette();
                rt.request_focus(&focus);
            },
        },
    ];

    for spec in matrix {
        let phys_w = (spec.logical_width as f32 * spec.scale).round() as u32;
        let phys_h = (spec.logical_height as f32 * spec.scale).round() as u32;
        let viewport = Viewport::new(phys_w, phys_h, spec.scale);
        let ui = realistic_fixture(spec.logical_width as f64);
        ui.publish_appearance_config(spec.appearance);
        ui.set_window_active(spec.window_active);

        let mut rt = Runtime::new();
        rt.set_viewport(viewport.clone());
        rt.init_renderer(&device, format);
        rt.init_text_renderer(&device, &queue, format)
            .expect("init system UI text renderer");
        rt.set_root(tab_workspace(ui.clone(), spec.backdrop_available));
        let now = Instant::now();
        rt.update(now);
        (spec.setup)(&ui, &mut rt, now);
        rt.update(now + Duration::from_millis(250));

        let target = test_gpu::readback::target(&device, spec.name, phys_w, phys_h, format);
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        rt.prepare_text(&queue);
        rt.encode_frame(
            ExternalDrawGpu::new(&device, &queue, format),
            &mut encoder,
            FrameTarget {
                view: &view,
                clear_color: clear_color_for(spec.appearance.mode),
                copy_source: None,
            },
            viewport,
            false,
        );
        let rgba = test_gpu::readback::read(
            &device,
            &queue,
            encoder,
            &target,
            test_gpu::readback::Rows::Tight,
        );
        let path = out_dir.join(spec.name);
        write_png(&path, phys_w, phys_h, &rgba);
        println!(
            "captured {} ({phys_w}x{phys_h} @ {}x)",
            path.display(),
            spec.scale
        );
    }
}
