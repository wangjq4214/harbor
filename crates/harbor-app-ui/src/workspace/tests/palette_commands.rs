use super::palette_support::*;
use super::*;

#[test]
fn palette_build_queries_context_once_for_visible_rows_and_never_for_no_matches() {
    let (tabs, controller, mut runtime, _) = fixture();
    let bridge = tabs.active_bridge().unwrap();
    let focus = controller.open_palette();
    runtime.request_focus(&focus);
    let before = bridge.alt_screen_queries();
    runtime.update(Instant::now());
    assert!(
        harbor_app::command::command_registry()
            .iter()
            .filter(|entry| entry.palette_visible)
            .count()
            > 5
    );
    assert_eq!(
        bridge.alt_screen_queries() - before,
        1,
        "one context snapshot for all result rows"
    );

    let before = bridge.alt_screen_queries();
    assert!(input(&controller).set_text("definitely-not-a-command"));
    runtime.update(Instant::now());
    assert!(painted(&runtime).contains("No matching commands"));
    assert_eq!(
        bridge.alt_screen_queries(),
        before,
        "empty results do not drain the PTY"
    );
}

#[test]
fn palette_disabled_titles_and_shortcuts_are_muted_without_reason_text() {
    for binding_count in 0..=2 {
        let (_tabs, controller, mut runtime, bytes) = fixture();
        let mut raw = harbor_config::RawKeybindings::default();
        raw.entries.insert(
            "app.next-tab".into(),
            ["ctrl", "alt"]
                .into_iter()
                .take(binding_count)
                .map(|modifier| harbor_config::RawKeybinding {
                    modifiers: vec![modifier.into()],
                    key: "n".into(),
                })
                .collect(),
        );
        controller.publish_keybindings(validate_keybindings(&raw).unwrap());
        open(&controller, &mut runtime);
        replace(&mut runtime, "app.next-tab");
        let theme = harbor_widget::Theme::default().button;
        assert_ne!(theme.disabled.foreground, theme.normal.foreground);
        let (_, row) = palette_geometry(&runtime);
        let text = row_text(&runtime, row, theme.disabled.foreground);
        let expected: Vec<&str> = match binding_count {
            0 => vec!["Next tab", "Unbound"],
            1 => vec!["Next tab", "Ctrl", "N"],
            _ => vec!["Next tab", "Ctrl", "N", "Alt", "N"],
        };
        assert_eq!(
            text, expected,
            "only the title and shortcuts, never a reason"
        );
        assert!(!painted(&runtime).contains("No other tab"));

        replace(&mut runtime, "app.new-tab");
        let (_, row) = palette_geometry(&runtime);
        assert_eq!(
            row_text(&runtime, row, theme.normal.foreground),
            ["New tab", "Ctrl", "T"],
            "available commands keep their normal color",
        );
        tap(&mut runtime, Key::Enter);
        runtime.update(Instant::now());
        let (_, row) = palette_geometry(&runtime);
        assert_eq!(
            row_text(&runtime, row, theme.disabled.foreground),
            ["New tab", "Ctrl", "T"],
            "pending execution also disables and mutes the row",
        );
        assert_eq!(
            take_one(&controller).command,
            AppCommand::Tab(TabCommand::New)
        );
        assert!(bytes.lock().unwrap().is_empty());
    }
}

