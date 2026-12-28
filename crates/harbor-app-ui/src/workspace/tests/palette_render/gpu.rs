use super::*;

// Orthogonal DPI x surface-format coverage: exercises every supported scale
// (1.0x, 1.5x, 2.0x) and both linear/sRGB formats without full Cartesian duplication.
const DPI_FORMAT_MATRIX: &[(f32, wgpu::TextureFormat)] = &[
    (1.0, wgpu::TextureFormat::Bgra8Unorm),
    (1.0, wgpu::TextureFormat::Bgra8UnormSrgb),
    (1.5, wgpu::TextureFormat::Bgra8UnormSrgb),
    (2.0, wgpu::TextureFormat::Bgra8UnormSrgb),
];

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn palette_selection_pixels_have_visible_rounded_cutouts_and_optical_edges_at_multiple_dpi() {
    let (device, queue) = crate::test_gpu::device();
    for &(scale, format) in DPI_FORMAT_MATRIX {
        {
            let (_tabs, controller, mut runtime, _) = fixture();
            let viewport = Viewport::new((1000.0 * scale) as u32, (600.0 * scale) as u32, scale);
            runtime.set_viewport(viewport.clone());
            runtime.init_renderer(&device, format);
            controller.open_palette();
            let root = controller.clone();
            runtime.set_root(move |cx: &mut BuildCx| {
                let state = root.store.watch(cx).clone();
                let palette = state.popups.get::<palette::PaletteState>().unwrap();
                let panel = crate::palette::render_with_appearance(
                    cx,
                    &root,
                    &validate_keybindings(&harbor_config::RawKeybindings::default()).unwrap(),
                    palette,
                    harbor_app::workspace::ResolvedAppearance::default(),
                );
                Stack::new()
                    .push_child(View::leaf(TestBackdrop))
                    .push_child(panel)
                    .build(cx)
            });
            runtime.update(Instant::now());
            let row = row_surface(&runtime, 0.10).unwrap();
            let selected = render(&device, &queue, &mut runtime, viewport.clone(), format);
            let mut state = controller.store.state().read().clone();
            state
                .popups
                .update::<palette::PaletteState>(|palette| palette.selected = 1);
            controller.store.set_state(state);
            runtime.update(Instant::now());
            assert!(
                row_surface(&runtime, 0.10).unwrap().min.y > row.min.y,
                "reference frame deselects the first row"
            );
            let baseline = render(&device, &queue, &mut runtime, viewport.clone(), format);
            if let Ok(directory) = std::env::var("HARBOR_PALETTE_EVIDENCE_DIR") {
                std::fs::create_dir_all(&directory).unwrap();
                std::fs::write(
                    std::path::Path::new(&directory)
                        .join(format!("selected-{scale}-{format:?}.bgra")),
                    &selected,
                )
                .unwrap();
            }
            let pixel = |pixels: &[u8], x: f32, y: f32| {
                let offset = (((y * scale) as u32 * viewport.physical_size.0 + (x * scale) as u32)
                    * 4) as usize;
                pixels[offset..offset + 4].to_vec()
            };
            assert_ne!(
                pixel(&selected, row.min.x + 1.0, (row.min.y + row.max.y) / 2.0),
                pixel(&baseline, row.min.x + 1.0, (row.min.y + row.max.y) / 2.0),
                "ancestor clip packing must not slice off the straight optical side"
            );
            for (x, y) in [
                (row.min.x + 2.0, row.min.y + 2.0),
                (row.max.x - 3.0, row.min.y + 2.0),
                (row.min.x + 2.0, row.max.y - 3.0),
                (row.max.x - 3.0, row.max.y - 3.0),
            ] {
                let actual = pixel(&selected, x, y);
                let original = pixel(&baseline, x, y);
                assert!(
                    actual
                        .iter()
                        .zip(&original)
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "round corners must expose the original backdrop at scale {scale}, ({x}, {y}): {actual:?} vs {original:?}"
                );
            }
            let x = (row.min.x + row.max.x) / 2.0;
            assert_ne!(
                pixel(&selected, x, row.min.y + 1.0),
                pixel(&baseline, x, row.min.y + 1.0),
                "optical rim must be visible"
            );
            assert_ne!(
                pixel(&selected, x, row.min.y + 15.0),
                pixel(&baseline, x, row.min.y + 15.0),
                "glass remains distinguishable from the panel"
            );
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn search_button_hover_pixels_are_visible_local_and_revert_at_multiple_dpi() {
    let (device, queue) = crate::test_gpu::device();
    for &(scale, format) in DPI_FORMAT_MATRIX {
        {
            let (_tabs, controller, mut runtime, _) = fixture();
            let viewport = Viewport::new((1000.0 * scale) as u32, (600.0 * scale) as u32, scale);
            runtime.set_viewport(viewport.clone());
            runtime.init_renderer(&device, format);
            controller.open_search(SessionId(1));
            let root = controller.clone();
            runtime.set_root(move |cx: &mut BuildCx| {
                let state = root.store.watch(cx).clone();
                let search = state.popups.get::<SearchUiState>().unwrap();
                let panel = search_bar(cx, &root, search, state.popups.generation().unwrap());
                Stack::new()
                    .push_child(View::leaf(TestBackdrop))
                    .push_child(panel)
                    .build(cx)
            });
            runtime.update(Instant::now());
            let delta = runtime.pending_delta().unwrap();
            let mut buttons: Vec<_> = delta
                .added
                .iter()
                .filter_map(|item| match item.primitive {
                    Primitive::Quad { rect, .. } if rect.size() == Size::new(28.0, 28.0) => {
                        Some(rect)
                    }
                    _ => None,
                })
                .collect();
            buttons.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
            assert_eq!(buttons.len(), 6);
            let baseline = render(&device, &queue, &mut runtime, viewport.clone(), format);
            let hovered_buttons: Vec<_> = if scale == 1.0 {
                buttons[1..].iter().collect()
            } else {
                vec![&buttons[1], &buttons[buttons.len() - 1]]
            };
            for rect in hovered_buttons {
                runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                    Point::new(rect.min.x + 1.0, rect.min.y + 14.0),
                    PointerPhase::Move,
                    PointerButton::Left,
                    93,
                )));
                runtime.update(Instant::now());
                let tooltip_rects: Vec<_> = runtime
                    .pending_delta()
                    .into_iter()
                    .flat_map(|d| d.added.iter().chain(&d.modified))
                    .filter_map(|item| match item.primitive {
                        Primitive::Glass {
                            rect: hint_rect,
                            corner_radii,
                            spec,
                            ..
                        } if corner_radii == [6.0; 4] && !rect.contains(hint_rect.min) => {
                            let outset = harbor_widget::outset(
                                &spec.resolve_recipe(
                                    hint_rect.size().width.min(hint_rect.size().height),
                                ),
                                1.0,
                            );
                            Some(Rect::from_min_size(
                                Point::new(
                                    hint_rect.min.x - outset.left,
                                    hint_rect.min.y - outset.top,
                                ),
                                Size::new(
                                    hint_rect.size().width + outset.left + outset.right,
                                    hint_rect.size().height + outset.top + outset.bottom,
                                ),
                            ))
                        }
                        Primitive::Quad {
                            rect: hint_rect,
                            corner_radii,
                            ..
                        } if corner_radii == [4.0; 4] && !rect.contains(hint_rect.min) => {
                            Some(hint_rect)
                        }
                        _ => None,
                    })
                    .collect();
                let hovered = render(&device, &queue, &mut runtime, viewport.clone(), format);
                let mut changed = 0;
                for (index, (before, after)) in baseline
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(hovered.as_chunks::<4>().0.iter())
                    .enumerate()
                {
                    if before == after {
                        continue;
                    }
                    let x = (index as u32 % viewport.physical_size.0) as f32 / scale;
                    let y = (index as u32 / viewport.physical_size.0) as f32 / scale;
                    // Ignore the one-physical-pixel antialiasing boundary and the hovered button's tooltip portal.
                    let edge = 1.0 / scale;
                    let in_tooltip = tooltip_rects.iter().any(|t| {
                        x >= t.min.x - edge
                            && x <= t.max.x + edge
                            && y >= t.min.y - edge
                            && y <= t.max.y + edge
                    });
                    if in_tooltip {
                        continue;
                    }
                    if x < rect.min.x - edge
                        || x > rect.max.x + edge
                        || y < rect.min.y - edge
                        || y > rect.max.y + edge
                    {
                        assert_eq!(
                            before, after,
                            "hover must not change pixels outside the button"
                        );
                    } else if before != after {
                        changed += 1;
                    }
                }
                assert!(
                    changed > (100.0 * scale * scale) as usize,
                    "glass must visibly cover the control, not only change the icon"
                );
                let offset = ((((rect.min.y + 14.0) * scale) as u32 * viewport.physical_size.0
                    + ((rect.min.x + 1.0) * scale) as u32)
                    * 4) as usize;
                assert_ne!(
                    &baseline[offset..offset + 4],
                    &hovered[offset..offset + 4],
                    "the optical side must survive ancestor clipping"
                );
                runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
                    Point::new(0.0, 0.0),
                    PointerPhase::Move,
                    PointerButton::Left,
                    93,
                )));
                runtime.update(Instant::now());
                let restored = render(&device, &queue, &mut runtime, viewport.clone(), format);
                assert_eq!(
                    baseline, restored,
                    "leaving restores the original frame exactly"
                );
                assert!(controller.drain_actions().is_empty());
            }
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn notification_material_pixels_are_local_rounded_and_retained_at_multiple_dpi() {
    let (device, queue) = crate::test_gpu::device();
    for &(scale, format) in DPI_FORMAT_MATRIX {
        {
            let mut runtime = Runtime::new();
            let viewport = Viewport::new((1000.0 * scale) as u32, (600.0 * scale) as u32, scale);
            runtime.set_viewport(viewport.clone());
            runtime.init_renderer(&device, format);
            runtime.set_root(View::leaf(TestBackdrop));
            runtime.update(Instant::now());
            let background = render(&device, &queue, &mut runtime, viewport.clone(), format);
            runtime.set_root(|cx: &mut BuildCx| {
                Stack::new()
                    .push_child(View::leaf(TestBackdrop))
                    .push_child(crate::notifications::configuration_notification(
                        "Configuration reload",
                        "Invalid settings remain visible".into(),
                        0.0,
                        || {},
                    ))
                    .build(cx)
            });
            runtime.update(Instant::now());
            let (panel, panel_spec) = runtime
                .pending_delta()
                .unwrap()
                .added
                .iter()
                .find_map(|item| match item.primitive {
                    Primitive::Glass { rect, spec, .. } => {
                        assert_eq!(
                            Some(spec),
                            crate::appearance::GlassAppearance::for_appearance(
                                harbor_app::workspace::ResolvedAppearance::default(),
                                false
                            )
                            .glass_spec
                        );
                        Some((rect, spec))
                    }
                    _ => None,
                })
                .expect("the actual notification must consume the shared material");
            let panel_outset = harbor_widget::outset(
                &panel_spec.resolve_recipe(panel.size().width.min(panel.size().height)),
                1.0,
            );
            let actual = render(&device, &queue, &mut runtime, viewport.clone(), format);
            let mut changed_inside = 0;
            for (index, (before, after)) in background
                .as_chunks::<4>()
                .0
                .iter()
                .zip(actual.as_chunks::<4>().0.iter())
                .enumerate()
            {
                if before == after {
                    continue;
                }
                let x = (index as u32 % viewport.physical_size.0) as f32 / scale;
                let y = (index as u32 / viewport.physical_size.0) as f32 / scale;
                let edge = 1.0 / scale;
                if x < panel.min.x - panel_outset.left - edge
                    || x > panel.max.x + panel_outset.right + edge
                    || y < panel.min.y - panel_outset.top - edge
                    || y > panel.max.y + panel_outset.bottom + edge
                {
                    assert_eq!(
                        before, after,
                        "notification must not filter outside its glass outset bounds"
                    );
                } else if before != after {
                    changed_inside += 1;
                }
            }
            assert!(
                changed_inside > (1000.0 * scale * scale) as usize,
                "the actual notification must visibly filter/fill the sampled background"
            );
            let pixel = |data: &[u8], x: f32, y: f32| {
                let offset = (((y * scale) as u32 * viewport.physical_size.0 + (x * scale) as u32)
                    * 4) as usize;
                data[offset..offset + 4].to_vec()
            };
            assert_ne!(
                pixel(&actual, panel.min.x, panel.min.y),
                pixel(&actual, panel.min.x + 20.0, panel.min.y + 10.0),
                "rounded corner must differ from the frosted glass interior"
            );
            assert_ne!(
                pixel(&actual, panel.min.x + 20.0, panel.min.y + 1.0),
                pixel(&background, panel.min.x + 20.0, panel.min.y + 1.0),
                "the geometric rim must remain visible"
            );
            assert_eq!(
                actual,
                render(&device, &queue, &mut runtime, viewport.clone(), format),
                "unchanged retained notification must reproduce the same pixels"
            );
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn quick_save_review_pixels_match_palette_glass_without_dimming_the_window() {
    let (device, queue) = crate::test_gpu::device();
    for &(scale, format) in DPI_FORMAT_MATRIX {
        {
            let (_tabs, controller, mut runtime, _) = fixture();
            let viewport = Viewport::new((1000.0 * scale) as u32, (600.0 * scale) as u32, scale);
            runtime.set_viewport(viewport.clone());
            runtime.init_renderer(&device, format);
            runtime.init_text_renderer(&device, &queue, format).unwrap();
            runtime.set_root(View::leaf(TestBackdrop));
            runtime.update(Instant::now());
            let baseline = render(&device, &queue, &mut runtime, viewport.clone(), format);

            let focus = controller.open_quick_save(harbor_app::QuickSaveDraft {
                source: SessionId(1),
                launch: harbor_config::ShellSettings::default(),
                project: Some(harbor_config::ProjectRecipe {
                    environment: harbor_config::ProjectEnvironment::LocalPwsh,
                    directory: "C:/synthetic-project".into(),
                    agent: None,
                }),
            });
            let root = controller.clone();
            runtime.set_root(move |cx: &mut BuildCx| {
                let state = root.store.watch(cx).clone();
                let panel = render_popup_with_appearance(
                    cx,
                    &root,
                    state.popups.active_ref().unwrap(),
                    &validate_keybindings(&harbor_config::RawKeybindings::default()).unwrap(),
                    state.popups.generation().unwrap(),
                    harbor_app::workspace::ResolvedAppearance::default(),
                );
                Stack::new()
                    .push_child(View::leaf(TestBackdrop))
                    .push_child(panel)
                    .build(cx)
            });
            runtime.request_focus(&focus);
            runtime.update(Instant::now());
            let delta = runtime.pending_delta().unwrap();
            let check = delta
                .added
                .iter()
                .chain(&delta.modified)
                .find_map(|item| match item.primitive {
                    Primitive::Icon {
                        icon: LucideIcon::Check,
                        rect,
                        ..
                    } => Some(rect),
                    _ => None,
                })
                .expect("naming advance checkmark");
            let naming = render(&device, &queue, &mut runtime, viewport.clone(), format);
            capture_quick_save("quick-save-naming", scale, format, &viewport, &naming);
            row_pointer(
                &mut runtime,
                Point::new(
                    (check.min.x + check.max.x) / 2.0,
                    (check.min.y + check.max.y) / 2.0,
                ),
                PointerPhase::Move,
            );
            runtime.update(Instant::now());
            let hovered = render(&device, &queue, &mut runtime, viewport.clone(), format);
            assert_ne!(
                naming, hovered,
                "naming checkmark must reveal search-like hover feedback"
            );
            capture_quick_save(
                "quick-save-naming-hover",
                scale,
                format,
                &viewport,
                &hovered,
            );
            row_pointer(&mut runtime, Point::ZERO, PointerPhase::Move);
            runtime.update(Instant::now());
            replace(&mut runtime, "Palette-like glass");
            tap(&mut runtime, Key::Enter);
            let request = take_one(&controller);
            assert_eq!(request.command, AppCommand::AdvanceQuickSave);
            runtime.request_focus(&controller.navigate_quick_save(request).unwrap());
            runtime.update(Instant::now());
            let delta = runtime.pending_delta().unwrap();
            let panel = delta
                .added
                .iter()
                .chain(&delta.modified)
                .find_map(|item| match item.primitive {
                    Primitive::Glass { rect, .. } => Some(rect),
                    _ => None,
                })
                .expect("review glass panel");
            let (title_origin, title_scale) = delta
                .added
                .iter()
                .chain(&delta.modified)
                .filter_map(|item| item.primitive.text_run())
                .find_map(|(text, origin, _, scale)| {
                    (text == "Save preset").then_some((origin, scale))
                })
                .expect("review heading");
            let title_height = runtime.text_metrics().line_height * title_scale;
            let review = render(&device, &queue, &mut runtime, viewport.clone(), format);

            capture_quick_save("quick-save", scale, format, &viewport, &review);

            // The reference has the same bounds and palette recipe, but no review content.
            runtime.set_root(move |cx: &mut BuildCx| {
                let content = ConstrainedBox::new()
                    .min_width(panel.size().width)
                    .max_width(panel.size().width)
                    .min_height(panel.size().height)
                    .max_height(panel.size().height)
                    .build(cx);
                let glass = GlassAppearance::for_appearance(
                    harbor_app::workspace::ResolvedAppearance::default(),
                    true,
                )
                .panel(cx, content);
                let aligned = Align::new(harbor_widget::Alignment2D::new(
                    harbor_widget::PositionAlignment::Center,
                    harbor_widget::PositionAlignment::Start,
                ))
                .insets(harbor_widget::Insets::all(12.0))
                .unwrap()
                .child(glass)
                .build(cx);
                Stack::new()
                    .push_child(View::leaf(TestBackdrop))
                    .push_child(aligned)
                    .build(cx)
            });
            runtime.update(Instant::now());
            let reference = render(&device, &queue, &mut runtime, viewport.clone(), format);
            let pixel = |pixels: &[u8], x: f32, y: f32| {
                let offset = (((y * scale) as u32 * viewport.physical_size.0 + (x * scale) as u32)
                    * 4) as usize;
                pixels[offset..offset + 4].to_vec()
            };
            assert!(
                (title_origin.y as u32..(title_origin.y + title_height) as u32).any(|y| {
                    (title_origin.x as u32..(title_origin.x + 100.0) as u32).any(|x| {
                        pixel(&review, x as f32, y as f32) != pixel(&reference, x as f32, y as f32)
                    })
                }),
                "real UI glyphs must be rendered, not only empty glass surfaces"
            );
            let middle_y = (panel.min.y + panel.max.y) / 2.0;
            let outside_x = (panel.min.x - 64.0).max(8.0);
            assert_eq!(
                pixel(&review, outside_x, middle_y),
                pixel(&baseline, outside_x, middle_y),
                "review must leave the window outside the glass outset undimmed"
            );
            for (x, y) in [
                (panel.max.x - 8.0, middle_y),
                ((panel.min.x + panel.max.x) / 2.0, panel.min.y + 6.0),
            ] {
                let actual = pixel(&review, x, y);
                let expected = pixel(&reference, x, y);
                assert!(
                    actual
                        .iter()
                        .zip(&expected)
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "review glass must match palette transparency at {scale}, {format:?}, ({x}, {y}): {actual:?} vs {expected:?}"
                );
            }
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn segmented_selection_and_hover_pixels_are_local_glass_with_no_separate_press() {
    use crate::appearance::design_system::{self as design, ControlRole};
    use harbor_widget::{SegmentedControl, Theme, ThemeProvider, signal::Signal};
    let (device, queue) = crate::test_gpu::device();
    for &(scale, format) in DPI_FORMAT_MATRIX {
        {
            let mut runtime = Runtime::new();
            let viewport = Viewport::new((600.0 * scale) as u32, (160.0 * scale) as u32, scale);
            runtime.set_viewport(viewport.clone());
            runtime.init_renderer(&device, format);
            runtime.init_text_renderer(&device, &queue, format).unwrap();
            let mut theme = design::theme(&Theme::default());
            let injected = Signal::new(theme.clone());
            let control = ThemeProvider::from_signal(injected.clone()).child(|cx: &mut BuildCx| {
                SegmentedControl::new(
                    [
                        ("local".into(), "Local pwsh".into()),
                        ("wsl".into(), "WSL bash".into()),
                        ("ssh".into(), "Direct SSH bash".into()),
                    ],
                    "local".into(),
                )
                .gap(design::LABEL_GAP)
                .unwrap()
                .style(design::control(cx, ControlRole::Selection))
                .unwrap()
                .build(cx)
            });
            runtime.set_root(
                Stack::new()
                    .push_child(View::leaf(TestBackdrop))
                    .push_child(
                        Align::new(harbor_widget::Alignment2D::CENTER).child(
                            ConstrainedBox::new()
                                .min_width(480.0)
                                .max_width(480.0)
                                .child(control),
                        ),
                    ),
            );
            runtime.update(Instant::now());
            let delta = runtime.pending_delta().unwrap();
            let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
            assert!(
                !items.iter().any(|item| matches!(
                    item.primitive,
                    Primitive::Backdrop { .. } | Primitive::Glass { .. }
                )),
                "interior SegmentedControl must not emit nested backdrop or glass primitives"
            );
            let surfaces: Vec<_> = items
                .iter()
                .filter_map(|item| match item.primitive {
                    Primitive::Quad {
                        rect,
                        paint: harbor_widget::Paint::Solid(color),
                        ..
                    } if color.a > 0.0 && rect.size().height < 40.0 => Some(rect),
                    _ => None,
                })
                .collect();
            assert_eq!(surfaces.len(), 1);
            let selection = surfaces[0];
            let glass = render(&device, &queue, &mut runtime, viewport.clone(), format);
            assert_eq!(
                glass,
                render(&device, &queue, &mut runtime, viewport.clone(), format),
                "static selected glass must not animate"
            );
            let wsl = fiber_ids(&runtime)
                .into_iter()
                .find_map(|id| {
                    let fiber = runtime.arena().get(id).unwrap();
                    fiber
                        .key()
                        .is_some_and(|key| key.text() == "wsl")
                        .then(|| fiber.layout_rect().unwrap())
                })
                .unwrap();
            assert!(selection.max.x < wsl.min.x);
            let center = Point::new((wsl.min.x + wsl.max.x) / 2.0, (wsl.min.y + wsl.max.y) / 2.0);
            row_pointer(&mut runtime, center, PointerPhase::Move);
            let hovered = render(&device, &queue, &mut runtime, viewport.clone(), format);
            capture_quick_save(
                "quick-save-segments-hover",
                scale,
                format,
                &viewport,
                &hovered,
            );
            let width = viewport.physical_size.0 as usize;
            let mut hover_changed = false;
            for (index, (actual, idle)) in hovered
                .as_chunks::<4>()
                .0
                .iter()
                .zip(glass.as_chunks::<4>().0)
                .enumerate()
            {
                if actual == idle {
                    continue;
                }
                // GPU fragment shading evaluates at the physical pixel center (+0.5 px).
                let point = Point::new(
                    ((index % width) as f32 + 0.5) / scale,
                    ((index / width) as f32 + 0.5) / scale,
                );
                let on_wsl = point.x >= wsl.min.x
                    && point.x <= wsl.max.x
                    && point.y >= wsl.min.y
                    && point.y <= wsl.max.y;
                if on_wsl {
                    hover_changed = true;
                } else {
                    assert_eq!(
                        actual, idle,
                        "hover must not alter selection, gaps or other segments (scale={scale}, format={format:?}, point={point:?}, wsl={wsl:?})"
                    );
                }
            }
            assert!(
                hover_changed,
                "hover highlight must be visible inside segment bounds"
            );
            row_pointer(&mut runtime, center, PointerPhase::Down);
            let pressed = render(&device, &queue, &mut runtime, viewport.clone(), format);
            assert!(
                hovered == pressed,
                "press must not add a different visual treatment"
            );
            row_pointer(&mut runtime, center, PointerPhase::Up);
            row_pointer(&mut runtime, Point::ZERO, PointerPhase::Move);
            let restored = render(&device, &queue, &mut runtime, viewport.clone(), format);
            assert!(
                restored == glass,
                "leaving hover restores the original pixels"
            );
            // Keep exactly the same labels, focus and geometry; remove only selection tint.
            theme.button.selected.background = Color::TRANSPARENT;
            injected.set(theme);
            runtime.update(Instant::now());
            let flat = render(&device, &queue, &mut runtime, viewport.clone(), format);
            let width = viewport.physical_size.0 as usize;
            let mut changed_inside = false;
            for (index, (actual, reference)) in glass
                .as_chunks::<4>()
                .0
                .iter()
                .zip(flat.as_chunks::<4>().0)
                .enumerate()
            {
                if actual == reference {
                    continue;
                }
                // GPU fragment shading evaluates at the physical pixel center (+0.5 px).
                let x = ((index % width) as f32 + 0.5) / scale;
                let y = ((index / width) as f32 + 0.5) / scale;
                let on_selection = x >= selection.min.x
                    && x <= selection.max.x
                    && y >= selection.min.y
                    && y <= selection.max.y;
                if on_selection {
                    changed_inside = true;
                } else {
                    assert_eq!(
                        actual, reference,
                        "selection fill must stay inside the selected block"
                    );
                }
            }
            assert!(
                changed_inside,
                "selected segment fill must be visibly painted"
            );
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn confirmation_overlay_pixels_render_glass_warning_icon_inset_preview_and_focus_at_multiple_dpi() {
    use harbor_app::confirmation::{ConfirmationOverlayState, ConfirmationRequest};
    let (device, queue) = crate::test_gpu::device();
    for (request_index, request) in [
        ConfirmationRequest::paste(
            24,
            (1..=24)
                .map(|i| format!("line {i:02} with enough text to wrap cleanly across columns"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        ConfirmationRequest::clipboard_write(
            "Tab 1 requests clipboard write (256 bytes)".into(),
            (1..=24)
                .map(|i| format!("osc52 payload row {i:02} content"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let matrix: &[(f32, wgpu::TextureFormat)] = if request_index == 0 {
            DPI_FORMAT_MATRIX
        } else {
            &[
                (1.0, wgpu::TextureFormat::Bgra8UnormSrgb),
                (2.0, wgpu::TextureFormat::Bgra8UnormSrgb),
            ]
        };
        for &(scale, format) in matrix {
            {
                let (_tabs, controller, mut runtime, _) = fixture();
                let viewport =
                    Viewport::new((1000.0 * scale) as u32, (640.0 * scale) as u32, scale);
                runtime.set_viewport(viewport.clone());
                runtime.init_renderer(&device, format);
                runtime.init_text_renderer(&device, &queue, format).unwrap();
                runtime.set_root(View::leaf(TestBackdrop));
                runtime.update(Instant::now());
                let baseline = render(&device, &queue, &mut runtime, viewport.clone(), format);

                let (generation, focus) = controller.open_confirmation(request.clone());
                let root = controller.clone();
                runtime.set_root(move |cx: &mut BuildCx| {
                    let state = root.store.watch(cx).clone();
                    let overlay = state
                        .popups
                        .get::<ConfirmationOverlayState>()
                        .unwrap()
                        .clone();
                    let appearance = harbor_app::workspace::ResolvedAppearance::default();
                    let theme = crate::appearance::design_system::theme_for(cx.theme(), appearance);
                    let root_for_child = root.clone();
                    let panel = harbor_widget::ThemeProvider::new(theme)
                        .expect("valid application theme")
                        .child(move |cx: &mut BuildCx| {
                            crate::confirmation::render_with_appearance(
                                cx,
                                &root_for_child,
                                &overlay,
                                generation,
                                appearance,
                            )
                        })
                        .build(cx);
                    Stack::new()
                        .push_child(View::leaf(TestBackdrop))
                        .push_child(panel)
                        .build(cx)
                });
                runtime.request_focus(&focus);
                runtime.update(Instant::now());

                let delta = runtime.pending_delta().unwrap();
                let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
                let panel = items
                    .iter()
                    .find_map(|item| match item.primitive {
                        Primitive::Glass { rect, spec, .. }
                            if Some(spec)
                                == GlassAppearance::for_appearance(
                                    harbor_app::workspace::ResolvedAppearance::default(),
                                    true,
                                )
                                .glass_spec =>
                        {
                            Some(rect)
                        }
                        _ => None,
                    })
                    .expect("confirmation glass panel");
                let pill_button_backdrops = items
                    .iter()
                    .filter(|item| {
                        matches!(
                            item.primitive,
                            Primitive::Backdrop { corner_radii, material: Some(_), .. }
                                if corner_radii
                                    == [crate::appearance::design_system::BUTTON_PILL_RADIUS; 4]
                        )
                    })
                    .count();
                assert_eq!(
                    pill_button_backdrops, 0,
                    "interior Cancel/Deny and Paste/Allow buttons must not emit nested backdrop passes inside glass confirmation"
                );
                let icon_rect = items
                    .iter()
                    .find_map(|item| match item.primitive {
                        Primitive::Icon {
                            icon: LucideIcon::TriangleAlert,
                            rect,
                            ..
                        } => Some(rect),
                        _ => None,
                    })
                    .expect("warning TriangleAlert icon");
                let has_border = items
                    .iter()
                    .any(|item| matches!(item.primitive, Primitive::Border { .. }));
                assert!(has_border, "inset preview border or focus ring expected");
                assert!(
                    items.iter().any(|item| matches!(
                        item.primitive,
                        Primitive::Quad { rect, corner_radii: [r, ..], .. }
                            if r == 3.0 && rect.size().height >= 24.0
                    )),
                    "overflowing preview must render ScrollView scrollbar thumb"
                );

                let actual = render(&device, &queue, &mut runtime, viewport.clone(), format);
                let pixel = |pixels: &[u8], x: f32, y: f32| {
                    let offset = (((y * scale) as u32 * viewport.physical_size.0
                        + (x * scale) as u32)
                        * 4) as usize;
                    pixels[offset..offset + 4].to_vec()
                };

                // Outside panel glass shadow outset remains completely undimmed (no full-window dark scrim).
                let outside_x = (panel.min.x - 64.0).max(8.0);
                assert_eq!(
                    pixel(&actual, outside_x, (panel.min.y + panel.max.y) / 2.0),
                    pixel(&baseline, outside_x, (panel.min.y + panel.max.y) / 2.0),
                    "outside confirmation panel must remain undimmed at {scale}x {format:?}"
                );

                // Warning icon strokes are visible inside icon_rect.
                let icon_changed =
                    ((icon_rect.min.y * scale) as u32..(icon_rect.max.y * scale) as u32).any(|y| {
                        ((icon_rect.min.x * scale) as u32..(icon_rect.max.x * scale) as u32).any(
                            |x| {
                                let off = ((y * viewport.physical_size.0 + x) * 4) as usize;
                                actual[off..off + 4] != baseline[off..off + 4]
                            },
                        )
                    });
                assert!(icon_changed, "warning icon must render pixels at {scale}x");
            }
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn confirmation_overlay_wraps_proportional_english_and_cjk_near_full_preview_width() {
    use harbor_app::confirmation::{ConfirmationOverlayState, ConfirmationRequest};
    let (device, queue) = crate::test_gpu::device();
    let (_tabs, controller, mut runtime, _) = fixture();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(1000, 640, 1.0);
    runtime.set_viewport(viewport.clone());
    runtime.init_renderer(&device, format);
    runtime.init_text_renderer(&device, &queue, format).unwrap();

    let request =
        ConfirmationRequest::paste(2, format!("{}\n{}", "a".repeat(140), "你".repeat(60)));
    let (generation, focus) = controller.open_confirmation(request);
    let root = controller.clone();
    runtime.set_root(move |cx: &mut BuildCx| {
        let state = root.store.watch(cx).clone();
        let overlay = state
            .popups
            .get::<ConfirmationOverlayState>()
            .unwrap()
            .clone();
        let appearance = harbor_app::workspace::ResolvedAppearance::default();
        let theme = crate::appearance::design_system::theme_for(cx.theme(), appearance);
        let root_for_child = root.clone();
        let panel = harbor_widget::ThemeProvider::new(theme)
            .expect("valid application theme")
            .child(move |cx: &mut BuildCx| {
                crate::confirmation::render_with_appearance(
                    cx,
                    &root_for_child,
                    &overlay,
                    generation,
                    appearance,
                )
            })
            .build(cx);
        Stack::new()
            .push_child(View::leaf(TestBackdrop))
            .push_child(panel)
            .build(cx)
    });
    runtime.request_focus(&focus);
    runtime.update(Instant::now());

    let delta = runtime.pending_delta().unwrap();
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    let english_rows: Vec<&str> = items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Text { text, .. } if text.chars().all(|c| c == 'a') => Some(text.as_ref()),
            _ => None,
        })
        .collect();
    let cjk_rows: Vec<&str> = items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Text { text, .. } if text.chars().all(|c| c == '你') => Some(text.as_ref()),
            _ => None,
        })
        .collect();

    assert!(
        english_rows.len() >= 2,
        "140-char English line should wrap in 600px modal: {english_rows:?}"
    );
    assert!(
        english_rows[0].chars().count() > 65,
        "first English row wrapped prematurely (old cell_width cap was ~44): {:?}",
        english_rows[0].chars().count()
    );
    assert!(
        cjk_rows.len() >= 2,
        "60-char CJK line should wrap in 600px modal: {cjk_rows:?}"
    );
    assert!(
        cjk_rows[0].chars().count() > 34,
        "first CJK row wrapped prematurely (old cell_width cap was ~22): {:?}",
        cjk_rows[0].chars().count()
    );

    let _pixels = render(&device, &queue, &mut runtime, viewport, format);
}

fn capture_ppm(env_var: &str, filename: String, viewport: &Viewport, pixels: &[u8]) {
    // Opt-in, synthetic visual evidence; no captured terminal/user content.
    let Some(directory) = std::env::var_os(env_var) else {
        return;
    };
    let directory = std::path::PathBuf::from(directory);
    std::fs::create_dir_all(&directory).unwrap();
    let (width, height) = viewport.physical_size;
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    for bgra in pixels.as_chunks::<4>().0 {
        ppm.extend_from_slice(&[bgra[2], bgra[1], bgra[0]]);
    }
    std::fs::write(directory.join(filename), ppm).unwrap();
}

fn capture_quick_save(
    stage: &str,
    scale: f32,
    format: wgpu::TextureFormat,
    viewport: &Viewport,
    pixels: &[u8],
) {
    capture_ppm(
        "HARBOR_QUICK_SAVE_CAPTURE_DIR",
        format!("{stage}-{scale}-{format:?}.ppm"),
        viewport,
        pixels,
    );
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn unified_appearance_presets_and_opaque_fallback_render_cleanly_at_multiple_dpi() {
    use harbor_app::confirmation::ConfirmationRequest;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};

    let (device, queue) = crate::test_gpu::device();
    for scale in [1.0, 1.5, 2.0] {
        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        for (label, settings) in [
            (
                "dark",
                AppearanceSettings {
                    mode: AppearanceMode::Dark,
                    reduced_transparency: AccessibilityOverride::Disabled,
                    reduced_motion: AccessibilityOverride::Disabled,
                },
            ),
            (
                "light",
                AppearanceSettings {
                    mode: AppearanceMode::Light,
                    reduced_transparency: AccessibilityOverride::Disabled,
                    reduced_motion: AccessibilityOverride::Disabled,
                },
            ),
            (
                "high-contrast",
                AppearanceSettings {
                    mode: AppearanceMode::HighContrast,
                    reduced_transparency: AccessibilityOverride::System,
                    reduced_motion: AccessibilityOverride::Enabled,
                },
            ),
            (
                "opaque-dark",
                AppearanceSettings {
                    mode: AppearanceMode::Dark,
                    reduced_transparency: AccessibilityOverride::Enabled,
                    reduced_motion: AccessibilityOverride::Disabled,
                },
            ),
        ] {
            let (_tabs, controller, mut runtime, _) = fixture();
            controller.publish_appearance_config(settings);
            let viewport = Viewport::new((1000.0 * scale) as u32, (600.0 * scale) as u32, scale);
            runtime.set_viewport(viewport.clone());
            runtime.init_renderer(&device, format);
            runtime.init_text_renderer(&device, &queue, format).unwrap();
            let (generation, focus) = controller
                .open_confirmation(ConfirmationRequest::paste(2, "echo hello\nworld".into()));
            runtime.request_focus(&focus);

            let mut captured_states = Vec::new();
            for (state_label, active) in [("active", true), ("inactive", false)] {
                controller.set_window_active(active);
                runtime.update(Instant::now());

                let delta = runtime.pending_delta().unwrap();
                let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
                let has_glass = items.iter().any(|item| {
                    matches!(
                        item.primitive,
                        Primitive::Glass { .. }
                            | Primitive::Backdrop {
                                material: Some(_),
                                ..
                            }
                    )
                });
                if active {
                    if matches!(label, "dark" | "light") {
                        assert!(
                            has_glass,
                            "{label} ({state_label}) at {scale}x should render glass material"
                        );
                    } else {
                        assert!(
                            !has_glass,
                            "{label} ({state_label}) at {scale}x should degrade glass to opaque solid surface"
                        );
                    }
                }
                let pixels = render(&device, &queue, &mut runtime, viewport.clone(), format);
                assert_eq!(
                    pixels.len(),
                    (viewport.physical_size.0 * viewport.physical_size.1 * 4) as usize
                );
                capture_ppm(
                    "HARBOR_APPEARANCE_CAPTURE_DIR",
                    format!("{label}-{state_label}-{scale}x.ppm"),
                    &viewport,
                    &pixels,
                );
                captured_states.push(pixels);
            }
            assert_ne!(
                captured_states[0], captured_states[1],
                "{label} at {scale}x active vs inactive chrome should be visually distinguishable"
            );
            assert!(controller.close_confirmation(generation));
        }
    }
}

#[test]
#[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
fn tooltip_glass_and_opaque_fallback_render_cleanly_across_presets() {
    use harbor_app::workspace::{ResolvedAppearance, ResolvedAppearancePreset};
    let (device, queue) = crate::test_gpu::device();
    let presets = [
        ("dark", ResolvedAppearance::default(), true),
        (
            "light",
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Light,
                ..Default::default()
            },
            true,
        ),
        (
            "high-contrast",
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::HighContrast,
                ..Default::default()
            },
            false,
        ),
        (
            "dark-reduced-transparency",
            ResolvedAppearance {
                preset: ResolvedAppearancePreset::Dark,
                reduced_transparency: true,
                ..Default::default()
            },
            false,
        ),
    ];
    for (label, appearance, expect_glass) in presets {
        let mut runtime = Runtime::new();
        let viewport = Viewport::new(400, 160, 1.0);
        runtime.set_viewport(viewport.clone());
        runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8UnormSrgb);
        runtime
            .init_text_renderer(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb)
            .unwrap();
        let themed = crate::appearance::design_system::theme_for(
            &harbor_widget::Theme::default(),
            appearance,
        );
        runtime.set_root(move |_cx: &mut BuildCx| {
            harbor_widget::view! {
                ThemeProvider::new(themed.clone()).unwrap() => {
                    Stack::new() => {
                        View::leaf(TestBackdrop);
                        harbor_widget::Tooltip::new("Glass tooltip check") => {
                            harbor_widget::SizedBox::new(Size::new(30.0, 24.0)).unwrap().background(Color::RED).unwrap();
                        }
                    }
                }
            }
        });
        runtime.update(Instant::now());
        let baseline = render(
            &device,
            &queue,
            &mut runtime,
            viewport.clone(),
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(15.0, 12.0),
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        let delta = runtime.pending_delta().unwrap();
        let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
        let has_glass = items.iter().any(|item| {
            matches!(
                item.primitive,
                Primitive::Glass { corner_radii, .. } if corner_radii == [6.0; 4]
            )
        });
        let has_legacy_backdrop = items
            .iter()
            .any(|item| matches!(item.primitive, Primitive::Backdrop { .. }));
        let has_shadow = items
            .iter()
            .any(|item| matches!(item.primitive, Primitive::OuterShadow { .. }));
        let has_border = items
            .iter()
            .any(|item| matches!(item.primitive, Primitive::Border { .. }));
        let has_text = items.iter().any(|item| {
            matches!(
                &item.primitive,
                Primitive::Text { text, .. } if text.as_ref() == "Glass tooltip check"
            )
        });
        assert!(has_text, "{label}: tooltip text should be emitted");
        assert!(
            !has_legacy_backdrop,
            "{label}: tooltip must not emit legacy Primitive::Backdrop"
        );
        assert_eq!(
            has_border, !expect_glass,
            "{label}: glass tooltips rely on the shader rim without a duplicate border"
        );
        assert_eq!(
            has_glass, expect_glass,
            "{label}: unexpected native glass emission"
        );
        if expect_glass {
            assert!(
                !has_shadow,
                "{label}: native glass tooltip integrates shadow into shader rather than emitting separate OuterShadow"
            );
        } else if appearance.preset == ResolvedAppearancePreset::HighContrast {
            assert!(
                !has_shadow,
                "{label}: HighContrast tooltip must not emit soft shadow"
            );
        }
        let hovered = render(
            &device,
            &queue,
            &mut runtime,
            viewport.clone(),
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        assert_ne!(
            baseline, hovered,
            "{label}: hovered tooltip must visibly render pixels"
        );
        let distant = ((150 * 400 + 390) * 4) as usize;
        assert_eq!(
            &baseline[distant..distant + 4],
            &hovered[distant..distant + 4],
            "{label}: tooltip must not affect distant backdrop pixels"
        );
    }
}
