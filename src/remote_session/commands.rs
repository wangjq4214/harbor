//! Application command admission and IPC/host dispatch for `RemoteSessionCoordinator`.

use harbor_app::command::{
    AppCommand, AppCommandRequest, CommandCompletion, CommandSource, PaneCommand, TabGroupCommand,
};
use harbor_app::profiles::ProfileLaunchIntent;
use harbor_app::tab_manager::SessionId;
use harbor_app::tab_view::TabCommand;
use harbor_app::workspace::GroupEditorSubmission;
use harbor_ipc::protocol::{
    ClientMessage, GroupActionDto, GroupIdDto, PaneActionDto, PaneDirectionDto, PaneIdDto,
    ScrollActionDto, SearchOptionsDto, SearchScopeDto, SearchStepDto, SessionIdDto, SplitBranchDto,
    TabActionDto, TabIdDto,
};
use harbor_terminal::{
    PasteDisposition, TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};
use harbor_widget::FocusHandle;
use harbor_widget::effects::{ControlFlowEffect, ExternalInvalidation};
use harbor_widget::winit::WinitWindowHost;
use winit::event_loop::ActiveEventLoop;

use super::RemoteSessionCoordinator;
use super::pane_registry::FontZoomAction;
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

/// Declarative host side effects returned by pure/IPC command handlers.
#[derive(Default)]
struct CommandEffect {
    focus: Option<FocusHandle>,
    invalidate_external: bool,
    request_frame: bool,
}

impl CommandEffect {
    fn frame() -> Self {
        Self {
            request_frame: true,
            ..Self::default()
        }
    }

    fn focus_and_frame(focus: FocusHandle) -> Self {
        Self {
            focus: Some(focus),
            request_frame: true,
            ..Self::default()
        }
    }

