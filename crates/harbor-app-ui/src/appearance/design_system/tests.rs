use super::*;
use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
use harbor_widget::{
    Button, Component, Theme, ThemeProvider, prelude::BuildCx, runtime::Runtime, signal::Signal,
    style::Color,
};
use std::{cell::RefCell, rc::Rc, time::Instant};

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
fn glacier_theme_preserves_other_roles_and_uses_flat_interior_pill_buttons() {
    let inherited = Theme::default();
    let themed = theme(&inherited);
    themed.validate().unwrap();
    assert_eq!(inherited, Theme::default());
    assert_eq!(themed.icon_button, inherited.icon_button);
    assert_eq!(themed.spacing, inherited.spacing);
    // Primary button uses translucent glacier-blue pill without nested backdrop glass.
    assert!((0.0..1.0).contains(&themed.button.normal.background.a));
    assert!(themed.button.normal.background.a > 0.0);
    assert_eq!(themed.button.normal.border, Color::TRANSPARENT);
    assert!(themed.button.normal_backdrop.is_none());
    // Focus ring is a softened neutral glass rim (no blue tint on neutral buttons).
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
    // Primary is borderless and Secondary carries a subtle 1dp hairline inside glass dialogs.
    assert_eq!(styles[0].min_height, BUTTON_HEIGHT);
    assert_eq!(styles[0].radius, BUTTON_PILL_RADIUS);
    assert_eq!(styles[0].horizontal_padding, BUTTON_HORIZONTAL_PADDING);
    assert_eq!(styles[0].border_width, 0.0);

    assert_eq!(styles[1].min_height, BUTTON_HEIGHT);
    assert_eq!(styles[1].radius, BUTTON_PILL_RADIUS);
    assert_eq!(styles[1].horizontal_padding, BUTTON_HORIZONTAL_PADDING);
    assert_eq!(styles[1].border_width, 1.0);
    assert!(styles[1].normal.border.a > 0.0);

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
    assert!(hc.border_width >= 2.0);
    assert!(inactive_dark.foreground.a < dark.foreground.a);
    assert!(inactive_dark.divider.a < dark.divider.a);
    assert!(reduced_tp_dark.input_fill.a == 1.0);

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
    assert!(hc_theme.divider.thickness >= 2.0);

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
            assert!(themed.tooltip.border.width() >= 2.0);
            assert!(themed.tooltip.shadow.is_none());
        }
    }
}
