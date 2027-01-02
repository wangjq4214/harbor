//! Pointer, focus, shortcut, and keyboard event routing over the fiber tree.

mod focus;
mod hit_test;

use crate::effects::{CursorEffect, CursorShape};
use crate::fiber::{FiberArena, FiberId};
use crate::input::event::{
    FocusEvent, Key, KeyboardEvent, PointerBoundaryKind, PointerButton, PointerEvent, PointerPhase,
    UiEvent,
};
use crate::input::event_ctx::{EventCommand, EventCtx, EventHandled, EventPhase};
use crate::input::state::InputState;
use crate::layout::Point;
use crate::scene::primitive::ExternalDrawId;
use crate::widgets::shortcut_map::KeyChord;
use std::any::Any;

const MAX_FOCUS_TRANSITION_DEPTH: u8 = 8;

/// Distinct invalidation requested by event routing without forcing a rebuild.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EventInvalidation {
    pub(crate) layout: bool,
    pub(crate) paint: bool,
}

impl EventInvalidation {
    pub(crate) const NONE: Self = Self {
        layout: false,
        paint: false,
    };
    pub(crate) const PAINT: Self = Self {
        layout: false,
        paint: true,
    };
    pub(crate) const LAYOUT: Self = Self {
        layout: true,
        paint: true,
    };

    pub(crate) fn any(self) -> bool {
        self.layout || self.paint
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.layout |= other.layout;
        self.paint |= other.paint;
    }

    pub(crate) fn merged(mut self, other: Self) -> Self {
        self.merge(other);
        self
    }
}

/// Tracks preedit ownership across focus shifts and tree rebuilds so a retired
/// session swallows a trailing commit even if focus returns to the same fiber.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImeSession {
    Inactive,
    Active(FiberId),
    Retired,
}

/// A canceled action retains only its key ownership until release/new press.
struct ConsumedShortcut {
    key: Key,
    alt_key: Option<Key>,
    action: Option<(FiberId, Box<dyn Any>)>,
    editor: Option<FiberId>,
}

impl ConsumedShortcut {
    fn matches_key(&self, key: Key) -> bool {
        let normalized = KeyChord::new(key, Default::default()).key();
        self.key == normalized || self.alt_key == Some(normalized)
    }
}

/// Owns input state and routes UI events through capture → target → bubble.
pub(crate) struct EventRouter {
    input: InputState,
    // Keep logical focus for restoration without activating a widget in a blurred window.
    window_focused: bool,
    pending_clipboard: Option<String>,
    pending_editor_clipboard: Option<crate::effects::EditorClipboardRequest>,
    clipboard_target: Option<(u64, FiberId)>,
    ime_session: ImeSession,
    pending_cursor: Option<CursorEffect>,
    hover_path: Vec<FiberId>,
    last_cursor: Option<CursorShape>,
    pending_focus_handle: Option<u64>,
    pending_reveal: Option<FiberId>,
    layout_available: bool,
    last_focus_scope: Option<FiberId>,
    pending_external_input: Vec<(ExternalDrawId, UiEvent)>,
    pending_layout_fibers: Vec<FiberId>,
    pending_paint_fibers: Vec<FiberId>,
    // A consumed key-down owns its repeats and release even after shortcut rebuild.
    consumed_shortcuts: Vec<ConsumedShortcut>,
}

impl EventRouter {
    pub(crate) fn new() -> Self {
        Self {
            input: InputState::new(),
            window_focused: true,
            pending_clipboard: None,
            pending_editor_clipboard: None,
            clipboard_target: None,
            ime_session: ImeSession::Inactive,
            pending_cursor: None,
            hover_path: Vec::new(),
            last_cursor: None,
            pending_focus_handle: None,
            pending_reveal: None,
            layout_available: false,
            last_focus_scope: None,
            pending_external_input: Vec::new(),
            pending_layout_fibers: Vec::new(),
            pending_paint_fibers: Vec::new(),
            consumed_shortcuts: Vec::new(),
        }
    }