    fn apply(self, host: &mut WinitWindowHost, wait: &mut Option<ControlFlowEffect>) {
        if self.invalidate_external {
            merge_wait(
                wait,
                host.invalidate_external(ExternalInvalidation::new()).wait,
            );
        }
        if let Some(focus) = self.focus {
            merge_wait(wait, host.request_focus(&focus).wait);
        }
        if self.request_frame {
            merge_wait(wait, host.request_frame().wait);
        }
    }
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
            let path = path
                .into_iter()
                .map(|is_second| {
                    if is_second {
                        SplitBranchDto::Second
                    } else {
                        SplitBranchDto::First
                    }
                })
                .collect();
            self.ipc
                .send(&ClientMessage::PaneAction(PaneActionDto::SetSplitRatio {
                    path,
                    ratio,
                }));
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
                    self.workspace_ui
                        .report_palette_result(request.command, Ok(()));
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
            AppCommand::PageUp
            | AppCommand::PageDown
            | AppCommand::ScrollToTop
            | AppCommand::ScrollToBottom => self.dispatch_scroll_command(request.command),
            AppCommand::PreviousPrompt | AppCommand::NextPrompt | AppCommand::CopyCommandOutput => {
                self.dispatch_shell_integration_command(request.command, from_palette)
            }
            AppCommand::ZoomIn | AppCommand::ZoomOut | AppCommand::ZoomReset => {
                self.dispatch_zoom_command(request.command, from_palette)
            }
            AppCommand::ClearScrollback => {
                if let Some(sid) = self.panes.active_session_id() {
                    self.ipc
                        .send(&ClientMessage::ClearScrollback { session_id: sid });
                    if from_palette {
                        self.workspace_ui.report_palette_completion(
                            request.command,
                            Ok(CommandCompletion::Applied),
                        );
                        return CommandEffect {
                            focus: Some(self.workspace_ui.terminal_focus()),
                            ..CommandEffect::default()
                        };
                    }
                }
                CommandEffect::default()
            }
            AppCommand::ResetTerminal => {
                let Some(sid) = self.panes.active_session_id() else {
                    return CommandEffect::default();
                };
                self.panes.clear_highlight_spans(&sid);
                self.workspace_ui.close_search();
                self.ipc
                    .send(&ClientMessage::ResetTerminal { session_id: sid });
                if from_palette {
                    self.workspace_ui
                        .report_palette_completion(request.command, Ok(CommandCompletion::Applied));
                }
                CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
            }
            AppCommand::NextAttentionPane => {
                self.ipc.send(&ClientMessage::NextAttentionPane);
                if from_palette {
                    self.workspace_ui
                        .report_palette_completion(request.command, Ok(CommandCompletion::Applied));
                }
                CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
            }
            AppCommand::SearchOpen => {
                let Some(sid) = self.panes.active_session_id() else {
                    return CommandEffect::default();
                };
                self.workspace_ui.open_search(SessionId(sid.0));
                CommandEffect::focus_and_frame(self.workspace_ui.search_focus())
            }
            AppCommand::SearchClose => {
                if let Some(sid) = self.panes.active_session_id() {
                    self.panes.clear_highlight_spans(&sid);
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
            AppCommand::SearchChanged => {
                if let Some((_, query)) = self.workspace_ui.search_query()
                    && let Some(sid) = self.panes.active_session_id()
                {
                    self.ipc.send(&ClientMessage::SearchQuery {
                        session_id: sid,
                        query: Some(query),
                        options: SearchOptionsDto::default(),
                        scope: SearchScopeDto::default(),
                        step: None,
                    });
                }
                CommandEffect::default()
            }
            AppCommand::SearchNext | AppCommand::SearchPrevious => {
                if let Some((_, query)) = self.workspace_ui.search_query()
                    && let Some(sid) = self.panes.active_session_id()
                {
                    let step = if request.command == AppCommand::SearchNext {
                        SearchStepDto::Next
                    } else {
                        SearchStepDto::Previous
                    };
                    self.ipc.send(&ClientMessage::SearchQuery {
                        session_id: sid,
                        query: Some(query),
                        options: SearchOptionsDto::default(),
                        scope: SearchScopeDto::default(),
                        step: Some(step),
                    });
                }
                CommandEffect::default()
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
                let focus = if from_palette {
                    self.workspace_ui
                        .report_palette_completion(request.command, Ok(CommandCompletion::Applied));
                    Some(self.workspace_ui.terminal_focus())
                } else {
                    None
                };
                CommandEffect {
                    focus,
                    invalidate_external: false,
                    request_frame: true,
                }
            }
            AppCommand::DismissNotification(revision) => {
                self.workspace_ui.dismiss_notification(revision);
                CommandEffect::frame()
            }
            AppCommand::SaveCurrentSession => {
                if let Some(sid) = self.panes.active_session_id() {
                    self.ipc
                        .send(&ClientMessage::CaptureQuickSave { session_id: sid });
                    if from_palette {
                        self.workspace_ui.report_palette_completion(
                            request.command,
                            Ok(CommandCompletion::Applied),
                        );
                    }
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
            AppCommand::CancelSplit(_) | AppCommand::RestartServer | AppCommand::ExitHarbor => {
                CommandEffect::default()
            }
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
        let action = match cmd {
            TabCommand::New => TabActionDto::New,
            TabCommand::NewInGroup(gid) => TabActionDto::NewInGroup(GroupIdDto(gid.0)),
            TabCommand::Close(id) => TabActionDto::Close(TabIdDto(id.0)),
            TabCommand::CloseActive => TabActionDto::CloseActive,
            TabCommand::Activate(id) => TabActionDto::Activate(TabIdDto(id.0)),
            TabCommand::Next => TabActionDto::Next,
            TabCommand::Previous => TabActionDto::Previous,
            TabCommand::Numeric(idx) => TabActionDto::Numeric(idx.get()),
        };
        self.ipc.send(&ClientMessage::TabAction(action));
        if from_palette {
            self.workspace_ui
                .report_palette_result(request.command, Ok(()));
        }
        CommandEffect::default()
    }

    fn dispatch_pane_command(
        &mut self,
        cmd: PaneCommand,
        command: AppCommand,
        from_palette: bool,
    ) -> CommandEffect {
        match cmd {
            PaneCommand::SplitHorizontal | PaneCommand::SplitVertical | PaneCommand::Close => {
                let action = match cmd {
                    PaneCommand::SplitHorizontal => PaneActionDto::SplitHorizontal,
                    PaneCommand::SplitVertical => PaneActionDto::SplitVertical,
                    PaneCommand::Close => PaneActionDto::Close,
                    _ => unreachable!(),
                };
                self.ipc.send(&ClientMessage::PaneAction(action));
                if from_palette {
                    self.workspace_ui.report_palette_result(command, Ok(()));
                }
                CommandEffect::default()
            }
            PaneCommand::Next => {
                self.ipc
                    .send(&ClientMessage::PaneAction(PaneActionDto::Next));
                CommandEffect::default()
            }
            PaneCommand::Previous => {
                self.ipc
                    .send(&ClientMessage::PaneAction(PaneActionDto::Previous));
                CommandEffect::default()
            }
            PaneCommand::Maximize => {
                self.ipc
                    .send(&ClientMessage::PaneAction(PaneActionDto::Maximize));
                CommandEffect::default()
            }
            PaneCommand::Focus(binding) => {
                self.ipc
                    .send(&ClientMessage::PaneAction(PaneActionDto::Focus(PaneIdDto(
                        binding.pane.0,
                    ))));
                CommandEffect::default()
            }
            PaneCommand::FocusLeft
            | PaneCommand::FocusRight
            | PaneCommand::FocusUp
            | PaneCommand::FocusDown
            | PaneCommand::ResizeLeft
            | PaneCommand::ResizeRight
            | PaneCommand::ResizeUp
            | PaneCommand::ResizeDown => {
                let action = match cmd {
                    PaneCommand::FocusLeft => PaneActionDto::FocusDirection(PaneDirectionDto::Left),
                    PaneCommand::FocusRight => {
                        PaneActionDto::FocusDirection(PaneDirectionDto::Right)
                    }
                    PaneCommand::FocusUp => PaneActionDto::FocusDirection(PaneDirectionDto::Up),
                    PaneCommand::FocusDown => PaneActionDto::FocusDirection(PaneDirectionDto::Down),
                    PaneCommand::ResizeLeft => {
                        PaneActionDto::ResizeDirection(PaneDirectionDto::Left)
                    }
                    PaneCommand::ResizeRight => {
                        PaneActionDto::ResizeDirection(PaneDirectionDto::Right)
                    }
                    PaneCommand::ResizeUp => PaneActionDto::ResizeDirection(PaneDirectionDto::Up),
                    PaneCommand::ResizeDown => {
                        PaneActionDto::ResizeDirection(PaneDirectionDto::Down)
                    }
                    _ => unreachable!(),
                };
                self.ipc.send(&ClientMessage::PaneAction(action));
                if from_palette {
                    self.workspace_ui.report_palette_result(command, Ok(()));
                    return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
                }
                CommandEffect::default()
            }
            PaneCommand::ToggleBroadcastInput => {
                self.ipc.send(&ClientMessage::PaneAction(
                    PaneActionDto::ToggleBroadcastInput,
                ));
                if from_palette {
                    self.workspace_ui.report_palette_result(command, Ok(()));
                }
                CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus())
            }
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
                if from_palette {
                    self.workspace_ui
                        .report_palette_result(request.command, Ok(()));
                }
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
                    if from_palette {
                        self.workspace_ui
                            .report_palette_result(request.command, Ok(()));
                    }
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
                        tab_id: TabIdDto(tab_id.0),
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
                        dragged_tab: TabIdDto(dragged_tab.0),
                        target_tab: TabIdDto(target_tab.0),
                    },
                ));
                CommandEffect::frame()
            }
            TabGroupCommand::CommitEditor => {
                if let CommandSource::Popup { generation } = request.source
                    && let Some(submission) =
                        self.workspace_ui.take_group_editor_submission(generation)
                {
                    let action = match submission {
                        GroupEditorSubmission::Create {
                            name,
                            default_directory,
                            persistent,
                        } => GroupActionDto::Create {
                            name,
                            default_directory,
                            persistent,
                        },
                        GroupEditorSubmission::Update {
                            group_id,
                            name,
                            default_directory,
                        } => GroupActionDto::Update {
                            group_id: GroupIdDto(group_id.0),
                            name,
                            default_directory,
                        },
                    };
                    self.ipc.send(&ClientMessage::GroupAction(action));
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
            if from_palette {
                self.workspace_ui
                    .report_palette_result(request.command, Ok(()));
            }
            return CommandEffect::frame();
        }
        if from_palette {
            self.workspace_ui
                .report_palette_result(request.command, Err("Active tab is not in a tab group"));
        }
        CommandEffect::default()
    }

