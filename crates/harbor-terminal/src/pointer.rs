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

    pub fn end_vt_capture(&mut self, pointer_id: u64) -> bool {
        self.capture.end_vt_capture(pointer_id)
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
        ) && self.capture.pending_release == Some(event.pointer_id)
        {
            self.capture.pending_release = None;
            return TerminalEventOutcome {
                release_pointer: Some(event.pointer_id),
                ..TerminalEventOutcome::default()
            };
        }

        if matches!(
            event.phase,
            TerminalPointerPhase::Up | TerminalPointerPhase::Cancel
        ) && self.end_vt_capture(event.pointer_id)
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
            screen
                .cell_at_generation(cell.generation, cell.col)
                .and_then(|pressed_cell| {
                    pressed_cell
                        .hyperlink()
                        .map(|hyperlink| HyperlinkPress::Osc8 {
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
                        self.input_scale,
                        snapshot.rows,
                        snapshot.cols,
                        viewport,
                    )?;
                    let matched = crate::ext::implicit_url_at(&snapshot, row, col)?;
                    Some(HyperlinkPress::ImplicitUrl {
                        url: matched.url,
                        view_start_generation: snapshot.view_start_generation(),
                    })
                })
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
                    hyperlink.and_then(|press| match press {
                        HyperlinkPress::Osc8 {
                            cell,
                            hyperlink,
                            pressed_cell,
                        } => {
                            let release =
                                self.pixel_to_cell_in_screen(event.position, screen, viewport);
                            let original_cell =
                                screen.cell_at_generation(cell.generation, cell.col);
                            let original =
                                screen.hyperlink_at_generation(cell.generation, cell.col);
                            let released =
                                screen.hyperlink_at_generation(release.generation, release.col);
                            match (original_cell, original, released) {
                                (
                                    Some(current_cell),
                                    Some((original_id, uri)),
                                    Some((released_id, _)),
                                ) if *current_cell == pressed_cell
                                    && original_id == hyperlink
                                    && released_id == hyperlink =>
                                {
                                    Some(uri.to_owned())
                                }
                                _ => None,
                            }
                        }
                        HyperlinkPress::ImplicitUrl {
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
                                self.input_scale,
                                snapshot.rows,
                                snapshot.cols,
                                viewport,
                            )?;
                            let matched = crate::ext::implicit_url_at(&snapshot, row, col)?;
                            (matched.url == url).then_some(url)
                        }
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
mod tests {
    use super::*;
    use crate::content_anchor::AnchorMutation;
    use crate::layout::RenderViewport;

    fn viewport() -> RenderViewport {
        RenderViewport::with_padding(10.0, 20.0, 0.0)
    }

    fn selection_fixture() -> (Screen, PointerInteraction) {
        let mut screen = Screen::new(2, 10);
        for ch in "abcdefghij".chars() {
            screen.write_char(ch);
        }
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        (screen, pointer)
    }

    fn pointer_event(
        position: (f32, f32),
        phase: TerminalPointerPhase,
        pointer_id: u64,
    ) -> TerminalPointerEvent {
        TerminalPointerEvent::new(position, phase, TerminalPointerButton::Left, pointer_id)
    }

    #[test]
    fn visible_bounds_preserve_zero_width_and_resize_provenance() {
        let (mut screen, mut pointer) = selection_fixture();
        let prepared_screen = screen.prepare_resize(2, 10).unwrap();
        let initial_revision = pointer.mutation_revision();
        assert_eq!(pointer.bounds(), None);
        assert_eq!(pointer.prepare_resize(&prepared_screen).bounds(), None);
        assert_eq!(pointer.mutation_revision(), initial_revision);

        let now = Instant::now();
        let pressed = pointer.handle_pointer(
            &mut screen,
            pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 7),
            now,
        );
        assert!(!pressed.redraw);
        assert_eq!(pressed.capture_pointer, Some(7));
        let click_revision = pointer.mutation_revision();
        assert!(
            pointer.selection.bounds().is_some(),
            "the model exposes zero-width bounds"
        );
        assert_eq!(pointer.bounds(), None);
        assert_eq!(pointer.prepare_resize(&prepared_screen).bounds(), None);
        assert_eq!(pointer.mutation_revision(), click_revision);

        let dragged = pointer.handle_pointer(
            &mut screen,
            pointer_event((41.0, 1.0), TerminalPointerPhase::Move, 7),
            now,
        );
        assert!(dragged.redraw);
        let expected = Some(SelectionBounds {
            start_row: 0,
            start_col: 1,
            end_row: 0,
            end_col: 4,
            mode: crate::model::SelectionMode::Linear,
        });
        let drag_revision = pointer.mutation_revision();
        let prepared_pointer = pointer.prepare_resize(&prepared_screen);
        assert_eq!(pointer.bounds(), expected);
        let resized = prepared_pointer.bounds().unwrap();
        assert_eq!((resized.start_col, resized.end_col), (1, 4));
        assert_eq!(resized.start_row, resized.end_row);
        assert_eq!(pointer.mutation_revision(), drag_revision);
        screen.commit_resize(prepared_screen);
        pointer.commit_resize(prepared_pointer);
        assert_eq!(pointer.bounds(), Some(resized));
        assert_ne!(pointer.mutation_revision(), drag_revision);
        pointer.handle_pointer(
            &mut screen,
            pointer_event((41.0, 1.0), TerminalPointerPhase::Up, 7),
            now,
        );

        // Replacing a visible selection with a click must redraw; a subsequent
        // double-click must redraw again when the new selection becomes visible.
        let later = now + std::time::Duration::from_secs(1);
        let click = pointer_event((61.0, 1.0), TerminalPointerPhase::Down, 8);
        let replaced = pointer.handle_pointer(&mut screen, click, later);
        assert!(replaced.redraw);
        assert_eq!(pointer.bounds(), None);
        pointer.handle_pointer(
            &mut screen,
            pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 8),
            later,
        );
        let selected = pointer.handle_pointer(&mut screen, click, later);
        assert!(selected.redraw);
        assert!(pointer.bounds().is_some());
        pointer.handle_pointer(
            &mut screen,
            pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 8),
            later,
        );
        let reselected = pointer.handle_pointer(&mut screen, click, later);
        assert!(reselected.redraw);
        assert!(pointer.bounds().is_some());
    }

    #[test]
    fn alternate_entry_discards_orphaned_selection_without_losing_release_or_vt_capture() {
        let (mut screen, mut pointer) = selection_fixture();
        let now = Instant::now();
        let down = pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 7);
        pointer.handle_pointer(&mut screen, down, now);
        pointer.handle_pointer(
            &mut screen,
            pointer_event((41.0, 1.0), TerminalPointerPhase::Move, 7),
            now,
        );
        pointer.parked_alt_selection = Some((*pointer.selection).clone());
        pointer.prepare_mouse_event(down);
        pointer.begin_vt_capture(99);
        assert!(!screen.has_parked_alt());

        pointer.apply_alt_transition(&mut screen, AltScreenAction::Enter { clear: false });
        assert!(screen.is_alt());
        assert_eq!(pointer.bounds(), None);
        assert!(pointer.parked_alt_selection.is_none());
        assert_eq!(pointer.capture.mouse_buttons, 0);
        assert!(pointer.end_vt_capture(99));
        let released = pointer.handle_pointer(
            &mut screen,
            pointer_event((41.0, 1.0), TerminalPointerPhase::Up, 7),
            now,
        );
        assert_eq!(released.release_pointer, Some(7));
    }

    #[test]
    fn unrelated_pointer_events_preserve_a_hyperlink_press() {
        let mut screen = Screen::new(2, 10);
        screen.open_hyperlink("https://example.test".to_owned(), None);
        screen.write_char('a');
        screen.write_char('\u{301}');
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let now = Instant::now();
        pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 7),
            now,
        );

        for phase in [
            TerminalPointerPhase::Move,
            TerminalPointerPhase::Up,
            TerminalPointerPhase::Cancel,
        ] {
            let outcome =
                pointer.handle_pointer(&mut screen, pointer_event((31.0, 1.0), phase, 8), now);
            assert!(!outcome.redraw);
            assert_eq!(outcome.release_pointer, None);
            assert_eq!(outcome.hyperlink_activation, None);
            assert!(matches!(
                pointer.capture.active.as_ref(),
                Some(ActivePointer::Selection {
                    pointer_id: 7,
                    hyperlink: Some(_),
                })
            ));
        }

        // A same-cell move must not discard the pending hyperlink either.
        let moved = pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Move, 7),
            now,
        );
        assert!(!moved.redraw);
        let released = pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Up, 7),
            now,
        );
        assert_eq!(released.release_pointer, Some(7));
        assert_eq!(
            released.hyperlink_activation.as_deref(),
            Some("https://example.test")
        );
        assert!(!pointer.has_active_pointer());
    }

    #[test]
    fn scrollbar_moves_keep_capture_and_only_the_matching_pointer_can_release_it() {
        let mut screen = Screen::new(2, 10);
        for _ in 0..10 {
            screen.newline();
        }
        let mut pointer = PointerInteraction::new();
        let mut viewport = viewport();
        viewport.allocation_size = (100, 100);
        pointer.set_viewport(viewport);
        pointer.capture.active = Some(ActivePointer::Scrollbar {
            pointer_id: 7,
            grab_offset: 3.0,
        });
        let now = Instant::now();
        let moved = pointer.handle_pointer(
            &mut screen,
            pointer_event((99.0, 3.0), TerminalPointerPhase::Move, 7),
            now,
        );
        assert!(moved.redraw);
        assert_eq!(screen.view_offset(), screen.scroll_count());
        assert_eq!(
            pointer.capture.active,
            Some(ActivePointer::Scrollbar {
                pointer_id: 7,
                grab_offset: 3.0,
            })
        );

        for phase in [
            TerminalPointerPhase::Move,
            TerminalPointerPhase::Up,
            TerminalPointerPhase::Cancel,
        ] {
            let outcome =
                pointer.handle_pointer(&mut screen, pointer_event((99.0, 100.0), phase, 8), now);
            assert!(!outcome.redraw);
            assert_eq!(outcome.release_pointer, None);
            assert_eq!(screen.view_offset(), screen.scroll_count());
            assert!(pointer.has_active_pointer());
        }

        let cancelled = pointer.handle_pointer(
            &mut screen,
            pointer_event((99.0, 100.0), TerminalPointerPhase::Cancel, 7),
            now,
        );
        assert!(cancelled.redraw);
        assert_eq!(cancelled.release_pointer, Some(7));
        assert!(!pointer.has_active_pointer());
    }

    #[test]
    fn should_release_reported_pointer_capture_on_focus_cancel() {
        let mut pointer = PointerInteraction::new();
        pointer.begin_vt_capture(42);
        assert!(pointer.has_active_pointer());

        let outcome = pointer.cancel();

        assert_eq!(outcome.release_pointer, Some(42));
        assert!(!pointer.has_active_pointer());
    }

    #[test]
    fn should_select_cells_when_a_local_pointer_drag_moves_between_cells() {
        // Arrange
        let (mut screen, mut pointer) = selection_fixture();
        let now = Instant::now();

        // Act
        let pressed = pointer.handle_pointer(
            &mut screen,
            pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 7),
            now,
        );
        assert!(pointer.bounds().is_none());
        let moved = pointer.handle_pointer(
            &mut screen,
            pointer_event((61.0, 1.0), TerminalPointerPhase::Move, 7),
            now,
        );
        let released = pointer.handle_pointer(
            &mut screen,
            pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 7),
            now,
        );

        // Assert
        assert_eq!(pressed.capture_pointer, Some(7));
        assert!(moved.redraw);
        assert_eq!(released.release_pointer, Some(7));
        assert_eq!(
            pointer.bounds(),
            Some(SelectionBounds {
                start_row: 0,
                start_col: 1,
                end_row: 0,
                end_col: 6,
                mode: crate::model::SelectionMode::Linear,
            })
        );
    }

    #[test]
    fn invalidated_active_selection_releases_capture_on_followup_up() {
        let (mut screen, mut pointer) = selection_fixture();
        let now = Instant::now();
        pointer.handle_pointer(
            &mut screen,
            pointer_event((11.0, 1.0), TerminalPointerPhase::Down, 77),
            now,
        );
        pointer.handle_pointer(
            &mut screen,
            pointer_event((61.0, 1.0), TerminalPointerPhase::Move, 77),
            now,
        );
        let mut mutations = AnchorMutationBatch::default();
        mutations.push(AnchorMutation::InvalidateAll);
        let projection = screen.content_projection().unwrap();

        assert!(pointer.reconcile_selection(&mutations, &projection));
        assert!(pointer.has_active_pointer());
        let outcome = pointer.handle_pointer(
            &mut screen,
            pointer_event((61.0, 1.0), TerminalPointerPhase::Up, 77),
            now,
        );

        assert_eq!(outcome.release_pointer, Some(77));
        assert!(!pointer.has_active_pointer());
    }

    #[test]
    fn should_select_a_word_when_the_same_cell_is_double_clicked_locally() {
        // Arrange
        let (mut screen, mut pointer) = selection_fixture();
        let now = Instant::now();
        let event = pointer_event((31.0, 1.0), TerminalPointerPhase::Down, 1);
        let release = pointer_event((31.0, 1.0), TerminalPointerPhase::Up, 1);
        pointer.handle_pointer(&mut screen, event, now);
        pointer.handle_pointer(&mut screen, release, now);

        // Act
        pointer.handle_pointer(&mut screen, event, now);

        // Assert
        assert_eq!(
            pointer.bounds(),
            Some(SelectionBounds {
                start_row: 0,
                start_col: 0,
                end_row: 0,
                end_col: 9,
                mode: crate::model::SelectionMode::Linear,
            })
        );
        assert!(pointer.has_non_empty_selection());
    }

    #[test]
    fn should_select_the_full_line_when_the_same_cell_is_triple_clicked_locally() {
        // Arrange
        let (mut screen, mut pointer) = selection_fixture();
        let now = Instant::now();
        let event = pointer_event((31.0, 1.0), TerminalPointerPhase::Down, 1);
        let release = pointer_event((31.0, 1.0), TerminalPointerPhase::Up, 1);
        for _ in 0..2 {
            pointer.handle_pointer(&mut screen, event, now);
            pointer.handle_pointer(&mut screen, release, now);
        }

        // Act
        pointer.handle_pointer(&mut screen, event, now);

        // Assert
        assert_eq!(
            pointer.bounds(),
            Some(SelectionBounds {
                start_row: 0,
                start_col: 0,
                end_row: 0,
                end_col: 9,
                mode: crate::model::SelectionMode::Linear,
            })
        );
    }

    #[test]
    fn should_activate_same_hyperlink_on_plain_click_and_suppress_drag_or_replacement() {
        let mut screen = Screen::new(2, 10);
        screen.open_hyperlink("https://example.test".to_owned(), None);
        screen.write_char('a');
        screen.write_char('b');
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let now = Instant::now();

        pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 7),
            now,
        );
        let clicked = pointer.handle_pointer(
            &mut screen,
            pointer_event((11.0, 1.0), TerminalPointerPhase::Up, 7),
            now,
        );
        assert_eq!(
            clicked.hyperlink_activation.as_deref(),
            Some("https://example.test")
        );

        pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 70),
            now,
        );
        let non_primary_release = pointer.handle_pointer(
            &mut screen,
            TerminalPointerEvent::new(
                (11.0, 1.0),
                TerminalPointerPhase::Up,
                TerminalPointerButton::Right,
                70,
            ),
            now,
        );
        assert!(non_primary_release.hyperlink_activation.is_none());

        pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 8),
            now,
        );
        pointer.handle_pointer(
            &mut screen,
            pointer_event((31.0, 1.0), TerminalPointerPhase::Move, 8),
            now,
        );
        let dragged = pointer.handle_pointer(
            &mut screen,
            pointer_event((11.0, 1.0), TerminalPointerPhase::Up, 8),
            now,
        );
        assert!(dragged.hyperlink_activation.is_none());

        pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 9),
            now,
        );
        screen.set_cursor_position(1, 1);
        screen.write_char('x');
        let replaced = pointer.handle_pointer(
            &mut screen,
            pointer_event((11.0, 1.0), TerminalPointerPhase::Up, 9),
            now,
        );
        assert!(replaced.hyperlink_activation.is_none());
    }

    #[test]
    fn cancel_consumes_local_vt_and_pending_releases_in_precedence_order() {
        let mut pointer = PointerInteraction::new();
        pointer.capture.active = Some(ActivePointer::Scrollbar {
            pointer_id: 1,
            grab_offset: 0.0,
        });
        pointer.capture.vt_capture = Some(2);
        pointer.capture.pending_release = Some(3);
        pointer.capture.mouse_buttons = 7;

        assert_eq!(pointer.cancel().release_pointer, Some(1));
        assert_eq!(pointer.capture.mouse_buttons, 0);
        assert_eq!(pointer.cancel().release_pointer, Some(2));
        assert_eq!(pointer.cancel().release_pointer, Some(3));
        assert!(!pointer.has_active_pointer());
    }

    #[test]
    fn pending_release_precedes_matching_vt_release() {
        let mut screen = Screen::new(2, 10);
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        pointer.capture.pending_release = Some(7);
        pointer.begin_vt_capture(7);
        let now = Instant::now();

        let pending = pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Up, 7),
            now,
        );
        assert_eq!(pending.release_pointer, Some(7));
        assert!(pointer.has_active_pointer());

        let vt = pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Cancel, 7),
            now,
        );
        assert_eq!(vt.release_pointer, Some(7));
        assert!(!pointer.has_active_pointer());
    }

    #[test]
    fn wheel_interrupts_only_local_capture() {
        let mut screen = Screen::new(2, 10);
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let now = Instant::now();
        pointer.handle_pointer(
            &mut screen,
            pointer_event((1.0, 1.0), TerminalPointerPhase::Down, 11),
            now,
        );
        pointer.begin_vt_capture(22);

        let wheel = pointer.handle_pointer(
            &mut screen,
            TerminalPointerEvent::new(
                (1.0, 1.0),
                TerminalPointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
                TerminalPointerButton::None,
                33,
            ),
            now,
        );

        assert_eq!(wheel.release_pointer, Some(11));
        assert_eq!(pointer.cancel().release_pointer, Some(22));
    }

    #[test]
    fn selection_invalidation_does_not_abort_active_scrollbar_drag() {
        let mut screen = Screen::new(2, 10);
        for _ in 0..4 {
            screen.write_char('a');
            screen.line_feed();
            screen.carriage_return();
        }
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let now = Instant::now();
        let snap = screen.terminal_snapshot();
        pointer.selection.press((0, 0), now, &snap);
        pointer.selection.drag_to((0, 3), &snap);
        pointer.selection.release();
        pointer.capture.active = Some(ActivePointer::Scrollbar {
            pointer_id: 42,
            grab_offset: 1.0,
        });

        let prepared = pointer.prepare_resize(&screen.prepare_resize(2, 5).unwrap());
        pointer.commit_resize(prepared);

        assert!(matches!(
            pointer.capture.active,
            Some(ActivePointer::Scrollbar { pointer_id: 42, .. })
        ));
    }

    fn ctrl_modifiers() -> crate::input::TerminalModifiers {
        crate::input::TerminalModifiers {
            ctrl: true,
            ..Default::default()
        }
    }

    #[test]
    fn implicit_url_requires_ctrl_click_and_ignores_plain_click_drag_and_scroll() {
        let mut screen = Screen::new(3, 18);
        for ch in "(https://ex.te/a).".chars() {
            screen.write_char(ch);
        }
        screen.line_feed();
        screen.carriage_return();
        for ch in "https://wrap.test/".chars() {
            screen.write_char(ch);
        }
        for ch in "longpath".chars() {
            screen.write_char(ch);
        }
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let mut now = Instant::now();
        let gap = std::time::Duration::from_secs(1);

        // Plain click does not activate bare URL.
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1),
            now,
        );
        let plain = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 1),
            now,
        );
        assert_eq!(plain.hyperlink_activation, None);

        // Ctrl+Click activates trimmed URL.
        now += gap;
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 2)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        let ctrl_click = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 2)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        assert_eq!(
            ctrl_click.hyperlink_activation.as_deref(),
            Some("https://ex.te/a")
        );

        // Releasing without Ctrl suppresses activation.
        now += gap;
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 3)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        let released_no_ctrl = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 3),
            now,
        );
        assert_eq!(released_no_ctrl.hyperlink_activation, None);

        // Ctrl+drag suppresses activation.
        now += gap;
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 4)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        pointer.handle_pointer(
            &mut screen,
            pointer_event((65.0, 1.0), TerminalPointerPhase::Move, 4)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        let dragged = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 4)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        assert_eq!(dragged.hyperlink_activation, None);

        // Soft-wrapped URL activates from either row.
        now += gap;
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 21.0), TerminalPointerPhase::Down, 5)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        let wrapped = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 41.0), TerminalPointerPhase::Up, 5)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        assert_eq!(
            wrapped.hyperlink_activation.as_deref(),
            Some("https://wrap.test/longpath")
        );

        // Scrolling between Ctrl+Down and Ctrl+Up suppresses activation.
        now += gap;
        screen.line_feed();
        screen.carriage_return();
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 6)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        screen.scroll_up(1);
        let scrolled = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 6)
                .with_modifiers(ctrl_modifiers()),
            now,
        );
        assert_eq!(scrolled.hyperlink_activation, None);
    }

    #[test]
    fn osc8_hyperlink_takes_precedence_over_implicit_url_on_plain_click() {
        let mut screen = Screen::new(2, 24);
        screen.open_hyperlink("https://override.test".to_owned(), None);
        for ch in "https://text.test".chars() {
            screen.write_char(ch);
        }
        screen.close_hyperlink();
        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let now = Instant::now();
        let gap = std::time::Duration::from_secs(1);

        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1),
            now,
        );
        let plain = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 1),
            now,
        );
        assert_eq!(
            plain.hyperlink_activation.as_deref(),
            Some("https://override.test")
        );

        // Even with Ctrl held, OSC 8 still wins over bare URL text.
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 2)
                .with_modifiers(ctrl_modifiers()),
            now + gap,
        );
        let ctrl = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 2)
                .with_modifiers(ctrl_modifiers()),
            now + gap,
        );
        assert_eq!(
            ctrl.hyperlink_activation.as_deref(),
            Some("https://override.test")
        );
    }

    #[test]
    fn vt_mouse_reporting_suppresses_implicit_ctrl_click() {
        let mut terminal =
            crate::Terminal::new_headless_with_io(3, 24, std::io::empty(), std::io::sink(), || {
                true
            });
        terminal.put_str("\x1b[?1000hhttps://example.test");
        let metrics = crate::render::TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 18.0,
            underline_thickness: 1.0,
            strikethrough_position: 10.0,
            strikethrough_thickness: 1.0,
        };
        let target = crate::render::RenderTarget::new((0.0, 0.0), (240, 60), (240, 60));
        terminal.set_input_geometry(target, &metrics);

        let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1)
                .with_modifiers(ctrl_modifiers()),
        ));
        let outcome = terminal
            .handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
                pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 1)
                    .with_modifiers(ctrl_modifiers()),
            ))
            .expect("vt mouse event handled");
        assert_eq!(outcome.hyperlink_activation, None);
    }

    fn alt_modifiers() -> crate::input::TerminalModifiers {
        crate::input::TerminalModifiers {
            alt: true,
            ..crate::input::TerminalModifiers::default()
        }
    }

    #[test]
    fn alt_left_down_latches_block_mode_through_alt_release_and_suppresses_hyperlinks() {
        let mut screen = Screen::new(3, 24);
        screen.open_hyperlink("https://override.test".to_owned(), None);
        for ch in "https://text.test".chars() {
            screen.write_char(ch);
        }
        screen.close_hyperlink();

        let mut pointer = PointerInteraction::new();
        pointer.set_viewport(viewport());
        let now = Instant::now();

        // Alt+left-down on an OSC 8 link latches Block mode.
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1)
                .with_modifiers(alt_modifiers()),
            now,
        );
        // Releasing Alt mid-drag keeps Block mode active.
        pointer.handle_pointer(
            &mut screen,
            pointer_event((55.0, 41.0), TerminalPointerPhase::Move, 1),
            now,
        );
        assert_eq!(pointer.bounds(), Some(SelectionBounds::block(0, 1, 2, 5)));

        let released = pointer.handle_pointer(
            &mut screen,
            pointer_event((55.0, 41.0), TerminalPointerPhase::Up, 1),
            now,
        );
        assert_eq!(released.hyperlink_activation, None);
        assert_eq!(pointer.bounds(), Some(SelectionBounds::block(0, 1, 2, 5)));

        // Alt+click without drag also suppresses hyperlink activation and clears selection.
        let gap = std::time::Duration::from_secs(1);
        pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 2)
                .with_modifiers(alt_modifiers()),
            now + gap,
        );
        let clicked = pointer.handle_pointer(
            &mut screen,
            pointer_event((15.0, 1.0), TerminalPointerPhase::Up, 2).with_modifiers(alt_modifiers()),
            now + gap,
        );
        assert_eq!(clicked.hyperlink_activation, None);
        assert_eq!(pointer.bounds(), None);
    }

    #[test]
    fn vt_mouse_reporting_takes_precedence_over_alt_drag_block_selection() {
        let mut terminal =
            crate::Terminal::new_headless_with_io(3, 24, std::io::empty(), std::io::sink(), || {
                true
            });
        terminal.put_str("\x1b[?1000hhello world\r\nsecond line");
        let metrics = crate::render::TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 18.0,
            underline_thickness: 1.0,
            strikethrough_position: 10.0,
            strikethrough_thickness: 1.0,
        };
        let target = crate::render::RenderTarget::new((0.0, 0.0), (240, 60), (240, 60));
        terminal.set_input_geometry(target, &metrics);

        let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
            pointer_event((15.0, 1.0), TerminalPointerPhase::Down, 1)
                .with_modifiers(alt_modifiers()),
        ));
        let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
            pointer_event((55.0, 21.0), TerminalPointerPhase::Move, 1)
                .with_modifiers(alt_modifiers()),
        ));
        let _ = terminal.handle_event_with_outcome(crate::input::TerminalEvent::Pointer(
            pointer_event((55.0, 21.0), TerminalPointerPhase::Up, 1)
                .with_modifiers(alt_modifiers()),
        ));
        assert_eq!(terminal.pointer.bounds(), None);
    }
}

#[cfg(test)]
mod mouse_tests;