    fn retire_ime(&mut self) {
        if !matches!(self.ime_session, ImeSession::Inactive) {
            self.ime_session = ImeSession::Retired;
        }
    }

    pub(crate) fn retire_ime_from(&mut self, previous: &Self) {
        if !matches!(previous.ime_session, ImeSession::Inactive) {
            self.ime_session = ImeSession::Retired;
        }
    }

    /// Cancel actions without leaking an already consumed press's repeat/release.
    pub(crate) fn cancel_shortcut_actions(&mut self) {
        for shortcut in &mut self.consumed_shortcuts {
            shortcut.action = None;
            shortcut.editor = None;
        }
    }

    /// A native non-repeat key-down starts a new physical press. Gates may have
    /// dropped the previous release, so stale ownership must not capture this one.
    #[cfg(feature = "winit")]
    pub(crate) fn begin_key_press(&mut self, key: Key) {
        let key = KeyChord::new(key, Default::default()).key();
        self.consumed_shortcuts
            .retain(|shortcut| shortcut.key != key);
    }

    /// Gates visibility requests on geometry from the latest layout attempt.
    pub(crate) fn set_layout_available(&mut self, available: bool) {
        self.layout_available = available;
    }

    pub(crate) fn input(&self) -> &InputState {
        &self.input
    }

    pub(crate) fn take_clipboard(&mut self) -> Option<String> {
        self.pending_clipboard.take()
    }

    pub(crate) fn take_editor_clipboard(
        &mut self,
    ) -> Option<crate::effects::EditorClipboardRequest> {
        self.pending_editor_clipboard.take()
    }

    pub(crate) fn complete_clipboard(
        &mut self,
        arena: &FiberArena,
        request: u64,
        result: Result<String, crate::effects::ClipboardEffectError>,
    ) -> EventInvalidation {
        let Some((id, target)) = self.clipboard_target else {
            return EventInvalidation::NONE;
        };
        if id != request {
            return EventInvalidation::NONE;
        }
        self.clipboard_target = None;
        if self.focused_event_target(arena) != Some(target) || !arena.contains(target) {
            return EventInvalidation::NONE;
        }
        self.route_to_single(arena, target, &UiEvent::Clipboard { request, result })
    }

    pub(crate) fn take_cursor(&mut self) -> Option<CursorEffect> {
        self.pending_cursor.take()
    }

    pub(crate) fn pending_focus_handle(&self) -> Option<u64> {
        self.pending_focus_handle
    }

    pub(crate) fn restore_pending_focus_handle(&mut self, handle: Option<u64>) {
        self.pending_focus_handle = handle;
    }

    pub(crate) fn drain_external_input(&mut self) -> Vec<(ExternalDrawId, UiEvent)> {
        std::mem::take(&mut self.pending_external_input)
    }

    pub(crate) fn take_layout_fibers(&mut self) -> Vec<FiberId> {
        std::mem::take(&mut self.pending_layout_fibers)
    }

    pub(crate) fn take_paint_fibers(&mut self) -> Vec<FiberId> {
        std::mem::take(&mut self.pending_paint_fibers)
    }

    /// Snapshot the public identity before reconciliation can unmount its Fiber.
    pub(crate) fn focused_handle(&self, arena: &FiberArena) -> Option<u64> {
        let mut focused = self.input.focused;
        while let Some(id) = focused {
            let fiber = arena.get(id)?;
            if let Some(handle) = fiber.view.as_ref()?.focus_metadata().and_then(|m| m.handle) {
                return Some(handle);
            }
            focused = fiber.parent;
        }
        None
    }

