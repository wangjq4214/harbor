//! Application workspace state and Host-published global UI controller.

use crate::{
    command::{AppCommand, AppCommandRequest, ResolvedKeybindings},
    notifications::{ConfigurationNoticeSource, ConfigurationNotices},
    tab_manager::TabSnapshot,
    tab_view::{TabFocusPolicy, TabUiController},
    terminal_view::TerminalWidgetBridge,
};
use harbor_widget::{FocusHandle, Store, TextEditingController, view::BuildCx};
mod fuzzy;
mod palette;
pub(crate) mod quick_save;
mod search_bar;
mod tab_groups;
pub use fuzzy::{FuzzyMatch, fuzzy_match};
pub use palette::{
    PaletteEditorLifetime, PaletteEntry, PaletteLevel, PaletteState,
    availability as palette_availability, candidates as palette_candidates,
};
pub use quick_save::{
    ProjectReview, QuickSaveDraft, QuickSaveLifetime, QuickSaveState, QuickSaveSubmission,
};
pub use search_bar::{SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchScope, SearchUiState};
use std::sync::Arc;
pub use tab_groups::{
    GroupContextMenuState, GroupEditorMode, GroupEditorState, GroupEditorSubmission,
};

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
}

impl Default for ResolvedAppearance {
    fn default() -> Self {
        Self {
            preset: ResolvedAppearancePreset::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            window_active: true,
        }
    }
}

impl ResolvedAppearance {
    pub fn opaque_surfaces(self) -> bool {
        self.reduced_transparency || self.preset == ResolvedAppearancePreset::HighContrast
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

#[derive(Clone)]
pub struct WorkspaceUiState {
    pub keybindings: Option<Arc<ResolvedKeybindings>>,
    pub(crate) profiles:
        Arc<std::collections::BTreeMap<harbor_config::ProfileId, harbor_config::SessionProfile>>,
    pub(crate) profiles_revision: u64,
    pub appearance_config: harbor_config::AppearanceSettings,
    pub appearance_override: AppearanceSessionOverride,
    pub terminal_palette: harbor_config::Palette,
    pub system_appearance: SystemAppearanceSignals,
    pub window_active: bool,
    pub notices: ConfigurationNotices,
    pub popups: crate::popups::PopupSlot,
    pub disconnect_reason: Option<String>,
}

impl Default for WorkspaceUiState {
    fn default() -> Self {
        Self {
            keybindings: None,
            profiles: Arc::default(),
            profiles_revision: 0,
            appearance_config: harbor_config::AppearanceSettings::default(),
            appearance_override: AppearanceSessionOverride::default(),
            terminal_palette: harbor_config::Palette::default(),
            system_appearance: SystemAppearanceSignals::default(),
            window_active: true,
            notices: ConfigurationNotices::default(),
            popups: crate::popups::PopupSlot::default(),
            disconnect_reason: None,
        }
    }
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
        let reduced_transparency = match self.appearance_override.reduced_transparency {
            Some(explicit) => explicit,
            None => match self.appearance_config.reduced_transparency {
                harbor_config::AccessibilityOverride::System => {
                    !self.system_appearance.transparency_enabled
                }
                harbor_config::AccessibilityOverride::Enabled => true,
                harbor_config::AccessibilityOverride::Disabled => false,
            },
        };
        let reduced_motion = match self.appearance_override.reduced_motion {
            Some(explicit) => explicit,
            None => match self.appearance_config.reduced_motion {
                harbor_config::AccessibilityOverride::System => {
                    self.system_appearance.reduced_motion
                }
                harbor_config::AccessibilityOverride::Enabled => true,
                harbor_config::AccessibilityOverride::Disabled => false,
            },
        };
        ResolvedAppearance {
            preset,
            reduced_transparency: reduced_transparency
                || preset == ResolvedAppearancePreset::HighContrast,
            reduced_motion,
            window_active: self.window_active,
        }
    }
}

type SplitRatioQueue = std::rc::Rc<std::cell::RefCell<Vec<(Vec<bool>, f32)>>>;

/// App-wide publication and the sole one-shot action inbox, independent of tab sync.
#[derive(Clone)]
pub struct WorkspaceUiController {
    #[doc(hidden)]
    pub store: Store<WorkspaceUiState, AppCommandRequest>,
    #[doc(hidden)]
    pub tabs: TabUiController,
    terminal_focus: FocusHandle,
    pane_focus: std::rc::Rc<
        std::cell::RefCell<std::collections::HashMap<crate::tab_manager::SessionId, FocusHandle>>,
    >,
    search_focus: FocusHandle,
    palette_focus: FocusHandle,
    disconnect_focus: FocusHandle,
    #[doc(hidden)]
    pub pane_allocations: crate::pane_layout::PaneAllocations,
    pane_drag: crate::pane_drag::PaneDragController,
    pending_split_ratios: SplitRatioQueue,
    scratchpad: crate::scratchpad::ScratchpadController,
}

impl WorkspaceUiController {
    pub fn new(
        snapshots: Vec<TabSnapshot>,
        active_bridge: Option<TerminalWidgetBridge>,
        logical_width: f64,
    ) -> Self {
        Self {
            store: Store::new(WorkspaceUiState::default()),
            tabs: TabUiController::new(snapshots, active_bridge, logical_width),
            terminal_focus: FocusHandle::new(),
            pane_focus: Default::default(),
            search_focus: FocusHandle::new(),
            palette_focus: FocusHandle::new(),
            disconnect_focus: FocusHandle::new(),
            pane_allocations: Default::default(),
            pane_drag: crate::pane_drag::PaneDragController::new(),
            pending_split_ratios: Default::default(),
            scratchpad: crate::scratchpad::ScratchpadController::new(),
        }
    }

