use std::fs;
use std::path::Path;

use super::*;
use toml::Value;

fn parse(source: &str) -> SettingsLoad {
    parse_document(toml::from_str(source).expect("test TOML must parse"))
}

fn test_directory() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "harbor-config-portable-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn portable_marker_takes_precedence_and_missing_or_malformed_config_never_falls_back() {
    let directory = test_directory();
    let executable = directory.join("harbor.exe");
    let home = directory.join("home-config.toml");
    fs::write(directory.join(PORTABLE_MARKER), "").unwrap();
    fs::write(&home, "[font]\nsize = 42").unwrap();

    let portable = directory.join(PORTABLE_CONFIG);
    fs::write(&portable, "[font]\nsize = 19").unwrap();
    let selected = config_path(Some(&executable), || Some(home.clone())).unwrap();
    assert_eq!(selected, portable);
    assert_eq!(load_from_path(&selected).settings.font.size, 19.0);

    fs::remove_file(&portable).unwrap();
    let missing = config_path(Some(&executable), || panic!("home fallback consulted")).unwrap();
    let loaded = load_from_path(&missing);
    assert_eq!(loaded.settings, Settings::default());
    assert!(loaded.diagnostics.is_empty());
    assert_eq!(fs::read_to_string(&home).unwrap(), "[font]\nsize = 42");

    fs::write(&portable, "[font\nsize = 19").unwrap();
    let malformed = load_from_path(
        config_path(Some(&executable), || panic!("home fallback consulted")).unwrap(),
    );
    assert_eq!(malformed.settings, Settings::default());
    assert!(
        malformed.diagnostics[0]
            .message
            .contains("could not parse settings")
    );
    assert_eq!(fs::read_to_string(&home).unwrap(), "[font]\nsize = 42");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn portable_config_path_moves_with_executable_directory() {
    let original = test_directory();
    fs::write(original.join(PORTABLE_MARKER), "").unwrap();
    fs::write(original.join(PORTABLE_CONFIG), "[font]\nsize = 21").unwrap();
    let moved = original.with_file_name(format!(
        "{}-moved",
        original.file_name().unwrap().to_string_lossy()
    ));
    fs::rename(&original, &moved).unwrap();

    let path = config_path(Some(&moved.join("harbor.exe")), || {
        panic!("home fallback consulted")
    })
    .unwrap();
    assert_eq!(load_from_path(path).settings.font.size, 21.0);
    fs::remove_dir_all(moved).unwrap();
}

#[test]
fn absent_portable_marker_preserves_home_path_selection() {
    let directory = test_directory();
    let home = directory.join("home-config.toml");
    let selected = config_path(Some(&directory.join("harbor.exe")), || Some(home.clone()));
    assert_eq!(selected, Some(home));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn tab_groups_path_in_dir_isolates_non_empty_instance_keys() {
    let base = Path::new(r"C:\Users\Alice\.harbor");
    assert_eq!(
        tab_groups_path_in_dir(base, None),
        base.join(TAB_GROUPS_FILENAME)
    );
    assert_eq!(
        tab_groups_path_in_dir(base, Some("   ")),
        base.join(TAB_GROUPS_FILENAME)
    );
    assert_eq!(
        tab_groups_path_in_dir(base, Some("dev-0123456789abcdef")),
        base.join("instances")
            .join("dev-0123456789abcdef")
            .join(TAB_GROUPS_FILENAME)
    );
}

#[test]
fn window_state_path_with_respects_portable_mode_and_instance_isolation() {
    let directory = test_directory();
    let exe_dir = directory.join("bin");
    let home_dir = directory.join("home");
    fs::create_dir_all(&exe_dir).unwrap();
    fs::create_dir_all(&home_dir).unwrap();
    let exe_path = exe_dir.join("harbor.exe");

    // Installed mode resolves to ~/.harbor/window-state.json.
    assert_eq!(
        window_state_path_with(Some(&exe_path), Some(&home_dir), None),
        Some(home_dir.join(".harbor").join(WINDOW_STATE_FILENAME))
    );
    assert_eq!(
        window_state_path_with(Some(&exe_path), Some(&home_dir), Some("   ")),
        Some(home_dir.join(".harbor").join(WINDOW_STATE_FILENAME))
    );
    assert_eq!(window_state_path_with(Some(&exe_path), None, None), None);

    // Non-portable dev/named/raw-pipe instance isolates under instances/<key>/window-state.json.
    assert_eq!(
        window_state_path_with(Some(&exe_path), Some(&home_dir), Some("dev-abcdef")),
        Some(
            home_dir
                .join(".harbor")
                .join("instances")
                .join("dev-abcdef")
                .join(WINDOW_STATE_FILENAME)
        )
    );

    // Pure portable mode (no instance key) places window-state.json beside harbor.exe.
    fs::write(exe_dir.join(PORTABLE_MARKER), "").unwrap();
    assert_eq!(
        window_state_path_with(Some(&exe_path), Some(&home_dir), None),
        Some(exe_dir.join(WINDOW_STATE_FILENAME))
    );
    assert_eq!(
        window_state_path_with(Some(&exe_path), None, None),
        Some(exe_dir.join(WINDOW_STATE_FILENAME))
    );
    // Portable mode combined with an explicit instance key isolates under <portable_dir>/instances/<key>/.
    assert_eq!(
        window_state_path_with(Some(&exe_path), Some(&home_dir), Some("named-abc")),
        Some(
            exe_dir
                .join("instances")
                .join("named-abc")
                .join(WINDOW_STATE_FILENAME)
        )
    );

    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn workspace_state_path_in_dir_isolates_non_empty_instance_keys() {
    let base = Path::new(r"C:\Users\Alice\.harbor");
    assert_eq!(
        workspace_state_path_in_dir(base, None),
        base.join(WORKSPACE_STATE_FILENAME)
    );
    assert_eq!(
        workspace_state_path_in_dir(base, Some("   ")),
        base.join(WORKSPACE_STATE_FILENAME)
    );
    assert_eq!(
        workspace_state_path_in_dir(base, Some("named-123")),
        base.join("instances")
            .join("named-123")
            .join(WORKSPACE_STATE_FILENAME)
    );
}

#[test]
fn workspace_restore_session_defaults_off_and_validates_type() {
    for source in ["", "[workspace]"] {
        let loaded = parse(source);
        assert!(!loaded.settings.workspace.restore_session);
        assert!(loaded.diagnostics.is_empty());
    }

    for (raw, expected) in [("true", true), ("false", false)] {
        let loaded = parse(&format!("[workspace]\nrestore_session = {raw}"));
        assert_eq!(loaded.settings.workspace.restore_session, expected);
        assert!(loaded.diagnostics.is_empty());
    }

    let unknown = parse("[workspace]\nrestore_session = true\nextra = 1");
    assert!(unknown.settings.workspace.restore_session);
    assert_eq!(unknown.diagnostics.len(), 1);
    assert_eq!(unknown.diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(unknown.diagnostics[0].message.contains("workspace.extra"));

    for bad in ["workspace = true", "[workspace]\nrestore_session = \"yes\""] {
        let loaded = parse(bad);
        assert!(!loaded.settings.workspace.restore_session);
        assert_eq!(loaded.diagnostics.len(), 1);
        assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Error);

        let err = candidate_from_source(Path::new("config.toml"), bad).unwrap_err();
        assert_eq!(err.diagnostics.len(), 1);
        assert!(!err.diagnostics[0].message.contains("; using"));
    }
}

#[test]
fn clipboard_policy_defaults_and_supported_values() {
    for source in ["", "[clipboard]"] {
        let loaded = parse(source);
        assert_eq!(
            loaded.settings.clipboard.osc52_write,
            Osc52WritePolicy::Allow
        );
        assert!(loaded.settings.clipboard.paste_image_path);
        assert!(loaded.diagnostics.is_empty());
    }
    for (value, expected) in [
        ("allow", Osc52WritePolicy::Allow),
        ("deny", Osc52WritePolicy::Deny),
        ("confirm", Osc52WritePolicy::Confirm),
    ] {
        let loaded = parse(&format!("[clipboard]\nosc52_write = {value:?}"));
        assert_eq!(loaded.settings.clipboard.osc52_write, expected);
        assert!(loaded.settings.clipboard.paste_image_path);
        assert!(loaded.diagnostics.is_empty());
    }
    for enabled in [false, true] {
        let loaded = parse(&format!("[clipboard]\npaste_image_path = {enabled}"));
        assert_eq!(loaded.settings.clipboard.paste_image_path, enabled);
        assert!(loaded.diagnostics.is_empty());
    }
}

#[test]
fn invalid_clipboard_paste_image_path_recovers_and_rejects_reload_without_echo() {
    for raw in [
        "[clipboard]\npaste_image_path = 'fixture-secret-val'",
        "[clipboard]\npaste_image_path = 1",
        "[clipboard]\npaste_image_path = []",
    ] {
        let loaded = parse(raw);
        assert!(loaded.settings.clipboard.paste_image_path);
        assert_eq!(loaded.diagnostics.len(), 1, "{raw}");
        assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Error);
        assert!(!loaded.diagnostics[0].message.contains("fixture-secret-val"));

        let err = candidate_from_source(Path::new("config.toml"), raw).unwrap_err();
        assert_eq!(err.diagnostics.len(), 1, "{raw}");
        assert!(!err.diagnostics[0].message.contains("fixture-secret-val"));
    }
}

#[test]
fn clipboard_images_dir_isolates_portable_and_instances() {
    let temp = tempfile::tempdir().unwrap();
    let base_temp = temp.path().join("os-temp");
    let portable_dir = temp.path().join("portable");
    fs::create_dir_all(&portable_dir).unwrap();
    fs::write(portable_dir.join(PORTABLE_MARKER), b"").unwrap();
    let portable_exe = portable_dir.join("harbor.exe");
    let installed_exe = temp.path().join("installed").join("harbor.exe");

    assert_eq!(
        clipboard_images_dir_with(Some(&installed_exe), &base_temp, None),
        base_temp.join("harbor").join(CLIPBOARD_IMAGES_DIRNAME)
    );
    assert_eq!(
        clipboard_images_dir_with(Some(&installed_exe), &base_temp, Some("named-1234")),
        base_temp
            .join("harbor")
            .join("instances")
            .join("named-1234")
            .join(CLIPBOARD_IMAGES_DIRNAME)
    );
    assert_eq!(
        clipboard_images_dir_with(Some(&portable_exe), &base_temp, None),
        portable_dir.join("tmp").join(CLIPBOARD_IMAGES_DIRNAME)
    );
    assert_eq!(
        clipboard_images_dir_with(Some(&portable_exe), &base_temp, Some("dev-abcd")),
        portable_dir
            .join("tmp")
            .join("instances")
            .join("dev-abcd")
            .join(CLIPBOARD_IMAGES_DIRNAME)
    );
}

#[test]
fn editor_settings_parse_valid_and_reject_invalid_on_reload() {
    let empty = parse("");
    assert_eq!(empty.settings.editor, None);
    assert!(empty.diagnostics.is_empty());

    let program_only = parse("[editor]\nprogram = 'C:\\Tools\\ed.exe'");
    assert_eq!(
        program_only.settings.editor,
        Some(EditorSettings {
            program: r"C:\Tools\ed.exe".to_owned(),
            args: Vec::new(),
        })
    );
    assert!(program_only.diagnostics.is_empty());

    let with_args = parse("[editor]\nprogram = 'Code.exe'\nargs = ['--reuse-window', '{path}']");
    assert_eq!(
        with_args.settings.editor,
        Some(EditorSettings {
            program: "Code.exe".to_owned(),
            args: vec!["--reuse-window".to_owned(), "{path}".to_owned()],
        })
    );
    assert!(with_args.diagnostics.is_empty());

    for raw in [
        "editor = 'notepad.exe'",
        "[editor]",
        "[editor]\nprogram = ''",
        "[editor]\nprogram = '   '",
        "[editor]\nprogram = \"bad\\u0000exe\"",
        "[editor]\nprogram = \"bad\\nexe\"",
        "[editor]\nprogram = \"bad\\rexe\"",
        "[editor]\nprogram = 'ok.exe'\nargs = '--wait'",
        "[editor]\nprogram = 'ok.exe'\nargs = [1]",
        "[editor]\nprogram = 'ok.exe'\nargs = [\"a\\u0000b\"]",
    ] {
        let loaded = parse(raw);
        assert_eq!(loaded.settings.editor, None, "{raw}");
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "{raw}"
        );
        let err = candidate_from_source(Path::new("config.toml"), raw).unwrap_err();
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "{raw}"
        );
    }

    let unknown_editor = "[editor]\nprogram = 'ok.exe'\nunknown = true";
    let loaded = parse(unknown_editor);
    assert_eq!(
        loaded.settings.editor,
        Some(EditorSettings {
            program: "ok.exe".to_owned(),
            args: Vec::new(),
        })
    );
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(loaded.diagnostics[0].message.contains("editor.unknown"));
    assert!(candidate_from_source(Path::new("config.toml"), unknown_editor).is_ok());
}

