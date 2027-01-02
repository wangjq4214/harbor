use super::*;
use harbor_app::command::ConfirmationCommand;
use harbor_app::overlay::confirmation::{ConfirmationOverlayState, ConfirmationRequest};
use harbor_app::overlay::notifications::ConfigurationNoticeSource;
use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings, Palette};
use harbor_widget::ext::Primitive;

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

        // Open Command Palette: must degrade to opaque solid surface without Liquid Glass.
        controller.open_palette();
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        assert!(
            !delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
            "opaque/high-contrast mode ({mode:?}) must not emit Glass on palette"
        );
        assert!(
            delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Quad { paint: Paint::Solid(color), .. } if color.a == 1.0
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
                .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
            "opaque/high-contrast confirmation must not emit Glass"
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
                AppCommand::Confirmation(ConfirmationCommand::Cancel),
                generation,
            )]
        );
        assert!(controller.close_confirmation(generation));
    }
}

#[test]
fn active_inactive_state_and_light_dark_presets_update_chrome_without_altering_terminal_palette() {
    let light_terminal = Palette {
        background: harbor_config::Rgba::from_rgb8(0xef, 0xf1, 0xf5),
        ..Palette::default()
    };
    let (engine, controller, mut runtime) = appearance_controller(
        AppearanceSettings {
            mode: AppearanceMode::Light,
            reduced_transparency: AccessibilityOverride::Disabled,
            reduced_motion: AccessibilityOverride::Disabled,
        },
        true,
    );
    controller.publish_terminal_palette(light_terminal);
    let custom_palette = Palette::default();
    controller.publish_configuration_notice(
        ConfigurationNoticeSource::Reload,
        Some("Theme check".into()),
    );
    runtime.update(Instant::now());

    // Capture notification foreground color while window is active in Light mode over Light terminal.
    let active_text_color = runtime
        .pending_delta()
        .unwrap()
        .added
        .iter()
        .chain(&runtime.pending_delta().unwrap().modified)
        .find_map(|item| match &item.primitive {
            Primitive::Text { text, color, .. } if text.as_ref() == "Theme check" => Some(*color),
            _ => None,
        })
        .expect("notification detail text");
    assert!(
        active_text_color.r < 0.2,
        "light mode over light terminal uses dark ink"
    );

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

    // Switching terminal background to default Dark flips the translucent notification card to Dark tone.
    controller.set_window_active(true);
    controller.publish_terminal_palette(custom_palette);
    runtime.update(Instant::now());
    let delta = runtime.pending_delta().unwrap();
    let flipped_text_color = delta
        .modified
        .iter()
        .chain(&delta.added)
        .find_map(|item| match &item.primitive {
            Primitive::Text { text, color, .. } if text.as_ref() == "Theme check" => Some(*color),
            _ => None,
        })
        .expect("flipped notification detail text");
    assert!(
        flipped_text_color.r > 0.8,
        "light mode notification over dark terminal flips to light ink, got {flipped_text_color:?}"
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
                Primitive::Glass {
                    corner_radii, spec, ..
                } if spec.variant() == GlassVariant::Regular => Some(corner_radii),
                _ => None,
            })
            .collect();
        let rail_glass_count = items
            .iter()
            .filter(|item| {
                matches!(
                    item.primitive,
                    Primitive::Glass {
                        corner_radii,
                        spec,
                        ..
                    } if corner_radii == [12.0; 4]
                        && spec.variant() == GlassVariant::Clear
                )
            })
            .count();
        assert!(
            rail_glass_count <= 1,
            "expanded docked rail may emit at most 1 12dp Clear selection capsule (got {rail_glass_count})"
        );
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
    }
}

