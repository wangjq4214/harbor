//! Application command admission and IPC/host dispatch for `RemoteSessionCoordinator`.

use std::sync::atomic::Ordering;

use harbor_app::command::{
    AppCommand, AppCommandRequest, CommandCompletion, CommandSource, PaneCommand, TabGroupCommand,
};
use harbor_app::tab_manager::SessionId;
use harbor_app::tab_view::TabCommand;
use harbor_app::workspace::GroupEditorSubmission;
use harbor_ipc::protocol::{
    ClientMessage, GroupActionDto, GroupIdDto, PaneActionDto, PaneDirectionDto, ScrollActionDto,
    SearchStepDto, SessionIdDto, SplitBranchDto, TabActionDto, TabIdDto,
};
use harbor_terminal::{
    PasteDisposition, TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};
use harbor_widget::winit::WinitWindowHost;
use winit::event_loop::ActiveEventLoop;

use super::RemoteSessionCoordinator;
use super::pane_registry::FontZoomAction;
use crate::effects::merge_wait;
use crate::event::AppEvent;
use crate::window_helpers::{AppActionAdmission, TabDrainOutcome};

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
                match self.restart_server_and_reattach(host) {
                    Ok(()) => {
                        merge_wait(
                            &mut result.wait,
                            host.invalidate_external(
                                harbor_widget::effects::ExternalInvalidation::new(),
                            )
                            .wait,
                        );
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                    Err(err) => {
                        self.workspace_ui
                            .set_disconnected(Some(format!("Restart failed: {err:#}")));
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.disconnect_focus())
                                .wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                continue;
            }
            if matches!(request.command, AppCommand::ExitHarbor) {
                result.close_window = true;
                break;
            }

            if self.workspace_ui.is_disconnected() {
                continue;
            }

            let mut iter = std::iter::once(request);
            let Some(admission) = self.admit_action(&mut iter) else {
                continue;
            };
            let (request, from_palette, profile) = match admission {
                AppActionAdmission::Rejected {
                    request,
                    reason,
                    restore_terminal_focus,
                } => {
                    self.workspace_ui.report_palette_result(
                        request.command,
                        Err(&format!("Rejected: {reason}")),
                    );
                    if restore_terminal_focus {
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                    }
                    merge_wait(&mut result.wait, host.request_frame().wait);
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
                    (request, clear_palette_focus, profile)
                }
            };

            match request.command {
                AppCommand::Tab(cmd) => {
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
                }
                AppCommand::Pane(cmd) => match cmd {
                    PaneCommand::SplitHorizontal
                    | PaneCommand::SplitVertical
                    | PaneCommand::Close => {
                        let action = match cmd {
                            PaneCommand::SplitHorizontal => PaneActionDto::SplitHorizontal,
                            PaneCommand::SplitVertical => PaneActionDto::SplitVertical,
                            PaneCommand::Close => PaneActionDto::Close,
                            _ => unreachable!(),
                        };
                        self.ipc.send(&ClientMessage::PaneAction(action));
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                    }
                    PaneCommand::Next => {
                        self.ipc
                            .send(&ClientMessage::PaneAction(PaneActionDto::Next));
                    }
                    PaneCommand::Previous => {
                        self.ipc
                            .send(&ClientMessage::PaneAction(PaneActionDto::Previous));
                    }
                    PaneCommand::Maximize => {
                        self.ipc
                            .send(&ClientMessage::PaneAction(PaneActionDto::Maximize));
                    }
                    PaneCommand::Focus(_) => {}
                    PaneCommand::FocusLeft
                    | PaneCommand::FocusRight
                    | PaneCommand::FocusUp
                    | PaneCommand::FocusDown
                    | PaneCommand::ResizeLeft
                    | PaneCommand::ResizeRight
                    | PaneCommand::ResizeUp
                    | PaneCommand::ResizeDown => {
                        let action = match cmd {
                            PaneCommand::FocusLeft => {
                                PaneActionDto::FocusDirection(PaneDirectionDto::Left)
                            }
                            PaneCommand::FocusRight => {
                                PaneActionDto::FocusDirection(PaneDirectionDto::Right)
                            }
                            PaneCommand::FocusUp => {
                                PaneActionDto::FocusDirection(PaneDirectionDto::Up)
                            }
                            PaneCommand::FocusDown => {
                                PaneActionDto::FocusDirection(PaneDirectionDto::Down)
                            }
                            PaneCommand::ResizeLeft => {
                                PaneActionDto::ResizeDirection(PaneDirectionDto::Left)
                            }
                            PaneCommand::ResizeRight => {
                                PaneActionDto::ResizeDirection(PaneDirectionDto::Right)
                            }
                            PaneCommand::ResizeUp => {
                                PaneActionDto::ResizeDirection(PaneDirectionDto::Up)
                            }
                            PaneCommand::ResizeDown => {
                                PaneActionDto::ResizeDirection(PaneDirectionDto::Down)
                            }
                            _ => unreachable!(),
                        };
                        self.ipc.send(&ClientMessage::PaneAction(action));
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                            merge_wait(
                                &mut result.wait,
                                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                            );
                            merge_wait(&mut result.wait, host.request_frame().wait);
                        }
                    }
                    PaneCommand::ToggleBroadcastInput => {
                        self.ipc.send(&ClientMessage::PaneAction(
                            PaneActionDto::ToggleBroadcastInput,
                        ));
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                },
                AppCommand::Group(cmd) => match cmd {
                    TabGroupCommand::OpenCreateEditor => {
                        let focus = self.workspace_ui.open_create_group_editor();
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                    }
                    TabGroupCommand::OpenContextMenu { group_id, x, y } => {
                        let focus = self
                            .workspace_ui
                            .open_group_context_menu(group_id, (x as f32, y as f32));
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                    TabGroupCommand::OpenEditEditor(gid) => {
                        let target = gid.or_else(|| self.workspace_ui.active_tab_group_id());
                        if let Some(focus) =
                            target.and_then(|id| self.workspace_ui.open_edit_group_editor(id))
                        {
                            merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                            merge_wait(&mut result.wait, host.request_frame().wait);
                            if from_palette {
                                self.workspace_ui
                                    .report_palette_result(request.command, Ok(()));
                            }
                        } else if from_palette {
                            self.workspace_ui.report_palette_result(
                                request.command,
                                Err("Active tab is not in a tab group"),
                            );
                        }
                    }
                    TabGroupCommand::ToggleCollapse(gid) => {
                        if let CommandSource::Popup { generation } = request.source {
                            self.workspace_ui.close_group_popup(generation);
                        }
                        if let Some(id) = gid.or_else(|| self.workspace_ui.active_tab_group_id())
                            && let Some(group) = self.workspace_ui.group_snapshot(id)
                        {
                            self.ipc.send(&ClientMessage::GroupAction(
                                GroupActionDto::SetCollapsed {
                                    group_id: GroupIdDto(id.0),
                                    collapsed: !group.collapsed,
                                },
                            ));
                            merge_wait(&mut result.wait, host.request_frame().wait);
                            if from_palette {
                                self.workspace_ui
                                    .report_palette_result(request.command, Ok(()));
                            }
                        } else if from_palette {
                            self.workspace_ui.report_palette_result(
                                request.command,
                                Err("Active tab is not in a tab group"),
                            );
                        }
                    }
                    TabGroupCommand::TogglePersistent(gid) => {
                        if let CommandSource::Popup { generation } = request.source {
                            self.workspace_ui.close_group_popup(generation);
                        }
                        if let Some(id) = gid.or_else(|| self.workspace_ui.active_tab_group_id())
                            && let Some(group) = self.workspace_ui.group_snapshot(id)
                        {
                            self.ipc.send(&ClientMessage::GroupAction(
                                GroupActionDto::SetPersistent {
                                    group_id: GroupIdDto(id.0),
                                    persistent: !group.persistent,
                                },
                            ));
                            merge_wait(&mut result.wait, host.request_frame().wait);
                            if from_palette {
                                self.workspace_ui
                                    .report_palette_result(request.command, Ok(()));
                            }
                        } else if from_palette {
                            self.workspace_ui.report_palette_result(
                                request.command,
                                Err("Active tab is not in a tab group"),
                            );
                        }
                    }
                    TabGroupCommand::Delete(gid) => {
                        if let CommandSource::Popup { generation } = request.source {
                            self.workspace_ui.close_group_popup(generation);
                        }
                        if let Some(id) = gid.or_else(|| self.workspace_ui.active_tab_group_id()) {
                            self.ipc
                                .send(&ClientMessage::GroupAction(GroupActionDto::Delete {
                                    group_id: GroupIdDto(id.0),
                                }));
                            merge_wait(&mut result.wait, host.request_frame().wait);
                            if from_palette {
                                self.workspace_ui
                                    .report_palette_result(request.command, Ok(()));
                            }
                        } else if from_palette {
                            self.workspace_ui.report_palette_result(
                                request.command,
                                Err("Active tab is not in a tab group"),
                            );
                        }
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
                        merge_wait(&mut result.wait, host.request_frame().wait);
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
                        merge_wait(&mut result.wait, host.request_frame().wait);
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
                            merge_wait(
                                &mut result.wait,
                                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                            );
                            merge_wait(&mut result.wait, host.request_frame().wait);
                        }
                    }
                    TabGroupCommand::ClosePopup => {
                        if let CommandSource::Popup { generation } = request.source
                            && self.workspace_ui.close_group_popup(generation)
                        {
                            merge_wait(
                                &mut result.wait,
                                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                            );
                            merge_wait(&mut result.wait, host.request_frame().wait);
                        }
                    }
                },
                AppCommand::OpenCommandPalette => {
                    let focus = self.workspace_ui.open_palette();
                    merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                }
                AppCommand::OpenProfileChooser => {
                    let focus = self.workspace_ui.open_profile_chooser();
                    merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                }
                AppCommand::BackToCommands(generation) => {
                    if let Some(focus) = self.workspace_ui.back_to_commands(generation) {
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                    }
                }
                AppCommand::CloseCommandPalette(generation) => {
                    if self.workspace_ui.close_palette(generation) {
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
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
                }
                AppCommand::Copy | AppCommand::CopyOrInterrupt => {
                    if let Some(sid) = self.panes.active_session_id() {
                        let has_sel = self
                            .panes
                            .get(&sid)
                            .is_some_and(|p| p.remote.has_selection());
                        if has_sel {
                            self.ipc
                                .send(&ClientMessage::CopySelection { session_id: sid });
                            if from_palette {
                                self.workspace_ui.report_palette_completion(
                                    request.command,
                                    Ok(CommandCompletion::Applied),
                                );
                            }
                        } else if request.command == AppCommand::CopyOrInterrupt {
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
                            self.workspace_ui.report_palette_completion(
                                request.command,
                                Ok(CommandCompletion::Unchanged),
                            );
                        }
                    }
                }
                AppCommand::Paste => {
                    self.handle_paste_command(from_palette, request.command, host, &mut result);
                }
                AppCommand::ConfirmConfirmation | AppCommand::CancelConfirmation => {
                    let CommandSource::Popup { generation } = request.source else {
                        continue;
                    };
                    let confirmed = matches!(request.command, AppCommand::ConfirmConfirmation);
                    if let Some((pending_gen, sid, raw_text, from_palette)) =
                        self.pending_paste.take()
                    {
                        if pending_gen == generation {
                            self.workspace_ui.close_confirmation(generation);
                            self.input_gate.store(false, Ordering::Release);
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
                            merge_wait(
                                &mut result.wait,
                                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                            );
                            merge_wait(&mut result.wait, host.request_frame().wait);
                        } else {
                            self.pending_paste = Some((pending_gen, sid, raw_text, from_palette));
                        }
                    }
                }
                AppCommand::PageUp
                | AppCommand::PageDown
                | AppCommand::ScrollToTop
                | AppCommand::ScrollToBottom => {
                    if let Some(sid) = self.panes.active_session_id() {
                        let action = match request.command {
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
                }
                AppCommand::PreviousPrompt
                | AppCommand::NextPrompt
                | AppCommand::CopyCommandOutput => {
                    if let Some(sid) = self.panes.active_session_id() {
                        let msg = match request.command {
                            AppCommand::PreviousPrompt => {
                                ClientMessage::PreviousPrompt { session_id: sid }
                            }
                            AppCommand::NextPrompt => ClientMessage::NextPrompt { session_id: sid },
                            AppCommand::CopyCommandOutput => {
                                ClientMessage::CopyCommandOutput { session_id: sid }
                            }
                            _ => unreachable!(),
                        };
                        self.ipc.send(&msg);
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                    }
                }
                AppCommand::ZoomIn | AppCommand::ZoomOut | AppCommand::ZoomReset => {
                    let action = match request.command {
                        AppCommand::ZoomIn => FontZoomAction::In,
                        AppCommand::ZoomOut => FontZoomAction::Out,
                        AppCommand::ZoomReset => FontZoomAction::Reset,
                        _ => unreachable!(),
                    };
                    let changed = self.panes.apply_font_zoom(action);
                    if from_palette {
                        self.workspace_ui.report_palette_completion(
                            request.command,
                            Ok(if changed {
                                CommandCompletion::Applied
                            } else {
                                CommandCompletion::Unchanged
                            }),
                        );
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                    }
                    if changed {
                        merge_wait(
                            &mut result.wait,
                            host.invalidate_external(
                                harbor_widget::effects::ExternalInvalidation::new(),
                            )
                            .wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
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
                            merge_wait(
                                &mut result.wait,
                                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                            );
                        }
                    }
                }
                AppCommand::ResetTerminal => {
                    if let Some(sid) = self.panes.active_session_id() {
                        self.panes.clear_highlight_spans(&sid);
                        self.workspace_ui.close_search();
                        self.ipc
                            .send(&ClientMessage::ResetTerminal { session_id: sid });
                        if from_palette {
                            self.workspace_ui.report_palette_completion(
                                request.command,
                                Ok(CommandCompletion::Applied),
                            );
                        }
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::SearchOpen => {
                    if let Some(sid) = self.panes.active_session_id() {
                        self.workspace_ui.open_search(SessionId(sid.0));
                        let focus = self.workspace_ui.search_focus();
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::SearchClose => {
                    if let Some(sid) = self.panes.active_session_id() {
                        self.panes.clear_highlight_spans(&sid);
                        self.ipc.send(&ClientMessage::SearchQuery {
                            session_id: sid,
                            query: None,
                            step: None,
                        });
                    }
                    self.workspace_ui.close_search();
                    merge_wait(
                        &mut result.wait,
                        host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                    );
                    merge_wait(&mut result.wait, host.request_frame().wait);
                }
                AppCommand::SearchChanged => {
                    if let Some((_, query)) = self.workspace_ui.search_query()
                        && let Some(sid) = self.panes.active_session_id()
                    {
                        self.ipc.send(&ClientMessage::SearchQuery {
                            session_id: sid,
                            query: Some(query),
                            step: None,
                        });
                    }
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
                            step: Some(step),
                        });
                    }
                }
                AppCommand::ReloadConfiguration => {
                    self.ipc.send(&ClientMessage::ReloadConfiguration);
                }
                AppCommand::ExportDiagnostics => {
                    self.spawn_diagnostics_export(host);
                    merge_wait(&mut result.wait, host.request_frame().wait);
                }
                AppCommand::Appearance(cmd) => {
                    self.workspace_ui.apply_appearance_command(cmd);
                    if from_palette {
                        self.workspace_ui.report_palette_completion(
                            request.command,
                            Ok(CommandCompletion::Applied),
                        );
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                    }
                    merge_wait(&mut result.wait, host.request_frame().wait);
                }
                AppCommand::DismissNotification(revision) => {
                    self.workspace_ui.dismiss_notification(revision);
                    merge_wait(&mut result.wait, host.request_frame().wait);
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
                    } else {
                        self.workspace_ui.publish_configuration_notice(
                            harbor_app::notifications::ConfigurationNoticeSource::QuickSave,
                            Some("No current session".into()),
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::AdvanceQuickSave => {
                    if let Some(focus) = self.workspace_ui.navigate_quick_save(request) {
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::EditQuickSave => {
                    if let Some(focus) = self.workspace_ui.navigate_quick_save(request) {
                        self.ipc.send(&ClientMessage::RefreshQuickSaveBaseline);
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::CommitQuickSave => {
                    if let Some(sub) = self.workspace_ui.take_quick_save_submission(request) {
                        self.ipc.send(&ClientMessage::CommitQuickSave {
                            generation: sub.generation,
                            profile: sub.profile,
                        });
                    }
                }
                AppCommand::CancelQuickSave => {
                    if self.workspace_ui.cancel_quick_save(request) {
                        self.ipc.send(&ClientMessage::CancelQuickSave);
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::CancelSplit(_) | AppCommand::RestartServer | AppCommand::ExitHarbor => {
                }
            }

            if event_loop.exiting() {
                result.close_window = true;
                break;
            }
        }
        if !self.workspace_ui.is_disconnected() {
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
        result
    }

    fn handle_paste_command(
        &mut self,
        from_palette: bool,
        command: AppCommand,
        host: &mut WinitWindowHost,
        result: &mut TabDrainOutcome,
    ) {
        let Some(sid) = self.panes.active_session_id() else {
            return;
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
                        self.input_gate.store(true, Ordering::Release);
                        self.pending_paste = Some((generation, sid, raw_text, from_palette));
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
            }
            Err(_) => {
                if from_palette {
                    self.workspace_ui
                        .report_palette_completion(command, Ok(CommandCompletion::Unchanged));
                }
            }
        }
    }

    fn spawn_diagnostics_export(&self, host: &WinitWindowHost) {
        let adapter = host.shared_gpu().adapter_info();
        let (config_path, _) = harbor_config::load_with_path();
        let mut input = crate::diagnostics::DiagnosticBundleInput {
            log_dir: crate::diagnostics::active_log_dir(),
            output_parent: None,
            config_path,
            portable: harbor_config::is_portable_mode(),
            config_diagnostics: self.config_diagnostics_snapshot(),
            gpu: crate::diagnostics::DiagnosticGpuSummary {
                initialized: true,
                adapter_name: Some(adapter.name),
                backend: Some(format!("{:?}", adapter.backend)),
                device_type: Some(format!("{:?}", adapter.device_type)),
            },
            server: crate::diagnostics::DiagnosticServerSummary::default(),
            windows_build: {
                let build = crate::backdrop::os_build();
                (build > 0).then_some(build)
            },
            conpty_dir: std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join("conpty"))),
            tail_cap_bytes: crate::diagnostics::DEFAULT_BUNDLE_TAIL_BYTES,
        };
        let proxy = self.ipc.event_proxy().clone();
        let _ = std::thread::Builder::new()
            .name("harbor-diagnostics-export".into())
            .spawn(move || {
                input.server = crate::diagnostics::probe_server_status();
                let outcome = crate::diagnostics::export_diagnostic_bundle(&input);
                let _ = proxy.send_event(AppEvent::DiagnosticsExported(outcome));
            });
    }

    fn admit_action(
        &self,
        actions: &mut impl Iterator<Item = AppCommandRequest>,
    ) -> Option<AppActionAdmission> {
        let request = actions.next()?;
        if !self.workspace_ui.popup_request_is_current(request) {
            return None;
        }
        let blocked =
            self.input_gate.load(Ordering::Acquire) || self.workspace_ui.confirmation_is_open();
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
