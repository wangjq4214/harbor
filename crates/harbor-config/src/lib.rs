//! Startup settings and application-wide behavior constants.
//!
//! User settings are loaded once from `~/.harbor/config.toml`. Missing or
//! unreadable files and invalid TOML fall back to complete defaults. Once TOML
//! parses, ordinary fields recover independently while the color palette is
//! validated and committed atomically.

use std::{collections::BTreeMap, path::PathBuf};

mod color;
mod parse;
mod paths;
mod profile_save;
mod profiles;
pub mod project;
mod resume;
mod shells;
pub mod state_json;
mod theme_defaults;

pub use color::{Color, Palette, Rgba};
pub use parse::{
    CandidateError, candidate_from_source, load, load_candidate_from_path, load_from_path,
    load_with_path,
};
pub use paths::{
    CLIPBOARD_IMAGES_DIRNAME, EDITOR_SNAPSHOTS_DIRNAME, RESUME_RECORDS_FILENAME,
    SHELL_INTEGRATION_DIRNAME, TAB_GROUPS_FILENAME, UPDATES_DIRNAME, WINDOW_STATE_FILENAME,
    WORKSPACE_STATE_FILENAME, clipboard_images_dir_with, default_clipboard_images_dir,
    default_config_path, default_editor_snapshots_dir, default_launch_directory,
    default_resume_records_path, default_shell_integration_dir, default_tab_groups_path,
    default_updates_dir, default_window_state_path, editor_snapshots_dir_with, expand_tilde_path,
    expand_tilde_path_with, is_portable_mode, portable_dir_for, resume_records_path_in_dir,
    resume_records_path_with, shell_integration_dir_in_dir, tab_groups_path_in_dir,
    tab_groups_path_with, updates_dir_with, validate_directory_string, window_state_path_in_dir,
    window_state_path_with, workspace_state_path_in_dir,
};
pub use profile_save::append_profile;
pub use profiles::{ProfileId, SessionProfile};
pub use project::{AgentInvocation, ProjectEnvironment, ProjectRecipe};
pub use resume::{
    ResumePolicy, ResumeSettings, ResumeTrustDecision, TrustedProgramRule, escape_resume_display,
    evaluate_resume_trust, format_escaped_command,
};
pub use shells::{ShellDefinition, ShellId};
pub use theme_defaults::{
    BACKGROUND, BLINK_INTERVAL_MS, DEFAULT_UI_FONT_SIZE, FONT_SIZE, FONT_SIZE_MAX, FONT_SIZE_MIN,
    SCROLLBAR_BORDER_RADIUS, SCROLLBAR_COLOR, SCROLLBAR_HIDE_DELAY_MS, SCROLLBAR_MARGIN,
    SCROLLBAR_MIN_THUMB_HEIGHT, SCROLLBAR_WIDTH, SELECTION_COLOR, SPLIT_RATIO_MAX, SPLIT_RATIO_MIN,
    TEXT_PADDING, UI_FONT_SIZE_MAX, UI_FONT_SIZE_MIN, WindowBackdropStyle,
};

pub(crate) use parse::error;
#[cfg(test)]
use parse::{parse_document, parse_document_at_with_home};
#[cfg(test)]
use paths::{PORTABLE_CONFIG, PORTABLE_MARKER, config_path, default_launch_directory_with};

/// Ordinal case-insensitive comparison shared by Windows env-key matching and resume trust rules.
pub(crate) fn eq_ignore_case_ordinal(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
        let a: Vec<u16> = a.encode_utf16().collect();
        let b: Vec<u16> = b.encode_utf16().collect();
        // SAFETY: Both slices are valid UTF-16 buffers passed with exact lengths.
        unsafe { CompareStringOrdinal(&a, &b, true) == CSTR_EQUAL }
    }
    #[cfg(not(windows))]
    {
        a.to_lowercase() == b.to_lowercase()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub font: FontSettings,
    pub cursor: CursorSettings,
    pub gpu: GpuSettings,
    pub history: HistoryLimits,
    /// Reusable shell catalog (`[shells.<id>]`), keyed by persistent TOML identity.
    pub shells: BTreeMap<ShellId, ShellDefinition>,
    pub shell: ShellSettings,
    /// Complete independent catalog, keyed by persistent TOML identity.
    pub profiles: BTreeMap<ProfileId, SessionProfile>,
    pub colors: Palette,
    pub appearance: AppearanceSettings,
    pub keybindings: RawKeybindings,
    pub clipboard: ClipboardSettings,
    pub editor: Option<EditorSettings>,
    pub workspace: WorkspaceSettings,
    pub update: UpdateSettings,
    pub resume: ResumeSettings,
}

