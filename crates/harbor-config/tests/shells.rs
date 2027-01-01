use harbor_config::{
    DiagnosticLevel, ProfileId, SessionProfile, Settings, ShellId, ShellSettings, append_profile,
    candidate_from_source, load_candidate_from_path, load_from_path,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Config(PathBuf);
impl Config {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "harbor-shells-config-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("child dir")).unwrap();
        Self(root.join("config.toml"))
    }
    fn write(&self, source: &str) {
        fs::write(&self.0, source).unwrap();
    }
}
impl Drop for Config {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}

#[test]
fn shell_id_matches_profile_id_grammar_and_debug_redacts_environment() {
    assert!(ShellId::new("pwsh_7-dev").is_some());
    assert!(ShellId::new("A1").is_some());
    for invalid in ["", "a.b", "a b", "a/b", "中文"] {
        assert!(ShellId::new(invalid).is_none(), "{invalid:?}");
    }

    let config = Config::new();
    config.write(
        r#"
[shells.pwsh_7-dev]
program = "pwsh.exe"
args = ["-NoLogo"]

[shells.pwsh_7-dev.environment]
SECRET_TOKEN = "SYNTHETIC_SECRET_VALUE"
"#,
    );
    let loaded = load_candidate_from_path(&config.0).unwrap();
    assert!(loaded.diagnostics.is_empty());
    let def = &loaded.settings.shells["pwsh_7-dev"];
    assert_eq!(def.program, "pwsh.exe");
    assert_eq!(def.args, ["-NoLogo"]);
    assert_eq!(def.environment["SECRET_TOKEN"], "SYNTHETIC_SECRET_VALUE");
    let debug = format!("{loaded:?}");
    assert!(!debug.contains("SYNTHETIC_SECRET_VALUE"));
    assert!(debug.contains("<redacted>"));
}

#[test]
fn shell_references_resolve_args_replace_clear_append_and_directory_overrides() {
    let config = Config::new();
    config.write(
        r#"
[shells.pwsh]
program = "pwsh.exe"
args = ["-NoLogo"]

[shells.pwsh.environment]
BASE = "shell"
SHARED = "from-shell"

[shell]
shell = "pwsh"
directory = "child dir"

[profiles.inherit]
name = "Inherit"
shell = "pwsh"

[profiles.append]
name = "Append"
shell = "pwsh"
extra_args = ["-NoProfile"]

[profiles.replace]
name = "Replace"
shell = "pwsh"
args = ["-Command", "echo hi"]

[profiles.clear]
name = "Clear"
shell = "pwsh"
args = []

[profiles.dir_override]
name = "Dir Override"
shell = "pwsh"
directory = "child dir"

[profiles.home_dir]
name = "Home Dir"
shell = "pwsh"
directory = "~"
"#,
    );

    let startup = load_from_path(&config.0);
    let live = load_candidate_from_path(&config.0).unwrap();
    assert!(live.diagnostics.is_empty(), "{live:?}");
    assert_eq!(startup, live);

    let child_dir = config.0.parent().unwrap().join("child dir");
    assert_eq!(live.settings.shell.program.as_deref(), Some("pwsh.exe"));
    assert_eq!(live.settings.shell.args, ["-NoLogo"]);
    assert_eq!(
        live.settings.shell.directory.as_deref(),
        Some(child_dir.as_path())
    );
    assert_eq!(live.settings.shell.environment["BASE"], "shell");

    assert_eq!(
        live.settings.profiles["inherit"].launch.program.as_deref(),
        Some("pwsh.exe")
    );
    assert_eq!(live.settings.profiles["inherit"].launch.args, ["-NoLogo"]);
    assert_eq!(
        live.settings.profiles["append"].launch.args,
        ["-NoLogo", "-NoProfile"]
    );
    assert_eq!(
        live.settings.profiles["replace"].launch.args,
        ["-Command", "echo hi"]
    );
    assert!(live.settings.profiles["clear"].launch.args.is_empty());
    assert_eq!(
        live.settings.profiles["dir_override"]
            .launch
            .directory
            .as_deref(),
        Some(child_dir.as_path())
    );
    let home = harbor_config::default_launch_directory().unwrap();
    if Some(home.as_path()) == dirs::home_dir().as_deref() {
        assert_eq!(
            live.settings.profiles["home_dir"]
                .launch
                .directory
                .as_deref(),
            Some(home.as_path())
        );
    }
}