#[test]
fn palette_filters_navigates_and_executes_one_real_tab_reduction_without_pty_input() {
    let (mut tabs, controller, mut runtime, bytes) = fixture();
    open(&controller, &mut runtime);
    assert!(painted(&runtime).contains("Reload configuration"));
    assert!(!painted(&runtime).contains("No other tab"));
    tap(&mut runtime, Key::ArrowDown);
    assert_eq!(
        controller
            .store
            .state()
            .read()
            .popups
            .get::<palette::PaletteState>()
            .unwrap()
            .selected,
        1
    );
    tap(&mut runtime, Key::ArrowUp);
    replace(&mut runtime, "NeW TaB");
    assert!(painted(&runtime).contains("New tab"));
    replace(&mut runtime, "APP.NEW-TAB");
    down(&mut runtime, Key::Enter, Modifiers::default());
    down(&mut runtime, Key::Enter, Modifiers::default()); // repeat while Host has not drained
    let request = take_one(&controller);
    assert!(matches!(request.source, CommandSource::Palette { .. }));
    take_palette(&controller, request, &tabs, false).unwrap();
    let AppCommand::Tab(command) = request.command else {
        panic!("tab request")
    };
    let resulting_bytes = Arc::new(Mutex::new(Vec::new()));
    tabs.execute_tab_command(command, &resulting_bytes);
    assert_eq!(tabs.snapshots().len(), 2);
    assert!(take_palette(&controller, request, &tabs, false).is_err());
    controller
        .tabs()
        .sync(tabs.snapshots(), tabs.active_bridge(), 1000.0);
    runtime.request_focus(&controller.terminal_focus());
    runtime.update(Instant::now());
    down(&mut runtime, Key::Enter, Modifiers::default()); // held invocation after resulting-tab focus
    up(&mut runtime, Key::Enter, Modifiers::default());
    assert!(controller.drain_actions().is_empty());
    assert!(
        bytes.lock().unwrap().is_empty(),
        "opener, filter, navigation, Enter and releases are consumed"
    );
    assert!(
        resulting_bytes.lock().unwrap().is_empty(),
        "invocation repeats/releases do not reach the new terminal"
    );
    tap(&mut runtime, Key::Character('x'));
    assert!(
        bytes.lock().unwrap().is_empty(),
        "old terminal never receives post-command input"
    );
    assert_eq!(
        &*resulting_bytes.lock().unwrap(),
        b"x",
        "new terminal receives resumed input only"
    );
}

#[test]
fn palette_empty_results_disabled_rows_and_filter_changes_cannot_execute_phantom_selection() {
    let (tabs, controller, mut runtime, bytes) = fixture();
    open(&controller, &mut runtime);
    tap(&mut runtime, Key::ArrowUp); // selects last numeric row
    replace(&mut runtime, "does not match");
    assert!(painted(&runtime).contains("No matching commands"));
    for key in [Key::ArrowUp, Key::ArrowDown, Key::Enter] {
        tap(&mut runtime, key);
    }
    assert!(controller.drain_actions().is_empty());
    replace(&mut runtime, "app.select-tab-9");
    assert!(!painted(&runtime).contains("Tab does not exist"));
    tap(&mut runtime, Key::Enter);
    assert!(controller.drain_actions().is_empty());
    assert_eq!(tabs.snapshots().len(), 1);
    assert!(
        controller
            .store
            .state()
            .read()
            .notices
            .message()
            .unwrap()
            .contains("Rejected")
    );
    replace(&mut runtime, "app.new-tab");
    tap(&mut runtime, Key::Enter);
    assert_eq!(
        take_one(&controller).command,
        AppCommand::Tab(TabCommand::New)
    );
    assert!(bytes.lock().unwrap().is_empty());
}

#[test]
fn palette_binding_overrides_multiple_unbinding_and_rejected_reload_display() {
    let (_tabs, controller, mut runtime, _) = fixture();
    open(&controller, &mut runtime);
    replace(&mut runtime, "app.new-tab");
    assert!(painted(&runtime).contains("Ctrl\nT"));
    let mut raw = harbor_config::RawKeybindings::default();
    raw.entries.insert(
        "app.new-tab".into(),
        vec![
            harbor_config::RawKeybinding {
                modifiers: vec!["ctrl".into()],
                key: "n".into(),
            },
            harbor_config::RawKeybinding {
                modifiers: vec!["alt".into()],
                key: "n".into(),
            },
        ],
    );
    controller.publish_keybindings(validate_keybindings(&raw).unwrap());
    runtime.update(Instant::now());
    let text = painted(&runtime);
    assert!(text.contains("Ctrl\nN\nAlt\nN"), "{text:?}");
    assert!(!text.contains("Ctrl\nT"));
    raw.entries.insert("app.new-tab".into(), vec![]);
    controller.publish_keybindings(validate_keybindings(&raw).unwrap());
    runtime.update(Instant::now());
    assert!(painted(&runtime).contains("Unbound"));
    let accepted = controller.store.state().read().keybindings.clone();
    raw.entries.insert("unknown".into(), vec![]);
    assert!(validate_keybindings(&raw).is_err());
    // Failed candidates never reach Host publication.
    assert_eq!(controller.store.state().read().keybindings, accepted);
    controller.report_palette_result(
        AppCommand::ReloadConfiguration,
        Err("Failed: invalid candidate"),
    );
    assert_eq!(controller.store.state().read().keybindings, accepted);
}

