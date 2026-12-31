use crate::input::Preedit;
use crate::io::TerminalIo;
use crate::model::TerminalSize;
use crate::pointer::PointerInteraction;
use crate::read_model;
use crate::render::CursorBlinkState;
use crate::revision::Revisioned;
use crate::screen::Screen;
use crate::update;

mod commands;
#[cfg(test)]
mod engine_tests;
mod input;
mod options;
mod projection;
mod session;

pub use options::{TerminalBuilder, TerminalOptions};

/// GPU-independent terminal state, input, and PTY session.
pub struct Terminal {
    /// Screen (primary buffer; alt screen handled via `saved_primary`).
    pub(crate) screen: Screen,
    /// Stable for this engine/session instance, never a current-tab index.
    pub(crate) read_session: read_model::SessionId,
    /// PTY I/O and ANSI/VT parsing. None until initialized with PTY endpoints.
    pub(crate) io: TerminalIo,
    launch_provenance: Option<harbor_pty::LaunchProvenance>,
    /// Terminal-owned pointer and selection state.
    pub(crate) pointer: PointerInteraction,
    /// Server/engine-owned Vi / Copy mode state.
    pub(crate) copy_mode: crate::copy_mode::CopyModeState,
    /// Host compositor fact: true when an acrylic backdrop is available.
    /// Drives the default-background tint alpha via `clear_rgba`.
    pub(crate) backdrop_available: bool,
    /// Terminal-owned transient IME composition presentation state.
    preedit: Option<Preedit>,
    /// Host keyboard focus, independent of the child application's DEC focus-reporting mode.
    focused: bool,
    /// GPU-independent cursor blink and redraw timing.
    pub(crate) blink: Revisioned<CursorBlinkState>,
    pub(crate) presentation: update::PresentationState,
    pub(crate) pending_resize: Option<TerminalSize>,
    /// Application-owned admission prevents drains/draws from doing an unbounded tab sweep.
    pub(crate) host_driven_resize: bool,
}

#[inline]
pub(crate) fn with_anchor_reconciliation<R>(
    screen: &mut Screen,
    pointer: &mut PointerInteraction,
    context: &'static str,
    f: impl FnOnce(&mut Screen) -> R,
) -> R {
    screen.set_external_anchor_interest(pointer.has_selection_state());
    let before_projection = screen
        .tracks_content_anchors()
        .then(|| screen.content_projection().ok())
        .flatten();
    let result = f(screen);
    if screen.tracks_content_anchors() {
        match screen.finish_anchor_mutations(before_projection.as_ref()) {
            Ok((mutations, projection)) => {
                pointer.reconcile_selection(&mutations, &projection);
            }
            Err(error) => {
                tracing::error!(
                    generation = error.generation,
                    column = error.column,
                    kind = ?error.kind,
                    context,
                    "content anchor reconciliation failed"
                );
                pointer.clear();
            }
        }
    } else {
        screen.discard_anchor_mutations();
    }
    result
}
