//! Application command admission and IPC/host dispatch for `RemoteSessionCoordinator`.

use std::time::Instant;

use harbor_app::ProfileLaunchIntent;
use harbor_app::command::{
    AppCommand, AppCommandRequest, CommandCompletion, CommandSource, ConfirmationCommand,
    CopyModeCommand, PaneCommand, QuickSaveCommand, QuickSelectCommand, ResumeCommand,
    TabGroupCommand,
};
use harbor_app::tab_model::SessionId;
use harbor_app::tab_rail::view::TabCommand;
use harbor_ipc::protocol::{
    ClientMessage, GroupActionDto, GroupIdDto, LogicalSizeDto, ScratchpadActionDto,
    ScrollActionDto, SearchStepDto, SessionActionDto, SessionIdDto, TabActionDto, TabIdDto,
    UpdateChannelDto,
};
use harbor_terminal::input::{
    TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::winit::WinitWindowHost;
use winit::event_loop::ActiveEventLoop;

use super::admission::AppActionAdmission;
use super::convert;
use super::pane_registry::FontZoomAction;
use super::{HostEffects as CommandEffect, RemoteSessionCoordinator};
use crate::effects::merge_wait;

/// Application-visible result of draining one FIFO tab action batch.
#[derive(Debug, Default)]
pub(crate) struct TabDrainOutcome {
    pub(crate) wait: Option<ControlFlowEffect>,
    pub(crate) close_window: bool,
}

impl RemoteSessionCoordinator {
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
            if !self.workspace_ui.quick_select_is_open() {
                self.panes.clear_all_quick_select_overlays();
            }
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
            AppCommand::Confirmation(_) => self.dispatch_confirmation_command(request),
            AppCommand::ResumeSessions | AppCommand::Resume(_) => {
                self.dispatch_resume_command(request, from_palette)
            }
            AppCommand::PageUp
            | AppCommand::PageDown
            | AppCommand::ScrollToTop
            | AppCommand::ScrollToBottom
            | AppCommand::PreviousPrompt
            | AppCommand::NextPrompt
            | AppCommand::PreviousFailedCommand
            | AppCommand::NextFailedCommand
            | AppCommand::CopyCommandOutput
            | AppCommand::OpenOutputInEditor
            | AppCommand::ClearScrollback => {
                let spec = simple_session_action(request.command).expect("matched session action");
                self.dispatch_session_action(request.command, from_palette, spec)
            }
            AppCommand::ZoomIn => {
                self.dispatch_zoom_command(request.command, from_palette, FontZoomAction::In)
            }
            AppCommand::ZoomOut => {
                self.dispatch_zoom_command(request.command, from_palette, FontZoomAction::Out)
            }
            AppCommand::ZoomReset => {
                self.dispatch_zoom_command(request.command, from_palette, FontZoomAction::Reset)
            }
            AppCommand::ResetTerminal => {
                let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
                    return CommandEffect::default();
                };
                let target = self.active_search_target();
                self.cancel_search(target);
                let focus = self.target_focus_handle(target);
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
            AppCommand::QuickSelectOpen => self.handle_quick_select_open(from_palette),
            AppCommand::QuickSelect(QuickSelectCommand::Key { ch, paste }) => {
                self.handle_quick_select_key(request.source, ch, paste)
            }
            AppCommand::QuickSelect(QuickSelectCommand::Backspace) => {
                self.handle_quick_select_backspace(request.source)
            }
            AppCommand::QuickSelect(QuickSelectCommand::Cancel) => {
                self.handle_quick_select_cancel(request.source)
            }
            AppCommand::CopyModeOpen => self.handle_copy_mode_open(from_palette),
            AppCommand::CopyMode(CopyModeCommand::Key(key)) => {
                self.handle_copy_mode_key(request.source, key)
            }
            AppCommand::CopyMode(CopyModeCommand::Exit) => {
                self.handle_copy_mode_exit(request.source)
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
            AppCommand::SaveCurrentSession | AppCommand::QuickSave(_) => {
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
                    self.cancel_search(super::SearchTarget::Scratchpad);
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
                self.cancel_search(super::SearchTarget::Scratchpad);
                if self.workspace_ui.scratchpad().minimize(Instant::now()) {
                    CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
                } else {
                    CommandEffect::default()
                }
            }
            AppCommand::PromoteScratchpadToTab | AppCommand::CloseScratchpad => {
                if self.workspace_ui.scratchpad().has_live_session() {
                    self.cancel_search(super::SearchTarget::Scratchpad);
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
            AppCommand::Resume(ResumeCommand::ResumeRecord(record_id)) => {
                self.ipc.send(&ClientMessage::ResumeRecord { record_id });
                CommandEffect::default()
            }
            AppCommand::Resume(ResumeCommand::ResumeAll) => {
                self.ipc.send(&ClientMessage::ResumeAllRecords);
                CommandEffect::default()
            }
            AppCommand::Resume(ResumeCommand::DiscardRecord(record_id)) => {
                self.ipc
                    .send(&ClientMessage::DiscardResumeRecord { record_id });
                CommandEffect::default()
            }
            AppCommand::Resume(ResumeCommand::DiscardAll) => {
                self.ipc.send(&ClientMessage::DiscardAllResumeRecords);
                CommandEffect::default()
            }
            AppCommand::Resume(ResumeCommand::Close) => {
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
        let target = self.active_search_target();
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
            AppCommand::SearchClose => {
                self.cancel_search(target);
                CommandEffect::focus_and_frame(self.target_focus_handle(target))
            }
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
                    self.search.mark_pending_navigation();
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
                        harbor_app::overlay::notifications::ConfigurationNoticeSource::QuickSave,
                        Some("No current session".into()),
                    );
                    CommandEffect::frame()
                }
            }
            AppCommand::QuickSave(QuickSaveCommand::Advance) => self
                .workspace_ui
                .navigate_quick_save(request)
                .map(CommandEffect::focus_and_frame)
                .unwrap_or_default(),
            AppCommand::QuickSave(QuickSaveCommand::Edit) => {
                if let Some(focus) = self.workspace_ui.navigate_quick_save(request) {
                    self.ipc.send(&ClientMessage::RefreshQuickSaveBaseline);
                    CommandEffect::focus_and_frame(focus)
                } else {
                    CommandEffect::default()
                }
            }
            AppCommand::QuickSave(QuickSaveCommand::Commit) => {
                if let Some(sub) = self.workspace_ui.take_quick_save_submission(request) {
                    self.ipc.send(&ClientMessage::CommitQuickSave {
                        generation: sub.generation,
                        profile: sub.profile,
                    });
                }
                CommandEffect::default()
            }
            AppCommand::QuickSave(QuickSaveCommand::Cancel) => {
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

    fn open_close_pinned_confirmation(
        &mut self,
        tab: &harbor_app::tab_model::TabSnapshot,
        from_palette: bool,
        command: AppCommand,
    ) -> CommandEffect {
        let req = harbor_app::overlay::confirmation::ConfirmationRequest::close_pinned_tab(
            &tab.title,
            tab.pane_count,
        );
        let (generation, focus) = self.workspace_ui.open_confirmation(req);
        self.confirmation.open_close_pinned_tab(
            generation,
            TabIdDto(tab.id.0),
            from_palette,
            command,
        );
        CommandEffect::focus_and_frame(focus)
    }

    fn dispatch_tab_command(
        &mut self,
        cmd: TabCommand,
        request: AppCommandRequest,
        from_palette: bool,
    ) -> CommandEffect {
        if let CommandSource::Popup { generation } = request.source
            && !matches!(cmd, TabCommand::CommitRename)
        {
            self.workspace_ui.close_group_popup(generation);
            self.workspace_ui.close_tab_popup(generation);
        }
        match cmd {
            TabCommand::OpenContextMenu { tab_id, x, y } => {
                let focus = self
                    .workspace_ui
                    .open_tab_context_menu(tab_id, (x as f32, y as f32));
                return CommandEffect::focus_and_frame(focus);
            }
            TabCommand::OpenRename(tab_id) => {
                let target = tab_id.or_else(|| {
                    self.workspace_ui
                        .active_tab_snapshot()
                        .map(|snapshot| snapshot.id)
                });
                if let Some(focus) = target.and_then(|id| self.workspace_ui.open_tab_rename(id)) {
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                    return CommandEffect::focus_and_frame(focus);
                }
                if from_palette {
                    self.workspace_ui
                        .report_palette_result(request.command, Err("No active tab"));
                }
                return CommandEffect::default();
            }
            TabCommand::CommitRename => {
                let CommandSource::Popup { generation } = request.source else {
                    return CommandEffect::default();
                };
                if let Some((tab_id, title)) =
                    self.workspace_ui.take_tab_rename_submission(generation)
                {
                    self.ipc
                        .send(&ClientMessage::TabAction(TabActionDto::SetTitle {
                            tab_id: TabIdDto(tab_id.0),
                            title,
                        }));
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                return CommandEffect::default();
            }
            TabCommand::ClearName(tab_id) => {
                let target = tab_id.or_else(|| {
                    self.workspace_ui
                        .active_tab_snapshot()
                        .map(|snapshot| snapshot.id)
                });
                if let Some(id) = target {
                    self.ipc
                        .send(&ClientMessage::TabAction(TabActionDto::SetTitle {
                            tab_id: TabIdDto(id.0),
                            title: None,
                        }));
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                return CommandEffect::default();
            }
            TabCommand::SetColorTag { tab_id, color_tag } => {
                let target = tab_id.or_else(|| {
                    self.workspace_ui
                        .active_tab_snapshot()
                        .map(|snapshot| snapshot.id)
                });
                if let Some(id) = target {
                    self.ipc
                        .send(&ClientMessage::TabAction(TabActionDto::SetColorTag {
                            tab_id: TabIdDto(id.0),
                            color_tag: color_tag.map(convert::tab_color_tag_to_dto),
                        }));
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                return CommandEffect::default();
            }
            TabCommand::TogglePin(tab_id) => {
                let target = tab_id
                    .and_then(|id| self.workspace_ui.tab_snapshot(id))
                    .or_else(|| self.workspace_ui.active_tab_snapshot());
                if let Some(tab) = target {
                    self.ipc
                        .send(&ClientMessage::TabAction(TabActionDto::SetPinned {
                            tab_id: TabIdDto(tab.id.0),
                            pinned: !tab.pinned,
                        }));
                    self.complete_palette(
                        request.command,
                        from_palette,
                        CommandCompletion::Applied,
                    );
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                return CommandEffect::default();
            }
            TabCommand::ClosePopup => {
                return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
            }
            TabCommand::Close(id) => {
                if let Some(tab) = self.workspace_ui.tab_snapshot(id)
                    && tab.pinned
                {
                    return self.open_close_pinned_confirmation(
                        &tab,
                        from_palette,
                        request.command,
                    );
                }
            }
            TabCommand::CloseActive => {
                if let Some(tab) = self.workspace_ui.active_tab_snapshot()
                    && tab.pinned
                {
                    return self.open_close_pinned_confirmation(
                        &tab,
                        from_palette,
                        request.command,
                    );
                }
            }
            TabCommand::New
            | TabCommand::NewInGroup(_)
            | TabCommand::Activate(_)
            | TabCommand::Next
            | TabCommand::Previous
            | TabCommand::Numeric(_) => {}
        }
        if let Some(dto) = convert::tab_command_to_dto(cmd) {
            self.ipc.send(&ClientMessage::TabAction(dto));
            self.complete_palette(request.command, from_palette, CommandCompletion::Applied);
        }
        CommandEffect::default()
    }

    fn dispatch_pane_command(
        &mut self,
        cmd: PaneCommand,
        command: AppCommand,
        from_palette: bool,
    ) -> CommandEffect {
        if matches!(cmd, PaneCommand::Close | PaneCommand::ClosePane(_))
            && let Some(tab) = self.workspace_ui.active_tab_snapshot()
            && tab.pinned
            && tab.pane_count <= 1
        {
            return self.open_close_pinned_confirmation(&tab, from_palette, command);
        }
        let always_focus_and_frame = matches!(
            cmd,
            PaneCommand::ToggleBroadcastInput | PaneCommand::Restart | PaneCommand::RestartPane(_)
        );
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
            TabGroupCommand::SetColorTag {
                group_id,
                color_tag,
            } => self.dispatch_target_group_action(group_id, request, from_palette, |_, id| {
                Some(GroupActionDto::SetColorTag {
                    group_id: GroupIdDto(id.0),
                    color_tag: color_tag.map(convert::tab_color_tag_to_dto),
                })
            }),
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
            TabGroupCommand::MoveGroup { group_id, index } => {
                self.ipc
                    .send(&ClientMessage::GroupAction(GroupActionDto::MoveGroup {
                        group_id: GroupIdDto(group_id.0),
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
        gid: Option<harbor_app::tab_model::TabGroupId>,
        request: AppCommandRequest,
        from_palette: bool,
        build_action: impl FnOnce(&Self, harbor_app::tab_model::TabGroupId) -> Option<GroupActionDto>,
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
        let has_sel = self.panes.has_selection(&sid);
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
        let Some(pending) = self.confirmation.take_if_matching(generation) else {
            return CommandEffect::default();
        };
        let confirmed = matches!(
            request.command,
            AppCommand::Confirmation(ConfirmationCommand::Confirm)
        );
        self.workspace_ui.close_confirmation(generation);
        match pending {
            super::PendingConfirmation::Update {
                server_generation, ..
            } => {
                self.ipc.send(&ClientMessage::RespondUpdateConfirmation {
                    generation: server_generation,
                    confirmed,
                });
            }
            super::PendingConfirmation::Paste {
                session_id,
                raw_text,
                from_palette,
                ..
            } => {
                if confirmed {
                    self.ipc.send(&ClientMessage::PasteText {
                        session_id,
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
            }
            super::PendingConfirmation::ClosePinnedTab {
                tab_id,
                from_palette,
                command,
                ..
            } => {
                if confirmed {
                    self.ipc
                        .send(&ClientMessage::TabAction(TabActionDto::ForceClose(tab_id)));
                }
                self.complete_palette(
                    command,
                    from_palette,
                    if confirmed {
                        CommandCompletion::Applied
                    } else {
                        CommandCompletion::Unchanged
                    },
                );
            }
        }
        CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
    }

    fn dispatch_session_action(
        &self,
        command: AppCommand,
        from_palette: bool,
        spec: SessionActionSpec,
    ) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            return CommandEffect::default();
        };
        self.ipc.send(&ClientMessage::SessionAction {
            session_id: sid,
            action: spec.action,
        });
        if spec.complete_palette {
            self.complete_palette(command, from_palette, CommandCompletion::Applied);
        }
        if spec.restore_focus_on_palette && from_palette {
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
}

struct SessionActionSpec {
    action: SessionActionDto,
    complete_palette: bool,
    restore_focus_on_palette: bool,
}

fn simple_session_action(command: AppCommand) -> Option<SessionActionSpec> {
    let (action, complete_palette, restore_focus_on_palette) = match command {
        AppCommand::PageUp => (
            SessionActionDto::Scroll(ScrollActionDto::PageUp),
            false,
            false,
        ),
        AppCommand::PageDown => (
            SessionActionDto::Scroll(ScrollActionDto::PageDown),
            false,
            false,
        ),
        AppCommand::ScrollToTop => (SessionActionDto::Scroll(ScrollActionDto::Top), false, false),
        AppCommand::ScrollToBottom => (
            SessionActionDto::Scroll(ScrollActionDto::Bottom),
            false,
            false,
        ),
        AppCommand::PreviousPrompt => (SessionActionDto::PreviousPrompt, true, false),
        AppCommand::NextPrompt => (SessionActionDto::NextPrompt, true, false),
        AppCommand::PreviousFailedCommand => (SessionActionDto::PreviousFailedCommand, true, false),
        AppCommand::NextFailedCommand => (SessionActionDto::NextFailedCommand, true, false),
        AppCommand::CopyCommandOutput => (SessionActionDto::CopyCommandOutput, true, false),
        AppCommand::OpenOutputInEditor => (SessionActionDto::OpenOutputInEditor, true, true),
        AppCommand::ClearScrollback => (SessionActionDto::ClearScrollback, true, true),
        _ => return None,
    };
    Some(SessionActionSpec {
        action,
        complete_palette,
        restore_focus_on_palette,
    })
}