#[test]
fn palette_rechecks_host_context_disposes_stale_requests_and_preserves_new_editor() {
    let (mut tabs, controller, mut runtime, bytes) = fixture();
    open(&controller, &mut runtime);
    replace(&mut runtime, "app.new-tab");
    tap(&mut runtime, Key::Enter);
    let request = take_one(&controller);
    tabs.create_tab(&bytes); // authoritative context changes before drain
    assert!(
        take_palette(&controller, request, &tabs, false)
            .unwrap_err()
            .contains("changed")
    );
    assert!(!controller.palette_is_open());
    controller
        .tabs()
        .sync(tabs.snapshots(), tabs.active_bridge(), 1000.0);
    let focus = controller.open_palette();
    runtime.request_focus(&focus);
    runtime.update(Instant::now());
    let new_editor = input(&controller);
    assert!(take_palette(&controller, request, &tabs, false).is_err());
    assert!(
        controller.palette_is_open(),
        "old requests cannot close the replacement editor"
    );
    assert_eq!(new_editor.text(), "");
    assert_eq!(tabs.snapshots().len(), 2);
    assert!(bytes.lock().unwrap().is_empty());
}

#[test]
fn palette_tab_navigation_numeric_bounds_and_final_close_use_existing_model_semantics() {
    let (mut tabs, controller, mut runtime, bytes) = fixture();
    tabs.create_tab(&bytes);
    for query in [
        "app.previous-tab",
        "app.next-tab",
        "app.select-tab-1",
        "app.close-active-tab",
        "app.close-active-tab",
    ] {
        controller
            .tabs()
            .sync(tabs.snapshots(), tabs.active_bridge(), 1000.0);
        runtime.request_focus(&controller.terminal_focus());
        runtime.update(Instant::now());
        open(&controller, &mut runtime);
        replace(&mut runtime, query);
        tap(&mut runtime, Key::Enter);
        let request = take_one(&controller);
        take_palette(&controller, request, &tabs, false).unwrap();
        let AppCommand::Tab(command) = request.command else {
            panic!("tab")
        };
        let close_window = tabs.execute_tab_command(command, &bytes);
        if tabs.snapshots().is_empty() {
            assert!(close_window);
            break;
        }
        assert!(!close_window);
        assert!(tabs.active_id().is_some());
    }
    assert!(tabs.snapshots().is_empty());
    assert!(
        command_availability(
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(9))),
            &tabs.snapshots(),
            harbor_app::command::CommandContext::default(),
        )
        .is_err()
    );
    assert!(bytes.lock().unwrap().is_empty());
}