#[test]
fn translucent_workspace_overlays_emit_only_outer_floating_glass_with_zero_nested_glass() {
    use harbor_app::overlay::confirmation::ConfirmationRequest;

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
                .filter(|item| {
                    matches!(
                        item.primitive,
                        Primitive::Glass { spec, .. }
                            if spec.variant() == GlassVariant::Regular
                    )
                })
                .count();
            assert_eq!(
                glass_count, expected_glass,
                "{mode:?} {label}: expected {expected_glass} outer floating Glass primitive(s), got {glass_count}"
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
                        Primitive::Glass { .. } | Primitive::ProgressiveBlur { .. }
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

fn find_text_color(runtime: &Runtime, needle: &str) -> Color {
    let delta = runtime.pending_delta().unwrap();
    delta
        .added
        .iter()
        .chain(&delta.modified)
        .find_map(|item| match &item.primitive {
            Primitive::Text { text, color, .. } if text.as_ref() == needle => Some(*color),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected text primitive {needle:?}"))
}

fn find_tooltip_presentation(
    runtime: &Runtime,
    needle: &str,
) -> (Color, Option<bool>, Option<Color>, Option<f32>) {
    let delta = runtime.pending_delta().unwrap();
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    let (text_origin, text_color) = items
        .iter()
        .rev()
        .find_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if text.as_ref() == needle => Some((*origin, *color)),
            _ => None,
        })
        .unwrap_or_else(|| {
            let texts: Vec<_> = items
                .iter()
                .filter_map(|item| match &item.primitive {
                    Primitive::Text { text, .. } => Some(text.as_ref()),
                    _ => None,
                })
                .collect();
            panic!(
                "expected tooltip text {needle:?}; hovered={:?}; texts={texts:?}",
                runtime.input().hovered()
            )
        });
    // Match the tooltip's own compact container rect (never a full-window backdrop or underlying row).
    let is_tooltip_rect = |rect: Rect| {
        rect.contains(text_origin) && rect.size().width <= 320.0 && rect.size().height <= 80.0
    };
    let glass = items.iter().rev().find_map(|item| match item.primitive {
        Primitive::Glass { rect, spec, .. } if is_tooltip_rect(rect) => {
            Some((rect, spec.is_dark()))
        }
        _ => None,
    });
    let glass_is_dark = glass.map(|(_, is_dark)| is_dark);
    let matches_surface = |rect: Rect| match glass {
        Some((glass_rect, _)) => rect == glass_rect,
        None => is_tooltip_rect(rect),
    };
    let quad_bg = items.iter().rev().find_map(|item| match item.primitive {
        Primitive::Quad {
            rect,
            paint: Paint::Solid(color),
            ..
        } if matches_surface(rect) && color.a > 0.0 => Some(color),
        _ => None,
    });
    let border_width = items.iter().rev().find_map(|item| match item.primitive {
        Primitive::Border { rect, width, .. } if matches_surface(rect) => Some(width),
        _ => None,
    });
    (text_color, glass_is_dark, quad_bg, border_width)
}

fn rect_center(rect: Rect) -> Point {
    Point::new(
        (rect.min.x + rect.max.x) / 2.0,
        (rect.min.y + rect.max.y) / 2.0,
    )
}

fn keyed_rect(runtime: &Runtime, key: &str) -> Rect {
    fiber_ids(runtime)
        .into_iter()
        .find_map(|id| {
            let fiber = runtime.arena().get(id).unwrap();
            fiber
                .key()
                .is_some_and(|candidate| candidate.text() == key)
                .then(|| fiber.layout_rect().unwrap())
        })
        .unwrap_or_else(|| panic!("mounted keyed widget `{key}`"))
}

fn hover_point(runtime: &mut Runtime, point: Point) {
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        point,
        PointerPhase::Move,
        PointerButton::Left,
        77,
    )));
    runtime.update(Instant::now());
}

