#[cfg(all(test, feature = "render-pipeline"))]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

mod command_tracker;
mod configuration;
mod content_anchor;
mod copy_mode;
#[cfg(all(test, not(feature = "render-pipeline")))]
#[path = "terminal/core_tests.rs"]
mod core_tests;
#[path = "render/cursor_blink.rs"]
mod cursor_blink;
mod damage;

pub mod graphics;
mod implicit_link;
pub mod input;
mod io;
#[path = "render/layout.rs"]
mod layout;
pub mod literal_search;
mod logical_content;
mod model;
mod normal_buf;
mod parser;
mod pointer;
mod primary_reflow;
mod quick_select;
pub mod read_model;
pub mod render;
mod resize;
mod revision;
mod screen;
mod scrollbar_geometry;
mod selection_model;
mod smart_selection;
pub mod snapshot;
mod sticky_geometry;
mod terminal;
#[cfg(all(test, feature = "render-pipeline"))]
#[path = "terminal/tests.rs"]
mod terminal_tests;
mod types;
mod update;

/// Terminal output side effects and semantic protocol status types.
pub mod events {
    pub use crate::types::{
        ClipboardDelivery, ClipboardWrite, CommandStatus, Osc7577Event, ProgramStatus,
        ProgramStatusKind, ProgressState, ShellIntegrationMarker, TerminalNotification,
        TerminalOutputEvent, WorkingDirectoryMetadata, format_command_duration,
    };
}

/// Multi-session resize scheduling and atomic configuration transaction APIs.
pub mod host {
    pub use crate::configuration::{
        ConfigurationResize, ResizeGroupError, resize_configuration_group,
        resize_configuration_group_with_check,
    };
    pub use crate::io::ConfigurationBarrier;
    pub use crate::resize::{ResizeOutcome, ResizeStatus};
}

/// Low-level engine, parser, and link-inspection helpers for advanced embedders.
pub mod ext {
    pub use crate::copy_mode::{
        CopyModeKey, CopyModeOutcome, CopyModePendingOperator, CopyModeProjection,
        CopyModeVisualKind, MAX_COPY_MODE_COUNT,
    };
    pub use crate::implicit_link::{
        ImplicitUrlMatch, implicit_url_at, osc8_hyperlink_at, visible_cell_at_position,
    };
    pub use crate::model::{
        IMPLEMENTED_KITTY_KEYBOARD_FLAGS, KITTY_KEYBOARD_FLAG_DISAMBIGUATE,
        KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS, KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES,
        KITTY_KEYBOARD_FLAG_REPORT_EVENTS, KITTY_KEYBOARD_FLAG_REPORT_TEXT,
        KITTY_KEYBOARD_FLAGS_MASK, safe_preview_line,
    };
    pub use crate::parser::TerminalParser;
    pub use crate::quick_select::{
        DEFAULT_QUICK_SELECT_ALPHABET, QuickSelectHintCell, QuickSelectKind, QuickSelectMatch,
        assign_hint_labels, extract_quick_select_matches, hint_cells_for_match,
    };
    pub use crate::screen::{AltScreenAction, CharacterProtection, CursorStyleArg, Screen};
    pub use crate::scrollbar_geometry::is_scrollbar_thumb_hit;
}

/// Canonical facade for cooperative headless retained-content search.
pub mod search {
    pub use crate::literal_search::*;
}

/// Concise everyday imports for standalone, non-widget embedding.
pub mod prelude {
    pub use crate::events::TerminalOutputEvent;
    pub use crate::input::{
        Preedit, TerminalEvent, TerminalEventOutcome, TerminalFocusEvent, TerminalKey,
        TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
        TerminalPointerPhase,
    };
    #[cfg(feature = "render-pipeline")]
    pub use crate::render::{
        RenderTarget, RenderViewport, TerminalGpuAccess, TerminalRenderPipeline,
    };
    pub use crate::{
        FrameDemand, Terminal, TerminalAppearance, TerminalBuilder, TerminalOptions, TerminalSize,
        TerminalUpdate,
    };
}

/// Internal helpers used by `examples/pty_io_bench.rs` to attach custom
/// reader/writer endpoints without spawning a real OS PTY.
#[doc(hidden)]
pub mod __bench {
    use std::io::{Read, Write};

    pub fn attach_custom_io<R, W>(
        terminal: crate::Terminal,
        reader: R,
        writer: W,
    ) -> anyhow::Result<crate::Terminal>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        anyhow::ensure!(
            !terminal.io.has_session(),
            "terminal session already attached"
        );
        let io = crate::io::TerminalIo::try_new(reader, writer, None, || true)?;
        Ok(terminal.attach_io(io))
    }
}

// Layer 0 core root exports.
pub use io::PtyWriteError;
pub use model::{TerminalSize, TerminalSnapshot, UpdateDamage};
pub(crate) use terminal::with_anchor_reconciliation;
pub use terminal::{Terminal, TerminalBuilder, TerminalOptions};
pub use types::{FrameDemand, TerminalAppearance};
pub use update::{TerminalProjection, TerminalUpdate};