#[test]
fn environment_merges_across_layers_and_protects_term() {
    let config = Config::new();
    config.write(
        r#"
[shells.pwsh]
program = "pwsh.exe"

[shells.pwsh.environment]
BASE = "shell"
SharedVar = "old"
CLEAR_ME = "not-empty"
TERM = "xterm-256color"

[profiles.work]
name = "Work"
shell = "pwsh"

[profiles.work.environment]
sharedvar = "new"
CLEAR_ME = ""
EXTRA = "val"
"#,
    );

    let loaded = load_candidate_from_path(&config.0).unwrap();
    assert!(loaded.diagnostics.is_empty(), "{loaded:?}");
    let env = &loaded.settings.profiles["work"].launch.environment;
    assert_eq!(env["BASE"], "shell");
    assert_eq!(env["CLEAR_ME"], "");
    assert_eq!(env["EXTRA"], "val");
    assert_eq!(env["TERM"], "xterm-256color");

    #[cfg(windows)]
    {
        assert_eq!(env.get("sharedvar").map(String::as_str), Some("new"));
        assert!(!env.contains_key("SharedVar"));
        assert_eq!(env.len(), 5);
    }
    #[cfg(not(windows))]
    {
        assert_eq!(env.get("SharedVar").map(String::as_str), Some("old"));
        assert_eq!(env.get("sharedvar").map(String::as_str), Some("new"));
    }

    // Protected TERM rejected in either layer without leaking value.
    for bad in [
        "[shells.pwsh]\nprogram = 'pwsh.exe'\nenvironment = { TERM = 'SYNTHETIC_SECRET' }",
        "[shells.pwsh]\nprogram = 'pwsh.exe'\n[profiles.w]\nname = 'W'\nshell = 'pwsh'\nenvironment = { TERM = 'SYNTHETIC_SECRET' }",
    ] {
        config.write(bad);
        let err = load_candidate_from_path(&config.0).unwrap_err();
        let text = format!("{err:#} {err:?}");
        assert!(!text.contains("SYNTHETIC_SECRET"), "{text}");
        assert!(text.contains("TERM"), "{text}");
    }
}

#[test]
fn live_reload_rejects_every_invalid_shell_and_reference_atomically() {
    let config = Config::new();
    let base_shell = "[shells.pwsh]\nprogram = 'pwsh.exe'\nargs = ['-NoLogo']\n";
    let invalid_cases = [
        "shells = []".to_owned(),
        "[shells]\nbad = 'not-a-table'".to_owned(),
        "[shells.'bad.id']\nprogram = 'pwsh.exe'".to_owned(),
        "[shells.bad]\nargs = ['-NoLogo']".to_owned(),
        "[shells.bad]\nprogram = ''".to_owned(),
        "[shells.bad]\nprogram = \"pwsh\\u0000.exe\"".to_owned(),
        "[shells.bad]\nprogram = 'pwsh.exe'\nargs = [1]".to_owned(),
        "[shells.bad]\nprogram = 'pwsh.exe'\nargs = [\"a\\u0000b\"]".to_owned(),
        "[shells.bad]\nprogram = 'pwsh.exe'\nenvironment = { A = \"SYNTHETIC_SECRET\\u0000\" }"
            .to_owned(),
        "[shells.bad]\nprogram = 'pwsh.exe'\ndirectory = 'child dir'".to_owned(),
        "[shells.bad]\nprogram = 'pwsh.exe'\nshell = 'pwsh'".to_owned(),
        "[shells.bad]\nprogram = 'pwsh.exe'\nunknown = true".to_owned(),
        format!("{base_shell}[shell]\nshell = 'pwsh'\nprogram = 'cmd.exe'"),
        format!("{base_shell}[shell]\nshell = 'pwsh'\nargs = []\nextra_args = ['-NoProfile']"),
        format!("{base_shell}[shell]\nprogram = 'cmd.exe'\nextra_args = ['/K']"),
        format!("{base_shell}[shell]\nextra_args = ['-NoProfile']"),
        format!("{base_shell}[shell]\nshell = 'missing'"),
        format!("{base_shell}[shell]\nshell = 'bad.id'"),
        format!("{base_shell}[shell]\nshell = 'pwsh'\nextra_args = [1]"),
        format!("{base_shell}[profiles.p]\nname = 'P'\nshell = 'pwsh'\nprogram = 'cmd.exe'"),
        format!("{base_shell}[profiles.p]\nname = 'P'"),
        format!(
            "{base_shell}[profiles.p]\nname = 'P'\nshell = 'pwsh'\nargs = []\nextra_args = ['-NoProfile']"
        ),
        format!("{base_shell}[profiles.p]\nname = 'P'\nprogram = 'cmd.exe'\nextra_args = ['/K']"),
        format!("{base_shell}[profiles.p]\nname = 'P'\nshell = 'missing'"),
        format!("{base_shell}[profiles.p]\nname = 'P'\nshell = 'bad.id'"),
        format!("{base_shell}[profiles.p]\nname = 'P'\nshell = 'pwsh'\nextra_args = [1]"),
        format!(
            "{base_shell}[profiles.proj]\nname = 'Proj'\nshell = 'pwsh'\n[profiles.proj.project]\nkind = 'pwsh'\ntarget = ''\ndirectory = 'C:\\\\Windows'"
        ),
        format!(
            "{base_shell}[profiles.proj]\nname = 'Proj'\nprogram = 'pwsh'\nextra_args = ['-NoLogo']\n[profiles.proj.project]\nkind = 'pwsh'\ntarget = ''\ndirectory = 'C:\\\\Windows'"
        ),
    ];

    for source in invalid_cases {
        config.write(&source);
        let err = load_candidate_from_path(&config.0).unwrap_err();
        let message = err.to_string();
        assert!(
            err.diagnostics
                .iter()
                .any(|d| d.level == DiagnosticLevel::Error),
            "{source}"
        );
        for suffix in [
            "; using",
            "; profile unavailable",
            "; profiles unavailable",
            "; shell unavailable",
            "; shells unavailable",
            "; ignoring",
        ] {
            assert!(
                !message.contains(suffix),
                "unexpected fallback suffix {suffix:?} in {message:?} for:\n{source}"
            );
        }
        assert!(
            !format!("{err:#} {err:?}").contains("SYNTHETIC_SECRET"),
            "{message}"
        );
    }
}

