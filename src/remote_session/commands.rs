//! Application command admission and IPC/host dispatch for `RemoteSessionCoordinator`.

use std::time::Instant;

use harbor_app::command::{
    AppCommand, AppCommandRequest, CommandCompletion, CommandSource, PaneCommand, TabGroupCommand,
};
use harbor_app::profiles::ProfileLaunchIntent;
use harbor_app::tab_manager::SessionId;
use harbor_app::tab_view::TabCommand;
use harbor_ipc::protocol::{
    ClientMessage, GroupActionDto, GroupIdDto, LogicalSizeDto, ScratchpadActionDto,
    ScrollActionDto, SearchOptionsDto, SearchScopeDto, SearchStepDto, SessionActionDto,
    SessionIdDto, UpdateChannelDto,
};
use harbor_terminal::input::{
    PasteDisposition, TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::winit::WinitWindowHost;
use winit::event_loop::ActiveEventLoop;

use super::convert;
use super::pane_registry::FontZoomAction;
use super::{HostEffects as CommandEffect, RemoteSessionCoordinator};
use crate::effects::merge_wait;
use crate::event::AppEvent;

/// Application-visible result of draining one FIFO tab action batch.
#[derive(Debug, Default)]
pub(crate) struct TabDrainOutcome {
    pub(crate) wait: Option<ControlFlowEffect>,
    pub(crate) close_window: bool,
}

/// One step in the Host's drained FIFO: admission policy before execution.
enum AppActionAdmission {
    Execute {
        request: AppCommandRequest,
        clear_palette_focus: bool,
        profile: Option<ProfileLaunchIntent>,
    },
    Rejected {
        request: AppCommandRequest,
        reason: &'static str,
        restore_terminal_focus: bool,
    },
}

impl RemoteSessionCoordinator {
    fn complete_palette(
        &self,
        command: AppCommand,
        from_palette: bool,
        completion: CommandCompletion,
    ) {
        if from_palette {
            self.workspace_ui
                .report_palette_completion(command, Ok(completion));
        }
    }

    pub(crate) fn drain_app_commands(
        &mut self,
        host: &mut WinitWindowHost,
        event_loop: &ActiveEventLoop,
    ) -> TabDrainOutcome {
        let mut result = TabDrainOutcome::default();
        let actions = self.workspace_ui.drain_actions();

        for request in actions {
            if matches!(request.command, AppCommand::RestartServer) {
                self.handle_restart_server(host, &mut result);
                continue;
            }
            if matches!(request.command, AppCommand::ExitHarbor) {
                result.close_window = true;
                break;
            }
            if self.workspace_ui.is_disconnected() {
                continue;
            }

            let Some(admission) = self.admit_action(request) else {
                continue;
            };
            match admission {
                AppActionAdmission::Rejected {
                    request,
                    reason,
                    restore_terminal_focus,
                } => {
                    self.workspace_ui.report_palette_result(
                        request.command,
                        Err(&format!("Rejected: {reason}")),
                    );
                    let focus = restore_terminal_focus.then(|| self.workspace_ui.terminal_focus());
                    CommandEffect {
                        focus,
                        invalidate_external: false,
                        request_frame: true,
                        ..CommandEffect::default()
                    }
                    .apply(host, &mut result.wait);
                    continue;
                }
                AppActionAdmission::Execute {
                    request,
                    clear_palette_focus,
                    profile,
                } => {
                    if clear_palette_focus {
                        merge_wait(&mut result.wait, host.clear_focus().wait);
                    }
                    let effect =
                        self.dispatch_admitted_command(request, clear_palette_focus, profile, host);
                    effect.apply(host, &mut result.wait);
                }
            }

            if event_loop.exiting() {
                result.close_window = true;
                break;
            }
        }
        if !self.workspace_ui.is_disconnected() {
            self.flush_split_ratios();
        }
        result
    }

    fn handle_restart_server(&mut self, host: &mut WinitWindowHost, result: &mut TabDrainOutcome) {
        match self.restart_server_and_reattach(host) {
            Ok(()) => CommandEffect {
                focus: Some(self.workspace_ui.terminal_focus()),
                invalidate_external: true,
                request_frame: true,
                ..CommandEffect::default()
            }
            .apply(host, &mut result.wait),
            Err(err) => {
                self.workspace_ui
                    .set_disconnected(Some(format!("Restart failed: {err:#}")));
                CommandEffect::focus_and_frame(self.workspace_ui.disconnect_focus())
                    .apply(host, &mut result.wait);
            }
        }
    }

    fn flush_split_ratios(&mut self) {
        for (path, ratio) in self.workspace_ui.drain_split_ratios() {
            let path = convert::split_path_to_dto(path);
            self.ipc.send(&ClientMessage::PaneAction(
                harbor_ipc::protocol::PaneActionDto::SetSplitRatio { path, ratio },
            ));
        }
    }

    fn dispatch_admitted_command(
        &mut self,
        request: AppCommandRequest,
        from_palette: bool,
        profile: Option<ProfileLaunchIntent>,
        host: &WinitWindowHost,
    ) -> CommandEffect {
        match request.command {
            AppCommand::Tab(cmd) => self.dispatch_tab_command(cmd, request, from_palette),
            AppCommand::ToggleTabRailCompact | AppCommand::ToggleTabRailHidden => {
                let changed = if request.command == AppCommand::ToggleTabRailCompact {
                    self.workspace_ui.tabs().toggle_compact()
                } else {
                    self.workspace_ui.tabs().toggle_hidden()
                };
                self.complete_palette(
                    request.command,
                    from_palette,
                    if changed {
                        CommandCompletion::Applied
                    } else {
                        CommandCompletion::Unchanged
                    },
                );
                let focus = if from_palette || self.workspace_ui.tabs().is_hidden() {
                    Some(self.workspace_ui.terminal_focus())
                } else {
                    None
                };
                CommandEffect {
                    focus,
                    invalidate_external: false,
                    request_frame: true,
                    ..CommandEffect::default()
                }
            }
            AppCommand::ToggleScratchpad
            | AppCommand::MinimizeScratchpad
            | AppCommand::PromoteScratchpadToTab
            | AppCommand::CloseScratchpad => {
                self.dispatch_scratchpad_command(request.command, from_palette)
            }
            AppCommand::Pane(cmd) => self.dispatch_pane_command(cmd, request.command, from_palette),
            AppCommand::Group(cmd) => self.dispatch_group_command(cmd, request, from_palette),
            AppCommand::OpenCommandPalette => CommandEffect {
                focus: Some(self.workspace_ui.open_palette()),
                ..CommandEffect::default()
            },
            AppCommand::OpenProfileChooser => CommandEffect {
                focus: Some(self.workspace_ui.open_profile_chooser()),
                ..CommandEffect::default()
            },
            AppCommand::BackToCommands(generation) => CommandEffect {
                focus: self.workspace_ui.back_to_commands(generation),
                ..CommandEffect::default()
            },
            AppCommand::CloseCommandPalette(generation) => {
                let closed = self.workspace_ui.close_palette(generation);
                CommandEffect {
                    focus: closed.then(|| self.workspace_ui.terminal_focus()),
                    ..CommandEffect::default()
                }
            }
            AppCommand::LaunchProfile => {
                if let Some(intent) = profile {
                    self.ipc.send(&ClientMessage::LaunchProfile {
                        profile_id: intent.profile.as_str().to_owned(),
                        in_new_tab: true,
                        source_session: intent
                            .source
                            .map(|s| SessionIdDto(s.0))
                            .or_else(|| self.panes.active_session_id()),
                        target_group: None,
                    });
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                }
                CommandEffect::default()
            }
            AppCommand::Copy | AppCommand::CopyOrInterrupt => {
                self.dispatch_copy_command(request.command, from_palette)
            }
            AppCommand::Paste => self.handle_paste_command(from_palette, request.command),
            AppCommand::ConfirmConfirmation | AppCommand::CancelConfirmation => {
                self.dispatch_confirmation_command(request)
            }
            AppCommand::ResumeSessions
            | AppCommand::ResumePendingRecord(_)
            | AppCommand::ResumeAllPendingRecords
            | AppCommand::DiscardPendingRecord(_)
            | AppCommand::DiscardAllPendingRecords
            | AppCommand::CloseResumeOverlay => self.dispatch_resume_command(request, from_palette),
            AppCommand::PageUp => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::Scroll(ScrollActionDto::PageUp),
                false,
                false,
            ),
            AppCommand::PageDown => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::Scroll(ScrollActionDto::PageDown),
                false,
                false,
            ),
            AppCommand::ScrollToTop => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::Scroll(ScrollActionDto::Top),
                false,
                false,
            ),
            AppCommand::ScrollToBottom => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::Scroll(ScrollActionDto::Bottom),
                false,
                false,
            ),
            AppCommand::PreviousPrompt => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::PreviousPrompt,
                true,
                false,
            ),
            AppCommand::NextPrompt => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::NextPrompt,
                true,
                false,
            ),
            AppCommand::PreviousFailedCommand => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::PreviousFailedCommand,
                true,
                false,
            ),
            AppCommand::NextFailedCommand => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::NextFailedCommand,
                true,
                false,
            ),
            AppCommand::CopyCommandOutput => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::CopyCommandOutput,
                true,
                false,
            ),
            AppCommand::OpenOutputInEditor => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::OpenOutputInEditor,
                true,
                true,
            ),
            AppCommand::ZoomIn => {
                self.dispatch_zoom_command(request.command, from_palette, FontZoomAction::In)
            }
            AppCommand::ZoomOut => {
                self.dispatch_zoom_command(request.command, from_palette, FontZoomAction::Out)
            }
            AppCommand::ZoomReset => {
                self.dispatch_zoom_command(request.command, from_palette, FontZoomAction::Reset)
            }
            AppCommand::ClearScrollback => self.dispatch_session_action(
                request.command,
                from_palette,
                SessionActionDto::ClearScrollback,
                true,
                true,
            ),
            AppCommand::ResetTerminal => {
                let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
                    return CommandEffect::default();
                };
                let focus = if self.workspace_ui.scratchpad().is_expanded() {
                    self.cancel_scratchpad_search();
                    self.workspace_ui.scratchpad().focus_handle()
                } else {
                    self.clear_search_highlights(super::SearchTarget::Main);
                    self.workspace_ui.close_search();
                    self.workspace_ui.terminal_focus()
                };
                self.ipc.send(&ClientMessage::SessionAction {
                    session_id: sid,
                    action: SessionActionDto::ResetTerminal,
                });
                self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
                CommandEffect::focus_and_frame(focus)
            }
            AppCommand::NextAttentionPane => {
                self.ipc.send(&ClientMessage::NextAttentionPane);
                self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
                CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
            }
            AppCommand::SearchOpen
            | AppCommand::SearchClose
            | AppCommand::SearchChanged
            | AppCommand::SearchToggleCaseSensitive
            | AppCommand::SearchToggleRegex
            | AppCommand::SearchCycleScope
            | AppCommand::SearchNext
            | AppCommand::SearchPrevious => {
                self.dispatch_search_command(request.command, from_palette)
            }
            AppCommand::ReloadConfiguration => {
                self.ipc.send(&ClientMessage::ReloadConfiguration);
                CommandEffect::default()
            }
            AppCommand::ExportDiagnostics => {
                self.spawn_diagnostics_export(host);
                CommandEffect::frame()
            }
            AppCommand::Appearance(cmd) => {
                self.workspace_ui.apply_appearance_command(cmd);
                self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
                CommandEffect {
                    focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
                    invalidate_external: false,
                    request_frame: true,
                    ..CommandEffect::default()
                }
            }
            AppCommand::Update(cmd) => {
                match cmd {
                    harbor_app::command::UpdateCommand::CheckForUpdates => {
                        self.ipc.send(&ClientMessage::CheckForUpdates);
                    }
                    harbor_app::command::UpdateCommand::InstallAvailableUpdate => {
                        self.ipc.send(&ClientMessage::RequestInstallUpdate);
                    }
                    harbor_app::command::UpdateCommand::SwitchToStable => {
                        self.ipc.send(&ClientMessage::SwitchUpdateChannel {
                            channel: UpdateChannelDto::Stable,
                        });
                    }
                    harbor_app::command::UpdateCommand::SwitchToNightly => {
                        self.ipc.send(&ClientMessage::SwitchUpdateChannel {
                            channel: UpdateChannelDto::Nightly,
                        });
                    }
                }
                self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
                CommandEffect {
                    focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
                    request_frame: true,
                    ..CommandEffect::default()
                }
            }
            AppCommand::DismissNotification(revision) => {
                self.workspace_ui.dismiss_notification(revision);
                CommandEffect::frame()
            }
            AppCommand::SaveCurrentSession
            | AppCommand::AdvanceQuickSave
            | AppCommand::EditQuickSave
            | AppCommand::CommitQuickSave
            | AppCommand::CancelQuickSave => {
                self.dispatch_quick_save_command(request, from_palette)
            }
            AppCommand::RestartServer | AppCommand::ExitHarbor => CommandEffect::default(),
        }
    }

    fn dispatch_scratchpad_command(
        &mut self,
        command: AppCommand,
        from_palette: bool,
    ) -> CommandEffect {
        match command {
            AppCommand::ToggleScratchpad => {
                let effect = if self.workspace_ui.scratchpad().is_expanded() {
                    self.cancel_scratchpad_search();
                    self.workspace_ui.scratchpad().minimize(Instant::now());
                    CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
                } else if self.workspace_ui.scratchpad().has_live_session() {
                    self.workspace_ui.scratchpad().expand();
                    self.ipc.send(&ClientMessage::ScratchpadAction(
                        ScratchpadActionDto::ClearAttention,
                    ));
                    CommandEffect::focus_and_frame(self.workspace_ui.scratchpad().focus_handle())
                } else {
                    self.workspace_ui.scratchpad().request_open_on_attach();
                    self.ipc.send(&ClientMessage::ScratchpadAction(
                        ScratchpadActionDto::EnsureOpen,
                    ));
                    CommandEffect::default()
                };
                self.complete_palette(command, from_palette, CommandCompletion::Applied);
                effect
            }
            AppCommand::MinimizeScratchpad => {
                self.cancel_scratchpad_search();
                if self.workspace_ui.scratchpad().minimize(Instant::now()) {
                    CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
                } else {
                    CommandEffect::default()
                }
            }
            AppCommand::PromoteScratchpadToTab | AppCommand::CloseScratchpad => {
                if self.workspace_ui.scratchpad().has_live_session() {
                    self.cancel_scratchpad_search();
                    let action = if command == AppCommand::PromoteScratchpadToTab {
                        ScratchpadActionDto::PromoteToTab
                    } else {
                        ScratchpadActionDto::Close
                    };
                    self.ipc.send(&ClientMessage::ScratchpadAction(action));
                    self.complete_palette(command, from_palette, CommandCompletion::Applied);
                    CommandEffect::frame()
                } else {
                    CommandEffect::default()
                }
            }
            _ => unreachable!("non-scratchpad command routed to dispatch_scratchpad_command"),
        }
    }

    fn dispatch_resume_command(
        &mut self,
        request: AppCommandRequest,
        from_palette: bool,
    ) -> CommandEffect {
        match request.command {
            AppCommand::ResumeSessions => {
                self.ipc.send(&ClientMessage::RequestPendingResumes);
                self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
                CommandEffect::default()
            }
            AppCommand::ResumePendingRecord(record_id) => {
                self.ipc.send(&ClientMessage::ResumeRecord { record_id });
                CommandEffect::default()
            }
            AppCommand::ResumeAllPendingRecords => {
                self.ipc.send(&ClientMessage::ResumeAllRecords);
                CommandEffect::default()
            }
            AppCommand::DiscardPendingRecord(record_id) => {
                self.ipc
                    .send(&ClientMessage::DiscardResumeRecord { record_id });
                CommandEffect::default()
            }
            AppCommand::DiscardAllPendingRecords => {
                self.ipc.send(&ClientMessage::DiscardAllResumeRecords);
                CommandEffect::default()
            }
            AppCommand::CloseResumeOverlay => {
                let CommandSource::Popup { generation } = request.source else {
                    return CommandEffect::default();
                };
                self.workspace_ui.close_resume_overlay(generation);
                CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
            }
            _ => unreachable!("non-resume command routed to dispatch_resume_command"),
        }
    }

    fn dispatch_search_command(
        &mut self,
        command: AppCommand,
        from_palette: bool,
    ) -> CommandEffect {
        let target = if self.workspace_ui.scratchpad().is_expanded() {
            super::SearchTarget::Scratchpad
        } else {
            super::SearchTarget::Main
        };
        match command {
            AppCommand::SearchOpen => {
                let focus = match target {
                    super::SearchTarget::Scratchpad => {
                        let Some(focus) = self.workspace_ui.scratchpad().open_search() else {
                            return CommandEffect::default();
                        };
                        focus
                    }
                    super::SearchTarget::Main => {
                        let Some(sid) = self.panes.active_session_id() else {
                            return CommandEffect::default();
                        };
                        self.workspace_ui.open_search(SessionId(sid.0));
                        self.workspace_ui.search_focus()
                    }
                };
                self.complete_palette(command, from_palette, CommandCompletion::Applied);
                CommandEffect::focus_and_frame(focus)
            }
            AppCommand::SearchClose => match target {
                super::SearchTarget::Scratchpad => {
                    self.cancel_scratchpad_search();
                    CommandEffect::focus_and_frame(self.workspace_ui.scratchpad().focus_handle())
                }
                super::SearchTarget::Main => {
                    self.clear_search_highlights(super::SearchTarget::Main);
                    self.search.pending_navigation = false;
                    if let Some(sid) = self.panes.active_session_id() {
                        self.ipc.send(&ClientMessage::SearchQuery {
                            session_id: sid,
                            query: None,
                            options: SearchOptionsDto::default(),
                            scope: SearchScopeDto::default(),
                            step: None,
                        });
                    }
                    self.workspace_ui.close_search();
                    CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
                }
            },
            AppCommand::SearchChanged => {
                self.send_current_search_query(target, None);
                CommandEffect::default()
            }
            AppCommand::SearchToggleCaseSensitive
            | AppCommand::SearchToggleRegex
            | AppCommand::SearchCycleScope => {
                if target == super::SearchTarget::Scratchpad
                    && command == AppCommand::SearchCycleScope
                {
                    return CommandEffect::default();
                }
                let changed = match (target, command) {
                    (super::SearchTarget::Scratchpad, AppCommand::SearchToggleCaseSensitive) => {
                        self.workspace_ui
                            .scratchpad()
                            .toggle_search_case_sensitive()
                            .is_some()
                    }
                    (super::SearchTarget::Scratchpad, AppCommand::SearchToggleRegex) => self
                        .workspace_ui
                        .scratchpad()
                        .toggle_search_regex()
                        .is_some(),
                    (super::SearchTarget::Main, AppCommand::SearchToggleCaseSensitive) => {
                        self.workspace_ui.toggle_search_case_sensitive().is_some()
                    }
                    (super::SearchTarget::Main, AppCommand::SearchToggleRegex) => {
                        self.workspace_ui.toggle_search_regex().is_some()
                    }
                    (super::SearchTarget::Main, AppCommand::SearchCycleScope) => {
                        self.workspace_ui.cycle_search_scope().is_some()
                    }
                    _ => unreachable!(),
                };
                if changed {
                    self.send_current_search_query(target, None);
                }
                CommandEffect::frame()
            }
            AppCommand::SearchNext | AppCommand::SearchPrevious => {
                let step = if command == AppCommand::SearchNext {
                    SearchStepDto::Next
                } else {
                    SearchStepDto::Previous
                };
                if target == super::SearchTarget::Main {
                    self.search.pending_navigation = true;
                }
                self.send_current_search_query(target, Some(step));
                CommandEffect::default()
            }
            _ => unreachable!("non-search command routed to dispatch_search_command"),
        }
    }

    fn dispatch_quick_save_command(
        &mut self,
        request: AppCommandRequest,
        from_palette: bool,
    ) -> CommandEffect {
        match request.command {
            AppCommand::SaveCurrentSession => {
                if let Some(sid) = self.panes.active_session_id() {
                    self.ipc
                        .send(&ClientMessage::CaptureQuickSave { session_id: sid });
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                    CommandEffect::default()
                } else {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::QuickSave,
                        Some("No current session".into()),
                    );
                    CommandEffect::frame()
                }
            }
            AppCommand::AdvanceQuickSave => self
                .workspace_ui
                .navigate_quick_save(request)
                .map(CommandEffect::focus_and_frame)
                .unwrap_or_default(),
            AppCommand::EditQuickSave => {
                if let Some(focus) = self.workspace_ui.navigate_quick_save(request) {
                    self.ipc.send(&ClientMessage::RefreshQuickSaveBaseline);
                    CommandEffect::focus_and_frame(focus)
                } else {
                    CommandEffect::default()
                }
            }
            AppCommand::CommitQuickSave => {
                if let Some(sub) = self.workspace_ui.take_quick_save_submission(request) {
                    self.ipc.send(&ClientMessage::CommitQuickSave {
                        generation: sub.generation,
                        profile: sub.profile,
                    });
                }
                CommandEffect::default()
            }
            AppCommand::CancelQuickSave => {
                if self.workspace_ui.cancel_quick_save(request) {
                    self.ipc.send(&ClientMessage::CancelQuickSave);
                    CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
                } else {
                    CommandEffect::default()
                }
            }
            _ => unreachable!("non-quick-save command routed to dispatch_quick_save_command"),
        }
    }

    fn dispatch_tab_command(
        &mut self,
        cmd: TabCommand,
        request: AppCommandRequest,
        from_palette: bool,
    ) -> CommandEffect {
        if matches!(cmd, TabCommand::NewInGroup(_))
            && let CommandSource::Popup { generation } = request.source
        {
            self.workspace_ui.close_group_popup(generation);
        }
        self.ipc
            .send(&ClientMessage::TabAction(convert::tab_command_to_dto(cmd)));
        self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
        CommandEffect::default()
    }

    fn dispatch_pane_command(
        &mut self,
        cmd: PaneCommand,
        command: AppCommand,
        from_palette: bool,
    ) -> CommandEffect {
        let always_focus_and_frame = matches!(cmd, PaneCommand::ToggleBroadcastInput);
        let focus_on_palette = matches!(
            cmd,
            PaneCommand::FocusLeft
                | PaneCommand::FocusRight
                | PaneCommand::FocusUp
                | PaneCommand::FocusDown
                | PaneCommand::ResizeLeft
                | PaneCommand::ResizeRight
                | PaneCommand::ResizeUp
                | PaneCommand::ResizeDown
                | PaneCommand::ApplyLayoutPreset { .. }
        );
        let viewport_size = self
            .workspace_ui
            .workspace_logical_size()
            .map(|(width, height)| LogicalSizeDto { width, height });
        self.ipc
            .send(&ClientMessage::PaneAction(convert::pane_command_to_dto(
                cmd,
                viewport_size,
            )));
        self.complete_palette(command, from_palette, CommandCompletion::Applied);
        if always_focus_and_frame || (from_palette && focus_on_palette) {
            CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
        } else {
            CommandEffect::default()
        }
    }

    fn dispatch_group_command(
        &mut self,
        cmd: TabGroupCommand,
        request: AppCommandRequest,
        from_palette: bool,
    ) -> CommandEffect {
        match cmd {
            TabGroupCommand::OpenCreateEditor => {
                let focus = self.workspace_ui.open_create_group_editor();
                self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
                CommandEffect::focus_and_frame(focus)
            }
            TabGroupCommand::OpenContextMenu { group_id, x, y } => {
                let focus = self
                    .workspace_ui
                    .open_group_context_menu(group_id, (x as f32, y as f32));
                CommandEffect::focus_and_frame(focus)
            }
            TabGroupCommand::OpenEditEditor(gid) => {
                let target = gid.or_else(|| self.workspace_ui.active_tab_group_id());
                if let Some(focus) =
                    target.and_then(|id| self.workspace_ui.open_edit_group_editor(id))
                {
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                    return CommandEffect::focus_and_frame(focus);
                }
                if from_palette {
                    self.workspace_ui.report_palette_result(
                        request.command,
                        Err("Active tab is not in a tab group"),
                    );
                }
                CommandEffect::default()
            }
            TabGroupCommand::ToggleCollapse(gid) => {
                self.dispatch_target_group_action(gid, request, from_palette, |this, id| {
                    let group = this.workspace_ui.group_snapshot(id)?;
                    Some(GroupActionDto::SetCollapsed {
                        group_id: GroupIdDto(id.0),
                        collapsed: !group.collapsed,
                    })
                })
            }
            TabGroupCommand::TogglePersistent(gid) => {
                self.dispatch_target_group_action(gid, request, from_palette, |this, id| {
                    let group = this.workspace_ui.group_snapshot(id)?;
                    Some(GroupActionDto::SetPersistent {
                        group_id: GroupIdDto(id.0),
                        persistent: !group.persistent,
                    })
                })
            }
            TabGroupCommand::Delete(gid) => {
                self.dispatch_target_group_action(gid, request, from_palette, |_, id| {
                    Some(GroupActionDto::Delete {
                        group_id: GroupIdDto(id.0),
                    })
                })
            }
            TabGroupCommand::MoveTab {
                tab_id,
                group_id,
                index,
            } => {
                self.ipc
                    .send(&ClientMessage::GroupAction(GroupActionDto::MoveTab {
                        tab_id: harbor_ipc::protocol::TabIdDto(tab_id.0),
                        group_id: group_id.map(|id| GroupIdDto(id.0)),
                        index,
                    }));
                CommandEffect::frame()
            }
            TabGroupCommand::CreateFromTabs {
                dragged_tab,
                target_tab,
            } => {
                self.ipc.send(&ClientMessage::GroupAction(
                    GroupActionDto::CreateFromTabs {
                        dragged_tab: harbor_ipc::protocol::TabIdDto(dragged_tab.0),
                        target_tab: harbor_ipc::protocol::TabIdDto(target_tab.0),
                    },
                ));
                CommandEffect::frame()
            }
            TabGroupCommand::CommitEditor => {
                if let CommandSource::Popup { generation } = request.source
                    && let Some(submission) =
                        self.workspace_ui.take_group_editor_submission(generation)
                {
                    self.ipc.send(&ClientMessage::GroupAction(
                        convert::group_editor_submission_to_dto(submission),
                    ));
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                CommandEffect::default()
            }
            TabGroupCommand::ClosePopup => {
                if let CommandSource::Popup { generation } = request.source
                    && self.workspace_ui.close_group_popup(generation)
                {
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                CommandEffect::default()
            }
        }
    }

    fn dispatch_target_group_action(
        &mut self,
        gid: Option<harbor_app::tab_manager::TabGroupId>,
        request: AppCommandRequest,
        from_palette: bool,
        build_action: impl FnOnce(&Self, harbor_app::tab_manager::TabGroupId) -> Option<GroupActionDto>,
    ) -> CommandEffect {
        if let CommandSource::Popup { generation } = request.source {
            self.workspace_ui.close_group_popup(generation);
        }
        if let Some(id) = gid.or_else(|| self.workspace_ui.active_tab_group_id())
            && let Some(action) = build_action(self, id)
        {
            self.ipc.send(&ClientMessage::GroupAction(action));
            self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
            return CommandEffect::frame();
        }
        if from_palette {
            self.workspace_ui
                .report_palette_result(request.command, Err("Active tab is not in a tab group"));
        }
        CommandEffect::default()
    }

    fn dispatch_copy_command(&self, command: AppCommand, from_palette: bool) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            return CommandEffect::default();
        };
        let has_sel = self
            .panes
            .get(&sid)
            .is_some_and(|p| p.remote.has_selection());
        if has_sel {
            self.ipc.send(&ClientMessage::SessionAction {
                session_id: sid,
                action: SessionActionDto::CopySelection,
            });
            self.complete_palette(command, from_palette, CommandCompletion::Applied);
        } else if command == AppCommand::CopyOrInterrupt {
            self.ipc.send(&ClientMessage::TerminalInput {
                session_id: sid,
                event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                    TerminalKey::Character('c'),
                    TerminalModifiers {
                        ctrl: true,
                        ..Default::default()
                    },
                )),
            });
        } else {
            self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
        }
        CommandEffect::default()
    }

    fn dispatch_confirmation_command(&mut self, request: AppCommandRequest) -> CommandEffect {
        let CommandSource::Popup { generation } = request.source else {
            return CommandEffect::default();
        };
        let confirmed = matches!(request.command, AppCommand::ConfirmConfirmation);
        if let Some((ui_gen, server_gen)) = self.pending_update_confirmation
            && ui_gen == generation
        {
            self.pending_update_confirmation = None;
            self.workspace_ui.close_confirmation(generation);
            self.ipc.send(&ClientMessage::RespondUpdateConfirmation {
                generation: server_gen,
                confirmed,
            });
            return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
        }
        if let Some((sid, raw_text, from_palette)) =
            self.paste.confirmation.take_if_matching(generation)
        {
            self.workspace_ui.close_confirmation(generation);
            if confirmed {
                self.ipc.send(&ClientMessage::PasteText {
                    session_id: sid,
                    text: raw_text,
                });
            }
            self.complete_palette(
                AppCommand::Paste,
                from_palette,
                if confirmed {
                    CommandCompletion::Applied
                } else {
                    CommandCompletion::Unchanged
                },
            );
            return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
        }
        CommandEffect::default()
    }

    fn dispatch_session_action(
        &self,
        command: AppCommand,
        from_palette: bool,
        action: SessionActionDto,
        complete_palette: bool,
        restore_focus_on_palette: bool,
    ) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            return CommandEffect::default();
        };
        self.ipc.send(&ClientMessage::SessionAction {
            session_id: sid,
            action,
        });
        if complete_palette {
            self.complete_palette(command, from_palette, CommandCompletion::Applied);
        }
        if restore_focus_on_palette && from_palette {
            return CommandEffect {
                focus: Some(self.workspace_ui.terminal_focus()),
                ..CommandEffect::default()
            };
        }
        CommandEffect::default()
    }

    fn dispatch_zoom_command(
        &mut self,
        command: AppCommand,
        from_palette: bool,
        action: FontZoomAction,
    ) -> CommandEffect {
        let changed = self.panes.apply_font_zoom(action);
        self.complete_palette(
            command,
            from_palette,
            if changed {
                CommandCompletion::Applied
            } else {
                CommandCompletion::Unchanged
            },
        );
        CommandEffect {
            focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
            invalidate_external: changed,
            request_frame: changed,
            ..CommandEffect::default()
        }
    }

    fn handle_paste_command(&mut self, from_palette: bool, command: AppCommand) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            return CommandEffect::default();
        };
        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(_) => {
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                return CommandEffect::default();
            }
        };
        if let Ok(text) = clipboard.get_text()
            && !text.is_empty()
        {
            let modes = self
                .panes
                .get(&sid)
                .map(|p| p.remote.input_modes())
                .unwrap_or_default();
            return match PasteDisposition::decide(modes, &text) {
                PasteDisposition::SendDirect => {
                    self.ipc.send(&ClientMessage::PasteText {
                        session_id: sid,
                        text,
                    });
                    self.complete_palette(command, from_palette, CommandCompletion::Applied);
                    CommandEffect::default()
                }
                PasteDisposition::Confirm { raw_text } => {
                    let preview_lines: Vec<String> = raw_text
                        .lines()
                        .map(harbor_terminal::ext::safe_preview_line)
                        .collect();
                    let preview = preview_lines.join("\n");
                    let req = harbor_app::confirmation::ConfirmationRequest::paste(
                        raw_text.lines().count(),
                        preview,
                    );
                    let (generation, focus) = self.workspace_ui.open_confirmation(req);
                    self.paste
                        .confirmation
                        .open(generation, sid, raw_text, from_palette);
                    CommandEffect::focus_and_frame(focus)
                }
            };
        }

        if !self.paste.image_path {
            self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
            return CommandEffect::default();
        }
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(_) => {
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                return CommandEffect::default();
            }
        };
        match decide_clipboard_image_paste(
            self.paste.image_path,
            self.panes.is_remote_ssh_session(sid),
            &self.paste.clipboard_images_dir,
            image.width,
            image.height,
            &image.bytes,
            std::time::SystemTime::now(),
        ) {
            ClipboardImagePasteOutcome::Inject(path) => {
                self.ipc.send(&ClientMessage::PasteImagePath {
                    session_id: sid,
                    path: path.to_string_lossy().into_owned(),
                });
                self.complete_palette(command, from_palette, CommandCompletion::Applied);
                CommandEffect::default()
            }
            ClipboardImagePasteOutcome::Notice(message) => {
                self.workspace_ui.publish_configuration_notice(
                    harbor_app::notifications::ConfigurationNoticeSource::Operation,
                    Some(message),
                );
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                CommandEffect::frame()
            }
            ClipboardImagePasteOutcome::Unchanged => {
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                CommandEffect::default()
            }
        }
    }

    fn spawn_diagnostics_export(&self, host: &WinitWindowHost) {
        let adapter = host.shared_gpu().adapter_info();
        let log_dir = crate::diagnostics::active_log_dir();
        let config_diagnostics = self.config_diagnostics_snapshot();
        let gpu = crate::diagnostics::DiagnosticGpuSummary {
            initialized: true,
            adapter_name: Some(adapter.name),
            backend: Some(format!("{:?}", adapter.backend)),
            device_type: Some(format!("{:?}", adapter.device_type)),
        };
        let proxy = self.ipc.event_proxy().clone();
        let endpoint = self.ipc.endpoint().clone();
        let _ = std::thread::Builder::new()
            .name("harbor-diagnostics-export".into())
            .spawn(move || {
                let input = crate::diagnostics::DiagnosticBundleInput::for_running_app(
                    &endpoint,
                    log_dir,
                    config_diagnostics,
                    gpu,
                );
                let outcome = crate::diagnostics::export_diagnostic_bundle(&input);
                let _ = proxy.send_event(AppEvent::DiagnosticsExported(outcome));
            });
    }

    fn admit_action(&self, request: AppCommandRequest) -> Option<AppActionAdmission> {
        if !self.workspace_ui.popup_request_is_current(request) {
            return None;
        }
        if !self.workspace_ui.active_popup_admits(request) {
            return None;
        }
        let blocked = self.is_confirmation_blocked();
        let palette = matches!(request.source, CommandSource::Palette { .. });
        // Guard the atomic paste-confirmation gate even if no ConfirmationOverlayState
        // popup is currently mounted; when mounted, `admits_command` already enforces it.
        if blocked && !palette && !self.workspace_ui.confirmation_is_open() {
            return None;
        }
        if palette {
            let profile = self.workspace_ui.palette_profile_intent(request);
            let tabs_state = self.workspace_ui.tabs.state.read().clone();
            if let Err(reason) = self.workspace_ui.take_palette_request_with(
                request,
                &tabs_state.snapshots,
                tabs_state.active_bridge.as_ref(),
                |id| self.panes.is_session_live(id),
                blocked,
            ) {
                return Some(AppActionAdmission::Rejected {
                    request,
                    reason,
                    restore_terminal_focus: !self.workspace_ui.popup_is_open() && !blocked,
                });
            }
            if request.command == AppCommand::LaunchProfile && profile.is_none() {
                return Some(AppActionAdmission::Rejected {
                    request,
                    reason: "Profile selection expired",
                    restore_terminal_focus: !self.workspace_ui.popup_is_open(),
                });
            }
            return Some(AppActionAdmission::Execute {
                request,
                clear_palette_focus: true,
                profile,
            });
        }
        Some(AppActionAdmission::Execute {
            request,
            clear_palette_focus: false,
            profile: None,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ClipboardImagePasteOutcome {
    Inject(std::path::PathBuf),
    Notice(String),
    Unchanged,
}

fn decide_clipboard_image_paste(
    enabled: bool,
    is_remote_ssh: bool,
    dir: &std::path::Path,
    width: usize,
    height: usize,
    rgba: &[u8],
    now: std::time::SystemTime,
) -> ClipboardImagePasteOutcome {
    if !enabled {
        return ClipboardImagePasteOutcome::Unchanged;
    }
    if is_remote_ssh {
        return ClipboardImagePasteOutcome::Notice(
            "Remote SSH sessions do not support clipboard image upload or path injection."
                .to_owned(),
        );
    }
    let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else {
        return ClipboardImagePasteOutcome::Notice(format!(
            "Clipboard image paste failed: {}",
            crate::clipboard_image::ClipboardImageError::InvalidDimensions
        ));
    };
    match crate::clipboard_image::save_rgba_png(dir, w, h, rgba, now) {
        Ok(path) => ClipboardImagePasteOutcome::Inject(path),
        Err(err) => {
            ClipboardImagePasteOutcome::Notice(format!("Clipboard image paste failed: {err}"))
        }
    }
}

#[cfg(test)]
mod clipboard_image_paste_tests {
    use super::*;

    #[test]
    fn disabled_and_ssh_refuse_without_writing_temp_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("clipboard-images");
        let rgba = vec![255u8; 4 * 2 * 2];
        let now = std::time::SystemTime::now();

        assert_eq!(
            decide_clipboard_image_paste(false, false, &dir, 2, 2, &rgba, now),
            ClipboardImagePasteOutcome::Unchanged
        );
        assert!(!dir.exists());

        match decide_clipboard_image_paste(true, true, &dir, 2, 2, &rgba, now) {
            ClipboardImagePasteOutcome::Notice(msg) => {
                assert!(msg.contains("Remote SSH"));
            }
            other => panic!("expected SSH notice, got {other:?}"),
        }
        assert!(!dir.exists(), "SSH refusal must happen before writing PNG");

        match decide_clipboard_image_paste(true, false, &dir, 2, 2, &rgba, now) {
            ClipboardImagePasteOutcome::Inject(path) => {
                assert!(path.exists());
                let long_dir = crate::temp_store::to_long_path(dir.clone());
                assert!(
                    path.starts_with(&long_dir),
                    "expected {path:?} to start with {long_dir:?}"
                );
            }
            other => panic!("expected inject outcome, got {other:?}"),
        }
    }

    #[test]
    fn invalid_image_reports_non_leaky_notice() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secret-dir-sentinel");
        let now = std::time::SystemTime::now();
        match decide_clipboard_image_paste(true, false, &dir, 2, 2, &[0u8; 4], now) {
            ClipboardImagePasteOutcome::Notice(msg) => {
                assert!(!msg.contains("secret-dir-sentinel"));
            }
            other => panic!("expected notice, got {other:?}"),
        }
        assert!(!dir.exists());
    }
}