#[test]
fn editor_snapshots_dir_isolates_portable_and_instances() {
    let temp = tempfile::tempdir().unwrap();
    let base_temp = temp.path().join("os-temp");
    let portable_dir = temp.path().join("portable");
    fs::create_dir_all(&portable_dir).unwrap();
    fs::write(portable_dir.join(PORTABLE_MARKER), b"").unwrap();
    let portable_exe = portable_dir.join("harbor.exe");
    let installed_exe = temp.path().join("installed").join("harbor.exe");

    assert_eq!(
        editor_snapshots_dir_with(Some(&installed_exe), &base_temp, None),
        base_temp.join("harbor").join(EDITOR_SNAPSHOTS_DIRNAME)
    );
    assert_eq!(
        editor_snapshots_dir_with(Some(&installed_exe), &base_temp, Some("named-1234")),
        base_temp
            .join("harbor")
            .join("instances")
            .join("named-1234")
            .join(EDITOR_SNAPSHOTS_DIRNAME)
    );
    assert_eq!(
        editor_snapshots_dir_with(Some(&portable_exe), &base_temp, None),
        portable_dir.join("tmp").join(EDITOR_SNAPSHOTS_DIRNAME)
    );
    assert_eq!(
        editor_snapshots_dir_with(Some(&portable_exe), &base_temp, Some("dev-abcd")),
        portable_dir
            .join("tmp")
            .join("instances")
            .join("dev-abcd")
            .join(EDITOR_SNAPSHOTS_DIRNAME)
    );
}

#[test]
fn invalid_clipboard_shapes_recover_locally_without_echoing_values() {
    for clipboard in [
        "clipboard = 1",
        "clipboard = false",
        "clipboard = 'fixture-invalid-value'",
        "clipboard = []",
        "[[clipboard]]",
        "[clipboard]\nosc52_write = 'fixture-invalid-value'",
        "[clipboard]\nosc52_write = 'ALLOW'",
        "[clipboard]\nosc52_write = ''",
        "[clipboard]\nosc52_write = 1",
        "[clipboard]\nosc52_write = true",
        "[clipboard]\nosc52_write = []",
        "[clipboard.osc52_write]",
    ] {
        let loaded = parse(&format!(
            "{clipboard}\n[font]\nsize = 18\n[shell]\nprogram = 'pwsh.exe'"
        ));
        assert_eq!(
            loaded.settings.clipboard.osc52_write,
            Osc52WritePolicy::Allow
        );
        assert_eq!(loaded.settings.font.size, 18.0);
        assert_eq!(loaded.settings.shell.program.as_deref(), Some("pwsh.exe"));
        assert_eq!(loaded.diagnostics.len(), 1, "{clipboard}");
        assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Error);
        assert!(
            !loaded.diagnostics[0]
                .message
                .contains("fixture-invalid-value")
        );
    }
}

#[test]
fn unsupported_clipboard_settings_are_not_capacity_or_read_controls() {
    let loaded = parse("[clipboard]\nosc52_write = 'deny'\nread = true\ncapacity = 100");
    assert_eq!(
        loaded.settings.clipboard.osc52_write,
        Osc52WritePolicy::Deny
    );
    assert_eq!(loaded.diagnostics.len(), 2);
    assert!(
        loaded
            .diagnostics
            .iter()
            .all(|d| d.level == DiagnosticLevel::Warning)
    );
}