    pub fn scratchpad(&self) -> &crate::scratchpad::ScratchpadController {
        &self.scratchpad
    }

    pub fn scratchpad_focus(&self) -> FocusHandle {
        self.scratchpad.focus_handle()
    }

    pub fn advance_scratchpad_idle(
        &self,
        now: std::time::Instant,
    ) -> (bool, Option<std::time::Instant>) {
        self.scratchpad.advance_idle(now)
    }

    pub fn pane_drag(&self) -> &crate::pane_drag::PaneDragController {
        &self.pane_drag
    }

    pub fn record_split_ratio(&self, path: Vec<bool>, ratio: f32) {
        if ratio.is_finite() {
            self.pending_split_ratios.borrow_mut().push((
                path,
                ratio.clamp(
                    harbor_config::SPLIT_RATIO_MIN,
                    harbor_config::SPLIT_RATIO_MAX,
                ),
            ));
        }
    }

    pub fn drain_split_ratios(&self) -> Vec<(Vec<bool>, f32)> {
        std::mem::take(&mut *self.pending_split_ratios.borrow_mut())
    }

    /// Scoped editor/button intents may only act on the still-live popup lifetime.
    pub fn popup_request_is_current(&self, request: AppCommandRequest) -> bool {
        match request.source {
            crate::command::CommandSource::Popup { generation } => {
                self.store.state().read().popups.is_current(generation)
            }
            _ => true,
        }
    }

    pub fn is_popup_generation_current(&self, generation: u64) -> bool {
        self.store.state().read().popups.is_current(generation)
    }

    pub fn popup_is_open(&self) -> bool {
        self.store.state().read().popups.active().is_some()
    }

    pub fn dispatcher(&self) -> harbor_widget::Dispatcher<AppCommandRequest> {
        self.store.dispatcher()
    }

    pub fn watch_state(&self, cx: &mut BuildCx) -> WorkspaceUiState {
        self.store.watch(cx).clone()
    }

    pub fn palette_focus(&self) -> FocusHandle {
        self.palette_focus
    }

    pub fn disconnect_focus(&self) -> FocusHandle {
        self.disconnect_focus
    }

    pub fn open_confirmation(
        &self,
        request: crate::confirmation::ConfirmationRequest,
    ) -> (u64, FocusHandle) {
        let mut opened = None;
        self.update_state(|state| {
            let focus = state
                .popups
                .open(|_| crate::confirmation::ConfirmationOverlayState::new(request));
            let generation = state.popups.generation().expect("opened confirmation");
            opened = Some((generation, focus));
            true
        });
        opened.expect("confirmation opened")
    }

    pub fn confirmation_is_open(&self) -> bool {
        self.store
            .state()
            .read()
            .popups
            .is_open::<crate::confirmation::ConfirmationOverlayState>()
    }

    pub fn confirmation_kind(&self) -> Option<crate::confirmation::ConfirmationKind> {
        self.read_popup(crate::confirmation::ConfirmationOverlayState::kind)
    }

