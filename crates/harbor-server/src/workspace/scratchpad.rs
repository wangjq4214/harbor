//! Server workspace floating scratchpad session lifecycle actions.

use std::sync::mpsc;

use anyhow::Result;
use harbor_ipc::protocol::{ScratchpadActionDto, SessionIdDto};
use harbor_terminal::TerminalSize;

use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerSession, ServerWorkspace};
use crate::runtime::ServerControl;

impl ServerWorkspace {
    pub fn execute_scratchpad_action(
        &mut self,
        action: ScratchpadActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, Option<SessionIdDto>)> {
        match action {
            ScratchpadActionDto::EnsureOpen => {
                if let Some(sid) = self.topology.scratchpad_session {
                    let changed = self
                        .sessions
                        .get_mut(&sid)
                        .is_some_and(ServerSession::clear_unread_and_attention);
                    return Ok((changed, None));
                }

                let size = self.active_tab_session_size().unwrap_or(TerminalSize {
                    rows: DEFAULT_ROWS,
                    cols: DEFAULT_COLS,
                });
                let (cmd, _pinned) = self.resolve_scratchpad_command();

                let session_id =
                    self.spawn_session_with_profile(size, &cmd, None, None, wake_tx)?;
                self.topology.scratchpad_session = Some(session_id);
                Ok((true, Some(session_id)))
            }
            ScratchpadActionDto::Close => {
                let Some(sid) = self.topology.scratchpad_session.take() else {
                    return Ok((false, None));
                };
                self.retire_session(sid, true);
                Ok((true, None))
            }
            ScratchpadActionDto::PromoteToTab => {
                let Some((sid, mutation)) = self.topology.promote_scratchpad_to_tab() else {
                    return Ok((false, None));
                };
                self.cancel_scratchpad_search();
                if let Some(session) = self.sessions.get_mut(&sid) {
                    session.clear_unread_and_attention();
                }
                let changed = self.apply_topology_mutation(mutation);
                Ok((changed, None))
            }
            ScratchpadActionDto::ClearAttention => {
                let Some(sid) = self.topology.scratchpad_session else {
                    return Ok((false, None));
                };
                let changed = self
                    .sessions
                    .get_mut(&sid)
                    .is_some_and(ServerSession::clear_unread_and_attention);
                Ok((changed, None))
            }
        }
    }
}
