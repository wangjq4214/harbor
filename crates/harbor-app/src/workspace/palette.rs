//! Application-owned command discovery and the reusable editor's palette consumer.
use super::fuzzy::fuzzy_match;
use super::*;
use crate::command::{
    CommandCompletion, CommandContext, CommandDescriptor, CommandSource, command_availability,
    command_registry_slice, palette_command_supported,
};
use crate::tab_model::{SessionId, TabSnapshot};
use harbor_config::{ProfileId, SessionProfile};
use harbor_widget::prelude::{ScrollController, VerticalDirection};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

/// Application-owned named-launch intent. UI retains identity, never a recipe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileLaunchIntent {
    pub profile: ProfileId,
    /// If supplied, must still be the active live source when the Host executes.
    pub source: Option<SessionId>,
    /// An explicit native absolute directory; invalid values fail, never fall back.
    pub directory: Option<PathBuf>,
}

/// Score advantage favoring primary label/name matches over ID-only matches.
const LABEL_MATCH_BIAS: i32 = 8;

#[derive(Clone)]
pub struct PaletteState {
    pub generation: u64,
    pub target: Option<SessionId>,
    pub input: TextEditingController,
    pub selected: usize,
    pub level: PaletteLevel,
    /// A captured invocation is pending until its owning popup is retired.
    pub invocation: Option<PaletteEntry>,
    pub focus: FocusHandle,
    pub scroll: ScrollController,
    pub row_height: std::rc::Rc<std::cell::Cell<f32>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaletteLevel {
    Commands,
    Profiles,
}

#[derive(Clone)]
pub struct PaletteEntry {
    pub id: String,
    pub label: String,
    pub command: AppCommand,
    pub profile: Option<(ProfileId, SessionProfile)>,
    pub label_highlights: Vec<Range<usize>>,
    pub id_highlights: Vec<Range<usize>>,
}

struct RankedMatch {
    exact_match: bool,
    effective_score: i32,
    label_matched: bool,
    matched_len: usize,
    original_index: usize,
    label_highlights: Vec<Range<usize>>,
    id_highlights: Vec<Range<usize>>,
}

fn eq_case_insensitive(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn score_pair(query: &str, label: &str, id: &str, original_index: usize) -> Option<RankedMatch> {
    if query.is_empty() {
        return Some(RankedMatch {
            exact_match: false,
            effective_score: 0,
            label_matched: false,
            matched_len: label.len(),
            original_index,
            label_highlights: Vec::new(),
            id_highlights: Vec::new(),
        });
    }
    let label_match = fuzzy_match(query, label);
    let id_match = fuzzy_match(query, id);
    if label_match.is_none() && id_match.is_none() {
        return None;
    }
    let exact_match = (label_match.is_some() && eq_case_insensitive(query, label))
        || (id_match.is_some() && eq_case_insensitive(query, id));
    let label_score = label_match
        .as_ref()
        .map(|m| m.score.saturating_add(LABEL_MATCH_BIAS));
    let id_score = id_match.as_ref().map(|m| m.score);
    let (effective_score, matched_len) = match (label_score, id_score) {
        (Some(ls), Some(is)) => (ls.max(is), if ls >= is { label.len() } else { id.len() }),
        (Some(ls), None) => (ls, label.len()),
        (None, Some(is)) => (is, id.len()),
        (None, None) => unreachable!(),
    };
    Some(RankedMatch {
        exact_match,
        effective_score,
        label_matched: label_match.is_some(),
        matched_len,
        original_index,
        label_highlights: label_match.map(|m| m.matched_ranges).unwrap_or_default(),
        id_highlights: id_match.map(|m| m.matched_ranges).unwrap_or_default(),
    })
}

fn cmp_ranked(a: &RankedMatch, b: &RankedMatch) -> std::cmp::Ordering {
    b.exact_match
        .cmp(&a.exact_match)
        .then_with(|| b.effective_score.cmp(&a.effective_score))
        .then_with(|| b.label_matched.cmp(&a.label_matched))
        .then_with(|| a.matched_len.cmp(&b.matched_len))
        .then_with(|| a.original_index.cmp(&b.original_index))
}

fn ranked_commands(query: &str) -> Vec<(&'static CommandDescriptor, RankedMatch)> {
    let mut matches: Vec<_> = command_registry_slice()
        .iter()
        .filter(|entry| entry.palette_visible)
        .enumerate()
        .filter_map(|(index, entry)| {
            score_pair(query, entry.label, entry.id, index).map(|ranked| (entry, ranked))
        })
        .collect();
    if !query.is_empty() {
        matches.sort_by(|a, b| cmp_ranked(&a.1, &b.1));
    }
    matches
}

fn entries(
    palette: &PaletteState,
    profiles: &BTreeMap<ProfileId, SessionProfile>,
) -> Vec<PaletteEntry> {
    let query = palette.input.text();
    match palette.level {
        PaletteLevel::Commands => ranked_commands(&query)
            .into_iter()
            .map(|(entry, ranked)| PaletteEntry {
                id: entry.id.into(),
                label: entry.label.into(),
                command: entry.command,
                profile: None,
                label_highlights: ranked.label_highlights,
                id_highlights: Vec::new(),
            })
            .collect(),
        PaletteLevel::Profiles => {
            let mut matches: Vec<_> = profiles
                .iter()
                .enumerate()
                .filter_map(|(index, (id, profile))| {
                    score_pair(&query, &profile.name, id.as_str(), index)
                        .map(|ranked| (id, profile, ranked))
                })
                .collect();
            if !query.is_empty() {
                matches.sort_by(|a, b| cmp_ranked(&a.2, &b.2));
            }
            matches
                .into_iter()
                .map(|(id, profile, ranked)| PaletteEntry {
                    id: id.as_str().into(),
                    label: profile.name.clone(),
                    command: AppCommand::LaunchProfile,
                    profile: Some((id.clone(), profile.clone())),
                    label_highlights: ranked.label_highlights,
                    id_highlights: ranked.id_highlights,
                })
                .collect()
        }
    }
}

// Retained by the editor's Fiber, not application state. Root replacement must
// expire a submitted selection while preserving ordinary query-state ownership.
pub struct PaletteEditorLifetime {
    pub controller: WorkspaceUiController,
    pub generation: u64,
}

impl Drop for PaletteEditorLifetime {
    fn drop(&mut self) {
        let pending = self
            .controller
            .store
            .state()
            .read()
            .popups
            .get::<PaletteState>()
            .is_some_and(|palette| {
                palette.generation == self.generation && palette.invocation.is_some()
            });
        if pending {
            self.controller.close_palette(self.generation);
        }
    }
}

pub fn candidates(query: &str) -> Vec<&'static CommandDescriptor> {
    ranked_commands(query)
        .into_iter()
        .map(|(entry, _)| entry)
        .collect()
}

pub fn availability(
    command: AppCommand,
    target: Option<SessionId>,
    snapshots: &[TabSnapshot],
    context: CommandContext,
) -> Result<(), &'static str> {
    if snapshots
        .iter()
        .find(|tab| tab.active)
        .map(|tab| tab.binding.session)
        != target
    {
        return Err("Active terminal changed; reopen the palette");
    }
    if command == AppCommand::LaunchProfile {
        return Ok(());
    }
    command_availability(command, snapshots, context)
}

