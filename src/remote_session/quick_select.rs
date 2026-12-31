//! Client-side Quick Select capture, copy/paste execution, and auto-exit cleanup.

use harbor_app::command::{AppCommand, CommandCompletion, CommandSource};
use harbor_app::overlay::notifications::ConfigurationNoticeSource;
use harbor_app::overlay::quick_select::{QuickSelectBadge, QuickSelectResolution};
use harbor_app::tab_model::SessionId;
use harbor_ipc::protocol::{ClientMessage, SessionIdDto};
use harbor_terminal::ext::{extract_quick_select_matches, hint_cells_for_match};
use harbor_terminal::read_model::CellSpan;

use super::{HostEffects as CommandEffect, RemoteSessionCoordinator};

impl RemoteSessionCoordinator {
    pub(super) fn handle_quick_select_open(&mut self, from_palette: bool) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            self.complete_palette(
                AppCommand::QuickSelectOpen,
                from_palette,
                CommandCompletion::Unchanged,
            );
            return CommandEffect::default();
        };
        let Some((snap, pane_rect, sticky_rows)) = self.panes.quick_select_capture(sid) else {
            self.complete_palette(
                AppCommand::QuickSelectOpen,
                from_palette,
                CommandCompletion::Unchanged,
            );
            return CommandEffect {
                focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
                ..CommandEffect::default()
            };
        };

        let matches = extract_quick_select_matches(&snap, sticky_rows);
        if matches.is_empty() {
            self.workspace_ui.publish_configuration_notice(
                ConfigurationNoticeSource::Operation,
                Some("No Quick Select matches in visible viewport".to_owned()),
            );
            self.complete_palette(
                AppCommand::QuickSelectOpen,
                from_palette,
                CommandCompletion::Unchanged,
            );
            return CommandEffect {
                focus: from_palette.then(|| self.workspace_ui.terminal_focus()),
                request_frame: true,
                ..CommandEffect::default()
            };
        }

        let mut badges = Vec::with_capacity(matches.len());
        let mut spans = Vec::new();
        let mut cells = Vec::new();
        for item in matches {
            if item.spans.is_empty() {
                continue;
            }
            cells.extend(hint_cells_for_match(&item.spans, &item.label, 0));
            for s in &item.spans {
                spans.push(CellSpan {
                    row: s.row,
                    start_col: s.start_col,
                    end_col: s.end_col,
                });
            }
            badges.push(QuickSelectBadge {
                label: item.label,
                text: item.text,
                spans: item.spans,
            });
        }

        self.panes.clear_all_quick_select_overlays();
        self.panes.set_quick_select_overlay(sid, spans, cells);
        let (_generation, focus) =
            self.workspace_ui
                .open_quick_select(SessionId(sid.0), pane_rect, badges);
        self.complete_palette(
            AppCommand::QuickSelectOpen,
            from_palette,
            CommandCompletion::Applied,
        );
        CommandEffect {
            focus: Some(focus),
            invalidate_external: true,
            request_frame: true,
            ..CommandEffect::default()
        }
    }

    pub(super) fn handle_quick_select_key(
        &mut self,
        source: CommandSource,
        ch: char,
        paste: bool,
    ) -> CommandEffect {
        let CommandSource::Popup { generation } = source else {
            return CommandEffect::default();
        };
        let Some((resolution, sid, remaining_spans, remaining_cells)) = self
            .workspace_ui
            .update_quick_select(generation, |overlay| {
                let resolution = overlay.apply_key(ch, paste);
                let sid = overlay.session_id();
                let remaining_spans = overlay.remaining_cell_spans();
                let remaining_cells = overlay.remaining_hint_cells();
                (resolution, sid, remaining_spans, remaining_cells)
            })
        else {
            return CommandEffect::default();
        };

        match resolution {
            QuickSelectResolution::Ignored => CommandEffect::default(),
            QuickSelectResolution::Narrowed => {
                self.panes.set_quick_select_overlay(
                    SessionIdDto(sid.0),
                    remaining_spans,
                    remaining_cells,
                );
                CommandEffect {
                    invalidate_external: true,
                    request_frame: true,
                    ..CommandEffect::default()
                }
            }
            QuickSelectResolution::Completed { text, paste } => {
                self.workspace_ui.close_quick_select(generation);
                self.panes.clear_all_quick_select_overlays();
                if paste {
                    self.ipc.send(&ClientMessage::PasteText {
                        session_id: SessionIdDto(sid.0),
                        text,
                    });
                } else {
                    match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text)) {
                        Ok(()) => {}
                        Err(err) => {
                            self.workspace_ui.publish_configuration_notice(
                                ConfigurationNoticeSource::Operation,
                                Some(format!("Clipboard copy failed: {err}")),
                            );
                        }
                    }
                }
                CommandEffect {
                    focus: Some(self.workspace_ui.terminal_focus()),
                    invalidate_external: true,
                    request_frame: true,
                    ..CommandEffect::default()
                }
            }
        }
    }

    pub(super) fn handle_quick_select_backspace(&mut self, source: CommandSource) -> CommandEffect {
        let CommandSource::Popup { generation } = source else {
            return CommandEffect::default();
        };
        let Some((changed, sid, remaining_spans, remaining_cells)) = self
            .workspace_ui
            .update_quick_select(generation, |overlay| {
                let changed = overlay.apply_backspace();
                let sid = overlay.session_id();
                let remaining_spans = overlay.remaining_cell_spans();
                let remaining_cells = overlay.remaining_hint_cells();
                (changed, sid, remaining_spans, remaining_cells)
            })
        else {
            return CommandEffect::default();
        };
        if !changed {
            return CommandEffect::default();
        }
        self.panes
            .set_quick_select_overlay(SessionIdDto(sid.0), remaining_spans, remaining_cells);
        CommandEffect {
            invalidate_external: true,
            request_frame: true,
            ..CommandEffect::default()
        }
    }

    pub(super) fn handle_quick_select_cancel(&mut self, source: CommandSource) -> CommandEffect {
        let closed = match source {
            CommandSource::Popup { generation } => self.workspace_ui.close_quick_select(generation),
            _ => self.workspace_ui.close_active_quick_select(),
        };
        self.panes.clear_all_quick_select_overlays();
        CommandEffect {
            focus: closed.then(|| self.workspace_ui.terminal_focus()),
            invalidate_external: closed,
            request_frame: closed,
            ..CommandEffect::default()
        }
    }

    pub(super) fn clear_quick_select(&mut self) -> bool {
        let closed = self.workspace_ui.close_active_quick_select();
        self.panes.clear_all_quick_select_overlays();
        closed
    }

    pub(super) fn reconcile_quick_select_state(&mut self) -> bool {
        let Some(open_sid) = self.workspace_ui.quick_select_session() else {
            self.panes.clear_all_quick_select_overlays();
            return false;
        };
        let current_target = self.panes.target_terminal_session_id(&self.workspace_ui);
        if current_target != Some(SessionIdDto(open_sid.0)) {
            return self.clear_quick_select();
        }
        false
    }
}
