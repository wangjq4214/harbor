use super::*;
use harbor_app::confirmation::{ConfirmationOverlayState, ConfirmationRequest};
use harbor_app::notifications::ConfigurationNoticeSource;
use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings, Palette};
use harbor_widget::scene::primitive::Primitive;

fn appearance_controller(
    appearance: AppearanceSettings,
    window_active: bool,
) -> (Arc<Mutex<Terminal>>, WorkspaceUiController, Runtime) {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    #[allow(clippy::arc_with_non_send_sync)]
    let engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
        4,
        20,
        std::io::empty(),
        Writer(bytes),
        || true,
    )));
    let (bridge, _handle) = remote_bridge_with_terminal(1, Arc::clone(&engine));
    let controller =
        WorkspaceUiController::new(vec![snapshot(1, true, false)], Some(bridge), 1000.0);
    controller.publish_appearance_config(appearance);
    controller.set_window_active(window_active);
    let runtime = mount(controller.clone(), 1000, 640);
    (engine, controller, runtime)
}

#[test]
fn opaque_and_high_contrast_modes_degrade_all_surfaces_and_preserve_modal_safety() {
    for mode in [
        AppearanceMode::HighContrast,
        AppearanceMode::Dark,
        AppearanceMode::Light,
    ] {
        let reduced_transparency = if mode == AppearanceMode::HighContrast {
            AccessibilityOverride::System
        } else {
            AccessibilityOverride::Enabled
        };
        let (_tabs, controller, mut runtime) = appearance_controller(
            AppearanceSettings {
                mode,
                reduced_transparency,
                reduced_motion: AccessibilityOverride::Enabled,
            },
            true,
        );

        // Open Command Palette: must degrade to opaque solid surface without BackdropMaterial.
        controller.open_palette();
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        assert!(
            !delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Backdrop {
                        material: Some(_),
                        ..
                    }
                )),
            "opaque/high-contrast mode ({mode:?}) must not emit BackdropMaterial on palette"
        );
        assert!(
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Quad { paint: harbor_widget::Paint::Solid(color), .. } if color.a == 1.0
                )),
            "opaque/high-contrast mode ({mode:?}) must paint solid opaque surfaces"
        );
        assert!(
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(item.primitive, Primitive::Border { .. })),
            "opaque/high-contrast mode ({mode:?}) must paint crisp borders"
        );

        // Open Confirmation overlay: must preserve safe Cancel default focus, Esc cancellation, and readability.
        let (generation, cancel_focus) = controller.open_confirmation(ConfirmationRequest::paste(
            3,
            "echo hello\nline 2\nline 3".into(),
        ));
        runtime.request_focus(&cancel_focus);
        runtime.update(Instant::now());
        assert!(controller.confirmation_is_open());
        let delta = runtime.pending_delta().unwrap();
        assert!(
            !delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Backdrop {
                        material: Some(_),
                        ..
                    }
                )),
            "opaque/high-contrast confirmation must not emit BackdropMaterial"
        );
        assert!(
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(&item.primitive, Primitive::Text { text, .. } if text.contains("echo hello"))),
            "confirmation preview must remain readable under {mode:?}"
        );
        // Pressing Esc dispatches CancelConfirmation, never ConfirmConfirmation.
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Escape,
            Modifiers::default(),
        )));
        let actions = controller.drain_actions();
        assert_eq!(
            actions,
            [AppCommandRequest::popup(
                AppCommand::CancelConfirmation,
                generation,
            )]
        );
        assert!(controller.close_confirmation(generation));
    }
}

#[test]
fn active_inactive_state_and_light_dark_presets_update_chrome_without_altering_terminal_palette() {
    let (engine, controller, mut runtime) = appearance_controller(
        AppearanceSettings {
            mode: AppearanceMode::Light,
            reduced_transparency: AccessibilityOverride::Disabled,
            reduced_motion: AccessibilityOverride::Disabled,
        },
        true,
    );
    let custom_palette = Palette::default();
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("Theme check".into()),
    );
    runtime.update(Instant::now());

    // Capture notification foreground color while window is active in Light mode.
    let active_text_color = runtime
        .pending_delta()
        .unwrap()
        .added
        .iter()
        .find_map(|item| match &item.primitive {
            Primitive::Text { text, color, .. } if text.as_ref() == "Theme check" => Some(*color),
            _ => None,
        })
        .expect("notification detail text");
    assert!(active_text_color.r < 0.2, "light mode uses dark ink");

    // Transition window to inactive: chrome ink dims noticeably while terminal palette stays untouched.
    controller.set_window_active(false);
    runtime.update(Instant::now());
    let inactive_text_color = runtime
        .pending_delta()
        .unwrap()
        .modified
        .iter()
        .chain(&runtime.pending_delta().unwrap().added)
        .find_map(|item| match &item.primitive {
            Primitive::Text { text, color, .. } if text.as_ref() == "Theme check" => Some(*color),
            _ => None,
        })
        .expect("inactive notification detail text");
    assert!(
        inactive_text_color.a < active_text_color.a,
        "inactive chrome must attenuate foreground contrast"
    );

    // Terminal engine palette remains strictly isolated (ADR 0058).
    let projection = engine.lock().unwrap().read_update(Instant::now());
    assert_eq!(projection.appearance.palette(), custom_palette);
    let _ = ConfirmationOverlayState::kind;
}