fn command_context(
    state: &WorkspaceUiState,
    active_bridge: Option<&TerminalWidgetBridge>,
    target: Option<SessionId>,
    has_scratchpad: bool,
) -> CommandContext {
    CommandContext {
        alternate_screen: active_bridge.is_some_and(TerminalWidgetBridge::is_alt_screen),
        search_open: state
            .popups
            .get::<SearchUiState>()
            .is_some_and(|search| Some(search.source) == target),
        has_scratchpad,
        update_available: state.update_available,
    }
}

impl WorkspaceUiController {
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

    fn command_context_for(
        &self,
        state: &WorkspaceUiState,
        active_bridge: Option<&TerminalWidgetBridge>,
        target: Option<SessionId>,
    ) -> CommandContext {
        let main_search_open = state
            .popups
            .get::<SearchUiState>()
            .is_some_and(|search| Some(search.source) == target);
        let (effective_bridge, search_open) =
            self.active_command_target(active_bridge, main_search_open);
        let mut ctx = command_context(
            state,
            effective_bridge.as_ref(),
            target,
            self.scratchpad.has_live_session(),
        );
        ctx.search_open = search_open;
        ctx
    }

    fn palette_context(&self) -> CommandContext {
        let tabs = self.tabs.state.read();
        let state = self.store.state().read();
        let target = tabs
            .snapshots
            .iter()
            .find(|tab| tab.active)
            .map(|tab| tab.binding.session);
        self.command_context_for(&state, tabs.active_bridge.as_ref(), target)
    }