    pub fn confirmation_generation(&self) -> Option<u64> {
        self.store
            .state()
            .read()
            .popups
            .generation_of::<crate::confirmation::ConfirmationOverlayState>()
    }

    pub fn is_confirmation_current(&self, generation: u64) -> bool {
        self.store
            .state()
            .read()
            .popups
            .is_current_of::<crate::confirmation::ConfirmationOverlayState>(generation)
    }

    pub fn close_confirmation(&self, generation: u64) -> bool {
        self.update_state(|state| {
            state
                .popups
                .close_if::<crate::confirmation::ConfirmationOverlayState>(generation)
        })
    }

    pub fn close_active_confirmation(&self) -> bool {
        self.update_state(|state| {
            state
                .popups
                .close_active_if::<crate::confirmation::ConfirmationOverlayState>()
        })
    }

    pub fn confirmation_scroll_controller(&self) -> Option<harbor_widget::ScrollController> {
        self.read_popup(crate::confirmation::ConfirmationOverlayState::scroll_controller)
    }

    pub fn open_or_update_resume_overlay(
        &self,
        records: Vec<crate::resume_overlay::ResumeRecordView>,
        open_if_closed: bool,
    ) -> Option<(u64, FocusHandle)> {
        if records.is_empty() {
            self.update_state(|state| {
                state
                    .popups
                    .close_active_if::<crate::resume_overlay::ResumeOverlayState>()
            });
            return None;
        }
        let mut opened = None;
        self.update_state(|state| {
            let already_open = state
                .popups
                .is_open::<crate::resume_overlay::ResumeOverlayState>();
            if !open_if_closed && !already_open {
                return false;
            }
            let focus = state
                .popups
                .open(|_| crate::resume_overlay::ResumeOverlayState::new(records));
            let generation = state.popups.generation().expect("opened resume overlay");
            opened = Some((generation, focus));
            true
        });
        opened
    }

    pub fn resume_overlay_is_open(&self) -> bool {
        self.store
            .state()
            .read()
            .popups
            .is_open::<crate::resume_overlay::ResumeOverlayState>()
    }

    pub fn close_resume_overlay(&self, generation: u64) -> bool {
        self.update_state(|state| {
            state
                .popups
                .close_if::<crate::resume_overlay::ResumeOverlayState>(generation)
        })
    }

    pub fn close_active_resume_overlay(&self) -> bool {
        self.update_state(|state| {
            state
                .popups
                .close_active_if::<crate::resume_overlay::ResumeOverlayState>()
        })
    }

    fn read_popup<T: crate::popups::Popup, R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        self.store.state().read().popups.get::<T>().map(read)
    }

    pub fn tabs(&self) -> &TabUiController {
        &self.tabs
    }
    pub fn drain_actions(&self) -> Vec<AppCommandRequest> {
        self.store.drain_actions()
    }
    pub fn terminal_focus(&self) -> FocusHandle {
        if self.scratchpad.is_expanded() {
            return self.scratchpad.focus_handle();
        }
        self.workspace_terminal_focus()
    }

