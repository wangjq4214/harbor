use super::*;
use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_widget::{
    Button, Component, LucideIcon, Theme, ThemeProvider, prelude::BuildCx, runtime::Runtime,
    signal::Signal, style::Color,
};
use std::{cell::RefCell, rc::Rc, time::Instant};

#[test]
fn spacing_radius_and_concentric_helpers_follow_ordered_scales() {
    assert_eq!(
        [
            SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6, SPACE_8, SPACE_12
        ],
        [4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0]
    );
    const {
        assert!(RADIUS_XS < RADIUS_SM && RADIUS_SM < RADIUS_MD && RADIUS_MD < RADIUS_LG);
        assert!(RADIUS_PILL > PANEL_RADIUS);
        assert!(BORDER_NONE < BORDER_HAIRLINE);
        assert!(BORDER_HAIRLINE < BORDER_EMPHASIS);
        assert!(BORDER_EMPHASIS < BORDER_HIGH_CONTRAST);
        assert!(ICON_XS < ICON_SM && ICON_SM < ICON_MD && ICON_MD < ICON_LG);
        assert!(ICON_STROKE_DEFAULT > 0.0);
    }
    assert_eq!(KEYCAP_RADIUS, RADIUS_XS);
    assert_eq!(BADGE_RADIUS, RADIUS_XS);
    assert_eq!(TOOLTIP_RADIUS, RADIUS_SM);
    assert_eq!(RAIL_ROW_RADIUS, RADIUS_SM);
    assert_eq!(BUTTON_RADIUS, RADIUS_MD);
    assert_eq!(INPUT_RADIUS, RADIUS_MD);
    assert_eq!(TERMINAL_RADIUS, RADIUS_MD);
    assert_eq!(PANEL_RADIUS, RADIUS_LG);

    assert_eq!(concentric_radius(PANEL_RADIUS, SPACE_1), 8.0);
    assert_eq!(concentric_radius(PANEL_RADIUS, SPACE_2), 4.0);
    assert_eq!(concentric_radius(RADIUS_SM, SPACE_2), 0.0);
    assert_eq!(full_pill_radius(28.0), 14.0);
    assert_eq!(full_pill_radius(-4.0), 0.0);

    assert_eq!(ICON_LABEL_GAP, SPACE_2);
    assert_eq!(ICON_LABEL_GAP_COMPACT, SPACE_1);
}

#[test]
fn text_role_hierarchy_is_monotonically_ordered() {
    assert!(TextRole::Display.scale() > TextRole::Title.scale());
    assert!(TextRole::Title.scale() > TextRole::Section.scale());
    assert_eq!(TextRole::Section.scale(), TextRole::Heading.scale());
    assert!(TextRole::Section.scale() > TextRole::Body.scale());
    assert!(TextRole::Body.scale() > TextRole::Label.scale());
    assert!(TextRole::Label.scale() > TextRole::Supporting.scale());
    assert_eq!(TextRole::Supporting.scale(), TextRole::Numeric.scale());
    assert!(TextRole::Supporting.scale() > TextRole::Caption.scale());
    assert!(TextRole::Caption.scale() > TextRole::Keycap.scale());
    assert_eq!(TextRole::Keycap.scale(), TextRole::MonoBadge.scale());
    assert!(TextRole::Keycap.scale() > TextRole::Micro.scale());

    let tokens = ProductTokens::resolve(ResolvedAppearance::default());
    assert_eq!(TextRole::Warning.foreground(&tokens), tokens.warning);
    assert_eq!(TextRole::Error.foreground(&tokens), tokens.status_error);
    assert_eq!(TextRole::Micro.foreground(&tokens), tokens.muted);
    let _ = numeric_readout_with_tokens("3/12", &tokens);
}