    /// A focus loss invalidates queued selections as well as the editor's transient input.
    pub fn cancel_palette(&self) -> bool {
        let generation = self
            .store
            .state()
            .read()
            .popups
            .get::<PaletteState>()
            .map(|palette| palette.generation);
        generation.is_some_and(|generation| self.close_palette(generation))
    }
    pub fn palette_is_open(&self) -> bool {
        self.is_popup_open::<PaletteState>()
    }

    pub fn open_palette(&self) -> FocusHandle {
        if !self.palette_is_open() {
            return self.open_palette_level(PaletteLevel::Commands);
        }
        self.palette_focus
    }

    pub fn open_profile_chooser(&self) -> FocusHandle {
        self.open_palette_level(PaletteLevel::Profiles)
    }

    fn open_palette_level(&self, level: PaletteLevel) -> FocusHandle {
        let target = self.active_tab_session();
        self.open_popup(|generation| PaletteState {
            generation,
            target,
            input: TextEditingController::new(""),
            selected: 0,
            level,
            invocation: None,
            focus: self.palette_focus,
            scroll: ScrollController::new(),
            row_height: Default::default(),
        })
        .1
    }

    /// Navigation retires the child editor; this is not restoration of a suspended popup.
    pub fn back_to_commands(&self, generation: u64) -> Option<FocusHandle> {
        let state = self.store.state().read();
        let palette = state.popups.get::<PaletteState>()?;
        if palette.generation != generation
            || palette.level != PaletteLevel::Profiles
            || palette.invocation.is_some()
        {
            return None;
        }
        drop(state);
        Some(self.open_palette_level(PaletteLevel::Commands))
    }

    /// Called only after complete configuration acceptance (including live resource effects).
    pub fn publish_profiles(&self, profiles: BTreeMap<ProfileId, SessionProfile>) {
        self.update_state(|state| {
            if *state.profiles == profiles {
                return false;
            }
            let selected = state.popups.get::<PaletteState>().and_then(|palette| {
                entries(palette, &state.profiles)
                    .get(palette.selected)
                    .cloned()
            });
            state.profiles = Arc::new(profiles);
            state.profiles_revision = state
                .profiles_revision
                .checked_add(1)
                .expect("profile catalog revision exhausted");
            let current = Arc::clone(&state.profiles);
            state.popups.update::<PaletteState>(|palette| {
                if palette.level == PaletteLevel::Profiles && palette.invocation.is_none() {
                    // Preserve identity, never reinterpret an old index as a different profile.
                    palette.selected = selected
                        .as_ref()
                        .and_then(|old| {
                            entries(palette, &current)
                                .iter()
                                .position(|new| new.id == old.id)
                        })
                        .unwrap_or(usize::MAX);
                }
            });
            true
        });
    }

    /// Capture before one-shot admission closes the owning popup; never accepts direct requests.
    pub fn palette_profile_intent(
        &self,
        request: AppCommandRequest,
    ) -> Option<ProfileLaunchIntent> {
        let CommandSource::Palette { generation, target } = request.source else {
            return None;
        };
        if request.command != AppCommand::LaunchProfile {
            return None;
        }
        let state = self.store.state().read();
        let palette = state.popups.get::<PaletteState>()?;
        if palette.generation != generation || palette.target != target {
            return None;
        }
        let (id, _) = palette.invocation.as_ref()?.profile.as_ref()?;
        Some(ProfileLaunchIntent {
            profile: id.clone(),
            source: target,
            directory: None,
        })
    }
    pub fn close_palette(&self, generation: u64) -> bool {
        self.close_popup::<PaletteState>(generation)
    }