/// Default terminal cursor shape (`[cursor].shape`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// Terminal cursor styling while its pane or window is unfocused (`[cursor].unfocused`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UnfocusedCursorStyle {
    #[default]
    Hidden,
    Hollow,
}

/// Default terminal cursor configuration (`[cursor]`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CursorSettings {
    pub shape: CursorShape,
    pub blink: bool,
    pub unfocused: UnfocusedCursorStyle,
}

impl Default for CursorSettings {
    fn default() -> Self {
        Self {
            shape: CursorShape::Block,
            blink: true,
            unfocused: UnfocusedCursorStyle::Hidden,
        }
    }
}

/// Startup GPU adapter selection preference (`[gpu].preference`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GpuPreference {
    #[default]
    Auto,
    LowPower,
    HighPerformance,
}

/// Startup GPU adapter selection settings (`[gpu]`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GpuSettings {
    pub preference: GpuPreference,
}

/// External editor launch settings (`[editor]`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EditorSettings {
    pub program: String,
    pub args: Vec<String>,
}

/// Update channel selection policy (`[update].channel`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UpdateChannel {
    #[default]
    Auto,
    Stable,
    Nightly,
}

/// Built-in channel-aware auto-update settings (`[update]`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UpdateSettings {
    /// Target release channel (`"auto"`, `"stable"`, or `"nightly"`). Defaults to `"auto"`.
    pub channel: UpdateChannel,
    /// Enables automatic background checks on packaged builds (`stable`/`nightly`).
    /// Unbranded local dev builds skip automatic background checks regardless of this default.
    pub check: bool,
    /// Background check cadence in hours (`1..=720`, default `24`).
    pub check_interval_hours: u32,
}

impl UpdateSettings {
    pub const MIN_CHECK_INTERVAL_HOURS: u32 = 1;
    pub const MAX_CHECK_INTERVAL_HOURS: u32 = 720;
    pub const DEFAULT_CHECK_INTERVAL_HOURS: u32 = 24;
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Auto,
            check: true,
            check_interval_hours: Self::DEFAULT_CHECK_INTERVAL_HOURS,
        }
    }
}

/// Opt-in workspace layout persistence and cold-start restoration settings (`[workspace]`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorkspaceSettings {
    /// When `true`, persist layout and launch metadata to `workspace-state.json`
    /// and restore it on `harbor-server` cold start. Defaults to `false`.
    pub restore_session: bool,
}

/// Independent per-session primary-history bounds; bytes measure retained UTF-8 text,
/// not allocated memory. Zero is a zero allowance, never means unlimited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryLimits {
    pub max_rows: usize,
    pub max_bytes: usize,
}

impl HistoryLimits {
    pub const MAX_ROWS: usize = 16_000;
    pub const MAX_BYTES: usize = 16 * 1024 * 1024;

    pub fn is_valid(self) -> bool {
        self.max_rows <= Self::MAX_ROWS && self.max_bytes <= Self::MAX_BYTES
    }
}

impl Default for HistoryLimits {
    fn default() -> Self {
        Self {
            max_rows: 4_000,
            max_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Startup policy for host-authorized OSC 52 system clipboard writes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Osc52WritePolicy {
    #[default]
    Allow,
    Deny,
    Confirm,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardSettings {
    pub osc52_write: Osc52WritePolicy,
    /// When `true`, `app.paste` falls back to injecting a temp PNG path when the clipboard holds an image and no text.
    pub paste_image_path: bool,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            osc52_write: Osc52WritePolicy::default(),
            paste_image_path: true,
        }
    }
}

/// Built-in application chrome appearance preset (`[appearance].mode`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AppearanceMode {
    #[default]
    System,
    Dark,
    Light,
    HighContrast,
}

/// Tri-state accessibility override (`"system"` or boolean `true`/`false`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AccessibilityOverride {
    #[default]
    System,
    Enabled,
    Disabled,
}