#[test]
fn control_accents_follow_the_injected_widget_theme() {
    let theme = Signal::new(Theme::default());
    let observed = Rc::new(RefCell::new(Vec::new()));
    let capture = observed.clone();
    let mut runtime = Runtime::new();
    runtime.set_root(
        ThemeProvider::from_signal(theme.clone()).child(move |cx: &mut BuildCx| {
            let styles: Vec<_> = [
                ControlRole::Primary,
                ControlRole::Secondary,
                ControlRole::Selection,
                ControlRole::Quiet,
                ControlRole::Checkbox,
            ]
            .into_iter()
            .map(|role| control(cx, role))
            .collect();
            let button = Button::text("Theme probe")
                .style(styles[0].clone())
                .unwrap();
            capture.replace(styles);
            button.build(cx)
        }),
    );
    for color in [Color::RED, Color::GREEN] {
        let mut injected = Theme::default();
        injected.button.normal.background = color;
        injected.button.hovered.background = Color { a: 0.9, ..color };
        injected.button.pressed.background = Color { a: 0.8, ..color };
        injected.button.selected.background = Color { a: 0.4, ..color };
        injected.button.selected.border = color;
        injected.button.focus_ring = color;
        injected.button.selected_backdrop = None;
        theme.set(injected.clone());
        runtime.update(Instant::now());
        let styles = observed.borrow();
        assert_eq!(styles[0].normal, injected.button.normal);
        assert_eq!(styles[0].hovered, injected.button.hovered);
        assert_eq!(styles[0].pressed, injected.button.pressed);
        assert_eq!(styles[2].selected, injected.button.selected);
        assert!(styles.iter().all(|style| {
            style.normal_backdrop.is_none()
                && style.selected_backdrop.is_none()
                && style.hovered_backdrop.is_none()
                && style.pressed_backdrop.is_none()
        }));
        assert!(styles.iter().all(|style| style.focus_ring == color));
    }
}

#[test]
fn glacier_theme_uses_rounded_rect_standard_buttons_and_reserves_pills_for_segmented_hud() {
    let inherited = Theme::default();
    let themed = theme(&inherited);
    themed.validate().unwrap();
    assert_eq!(inherited, Theme::default());
    assert_eq!(themed.icon_button, inherited.icon_button);
    assert_eq!(themed.spacing, inherited.spacing);
    assert!((0.0..1.0).contains(&themed.button.normal.background.a));
    assert!(themed.button.normal.background.a > 0.0);
    assert_eq!(themed.button.normal.border, Color::TRANSPARENT);
    assert!(themed.button.normal_backdrop.is_none());
    assert_eq!(themed.button.focus_ring.r, themed.button.focus_ring.g);
    assert_eq!(themed.button.focus_ring.g, themed.button.focus_ring.b);
    assert!(themed.button.focus_ring.a > 0.0 && themed.button.focus_ring.a < 1.0);
    let selection = themed.button.selected;
    assert!(selection.background.b > selection.background.g);
    assert!(selection.background.g > selection.background.r);
    assert!((0.0..1.0).contains(&selection.background.a));
    assert!(selection.background.a > 0.0);
    assert_eq!(selection.border, Color::TRANSPARENT);
    assert!(themed.button.selected_backdrop.is_none());
    assert!(themed.button.hovered_backdrop.is_none());
    assert!(themed.button.pressed_backdrop.is_none());
    assert_eq!(selection.foreground, Color::WHITE);

    let observed = Rc::new(RefCell::new(Vec::new()));
    let capture = observed.clone();
    let mut runtime = Runtime::new();
    runtime.set_root(
        ThemeProvider::new(themed)
            .unwrap()
            .child(move |cx: &mut BuildCx| {
                let styles: Vec<_> = [
                    ControlRole::Primary,
                    ControlRole::Secondary,
                    ControlRole::Danger,
                    ControlRole::Icon,
                    ControlRole::IconCompact,
                    ControlRole::Segmented,
                    ControlRole::Selection,
                    ControlRole::Quiet,
                    ControlRole::Checkbox,
                ]
                .into_iter()
                .map(|role| control(cx, role))
                .collect();
                capture.replace(styles);
                Button::text("Probe").build(cx)
            }),
    );
    runtime.update(Instant::now());
    let styles = observed.borrow();
    // Standard action buttons (Primary, Secondary, Danger) use crisp 8 dp rounded rects.
    for idx in [0, 1, 2] {
        assert_eq!(styles[idx].min_height, BUTTON_HEIGHT);
        assert_eq!(styles[idx].radius, BUTTON_RADIUS);
        assert_eq!(styles[idx].horizontal_padding, BUTTON_HORIZONTAL_PADDING);
    }
    assert_eq!(styles[0].border_width, BORDER_NONE);
    assert_eq!(styles[1].border_width, BORDER_HAIRLINE);
    assert!(styles[1].normal.border.a > 0.0);
    // Danger button uses distinct danger red fill.
    assert!(styles[2].normal.background.r > styles[2].normal.background.g);
    // Icon & IconCompact use rounded rect / compact radius.
    assert_eq!(styles[3].radius, BUTTON_RADIUS);
    assert_eq!(styles[4].radius, RAIL_ROW_RADIUS);
    // Segmented compact HUD control keeps capsule pill radius.
    assert_eq!(styles[5].radius, full_pill_radius(28.0));

    // No interior control role acquires nested backdrop glass.
    for style in styles.iter() {
        assert!(style.normal_backdrop.is_none());
        assert!(style.selected_backdrop.is_none());
        assert!(style.hovered_backdrop.is_none());
        assert!(style.pressed_backdrop.is_none());
    }
}