    fn dispatch_copy_command(&self, command: AppCommand, from_palette: bool) -> CommandEffect {
        let Some(sid) = self.panes.active_session_id() else {
            return CommandEffect::default();
        };
        let has_sel = self
            .panes
            .get(&sid)
            .is_some_and(|p| p.remote.has_selection());
        if has_sel {
            self.ipc
                .send(&ClientMessage::CopySelection { session_id: sid });
            if from_palette {
                self.workspace_ui
                    .report_palette_completion(command, Ok(CommandCompletion::Applied));
            }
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
        } else if from_palette {
            self.workspace_ui
                .report_palette_completion(command, Ok(CommandCompletion::Unchanged));
        }
        CommandEffect::default()
    }

    fn dispatch_confirmation_command(&mut self, request: AppCommandRequest) -> CommandEffect {
        let CommandSource::Popup { generation } = request.source else {
            return CommandEffect::default();
        };
        let confirmed = matches!(request.command, AppCommand::ConfirmConfirmation);
        if let Some((sid, raw_text, from_palette)) =
            self.paste_confirmation.take_if_matching(generation)
        {
            self.workspace_ui.close_confirmation(generation);
            if confirmed {
                self.ipc.send(&ClientMessage::PasteText {
                    session_id: sid,
                    text: raw_text,
                });
            }
            if from_palette {
                self.workspace_ui.report_palette_completion(
                    AppCommand::Paste,
                    Ok(if confirmed {
                        CommandCompletion::Applied
                    } else {
                        CommandCompletion::Unchanged
                    }),
                );
            }
            return CommandEffect::focus_and_frame(self.workspace_ui.terminal_focus());
        }
        CommandEffect::default()
    }