    /// Host-agnostic palette validation for remote sessions.
    pub fn validate_palette_request_with(
        &self,
        request: AppCommandRequest,
        snapshots: &[TabSnapshot],
        active_bridge: Option<&TerminalWidgetBridge>,
        is_session_live: impl Fn(SessionId) -> bool,
    ) -> Result<(), &'static str> {
        let CommandSource::Palette { generation, target } = request.source else {
            return Ok(());
        };
        let state = self.store.state().read();
        let palette = state
            .popups
            .get::<PaletteState>()
            .ok_or("Palette is closed")?;
        if palette.generation != generation || palette.target != target {
            return Err("Palette request expired");
        }
        let invocation = palette
            .invocation
            .as_ref()
            .ok_or("Palette request expired")?;
        if request.command == AppCommand::LaunchProfile {
            let (id, expected) = invocation
                .profile
                .as_ref()
                .ok_or("Profile selection expired")?;
            if palette.level != PaletteLevel::Profiles || state.profiles.get(id) != Some(expected) {
                return Err("Profile changed or was removed; select it again");
            }
            if target.is_some_and(|id| !is_session_live(id)) {
                return Err("Profile source is no longer active and live");
            }
        } else if !palette_command_supported(request.command) {
            return Err("Command not yet integrated");
        }
        if invocation.command != request.command {
            return Err("Palette command changed");
        }
        availability(
            request.command,
            target,
            snapshots,
            self.command_context_for(&state, active_bridge, target),
        )
    }

    /// Host-agnostic one-shot palette admission reading the current tab state internally.
    pub fn take_palette_request(
        &self,
        request: AppCommandRequest,
        is_session_live: impl Fn(SessionId) -> bool,
        input_blocked: bool,
    ) -> Result<(), &'static str> {
        let tabs_state = self.tabs.state().read().clone();
        self.take_palette_request_with(
            request,
            &tabs_state.snapshots,
            tabs_state.active_bridge.as_ref(),
            is_session_live,
            input_blocked,
        )
    }

    /// Host-agnostic one-shot palette admission for remote sessions.
    pub fn take_palette_request_with(
        &self,
        request: AppCommandRequest,
        snapshots: &[TabSnapshot],
        active_bridge: Option<&TerminalWidgetBridge>,
        is_session_live: impl Fn(SessionId) -> bool,
        input_blocked: bool,
    ) -> Result<(), &'static str> {
        let result = if input_blocked {
            Err("Paste confirmation is active")
        } else {
            self.validate_palette_request_with(request, snapshots, active_bridge, is_session_live)
        };
        if let CommandSource::Palette { generation, .. } = request.source {
            self.close_palette(generation);
        }
        result
    }

    pub fn report_palette_result(&self, command: AppCommand, result: Result<(), &str>) {
        self.report_palette_completion(command, result.map(|()| CommandCompletion::Applied));
    }

    pub fn report_palette_completion(
        &self,
        command: AppCommand,
        result: Result<CommandCompletion, &str>,
    ) {
        // Success and no-change are silent: the palette closing and the action's own effect
        // (including a separate paste-confirmation window) are their feedback. Success still
        // retires a stale command failure, but never erases reload/resource failures.
        let Err(reason) = result else {
            self.publish_configuration_notice(ConfigurationNoticeSource::Command, None);
            return;
        };
        let label = command_registry_slice()
            .iter()
            .find(|entry| entry.command == command)
            .map(|entry| entry.label)
            .unwrap_or(if command == AppCommand::LaunchProfile {
                "New session from profile"
            } else {
                "Command"
            });
        self.publish_configuration_notice(
            ConfigurationNoticeSource::Command,
            Some(format!("{label}: {reason}")),
        );
    }

    pub fn palette_changed(&self, generation: u64) {
        self.update_state(|state| {
            if !state.popups.get::<PaletteState>().is_some_and(|palette| {
                palette.generation == generation && palette.invocation.is_none()
            }) {
                return false;
            }
            state.popups.update::<PaletteState>(|palette| {
                palette.selected = 0;
                palette.scroll.jump_to(0.0);
            });
            true
        });
    }

    pub fn palette_navigate(&self, generation: u64, direction: VerticalDirection) {
        self.update_state(|state| {
            if !state.popups.get::<PaletteState>().is_some_and(|palette| {
                palette.generation == generation && palette.invocation.is_none()
            }) {
                return false;
            }
            let count = state
                .popups
                .get::<PaletteState>()
                .map_or(0, |palette| entries(palette, &state.profiles).len());
            state.popups.update::<PaletteState>(|palette| {
                palette.selected = if count == 0 {
                    0
                } else if palette.selected == usize::MAX {
                    if direction == VerticalDirection::Down {
                        0
                    } else {
                        count - 1
                    }
                } else if direction == VerticalDirection::Down {
                    (palette.selected.min(count - 1) + 1) % count
                } else {
                    (palette.selected.min(count - 1) + count - 1) % count
                };
                let height = palette.row_height.get();
                let start = palette.selected as f32 * (height + 4.0);
                palette.scroll.reveal_range(start, start + height);
            });
            true
        });
    }

    pub fn palette_submit(&self, generation: u64) {
        let state = self.store.state().read();
        let Some(palette) = state.popups.get::<PaletteState>() else {
            return;
        };
        if palette.input.value().composition.is_some() {
            return;
        }
        let Some(entry) = entries(palette, &state.profiles)
            .into_iter()
            .nth(palette.selected)
        else {
            return;
        };
        drop(state);
        self.palette_submit_entry(generation, entry);
    }

    pub fn palette_submit_entry(&self, generation: u64, entry: PaletteEntry) {
        let state = self.store.state().read();
        let Some(palette) = state.popups.get::<PaletteState>() else {
            return;
        };
        if palette.generation != generation || palette.invocation.is_some() {
            return;
        }
        // Mouse rows retain identity and recipe, never a potentially stale result index.
        if !entries(palette, &state.profiles).iter().any(|current| {
            current.id == entry.id
                && current.profile == entry.profile
                && current.command == entry.command
        }) {
            drop(state);
            self.report_palette_result(
                entry.command,
                Err("Rejected: profile changed or was removed"),
            );
            return;
        }
        let target = palette.target;
        drop(state);
        let snapshots = self.tabs.state.read().snapshots.clone();
        if let Err(reason) = availability(entry.command, target, &snapshots, self.palette_context())
        {
            self.report_palette_result(entry.command, Err(&format!("Rejected: {reason}")));
            return;
        }
        let mut dispatched = None;
        self.update_state(|state| {
            if !state.popups.get::<PaletteState>().is_some_and(|palette| {
                palette.generation == generation && palette.invocation.is_none()
            }) {
                return false;
            }
            state.popups.update::<PaletteState>(|palette| {
                palette.invocation = Some(entry.clone());
            });
            dispatched = Some(AppCommandRequest {
                command: entry.command,
                focus: TabFocusPolicy::Terminal,
                source: CommandSource::Palette { generation, target },
            });
            true
        });
        if let Some(request) = dispatched {
            self.store.dispatcher().dispatch(request);
        }
    }

    pub fn palette_view_snapshot(
        &self,
        palette: &PaletteState,
    ) -> (
        Vec<PaletteEntry>,
        u64,
        Vec<TabSnapshot>,
        Option<CommandContext>,
    ) {
        let tabs = self.tabs.state.read();
        let state = self.store.state().read();
        let entries = entries(palette, &state.profiles);
        let context = (!entries.is_empty()).then(|| {
            let target = tabs
                .snapshots
                .iter()
                .find(|tab| tab.active)
                .map(|tab| tab.binding.session);
            self.command_context_for(&state, tabs.active_bridge.as_ref(), target)
        });
        (
            entries,
            state.profiles_revision,
            tabs.snapshots.clone(),
            context,
        )
    }
}