#[test]
fn notifications_adapt_to_terminal_luminance_and_degrade_when_opaque() {
    let dark_bg = Palette {
        background: harbor_config::Rgba::from_rgb8(0x1e, 0x1e, 0x2e),
        ..Palette::default()
    };
    let light_bg = Palette {
        background: harbor_config::Rgba::from_rgb8(0xef, 0xf1, 0xf5),
        ..Palette::default()
    };

    for (mode, bg, expect_dark) in [
        (AppearanceMode::Dark, dark_bg, true),
        (AppearanceMode::Dark, light_bg, false),
        (AppearanceMode::Light, light_bg, false),
        (AppearanceMode::Light, dark_bg, true),
    ] {
        let (_engine, controller, mut runtime) = appearance_controller(
            AppearanceSettings {
                mode,
                reduced_transparency: AccessibilityOverride::Disabled,
                reduced_motion: AccessibilityOverride::Enabled,
            },
            true,
        );
        controller.publish_terminal_palette(bg);
        controller.publish_configuration_notice(
            ConfigurationNoticeSource::Reload,
            Some("Adaptive notice".into()),
        );
        runtime.update(Instant::now());

        let title_color = find_text_color(&runtime, "Configuration reload");
        let detail_color = find_text_color(&runtime, "Adaptive notice");
        let delta = runtime.pending_delta().unwrap();
        let (card_rect, card_glass_dark) = delta
            .added
            .iter()
            .chain(&delta.modified)
            .find_map(|item| match item.primitive {
                Primitive::Glass { rect, spec, .. } if spec.variant() == GlassVariant::Regular => {
                    Some((rect, spec.is_dark()))
                }
                _ => None,
            })
            .expect("translucent notification glass");
        let close_color = delta
            .added
            .iter()
            .chain(&delta.modified)
            .find_map(|item| match item.primitive {
                Primitive::Icon {
                    icon: LucideIcon::X,
                    rect,
                    color,
                } if card_rect.contains(rect.min) => Some(color),
                _ => None,
            })
            .expect("notification close icon");

        assert_eq!(card_glass_dark, expect_dark, "{mode:?} glass polarity");
        if expect_dark {
            assert!(title_color.r > 0.8, "{mode:?} dark title {title_color:?}");
            assert!(
                detail_color.r > 0.8,
                "{mode:?} dark detail {detail_color:?}"
            );
            assert!(close_color.r > 0.8, "{mode:?} dark close {close_color:?}");
        } else {
            assert!(title_color.r < 0.2, "{mode:?} light title {title_color:?}");
            assert!(
                detail_color.r < 0.2,
                "{mode:?} light detail {detail_color:?}"
            );
            assert!(close_color.r < 0.2, "{mode:?} light close {close_color:?}");
        }
    }

    for (mode, reduced_transparency, software_renderer, expect_dark_ink) in [
        (
            AppearanceMode::HighContrast,
            AccessibilityOverride::System,
            false,
            false,
        ),
        (
            AppearanceMode::Light,
            AccessibilityOverride::Enabled,
            false,
            true,
        ),
        (
            AppearanceMode::Dark,
            AccessibilityOverride::Disabled,
            true,
            false,
        ),
    ] {
        let (_engine, controller, mut runtime) = appearance_controller(
            AppearanceSettings {
                mode,
                reduced_transparency,
                reduced_motion: AccessibilityOverride::Enabled,
            },
            true,
        );
        controller.set_software_renderer(software_renderer);
        // Opposing terminal bg must NOT flip opaque/HC/WARP notifications.
        controller.publish_terminal_palette(if expect_dark_ink { dark_bg } else { light_bg });
        controller.publish_configuration_notice(
            ConfigurationNoticeSource::Reload,
            Some("Opaque notice".into()),
        );
        runtime.update(Instant::now());

        let detail_color = find_text_color(&runtime, "Opaque notice");
        let delta = runtime.pending_delta().unwrap();
        let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
        assert!(
            !items
                .iter()
                .any(|item| matches!(item.primitive, Primitive::Glass { .. })),
            "opaque/HC/WARP notification must emit 0 glass"
        );
        assert!(
            items.iter().any(|item| matches!(
                item.primitive,
                Primitive::Border { width, .. } if width > 0.0
            )),
            "opaque/HC/WARP notification must render a crisp border"
        );
        assert_eq!(detail_color.r < 0.2, expect_dark_ink);
    }
}