    fn dispatch_scroll_command(&self, command: AppCommand) -> CommandEffect {
        if let Some(sid) = self.panes.active_session_id() {
            let action = match command {
                AppCommand::PageUp => ScrollActionDto::PageUp,
                AppCommand::PageDown => ScrollActionDto::PageDown,
                AppCommand::ScrollToTop => ScrollActionDto::Top,
                AppCommand::ScrollToBottom => ScrollActionDto::Bottom,
                _ => unreachable!(),
            };
            self.ipc.send(&ClientMessage::ScrollAction {
                session_id: sid,
                action,
            });
        }
        CommandEffect::default()
    }

    fn dispatch_shell_integration_command(
        &self,
        command: AppCommand,
        from_palette: bool,
    ) -> CommandEffect {
        if let Some(sid) = self.panes.active_session_id() {
            let msg = match command {
                AppCommand::PreviousPrompt => ClientMessage::PreviousPrompt { session_id: sid },
                AppCommand::NextPrompt => ClientMessage::NextPrompt { session_id: sid },
                AppCommand::CopyCommandOutput => {
                    ClientMessage::CopyCommandOutput { session_id: sid }
                }
                _ => unreachable!(),
            };
            self.ipc.send(&msg);
            if from_palette {
                self.workspace_ui.report_palette_result(command, Ok(()));
            }
        }
        CommandEffect::default()
    }

