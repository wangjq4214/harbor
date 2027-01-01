//! Application workspace state and Host-published global UI controller.

use crate::{
    command::{AppCommand, AppCommandRequest, ResolvedKeybindings},
    overlay::notifications::{ConfigurationNoticeSource, ConfigurationNotices},
    tab_model::TabSnapshot,
    tab_rail::view::{TabFocusPolicy, TabUiController},
    terminal_view::TerminalWidgetBridge,
};
use harbor_widget::ext::ExternalDrawId;
use harbor_widget::prelude::{BuildCx, FocusHandle, LayoutObserver};
use harbor_widget::state::{Dispatcher, Store, TextEditingController};
mod appearance;
mod fuzzy;
mod palette;
pub(crate) mod quick_save;
mod search_bar;
mod tab_groups;
mod tab_popups;
pub use appearance::{
    AppearanceSessionOverride, ResolvedAppearance, ResolvedAppearancePreset,
    SystemAppearanceSignals,
};
pub use fuzzy::{FuzzyMatch, fuzzy_match};
use harbor_widget::state::Signal;
pub use palette::{
    PaletteEditorLifetime, PaletteEntry, PaletteLevel, PaletteState, ProfileLaunchIntent,
    availability as palette_availability, candidates as palette_candidates,
};
pub use quick_save::{
    ProjectReview, QuickSaveDraft, QuickSaveLifetime, QuickSaveState, QuickSaveSubmission,
};
pub use search_bar::{
    SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchScope, SearchSessionState, SearchUiState,
};
use std::sync::Arc;
pub use tab_groups::{
    GroupContextMenuState, GroupEditorMode, GroupEditorState, GroupEditorSubmission,
};
pub use tab_popups::{TabContextMenuState, TabRenameState};

/// Remote server-driven tab state and pane layout snapshot published to the workspace UI.
pub struct RemotePanesSync<'a> {
    pub snapshots: Vec<TabSnapshot>,
    pub groups: Vec<crate::tab_model::TabGroupSnapshot>,
    pub rail_order: Vec<crate::tab_model::RailItem>,
    pub active_bridge: Option<TerminalWidgetBridge>,
    pub layout: Option<crate::pane::layout::PaneLayout>,
    pub live_sessions: &'a [crate::tab_model::SessionId],
    pub logical_width: f64,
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
    pub software_renderer: bool,
    pub backdrop_available: bool,
    pub backdrop_fallback: [f32; 3],
    pub popups: crate::overlay::popups::PopupSlot,
    pub disconnect_reason: Option<String>,
    pub update_available: bool,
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
            software_renderer: false,
            backdrop_available: false,
            backdrop_fallback: harbor_config::WindowBackdropStyle::default().fallback,
            popups: crate::overlay::popups::PopupSlot::default(),
            disconnect_reason: None,
            update_available: false,
        }
    }
}

type SplitRatioQueue = std::rc::Rc<std::cell::RefCell<Vec<(Vec<bool>, f32)>>>;

/// Cohesive drag-state facade for queued split-divider ratio adjustments.
#[derive(Clone, Default)]
pub struct SplitDragController {
    pending_ratios: SplitRatioQueue,
    drag_depth: std::rc::Rc<std::cell::Cell<usize>>,
    flush_pending: std::rc::Rc<std::cell::Cell<bool>>,
}

impl SplitDragController {
    pub fn record_ratio(&self, path: Vec<bool>, ratio: f32) {
        if ratio.is_finite() {
            self.pending_ratios.borrow_mut().push((
                path,
                ratio.clamp(
                    harbor_config::SPLIT_RATIO_MIN,
                    harbor_config::SPLIT_RATIO_MAX,
                ),
            ));
        }
    }

    pub fn drain_ratios(&self) -> Vec<(Vec<bool>, f32)> {
        std::mem::take(&mut *self.pending_ratios.borrow_mut())
    }

    pub fn begin(&self) {
        self.drag_depth.set(self.drag_depth.get().saturating_add(1));
    }