#[test]
fn valid_fields_override_defaults() {
    let loaded = parse(
        r##"
        [font]
        family = "Cascadia Mono"
        size = 18
        [shell]
        program = "pwsh.exe"
        args = ["-NoLogo"]
        [colors]
        background = "#5C331440"
        [colors.normal]
        red = "#CD3131"
    "##,
    );

    assert_eq!(
        loaded.settings.font.family.as_deref(),
        Some("Cascadia Mono")
    );
    assert_eq!(loaded.settings.font.size, 18.0);
    assert_eq!(loaded.settings.shell.program.as_deref(), Some("pwsh.exe"));
    assert_eq!(loaded.settings.shell.args, ["-NoLogo"]);
    assert_eq!(
        loaded.settings.colors.background,
        Rgba::from_rgba8(0x5c, 0x33, 0x14, 0x40)
    );
    assert_eq!(
        loaded.settings.colors.normal[1],
        Rgba::from_rgb8(0xcd, 0x31, 0x31)
    );
    // Unspecified terminal colors inherit Mocha rather than the old palette.
    let defaults = Palette::default();
    assert_eq!(loaded.settings.colors.foreground, defaults.foreground);
    assert_eq!(loaded.settings.colors.cursor, defaults.cursor);
    assert_eq!(loaded.settings.colors.selection, defaults.selection);
    assert_eq!(
        loaded.settings.colors.selection_foreground,
        defaults.selection_foreground
    );
    assert_eq!(loaded.settings.colors.normal[2..], defaults.normal[2..]);
    assert_eq!(loaded.settings.colors.bright, defaults.bright);
}

#[test]
fn selection_foreground_parses_optional_hex_and_rejects_invalid_atomically() {
    let omitted = parse("[colors]\nselection = '#89B4FA38'");
    assert!(omitted.diagnostics.is_empty(), "{:?}", omitted.diagnostics);
    assert_eq!(omitted.settings.colors.selection_foreground, None);

    let six_digit = parse("[colors]\nselection_foreground = '#1E1E2E'");
    assert!(
        six_digit.diagnostics.is_empty(),
        "{:?}",
        six_digit.diagnostics
    );
    assert_eq!(
        six_digit.settings.colors.selection_foreground,
        Some(Rgba::from_rgb8(0x1e, 0x1e, 0x2e))
    );

    let eight_digit = parse("[colors]\nselection_foreground = '#CDD6F4CC'");
    assert!(
        eight_digit.diagnostics.is_empty(),
        "{:?}",
        eight_digit.diagnostics
    );
    assert_eq!(
        eight_digit.settings.colors.selection_foreground,
        Some(Rgba::from_rgba8(0xcd, 0xd6, 0xf4, 0xcc))
    );

    for bad in ["'not-a-color'", "123", "true"] {
        let loaded = parse(&format!(
            "[colors]\nforeground = '#123456'\nselection_foreground = {bad}"
        ));
        assert_eq!(loaded.settings.colors, Palette::default(), "{bad}");
        assert!(
            loaded.diagnostics.iter().any(|d| {
                d.level == DiagnosticLevel::Error
                    && d.message.contains("colors.selection_foreground")
            }),
            "{bad}: {:?}",
            loaded.diagnostics
        );
    }
}

#[test]
fn background_opacity_overrides_only_background_alpha_and_preserves_legacy_colors() {
    for (source, expected) in [
        ("", BACKGROUND),
        ("[colors]", BACKGROUND),
        (
            "[colors]\nbackground_opacity = 0.8",
            [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 0.8],
        ),
        (
            "[colors]\nbackground = '#12345640'",
            [18.0 / 255.0, 52.0 / 255.0, 86.0 / 255.0, 64.0 / 255.0],
        ),
        (
            "[colors]\nbackground = '#123456'",
            [18.0 / 255.0, 52.0 / 255.0, 86.0 / 255.0, 1.0],
        ),
        (
            "[colors]\nbackground = '#12345640'\nbackground_opacity = 0.8",
            [18.0 / 255.0, 52.0 / 255.0, 86.0 / 255.0, 0.8],
        ),
        (
            "[colors]\nbackground_opacity = 0.8\nbackground = '#123456'",
            [18.0 / 255.0, 52.0 / 255.0, 86.0 / 255.0, 0.8],
        ),
        (
            "[colors]\nbackground_opacity = 0",
            [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 0.0],
        ),
        (
            "[colors]\nbackground_opacity = 1",
            [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0],
        ),
        (
            "[colors]\nbackground_opacity = 0.0",
            [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 0.0],
        ),
        (
            "[colors]\nbackground_opacity = 1.0",
            [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2], 1.0],
        ),
    ] {
        let loaded = parse(source);
        assert!(
            loaded.diagnostics.is_empty(),
            "{source}: {:?}",
            loaded.diagnostics
        );
        let expected = Palette {
            background: Rgba::new(expected[0], expected[1], expected[2], expected[3]),
            ..Palette::default()
        };
        assert_eq!(loaded.settings.colors, expected, "{source}");
    }
}

#[test]
fn invalid_background_opacity_discards_the_whole_startup_palette() {
    for value in [
        "-0.01",
        "1.01",
        "-1",
        "2",
        "nan",
        "inf",
        "-inf",
        "1e100",
        "1.0000000001",
        "-0.0000000001",
        "'0.6'",
        "true",
        "[]",
        "{}",
    ] {
        let loaded = parse(&format!(
            "[font]\nsize = 18\n[colors]\nforeground = '#123456'\nbackground_opacity = {value}"
        ));
        assert_eq!(loaded.settings.font.size, 18.0);
        assert_eq!(loaded.settings.colors, Palette::default(), "{value}");
        assert!(
            loaded.diagnostics.iter().any(|diagnostic| {
                diagnostic.level == DiagnosticLevel::Error
                    && diagnostic.message.contains("colors.background_opacity")
            }),
            "{value}: {:?}",
            loaded.diagnostics
        );
    }
}

#[test]
fn ordinary_invalid_fields_recover_independently() {
    let loaded = parse(
        r##"
        [font]
        family = "Cascadia Mono"
        size = -1
        [shell]
        program = "pwsh.exe"
        args = "-NoLogo"
    "##,
    );

    assert_eq!(
        loaded.settings.font.family.as_deref(),
        Some("Cascadia Mono")
    );
    assert_eq!(loaded.settings.font.size, FONT_SIZE);
    assert_eq!(loaded.settings.shell.program.as_deref(), Some("pwsh.exe"));
    assert!(loaded.settings.shell.args.is_empty());
    assert_eq!(loaded.diagnostics.len(), 2);
}

#[test]
fn one_invalid_color_discards_all_color_overrides() {
    let loaded = parse(
        r##"
        [colors]
        foreground = "#123456"
        background = "not-a-color"
    "##,
    );
    assert_eq!(loaded.settings.colors, Palette::default());
}
#[test]
fn non_ascii_invalid_color_discards_palette_without_panicking() {
    let loaded = parse(
        r##"
        [colors]
        foreground = "#aééx"
        background = "#123456"
    "##,
    );

    assert_eq!(loaded.settings.colors, Palette::default());
    assert!(loaded.diagnostics.iter().any(|diagnostic| {
        diagnostic.level == DiagnosticLevel::Error && diagnostic.message.contains("non-hexadecimal")
    }));
}

#[test]
fn syntax_error_returns_complete_defaults() {
    let path = std::env::temp_dir().join(format!("harbor-invalid-{}.toml", std::process::id()));
    fs::write(&path, "[font\nsize = 12").unwrap();
    let loaded = load_from_path(&path);
    let _ = fs::remove_file(path);
    assert_eq!(loaded.settings, Settings::default());
    assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Error);
}

#[test]
fn missing_file_returns_complete_defaults_silently() {
    let path = std::env::temp_dir().join(format!("harbor-missing-{}.toml", std::process::id()));
    let _ = fs::remove_file(&path);
    let loaded = load_from_path(path);
    assert_eq!(loaded.settings, Settings::default());
    assert!(loaded.diagnostics.is_empty());
}

#[test]
fn unknown_keys_warn_without_discarding_known_values() {
    let loaded = parse("mystery = true\n[font]\nsize = 20\nweights = true");
    assert_eq!(loaded.settings.font.size, 20.0);
    assert_eq!(
        loaded
            .diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Warning)
            .count(),
        2
    );
}

