//! Application-owned command discovery and the reusable editor's palette consumer.
use super::fuzzy;
use super::*;
use crate::command::{
    CommandCompletion, CommandContext, CommandDescriptor, CommandSource, command_availability,
    command_registry_slice, palette_command_supported,
};
use crate::tab_manager::{SessionId, TabSnapshot};
use harbor_config::{ProfileId, SessionProfile};
use harbor_widget::ScrollController;
use std::collections::BTreeMap;
use std::ops::Range;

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
    pub label_match_spans: Vec<Range<usize>>,
    pub id_match_spans: Vec<Range<usize>>,
}

struct RankedMatch {
    index: usize,
    score: i32,
    matched_primary: bool,
    target_len: usize,
    label_spans: Vec<Range<usize>>,
    id_spans: Vec<Range<usize>>,
}

fn rank_pair(query: &str, index: usize, label: &str, id: &str) -> Option<RankedMatch> {
    let label_match = fuzzy::fuzzy_match(query, label);
    let id_match = fuzzy::fuzzy_match(query, id);
    if label_match.is_none() && id_match.is_none() {
        return None;
    }
    let score = label_match
        .as_ref()
        .map(|m| m.score)
        .into_iter()
        .chain(id_match.as_ref().map(|m| m.score))
        .max()
        .expect("at least one field matched");
    let matched_primary = label_match.is_some();
    let target_len = if label_match.as_ref().is_some_and(|m| m.score == score) {
        label.chars().count()
    } else {
        id.chars().count()
    };
    Some(RankedMatch {
        index,
        score,
        matched_primary,
        target_len,
        label_spans: label_match.map(|m| m.spans).unwrap_or_default(),
        id_spans: id_match.map(|m| m.spans).unwrap_or_default(),
    })
}

fn sort_ranked(matches: &mut [RankedMatch]) {
    matches.sort_by_key(|m| {
        (
            std::cmp::Reverse(m.score),
            !m.matched_primary,
            m.target_len,
            m.index,
        )
    });
}

struct RankedCommand {
    descriptor: &'static CommandDescriptor,
    label_spans: Vec<Range<usize>>,
    id_spans: Vec<Range<usize>>,
}

fn ranked_command_candidates(query: &str) -> Vec<RankedCommand> {
    let visible: Vec<&'static CommandDescriptor> = command_registry_slice()
        .iter()
        .filter(|entry| entry.palette_visible)
        .collect();
    if fuzzy::is_empty_query(query) {
        return visible
            .into_iter()
            .map(|descriptor| RankedCommand {
                descriptor,
                label_spans: Vec::new(),
                id_spans: Vec::new(),
            })
            .collect();
    }
    let mut ranked: Vec<RankedMatch> = visible
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| rank_pair(query, index, entry.label, entry.id))
        .collect();
    sort_ranked(&mut ranked);
    ranked
        .into_iter()
        .map(|m| RankedCommand {
            descriptor: visible[m.index],
            label_spans: m.label_spans,
            id_spans: m.id_spans,
        })
        .collect()
}

