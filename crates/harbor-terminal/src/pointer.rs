//! Terminal-owned pointer interaction state.
//!
//! This module deliberately contains no window or GPU handles. It arbitrates
//! text selection and scrollbar gestures using terminal snapshots and the
//! render viewport supplied by the terminal host.

use crate::content_anchor::{AnchorMutationBatch, ContentProjection};
use crate::ext::Screen;
use crate::input::{
    TerminalEventOutcome, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};
use crate::layout::RenderViewport;
use crate::model::AltScreenAction;
use crate::screen::PreparedScreenResize;
use crate::scrollbar_geometry::{
    ScrollbarHit, ScrollbarMetrics, hit_test_metrics_with_marks, offset_for_thumb_metrics,
};
use crate::selection_model::{AutoScroll, GenPos, SelectionModel, SelectionOutcome};
use crate::snapshot::{SelectionBounds, SelectionMode};
use std::time::Instant;

#[derive(Debug, PartialEq)]
enum HyperlinkPress {
    Osc8 {
        cell: GenPos,
        hyperlink: crate::model::HyperlinkId,
        pressed_cell: crate::snapshot::Cell,
    },
    ImplicitUrl {
        url: String,
        view_start_generation: u64,
    },
}

impl HyperlinkPress {
    fn capture_on_press(
        cell: GenPos,
        event: TerminalPointerEvent,
        screen: &Screen,
        snapshot: &crate::model::TerminalSnapshot,
        input_scale: f32,
        viewport: &RenderViewport,
    ) -> Option<Self> {
        screen
            .cell_at_generation(cell.generation, cell.col)
            .and_then(|pressed_cell| {
                pressed_cell.hyperlink().map(|hyperlink| Self::Osc8 {
                    cell,
                    hyperlink,
                    pressed_cell: pressed_cell.clone(),
                })
            })
            .or_else(|| {
                if !event.modifiers.ctrl {
                    return None;
                }
                let (row, col) = crate::ext::visible_cell_at_position(
                    event.position,
                    input_scale,
                    snapshot.rows,
                    snapshot.cols,
                    viewport,
                )?;
                let matched = crate::ext::implicit_url_at(snapshot, row, col)?;
                Some(Self::ImplicitUrl {
                    url: matched.url,
                    view_start_generation: snapshot.view_start_generation(),
                })
            })
    }