#[test]
fn tooltips_adapt_to_terminal_luminance_and_degrade_when_opaque() {
    use harbor_app::scratchpad::ScratchpadMetadata;

    let dark_bg = Palette {
        background: harbor_config::Rgba::from_rgb8(0x1e, 0x1e, 0x2e),
        ..Palette::default()
    };
    let light_bg = Palette {
        background: harbor_config::Rgba::from_rgb8(0xef, 0xf1, 0xf5),
        ..Palette::default()
    };

    // Translucent matrix: Light+Dark bg flips to Dark, Dark+Light bg flips to Light.
    for (mode, bg, expect_dark) in [
        (AppearanceMode::Light, dark_bg, true),
        (AppearanceMode::Dark, light_bg, false),
    ] {
        let (_engine, controller, mut runtime) = appearance_controller(
            AppearanceSettings {
                mode,
                reduced_transparency: AccessibilityOverride::Disabled,
                reduced_motion: AccessibilityOverride::Enabled,
            },
            true,
        );
        controller.publish_terminal_palette(bg);
        runtime.update(Instant::now());

        // 1. Docked tab rail tooltip.
        let tab_rect = keyed_rect(&runtime, "terminal-tab-1");
        hover_point(&mut runtime, rect_center(tab_rect));
        let (fg, glass_dark, quad_bg, _) = find_tooltip_presentation(&runtime, "Terminal 1");
        assert_eq!(glass_dark, Some(expect_dark), "docked tab tooltip glass");
        assert_eq!(fg.r > 0.5, expect_dark, "docked tab tooltip fg {fg:?}");
        assert!(quad_bg.is_none(), "glass tooltip must stay transparent");

        // 2. SearchBar tooltip.
        controller.open_search(SessionId(1));
        runtime.update(Instant::now());
        let case_rect = runtime
            .pending_delta()
            .unwrap()
            .added
            .iter()
            .chain(&runtime.pending_delta().unwrap().modified)
            .find_map(|item| match item.primitive {
                Primitive::Icon {
                    icon: LucideIcon::CaseSensitive,
                    rect,
                    ..
                } => Some(rect),
                _ => None,
            })
            .expect("search case button icon");
        hover_point(&mut runtime, rect_center(case_rect));
        let (fg, glass_dark, quad_bg, _) = find_tooltip_presentation(&runtime, "Match case (On)");
        assert_eq!(glass_dark, Some(expect_dark), "search bar tooltip glass");
        assert_eq!(fg.r > 0.5, expect_dark, "search bar tooltip fg {fg:?}");
        assert!(quad_bg.is_none(), "glass tooltip must stay transparent");
        controller.close_search();
        runtime.update(Instant::now());

        // 3. Scratchpad header button tooltip.
        #[allow(clippy::arc_with_non_send_sync)]
        let sp_engine = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            4,
            20,
            std::io::empty(),
            Writer(Arc::new(Mutex::new(Vec::new()))),
            || true,
        )));
        let (sp_bridge, _sp_handle) = remote_bridge_with_terminal(99, sp_engine);
        controller.scratchpad().request_open_on_attach();
        controller.scratchpad().sync_session(
            Some(ScratchpadMetadata {
                session_id: SessionId(99),
                title: "pwsh".to_owned(),
                unread: false,
                needs_attention: false,
            }),
            Some(sp_bridge),
            Instant::now(),
        );
        runtime.update(Instant::now());
        let promote_rect = keyed_rect(&runtime, "scratchpad-promote-button");
        hover_point(&mut runtime, rect_center(promote_rect));
        let (fg, glass_dark, quad_bg, _) = find_tooltip_presentation(&runtime, "Promote to tab");
        assert_eq!(glass_dark, Some(expect_dark), "scratchpad tooltip glass");
        assert_eq!(fg.r > 0.5, expect_dark, "scratchpad tooltip fg {fg:?}");
        assert!(quad_bg.is_none(), "glass tooltip must stay transparent");
        controller.scratchpad().minimize(Instant::now());
        runtime.update(Instant::now());

        // 4. Tab context menu color swatch tooltip.
        let _menu_focus = controller.open_tab_context_menu(TabId(1), (120.0, 64.0));
        runtime.update(Instant::now());
        let swatch_rect = keyed_rect(&runtime, "tab-menu-color-red");
        hover_point(&mut runtime, rect_center(swatch_rect));
        let (fg, glass_dark, quad_bg, _) = find_tooltip_presentation(&runtime, "Red");
        assert_eq!(
            glass_dark,
            Some(expect_dark),
            "tab popup swatch tooltip glass"
        );
        assert_eq!(
            fg.r > 0.5,
            expect_dark,
            "tab popup swatch tooltip fg {fg:?}"
        );
        assert!(quad_bg.is_none(), "glass tooltip must stay transparent");
    }

    // Opaque / HighContrast / WARP matrix: keep configured app preset with solid fill + border + 0 glass.
    for (mode, reduced_transparency, software_renderer, expect_dark_ink) in [
        (
            AppearanceMode::HighContrast,
            AccessibilityOverride::System,
            false,
            false,
        ),
        (
            AppearanceMode::Light,
            AccessibilityOverride::Enabled,
            false,
            true,
        ),
        (
            AppearanceMode::Dark,
            AccessibilityOverride::Disabled,
            true,
            false,
        ),
    ] {
        let (_engine, controller, mut runtime) = appearance_controller(
            AppearanceSettings {
                mode,
                reduced_transparency,
                reduced_motion: AccessibilityOverride::Enabled,
            },
            true,
        );
        controller.set_software_renderer(software_renderer);
        controller.publish_terminal_palette(if expect_dark_ink { dark_bg } else { light_bg });
        runtime.update(Instant::now());

        let tab_rect = keyed_rect(&runtime, "terminal-tab-1");
        hover_point(&mut runtime, rect_center(tab_rect));
        let (fg, glass_dark, quad_bg, border_width) =
            find_tooltip_presentation(&runtime, "Terminal 1");
        assert!(
            glass_dark.is_none(),
            "opaque/HC/WARP tooltip must emit 0 glass"
        );
        assert!(
            quad_bg.is_some_and(|c| c.a == 1.0),
            "opaque/HC/WARP tooltip must have solid background, got {quad_bg:?}"
        );
        assert!(
            border_width.is_some_and(|w| w > 0.0),
            "opaque/HC/WARP tooltip must have visible border"
        );
        assert_eq!(fg.r < 0.2, expect_dark_ink);
    }
}