#[test]
fn product_tokens_and_theme_cover_all_presets_fallbacks_and_window_states() {
    let dark = ProductTokens::resolve(ResolvedAppearance::default());
    let light = ProductTokens::resolve(ResolvedAppearance {
        preset: ResolvedAppearancePreset::Light,
        ..Default::default()
    });
    let hc = ProductTokens::resolve(ResolvedAppearance {
        preset: ResolvedAppearancePreset::HighContrast,
        ..Default::default()
    });
    let reduced_tp_dark = ProductTokens::resolve(ResolvedAppearance {
        preset: ResolvedAppearancePreset::Dark,
        reduced_transparency: true,
        ..Default::default()
    });
    let inactive_dark = ProductTokens::resolve(ResolvedAppearance {
        preset: ResolvedAppearancePreset::Dark,
        window_active: false,
        ..Default::default()
    });

    assert!(dark.foreground.r > 0.9 && light.foreground.r < 0.1);
    assert_eq!(hc.surface_opaque_base, Color::BLACK);
    assert_eq!(hc.foreground, Color::WHITE);
    assert!(hc.border_width >= BORDER_HIGH_CONTRAST);
    assert!(inactive_dark.foreground.a < dark.foreground.a);
    assert!(inactive_dark.divider.a < dark.divider.a);
    assert_eq!(reduced_tp_dark.input_fill.a, 1.0);
    assert!(dark.danger.r > dark.danger.b);
    assert!(light.danger.r > light.danger.b);
    assert!(hc.danger.r > hc.danger.b);
    assert_eq!(dark.border_focus, dark.focus_ring);
    assert!(dark.status_error_bg.a > 0.0);
    assert!(dark.surface_modal_scrim.a > 0.0);

    let inherited = Theme::default();
    let hc_theme = theme_for(
        &inherited,
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::HighContrast,
            ..Default::default()
        },
    );
    assert!(hc_theme.button.normal_backdrop.is_none());
    assert!(hc_theme.button.selected_backdrop.is_none());
    assert!(hc_theme.divider.normal.a > 0.0);
    assert!(hc_theme.divider.thickness >= BORDER_HIGH_CONTRAST);

    let rm_theme = theme_for(
        &inherited,
        ResolvedAppearance {
            reduced_motion: true,
            ..Default::default()
        },
    );
    assert!(rm_theme.reduced_motion);
    assert!(!rm_theme.button.pressed_feedback);
    assert!(!rm_theme.icon_button.pressed_feedback);
}