    fn activate_on_release(
        self,
        event: TerminalPointerEvent,
        release_cell: GenPos,
        screen: &Screen,
        input_scale: f32,
        viewport: &RenderViewport,
    ) -> Option<String> {
        match self {
            Self::Osc8 {
                cell,
                hyperlink,
                pressed_cell,
            } => {
                let original_cell = screen.cell_at_generation(cell.generation, cell.col);
                let original = screen.hyperlink_at_generation(cell.generation, cell.col);
                let released =
                    screen.hyperlink_at_generation(release_cell.generation, release_cell.col);
                match (original_cell, original, released) {
                    (Some(current_cell), Some((original_id, uri)), Some((released_id, _)))
                        if *current_cell == pressed_cell
                            && original_id == hyperlink
                            && released_id == hyperlink =>
                    {
                        Some(uri.to_owned())
                    }
                    _ => None,
                }
            }
            Self::ImplicitUrl {
                url,
                view_start_generation,
            } => {
                if !event.modifiers.ctrl {
                    return None;
                }
                let snapshot = screen.terminal_snapshot();
                if snapshot.view_start_generation() != view_start_generation {
                    return None;
                }
                let (row, col) = crate::ext::visible_cell_at_position(
                    event.position,
                    input_scale,
                    snapshot.rows,
                    snapshot.cols,
                    viewport,
                )?;
                let matched = crate::ext::implicit_url_at(&snapshot, row, col)?;
                (matched.url == url).then_some(url)
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum ActivePointer {
    Selection {
        pointer_id: u64,
        hyperlink: Option<HyperlinkPress>,
    },
    Scrollbar {
        pointer_id: u64,
        grab_offset: f32,
    },
}

impl ActivePointer {
    fn pointer_id(&self) -> u64 {
        match self {
            Self::Selection { pointer_id, .. } | Self::Scrollbar { pointer_id, .. } => *pointer_id,
        }
    }
}
pub(crate) struct PreparedPointerResize {
    selection: SelectionModel,
    saved_primary_selection: Option<SelectionModel>,
    parked_alt_selection: Option<SelectionModel>,
    active_invalidated: bool,
}
impl PreparedPointerResize {
    pub(crate) fn bounds(&self) -> Option<SelectionBounds> {
        visible_selection_bounds(&self.selection)
    }
}

fn visible_selection_bounds(selection: &SelectionModel) -> Option<SelectionBounds> {
    if selection.is_range_empty() {
        None
    } else {
        selection.bounds()
    }
}

#[derive(Default)]
struct PointerCaptureState {
    active: Option<ActivePointer>,
    vt_capture: Option<u64>,
    pending_release: Option<u64>,
    mouse_buttons: u8,
}

impl PointerCaptureState {
    fn has_active(&self) -> bool {
        self.active.is_some() || self.vt_capture.is_some() || self.pending_release.is_some()
    }

    fn begin_vt_capture(&mut self, pointer_id: u64) {
        self.vt_capture = Some(pointer_id);
    }

    fn end_vt_capture(&mut self, pointer_id: u64) -> bool {
        if self.vt_capture == Some(pointer_id) {
            self.vt_capture = None;
            true
        } else {
            false
        }
    }

    fn release_vt_or_pending(&mut self, pointer_id: u64) -> bool {
        let captured = self.end_vt_capture(pointer_id);
        if self.pending_release == Some(pointer_id) {
            self.pending_release = None;
            true
        } else {
            captured
        }
    }

    fn try_release_non_active(&mut self, pointer_id: u64) -> bool {
        if self.pending_release == Some(pointer_id) {
            self.pending_release = None;
            return true;
        }
        self.end_vt_capture(pointer_id)
    }

    fn queue_local_release(&mut self) {
        self.pending_release = self
            .active
            .take()
            .map(|active| active.pointer_id())
            .or(self.pending_release);
    }

    fn queue_selection_release(&mut self) {
        if matches!(self.active, Some(ActivePointer::Selection { .. })) {
            self.queue_local_release();
            if self.vt_capture.is_none() {
                self.mouse_buttons = 0;
            }
        }
    }

    fn consume_release_sources(&mut self) -> Option<u64> {
        self.active
            .take()
            .map(|active| active.pointer_id())
            .or_else(|| self.vt_capture.take())
            .or_else(|| self.pending_release.take())
    }

    fn local_interruption(&mut self, redraw: bool) -> TerminalEventOutcome {
        let release_pointer = self.active.take().map(|active| active.pointer_id());
        TerminalEventOutcome {
            redraw,
            release_pointer,
            ..TerminalEventOutcome::default()
        }
    }

    fn interrupt_outcome(&mut self, redraw: bool) -> TerminalEventOutcome {
        let release_pointer = self
            .active
            .take()
            .map(|active| active.pointer_id())
            .or_else(|| self.pending_release.take());
        if self.vt_capture.is_none() {
            self.mouse_buttons = 0;
        }
        TerminalEventOutcome {
            redraw,
            release_pointer,
            ..TerminalEventOutcome::default()
        }
    }

    fn prepare_mouse_event(&mut self, mut event: TerminalPointerEvent) -> TerminalPointerEvent {
        let bit = match event.button {
            TerminalPointerButton::Left => 1,
            TerminalPointerButton::Middle => 2,
            TerminalPointerButton::Right => 4,
            TerminalPointerButton::None => 0,
        };
        match event.phase {
            TerminalPointerPhase::Down => self.mouse_buttons |= bit,
            TerminalPointerPhase::Move => {
                event.button = if self.mouse_buttons & 1 != 0 {
                    TerminalPointerButton::Left
                } else if self.mouse_buttons & 2 != 0 {
                    TerminalPointerButton::Middle
                } else if self.mouse_buttons & 4 != 0 {
                    TerminalPointerButton::Right
                } else {
                    TerminalPointerButton::None
                };
            }
            TerminalPointerPhase::Up => self.mouse_buttons &= !bit,
            TerminalPointerPhase::Cancel => self.mouse_buttons = 0,
            _ => {}
        }
        event
    }
}

pub struct PointerInteraction {
    selection: crate::revision::Revisioned<SelectionModel>,
    saved_primary_selection: Option<SelectionModel>,
    parked_alt_selection: Option<SelectionModel>,
    viewport: Option<RenderViewport>,
    input_scale: f32,
    capture: PointerCaptureState,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PointerAction {
    Local(TerminalEventOutcome),
    ForwardMouse {
        outcome: TerminalEventOutcome,
        reported: Option<TerminalPointerEvent>,
    },
}

impl Default for PointerAction {
    fn default() -> Self {
        Self::Local(TerminalEventOutcome::default())
    }
}

impl Default for PointerInteraction {
    fn default() -> Self {
        Self::new()
    }
}

impl PointerInteraction {
    pub(crate) fn mutation_revision(&self) -> crate::revision::Revision {
        self.selection.stamp()
    }

    pub fn new() -> Self {
        Self {
            selection: SelectionModel::new().into(),
            saved_primary_selection: None,
            parked_alt_selection: None,
            viewport: None,
            input_scale: 1.0,
            capture: PointerCaptureState::default(),
        }
    }

    pub(crate) fn prepare_resize(&self, screen: &PreparedScreenResize) -> PreparedPointerResize {
        let (selection, active_invalidated) = self
            .selection
            .prepared_against(|anchor| screen.project_active_selection(anchor));
        let saved_primary_selection = self.saved_primary_selection.as_ref().and_then(|selection| {
            screen.has_saved_primary().then(|| {
                selection
                    .prepared_against(|anchor| screen.project_saved_primary_selection(anchor))
                    .0
            })
        });
        let parked_alt_selection = self.parked_alt_selection.as_ref().and_then(|selection| {
            screen.has_parked_alt().then(|| {
                selection
                    .prepared_against(|anchor| screen.project_parked_alt_selection(anchor))
                    .0
            })
        });
        PreparedPointerResize {
            selection,
            saved_primary_selection,
            parked_alt_selection,
            active_invalidated,
        }
    }

    pub(crate) fn commit_resize(&mut self, prepared: PreparedPointerResize) {
        self.selection = prepared.selection.into();
        self.saved_primary_selection = prepared.saved_primary_selection;
        self.parked_alt_selection = prepared.parked_alt_selection;
        if prepared.active_invalidated {
            self.capture.queue_selection_release();
        }
    }

    pub(crate) fn apply_alt_transition(&mut self, screen: &mut Screen, action: AltScreenAction) {
        match screen.transition_buffer(action) {
            Some(crate::screen::BufferTransition::Entered { restored_parked }) => {
                self.cancel_active_for_buffer_transition();
                let alternate = if restored_parked {
                    self.parked_alt_selection.take().unwrap_or_default()
                } else {
                    self.parked_alt_selection = None;
                    SelectionModel::new()
                };
                let primary = std::mem::replace(&mut self.selection, alternate.into()).into_inner();
                self.saved_primary_selection = Some(primary);
            }
            Some(crate::screen::BufferTransition::Exited) => {
                self.cancel_active_for_buffer_transition();
                let primary = self.saved_primary_selection.take().unwrap_or_default();
                let alternate = std::mem::replace(&mut self.selection, primary.into()).into_inner();
                self.parked_alt_selection = Some(alternate);
                // ConPTY may have deferred the primary resize until this exit.
                // Reproject saved logical endpoints only against the final geometry.
                match screen.content_projection() {
                    Ok(projection) => {
                        self.reconcile_selection(&AnchorMutationBatch::default(), &projection);
                    }
                    Err(_) => self.selection.clear(),
                }
            }
            _ => {}
        }
    }
    fn cancel_active_for_buffer_transition(&mut self) {
        let _ = self.selection.cancel();
        self.capture.queue_local_release();
        self.capture.mouse_buttons = 0;
    }

    pub fn set_viewport(&mut self, viewport: RenderViewport) {
        self.viewport = Some(viewport);
    }

    pub fn set_input_scale(&mut self, scale_factor: f32) {
        self.input_scale = scale_factor.max(0.001);
    }

    pub(crate) fn input_scale(&self) -> f32 {
        self.input_scale
    }

    pub fn has_viewport(&self) -> bool {
        self.viewport.is_some()
    }

    pub fn has_active_pointer(&self) -> bool {
        self.capture.has_active()
    }

    pub fn begin_vt_capture(&mut self, pointer_id: u64) {
        self.capture.begin_vt_capture(pointer_id);
    }

    /// A local capture may have been queued for release before VT reporting turned on.
    pub(crate) fn release_vt_or_pending(&mut self, pointer_id: u64) -> bool {
        self.capture.release_vt_or_pending(pointer_id)
    }

    pub(crate) fn route_sample(
        &mut self,
        screen: &mut Screen,
        pointer: TerminalPointerEvent,
        now: Instant,
    ) -> PointerAction {
        let modes = screen.input_modes();
        if modes.mouse_tracking != crate::model::MouseTrackingMode::Disabled {
            let interrupted = self.cancel_local_pointer();
            let mut outcome = TerminalEventOutcome {
                redraw: interrupted.redraw,
                release_pointer: interrupted.release_pointer,
                ..TerminalEventOutcome::default()
            };
            let mut reported = self.prepare_mouse_event(pointer);
            let position = if self.has_viewport() {
                self.report_position_for_grid(
                    reported.position,
                    modes.mouse_encoding(),
                    screen.rows(),
                    screen.cols(),
                )
            } else {
                Some(reported.position)
            };
            let reported = position.map(|position| {
                reported.position = position;
                reported
            });
            outcome.capture_pointer = match pointer.phase {
                TerminalPointerPhase::Down => {
                    self.begin_vt_capture(pointer.pointer_id);
                    Some(pointer.pointer_id)
                }
                _ => None,
            };
            let vt_release = match pointer.phase {
                TerminalPointerPhase::Up | TerminalPointerPhase::Cancel
                    if self.release_vt_or_pending(pointer.pointer_id) =>
                {
                    Some(pointer.pointer_id)
                }
                _ => None,
            };
            outcome.release_pointer = vt_release.or(outcome.release_pointer);
            return PointerAction::ForwardMouse { outcome, reported };
        }
        if !self.has_viewport() {
            if let Some((dy, is_pixel)) = Self::wheel_delta(pointer.phase) {
                let lines = screen.scroll_wheel(dy, is_pixel);
                return PointerAction::Local(TerminalEventOutcome {
                    redraw: lines != 0,
                    ..TerminalEventOutcome::default()
                });
            }
            return PointerAction::Local(TerminalEventOutcome::default());
        }
        PointerAction::Local(self.handle_pointer(screen, pointer, now))
    }

    pub(crate) fn wheel_delta(phase: TerminalPointerPhase) -> Option<(f32, bool)> {
        match phase {
            TerminalPointerPhase::WheelLine { dy, .. } => Some((dy, false)),
            TerminalPointerPhase::WheelPixel { dy, .. } => Some((dy, true)),
            _ => None,
        }
    }

    /// Projects using explicit mouse encoding and grid dimensions without a full snapshot clone.
    pub fn report_position_for_grid(
        &self,
        position: (f32, f32),
        mouse_encoding: crate::model::MouseEncoding,
        rows: usize,
        cols: usize,
    ) -> Option<(f32, f32)> {
        let viewport = self.viewport?;
        if mouse_encoding == crate::model::MouseEncoding::SgrPixel {
            let (x, y) = viewport.content_local_pixel(self.physical_position(position));
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            return Some((x.max(0.0), y.max(0.0)));
        }
        let (row, col) = self.grid_cell_for_dims(position, rows, cols, &viewport);
        Some((col as f32, row as f32))
    }

    pub fn clear(&mut self) {
        self.capture.queue_local_release();
        self.selection.clear();
        self.saved_primary_selection = None;
        self.parked_alt_selection = None;
        self.capture.mouse_buttons = 0;
    }

    pub fn prepare_mouse_event(&mut self, event: TerminalPointerEvent) -> TerminalPointerEvent {
        self.capture.prepare_mouse_event(event)
    }

    pub fn auto_scroll_deadline(&self) -> Option<Instant> {
        self.selection.auto_scroll_deadline()
    }

    pub fn cancel(&mut self) -> TerminalEventOutcome {
        let release_pointer = self.capture.consume_release_sources();
        self.capture.mouse_buttons = 0;
        let redraw = self.selection.cancel() != SelectionOutcome::None;
        TerminalEventOutcome {
            redraw,
            release_pointer,
            ..TerminalEventOutcome::default()
        }
    }

    pub fn bounds(&self) -> Option<SelectionBounds> {
        visible_selection_bounds(&self.selection)
    }

    pub fn has_non_empty_selection(&self) -> bool {
        self.selection.has_selection() && !self.selection.is_range_empty()
    }
    pub(crate) fn has_selection_state(&self) -> bool {
        self.selection.has_selection()
    }

    pub fn clear_selection_outcome(&mut self) -> TerminalEventOutcome {
        let redraw = self.selection.has_selection() || self.selection.is_dragging();
        self.selection.clear();
        self.capture.interrupt_outcome(redraw)
    }

    pub fn on_key_press_outcome(&mut self) -> TerminalEventOutcome {
        let redraw = self.selection.on_key_press();
        self.capture.interrupt_outcome(redraw)
    }

    /// Interrupts only local selection/scrollbar capture when VT mouse reporting takes over.
    pub fn cancel_local_pointer(&mut self) -> TerminalEventOutcome {
        let redraw = self.selection.cancel() != SelectionOutcome::None;
        self.capture.local_interruption(redraw)
    }

    pub fn handle_pointer(
        &mut self,
        screen: &mut Screen,
        event: TerminalPointerEvent,
        now: Instant,
    ) -> TerminalEventOutcome {
        let Some(viewport) = self.viewport else {
            return TerminalEventOutcome::default();
        };
        let physical_position = self.physical_position(event.position);
        if matches!(
            event.phase,
            TerminalPointerPhase::Up | TerminalPointerPhase::Cancel
        ) && self.capture.try_release_non_active(event.pointer_id)
        {
            return TerminalEventOutcome {
                release_pointer: Some(event.pointer_id),
                ..TerminalEventOutcome::default()
            };
        }

        if let Some((dy, is_pixel)) = Self::wheel_delta(event.phase) {
            let redraw = self.selection.cancel() != SelectionOutcome::None;
            let interrupted = self.capture.local_interruption(redraw);
            let lines = screen.scroll_wheel(dy, is_pixel);
            return TerminalEventOutcome {
                redraw: lines != 0 || interrupted.redraw,
                release_pointer: interrupted.release_pointer,
                ..TerminalEventOutcome::default()
            };
        }

        match event.phase {
            TerminalPointerPhase::Down if event.button == TerminalPointerButton::Left => {
                self.handle_left_down(screen, event, &viewport, physical_position, now)
            }
            TerminalPointerPhase::Move => {
                self.handle_move(screen, event, &viewport, physical_position, now)
            }
            TerminalPointerPhase::Up | TerminalPointerPhase::Cancel => {
                self.handle_release_or_cancel(screen, event, &viewport)
            }
            _ => TerminalEventOutcome::default(),
        }
    }

    fn handle_left_down(
        &mut self,
        screen: &mut Screen,
        event: TerminalPointerEvent,
        viewport: &RenderViewport,
        physical_position: (f32, f32),
        now: Instant,
    ) -> TerminalEventOutcome {
        let sb_metrics = ScrollbarMetrics::from_screen(screen);
        let sb_marks = screen.scrollbar_mark_targets();
        match hit_test_metrics_with_marks(sb_metrics, viewport, &sb_marks, physical_position) {
            ScrollbarHit::Thumb { grab_offset } => {
                self.capture.active = Some(ActivePointer::Scrollbar {
                    pointer_id: event.pointer_id,
                    grab_offset,
                });
                return TerminalEventOutcome {
                    redraw: true,
                    capture_pointer: Some(event.pointer_id),
                    ..TerminalEventOutcome::default()
                };
            }
            ScrollbarHit::CommandMark { command_id } => {
                let changed = screen.focus_and_scroll_to_command(command_id);
                return TerminalEventOutcome {
                    redraw: changed,
                    ..TerminalEventOutcome::default()
                };
            }
            ScrollbarHit::TrackBefore => {
                screen.scroll_up(sb_metrics.rows);
                return TerminalEventOutcome {
                    redraw: true,
                    ..TerminalEventOutcome::default()
                };
            }
            ScrollbarHit::TrackAfter => {
                screen.scroll_down(sb_metrics.rows);
                return TerminalEventOutcome {
                    redraw: true,
                    ..TerminalEventOutcome::default()
                };
            }
            ScrollbarHit::None => {}
        }

        if let Some((command_id, sticky_rows)) = screen.sticky_prompt_target()
            && crate::sticky_geometry::hit_test_sticky_header(
                sticky_rows,
                viewport,
                physical_position,
            )
        {
            let changed = screen.focus_and_scroll_to_command(command_id);
            return TerminalEventOutcome {
                redraw: changed,
                ..TerminalEventOutcome::default()
            };
        }

        let cell = self.pixel_to_cell_in_screen(event.position, screen, viewport);
        let selection_mode = if event.modifiers.alt {
            SelectionMode::Block
        } else {
            SelectionMode::Linear
        };
        let was_visible = self.selection.has_selection() && !self.selection.is_range_empty();
        let snapshot = screen.terminal_snapshot();
        let hyperlink = if selection_mode == SelectionMode::Block {
            None
        } else {
            HyperlinkPress::capture_on_press(
                cell,
                event,
                screen,
                &snapshot,
                self.input_scale,
                viewport,
            )
        };
        let outcome = self
            .selection
            .press_with_mode(cell, now, &snapshot, selection_mode);
        let _ = self.commit_selection(screen);
        let is_visible = !self.selection.is_range_empty();
        self.capture.active = Some(ActivePointer::Selection {
            pointer_id: event.pointer_id,
            hyperlink: (!is_visible).then_some(hyperlink).flatten(),
        });
        TerminalEventOutcome {
            // A first press creates only an empty anchor and must not
            // paint a cell; a prior visible selection still needs to
            // be cleared immediately.
            redraw: outcome != SelectionOutcome::None && (was_visible || is_visible),
            capture_pointer: Some(event.pointer_id),
            ..TerminalEventOutcome::default()
        }
    }

    fn handle_move(
        &mut self,
        screen: &mut Screen,
        event: TerminalPointerEvent,
        viewport: &RenderViewport,
        physical_position: (f32, f32),
        now: Instant,
    ) -> TerminalEventOutcome {
        let Some(active) = self.capture.active.as_ref() else {
            return TerminalEventOutcome::default();
        };
        match active {
            ActivePointer::Selection { pointer_id, .. } if *pointer_id == event.pointer_id => {
                let cell = self.pixel_to_cell_in_screen(event.position, screen, viewport);
                let changed = self.selection.drag_to_with(
                    cell,
                    screen.rows(),
                    screen.view_offset(),
                    screen.scroll_count(),
                    screen.history_start(),
                    || screen.terminal_snapshot(),
                );
                let _ = self.commit_selection(screen);
                let auto_scrolled = self.tick(screen, now);
                let auto_scrolling = self.selection.auto_scroll_direction().is_some();
                if (changed || auto_scrolled || auto_scrolling)
                    && let Some(ActivePointer::Selection { hyperlink, .. }) =
                        self.capture.active.as_mut()
                {
                    *hyperlink = None;
                }
                TerminalEventOutcome {
                    redraw: changed || auto_scrolled || auto_scrolling,
                    ..TerminalEventOutcome::default()
                }
            }
            ActivePointer::Scrollbar {
                pointer_id,
                grab_offset,
            } if *pointer_id == event.pointer_id => {
                let sb_metrics = ScrollbarMetrics::from_screen(screen);
                let Some(offset) = offset_for_thumb_metrics(
                    sb_metrics,
                    viewport,
                    physical_position.1,
                    *grab_offset,
                ) else {
                    return TerminalEventOutcome::default();
                };
                let changed = offset != sb_metrics.view_offset;
                if offset > sb_metrics.view_offset {
                    screen.scroll_up(offset - sb_metrics.view_offset);
                } else {
                    screen.scroll_down(sb_metrics.view_offset - offset);
                }
                TerminalEventOutcome {
                    redraw: changed,
                    ..TerminalEventOutcome::default()
                }
            }
            _ => TerminalEventOutcome::default(),
        }
    }

    fn handle_release_or_cancel(
        &mut self,
        screen: &mut Screen,
        event: TerminalPointerEvent,
        viewport: &RenderViewport,
    ) -> TerminalEventOutcome {
        let Some(active) = self.capture.active.take() else {
            return TerminalEventOutcome::default();
        };
        if active.pointer_id() != event.pointer_id {
            self.capture.active = Some(active);
            return TerminalEventOutcome::default();
        }
        let (redraw, hyperlink_activation) = match active {
            ActivePointer::Selection { hyperlink, .. } => {
                let activation = if matches!(event.phase, TerminalPointerPhase::Cancel)
                    || event.button != TerminalPointerButton::Left
                {
                    None
                } else {
                    hyperlink.and_then(|press| {
                        let release_cell =
                            self.pixel_to_cell_in_screen(event.position, screen, viewport);
                        press.activate_on_release(
                            event,
                            release_cell,
                            screen,
                            self.input_scale,
                            viewport,
                        )
                    })
                };
                let redraw = if matches!(event.phase, TerminalPointerPhase::Cancel) {
                    self.selection.cancel() != SelectionOutcome::None
                } else {
                    self.selection.release() != SelectionOutcome::None
                };
                (redraw, activation)
            }
            ActivePointer::Scrollbar { .. } => (true, None),
        };
        TerminalEventOutcome {
            redraw,
            hyperlink_activation,
            release_pointer: Some(event.pointer_id),
            ..TerminalEventOutcome::default()
        }
    }
    fn commit_selection(&mut self, screen: &Screen) -> bool {
        match screen.content_projection() {
            Ok(projection) => self.selection.commit_anchors(&projection),
            Err(error) => {
                tracing::error!(generation = error.generation, column = error.column, kind = ?error.kind, "selection anchor projection failed");
                self.selection.clear();
                false
            }
        }
    }

    pub(crate) fn reconcile_selection(
        &mut self,
        mutations: &AnchorMutationBatch,
        projection: &ContentProjection,
    ) -> bool {
        let had_selection = self.selection.has_selection();
        let changed = self.selection.reconcile_anchors(mutations, projection);
        if had_selection && !self.selection.has_selection() {
            self.capture.queue_selection_release();
        }
        changed
    }

    pub(crate) fn select_range(&mut self, screen: &Screen, anchor: GenPos, cursor: GenPos) -> bool {
        let Ok(projection) = screen.content_projection() else {
            return false;
        };
        self.capture.queue_local_release();
        self.capture.mouse_buttons = 0;
        self.selection
            .set_anchored_range(anchor, cursor, &projection)
    }

    pub(crate) fn is_command_output_selection(&self) -> bool {
        self.selection.is_command_output_selection()
    }

    pub fn tick(&mut self, screen: &mut Screen, now: Instant) -> bool {
        let Some((direction, cursor)) = self.selection.compute_auto_scroll_cursor_for_scroll(
            now,
            screen.view_offset(),
            screen.scroll_count(),
        ) else {
            return false;
        };
        match direction {
            AutoScroll::Up => screen.scroll_up(1),
            AutoScroll::Down => screen.scroll_down(1),
        }
        let _ = self.selection.drag_to_with(
            GenPos::from(cursor),
            screen.rows(),
            screen.view_offset(),
            screen.scroll_count(),
            screen.history_start(),
            || screen.terminal_snapshot(),
        );
        let _ = self.commit_selection(screen);
        true
    }

    fn physical_position(&self, position: (f32, f32)) -> (f32, f32) {
        (position.0 * self.input_scale, position.1 * self.input_scale)
    }

    fn grid_cell_for_dims(
        &self,
        position: (f32, f32),
        rows: usize,
        cols: usize,
        viewport: &RenderViewport,
    ) -> (usize, usize) {
        viewport.pixel_to_cell_clamped(self.physical_position(position), rows, cols)
    }

    fn pixel_to_cell_in_screen(
        &self,
        position: (f32, f32),
        screen: &Screen,
        viewport: &RenderViewport,
    ) -> GenPos {
        let (row, col) = self.grid_cell_for_dims(position, screen.rows(), screen.cols(), viewport);
        GenPos::new(screen.view_start_generation() + row as u64, col)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mouse_tests;
