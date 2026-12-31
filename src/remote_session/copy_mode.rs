//! Client-side Vi / Copy mode modal coordination over server-authoritative IPC.

use harbor_app::command::{AppCommand, CommandCompletion, CommandSource};
use harbor_app::tab_model::SessionId;
use harbor_ipc::protocol::{ClientMessage, CopyModeActionDto, SessionActionDto, SessionIdDto};
use harbor_terminal::ext::CopyModeKey;
use harbor_terminal::snapshot::CopyModeProjection;

use super::{HostEffects as CommandEffect, RemoteSessionCoordinator};

pub(super) enum CopyModeSync {
    Unchanged,
    Updated,
    Closed,
}

impl RemoteSessionCoordinator {
    pub(super) fn handle_copy_mode_open(&mut self, from_palette: bool) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            self.complete_palette(
                AppCommand::CopyModeOpen,
                from_palette,
                CommandCompletion::Unchanged,
            );
            return CommandEffect::default();
        };
        let Some((snap, pane_rect, existing_cm)) = self.panes.copy_mode_capture(sid) else {
            self.complete_palette(
                AppCommand::CopyModeOpen,
                from_palette,
                CommandCompletion::Unchanged,
            );
            return CommandEffect {
                focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
                ..CommandEffect::default()
            };
        };
        if snap.is_alt || snap.rows == 0 || snap.cols == 0 {
            self.complete_palette(
                AppCommand::CopyModeOpen,
                from_palette,
                CommandCompletion::Unchanged,
            );
            return CommandEffect {
                focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
                ..CommandEffect::default()
            };
        }

        let initial = existing_cm.unwrap_or_else(|| {
            let total_lines = snap.scroll_count.saturating_add(snap.rows).max(1);
            let top_idx = snap.scroll_count.saturating_sub(snap.view_offset);
            let cursor_row = if snap.view_offset == 0 {
                snap.cursor_y.min(snap.rows.saturating_sub(1))
            } else {
                snap.rows.saturating_sub(1)
            };
            let cursor_col = if snap.view_offset == 0 {
                snap.cursor_x.min(snap.cols.saturating_sub(1))
            } else {
                0
            };
            CopyModeProjection {
                visual: None,
                cursor_col,
                cursor_row,
                pending_count: None,
                pending_operator: None,
                cursor_line_1based: top_idx.saturating_add(cursor_row).saturating_add(1),
                total_lines,
            }
        });

        let (_generation, focus) =
            self.workspace_ui
                .open_copy_mode(SessionId(sid.0), pane_rect, initial);
        self.ipc.send(&ClientMessage::SessionAction {
            session_id: sid,
            action: SessionActionDto::CopyMode(CopyModeActionDto::Enter),
        });
        self.complete_palette(
            AppCommand::CopyModeOpen,
            from_palette,
            CommandCompletion::Applied,
        );
        CommandEffect {
            focus: Some(focus),
            request_frame: true,
            ..CommandEffect::default()
        }
    }

    pub(super) fn handle_copy_mode_key(
        &mut self,
        source: CommandSource,
        key: CopyModeKey,
    ) -> CommandEffect {
        let CommandSource::Popup { generation } = source else {
            return CommandEffect::default();
        };
        if self.workspace_ui.copy_mode_generation() != Some(generation) {
            return CommandEffect::default();
        }
        let Some(sid) = self.workspace_ui.copy_mode_session() else {
            return CommandEffect::default();
        };
        self.ipc.send(&ClientMessage::SessionAction {
            session_id: SessionIdDto(sid.0),
            action: SessionActionDto::CopyMode(CopyModeActionDto::Key(key.into())),
        });
        CommandEffect::default()
    }

    pub(super) fn handle_copy_mode_exit(&mut self, source: CommandSource) -> CommandEffect {
        let sid = self.workspace_ui.copy_mode_session();
        let closed = match source {
            CommandSource::Popup { generation } => self.workspace_ui.close_copy_mode(generation),
            _ => self.workspace_ui.close_active_copy_mode(),
        };
        if closed && let Some(sid) = sid {
            self.ipc.send(&ClientMessage::SessionAction {
                session_id: SessionIdDto(sid.0),
                action: SessionActionDto::CopyMode(CopyModeActionDto::Exit),
            });
        }
        CommandEffect {
            focus: Some(self.workspace_ui.terminal_focus()),
            invalidate_external: closed,
            request_frame: closed,
            ..CommandEffect::default()
        }
    }

    pub(super) fn sync_copy_mode_after_update(&mut self, session_id: SessionIdDto) -> CopyModeSync {
        let Some(open_sid) = self.workspace_ui.copy_mode_session() else {
            return CopyModeSync::Unchanged;
        };
        if SessionIdDto(open_sid.0) != session_id {
            return CopyModeSync::Unchanged;
        }
        let Some((snap, pane_rect, cm)) = self.panes.copy_mode_capture(session_id) else {
            return if self.workspace_ui.close_active_copy_mode() {
                CopyModeSync::Closed
            } else {
                CopyModeSync::Unchanged
            };
        };
        if let Some(projection) = cm {
            let changed = self
                .workspace_ui
                .update_copy_mode(open_sid, projection, Some(pane_rect));
            if changed {
                CopyModeSync::Updated
            } else {
                CopyModeSync::Unchanged
            }
        } else if snap.is_alt || self.workspace_ui.copy_mode_server_confirmed() {
            if self.workspace_ui.close_active_copy_mode() {
                CopyModeSync::Closed
            } else {
                CopyModeSync::Unchanged
            }
        } else {
            CopyModeSync::Unchanged
        }
    }

    pub(super) fn clear_copy_mode(&mut self) -> bool {
        let sid = self.workspace_ui.copy_mode_session();
        let closed = self.workspace_ui.close_active_copy_mode();
        if closed && let Some(sid) = sid {
            self.ipc.send(&ClientMessage::SessionAction {
                session_id: SessionIdDto(sid.0),
                action: SessionActionDto::CopyMode(CopyModeActionDto::Exit),
            });
        }
        closed
    }

    pub(super) fn reconcile_copy_mode_state(&mut self) -> bool {
        let Some(open_sid) = self.workspace_ui.copy_mode_session() else {
            return false;
        };
        let target = self.panes.target_terminal_session_id(&self.workspace_ui);
        if target != Some(SessionIdDto(open_sid.0)) {
            return self.clear_copy_mode();
        }
        false
    }
}
