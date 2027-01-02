use super::*;
use crate::command::AppearanceCommand;
use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};

#[test]
fn appearance_session_override_layers_over_config_and_clears_on_config_reload() {
    let controller = WorkspaceUiController::new(Vec::new(), None, 1000.0);
    let configured = AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Disabled,
    };
    controller.publish_appearance_config(configured);
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            window_active: true,
            software_renderer: false,
        }
    );

    // Live Command Palette switches apply immediately without modifying config baseline.
    controller.apply_appearance_command(AppearanceCommand::Light);
    controller.apply_appearance_command(AppearanceCommand::ToggleReducedTransparency);
    controller.apply_appearance_command(AppearanceCommand::ToggleReducedMotion);
    assert_eq!(controller.appearance_config(), configured);
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            reduced_transparency: true,
            reduced_motion: true,
            window_active: true,
            software_renderer: false,
        }
    );

    // Reset command clears session override back to configured baseline.
    controller.apply_appearance_command(AppearanceCommand::ResetToConfig);
    assert_eq!(
        controller.appearance_override(),
        AppearanceSessionOverride::default()
    );
    assert_eq!(
        controller.resolved_appearance().preset,
        ResolvedAppearancePreset::Dark
    );

    // Apply override again, then simulate ConfigUpdateDto reload (even with identical config):
    // reload clears the runtime override so config.toml is authoritative again (ADR 0121).
    controller.apply_appearance_command(AppearanceCommand::HighContrast);
    assert_eq!(
        controller.resolved_appearance().preset,
        ResolvedAppearancePreset::HighContrast
    );
    controller.publish_appearance_config(configured);
    assert_eq!(
        controller.appearance_override(),
        AppearanceSessionOverride::default()
    );
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            window_active: true,
            software_renderer: false,
        }
    );
}

#[test]
fn system_appearance_signals_reconcile_with_config_and_session_override_precedence() {
    let controller = WorkspaceUiController::new(Vec::new(), None, 1000.0);

    // With default `system` config, OS light mode + disabled transparency + reduced motion apply.
    assert!(
        controller.publish_system_appearance(SystemAppearanceSignals {
            dark_mode: false,
            high_contrast: false,
            transparency_enabled: false,
            reduced_motion: true,
        })
    );
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            reduced_transparency: true,
            reduced_motion: true,
            window_active: true,
            software_renderer: false,
        }
    );

    // OS high contrast promotes `system` mode to HighContrast + forced opaque.
    controller.publish_system_appearance(SystemAppearanceSignals {
        dark_mode: true,
        high_contrast: true,
        transparency_enabled: true,
        reduced_motion: false,
    });
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::HighContrast,
            reduced_transparency: true,
            reduced_motion: false,
            window_active: true,
            software_renderer: false,
        }
    );

    // Explicit TOML config overrides OS flags when not set to `system`.
    controller.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Disabled,
    });
    controller.publish_system_appearance(SystemAppearanceSignals {
        dark_mode: false,
        high_contrast: true,
        transparency_enabled: false,
        reduced_motion: true,
    });
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            window_active: true,
            software_renderer: false,
        }
    );

    // Command Palette override takes highest precedence over TOML and OS signals.
    controller.apply_appearance_command(AppearanceCommand::Light);
    controller.apply_appearance_command(AppearanceCommand::ToggleReducedTransparency);
    assert_eq!(
        controller.resolved_appearance(),
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            reduced_transparency: true,
            reduced_motion: false,
            window_active: true,
            software_renderer: false,
        }
    );
}

#[test]
fn software_renderer_forces_opaque_surfaces_without_mutating_config() {
    let controller = WorkspaceUiController::new(Vec::new(), None, 1000.0);
    let configured = AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Disabled,
    };
    controller.publish_appearance_config(configured);
    assert!(!controller.resolved_appearance().opaque_surfaces());

    controller.set_software_renderer(true);
    assert!(controller.software_renderer());
    assert_eq!(controller.appearance_config(), configured);
    let resolved = controller.resolved_appearance();
    assert!(resolved.software_renderer);
    assert!(!resolved.reduced_transparency);
    assert!(resolved.opaque_surfaces());

    // Switching presets or reloading config keeps software_renderer active.
    controller.apply_appearance_command(AppearanceCommand::Light);
    assert!(controller.resolved_appearance().opaque_surfaces());
    controller.publish_appearance_config(configured);
    assert!(controller.resolved_appearance().opaque_surfaces());
}