#[test]
fn startup_recovers_partially_while_live_reload_rejects_atomically() {
    let config = Config::new();
    let source = r#"
[shells.ok]
program = "pwsh.exe"
args = ["-NoLogo"]

[shells.bad]
program = "cmd.exe"
directory = "child dir"

[shell]
shell = "missing"
directory = "child dir"
[shell.environment]
KEEP_ME = "1"

[profiles.good]
name = "Good"
shell = "ok"
extra_args = ["-NoProfile"]

[profiles.broken]
name = "Broken"
shell = "bad"
"#;
    config.write(source);

    let err = load_candidate_from_path(&config.0).unwrap_err();
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );

    let startup = load_from_path(&config.0);
    assert!(startup.settings.shells.contains_key("ok"));
    assert!(!startup.settings.shells.contains_key("bad"));
    assert!(startup.settings.profiles.contains_key("good"));
    assert_eq!(
        startup.settings.profiles["good"].launch.args,
        ["-NoLogo", "-NoProfile"]
    );
    assert!(!startup.settings.profiles.contains_key("broken"));
    assert!(startup.settings.shell.program.is_none());
    assert!(startup.settings.shell.args.is_empty());
    assert_eq!(
        startup.settings.shell.directory.as_deref(),
        Some(config.0.parent().unwrap().join("child dir").as_path())
    );
    assert_eq!(startup.settings.shell.environment["KEEP_ME"], "1");

    // [shell] conflicting args + extra_args recovers args = [] while keeping program.
    config.write(
        "[shells.ok]\nprogram = 'pwsh.exe'\nargs = ['-NoLogo']\n[shell]\nshell = 'ok'\nargs = []\nextra_args = ['-NoProfile']\n",
    );
    let startup_conflict = load_from_path(&config.0);
    assert_eq!(
        startup_conflict.settings.shell.program.as_deref(),
        Some("pwsh.exe")
    );
    assert!(startup_conflict.settings.shell.args.is_empty());
    assert!(
        startup_conflict
            .diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );

    // [shell] standalone extra_args ignores extra_args while keeping valid program/args.
    config.write("[shell]\nprogram = 'cmd.exe'\nargs = ['/K']\nextra_args = ['/Q']\n");
    let startup_standalone = load_from_path(&config.0);
    assert_eq!(
        startup_standalone.settings.shell.program.as_deref(),
        Some("cmd.exe")
    );
    assert_eq!(startup_standalone.settings.shell.args, ["/K"]);
    assert!(
        startup_standalone
            .diagnostics
            .iter()
            .any(|d| d.level == DiagnosticLevel::Error)
    );
}

