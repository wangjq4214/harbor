use std::sync::Mutex;

use harbor_terminal::TerminalSnapshot;
use harbor_terminal::ext::{implicit_url_at, osc8_hyperlink_at, visible_cell_at_position};
use harbor_terminal::input::{
    InputModes, MouseEncoding, MouseTrackingMode, TerminalModifiers, TerminalPointerButton,
    TerminalPointerEvent,
};
use harbor_terminal::render::RenderViewport;
use harbor_terminal::snapshot::DirtyRange;
use harbor_widget::ext::{EventCtx, FocusEvent, Key, KeyboardEvent, PointerPhase, UiEvent};
use harbor_widget::prelude::CursorShape;

use super::remote::RemoteTerminalHandle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SentPointerMove {
    pointer_id: u64,
    cell: (usize, usize),
    modifiers: TerminalModifiers,
    button: TerminalPointerButton,
    view_offset: usize,
    scroll_count: usize,
    history_start: u64,
    mouse_tracking: MouseTrackingMode,
    mouse_encoding: MouseEncoding,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RemoteMoveContext {
    rows: usize,
    cols: usize,
    view_offset: usize,
    scroll_count: usize,
    history_start: u64,
    input_modes: InputModes,
    viewport: RenderViewport,
    scale: f32,
}

pub(super) fn remote_move_context(handle: &RemoteTerminalHandle) -> Option<RemoteMoveContext> {
    let state = handle.state.lock().ok()?;
    let (Some((_, proj, _)), Some((viewport, scale))) =
        (state.projection.as_ref(), state.last_viewport)
    else {
        return None;
    };
    Some(RemoteMoveContext {
        rows: proj.snapshot.rows,
        cols: proj.snapshot.cols,
        view_offset: proj.snapshot.view_offset,
        scroll_count: proj.snapshot.scroll_count,
        history_start: proj.snapshot.history_start,
        input_modes: proj.snapshot.input_modes,
        viewport,
        scale,
    })
}

/// Tracks transient link-hover feedback (pointer cursor and hover underline spans)
/// independently of terminal screen attributes, plus client-side pointer-move filtering.
#[derive(Default)]
pub(super) struct TerminalHoverState {
    pub(super) last_position: Option<(f32, f32)>,
    ctrl_held: bool,
    pub(super) pointer_down: bool,
    pub(super) captured_pointer: Option<u64>,
    pub(super) scrollbar_drag: bool,
    pub(super) last_sent_move: Option<SentPointerMove>,
    pub(super) cursor: Option<CursorShape>,
    pub(super) underline_spans: Vec<DirtyRange>,
}

impl TerminalHoverState {
    pub(super) fn clear_feedback(&mut self) -> bool {
        self.cursor = None;
        if self.underline_spans.is_empty() {
            false
        } else {
            self.underline_spans.clear();
            true
        }
    }

    pub(super) fn clear_all(&mut self) -> bool {
        self.last_position = None;
        self.ctrl_held = false;
        self.pointer_down = false;
        self.captured_pointer = None;
        self.scrollbar_drag = false;
        self.last_sent_move = None;
        self.clear_feedback()
    }

    pub(super) fn should_forward_pointer_move(
        &mut self,
        move_ctx: Option<RemoteMoveContext>,
        pointer: TerminalPointerEvent,
    ) -> bool {
        let Some(ctx) = move_ctx else {
            self.last_sent_move = None;
            return true;
        };
        let dragging = self.captured_pointer.is_some() || self.pointer_down;
        let mouse_tracking = ctx.input_modes.mouse_tracking;
        let mouse_encoding = ctx.input_modes.mouse_encoding();
        let suppressed = match mouse_tracking {
            MouseTrackingMode::Disabled => !dragging,
            MouseTrackingMode::Button => true,
            MouseTrackingMode::ButtonMotion => !dragging,
            MouseTrackingMode::AnyMotion => false,
        };
        if suppressed {
            self.last_sent_move = None;
            return false;
        }
        if (mouse_tracking != MouseTrackingMode::Disabled
            && mouse_encoding == MouseEncoding::SgrPixel)
            || (mouse_tracking == MouseTrackingMode::Disabled && self.scrollbar_drag)
        {
            self.last_sent_move = None;
            return true;
        }
        let Some(cell) = visible_cell_at_position(
            pointer.position,
            ctx.scale,
            ctx.rows,
            ctx.cols,
            &ctx.viewport,
        ) else {
            self.last_sent_move = None;
            return true;
        };
        let key = SentPointerMove {
            pointer_id: pointer.pointer_id,
            cell,
            modifiers: pointer.modifiers,
            button: pointer.button,
            view_offset: ctx.view_offset,
            scroll_count: ctx.scroll_count,
            history_start: ctx.history_start,
            mouse_tracking,
            mouse_encoding,
        };
        if self.last_sent_move == Some(key) {
            return false;
        }
        self.last_sent_move = Some(key);
        true
    }

    fn set_feedback(
        &mut self,
        cursor: Option<CursorShape>,
        underline_spans: Vec<DirtyRange>,
    ) -> bool {
        self.cursor = cursor;
        if self.underline_spans != underline_spans {
            self.underline_spans = underline_spans;
            true
        } else {
            false
        }
    }
}

pub(super) fn evaluate_hover(
    snapshot: &TerminalSnapshot,
    sticky_rows: usize,
    viewport: RenderViewport,
    input_scale: f32,
    position: (f32, f32),
    ctrl_held: bool,
) -> (Option<CursorShape>, Vec<DirtyRange>) {
    if snapshot.input_modes.mouse_tracking != MouseTrackingMode::Disabled {
        return (None, Vec::new());
    }
    let Some((row, col)) = visible_cell_at_position(
        position,
        input_scale,
        snapshot.rows,
        snapshot.cols,
        &viewport,
    ) else {
        return (None, Vec::new());
    };
    if row < sticky_rows {
        return (None, Vec::new());
    }
    if osc8_hyperlink_at(snapshot, row, col).is_some() {
        return (Some(CursorShape::Pointer), Vec::new());
    }
    if ctrl_held && let Some(matched) = implicit_url_at(snapshot, row, col) {
        let visible_spans = matched
            .spans
            .into_iter()
            .filter(|span| span.row >= sticky_rows)
            .collect();
        return (Some(CursorShape::Pointer), visible_spans);
    }
    (None, Vec::new())
}

fn evaluate_remote_hover(
    handle: &RemoteTerminalHandle,
    position: (f32, f32),
    ctrl_held: bool,
) -> (Option<CursorShape>, Vec<DirtyRange>) {
    let Ok(state) = handle.state.lock() else {
        return (None, Vec::new());
    };
    let (Some((_, proj, _)), Some((viewport, scale))) =
        (state.projection.as_ref(), state.last_viewport)
    else {
        return (None, Vec::new());
    };
    let sticky_rows = proj.sticky_prompt.as_ref().map_or(0, |h| h.row_count());
    evaluate_hover(
        &proj.snapshot,
        sticky_rows,
        viewport,
        scale,
        position,
        ctrl_held,
    )
}

fn recompute_hover(
    hover: &Mutex<TerminalHoverState>,
    handle: &RemoteTerminalHandle,
    position: (f32, f32),
    ctrl_held: bool,
) -> bool {
    let (cursor, spans) = evaluate_remote_hover(handle, position, ctrl_held);
    hover
        .lock()
        .is_ok_and(|mut h| h.set_feedback(cursor, spans))
}

pub(super) fn update_hover_for_event(
    hover: &Mutex<TerminalHoverState>,
    handle: &RemoteTerminalHandle,
    event: &UiEvent,
) -> Option<bool> {
    let changed = match event {
        UiEvent::Pointer(p) => {
            let Ok(mut h) = hover.lock() else {
                return None;
            };
            h.ctrl_held = p.modifiers.ctrl;
            match p.phase {
                PointerPhase::Down => {
                    h.pointer_down = true;
                    h.last_position = Some((p.position.x, p.position.y));
                    h.clear_feedback()
                }
                PointerPhase::Cancel => {
                    h.pointer_down = false;
                    h.clear_feedback()
                }
                PointerPhase::Up => {
                    h.pointer_down = false;
                    h.last_position = Some((p.position.x, p.position.y));
                    let ctrl = h.ctrl_held;
                    drop(h);
                    recompute_hover(hover, handle, (p.position.x, p.position.y), ctrl)
                }
                PointerPhase::Move => {
                    h.last_position = Some((p.position.x, p.position.y));
                    if h.pointer_down {
                        h.clear_feedback()
                    } else {
                        let ctrl = h.ctrl_held;
                        drop(h);
                        recompute_hover(hover, handle, (p.position.x, p.position.y), ctrl)
                    }
                }
                PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. } => {
                    h.clear_feedback()
                }
            }
        }
        UiEvent::Keyboard(KeyboardEvent::KeyDown { key, modifiers, .. })
        | UiEvent::Keyboard(KeyboardEvent::KeyUp { key, modifiers, .. }) => {
            let is_ctrl_key = matches!(key, Key::ControlLeft | Key::ControlRight);
            let is_down = matches!(event, UiEvent::Keyboard(KeyboardEvent::KeyDown { .. }));
            let next_ctrl = if is_ctrl_key { is_down } else { modifiers.ctrl };
            let Ok(mut h) = hover.lock() else {
                return None;
            };
            if h.ctrl_held != next_ctrl || is_ctrl_key {
                h.ctrl_held = next_ctrl;
                if !h.pointer_down
                    && let Some(pos) = h.last_position
                {
                    drop(h);
                    recompute_hover(hover, handle, pos, next_ctrl)
                } else {
                    false
                }
            } else {
                false
            }
        }
        UiEvent::Focus(FocusEvent::Lost) => hover.lock().is_ok_and(|mut h| h.clear_all()),
        _ => false,
    };
    Some(changed)
}

pub(super) fn notify_hover_change(handle: &RemoteTerminalHandle, ctx: &mut EventCtx) {
    handle.mark_dirty();
    ctx.invalidate_paint();
}