/// Application chrome appearance and accessibility fallback configuration (`[appearance]`).
/// Intentionally excludes raw shader, blur, refraction, or rim parameters (ADR 0070).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AppearanceSettings {
    pub mode: AppearanceMode,
    pub reduced_transparency: AccessibilityOverride,
    pub reduced_motion: AccessibilityOverride,
}

/// Raw structured bindings keyed by stable command ID. Command semantics are application-owned.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawKeybindings {
    pub entries: BTreeMap<String, Vec<RawKeybinding>>,
    /// False when the TOML table or any command/binding had the wrong value shape.
    pub valid: bool,
}

/// One structured, single-stroke keybinding from startup configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawKeybinding {
    pub modifiers: Vec<String>,
    pub key: String,
}

impl Default for RawKeybindings {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            valid: true,
        }
    }
}

/// Independent font configuration for application UI / chrome (`[font.ui]`).
#[derive(Clone, Debug, PartialEq)]
pub struct UiFontSettings {
    /// Requested DirectWrite family for UI chrome. `None` uses the OS default UI font.
    pub family: Option<String>,
    pub size: f32,
    /// Ordered fallback family names checked before DirectWrite system fallback.
    pub fallback: Vec<String>,
}

impl Default for UiFontSettings {
    fn default() -> Self {
        Self {
            family: None,
            size: DEFAULT_UI_FONT_SIZE,
            fallback: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontSettings {
    /// Requested DirectWrite family. `None` delegates primary selection to Windows.
    pub family: Option<String>,
    pub size: f32,
    /// Ordered fallback family names checked before DirectWrite system fallback.
    pub fallback: Vec<String>,
    /// Independent UI / chrome font settings (`[font.ui]`).
    pub ui: UiFontSettings,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            family: None,
            size: FONT_SIZE,
            fallback: Vec::new(),
            ui: UiFontSettings::default(),
        }
    }
}

/// Policy controlling whether a pane closes or stays open for inspection after its process exits.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExitBehavior {
    #[default]
    Close,
    Hold,
    HoldOnError,
}

#[derive(Clone, Eq, PartialEq)]
pub struct ShellSettings {
    /// Requested executable. `None` uses platform defaults (Windows: pwsh → powershell → COMSPEC/cmd).
    pub program: Option<String>,
    pub args: Vec<String>,
    /// Literal child-only overrides. Values are intentionally excluded from Debug.
    pub environment: BTreeMap<String, String>,
    /// Validated absolute directory, anchored at the configuration file.
    pub directory: Option<PathBuf>,
    /// Whether to inject built-in automatic shell integration (`[shell].integration`, default `true`).
    pub integration: bool,
    /// Pane exit retention policy (`[shell].exit_behavior`, default `"close"`).
    pub exit_behavior: ExitBehavior,
}

impl Default for ShellSettings {
    fn default() -> Self {
        Self {
            program: None,
            args: Vec::new(),
            environment: BTreeMap::new(),
            directory: None,
            integration: true,
            exit_behavior: ExitBehavior::default(),
        }
    }
}

impl std::fmt::Debug for ShellSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellSettings")
            .field("program", &self.program)
            .field("argument_count", &self.args.len())
            .field("environment", &"<redacted>")
            .field("directory", &self.directory)
            .field("integration", &self.integration)
            .field("exit_behavior", &self.exit_behavior)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticLevel {
    Warning,
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub level: DiagnosticLevel,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsLoad {
    pub settings: Settings,
    pub diagnostics: Vec<Diagnostic>,
}

impl SettingsLoad {
    fn defaults(message: impl Into<String>) -> Self {
        Self {
            settings: Settings::default(),
            diagnostics: vec![Diagnostic {
                level: DiagnosticLevel::Error,
                message: message.into(),
            }],
        }
    }
}

#[cfg(test)]
mod tests;
