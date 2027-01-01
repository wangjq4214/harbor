//! Application-owned input-only naming and in-window review state. No filesystem effects.
use super::*;
use crate::command::QuickSaveCommand;
#[path = "quick_save_project.rs"]
pub mod project_review;
use harbor_config::{SessionProfile, ShellSettings};
pub use project_review::ProjectReview;
use std::collections::BTreeSet;

/// Stable Host-captured source. ShellSettings deliberately redacts environment Debug output.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuickSaveDraft {
    pub source: crate::tab_model::SessionId,
    pub launch: ShellSettings,
    pub project: Option<harbor_config::ProjectRecipe>,
}

impl QuickSaveDraft {
    /// Returns whether the captured shell launch arguments contain suspected credentials.
    pub fn has_suspected_credentials(&self) -> bool {
        harbor_config::project::suspected_credentials(&self.launch.args)
    }
}
#[derive(Clone, Debug)]
pub struct QuickSaveSubmission {
    pub generation: u64,
    pub profile: SessionProfile,
}
#[derive(Clone)]
pub struct QuickSaveState {
    pub draft: QuickSaveDraft,
    pub project: ProjectReview,
    /// Frozen at final approval; its presence also marks a pending submission.
    pub approved_project: Option<harbor_config::ProjectRecipe>,
    pub input: TextEditingController,
    pub review_name: Option<String>,
    pub details_open: bool,
    pub selected: BTreeSet<String>,
    pub acknowledged: bool,
    pub issued: bool,
    pub error: Option<String>,
    pub review_scroll: harbor_widget::prelude::ScrollController,
    pub focus: FocusHandle,
}
// A queued approval belongs to the mounted review, not merely retained Store data.
pub struct QuickSaveLifetime {
    pub ui: WorkspaceUiController,
    pub generation: u64,
}
impl Drop for QuickSaveLifetime {
    fn drop(&mut self) {
        let state = self.ui.store.state().read();
        let retire = state.popups.is_current(self.generation)
            && state
                .popups
                .get::<QuickSaveState>()
                .is_some_and(|save| save.pending() && !save.issued);
        drop(state);
        if retire {
            self.ui.cancel_quick_save_generation(self.generation);
        }
    }
}

fn name_error(
    name: &str,
    profiles: &std::collections::BTreeMap<harbor_config::ProfileId, SessionProfile>,
) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        Some("Enter a preset name (no control characters)")
    } else if profiles.values().any(|profile| profile.name == name) {
        Some("A preset with this name already exists")
    } else {
        None
    }
}