#[test]
fn palette_appearance_switching_updates_ui_without_disk_writes_or_pty_leakage_and_resets_on_reload()
{
    let (tabs, controller, mut runtime, bytes) = fixture();
    let dir = std::env::temp_dir().join(format!(
        "harbor-palette-appearance-no-write-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("config.toml");
    let initial_toml = "[appearance]\nmode = \"dark\"\n";
    std::fs::write(&config_path, initial_toml).unwrap();
    let loaded = harbor_config::load_from_path(&config_path);
    controller.publish_appearance_config(loaded.settings.appearance);
    runtime.update(Instant::now());

    open(&controller, &mut runtime);
    replace(&mut runtime, "app.appearance-light");
    assert!(painted(&runtime).contains("Appearance: Light"));
    tap(&mut runtime, Key::Enter);
    let request = take_one(&controller);
    assert_eq!(
        request.command,
        AppCommand::Appearance(harbor_app::command::AppearanceCommand::Light)
    );
    take_palette(&controller, request, &tabs, false).unwrap();
    controller.apply_appearance_command(harbor_app::command::AppearanceCommand::Light);
    runtime.request_focus(&controller.terminal_focus());
    runtime.update(Instant::now());

    // Effective preset updated immediately and focus returned to terminal without PTY leakage.
    assert_eq!(
        controller.resolved_appearance().preset,
        harbor_app::workspace::ResolvedAppearancePreset::Light
    );
    assert!(runtime.input().focused().is_some());
    assert!(bytes.lock().unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        initial_toml,
        "Command Palette appearance switch must never mutate config.toml on disk"
    );

    // Subsequent TOML config reload clears runtime override and restores config baseline.
    let reloaded = harbor_config::load_from_path(&config_path);
    controller.publish_appearance_config(reloaded.settings.appearance);
    runtime.update(Instant::now());
    assert_eq!(
        controller.resolved_appearance().preset,
        harbor_app::workspace::ResolvedAppearancePreset::Dark
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn palette_enforces_pane_navigation_resize_and_broadcast_preconditions_and_overrides() {
    let (tabs, controller, mut runtime, _bytes) = fixture();

    // Override `app.toggle-broadcast-input` and verify default `Unbound` vs custom shortcut.
    open(&controller, &mut runtime);
    replace(&mut runtime, "app.toggle-broadcast-input");
    let theme = harbor_widget::Theme::default().button;
    let (_, row) = palette_geometry(&runtime);
    assert_eq!(
        row_text(&runtime, row, theme.disabled.foreground),
        ["Toggle broadcast input", "Unbound"],
        "single-pane tab disables app.toggle-broadcast-input and shows Unbound by default"
    );
    tap(&mut runtime, Key::Escape);
    let _ = controller.drain_actions();
    controller.cancel_palette();
    runtime.update(Instant::now());

    let mut raw = harbor_config::RawKeybindings::default();
    raw.entries.insert(
        "app.toggle-broadcast-input".into(),
        vec![harbor_config::RawKeybinding {
            modifiers: vec!["ctrl".into(), "alt".into()],
            key: "b".into(),
        }],
    );
    controller.publish_keybindings(validate_keybindings(&raw).unwrap());

    // Multi-pane unmaximized snapshot enables the command and shows overridden shortcut.
    let mut multi_snap = tabs.snapshots();
    multi_snap[0].pane_count = 2;
    multi_snap[0].maximized = false;
    controller
        .tabs()
        .sync(multi_snap.clone(), tabs.active_bridge(), 1000.0);
    open(&controller, &mut runtime);
    replace(&mut runtime, "app.toggle-broadcast-input");
    let (_, row) = palette_geometry(&runtime);
    assert_eq!(
        row_text(&runtime, row, theme.normal.foreground),
        ["Toggle broadcast input", "Ctrl", "Alt", "B"]
    );

    // Maximized snapshot disables directional focus/resize/broadcast in the Command Palette.
    multi_snap[0].maximized = true;
    controller
        .tabs()
        .sync(multi_snap, tabs.active_bridge(), 1000.0);
    runtime.update(Instant::now());
    let (_, row) = palette_geometry(&runtime);
    assert_eq!(
        row_text(&runtime, row, theme.disabled.foreground),
        ["Toggle broadcast input", "Ctrl", "Alt", "B"]
    );

    replace(&mut runtime, "app.focus-pane-left");
    let (_, row) = palette_geometry(&runtime);
    assert_eq!(
        row_text(&runtime, row, theme.disabled.foreground),
        ["Focus pane left", "Alt", "ArrowLeft"]
    );

    replace(&mut runtime, "app.resize-pane-right");
    let (_, row) = palette_geometry(&runtime);
    assert_eq!(
        row_text(&runtime, row, theme.disabled.foreground),
        ["Resize pane right", "Shift", "Alt", "ArrowRight"]
    );

    // Unmaximize and invoke `app.focus-pane-left` via palette -> succeeds without notice.
    let mut unmax = tabs.snapshots();
    unmax[0].pane_count = 2;
    unmax[0].maximized = false;
    controller.tabs().sync(unmax, tabs.active_bridge(), 1000.0);
    replace(&mut runtime, "app.focus-pane-left");
    tap(&mut runtime, Key::Enter);
    let req = take_one(&controller);
    assert_eq!(
        req.command,
        AppCommand::Pane(harbor_app::command::PaneCommand::FocusLeft)
    );
}

#[test]
fn palette_fuzzy_query_ranks_matches_and_paints_accent_text_and_quad_highlights() {
    let (_tabs, controller, mut runtime, _) = fixture();
    let tokens =
        crate::appearance::design_system::ProductTokens::resolve(controller.resolved_appearance());
    open(&controller, &mut runtime);
    replace(&mut runtime, "nt");
    let (panel, row) = palette_geometry(&runtime);
    let delta = runtime.pending_delta().unwrap();
    let row_items: Vec<_> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter(|item| item.clips.iter().any(|clip| clip.rect() == panel))
        .collect();
    let highlighted_text: Vec<String> = row_items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if origin.y >= row.min.y
                && origin.y < row.max.y
                && *color == tokens.match_highlight_fg =>
            {
                Some(text.to_string())
            }
            _ => None,
        })
        .collect();
    let highlight_quads = row_items
        .iter()
        .filter(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: harbor_widget::Paint::Solid(color),
                corner_radii,
            } => {
                rect.min.y >= row.min.y
                    && rect.max.y <= row.max.y
                    && corner_radii == [2.0; 4]
                    && color == tokens.match_highlight_bg
            }
            _ => false,
        })
        .count();
    assert_eq!(highlighted_text, vec!["N", "t"]);
    assert_eq!(highlight_quads, 2);

    // ID-only query includes the command without highlighting unrelated label characters.
    replace(&mut runtime, "app.new-tab");
    let (panel, row) = palette_geometry(&runtime);
    let delta = runtime.pending_delta().unwrap();
    let id_only_highlights = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter(|item| item.clips.iter().any(|clip| clip.rect() == panel))
        .filter(|item| match &item.primitive {
            Primitive::Text { origin, color, .. } => {
                origin.y >= row.min.y && origin.y < row.max.y && *color == tokens.match_highlight_fg
            }
            Primitive::Quad {
                rect, corner_radii, ..
            } => rect.min.y >= row.min.y && rect.max.y <= row.max.y && *corner_radii == [2.0; 4],
            _ => false,
        })
        .count();
    assert_eq!(id_only_highlights, 0);
}