    /// Clears stale routing identities after reconciliation and resolves a pending
    /// public focus-handle request when its target has appeared.
    pub(crate) fn clear_dead_targets(
        &mut self,
        arena: &FiberArena,
        root: Option<FiberId>,
        previous_handle: Option<u64>,
    ) {
        let focus_visible = self.input.focus_visible();
        let focused_became_invalid = self.input.clear_focus_if(|focused| {
            arena
                .get(focused)
                .and_then(|fiber| fiber.view.as_ref())
                .and_then(|view| view.focus_metadata())
                .is_none_or(|metadata| !metadata.enabled)
        });
        self.hover_path.retain(|id| arena.contains(*id));
        self.input.clear_capture_if(|id| {
            arena
                .get(id)
                .and_then(|fiber| fiber.view.as_ref())
                .is_some_and(|view| view.permits_pointer_capture())
        });
        self.input.hovered = self.hover_path.last().copied();
        self.refresh_hover_cursor(arena);
        if focused_became_invalid && self.pending_focus_handle.is_none() {
            // A remounted/reparented focus target keeps its public identity, not its
            // stale FiberId. Explicit requests still win; vanished handles fall back.
            let restored = previous_handle
                .zip(root)
                .and_then(|(handle, root)| Self::find_by_focus_handle(arena, root, handle));
            let fallback = restored.or_else(|| {
                self.last_focus_scope
                    .filter(|scope| arena.contains(*scope))
                    .and_then(|scope| Self::find_next_focusable(arena, scope, None, true))
            });
            self.transition_focus_with_visibility(arena, fallback, focus_visible);
        }
        if let (Some(handle), Some(root)) = (self.pending_focus_handle, root)
            && let Some(target) = Self::find_by_focus_handle(arena, root, handle)
        {
            self.pending_focus_handle = None;
            self.transition_focus_with_visibility(arena, Some(target), true);
        }
    }

    pub(crate) fn request_focus_handle(
        &mut self,
        arena: &FiberArena,
        root: Option<FiberId>,
        handle: u64,
    ) -> EventInvalidation {
        let Some(root) = root else {
            self.pending_focus_handle = Some(handle);
            return EventInvalidation::NONE;
        };
        if let Some(target) = Self::find_by_focus_handle(arena, root, handle) {
            self.pending_focus_handle = None;
            self.transition_focus_with_visibility(arena, Some(target), true)
        } else {
            self.pending_focus_handle = Some(handle);
            EventInvalidation::NONE
        }
    }

    /// Core event routing: hover bookkeeping → shortcut/focus pre-routing →
    /// capture → target → bubble → command application.
    pub(crate) fn route_event(
        &mut self,
        arena: &FiberArena,
        root_id: Option<FiberId>,
        event: &UiEvent,
    ) -> EventInvalidation {
        match event {
            UiEvent::ImePreedit(preedit) if !preedit.text.is_empty() => {
                self.ime_session = match self.focused_event_target(arena) {
                    Some(owner) => ImeSession::Active(owner),
                    None => ImeSession::Retired,
                };
            }
            UiEvent::Keyboard(KeyboardEvent::Ime(_)) => {
                match std::mem::replace(&mut self.ime_session, ImeSession::Inactive) {
                    ImeSession::Inactive => {}
                    ImeSession::Active(owner)
                        if Some(owner) == self.focused_event_target(arena) => {}
                    ImeSession::Active(_) | ImeSession::Retired => return EventInvalidation::PAINT,
                }
            }
            UiEvent::Focus(FocusEvent::Lost) => {
                self.window_focused = false;
                self.retire_ime();
            }
            UiEvent::Focus(FocusEvent::Gained | FocusEvent::GainedVisible) => {
                self.window_focused = true;
            }
            UiEvent::Keyboard(KeyboardEvent::KeyUp { key, .. }) => {
                if let Some(index) = self
                    .consumed_shortcuts
                    .iter()
                    .position(|shortcut| shortcut.matches_key(*key))
                {
                    self.consumed_shortcuts.remove(index);
                    return EventInvalidation::PAINT;
                }
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, .. }) => {
                if let Some(shortcut) = self
                    .consumed_shortcuts
                    .iter()
                    .find(|shortcut| shortcut.matches_key(*key))
                {
                    if let Some(editor) = shortcut.editor
                        && self.focused_event_target(arena) == Some(editor)
                        && arena.contains(editor)
                    {
                        return self.route_to_single(arena, editor, event);
                    }
                    // Preserve the original action across a binding rebuild. A
                    // lifecycle cancellation keeps ownership but never replays it.
                    if let Some((source, action)) = &shortcut.action {
                        let _ = self.invoke_action(arena, *source, action.as_ref());
                        let _ = self.finish_event(arena, EventCtx::new());
                    }
                    return EventInvalidation::PAINT;
                }
            }
            _ => {}
        }
        let Some(root_id) = root_id else {
            return EventInvalidation::NONE;
        };
        let active_modal = Self::active_modal_scope(arena, root_id);