#[test]
fn backward_compatibility_and_quick_save_preserve_shells_table() {
    let config = Config::new();
    let source = r#"# keep header
[shells.pwsh]
program = "pwsh.exe"
args = ["-NoLogo"] # keep comment

[shell]
program = "cmd.exe"
args = ["/K"]

[profiles.legacy]
name = "Legacy"
program = "cmd.exe"

[profiles.modern]
name = "Modern"
shell = "pwsh"
extra_args = ["-NoProfile"]
"#;
    config.write(source);

    let loaded = load_candidate_from_path(&config.0).unwrap();
    assert_eq!(loaded.settings.shell.program.as_deref(), Some("cmd.exe"));
    assert_eq!(loaded.settings.shell.args, ["/K"]);
    assert_eq!(
        loaded.settings.profiles["legacy"].launch.program.as_deref(),
        Some("cmd.exe")
    );
    assert_eq!(
        loaded.settings.profiles["modern"].launch.args,
        ["-NoLogo", "-NoProfile"]
    );

    let new_profile = SessionProfile {
        name: "Saved Standalone".into(),
        launch: ShellSettings {
            program: Some("cmd.exe".into()),
            args: vec!["/K".into()],
            directory: None,
            environment: Default::default(),
            integration: true,
            exit_behavior: harbor_config::ExitBehavior::Close,
        },
        project: None,
        integration: None,
        exit_behavior: None,
    };
    let (updated, saved_loaded) = append_profile(&config.0, source, &new_profile).unwrap();
    assert!(updated.contains("# keep header"));
    assert!(
        updated
            .contains("[shells.pwsh]\nprogram = \"pwsh.exe\"\nargs = [\"-NoLogo\"] # keep comment")
    );
    assert!(updated.contains("[profiles.modern]\nname = \"Modern\"\nshell = \"pwsh\""));
    assert!(saved_loaded.settings.shells.contains_key("pwsh"));
    assert!(
        saved_loaded
            .settings
            .profiles
            .contains_key(&ProfileId::new("saved-1").unwrap())
    );
    assert_eq!(
        saved_loaded.settings.profiles["saved-1"]
            .launch
            .program
            .as_deref(),
        Some("cmd.exe")
    );
    assert!(candidate_from_source(&config.0, &updated).is_ok());

    // Ensure Settings::default() stays empty when no shells table is present.
    assert!(Settings::default().shells.is_empty());
}

#[test]
fn shell_and_profile_integration_flags_validate_and_reload_atomically() {
    let config = Config::new();

    // Default: enabled.
    let defaults = load_from_path(&config.0);
    assert!(defaults.settings.shell.integration);
    assert!(defaults.diagnostics.is_empty());

    // Explicit [shell].integration = false and per-profile overrides.
    let source = r#"
[shell]
integration = false

[profiles.inherited]
name = "Inherited"
program = "pwsh.exe"

[profiles.forced_on]
name = "ForcedOn"
program = "pwsh.exe"
integration = true

[profiles.forced_off]
name = "ForcedOff"
program = "cmd.exe"
integration = false
"#;
    let loaded = candidate_from_source(&config.0, source).expect("valid candidate");
    assert!(!loaded.settings.shell.integration);
    assert_eq!(loaded.settings.profiles["inherited"].integration, None);
    assert_eq!(
        loaded.settings.profiles["forced_on"].integration,
        Some(true)
    );
    assert_eq!(
        loaded.settings.profiles["forced_off"].integration,
        Some(false)
    );

    // [shells.<id>].integration is rejected (ADR 0134).
    let bad_shell_def = r#"
[shells.pwsh]
program = "pwsh.exe"
integration = false
"#;
    assert!(candidate_from_source(&config.0, bad_shell_def).is_err());

    // Non-boolean [shell].integration falls back to true on startup with a diagnostic,
    // and rejects live reload atomically.
    std::fs::write(&config.0, "[shell]\nintegration = \"yes\"\n").unwrap();
    let startup = load_from_path(&config.0);
    assert!(startup.settings.shell.integration);
    assert!(
        startup
            .diagnostics
            .iter()
            .any(|d| d.message.contains("shell.integration must be a boolean"))
    );
    assert!(candidate_from_source(&config.0, "[shell]\nintegration = \"yes\"\n").is_err());

    // Non-boolean [profiles.<id>].integration rejects live reload and makes profile unavailable.
    let bad_profile = r#"
[profiles.bad]
name = "Bad"
program = "pwsh.exe"
integration = 1
"#;
    assert!(candidate_from_source(&config.0, bad_profile).is_err());
    std::fs::write(&config.0, bad_profile).unwrap();
    let startup_bad_profile = load_from_path(&config.0);
    assert!(!startup_bad_profile.settings.profiles.contains_key("bad"));
    assert!(
        startup_bad_profile
            .diagnostics
            .iter()
            .any(|d| d.message.contains("profiles.integration must be a boolean"))
    );
}