#[test]
fn advance_rail_hover_reports_idle_clear_when_expanding_from_hidden_ghost() {
    let controller = WorkspaceUiController::new(vec![], None, 1200.0);
    controller.tabs().update_presentation(1200.0);
    assert!(controller.tabs().toggle_hidden());
    let t0 = std::time::Instant::now();
    controller.advance_rail_hover(t0);
    let (changed, _) =
        controller.advance_rail_hover(t0 + crate::tab_rail::hover::HIDDEN_BUTTON_IDLE_DELAY);
    assert!(changed);
    assert!(controller.tabs().hover().is_idle());
    assert!(!controller.tabs().hover().is_visible());

    // Switching directly to Expanded already clears idle state in apply_presentation.
    assert!(controller.tabs().toggle_hidden());
    assert_eq!(
        controller.tabs().state().read().presentation,
        crate::tab_rail::view::RailPresentation::Expanded
    );
    assert!(!controller.tabs().hover().is_idle());
    assert_eq!(controller.advance_rail_hover(t0), (false, None));

    // If idle becomes set while Expanded, advance_rail_hover reports clearing it.
    controller.tabs().hover().advance_with_idle(t0, false, true);
    controller.tabs().hover().advance_with_idle(
        t0 + crate::tab_rail::hover::HIDDEN_BUTTON_IDLE_DELAY,
        false,
        true,
    );
    assert!(controller.tabs().hover().is_idle());
    assert_eq!(controller.advance_rail_hover(t0), (true, None));
    assert!(!controller.tabs().hover().is_idle());
}

#[test]
fn set_backdrop_updates_state_reactively_and_ignores_noops() {
    let controller = WorkspaceUiController::new(vec![], None, 1200.0);
    let initial = controller.store.state().read().clone();
    assert!(!initial.backdrop_available);

    // Identical values are a no-op.
    let before_gen = controller.store.state().read().backdrop_fallback;
    controller.set_backdrop(false, before_gen);
    assert!(!controller.store.state().read().backdrop_available);

    // Updating backdrop availability and fallback updates WorkspaceUiState.
    controller.set_backdrop(true, [0.1, 0.2, 0.3]);
    let updated = controller.store.state().read().clone();
    assert!(updated.backdrop_available);
    assert_eq!(updated.backdrop_fallback, [0.1, 0.2, 0.3]);
}

#[test]
fn compact_flyout_stays_open_while_tab_context_menu_is_open_and_collapses_after_dismiss() {
    use crate::tab_rail::{hover::RAIL_HOVER_DWELL, view::RailPresentation};

    let controller = WorkspaceUiController::new(vec![], None, 1200.0);
    controller.tabs().update_presentation(1200.0);
    assert!(controller.tabs().toggle_compact());
    assert_eq!(
        controller.tabs().state().read().presentation,
        RailPresentation::Compact
    );

    // Open the compact hover flyout via dwell.
    let t_open = std::time::Instant::now();
    controller.tabs().hover().set_trigger_hovered(
        true,
        t_open,
        controller.should_hold_rail_overlay_open(),
    );
    controller.advance_rail_hover(t_open + RAIL_HOVER_DWELL);
    assert!(controller.tabs().hover().is_visible());

    // Right-click opens TabContextMenuState; pointer then leaves the flyout surface.
    let _menu_focus = controller.open_tab_context_menu(crate::tab_model::TabId(1), (120.0, 80.0));
    assert!(controller.is_popup_open::<TabContextMenuState>());
    assert!(controller.should_hold_rail_overlay_open());

    controller.set_rail_overlay_hovered(false);
    controller.set_rail_trigger_hovered(false);
    let t_after_exit = std::time::Instant::now() + RAIL_HOVER_DWELL * 2;
    let (_, deadline) = controller.advance_rail_hover(t_after_exit);
    assert_eq!(deadline, None);
    assert!(controller.tabs().hover().is_visible());

    // Dismissing the menu restores normal hover-dwell collapse.
    let generation = controller
        .store
        .state()
        .read()
        .popups
        .generation()
        .expect("tab context menu generation");
    assert!(controller.close_tab_popup(generation));
    assert!(!controller.is_popup_open::<TabContextMenuState>());
    assert!(!controller.should_hold_rail_overlay_open());

    let t_dismiss = std::time::Instant::now();
    let (changed, next_deadline) = controller.advance_rail_hover(t_dismiss);
    assert!(!changed);
    let close_at = next_deadline.expect("close dwell armed after menu dismiss");
    assert!(controller.tabs().hover().is_visible());

    let (changed, next_deadline) = controller.advance_rail_hover(close_at);
    assert!(changed);
    assert_eq!(next_deadline, None);
    assert!(!controller.tabs().hover().is_visible());
}