impl WorkspaceUiController {
    pub fn open_quick_save(&self, draft: QuickSaveDraft) -> FocusHandle {
        self.publish_configuration_notice(ConfigurationNoticeSource::QuickSave, None);
        let mut focus = None;
        self.update_state(|state| {
            focus = Some(state.popups.open(|_| QuickSaveState {
                project: ProjectReview::new(draft.project.clone()),
                approved_project: None,
                draft,
                input: TextEditingController::new(""),
                review_name: None,
                details_open: false,
                selected: BTreeSet::new(),
                acknowledged: false,
                issued: false,
                error: None,
                review_scroll: harbor_widget::prelude::ScrollController::new(),
                focus: FocusHandle::new(),
            }));
            true
        });
        focus.expect("quick save opened")
    }
    pub fn quick_save_is_open(&self) -> bool {
        self.is_popup_open::<QuickSaveState>()
    }
    /// Retires the editor/controller on every step; old clipboard/IME cannot follow it.
    pub fn navigate_quick_save(&self, request: AppCommandRequest) -> Option<FocusHandle> {
        let crate::command::CommandSource::Popup { generation } = request.source else {
            return None;
        };
        let mut focus = None;
        self.update_state(|state| {
            if !state.popups.is_current(generation) {
                return false;
            }
            let Some(mut save) = state.popups.get::<QuickSaveState>().cloned() else {
                return false;
            };
            if save.pending() {
                return false;
            }
            match request.command {
                AppCommand::QuickSave(QuickSaveCommand::Advance) if save.review_name.is_none() => {
                    if save.input.value().composition.is_some() {
                        return false;
                    }
                    if let Some(error) = name_error(&save.input.text(), &state.profiles) {
                        self.publish_configuration_notice(
                            ConfigurationNoticeSource::QuickSave,
                            Some(error.into()),
                        );
                        return false;
                    }
                    save.review_name = Some(save.input.text().trim().into());
                    // A sink receives initial review focus, never the final Save button.
                    save.focus = FocusHandle::new();
                }
                AppCommand::QuickSave(QuickSaveCommand::Edit) if save.review_name.is_some() => {
                    save.input = TextEditingController::new(save.review_name.take().unwrap());
                    save.focus = FocusHandle::new();
                }
                _ => return false,
            }
            self.publish_configuration_notice(ConfigurationNoticeSource::QuickSave, None);
            save.error = None;
            save.review_scroll.jump_to(0.0);
            save.project.retire_editors();
            focus = Some(state.popups.open(|_| save));
            true
        });
        focus
    }
    fn cancel_quick_save_generation(&self, generation: u64) -> bool {
        let closed = self.update_state_if(
            |state| state.popups.is_current_of::<QuickSaveState>(generation),
            |state| state.popups.close_if::<QuickSaveState>(generation),
        );
        if closed {
            self.publish_configuration_notice(ConfigurationNoticeSource::QuickSave, None);
        }
        closed
    }
    pub fn cancel_quick_save(&self, request: AppCommandRequest) -> bool {
        let crate::command::CommandSource::Popup { generation } = request.source else {
            return false;
        };
        if request.command != AppCommand::QuickSave(QuickSaveCommand::Cancel) {
            return false;
        }
        self.cancel_quick_save_generation(generation)
    }
    pub fn cancel_quick_save_on_focus_loss(&self) -> bool {
        let Some(generation) = self.store.state().read().popups.generation() else {
            return false;
        };
        self.cancel_quick_save_generation(generation)
    }
    pub fn update_quick_save(&self, generation: u64, update: impl FnOnce(&mut QuickSaveState)) {
        self.update_state(|state| {
            if !state.popups.is_current(generation) {
                return false;
            }
            let mut updated = false;
            state.popups.update::<QuickSaveState>(|save| {
                if !save.pending() {
                    update(save);
                    updated = true;
                }
            });
            updated
        });
    }
    pub fn queue_quick_save(&self, generation: u64) {
        let mut queued = false;
        self.update_quick_save(generation, |save| {
            if save.review_name.is_some()
                && let Ok(project) = save.project.recipe()
                && save.overrides_approved()
            {
                save.approved_project = Some(project);
                queued = true;
            }
        });
        if queued {
            self.store.dispatcher().dispatch(AppCommandRequest::popup(
                AppCommand::QuickSave(QuickSaveCommand::Commit),
                generation,
            ));
        }
    }
    /// One-shot Host admission. Direct or stale queued requests carry no authority.
    pub fn take_quick_save_submission(
        &self,
        request: AppCommandRequest,
    ) -> Option<QuickSaveSubmission> {
        let crate::command::CommandSource::Popup { generation } = request.source else {
            return None;
        };
        if request.command != AppCommand::QuickSave(QuickSaveCommand::Commit) {
            return None;
        }
        let mut submission = None;
        self.update_state(|state| {
            if !state.popups.is_current(generation) {
                return false;
            }
            let Some(save) = state.popups.get::<QuickSaveState>() else {
                return false;
            };
            if save.issued || !save.overrides_approved() {
                return false;
            }
            let (Some(name), Some(project)) =
                (save.review_name.clone(), save.approved_project.clone())
            else {
                return false;
            };
            let mut launch = save.draft.launch.clone();
            launch.program = Some(project.environment.program().into());
            launch.args.clear();
            launch.directory = None;
            launch
                .environment
                .retain(|key, _| save.selected.contains(key));
            submission = Some(QuickSaveSubmission {
                generation,
                profile: SessionProfile {
                    name,
                    launch,
                    project: Some(project),
                    integration: None,
                    exit_behavior: None,
                },
            });
            // Keep the layer blocked until Host completion. Duplicate delivery is denied.
            state
                .popups
                .update::<QuickSaveState>(|save| save.issued = true);
            true
        });
        submission
    }
    pub fn finish_quick_save(
        &self,
        generation: u64,
        result: Result<(), String>,
    ) -> Option<FocusHandle> {
        let mut focus = None;
        self.update_state(|state| {
            if !state.popups.is_current(generation)
                || state.popups.get::<QuickSaveState>().is_none()
            {
                return false;
            }
            focus = Some(match result {
                Ok(()) => {
                    state.popups.close(generation);
                    self.terminal_focus()
                }
                Err(error) => {
                    state.popups.update::<QuickSaveState>(|save| {
                        save.approved_project = None;
                        save.issued = false;
                        save.error = Some(error);
                        save.review_scroll.jump_to(f32::INFINITY);
                    });
                    state.popups.get::<QuickSaveState>().unwrap().focus
                }
            });
            true
        });
        focus
    }
}

impl crate::overlay::popups::Popup for QuickSaveState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::QuickSave(self))
    }
    fn focus(&self) -> FocusHandle {
        self.focus
    }
    fn close(&self) {
        self.input.set_text("");
        self.project.clear_editors();
    }
    fn blocks_shortcuts(&self) -> bool {
        true
    }
    fn admits_command(&self, request: crate::command::AppCommandRequest) -> bool {
        use crate::command::{AppCommand, QuickSaveCommand};
        matches!(
            request.command,
            AppCommand::QuickSave(QuickSaveCommand::Advance)
                | AppCommand::QuickSave(QuickSaveCommand::Edit)
                | AppCommand::QuickSave(QuickSaveCommand::Cancel)
                | AppCommand::QuickSave(QuickSaveCommand::Commit)
        )
    }
    fn notification_inset(&self) -> f32 {
        if self.review_name.is_none() {
            // Keep the existing top-right notification below the compact naming bar
            // (12.0 + 2 * INPUT_PADDING(8.0) + CONTROL_HEIGHT(36.0)).
            64.0
        } else {
            0.0
        }
    }
}

impl QuickSaveState {
    pub fn pending(&self) -> bool {
        self.approved_project.is_some()
    }

    pub fn overrides_approved(&self) -> bool {
        self.selected.is_empty() || self.acknowledged
    }
}