    pub fn workspace_terminal_focus(&self) -> FocusHandle {
        self.tabs
            .state
            .read()
            .snapshots
            .iter()
            .find(|tab| tab.active)
            .map_or(self.terminal_focus, |tab| self.pane_focus(tab.binding))
    }
    pub fn pane_focus(&self, binding: crate::tab_manager::PaneBinding) -> FocusHandle {
        *self
            .pane_focus
            .borrow_mut()
            .entry(binding.session)
            .or_default()
    }
    #[doc(hidden)]
    pub fn pane_focused(&self, binding: crate::tab_manager::PaneBinding) {
        if self.tabs.state.read().snapshots.iter().any(|tab| {
            tab.active && tab.binding.workspace == binding.workspace && tab.binding != binding
        }) {
            self.store
                .dispatcher()
                .dispatch(AppCommandRequest::shortcut(AppCommand::Pane(
                    crate::command::PaneCommand::Focus(binding),
                )));
        }
    }
    /// Publishes remote server-driven tab snapshots and pane layout.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_remote_panes(
        &self,
        snapshots: Vec<TabSnapshot>,
        groups: Vec<crate::tab_manager::TabGroupSnapshot>,
        rail_order: Vec<crate::tab_manager::RailItem>,
        active_bridge: Option<TerminalWidgetBridge>,
        layout: Option<crate::pane_layout::PaneLayout>,
        live_sessions: &[crate::tab_manager::SessionId],
        logical_width: f64,
    ) {
        self.pane_focus
            .borrow_mut()
            .retain(|session, _| live_sessions.contains(session));
        self.pane_allocations.publish(layout.as_ref());
        let visible_panes: Vec<crate::tab_manager::PaneId> =
            layout.as_ref().map_or_else(Vec::new, |tree| {
                tree.leaves()
                    .into_iter()
                    .map(|(binding, _)| binding.pane)
                    .collect()
            });
        self.pane_drag.prune_panes(&visible_panes);
        self.tabs.sync_with_layout_and_groups(
            snapshots,
            groups,
            rail_order,
            active_bridge,
            layout,
            logical_width,
        );
    }

    /// Shows or clears the actionable server-disconnect modal overlay.
    pub fn set_disconnected(&self, reason: Option<String>) {
        self.update_state_with(
            reason,
            |state, next| state.disconnect_reason != *next,
            |state, next| {
                state.disconnect_reason = next;
                true
            },
        );
    }

    pub fn is_disconnected(&self) -> bool {
        self.store.state().read().disconnect_reason.is_some()
    }
    pub fn publish_pane_input_metrics(
        &self,
        scale: f32,
        surface: (u32, u32),
        metrics: harbor_terminal::TextMetrics,
    ) {
        self.pane_allocations
            .set_input_metrics(scale, surface, metrics);
    }
    pub fn pane_allocations(&self) -> Vec<crate::pane_layout::PaneAllocation> {
        self.pane_allocations.latest()
    }
    pub fn publish_keybindings(&self, keybindings: crate::command::ResolvedKeybindings) {
        self.update_state_with(
            keybindings,
            |state, next| state.keybindings.as_deref() != Some(next),
            |state, next| {
                state.keybindings = Some(Arc::new(next));
                true
            },
        );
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

    pub fn advance_tab_drag(&self, now: std::time::Instant) -> (bool, Option<std::time::Instant>) {
        let state = self.tabs.state().read().clone();
        self.tabs.drag().advance_dwell(now, &state)
    }

    pub fn is_group_context_menu_open(&self) -> bool {
        self.store
            .state()
            .read()
            .popups
            .is_open::<GroupContextMenuState>()
    }

    pub fn should_hold_rail_overlay_open(&self) -> bool {
        self.tabs.drag().is_dragging() || self.is_group_context_menu_open()
    }

    /// Advances the `150ms` hover dwell timer for compact flyouts and hidden popovers.
    pub fn advance_rail_hover(
        &self,
        now: std::time::Instant,
    ) -> (bool, Option<std::time::Instant>) {
        let presentation = self.tabs.state().read().presentation;
        if presentation == crate::tab_view::RailPresentation::Expanded {
            return (self.tabs.hover().dismiss_and_clear_idle(), None);
        }
        let exclusive_popup_open = {
            let state = self.store.state().read();
            let active = state.popups.active_ref();
            active.is_some()
                && !matches!(
                    active,
                    Some(crate::popups::ActivePopupRef::GroupContextMenu(_))
                )
        };
        if exclusive_popup_open {
            return (self.tabs.hover().dismiss_immediately(), None);
        }
        let hold_open = self.should_hold_rail_overlay_open();
        self.tabs.hover().advance_with_idle(
            now,
            hold_open,
            presentation == crate::tab_view::RailPresentation::Hidden,
        )
    }

    pub fn resolved_appearance(&self) -> ResolvedAppearance {
        self.store.state().read().resolved_appearance()
    }

    pub fn report_configuration_result(&self, message: String) {
        self.publish_configuration_notice(ConfigurationNoticeSource::Operation, Some(message));
    }

    pub fn publish_configuration_notice(
        &self,
        source: ConfigurationNoticeSource,
        message: Option<String>,
    ) {
        self.update_notices(|notices| notices.publish(source, message));
    }

    pub fn publish_terminal_notification(&self, title: Option<String>, message: String) {
        self.update_notices(|notices| notices.publish_terminal(title, message));
    }

    /// Called by the application idle turn, independently of terminal activity.
    /// The deadline participates in the host wait policy, not a polling thread.
    pub fn advance_notifications(
        &self,
        now: std::time::Instant,
    ) -> (bool, Option<std::time::Instant>) {
        let deadline = self.store.state().read().notices.deadline();
        if !deadline.is_some_and(|deadline| now >= deadline) {
            return (false, deadline);
        }
        let expired = self.update_notices(|notices| notices.expire(now));
        (expired, self.store.state().read().notices.deadline())
    }

    pub fn dismiss_notification(&self, revision: u64) {
        self.update_notices(|notices| notices.dismiss(revision));
    }

    /// Avoid cloning `WorkspaceUiState` when a read-only predicate reports a no-op.
    fn update_state_with<T>(
        &self,
        value: T,
        should_update: impl FnOnce(&WorkspaceUiState, &T) -> bool,
        update: impl FnOnce(&mut WorkspaceUiState, T) -> bool,
    ) -> bool {
        let current = self.store.state().read();
        if !should_update(&current, &value) {
            return false;
        }
        let mut state = current.clone();
        let prev_popup_generation = state.popups.generation();
        drop(current);
        if !update(&mut state, value) {
            return false;
        }
        let dismiss_hover = state.popups.generation() != prev_popup_generation
            && state.popups.active_ref().is_some_and(|popup| {
                !matches!(popup, crate::popups::ActivePopupRef::GroupContextMenu(_))
            });
        self.store.set_state(state);
        if dismiss_hover {
            self.tabs.hover().dismiss_immediately();
        }
        true
    }

    fn update_state_if(
        &self,
        should_update: impl FnOnce(&WorkspaceUiState) -> bool,
        update: impl FnOnce(&mut WorkspaceUiState) -> bool,
    ) -> bool {
        self.update_state_with(
            (),
            |state, ()| should_update(state),
            |state, ()| update(state),
        )
    }

    /// Keep unrelated workspace state and subscribers untouched for no-op updates.
    fn update_state(&self, update: impl FnOnce(&mut WorkspaceUiState) -> bool) -> bool {
        self.update_state_if(|_| true, update)
    }

    fn update_notices(&self, update: impl FnOnce(&mut ConfigurationNotices) -> bool) -> bool {
        self.update_state(|state| update(&mut state.notices))
    }
}