    fn dispatch_zoom_command(&mut self, command: AppCommand, from_palette: bool) -> CommandEffect {
        let action = match command {
            AppCommand::ZoomIn => FontZoomAction::In,
            AppCommand::ZoomOut => FontZoomAction::Out,
            AppCommand::ZoomReset => FontZoomAction::Reset,
            _ => unreachable!(),
        };
        let changed = self.panes.apply_font_zoom(action);
        let focus = if from_palette {
            self.workspace_ui.report_palette_completion(
                command,
                Ok(if changed {
                    CommandCompletion::Applied
                } else {
                    CommandCompletion::Unchanged
                }),
            );
            Some(self.workspace_ui.terminal_focus())
        } else {
            None
        };
        CommandEffect {
            focus,
            invalidate_external: changed,
            request_frame: changed,
        }
    }

    fn handle_paste_command(&mut self, from_palette: bool, command: AppCommand) -> CommandEffect {
        let Some(sid) = self.panes.active_session_id() else {
            return CommandEffect::default();
        };
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
            Ok(text) => {
                let modes = self
                    .panes
                    .get(&sid)
                    .map(|p| p.remote.input_modes())
                    .unwrap_or_default();
                match PasteDisposition::decide(modes, &text) {
                    PasteDisposition::SendDirect => {
                        self.ipc.send(&ClientMessage::PasteText {
                            session_id: sid,
                            text,
                        });
                        if from_palette {
                            self.workspace_ui
                                .report_palette_completion(command, Ok(CommandCompletion::Applied));
                        }
                        CommandEffect::default()
                    }
                    PasteDisposition::Confirm { raw_text } => {
                        let preview_lines: Vec<String> = raw_text
                            .lines()
                            .map(harbor_terminal::safe_preview_line)
                            .collect();
                        let preview = preview_lines.join("\n");
                        let req = harbor_app::confirmation::ConfirmationRequest::paste(
                            raw_text.lines().count(),
                            preview,
                        );
                        let (generation, focus) = self.workspace_ui.open_confirmation(req);
                        self.paste_confirmation
                            .open(generation, sid, raw_text, from_palette);
                        CommandEffect::focus_and_frame(focus)
                    }
                }
            }
            Err(_) => {
                if from_palette {
                    self.workspace_ui
                        .report_palette_completion(command, Ok(CommandCompletion::Unchanged));
                }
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
        let _ = std::thread::Builder::new()
            .name("harbor-diagnostics-export".into())
            .spawn(move || {
                let mut input = crate::diagnostics::DiagnosticBundleInput::headless(None);
                input.log_dir = log_dir;
                input.config_diagnostics = config_diagnostics;
                input.gpu = gpu;
                let outcome = crate::diagnostics::export_diagnostic_bundle(&input);
                let _ = proxy.send_event(AppEvent::DiagnosticsExported(outcome));
            });
    }

    fn admit_action(&self, request: AppCommandRequest) -> Option<AppActionAdmission> {
        if !self.workspace_ui.popup_request_is_current(request) {
            return None;
        }
        let blocked =
            self.paste_confirmation.is_blocked() || self.workspace_ui.confirmation_is_open();
        let palette = matches!(request.source, CommandSource::Palette { .. });
        let is_confirmation = matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::ConfirmConfirmation | AppCommand::CancelConfirmation
            );
        if is_confirmation {
            return Some(AppActionAdmission::Execute {
                request,
                clear_palette_focus: false,
                profile: None,
            });
        }
        if blocked && !palette {
            return None;
        }
        if self.workspace_ui.quick_save_is_open()
            && !matches!(
                request.command,
                AppCommand::AdvanceQuickSave
                    | AppCommand::EditQuickSave
                    | AppCommand::CancelQuickSave
                    | AppCommand::CommitQuickSave
            )
        {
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