#[test]
fn palette_disabled_and_high_contrast_rows_use_expected_highlight_colors() {
    let (_tabs, controller, mut runtime, _) = fixture();
    let disabled_fg = harbor_widget::Theme::default().button.disabled.foreground;

    // Dark disabled row keeps muted highlight foreground and subtle quad without reason text.
    let dark_tokens =
        crate::appearance::design_system::ProductTokens::resolve(controller.resolved_appearance());
    let expected_disabled_bg = Color {
        a: dark_tokens.match_highlight_bg.a * 0.45,
        ..dark_tokens.match_highlight_bg
    };
    open(&controller, &mut runtime);
    replace(&mut runtime, "nxt");
    let (panel, row) = palette_geometry(&runtime);
    let delta = runtime.pending_delta().unwrap();
    let row_items: Vec<_> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter(|item| item.clips.iter().any(|clip| clip.rect() == panel))
        .collect();
    let disabled_highlight_quads = row_items
        .iter()
        .filter(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: harbor_widget::Paint::Solid(color),
                corner_radii,
            } => {
                rect.min.y >= row.min.y
                    && rect.max.y <= row.max.y
                    && corner_radii == [2.0; 4]
                    && color == expected_disabled_bg
            }
            _ => false,
        })
        .count();
    assert_eq!(disabled_highlight_quads, 2);
    assert!(
        row_text(&runtime, row, disabled_fg)
            .concat()
            .starts_with("Next tab")
    );
    assert!(!painted(&runtime).contains("No other tab"));

    // High-contrast enabled row uses high-contrast accent highlight tokens.
    // (High contrast renders an opaque panel quad rather than a Backdrop primitive.)
    controller.apply_appearance_command(harbor_app::command::AppearanceCommand::HighContrast);
    let hc_tokens =
        crate::appearance::design_system::ProductTokens::resolve(controller.resolved_appearance());
    replace(&mut runtime, "nt");
    let delta = runtime.pending_delta().unwrap();
    let hc_items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    let hc_row = hc_items
        .iter()
        .find_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                corner_radii,
                paint: harbor_widget::Paint::Solid(color),
            } if corner_radii == [12.0; 4] && rect.size().width < 620.0 && color.a > 0.0 => {
                Some(rect)
            }
            _ => None,
        })
        .expect("high-contrast selected command row");
    let hc_texts: Vec<String> = hc_items
        .iter()
        .filter_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if origin.y >= hc_row.min.y
                && origin.y < hc_row.max.y
                && *color == hc_tokens.match_highlight_fg =>
            {
                Some(text.to_string())
            }
            _ => None,
        })
        .collect();
    let hc_quads = hc_items
        .iter()
        .filter(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: harbor_widget::Paint::Solid(color),
                corner_radii,
            } => {
                rect.min.y >= hc_row.min.y
                    && rect.max.y <= hc_row.max.y
                    && corner_radii == [2.0; 4]
                    && color == hc_tokens.match_highlight_bg
            }
            _ => false,
        })
        .count();
    assert_eq!(hc_texts, vec!["N", "t"]);
    assert_eq!(hc_quads, 2);
}