#[test]
fn surface_tiers_and_primitives_respect_overlay_only_glass_and_opaque_fallbacks() {
    use crate::appearance::{GlassAppearance, SurfaceTier, popover_shell};

    let translucent = ResolvedAppearance::default();
    let docked = GlassAppearance::for_tier(SurfaceTier::DockedChrome, translucent);
    assert!(docked.glass_style.is_none());
    assert_eq!(
        docked.panel_fill,
        harbor_widget::Paint::Solid(Color::TRANSPARENT)
    );

    let docked_opaque = GlassAppearance::for_tier(
        SurfaceTier::DockedChrome,
        ResolvedAppearance {
            reduced_transparency: true,
            ..translucent
        },
    );
    assert!(docked_opaque.glass_style.is_none());
    assert!(matches!(
        docked_opaque.panel_fill,
        harbor_widget::Paint::Solid(color) if color.a == 1.0
    ));

    for tier in [
        SurfaceTier::FloatingPanel,
        SurfaceTier::ModalDialog,
        SurfaceTier::CompactHud,
        SurfaceTier::WarningHud,
        SurfaceTier::ToastNotice,
    ] {
        assert!(
            GlassAppearance::for_tier(tier, translucent)
                .glass_style
                .is_some()
        );
        assert!(
            GlassAppearance::for_tier(
                tier,
                ResolvedAppearance {
                    software_renderer: true,
                    ..translucent
                },
            )
            .glass_style
            .is_none()
        );
    }

    let tokens = ProductTokens::resolve(translucent);
    let _ = keycap_badge("Ctrl+K", &tokens);
    let _ = status_pill(
        "OK",
        StatusSeverity::Success,
        Some(LucideIcon::Check),
        &tokens,
    );
    let _ = section_header("General", &tokens);
    let input = input_decoration(&tokens);
    assert_eq!(
        input.border_radius_value(),
        Some(harbor_widget::style::BorderRadius::all(INPUT_RADIUS).unwrap())
    );
    let _ = popover_shell(280.0, translucent, section_header("Popover", &tokens));
}

#[test]
fn tooltip_theme_recipes_cover_glass_and_opaque_fallbacks() {
    let inherited = Theme::default();
    for preset in [
        ResolvedAppearancePreset::Dark,
        ResolvedAppearancePreset::Light,
    ] {
        let themed = theme_for(
            &inherited,
            ResolvedAppearance {
                preset,
                ..Default::default()
            },
        );
        themed.validate().unwrap();
        assert_eq!(themed.tooltip.radius, TOOLTIP_RADIUS);
        assert_eq!(
            themed.tooltip.backdrop,
            Some(harbor_widget::ControlBackdrop::glass(
                harbor_widget::GlassStyle::regular()
                    .dark(preset != ResolvedAppearancePreset::Light)
            ))
        );
        assert!(themed.tooltip.shadow.is_none());
        assert_eq!(
            themed.tooltip.background,
            harbor_widget::Paint::Solid(Color::TRANSPARENT)
        );
    }

    for appearance in [
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: true,
            ..Default::default()
        },
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::Light,
            reduced_transparency: true,
            ..Default::default()
        },
        ResolvedAppearance {
            preset: ResolvedAppearancePreset::HighContrast,
            ..Default::default()
        },
    ] {
        let themed = theme_for(&inherited, appearance);
        themed.validate().unwrap();
        assert_eq!(themed.tooltip.radius, TOOLTIP_RADIUS);
        assert!(themed.tooltip.backdrop.is_none());
        assert!(matches!(
            themed.tooltip.background,
            harbor_widget::Paint::Solid(color) if color.a == 1.0
        ));
        if appearance.preset == ResolvedAppearancePreset::HighContrast {
            assert!(themed.tooltip.border.width() >= BORDER_HIGH_CONTRAST);
            assert!(themed.tooltip.shadow.is_none());
        }
    }
}