/// Stable application-owned inputs used to construct the main-window root.
#[derive(Clone)]
pub struct MainWindowRootInputs {
    pub controller: WorkspaceUiController,
    pub backdrop_available: bool,
    pub keybindings: ResolvedKeybindings,
    pub backdrop_fallback: [f32; 3],
}

impl MainWindowRootInputs {
    pub fn new(
        controller: WorkspaceUiController,
        backdrop_available: bool,
        backdrop_fallback: [f32; 3],
        keybindings: ResolvedKeybindings,
    ) -> Self {
        Self {
            controller,
            backdrop_available,
            backdrop_fallback,
            keybindings,
        }
    }
}

#[cfg(test)]
mod tests {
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
            }
        );
    }

    #[test]
    fn advance_rail_hover_reports_idle_clear_when_expanding_from_hidden_ghost() {
        let controller = WorkspaceUiController::new(vec![], None, 1200.0);
        controller.tabs().update_presentation(1200.0);
        assert!(controller.tabs().toggle_hidden());
        let t0 = std::time::Instant::now();
        controller.advance_rail_hover(t0);
        let (changed, _) =
            controller.advance_rail_hover(t0 + crate::rail_hover::HIDDEN_BUTTON_IDLE_DELAY);
        assert!(changed);
        assert!(controller.tabs().hover().is_idle());
        assert!(!controller.tabs().hover().is_visible());

        // Switching directly to Expanded already clears idle state in apply_presentation.
        assert!(controller.tabs().toggle_hidden());
        assert_eq!(
            controller.tabs().state().read().presentation,
            crate::tab_view::RailPresentation::Expanded
        );
        assert!(!controller.tabs().hover().is_idle());
        assert_eq!(controller.advance_rail_hover(t0), (false, None));

        // If idle becomes set while Expanded, advance_rail_hover reports clearing it.
        controller.tabs().hover().advance_with_idle(t0, false, true);
        controller.tabs().hover().advance_with_idle(
            t0 + crate::rail_hover::HIDDEN_BUTTON_IDLE_DELAY,
            false,
            true,
        );
        assert!(controller.tabs().hover().is_idle());
        assert_eq!(controller.advance_rail_hover(t0), (true, None));
        assert!(!controller.tabs().hover().is_idle());
    }
}