fn entries(
    palette: &PaletteState,
    profiles: &BTreeMap<ProfileId, SessionProfile>,
) -> Vec<PaletteEntry> {
    let query = palette.input.text();
    match palette.level {
        PaletteLevel::Commands => ranked_command_candidates(&query)
            .into_iter()
            .map(|entry| PaletteEntry {
                id: entry.descriptor.id.into(),
                label: entry.descriptor.label.into(),
                command: entry.descriptor.command,
                profile: None,
                label_match_spans: entry.label_spans,
                id_match_spans: entry.id_spans,
            })
            .collect(),
        PaletteLevel::Profiles => {
            if fuzzy::is_empty_query(&query) {
                return profiles
                    .iter()
                    .map(|(id, profile)| PaletteEntry {
                        id: id.as_str().into(),
                        label: profile.name.clone(),
                        command: AppCommand::LaunchProfile,
                        profile: Some((id.clone(), profile.clone())),
                        label_match_spans: Vec::new(),
                        id_match_spans: Vec::new(),
                    })
                    .collect();
            }
            let items: Vec<(&ProfileId, &SessionProfile)> = profiles.iter().collect();
            let mut ranked: Vec<RankedMatch> = items
                .iter()
                .enumerate()
                .filter_map(|(index, (id, profile))| {
                    rank_pair(&query, index, &profile.name, id.as_str())
                })
                .collect();
            sort_ranked(&mut ranked);
            ranked
                .into_iter()
                .map(|m| {
                    let (id, profile) = items[m.index];
                    PaletteEntry {
                        id: id.as_str().into(),
                        label: profile.name.clone(),
                        command: AppCommand::LaunchProfile,
                        profile: Some((id.clone(), profile.clone())),
                        label_match_spans: m.label_spans,
                        id_match_spans: m.id_spans,
                    }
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
    ranked_command_candidates(query)
        .into_iter()
        .map(|entry| entry.descriptor)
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
) -> CommandContext {
    CommandContext {
        alternate_screen: active_bridge.is_some_and(TerminalWidgetBridge::is_alt_screen),
        search_open: state
            .popups
            .get::<SearchUiState>()
            .is_some_and(|search| Some(search.source) == target),
    }
}

impl WorkspaceUiController {
    fn palette_context(&self) -> CommandContext {
        let tabs = self.tabs.state.read();
        let state = self.store.state().read();
        let target = tabs
            .snapshots
            .iter()
            .find(|tab| tab.active)
            .map(|tab| tab.binding.session);
        command_context(&state, tabs.active_bridge.as_ref(), target)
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
        self.store
            .state()
            .read()
            .popups
            .get::<PaletteState>()
            .is_some()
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
        let target = self
            .tabs
            .state
            .read()
            .snapshots
            .iter()
            .find(|tab| tab.active)
            .map(|tab| tab.binding.session);
        let mut focus = None;
        self.update_state(|state| {
            focus = Some(state.popups.open(|generation| PaletteState {
                generation,
                target,
                input: TextEditingController::new(""),
                selected: 0,
                level,
                invocation: None,
                focus: self.palette_focus,
                scroll: ScrollController::new(),
                row_height: Default::default(),
            }));
            true
        });
        focus.expect("palette opened")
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
    ) -> Option<crate::profiles::ProfileLaunchIntent> {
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
        Some(crate::profiles::ProfileLaunchIntent {
            profile: id.clone(),
            source: target,
            directory: None,
        })
    }
    pub fn close_palette(&self, generation: u64) -> bool {
        self.update_state(|state| state.popups.close_if::<PaletteState>(generation))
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
        if palette.generation != generation
            || palette.invocation.is_none()
            || palette.target != target
        {
            return Err("Palette request expired");
        }
        if request.command == AppCommand::LaunchProfile {
            let (id, expected) = palette
                .invocation
                .as_ref()
                .and_then(|entry| entry.profile.as_ref())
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
        if palette
            .invocation
            .as_ref()
            .is_none_or(|entry| entry.command != request.command)
        {
            return Err("Palette command changed");
        }
        availability(
            request.command,
            target,
            snapshots,
            command_context(&state, active_bridge, target),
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

    pub fn palette_navigate(&self, generation: u64, direction: harbor_widget::VerticalDirection) {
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
                    if direction == harbor_widget::VerticalDirection::Down {
                        0
                    } else {
                        count - 1
                    }
                } else if direction == harbor_widget::VerticalDirection::Down {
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
            command_context(&state, tabs.active_bridge.as_ref(), target)
        });
        (
            entries,
            state.profiles_revision,
            tabs.snapshots.clone(),
            context,
        )
    }
}

impl crate::popups::Popup for PaletteState {
    fn as_active_ref(&self) -> Option<crate::popups::ActivePopupRef<'_>> {
        Some(crate::popups::ActivePopupRef::Palette(self))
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

    #[test]
    fn empty_and_whitespace_queries_preserve_catalog_order_without_highlights() {
        let baseline: Vec<_> = command_registry_slice()
            .iter()
            .filter(|entry| entry.palette_visible)
            .map(|entry| entry.id)
            .collect();
        for query in ["", "   \t\n"] {
            let ranked = ranked_command_candidates(query);
            let ids: Vec<_> = ranked.iter().map(|entry| entry.descriptor.id).collect();
            assert_eq!(ids, baseline, "query={query:?}");
            assert!(
                ranked
                    .iter()
                    .all(|entry| entry.label_spans.is_empty() && entry.id_spans.is_empty())
            );
            let cand_ids: Vec<_> = candidates(query).into_iter().map(|e| e.id).collect();
            assert_eq!(cand_ids, baseline);
        }
    }

    #[test]
    fn command_candidates_rank_fuzzy_matches_and_preserve_id_only_semantics() {
        let nt = ranked_command_candidates("nt");
        assert!(!nt.is_empty());
        assert_eq!(nt[0].descriptor.id, "app.new-tab");
        assert_eq!(
            nt[0]
                .label_spans
                .iter()
                .map(|r| &nt[0].descriptor.label[r.clone()])
                .collect::<Vec<_>>(),
            ["N", "t"]
        );

        let sp_lr = ranked_command_candidates("sp lr");
        assert!(!sp_lr.is_empty());
        assert_eq!(sp_lr[0].descriptor.id, "app.split-horizontal");

        // ID-only query (dot + prefix not present in label "New tab") includes command
        // without highlighting unrelated characters in label.
        let id_only = ranked_command_candidates("app.new-tab");
        assert_eq!(id_only[0].descriptor.id, "app.new-tab");
        assert!(
            id_only[0].label_spans.is_empty(),
            "ID-only query leaves label spans empty"
        );
        assert!(
            !id_only[0].id_spans.is_empty(),
            "ID spans recorded for ranking"
        );

        // Tie-breaker: primary display match beats ID-only match, shorter target beats longer,
        // and original catalog order breaks remaining ties.
        let mut ties = vec![
            RankedMatch {
                index: 2,
                score: 50,
                matched_primary: false,
                target_len: 5,
                label_spans: vec![],
                id_spans: vec![],
            },
            RankedMatch {
                index: 3,
                score: 50,
                matched_primary: true,
                target_len: 10,
                label_spans: vec![],
                id_spans: vec![],
            },
            RankedMatch {
                index: 1,
                score: 50,
                matched_primary: true,
                target_len: 6,
                label_spans: vec![],
                id_spans: vec![],
            },
            RankedMatch {
                index: 0,
                score: 50,
                matched_primary: true,
                target_len: 6,
                label_spans: vec![],
                id_spans: vec![],
            },
        ];
        sort_ranked(&mut ties);
        let order: Vec<_> = ties.into_iter().map(|m| m.index).collect();
        assert_eq!(order, [0, 1, 3, 2]);
    }
}