impl crate::overlay::popups::Popup for PaletteState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::Palette(self))
    }
    fn focus(&self) -> FocusHandle {
        self.focus
    }
    fn close(&self) {
        self.input.set_text("");
    }
    fn blocks_shortcuts(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_config::ShellSettings;

    fn test_profiles() -> BTreeMap<ProfileId, SessionProfile> {
        [
            ("dev-pwsh", "PowerShell dev"),
            ("work-wsl", "工作 shell"),
            ("ops-ssh", "Production SSH"),
        ]
        .into_iter()
        .map(|(id, name)| {
            (
                ProfileId::new(id).unwrap(),
                SessionProfile {
                    project: None,
                    integration: None,
                    name: name.into(),
                    launch: ShellSettings::default(),
                },
            )
        })
        .collect()
    }

    fn test_palette(level: PaletteLevel, query: &str) -> PaletteState {
        PaletteState {
            generation: 1,
            target: None,
            input: TextEditingController::new(query),
            selected: 0,
            level,
            invocation: None,
            focus: FocusHandle::new(),
            scroll: ScrollController::new(),
            row_height: Default::default(),
        }
    }

    #[test]
    fn empty_query_preserves_catalog_order_without_highlights() {
        let palette = test_palette(PaletteLevel::Commands, "");
        let items = entries(&palette, &BTreeMap::new());
        let expected_ids: Vec<_> = command_registry_slice()
            .iter()
            .filter(|d| d.palette_visible)
            .map(|d| d.id)
            .collect();
        assert_eq!(
            items.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            expected_ids
        );
        assert!(
            items
                .iter()
                .all(|e| e.label_highlights.is_empty() && e.id_highlights.is_empty())
        );
    }

    #[test]
    fn command_candidates_and_entries_rank_fuzzy_matches_deterministically() {
        let ranked = candidates("nt");
        assert!(!ranked.is_empty());
        assert_eq!(ranked[0].id, "app.new-tab");
        assert_eq!(candidates("nt"), candidates("NT"));

        let palette = test_palette(PaletteLevel::Commands, "nt");
        let items = entries(&palette, &BTreeMap::new());
        assert_eq!(items[0].id, "app.new-tab");
        assert_eq!(items[0].label_highlights, vec![0..1, 4..5]);
        assert!(items[0].id_highlights.is_empty());

        let exact_id = candidates("terminal.search");
        assert_eq!(exact_id[0].id, "terminal.search");
    }

    #[test]
    fn palette_context_reflects_live_scratchpad_for_promote_and_close() {
        let controller = WorkspaceUiController::new(vec![], None, 1000.0);
        let t0 = std::time::Instant::now();
        let closed_ctx = controller.palette_context();
        assert!(!closed_ctx.has_scratchpad);
        assert!(availability(AppCommand::PromoteScratchpadToTab, None, &[], closed_ctx).is_err());
        assert!(availability(AppCommand::CloseScratchpad, None, &[], closed_ctx).is_err());

        controller.scratchpad().request_open_on_attach();
        controller.scratchpad().sync_session(
            Some(crate::scratchpad::ScratchpadMetadata {
                session_id: SessionId(55),
                title: "pwsh".to_owned(),
                unread: false,
                needs_attention: false,
            }),
            None,
            t0,
        );
        let live_ctx = controller.palette_context();
        assert!(live_ctx.has_scratchpad);
        assert_eq!(
            availability(AppCommand::PromoteScratchpadToTab, None, &[], live_ctx),
            Ok(())
        );
        assert_eq!(
            availability(AppCommand::CloseScratchpad, None, &[], live_ctx),
            Ok(())
        );
    }

    #[test]
    fn command_id_only_match_includes_entry_without_highlighting_label() {
        let palette = test_palette(PaletteLevel::Commands, "app.new-tab");
        let items = entries(&palette, &BTreeMap::new());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "app.new-tab");
        assert!(items[0].label_highlights.is_empty());
        assert!(items[0].id_highlights.is_empty());
    }

    #[test]
    fn profile_entries_match_and_highlight_both_name_and_id() {
        let profiles = test_profiles();
        let palette = test_palette(PaletteLevel::Profiles, "ps");
        let items = entries(&palette, &profiles);
        let dev = items.iter().find(|e| e.id == "dev-pwsh").unwrap();
        assert!(!dev.label_highlights.is_empty());
        assert!(!dev.id_highlights.is_empty());

        let palette = test_palette(PaletteLevel::Profiles, "ops");
        let items = entries(&palette, &profiles);
        assert_eq!(items[0].id, "ops-ssh");
        assert!(!items[0].id_highlights.is_empty());
    }
}