#[test]
fn command_palette_translucent_modes_emit_unified_glass_without_idle_row_backdrops() {
    for mode in [AppearanceMode::Dark, AppearanceMode::Light] {
        let (_tabs, controller, mut runtime) = appearance_controller(
            AppearanceSettings {
                mode,
                reduced_transparency: AccessibilityOverride::Disabled,
                reduced_motion: AccessibilityOverride::Disabled,
            },
            true,
        );

        controller.open_palette();
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();

        let materials: Vec<[f32; 4]> = items
            .iter()
            .filter_map(|item| match item.primitive {
                Primitive::Glass { corner_radii, .. }
                | Primitive::Backdrop {
                    corner_radii,
                    material: Some(_),
                    ..
                } => Some(corner_radii),
                _ => None,
            })
            .collect();
        assert_eq!(
            materials.len(),
            1,
            "translucent {mode:?} command palette must emit only the outer floating panel glass with 0 nested glass (got {})",
            materials.len()
        );
        assert_eq!(
            materials[0], [12.0; 4],
            "translucent {mode:?} outer palette glass corner radii must match 12dp panel radius"
        );

        assert!(
            items
                .iter()
                .all(|item| !matches!(item.primitive, Primitive::Backdrop { .. })),
            "translucent {mode:?} command palette must emit 0 legacy/nested Backdrop primitives"
        );
    }
}

#[test]
fn translucent_workspace_overlays_emit_only_outer_floating_glass_with_zero_nested_glass() {
    use harbor_app::confirmation::ConfirmationRequest;

    for mode in [AppearanceMode::Dark, AppearanceMode::Light] {
        let configured = AppearanceSettings {
            mode,
            reduced_transparency: AccessibilityOverride::Disabled,
            reduced_motion: AccessibilityOverride::Enabled,
        };
        let (_engine, controller, mut runtime) = appearance_controller(configured, true);

        let assert_outer_glass_only = |rt: &Runtime, label: &str, expected_glass: usize| {
            let delta = rt.pending_delta().unwrap();
            let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
            let glass_count = items
                .iter()
                .filter(|item| matches!(item.primitive, Primitive::Glass { .. }))
                .count();
            let backdrop_count = items
                .iter()
                .filter(|item| matches!(item.primitive, Primitive::Backdrop { .. }))
                .count();
            assert_eq!(
                glass_count, expected_glass,
                "{mode:?} {label}: expected {expected_glass} outer floating Glass primitive(s), got {glass_count}"
            );
            assert_eq!(
                backdrop_count, 0,
                "{mode:?} {label}: expected 0 nested Backdrop primitives, got {backdrop_count}"
            );
        };

        // SearchBar: 1 outer glass capsule, 0 nested glass on toggle/nav buttons.
        controller.open_search(SessionId(1));
        runtime.update(Instant::now());
        assert_outer_glass_only(&runtime, "SearchBar", 1);
        controller.close_search();
        runtime.update(Instant::now());

        // Confirmation: 1 outer glass modal, 0 nested glass on Cancel/Confirm buttons.
        let (confirmation_gen, _focus) =
            controller.open_confirmation(ConfirmationRequest::paste(2, "echo 1\necho 2".into()));
        runtime.update(Instant::now());
        assert_outer_glass_only(&runtime, "Confirmation", 1);
        assert!(controller.close_confirmation(confirmation_gen));
        runtime.update(Instant::now());

        // GroupEditor: 1 outer glass modal, 0 nested glass on inputs/checkbox/buttons.
        let _focus = controller.open_create_group_editor();
        runtime.update(Instant::now());
        assert_outer_glass_only(&runtime, "GroupEditor", 1);
        let group_gen = controller.store.state().read().popups.generation().unwrap();
        assert!(controller.close_group_popup(group_gen));
        runtime.update(Instant::now());

        // Notifications: 1 outer glass card, 0 nested glass on close button.
        controller.publish_configuration_notice(
            ConfigurationNoticeSource::Reload,
            Some("Test notice".into()),
        );
        runtime.update(Instant::now());
        assert_outer_glass_only(&runtime, "Notifications", 1);
    }
}

#[test]
fn software_renderer_warp_forces_zero_glass_and_zero_backdrop_vram_across_rail_and_overlays() {
    for mode in [AppearanceMode::Dark, AppearanceMode::Light] {
        let configured = AppearanceSettings {
            mode,
            reduced_transparency: AccessibilityOverride::Disabled,
            reduced_motion: AccessibilityOverride::Disabled,
        };
        let (_engine, controller, mut runtime) = appearance_controller(configured, true);
        controller.set_software_renderer(true);
        runtime.update(Instant::now());

        let has_any_glass = |rt: &Runtime| {
            rt.pending_delta()
                .into_iter()
                .flat_map(|delta| delta.added.iter().chain(&delta.modified))
                .any(|item| {
                    matches!(
                        item.primitive,
                        Primitive::Backdrop { .. }
                            | Primitive::Glass { .. }
                            | Primitive::ProgressiveBlur { .. }
                    )
                })
        };

        assert!(
            !has_any_glass(&runtime),
            "WARP/software renderer ({mode:?}) must emit 0 glass/backdrop/progressive-blur primitives on docked floating island rail"
        );
        assert_eq!(
            harbor_widget::__bench::offscreen_vram_bytes(&runtime),
            0,
            "WARP/software renderer ({mode:?}) must allocate 0 offscreen backdrop VRAM"
        );
        assert_eq!(
            controller.appearance_config(),
            configured,
            "WARP fallback must never mutate user AppearanceSettings"
        );

        controller.open_palette();
        runtime.update(Instant::now());
        assert!(
            !has_any_glass(&runtime),
            "WARP/software renderer ({mode:?}) must emit 0 glass/backdrop primitives on overlays"
        );
        assert_eq!(harbor_widget::__bench::offscreen_vram_bytes(&runtime), 0);
    }
}
