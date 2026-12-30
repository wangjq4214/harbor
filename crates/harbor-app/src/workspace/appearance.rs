use super::{WorkspaceUiController, WorkspaceUiState};

/// Resolved application chrome preset after applying config, session override, and system policy.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ResolvedAppearancePreset {
    #[default]
    Dark,
    Light,
    HighContrast,
}

/// Effective runtime appearance inputs consumed by `harbor-app-ui`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResolvedAppearance {
    pub preset: ResolvedAppearancePreset,
    pub reduced_transparency: bool,
    pub reduced_motion: bool,
    pub window_active: bool,
    /// True when the active wgpu adapter is a CPU/software rasterizer (e.g. WARP),
    /// forcing zero-pass opaque surface fallback without mutating `config.toml`.
    pub software_renderer: bool,
}

impl Default for ResolvedAppearance {
    fn default() -> Self {
        Self {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            window_active: true,
            software_renderer: false,
        }
    }
}

impl ResolvedAppearance {
    pub fn opaque_surfaces(self) -> bool {
        self.reduced_transparency
            || self.software_renderer
            || self.preset == ResolvedAppearancePreset::HighContrast
    }
}

/// Host OS appearance and accessibility preferences observed by the native client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SystemAppearanceSignals {
    pub dark_mode: bool,
    pub high_contrast: bool,
    pub transparency_enabled: bool,
    pub reduced_motion: bool,
}

impl Default for SystemAppearanceSignals {
    fn default() -> Self {
        Self {
            dark_mode: true,
            high_contrast: false,
            transparency_enabled: true,
            reduced_motion: false,
        }
    }
}

/// In-memory session override applied via Command Palette without modifying `config.toml`.
/// Cleared automatically when a `ConfigUpdateDto` reload arrives from `harbor-server`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AppearanceSessionOverride {
    pub mode: Option<harbor_config::AppearanceMode>,
    pub reduced_transparency: Option<bool>,
    pub reduced_motion: Option<bool>,
}

fn resolve_accessibility(
    override_: Option<bool>,
    setting: harbor_config::AccessibilityOverride,
    system: bool,
) -> bool {
    override_.unwrap_or(match setting {
        harbor_config::AccessibilityOverride::System => system,
        harbor_config::AccessibilityOverride::Enabled => true,
        harbor_config::AccessibilityOverride::Disabled => false,
    })
}

impl WorkspaceUiState {
    pub fn resolved_appearance(&self) -> ResolvedAppearance {
        let mode = self
            .appearance_override
            .mode
            .unwrap_or(self.appearance_config.mode);
        let preset = match mode {
            harbor_config::AppearanceMode::System => {
                if self.system_appearance.high_contrast {
                    ResolvedAppearancePreset::HighContrast
                } else if self.system_appearance.dark_mode {
                    ResolvedAppearancePreset::Dark
                } else {
                    ResolvedAppearancePreset::Light
                }
            }
            harbor_config::AppearanceMode::Dark => ResolvedAppearancePreset::Dark,
            harbor_config::AppearanceMode::Light => ResolvedAppearancePreset::Light,
            harbor_config::AppearanceMode::HighContrast => ResolvedAppearancePreset::HighContrast,
        };
        let reduced_transparency = resolve_accessibility(
            self.appearance_override.reduced_transparency,
            self.appearance_config.reduced_transparency,
            !self.system_appearance.transparency_enabled,
        );
        let reduced_motion = resolve_accessibility(
            self.appearance_override.reduced_motion,
            self.appearance_config.reduced_motion,
            self.system_appearance.reduced_motion,
        );
        ResolvedAppearance {
            preset,
            reduced_transparency: reduced_transparency
                || preset == ResolvedAppearancePreset::HighContrast,
            reduced_motion,
            window_active: self.window_active,
            software_renderer: self.software_renderer,
        }
    }
}

impl WorkspaceUiController {
    /// Updates the compositor backdrop availability and fallback RGB color reactively.
    pub fn set_backdrop(&self, available: bool, fallback: [f32; 3]) {
        self.update_state(|state| {
            if state.backdrop_available == available && state.backdrop_fallback == fallback {
                return false;
            }
            state.backdrop_available = available;
            state.backdrop_fallback = fallback;
            true
        });
    }

    pub fn publish_appearance_config(&self, appearance: harbor_config::AppearanceSettings) {
        self.update_state_if(
            |state| {
                state.appearance_config != appearance
                    || state.appearance_override != AppearanceSessionOverride::default()
            },
            |state| {
                state.appearance_config = appearance;
                state.appearance_override = AppearanceSessionOverride::default();
                true
            },
        );
    }

    pub fn appearance_config(&self) -> harbor_config::AppearanceSettings {
        self.store.state().read().appearance_config
    }

    pub fn publish_terminal_palette(&self, palette: harbor_config::Palette) {
        self.update_state_if(
            |state| state.terminal_palette != palette,
            |state| {
                state.terminal_palette = palette;
                true
            },
        );
    }

    pub fn terminal_palette(&self) -> harbor_config::Palette {
        self.store.state().read().terminal_palette
    }

    pub fn appearance_override(&self) -> AppearanceSessionOverride {
        self.store.state().read().appearance_override
    }

    pub fn publish_system_appearance(&self, signals: SystemAppearanceSignals) -> bool {
        self.update_state_if(
            |state| state.system_appearance != signals,
            |state| {
                state.system_appearance = signals;
                true
            },
        )
    }

    pub fn system_appearance(&self) -> SystemAppearanceSignals {
        self.store.state().read().system_appearance
    }

    pub fn apply_appearance_command(&self, command: crate::command::AppearanceCommand) {
        use crate::command::AppearanceCommand;
        use harbor_config::AppearanceMode;

        self.update_state(|state| {
            let before = state.appearance_override;
            let current = state.resolved_appearance();
            match command {
                AppearanceCommand::UseSystem => {
                    state.appearance_override.mode = Some(AppearanceMode::System);
                }
                AppearanceCommand::Dark => {
                    state.appearance_override.mode = Some(AppearanceMode::Dark);
                }
                AppearanceCommand::Light => {
                    state.appearance_override.mode = Some(AppearanceMode::Light);
                }
                AppearanceCommand::HighContrast => {
                    state.appearance_override.mode = Some(AppearanceMode::HighContrast);
                }
                AppearanceCommand::ToggleReducedTransparency => {
                    state.appearance_override.reduced_transparency =
                        Some(!current.reduced_transparency);
                }
                AppearanceCommand::ToggleReducedMotion => {
                    state.appearance_override.reduced_motion = Some(!current.reduced_motion);
                }
                AppearanceCommand::ResetToConfig => {
                    state.appearance_override = AppearanceSessionOverride::default();
                }
            }
            state.appearance_override != before || state.resolved_appearance() != current
        });
    }

    pub fn set_window_active(&self, active: bool) {
        if !active {
            self.tabs.drag().cancel();
        }
        self.update_state(|state| {
            if state.window_active == active {
                return false;
            }
            state.window_active = active;
            true
        });
    }

    pub fn set_software_renderer(&self, software_renderer: bool) {
        self.update_state(|state| {
            if state.software_renderer == software_renderer {
                return false;
            }
            state.software_renderer = software_renderer;
            true
        });
    }

    pub fn software_renderer(&self) -> bool {
        self.store.state().read().software_renderer
    }

    pub fn resolved_appearance(&self) -> ResolvedAppearance {
        self.store.state().read().resolved_appearance()
    }
}