#[test]
fn structured_keybindings_reconstruct_ids_and_preserve_records() {
    let loaded = parse(
        r#"
        [keybindings.app.new-tab]
        bindings = [{ modifiers = ["ctrl"], key = "n" }]
        [keybindings.terminal.paste]
        bindings = [
          { modifiers = ["ctrl"], key = "v" },
          { modifiers = ["shift"], key = "insert" }
        ]
        [keybindings.terminal.page-up]
        bindings = []
        "#,
    );

    assert!(loaded.settings.keybindings.valid);
    assert_eq!(
        loaded.settings.keybindings.entries["app.new-tab"],
        [RawKeybinding {
            modifiers: vec!["ctrl".to_owned()],
            key: "n".to_owned(),
        }]
    );
    assert_eq!(
        loaded.settings.keybindings.entries["terminal.paste"].len(),
        2
    );
    assert!(loaded.settings.keybindings.entries["terminal.page-up"].is_empty());
}

#[test]
fn malformed_keybinding_shapes_are_atomic_and_preserve_other_settings() {
    let cases = [
        ("keybindings = []", "keybindings"),
        ("[keybindings]\napp = [\"bad\"]", "keybindings.app"),
        (
            "[keybindings.app]\nnew-tab = [\"ctrl+n\"]",
            "keybindings.app.new-tab",
        ),
        (
            "[keybindings.app.new-tab]\nother = []",
            "keybindings.app.new-tab.bindings",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = {}",
            "keybindings.app.new-tab.bindings",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [\"ctrl+n\"]",
            "keybindings.app.new-tab.bindings[0]",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [{ modifiers = \"ctrl\", key = \"n\" }]",
            "modifiers",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [{ modifiers = [\"ctrl\"] }]",
            ".key",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [{ modifiers = [\"ctrl\"], key = 1 }]",
            ".key",
        ),
        (
            "[keybindings]\n\"app.new-tab\" = [\"ctrl+n\"]",
            "keybindings.app.new-tab",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [{ key = \"n\" }]",
            ".modifiers",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [{ modifiers = [\"ctrl\", 1], key = \"n\" }]",
            ".modifiers",
        ),
        (
            "[keybindings.app.new-tab]\nbindings = [{ modifiers = [\"ctrl\"], key = \"n\", leader = true }]",
            ".leader",
        ),
    ];

    for (keybindings, expected_path) in cases {
        let loaded = parse(&format!("{keybindings}\n[font]\nsize = 18"));
        assert_eq!(loaded.settings.font.size, 18.0);
        assert!(!loaded.settings.keybindings.valid, "{keybindings}");
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.level == DiagnosticLevel::Error
                    && diagnostic.message.contains(expected_path)),
            "missing path {expected_path} in diagnostics for {keybindings}: {:?}",
            loaded.diagnostics
        );
    }
}

#[test]
fn malformed_record_does_not_hide_other_structurally_valid_entries() {
    let loaded = parse(
        r#"
        [keybindings.app.new-tab]
        bindings = [{ modifiers = "ctrl", key = "n" }]
        [keybindings.terminal.paste]
        bindings = [{ modifiers = ["ctrl"], key = "v" }]
        "#,
    );

    assert!(!loaded.settings.keybindings.valid);
    assert_eq!(
        loaded.settings.keybindings.entries["terminal.paste"],
        [RawKeybinding {
            modifiers: vec!["ctrl".to_owned()],
            key: "v".to_owned(),
        }]
    );
}

#[test]
fn should_expose_unified_backdrop_tint_defaults() {
    let style = WindowBackdropStyle::default();
    assert_eq!(style.tint_rgb, [1.0, 1.0, 1.0]);
    assert_eq!(style.tint_opacity, 0.06);
    assert_eq!(style.luminosity_opacity, 1.0);
    assert_eq!(style.fallback, [0.1176, 0.1176, 0.1176]);
}

#[test]
fn history_limits_defaults_boundaries_and_independent_startup_recovery() {
    assert_eq!(
        parse("").settings.history,
        HistoryLimits {
            max_rows: 4000,
            max_bytes: 4 * 1024 * 1024
        }
    );
    for (rows, bytes) in [(0, 0), (1, 1), (16000, 16 * 1024 * 1024)] {
        let loaded = parse(&format!(
            "[history]\nmax_rows = {rows}\nmax_bytes = {bytes}"
        ));
        assert!(loaded.diagnostics.is_empty());
        assert_eq!(
            loaded.settings.history,
            HistoryLimits {
                max_rows: rows,
                max_bytes: bytes
            }
        );
    }
    for bad in ["-1", "16001", "1.5", "true", "'secret'"] {
        let source = format!("[history]\nmax_rows = {bad}\nmax_bytes = 42\nunknown = true");
        let loaded = parse(&source);
        assert_eq!(loaded.settings.history.max_rows, 4000);
        assert_eq!(loaded.settings.history.max_bytes, 42);
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error)
        );
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Warning)
        );
        assert!(!format!("{:?}", loaded.diagnostics).contains("secret"));
    }
    assert_eq!(
        parse("history = []").settings.history,
        HistoryLimits::default()
    );
}

#[test]
fn history_invalid_live_candidates_never_expose_fallback_settings() {
    let dir = test_directory();
    let path = dir.join("config.toml");
    for source in [
        "history = 1",
        "[history]\nmax_bytes = 16777217",
        "[history]\nmax_rows = -1",
        "[history]\nmax_rows = 1\n[font]\nsize = -1",
        "not toml",
    ] {
        fs::write(&path, source).unwrap();
        assert!(load_candidate_from_path(&path).is_err(), "{source}");
    }
    fs::write(&path, "[history]\nmax_rows = 1").unwrap();
    assert_eq!(
        load_candidate_from_path(&path).unwrap().settings.history,
        HistoryLimits {
            max_rows: 1,
            ..Default::default()
        }
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(
        load_candidate_from_path(&path).unwrap_err().io_kind,
        Some(std::io::ErrorKind::NotFound)
    );
}

#[test]
fn loading_config_with_unknown_and_legacy_keys_never_mutates_file_bytes() {
    let dir = test_directory();
    let standard_path = dir.join("config.toml");
    let portable_dir = dir.join("portable");
    fs::create_dir_all(&portable_dir).unwrap();
    fs::write(portable_dir.join(PORTABLE_MARKER), b"").unwrap();
    let portable_path = config_path(Some(&portable_dir.join("harbor.exe")), || {
        Some(standard_path.clone())
    })
    .unwrap();
    assert_eq!(portable_path, portable_dir.join("config.toml"));

    let original_bytes = b"# user comment preserved\r\nlegacy_top_level_key = true\r\n[font]\r\nsize = 20\r\nlegacy_font_hint = \"keep\"\r\n[history]\r\nmax_rows = 2500\r\n";

    for path in [&standard_path, &portable_path] {
        fs::write(path, original_bytes).unwrap();

        let startup = load_from_path(path);
        assert_eq!(startup.settings.font.size, 20.0);
        assert_eq!(startup.settings.history.max_rows, 2500);
        assert!(
            startup
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Warning
                    && d.message.contains("unknown setting")),
            "expected unknown-key warning for {}",
            path.display()
        );
        assert_eq!(
            fs::read(path).unwrap(),
            original_bytes,
            "startup load must never rewrite {}",
            path.display()
        );

        let reload = load_candidate_from_path(path).unwrap();
        assert_eq!(reload.settings.font.size, 20.0);
        assert_eq!(
            fs::read(path).unwrap(),
            original_bytes,
            "reload load must never rewrite {}",
            path.display()
        );
    }
}

#[test]
fn appearance_defaults_and_supported_values_parse_without_touching_palette() {
    for source in ["", "[appearance]"] {
        let loaded = parse(source);
        assert_eq!(loaded.settings.appearance, AppearanceSettings::default());
        assert_eq!(loaded.settings.appearance.mode, AppearanceMode::System);
        assert_eq!(
            loaded.settings.appearance.reduced_transparency,
            AccessibilityOverride::System
        );
        assert_eq!(
            loaded.settings.appearance.reduced_motion,
            AccessibilityOverride::System
        );
        assert!(loaded.diagnostics.is_empty());
    }

    for (mode_str, expected_mode) in [
        ("system", AppearanceMode::System),
        ("dark", AppearanceMode::Dark),
        ("light", AppearanceMode::Light),
        ("high-contrast", AppearanceMode::HighContrast),
    ] {
        for (rt_toml, expected_rt) in [
            ("\"system\"", AccessibilityOverride::System),
            ("true", AccessibilityOverride::Enabled),
            ("false", AccessibilityOverride::Disabled),
        ] {
            for (rm_toml, expected_rm) in [
                ("\"system\"", AccessibilityOverride::System),
                ("true", AccessibilityOverride::Enabled),
                ("false", AccessibilityOverride::Disabled),
            ] {
                let loaded = parse(&format!(
                    "[appearance]\nmode = \"{mode_str}\"\nreduced_transparency = {rt_toml}\nreduced_motion = {rm_toml}\n[colors]\nforeground = \"#112233\""
                ));
                assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
                assert_eq!(
                    loaded.settings.appearance,
                    AppearanceSettings {
                        mode: expected_mode,
                        reduced_transparency: expected_rt,
                        reduced_motion: expected_rm,
                    }
                );
                assert_eq!(
                    loaded.settings.colors.foreground,
                    Rgba::from_rgb8(0x11, 0x22, 0x33)
                );
            }
        }
    }
}

#[test]
fn appearance_startup_recovers_invalid_fields_and_warns_on_unknown_or_shader_keys() {
    let loaded = parse(
        r##"
        [appearance]
        mode = "invalid-mode"
        reduced_transparency = true
        reduced_motion = "yes"
        blur_sigma = 24.0
        refraction = 0.5
        [colors]
        foreground = "#abcdef"
        "##,
    );
    assert_eq!(loaded.settings.appearance.mode, AppearanceMode::System);
    assert_eq!(
        loaded.settings.appearance.reduced_transparency,
        AccessibilityOverride::Enabled
    );
    assert_eq!(
        loaded.settings.appearance.reduced_motion,
        AccessibilityOverride::System
    );
    assert_eq!(
        loaded.settings.colors.foreground,
        Rgba::from_rgb8(0xab, 0xcd, 0xef)
    );
    assert_eq!(
        loaded
            .diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Error)
            .count(),
        2
    );
    assert_eq!(
        loaded
            .diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Warning)
            .count(),
        2
    );

    let non_table = parse("appearance = 'dark'\n[colors]\nbackground = '#223344'");
    assert_eq!(non_table.settings.appearance, AppearanceSettings::default());
    assert_eq!(
        non_table.settings.colors.background,
        Rgba::from_rgb8(0x22, 0x33, 0x44)
    );
    assert_eq!(non_table.diagnostics.len(), 1);
    assert_eq!(non_table.diagnostics[0].level, DiagnosticLevel::Error);
}

#[test]
fn appearance_invalid_live_candidates_are_rejected_atomically() {
    let dir = test_directory();
    let path = dir.join("config.toml");
    for source in [
        "appearance = 1",
        "[appearance]\nmode = 'midnight'",
        "[appearance]\nmode = ''",
        "[appearance]\nmode = 1",
        "[appearance]\nreduced_transparency = 'yes'",
        "[appearance]\nreduced_transparency = 1",
        "[appearance]\nreduced_motion = 'off'",
        "[appearance]\nreduced_motion = []",
        "[appearance]\nmode = 'light'\nreduced_motion = 'invalid'",
    ] {
        fs::write(&path, source).unwrap();
        let err = load_candidate_from_path(&path).unwrap_err();
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "{source}: {err:?}"
        );
    }

    fs::write(
        &path,
        "[appearance]\nmode = 'high-contrast'\nreduced_transparency = false\nreduced_motion = true",
    )
    .unwrap();
    let ok = load_candidate_from_path(&path).unwrap();
    assert_eq!(
        ok.settings.appearance,
        AppearanceSettings {
            mode: AppearanceMode::HighContrast,
            reduced_transparency: AccessibilityOverride::Disabled,
            reduced_motion: AccessibilityOverride::Enabled,
        }
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn default_launch_directory_uses_home_when_available_and_falls_back_to_cwd() {
    let dir = test_directory();
    let home = dir.join("home");
    let file = dir.join("not-a-dir.txt");
    fs::create_dir_all(&home).unwrap();
    fs::write(&file, b"x").unwrap();
    let cwd = std::env::current_dir().unwrap();

    assert_eq!(
        default_launch_directory_with(Some(home.clone())).unwrap(),
        home
    );
    assert_eq!(default_launch_directory_with(None).unwrap(), cwd);
    assert_eq!(
        default_launch_directory_with(Some(dir.join("missing"))).unwrap(),
        cwd
    );
    assert_eq!(default_launch_directory_with(Some(file)).unwrap(), cwd);
    assert_eq!(
        default_launch_directory_with(Some(PathBuf::from("relative"))).unwrap(),
        cwd
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shell_and_profile_directories_expand_leading_tilde_only_for_non_project_entries() {
    let dir = test_directory();
    let config_dir = dir.join("cfg");
    let home_dir = dir.join("home");
    let sub_dir = home_dir.join("projects");
    let rel_dir = config_dir.join("local-rel");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&sub_dir).unwrap();
    fs::create_dir_all(&rel_dir).unwrap();
    let config_path = config_dir.join("config.toml");

    for spec in ["~", "~/", "~\\", "~/projects", "~\\projects"] {
        let expected = if spec.contains("projects") {
            sub_dir.clone()
        } else {
            home_dir.clone()
        };
        let toml_source = format!(
            "[shell]\ndirectory = '{spec}'\n[profiles.work]\nname = 'Work'\nprogram = 'pwsh.exe'\ndirectory = '{spec}'"
        );
        let doc: Value = toml::from_str(&toml_source).unwrap();
        let loaded = parse_document_at_with_home(doc, &config_path, Some(&home_dir));
        assert!(loaded.diagnostics.is_empty(), "{spec}: {loaded:?}");
        assert_eq!(loaded.settings.shell.directory.as_ref(), Some(&expected));
        assert_eq!(
            loaded.settings.profiles["work"].launch.directory.as_ref(),
            Some(&expected)
        );
    }

    // Relative paths without leading tilde stay anchored to config.toml's parent.
    let doc: Value = toml::from_str("[shell]\ndirectory = 'local-rel'").unwrap();
    let loaded = parse_document_at_with_home(doc, &config_path, Some(&home_dir));
    assert!(loaded.diagnostics.is_empty());
    assert_eq!(loaded.settings.shell.directory.as_ref(), Some(&rel_dir));

    // ~user forms are not expanded and fail resolution when absent under config parent.
    for unexpanded in ["~other", "~other/projects"] {
        let toml_source = format!(
            "[shell]\ndirectory = '{unexpanded}'\n[profiles.work]\nname = 'Work'\nprogram = 'pwsh.exe'\ndirectory = '{unexpanded}'"
        );
        let doc: Value = toml::from_str(&toml_source).unwrap();
        let loaded = parse_document_at_with_home(doc, &config_path, Some(&home_dir));
        assert!(loaded.settings.shell.directory.is_none());
        assert!(!loaded.settings.profiles.contains_key("work"));
        assert_eq!(
            loaded
                .diagnostics
                .iter()
                .filter(|d| d.level == DiagnosticLevel::Error)
                .count(),
            2
        );
    }

    // Project preset directories do not expand tilde.
    let doc: Value = toml::from_str(
        "[profiles.proj]\nname = 'Proj'\nprogram = 'pwsh.exe'\n[profiles.proj.project]\nenvironment = 'local-pwsh'\ndirectory = '~'",
    )
    .unwrap();
    let loaded = parse_document_at_with_home(doc, &config_path, Some(&home_dir));
    assert!(!loaded.settings.profiles.contains_key("proj"));
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );

    // Unavailable home or missing subdirectory fails cleanly.
    let doc: Value = toml::from_str("[shell]\ndirectory = '~'").unwrap();
    let no_home = parse_document_at_with_home(doc, &config_path, None);
    assert!(no_home.settings.shell.directory.is_none());
    assert!(
        no_home
            .diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );

    let doc: Value = toml::from_str("[shell]\ndirectory = '~/missing'").unwrap();
    let missing_sub = parse_document_at_with_home(doc, &config_path, Some(&home_dir));
    assert!(missing_sub.settings.shell.directory.is_none());
    assert!(
        missing_sub
            .diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn expand_tilde_path_with_handles_tilde_subpaths_absolute_and_missing_home() {
    let dir = test_directory();
    let home = dir.join("home");
    assert_eq!(expand_tilde_path_with("~", Some(&home)), Ok(home.clone()));
    assert_eq!(
        expand_tilde_path_with("~/projects", Some(&home)),
        Ok(home.join("projects"))
    );
    assert_eq!(
        expand_tilde_path_with(r"~\projects\repo", Some(&home)),
        Ok(home.join("projects").join("repo"))
    );
    assert_eq!(
        expand_tilde_path_with(r"D:\Code\harbor", Some(&home)),
        Ok(PathBuf::from(r"D:\Code\harbor"))
    );
    assert!(expand_tilde_path_with("~", None).is_err());
    assert!(expand_tilde_path_with("~/sub", None).is_err());
}

#[test]
fn live_reload_rejection_strips_profile_unavailable_and_fallback_suffixes() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");
    let source = r#"
[profiles.work]
name = "Work"
program = "pwsh.exe"
directory = "Z:/definitely/missing/dir/for/harbor"
"#;
    let err = candidate_from_source(&config_path, source).expect_err("must reject invalid profile");
    assert!(
        err.diagnostics
            .iter()
            .all(|d| !d.message.contains("profile unavailable") && !d.message.contains("; using")),
        "live rejection diagnostics must not leak startup recovery suffixes: {:?}",
        err.diagnostics
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resume_records_path_with_respects_portable_mode_and_home_fallback() {
    let directory = test_directory();
    let exe_dir = directory.join("app");
    let home_dir = directory.join("home");
    fs::create_dir_all(&exe_dir).unwrap();
    fs::create_dir_all(&home_dir).unwrap();
    let exe_path = exe_dir.join("harbor-server.exe");

    assert_eq!(
        resume_records_path_with(Some(&exe_path), Some(&home_dir)),
        Some(home_dir.join(".harbor").join(RESUME_RECORDS_FILENAME))
    );
    assert_eq!(resume_records_path_with(Some(&exe_path), None), None);

    fs::write(exe_dir.join(PORTABLE_MARKER), "").unwrap();
    assert_eq!(
        resume_records_path_with(Some(&exe_path), Some(&home_dir)),
        Some(exe_dir.join(RESUME_RECORDS_FILENAME))
    );
    assert_eq!(
        resume_records_path_with(Some(&exe_path), None),
        Some(exe_dir.join(RESUME_RECORDS_FILENAME))
    );

    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn resume_records_path_in_dir_isolates_non_empty_instance_keys() {
    let base = Path::new(r"C:\Users\Alice\.harbor");
    assert_eq!(
        resume_records_path_in_dir(base, None),
        base.join(RESUME_RECORDS_FILENAME)
    );
    assert_eq!(
        resume_records_path_in_dir(base, Some("")),
        base.join(RESUME_RECORDS_FILENAME)
    );
    assert_eq!(
        resume_records_path_in_dir(base, Some("   ")),
        base.join(RESUME_RECORDS_FILENAME)
    );
    assert_eq!(
        resume_records_path_in_dir(base, Some("dev")),
        base.join("instances")
            .join("dev")
            .join(RESUME_RECORDS_FILENAME)
    );
    assert_eq!(
        resume_records_path_in_dir(base, Some("work")),
        base.join("instances")
            .join("work")
            .join(RESUME_RECORDS_FILENAME)
    );
}

#[test]
fn resume_section_parses_valid_settings_and_warns_on_unknown_keys() {
    let loaded = parse(
        r#"
[resume]
policy = "allowlist"
allow_elevated = true
extra_option = 42
trusted_programs = [
    "pi",
    { program = "C:\\Tools\\nvim.exe", allowed_args = ["--listen", "--headless", "--session="] },
]
"#,
    );
    assert_eq!(loaded.settings.resume.policy, ResumePolicy::Allowlist);
    assert!(loaded.settings.resume.allow_elevated);
    assert_eq!(
        loaded.settings.resume.trusted_programs,
        vec![
            TrustedProgramRule {
                program: "pi".into(),
                allowed_args: None,
            },
            TrustedProgramRule {
                program: r"C:\Tools\nvim.exe".into(),
                allowed_args: Some(vec![
                    "--listen".into(),
                    "--headless".into(),
                    "--session=".into(),
                ]),
            },
        ]
    );
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(
        loaded.diagnostics[0]
            .message
            .contains("resume.extra_option")
    );
}

#[test]
fn resume_section_recovers_fields_independently_on_startup_and_rejects_live_reload() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");

    // Non-table [resume]
    let non_table = parse("resume = true");
    assert_eq!(non_table.settings.resume, ResumeSettings::default());
    assert_eq!(non_table.diagnostics.len(), 1);
    assert_eq!(non_table.diagnostics[0].level, DiagnosticLevel::Error);
    let err = candidate_from_source(&config_path, "resume = true").unwrap_err();
    assert!(!err.to_string().contains("using"), "{err}");

    // policy and allow_elevated remain independent when trusted_programs is invalid
    let mixed = r#"
[resume]
policy = "allowlist"
allow_elevated = true
trusted_programs = ["pi", "-bad-flag"]
"#;
    let loaded = parse(mixed);
    assert_eq!(loaded.settings.resume.policy, ResumePolicy::Allowlist);
    assert!(loaded.settings.resume.allow_elevated);
    assert!(loaded.settings.resume.trusted_programs.is_empty());
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );
    let err = candidate_from_source(&config_path, mixed).unwrap_err();
    assert!(!err.to_string().contains("using"), "{err}");

    // Every invalid shape is recovered at startup and rejected cleanly on live reload
    for invalid in [
        "[resume]\npolicy = \"auto\"",
        "[resume]\npolicy = 1",
        "[resume]\nallow_elevated = \"yes\"",
        "[resume]\ntrusted_programs = \"pi\"",
        "[resume]\ntrusted_programs = [1]",
        "[resume]\ntrusted_programs = [\"\"]",
        "[resume]\ntrusted_programs = [\"   \"]",
        "[resume]\ntrusted_programs = [\"--flag\"]",
        "[resume]\ntrusted_programs = [\"pi\\u0000\"]",
        "[resume]\ntrusted_programs = [\"pi\\n\"]",
        "[resume]\ntrusted_programs = [{ allowed_args = [] }]",
        "[resume]\ntrusted_programs = [{ program = \"pi\", unknown = true }]",
        "[resume]\ntrusted_programs = [{ program = \"pi\", allowed_args = \"--a\" }]",
        "[resume]\ntrusted_programs = [{ program = \"pi\", allowed_args = [1] }]",
        "[resume]\ntrusted_programs = [{ program = \"pi\", allowed_args = [\"ok\\u0000bad\"] }]",
        "[resume]\ntrusted_programs = [{ program = \"pi\", allowed_args = [\"ok\\tbad\"] }]",
        "[resume]\ntrusted_programs = [{ program = \"-bad\" }]",
    ] {
        let startup = parse(invalid);
        assert!(
            startup
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "expected startup error for: {invalid}"
        );
        assert!(startup.settings.resume.trusted_programs.is_empty());
        assert_eq!(startup.settings.resume.policy, ResumePolicy::Confirm);
        assert!(!startup.settings.resume.allow_elevated);

        let err = candidate_from_source(&config_path, invalid)
            .expect_err(&format!("expected live rejection for: {invalid}"));
        assert!(!err.to_string().contains("using"), "{invalid}: {err}");
    }

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn font_and_ui_font_defaults_backward_compat_and_deduplication() {
    let defaults = parse("").settings.font;
    assert_eq!(defaults.family, None);
    assert_eq!(defaults.size, FONT_SIZE);
    assert!(defaults.fallback.is_empty());
    assert_eq!(defaults.ui.family, None);
    assert_eq!(defaults.ui.size, 14.0);
    assert_eq!(defaults.ui.size, DEFAULT_UI_FONT_SIZE);
    assert!(defaults.ui.fallback.is_empty());

    // Existing [font] configs remain 100% compatible with [font.ui] defaults.
    let legacy = parse("[font]\nfamily = \"Consolas\"\nsize = 16\n");
    assert!(legacy.diagnostics.is_empty());
    assert_eq!(legacy.settings.font.family.as_deref(), Some("Consolas"));
    assert_eq!(legacy.settings.font.size, 16.0);
    assert!(legacy.settings.font.fallback.is_empty());
    assert_eq!(legacy.settings.font.ui, UiFontSettings::default());

    // Independent [font.ui] with omitted family keeps OS UI primary and parses fallback.
    let ui_only = parse(
        "[font.ui]\nfallback = [\" Symbols Nerd Font \", \"symbols nerd font\", \"Microsoft YaHei\", \"Microsoft YaHei\"]\nsize = 8\n",
    );
    assert!(ui_only.diagnostics.is_empty());
    assert_eq!(ui_only.settings.font.family, None);
    assert_eq!(ui_only.settings.font.size, FONT_SIZE);
    assert!(ui_only.settings.font.fallback.is_empty());
    assert_eq!(ui_only.settings.font.ui.family, None);
    assert_eq!(ui_only.settings.font.ui.size, 8.0);
    assert_eq!(
        ui_only.settings.font.ui.fallback,
        vec!["Symbols Nerd Font", "Microsoft YaHei"]
    );

    // Upper UI size bound and custom terminal + UI families/fallbacks.
    let full = parse(
        "[font]\nfamily = \"Cascadia Mono\"\nsize = 18\nfallback = [\"Symbols Nerd Font Mono\", \"Sarasa Mono SC\", \"sarasa mono sc\"]\n\n[font.ui]\nfamily = \"Segoe UI Variable Text\"\nsize = 32\nfallback = [\"Symbols Nerd Font\"]\n",
    );
    assert!(full.diagnostics.is_empty());
    assert_eq!(full.settings.font.family.as_deref(), Some("Cascadia Mono"));
    assert_eq!(full.settings.font.size, 18.0);
    assert_eq!(
        full.settings.font.fallback,
        vec!["Symbols Nerd Font Mono", "Sarasa Mono SC"]
    );
    assert_eq!(
        full.settings.font.ui.family.as_deref(),
        Some("Segoe UI Variable Text")
    );
    assert_eq!(full.settings.font.ui.size, 32.0);
    assert_eq!(full.settings.font.ui.fallback, vec!["Symbols Nerd Font"]);

    // Unknown keys inside [font] and [font.ui] warn without errors.
    let unknown = parse("[font]\nextra = true\n[font.ui]\nweight = 500\n");
    assert_eq!(unknown.diagnostics.len(), 2);
    assert!(
        unknown
            .diagnostics
            .iter()
            .all(|d| d.level == DiagnosticLevel::Warning)
    );
}

#[test]
fn font_and_ui_font_invalid_shapes_recover_at_startup_and_reject_on_reload() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");

    for invalid in [
        "[font]\nfallback = \"Consolas\"",
        "[font]\nfallback = [1]",
        "[font]\nfallback = [\"\"]",
        "[font]\nfallback = [\"   \"]",
        "[font]\nfallback = [\"Bad\\u0000Font\"]",
        "[font]\nfamily = \"Bad\\u0000Font\"",
        "[font]\nui = \"Segoe UI\"",
        "[font.ui]\nfamily = \"\"",
        "[font.ui]\nfamily = \"Bad\\u0000Font\"",
        "[font.ui]\nsize = 7.9",
        "[font.ui]\nsize = 32.1",
        "[font.ui]\nsize = \"14\"",
        "[font.ui]\nfallback = \"Symbols Nerd Font\"",
        "[font.ui]\nfallback = [\" \"]",
        "[font.ui]\nfallback = [\"Ok\", \"Bad\\u0000Name\"]",
    ] {
        let startup = parse(invalid);
        assert!(
            startup
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "expected startup error for: {invalid}"
        );
        assert_eq!(startup.settings.font, FontSettings::default(), "{invalid}");
        let err = candidate_from_source(&config_path, invalid)
            .expect_err(&format!("expected live rejection for: {invalid}"));
        assert!(!err.to_string().contains("using"), "{invalid}: {err}");
    }

    // Valid sibling fields survive per-field startup recovery.
    let mixed = "[font]\nfamily = \"Consolas\"\nfallback = [123]\n[font.ui]\nfamily = \"Segoe UI\"\nsize = 99\n";
    let loaded = parse(mixed);
    assert_eq!(loaded.settings.font.family.as_deref(), Some("Consolas"));
    assert!(loaded.settings.font.fallback.is_empty());
    assert_eq!(loaded.settings.font.ui.family.as_deref(), Some("Segoe UI"));
    assert_eq!(loaded.settings.font.ui.size, DEFAULT_UI_FONT_SIZE);
    assert!(
        loaded
            .diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Error)
            .count()
            == 2
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cursor_settings_parse_recover_and_reject_invalid_reload_candidates() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");

    // Defaults when [cursor] is omitted.
    assert_eq!(parse("").settings.cursor, CursorSettings::default());

    // Valid values across all options.
    let valid = "[cursor]\nshape = \"bar\"\nblink = false\nunfocused = \"hollow\"\n";
    let loaded = parse(valid);
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert_eq!(
        loaded.settings.cursor,
        CursorSettings {
            shape: CursorShape::Bar,
            blink: false,
            unfocused: UnfocusedCursorStyle::Hollow,
        }
    );
    assert!(candidate_from_source(&config_path, valid).is_ok());

    // All valid shape/unfocused variants parse cleanly.
    for (shape, expected) in [
        ("block", CursorShape::Block),
        ("underline", CursorShape::Underline),
        ("bar", CursorShape::Bar),
    ] {
        let src = format!("[cursor]\nshape = \"{shape}\"\n");
        let l = parse(&src);
        assert!(l.diagnostics.is_empty());
        assert_eq!(l.settings.cursor.shape, expected);
    }

    // Invalid inputs emit errors and fail atomic live reload.
    for invalid in [
        "cursor = \"bar\"",
        "[cursor]\nshape = \"triangle\"",
        "[cursor]\nshape = 123",
        "[cursor]\nblink = \"yes\"",
        "[cursor]\nunfocused = \"beam\"",
        "[cursor]\nunfocused = true",
    ] {
        let startup = parse(invalid);
        assert!(
            startup
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "expected startup error for: {invalid}"
        );
        assert_eq!(
            startup.settings.cursor,
            CursorSettings::default(),
            "{invalid}"
        );
        assert!(
            candidate_from_source(&config_path, invalid).is_err(),
            "expected live reload rejection for: {invalid}"
        );
    }

    let unknown_cursor = "[cursor]\nshape = \"bar\"\nextra_field = true";
    let loaded = parse(unknown_cursor);
    assert_eq!(loaded.settings.cursor.shape, CursorShape::Bar);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(loaded.diagnostics[0].message.contains("cursor.extra_field"));
    assert!(candidate_from_source(&config_path, unknown_cursor).is_ok());

    // Startup recovers invalid fields independently while preserving valid siblings.
    let mixed = "[cursor]\nshape = \"triangle\"\nblink = false\nunfocused = \"hollow\"\n";
    let loaded = parse(mixed);
    assert_eq!(
        loaded.settings.cursor,
        CursorSettings {
            shape: CursorShape::Block,
            blink: false,
            unfocused: UnfocusedCursorStyle::Hollow,
        }
    );
    assert_eq!(
        loaded
            .diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Error)
            .count(),
        1
    );
    assert!(candidate_from_source(&config_path, mixed).is_err());

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gpu_settings_parse_recover_and_reject_invalid_reload_candidates() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");

    // Defaults when [gpu] is omitted.
    assert_eq!(parse("").settings.gpu, GpuSettings::default());
    assert_eq!(GpuSettings::default().preference, GpuPreference::Auto);

    // All valid preference variants parse cleanly.
    for (pref, expected) in [
        ("auto", GpuPreference::Auto),
        ("low-power", GpuPreference::LowPower),
        ("high-performance", GpuPreference::HighPerformance),
    ] {
        let src = format!("[gpu]\npreference = \"{pref}\"\n");
        let loaded = parse(&src);
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(loaded.settings.gpu.preference, expected);
        assert!(candidate_from_source(&config_path, &src).is_ok());
    }

    // Invalid inputs emit errors, recover to defaults on startup, and fail atomic live reload.
    for invalid in [
        "gpu = \"auto\"",
        "[gpu]\npreference = \"discrete\"",
        "[gpu]\npreference = 123",
        "[gpu]\npreference = true",
    ] {
        let startup = parse(invalid);
        assert!(
            startup
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "expected startup error for: {invalid}"
        );
        assert_eq!(startup.settings.gpu, GpuSettings::default(), "{invalid}");
        assert!(
            candidate_from_source(&config_path, invalid).is_err(),
            "expected live reload rejection for: {invalid}"
        );
    }

    let unknown_gpu = "[gpu]\npreference = \"low-power\"\nextra_field = true";
    let loaded = parse(unknown_gpu);
    assert_eq!(loaded.settings.gpu.preference, GpuPreference::LowPower);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(loaded.diagnostics[0].message.contains("gpu.extra_field"));
    assert!(candidate_from_source(&config_path, unknown_gpu).is_ok());

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn update_settings_parse_recover_and_reject_invalid_reload_candidates() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");

    let defaults = UpdateSettings::default();
    assert_eq!(defaults.channel, UpdateChannel::Auto);
    assert!(defaults.check);
    assert_eq!(defaults.check_interval_hours, 24);
    assert_eq!(parse("").settings.update, defaults);

    for (channel, expected) in [
        ("auto", UpdateChannel::Auto),
        ("stable", UpdateChannel::Stable),
        ("nightly", UpdateChannel::Nightly),
    ] {
        let src = format!(
            "[update]\nchannel = \"{channel}\"\ncheck = false\ncheck_interval_hours = 12\n"
        );
        let loaded = parse(&src);
        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(loaded.settings.update.channel, expected);
        assert!(!loaded.settings.update.check);
        assert_eq!(loaded.settings.update.check_interval_hours, 12);
        assert!(candidate_from_source(&config_path, &src).is_ok());
    }

    // Independent field fallback on startup.
    let partial =
        parse("[update]\nchannel = \"nightly\"\ncheck = \"nope\"\ncheck_interval_hours = 0\n");
    assert_eq!(partial.settings.update.channel, UpdateChannel::Nightly);
    assert!(partial.settings.update.check);
    assert_eq!(partial.settings.update.check_interval_hours, 24);
    assert_eq!(
        partial
            .diagnostics
            .iter()
            .filter(|d| d.level == DiagnosticLevel::Error)
            .count(),
        2
    );

    // Invalid inputs reject strict atomic live reload.
    for invalid in [
        "update = \"auto\"",
        "[update]\nchannel = \"beta\"",
        "[update]\nchannel = 42",
        "[update]\ncheck = \"yes\"",
        "[update]\ncheck_interval_hours = 0",
        "[update]\ncheck_interval_hours = 721",
        "[update]\ncheck_interval_hours = \"24\"",
    ] {
        assert!(
            candidate_from_source(&config_path, invalid).is_err(),
            "expected live reload rejection for: {invalid}"
        );
    }

    let unknown_update = "[update]\nchannel = \"nightly\"\nextra = true";
    let loaded = parse(unknown_update);
    assert_eq!(loaded.settings.update.channel, UpdateChannel::Nightly);
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].level, DiagnosticLevel::Warning);
    assert!(loaded.diagnostics[0].message.contains("update.extra"));
    assert!(candidate_from_source(&config_path, unknown_update).is_ok());

    // Portable/instance isolation helper for update staging directory.
    let exe_dir = dir.join("portable");
    fs::create_dir_all(&exe_dir).unwrap();
    let exe_path = exe_dir.join("harbor.exe");
    fs::write(exe_dir.join(PORTABLE_MARKER), "").unwrap();
    let temp_root = dir.join("temp");
    assert_eq!(
        updates_dir_with(Some(&exe_path), &temp_root, None),
        exe_dir.join("tmp").join(UPDATES_DIRNAME)
    );
    assert_eq!(
        updates_dir_with(Some(&exe_path), &temp_root, Some("dev-1")),
        exe_dir
            .join("tmp")
            .join("instances")
            .join("dev-1")
            .join(UPDATES_DIRNAME)
    );
    fs::remove_file(exe_dir.join(PORTABLE_MARKER)).unwrap();
    assert_eq!(
        updates_dir_with(Some(&exe_path), &temp_root, None),
        temp_root.join("harbor").join(UPDATES_DIRNAME)
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exit_behavior_defaults_overrides_and_validation() {
    let dir = test_directory();
    let config_path = dir.join("config.toml");

    // Defaults to Close with no diagnostics.
    for source in ["", "[shell]"] {
        let loaded = parse(source);
        assert_eq!(loaded.settings.shell.exit_behavior, ExitBehavior::Close);
        assert!(loaded.diagnostics.is_empty());
    }

    // Valid values for [shell].exit_behavior.
    for (raw, expected) in [
        ("close", ExitBehavior::Close),
        ("hold", ExitBehavior::Hold),
        ("hold_on_error", ExitBehavior::HoldOnError),
    ] {
        let src = format!("[shell]\nexit_behavior = \"{raw}\"\n");
        let loaded = parse(&src);
        assert_eq!(loaded.settings.shell.exit_behavior, expected);
        assert!(loaded.diagnostics.is_empty(), "{src}");
        assert_eq!(
            candidate_from_source(&config_path, &src)
                .unwrap()
                .settings
                .shell
                .exit_behavior,
            expected
        );
    }

    // Per-profile override vs inheritance (None).
    let profiles_src = r#"
[shell]
exit_behavior = "hold"

[profiles.inherit]
name = "Inherit"
program = "cmd.exe"

[profiles.override_err]
name = "Override Error"
program = "cmd.exe"
exit_behavior = "hold_on_error"

[profiles.override_close]
name = "Override Close"
program = "cmd.exe"
exit_behavior = "close"
"#;
    let loaded = parse(profiles_src);
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert_eq!(loaded.settings.shell.exit_behavior, ExitBehavior::Hold);
    assert_eq!(loaded.settings.profiles["inherit"].exit_behavior, None);
    assert_eq!(
        loaded.settings.profiles["override_err"].exit_behavior,
        Some(ExitBehavior::HoldOnError)
    );
    assert_eq!(
        loaded.settings.profiles["override_close"].exit_behavior,
        Some(ExitBehavior::Close)
    );

    // Invalid [shell].exit_behavior falls back on startup and rejects live reload atomically.
    for invalid in [
        "[shell]\nexit_behavior = \"never\"\n",
        "[shell]\nexit_behavior = true\n",
        "[shell]\nexit_behavior = 42\n",
    ] {
        let loaded = parse(invalid);
        assert_eq!(loaded.settings.shell.exit_behavior, ExitBehavior::Close);
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error
                    && d.message.contains("shell.exit_behavior")),
            "expected shell.exit_behavior error for: {invalid}"
        );
        assert!(
            candidate_from_source(&config_path, invalid).is_err(),
            "expected live reload rejection for: {invalid}"
        );
    }

    // Invalid [profiles.<id>].exit_behavior marks that profile unavailable and rejects live reload.
    for invalid in [
        "[profiles.bad]\nname = \"Bad\"\nprogram = \"cmd.exe\"\nexit_behavior = \"keep\"\n",
        "[profiles.bad]\nname = \"Bad\"\nprogram = \"cmd.exe\"\nexit_behavior = false\n",
    ] {
        let loaded = parse(invalid);
        assert!(!loaded.settings.profiles.contains_key("bad"));
        assert!(
            loaded
                .diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error
                    && d.message.contains("profiles.exit_behavior")),
            "expected profiles.exit_behavior error for: {invalid}"
        );
        assert!(
            candidate_from_source(&config_path, invalid).is_err(),
            "expected live reload rejection for: {invalid}"
        );
    }

    // Debug output includes exit_behavior without leaking env secrets.
    let debug_src = format!("{:?}", loaded.settings.shell);
    assert!(debug_src.contains("exit_behavior"));

    fs::remove_dir_all(dir).unwrap();
}