        let mut hover_inv = EventInvalidation::NONE;
        match event {
            UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Move => {
                hover_inv = self.update_hover_path(
                    arena,
                    root_id,
                    pointer.pointer_id,
                    Some(pointer.position),
                );
            }
            UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Cancel => {
                hover_inv = self.update_hover_path(arena, root_id, pointer.pointer_id, None);
            }
            UiEvent::PointerBoundary(boundary) => {
                let position = match boundary.kind {
                    PointerBoundaryKind::Enter => boundary.position,
                    PointerBoundaryKind::Leave => None,
                };
                return self.update_hover_path(arena, root_id, boundary.pointer_id, position);
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key: Key::Tab,
                modifiers,
                ..
            }) if !modifiers.ctrl && !modifiers.alt && !modifiers.meta => {
                let focus_inside_modal = active_modal
                    .is_none_or(|modal| Self::is_descendant_of(arena, self.input.focused, modal));
                let focused_excludes_tab_traversal = focus_inside_modal
                    && self
                        .input
                        .focused
                        .and_then(|focused| arena.get(focused))
                        .and_then(|fiber| fiber.view.as_ref())
                        .and_then(|view| view.focus_metadata())
                        .is_some_and(|metadata| {
                            metadata.enabled && !metadata.participates_in_tab_traversal
                        });
                if !focused_excludes_tab_traversal {
                    return self.navigate_focus(arena, root_id, !modifiers.shift);
                }
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown {
                key,
                modifiers,
                metadata,
            }) => {
                let focus_inside_modal = active_modal
                    .is_none_or(|modal| Self::is_descendant_of(arena, self.input.focused, modal));
                if focus_inside_modal {
                    let fallback_key = metadata.unshifted_key.map(|unshifted| match *key {
                        Key::NumpadCharacter(_) => Key::NumpadCharacter(unshifted),
                        _ => Key::Character(unshifted),
                    });
                    let locally_owned = self
                        .focused_event_target(arena)
                        .and_then(|target| arena.get(target))
                        .and_then(|fiber| fiber.view.as_ref())
                        .is_some_and(|view| view.owns_editing_key(*key, *modifiers));
                    if !locally_owned
                        && let Some((source, action)) = self
                            .find_shortcut(arena, root_id, *key, *modifiers)
                            .or_else(|| {
                                if !modifiers.shift {
                                    return None;
                                }
                                self.find_shortcut(arena, root_id, fallback_key?, *modifiers)
                            })
                    {
                        let outcome = self.invoke_action(arena, source, action.as_ref());
                        if outcome == Some(crate::widgets::action_handler::ActionOutcome::Consumed)
                        {
                            let normalized_key = KeyChord::new(*key, Default::default()).key();
                            let alt_key = fallback_key
                                .map(|fk| KeyChord::new(fk, Default::default()).key())
                                .filter(|k| *k != normalized_key);
                            self.consumed_shortcuts.push(ConsumedShortcut {
                                key: normalized_key,
                                alt_key,
                                action: Some((source, action)),
                                editor: None,
                            });
                            let focus_inv =
                                if self.input.focused.is_some() && !self.input.focus_visible() {
                                    self.transition_focus_with_visibility(
                                        arena,
                                        self.input.focused,
                                        true,
                                    )
                                } else {
                                    EventInvalidation::NONE
                                };
                            let commands_inv = self.finish_event(arena, EventCtx::new());
                            return EventInvalidation::PAINT
                                .merged(focus_inv)
                                .merged(commands_inv);
                        }
                    }
                }
            }
            _ => {}
        }

        let target = match event {
            UiEvent::Pointer(pointer) => {
                if pointer.phase == PointerPhase::Cancel {
                    if let Some(captor) = self.input.captor(pointer.pointer_id) {
                        self.input.release_pointer(pointer.pointer_id);
                        if arena.contains(captor) {
                            return self.route_to_single(arena, captor, event).merged(hover_inv);
                        }
                    }
                    return hover_inv;
                }
                self.input
                    .captor(pointer.pointer_id)
                    .filter(|captor| arena.contains(*captor))
                    .or_else(|| Self::hit_test_walk(arena, root_id, pointer.position))
            }
            UiEvent::Keyboard(_) | UiEvent::ImePreedit(_) | UiEvent::Focus(_) => self.input.focused,
            UiEvent::Clipboard { .. } => return EventInvalidation::NONE,
            UiEvent::PointerBoundary(_) => None,
        };

        let target = if matches!(
            event,
            UiEvent::Keyboard(_) | UiEvent::ImePreedit(_) | UiEvent::Focus(_)
        ) {
            target.map(|target| Self::resolve_focused_event_target(arena, target))
        } else {
            target
        };
        let path = if target.is_none() && matches!(event, UiEvent::Keyboard(_) | UiEvent::Focus(_))
        {
            vec![root_id]
        } else {
            Self::build_ancestor_path(arena, target)
        };
        let ancestors = &path[..path.len().saturating_sub(1)];
        let mut ctx = EventCtx::new();

        let blocked_by_modal =
            active_modal.is_some_and(|modal| !Self::is_descendant_of(arena, target, modal));
        if !blocked_by_modal {
            'walk: {
                ctx.set_phase(EventPhase::Capture);
                for &ancestor_id in ancestors {
                    if Self::invoke_handler(arena, ancestor_id, event, &mut ctx)
                        == EventHandled::Handled
                    {
                        break 'walk;
                    }
                }

                ctx.set_phase(EventPhase::Target);
                if let Some(target) = target
                    && Self::invoke_handler(arena, target, event, &mut ctx) == EventHandled::Handled
                {
                    break 'walk;
                }

                ctx.set_phase(EventPhase::Bubble);
                for &ancestor_id in ancestors.iter().rev() {
                    if Self::invoke_handler(arena, ancestor_id, event, &mut ctx)
                        == EventHandled::Handled
                    {
                        break 'walk;
                    }
                }
            }
        }
        // Consumption only stops delivery. Always commit this walk, even when
        // an earlier, independently delivered hover notification requested paint.
        let event_inv = self.finish_event(arena, ctx);
        // Re-query dynamic hover cursors after the event handler has run so
        // same-turn pointer moves and modifier key transitions update immediately.
        self.refresh_hover_cursor(arena);
        hover_inv.merged(event_inv)
    }

    pub(crate) fn route_to_single(
        &mut self,
        arena: &FiberArena,
        fiber_id: FiberId,
        event: &UiEvent,
    ) -> EventInvalidation {
        let mut ctx = EventCtx::new();
        Self::invoke_handler(arena, fiber_id, event, &mut ctx);
        self.finish_event(arena, ctx)
    }

    pub(crate) fn finish_event(&mut self, arena: &FiberArena, ctx: EventCtx) -> EventInvalidation {
        self.finish_event_with_depth(arena, ctx, 0)
    }

    fn finish_event_with_depth(
        &mut self,
        arena: &FiberArena,
        mut ctx: EventCtx,
        focus_depth: u8,
    ) -> EventInvalidation {
        if let Some((key, editor)) = ctx.take_consumed_key() {
            let key = KeyChord::new(key, Default::default()).key();
            if !self.consumed_shortcuts.iter().any(|press| press.key == key) {
                self.consumed_shortcuts.push(ConsumedShortcut {
                    key,
                    alt_key: None,
                    action: None,
                    editor,
                });
            }
        }
        if let Some(request) = ctx.take_editor_clipboard()
            && let Some(target) = ctx.current_fiber()
        {
            self.clipboard_target = Some((request.id, target));
            self.pending_editor_clipboard = Some(request);
        }
        if let Some(text) = ctx.take_clipboard_write() {
            self.pending_clipboard = Some(text);
        }
        self.pending_layout_fibers.extend(ctx.take_layout_fibers());
        self.pending_paint_fibers.extend(ctx.take_paint_fibers());
        let external = ctx.take_external_input();
        if !external.is_empty() {
            self.pending_external_input.extend(external);
        }
        let mut target_focus = self.input.focused;
        let mut target_visible = self.input.focus_visible;
        let mut pointer_commands = Vec::new();

        for cmd in ctx.take_commands() {
            match cmd {
                EventCommand::RequestFocus(id) => {
                    if target_focus != Some(id) {
                        target_focus = Some(id);
                        target_visible = true;
                    }
                }
                EventCommand::RequestFocusWithVisibility { id, focus_visible } => {
                    target_focus = Some(id);
                    target_visible = focus_visible;
                }
                command @ (EventCommand::CapturePointer { .. }
                | EventCommand::ReleasePointer(_)) => {
                    pointer_commands.push(command);
                }
            }
        }

        let focus_inv = if focus_depth < MAX_FOCUS_TRANSITION_DEPTH {
            self.transition_focus_inner(arena, target_focus, target_visible, focus_depth)
        } else {
            EventInvalidation::NONE
        };
        // Retire the old focus's gesture before installing this event's new
        // capture. Its FocusLost release must not revoke the new press.
        let mut cancel_inv = EventInvalidation::NONE;
        for command in pointer_commands {
            match command {
                EventCommand::CapturePointer { pointer_id, captor } => {
                    let previous = self.input.captor(pointer_id);
                    self.input.capture_pointer(pointer_id, captor);
                    if let Some(old) = previous
                        && old != captor
                        && arena.contains(old)
                    {
                        let mut cancel_ctx = EventCtx::new();
                        cancel_ctx.set_phase(EventPhase::Target);
                        Self::invoke_handler(
                            arena,
                            old,
                            &UiEvent::Pointer(PointerEvent::new(
                                Point::ZERO,
                                PointerPhase::Cancel,
                                PointerButton::Left,
                                pointer_id,
                            )),
                            &mut cancel_ctx,
                        );
                        self.pending_layout_fibers
                            .extend(cancel_ctx.take_layout_fibers());
                        self.pending_paint_fibers
                            .extend(cancel_ctx.take_paint_fibers());
                        cancel_inv.merge(EventInvalidation {
                            layout: cancel_ctx.needs_layout(),
                            paint: cancel_ctx.needs_paint(),
                        });
                    }
                }
                EventCommand::ReleasePointer(pointer_id) => {
                    self.input.release_pointer(pointer_id);
                }
                EventCommand::RequestFocus(_) | EventCommand::RequestFocusWithVisibility { .. } => {
                }
            }
        }
        EventInvalidation {
            layout: ctx.needs_layout(),
            paint: ctx.needs_paint(),
        }
        .merged(focus_inv)
        .merged(cancel_inv)
    }

    fn update_hover_path(
        &mut self,
        arena: &FiberArena,
        root: FiberId,
        pointer_id: u64,
        position: Option<Point>,
    ) -> EventInvalidation {
        let active_modal = Self::active_modal_scope(arena, root);
        let next_path = position
            .and_then(|point| Self::hit_test_walk(arena, root, point))
            .filter(|target| {
                active_modal.is_none_or(|modal| Self::is_descendant_of(arena, Some(*target), modal))
            })
            .map(|target| Self::build_ancestor_path(arena, Some(target)))
            .unwrap_or_default();
        let common = self
            .hover_path
            .iter()
            .zip(&next_path)
            .take_while(|(left, right)| left == right)
            .count();

        let leaving: Vec<_> = self.hover_path[common..].iter().rev().copied().collect();
        let entering: Vec<_> = next_path[common..].to_vec();
        let mut inv = EventInvalidation::NONE;
        for fiber in leaving {
            if Self::accepts_pointer_boundaries(arena, fiber) {
                inv.merge(self.route_to_single(
                    arena,
                    fiber,
                    &UiEvent::PointerBoundary(crate::input::event::PointerBoundaryEvent {
                        pointer_id,
                        position,
                        kind: PointerBoundaryKind::Leave,
                    }),
                ));
            }
        }
        for fiber in entering {
            if Self::accepts_pointer_boundaries(arena, fiber) {
                inv.merge(self.route_to_single(
                    arena,
                    fiber,
                    &UiEvent::PointerBoundary(crate::input::event::PointerBoundaryEvent {
                        pointer_id,
                        position,
                        kind: PointerBoundaryKind::Enter,
                    }),
                ));
            }
        }
        self.hover_path = next_path;
        self.input.hovered = self.hover_path.last().copied();

        self.refresh_hover_cursor(arena);
        inv
    }

    fn refresh_hover_cursor(&mut self, arena: &FiberArena) {
        let cursor = self.hover_path.iter().rev().find_map(|fiber| {
            arena
                .get(*fiber)
                .and_then(|fiber| fiber.view.as_ref())
                .and_then(|view| view.pointer_cursor())
        });
        self.set_cursor(cursor);
    }

    fn set_cursor(&mut self, cursor: Option<CursorShape>) {
        if cursor != self.last_cursor {
            self.pending_cursor = Some(match cursor {
                Some(shape) => CursorEffect::Set(shape),
                None => CursorEffect::Reset,
            });
            self.last_cursor = cursor;
        }
    }

    fn find_shortcut(
        &self,
        arena: &FiberArena,
        root: FiberId,
        key: Key,
        modifiers: crate::input::event::Modifiers,
    ) -> Option<(FiberId, Box<dyn Any>)> {
        let chord = KeyChord::new(key, modifiers);
        if self.input.focused.is_some() {
            return Self::build_ancestor_path(arena, self.input.focused)
                .into_iter()
                .rev()
                .find_map(|source| {
                    arena
                        .get(source)
                        .and_then(|fiber| fiber.view.as_ref())
                        .and_then(|view| view.as_action_provider())
                        .and_then(|provider| provider.shortcut_action(chord))
                        .map(|action| (source, action))
                });
        }

        // With no focus, only the root's unambiguous single-child wrapper chain
        // participates. This supports global ActionHandler -> ShortcutMap composition
        // without activating branch-local bindings arbitrarily.
        let mut current = Some(root);
        let mut matched = None;
        while let Some(source) = current {
            let Some(fiber) = arena.get(source) else {
                break;
            };
            if let Some(action) = fiber
                .view
                .as_ref()
                .and_then(|view| view.as_action_provider())
                .and_then(|provider| provider.shortcut_action(chord))
            {
                matched = Some((source, action));
            }
            current = match fiber.children.as_slice() {
                [child] => Some(*child),
                _ => None,
            };
        }
        matched
    }

    fn invoke_action(
        &self,
        arena: &FiberArena,
        source: FiberId,
        action: &dyn Any,
    ) -> Option<crate::widgets::action_handler::ActionOutcome> {
        let mut current = Some(source);
        while let Some(fiber) = current {
            if let Some(outcome) = arena
                .get(fiber)
                .and_then(|fiber| fiber.view.as_ref())
                .and_then(|view| view.as_action_provider())
                .and_then(|provider| provider.invoke_action(action))
            {
                return Some(outcome);
            }
            current = arena.get(fiber).and_then(|fiber| fiber.parent);
        }
        None
    }
}

#[cfg(test)]
mod tests;
