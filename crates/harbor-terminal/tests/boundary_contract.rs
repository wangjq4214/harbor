#![cfg(feature = "render-pipeline")]

//! External contract tests for terminal-owned boundary types.
//!
//! Imports only public `harbor_terminal` types — no `harbor_widget` dependency.

use harbor_terminal::events::{ShellIntegrationMarker, TerminalOutputEvent};
use harbor_terminal::render::layers::Background;
use harbor_terminal::render::{
    RenderViewport, TerminalGpuAccess, TextMetrics, alpha_mode_supports_transparency,
};
use harbor_terminal::snapshot::{CellAttrs, Color};
use harbor_terminal::{Terminal, TerminalAppearance};

#[test]
fn should_expose_structured_working_directory_metadata() {
    let mut terminal = Terminal::new_headless(1, 8);
    terminal.put_bytes(b"\x1b]7;file://build-host/C:/work\x07");
    let events = terminal.drain_output_events();
    let TerminalOutputEvent::WorkingDirectoryChanged(metadata) = &events[0] else {
        panic!("expected working-directory metadata");
    };

    assert_eq!(metadata.host(), Some("build-host"));
    assert_eq!(metadata.path(), "/C:/work");
}
#[test]
fn should_expose_structured_shell_integration_markers() {
    let mut terminal = Terminal::new_headless(1, 8);
    terminal.put_bytes(b"\x1b]133;A\x07");
    terminal.put_bytes(b"\x1b]133;D;42\x07");
    let events = terminal.drain_output_events();
    assert_eq!(
        events,
        vec![
            TerminalOutputEvent::ShellIntegration(ShellIntegrationMarker::PromptStart),
            TerminalOutputEvent::ShellIntegration(ShellIntegrationMarker::CommandFinished(Some(
                42
            ))),
        ]
    );
}
#[test]
fn harbor_terminal_manifest_does_not_depend_on_harbor_widget() {
    let manifest = include_str!("../Cargo.toml");
    assert!(
        !manifest.lines().any(|line| {
            let trimmed = line.trim();
            trimmed.starts_with("harbor-widget") || trimmed.contains("harbor-widget =")
        }),
        "harbor-terminal must not declare a harbor-widget dependency"
    );
}

// ── TerminalAppearance / background rendering ──────────────────────────────

#[test]
fn should_render_explicit_ansi_background_as_an_opaque_fill() {
    // Arrange
    let mut terminal = Terminal::new_headless(1, 1);
    terminal.put_str("\x1b[41mX\x1b[0m");
    let cell = terminal.screen().cell(0, 0);
    let snapshot = terminal.screen().terminal_snapshot();
    let viewport = RenderViewport::new(10.0, 20.0);

    // Act
    let vertices = Background::build_background_row_vertices(0, &snapshot, &viewport);

    // Assert
    assert!(!cell.attrs.contains(CellAttrs::INVERSE));
    assert_eq!(cell.bg, Color::Named(1));
    assert_eq!(vertices[0].color, Color::Named(1).to_rgba());
    assert_eq!(vertices[0].color[3], 1.0);
}

#[test]
fn should_keep_default_color_fully_opaque() {
    assert_eq!(Color::Default.to_rgba()[3], 1.0);
}

#[test]
fn should_keep_ansi_color_fully_opaque() {
    assert_eq!(Color::Named(1).to_rgba()[3], 1.0);
}

#[test]
fn should_render_inverse_default_background_as_an_opaque_foreground_fill() {
    // Arrange
    let mut terminal = Terminal::new_headless(1, 1);
    terminal.put_str("\x1b[7mX\x1b[0m");
    let cell = terminal.screen().cell(0, 0);
    let snapshot = terminal.screen().terminal_snapshot();
    let viewport = RenderViewport::new(10.0, 20.0);

    // Act
    let vertices = Background::build_background_row_vertices(0, &snapshot, &viewport);

    // Assert
    assert!(cell.attrs.contains(CellAttrs::INVERSE));
    assert_eq!(vertices[0].color, Color::Default.to_rgba());
    assert_eq!(vertices[0].color[3], 1.0);
}

#[test]
fn should_use_terminal_tint_with_backdrop_and_opaque_rgb_without_it() {
    // Arrange
    let appearance = TerminalAppearance::new([0.36, 0.20, 0.08, 0.25]);

    // Act / Assert
    assert_eq!(appearance.rgba(), [0.36, 0.20, 0.08, 0.25]);
    assert_eq!(appearance.clear_rgba(true), [0.36, 0.20, 0.08, 0.25]);
    assert_eq!(appearance.clear_rgba(false), [0.36, 0.20, 0.08, 1.0]);
}

#[test]
fn should_use_configured_background_for_default_terminal_appearance() {
    assert_eq!(
        TerminalAppearance::default().rgba(),
        harbor_config::BACKGROUND
    );
}

#[test]
fn should_only_support_premultiplied_alpha_for_transparent_terminal_frames() {
    assert!(alpha_mode_supports_transparency(
        wgpu::CompositeAlphaMode::PreMultiplied
    ));
    for mode in [
        wgpu::CompositeAlphaMode::PostMultiplied,
        wgpu::CompositeAlphaMode::Auto,
        wgpu::CompositeAlphaMode::Inherit,
        wgpu::CompositeAlphaMode::Opaque,
    ] {
        assert!(!alpha_mode_supports_transparency(mode), "mode={mode:?}");
    }
}

#[test]
fn harbor_terminal_manifest_has_no_native_window_or_composition_dependencies() {
    let manifest = include_str!("../Cargo.toml");
    for forbidden in ["winit", "windows =", "backend-dx12", "backend-vulkan"] {
        assert!(
            !manifest
                .lines()
                .any(|line| line.trim().starts_with(forbidden)),
            "terminal manifest must not contain {forbidden}"
        );
    }
}

#[test]
fn terminal_grid_size_uses_the_explicit_current_surface_size() {
    let metrics = TextMetrics {
        cell_width: 10.0,
        line_height: 20.0,
        ascent: 16.0,
        underline_position: 17.0,
        underline_thickness: 1.0,
        strikethrough_position: 10.0,
        strikethrough_thickness: 1.0,
    };

    let initial = Terminal::terminal_size_for((800, 600), &metrics);
    let resized = Terminal::terminal_size_for((1200, 800), &metrics);

    assert!(resized.cols > initial.cols);
    assert!(resized.rows > initial.rows);
}

#[allow(dead_code)]
fn borrowed_terminal_gpu_access_contract(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
) {
    let gpu = TerminalGpuAccess::new(device, queue, format);
    let _ = gpu.device();
    let _ = gpu.queue();
    assert_eq!(gpu.format(), format);
}