    pub fn end(&self) {
        let depth = self.drag_depth.get();
        if depth > 0 {
            let next = depth - 1;
            self.drag_depth.set(next);
            if next == 0 {
                self.flush_pending.set(true);
            }
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag_depth.get() > 0
    }

    pub fn take_flush(&self) -> bool {
        self.flush_pending.replace(false)
    }
}

/// App-wide publication and the sole one-shot action inbox, independent of tab sync.
#[derive(Clone)]
pub struct WorkspaceUiController {
    #[doc(hidden)]
    pub store: Store<WorkspaceUiState, AppCommandRequest>,
    notices: Signal<ConfigurationNotices>,
    #[doc(hidden)]
    pub tabs: TabUiController,
    terminal_focus: FocusHandle,
    pane_focus: std::rc::Rc<
        std::cell::RefCell<std::collections::HashMap<crate::tab_model::SessionId, FocusHandle>>,
    >,
    search_focus: FocusHandle,
    palette_focus: FocusHandle,
    disconnect_focus: FocusHandle,
    #[doc(hidden)]
    pub pane_allocations: crate::pane::layout::PaneAllocations,
    pane_drag: crate::pane::drag::PaneDragController,
    split_drag: SplitDragController,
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
            notices: Signal::new(ConfigurationNotices::default()),
            tabs: TabUiController::new(snapshots, active_bridge, logical_width),
            terminal_focus: FocusHandle::new(),
            pane_focus: Default::default(),
            search_focus: FocusHandle::new(),
            palette_focus: FocusHandle::new(),
            disconnect_focus: FocusHandle::new(),
            pane_allocations: Default::default(),
            pane_drag: crate::pane::drag::PaneDragController::new(),
            split_drag: SplitDragController::default(),
            scratchpad: crate::scratchpad::ScratchpadController::new(),
        }
    }

    pub fn notices_signal(&self) -> &Signal<ConfigurationNotices> {
        &self.notices
    }

    pub fn notices(&self) -> ConfigurationNotices {
        self.notices.read().clone()
    }

    pub fn watch_notices(&self, cx: &mut BuildCx) -> ConfigurationNotices {
        cx.track(&self.notices);
        self.notices.read().clone()
    }

    pub fn split_drag(&self) -> &SplitDragController {
        &self.split_drag
    }

    /// Resolves the active command target `(bridge, search_open)` across the
    /// expanded scratchpad overlay and the main workspace.
    pub fn active_command_target(
        &self,
        active_bridge: Option<&TerminalWidgetBridge>,
        main_search_open: bool,
    ) -> (Option<TerminalWidgetBridge>, bool) {
        if self.scratchpad.is_expanded() {
            (
                self.scratchpad.bridge().or_else(|| active_bridge.cloned()),
                self.scratchpad.is_search_open(),
            )
        } else {
            (active_bridge.cloned(), main_search_open)
        }
    }

    pub fn scratchpad(&self) -> &crate::scratchpad::ScratchpadController {
        &self.scratchpad
    }

    pub fn pane_drag(&self) -> &crate::pane::drag::PaneDragController {
        &self.pane_drag
    }

    /// Observes a pane leaf rect once, updating both `pane_allocations` and `pane_drag`.
    pub fn pane_layout_observer(
        &self,
        binding: crate::tab_model::PaneBinding,
        draw_id: ExternalDrawId,
    ) -> LayoutObserver {
        let pane_drag = self.pane_drag.clone();
        let pane_id = binding.pane;
        self.pane_allocations
            .observer_with(binding, draw_id, move |rect| {
                pane_drag.set_pane_rect(pane_id, rect);
            })
    }

    pub fn record_split_ratio(&self, path: Vec<bool>, ratio: f32) {
        self.split_drag.record_ratio(path, ratio);
    }

    pub fn drain_split_ratios(&self) -> Vec<(Vec<bool>, f32)> {
        self.split_drag.drain_ratios()
    }

    pub fn begin_split_drag(&self) {
        self.split_drag.begin();
    }

    pub fn end_split_drag(&self) {
        self.split_drag.end();
    }

    pub fn is_split_dragging(&self) -> bool {
        self.split_drag.is_dragging()
    }

    pub fn take_split_drag_flush(&self) -> bool {
        self.split_drag.take_flush()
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

    /// Returns whether the currently active popup (if any) permits `request`.
    pub fn active_popup_admits(&self, request: AppCommandRequest) -> bool {
        self.store
            .state()
            .read()
            .popups
            .active()
            .is_none_or(|popup| popup.admits_command(request))
    }

    pub fn dispatcher(&self) -> Dispatcher<AppCommandRequest> {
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

    pub(crate) fn open_popup<T: crate::overlay::popups::Popup>(
        &self,
        make: impl FnOnce(u64) -> T,
    ) -> (u64, FocusHandle) {
        let mut opened = None;
        self.update_state(|state| {
            let focus = state.popups.open(make);
            let generation = state.popups.generation().expect("opened popup");
            opened = Some((generation, focus));
            true
        });
        opened.expect("popup opened")
    }

    pub(crate) fn is_popup_open<T: crate::overlay::popups::Popup>(&self) -> bool {
        self.store.state().read().popups.is_open::<T>()
    }

    pub(crate) fn close_popup<T: crate::overlay::popups::Popup>(&self, generation: u64) -> bool {
        self.update_state_if(
            |state| state.popups.is_current_of::<T>(generation),
            |state| state.popups.close_if::<T>(generation),
        )
    }

    pub(crate) fn close_active_popup<T: crate::overlay::popups::Popup>(&self) -> bool {
        self.update_state_if(
            |state| state.popups.is_open::<T>(),
            |state| state.popups.close_active_if::<T>(),
        )
    }

    pub(crate) fn read_popup<T: crate::overlay::popups::Popup, R>(
        &self,
        read: impl FnOnce(&T) -> R,
    ) -> Option<R> {
        self.store.state().read().popups.get::<T>().map(read)
    }

    pub(crate) fn active_tab_session(&self) -> Option<crate::tab_model::SessionId> {
        self.tabs
            .state()
            .read()
            .snapshots
            .iter()
            .find(|tab| tab.active)
            .map(|tab| tab.binding.session)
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
    pub fn pane_focus(&self, binding: crate::tab_model::PaneBinding) -> FocusHandle {
        *self
            .pane_focus
            .borrow_mut()
            .entry(binding.session)
            .or_default()
    }
    #[doc(hidden)]
    pub fn pane_focused(&self, binding: crate::tab_model::PaneBinding) {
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
    pub fn sync_remote_panes(&self, sync: RemotePanesSync<'_>) {
        let RemotePanesSync {
            snapshots,
            groups,
            rail_order,
            active_bridge,
            layout,
            live_sessions,
            logical_width,
        } = sync;
        self.pane_focus
            .borrow_mut()
            .retain(|session, _| live_sessions.contains(session));
        self.pane_allocations.publish(layout.as_ref());
        let visible_panes: Vec<crate::tab_model::PaneId> =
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
        metrics: harbor_terminal::render::TextMetrics,
    ) {
        self.pane_allocations
            .set_input_metrics(scale, surface, metrics);
    }
    pub fn pane_allocations(&self) -> Vec<crate::pane::layout::PaneAllocation> {
        self.pane_allocations.latest()
    }
    pub fn workspace_logical_size(&self) -> Option<(f32, f32)> {
        self.pane_allocations.workspace_logical_size()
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

    pub fn advance_tab_drag(&self, now: std::time::Instant) -> (bool, Option<std::time::Instant>) {
        self.tabs.drag().advance_dwell(now)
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

    pub fn set_rail_trigger_hovered(&self, hovered: bool) {
        let hold = self.should_hold_rail_overlay_open();
        self.tabs
            .hover()
            .set_trigger_hovered(hovered, std::time::Instant::now(), hold);
    }

    pub fn set_rail_overlay_hovered(&self, hovered: bool) {
        let hold = self.should_hold_rail_overlay_open();
        self.tabs
            .hover()
            .set_overlay_hovered(hovered, std::time::Instant::now(), hold);
    }

    /// Advances the `150ms` hover dwell timer for compact flyouts and hidden popovers.
    pub fn advance_rail_hover(
        &self,
        now: std::time::Instant,
    ) -> (bool, Option<std::time::Instant>) {
        let presentation = self.tabs.state().read().presentation;
        if presentation == crate::tab_rail::view::RailPresentation::Expanded {
            return (self.tabs.hover().dismiss_and_clear_idle(), None);
        }
        let exclusive_popup_open = self
            .store
            .state()
            .read()
            .popups
            .active()
            .is_some_and(crate::overlay::popups::Popup::dismisses_rail_hover);
        if exclusive_popup_open {
            return (self.tabs.hover().dismiss_immediately(), None);
        }
        let hold_open = self.should_hold_rail_overlay_open();
        self.tabs.hover().advance_with_idle(
            now,
            hold_open,
            presentation == crate::tab_rail::view::RailPresentation::Hidden,
        )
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

    pub fn set_update_available(&self, available: bool) {
        self.update_state(|state| {
            let changed = state.update_available != available;
            state.update_available = available;
            changed
        });
    }

    pub fn update_available(&self) -> bool {
        self.store.state().read().update_available
    }

    /// Called by the application idle turn, independently of terminal activity.
    /// The deadline participates in the host wait policy, not a polling thread.
    pub fn advance_notifications(
        &self,
        now: std::time::Instant,
    ) -> (bool, Option<std::time::Instant>) {
        let deadline = self.notices.read().deadline();
        if !deadline.is_some_and(|deadline| now >= deadline) {
            return (false, deadline);
        }
        let expired = self.update_notices(|notices| notices.expire(now));
        (expired, self.notices.read().deadline())
    }

    pub fn dismiss_notification(&self, revision: u64) {
        self.update_notices(|notices| notices.dismiss(revision));
    }

    /// Avoid cloning `WorkspaceUiState` when a read-only predicate reports a no-op.
    pub(crate) fn update_state_with<T>(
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
            && state
                .popups
                .active()
                .is_some_and(crate::overlay::popups::Popup::dismisses_rail_hover);
        self.store.set_state(state);
        if dismiss_hover {
            self.tabs.hover().dismiss_immediately();
        }
        true
    }

    pub(crate) fn update_state_if(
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
    pub(crate) fn update_state(&self, update: impl FnOnce(&mut WorkspaceUiState) -> bool) -> bool {
        self.update_state_if(|_| true, update)
    }

    fn update_notices(&self, update: impl FnOnce(&mut ConfigurationNotices) -> bool) -> bool {
        let mut notices = self.notices.read().clone();
        if !update(&mut notices) {
            return false;
        }
        self.notices.set(notices);
        true
    }
}

/// Stable application-owned inputs used to construct the main-window root.
#[derive(Clone)]
pub struct MainWindowRootInputs {
    pub controller: WorkspaceUiController,
    pub keybindings: ResolvedKeybindings,
}

impl MainWindowRootInputs {
    pub fn new(controller: WorkspaceUiController, keybindings: ResolvedKeybindings) -> Self {
        Self {
            controller,
            keybindings,
        }
    }
}

#[cfg(test)]
mod tests;
