//! External file drag-and-drop coalescing, modal gating, and IPC flush.

use std::path::PathBuf;

use harbor_app::tab_model::PaneId;
use harbor_ipc::protocol::{ClientMessage, PaneIdDto};
use harbor_widget::prelude::Point;

use super::RemoteSessionCoordinator;

/// Coalesced same-pump external file drop batch waiting to be flushed over IPC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PendingFileDrop {
    pub(super) pane_id: PaneIdDto,
    pub(super) paths: Vec<String>,
}

/// Pure, unit-testable state machine for external file drag-and-drop coalescing and gating.
#[derive(Default)]
pub(super) struct FileDropState {
    pending: Option<PendingFileDrop>,
}

impl FileDropState {
    pub(super) fn hover(
        &self,
        blocked: bool,
        target: Option<PaneId>,
        pane_drag: &harbor_app::pane::drag::PaneDragController,
    ) -> bool {
        let next = if blocked { None } else { target };
        pane_drag.set_file_drop_pane(next)
    }

    pub(super) fn cancel(
        &mut self,
        pane_drag: &harbor_app::pane::drag::PaneDragController,
    ) -> bool {
        self.pending = None;
        pane_drag.set_file_drop_pane(None)
    }

    pub(super) fn drop_file(
        &mut self,
        blocked: bool,
        target: Option<PaneId>,
        path: PathBuf,
        pane_drag: &harbor_app::pane::drag::PaneDragController,
    ) -> bool {
        let highlight_changed = pane_drag.set_file_drop_pane(None);
        if blocked {
            self.pending = None;
            return highlight_changed;
        }
        let path_str = path.to_string_lossy().into_owned();
        if let Some(pending) = &mut self.pending {
            pending.paths.push(path_str);
            return highlight_changed;
        }
        let Some(PaneId(pane_raw)) = target else {
            return highlight_changed;
        };
        self.pending = Some(PendingFileDrop {
            pane_id: PaneIdDto(pane_raw),
            paths: vec![path_str],
        });
        highlight_changed
    }

    pub(super) fn take_batch(&mut self) -> Option<PendingFileDrop> {
        let batch = self.pending.take()?;
        (!batch.paths.is_empty()).then_some(batch)
    }
}

impl RemoteSessionCoordinator {
    fn is_file_drop_blocked(&self) -> bool {
        self.paste.confirmation.is_blocked() || self.workspace_ui.popup_is_open()
    }

    pub(crate) fn clear_file_drop_highlight(&mut self) -> bool {
        self.file_drop.cancel(self.workspace_ui.pane_drag())
    }

    pub(crate) fn handle_hovered_file(&mut self, pos: Option<Point>) -> bool {
        let target = pos.and_then(|p| self.workspace_ui.pane_drag().pane_at_point(p));
        self.file_drop.hover(
            self.is_file_drop_blocked(),
            target,
            self.workspace_ui.pane_drag(),
        )
    }

    pub(crate) fn handle_hovered_file_cancelled(&mut self) -> bool {
        self.clear_file_drop_highlight()
    }

    pub(crate) fn handle_dropped_file(&mut self, pos: Option<Point>, path: PathBuf) -> bool {
        let target = pos.and_then(|p| self.workspace_ui.pane_drag().pane_at_point(p));
        self.file_drop.drop_file(
            self.is_file_drop_blocked(),
            target,
            path,
            self.workspace_ui.pane_drag(),
        )
    }

    pub(crate) fn flush_pending_file_drop(&mut self) -> bool {
        let Some(batch) = self.file_drop.take_batch() else {
            return false;
        };
        self.ipc.send(&ClientMessage::DropPaths {
            pane_id: batch.pane_id,
            paths: batch.paths,
        });
        true
    }
}
