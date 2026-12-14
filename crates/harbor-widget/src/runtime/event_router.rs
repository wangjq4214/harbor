//! Pointer, focus, shortcut, and keyboard event routing over the fiber tree.

use crate::decoration::ClipBehavior;
use crate::effects::{CursorEffect, CursorShape};
use crate::fiber::{FiberArena, FiberId};
use crate::input::event::{
    FocusEvent, Key, KeyboardEvent, PointerBoundaryKind, PointerPhase, UiEvent,
};
use crate::input::event_ctx::{EventCommand, EventCtx, EventHandled, EventPhase};
use crate::input::state::InputState;
use crate::layout::{Point, Rect};
use crate::scene::primitive::ExternalDrawId;
use crate::view::EnsureVisibleResult;
use crate::widgets::shortcut_map::KeyChord;
use std::any::Any;

const MAX_FOCUS_TRANSITION_DEPTH: u8 = 8;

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
    action: Option<(FiberId, Box<dyn Any>)>,
    editor: Option<FiberId>,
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
    ) -> bool {
        let Some((id, target)) = self.clipboard_target else {
            return false;
        };
        if id != request {
            return false;
        }
        self.clipboard_target = None;
        if self.focused_event_target(arena) != Some(target) || !arena.contains(target) {
            return false;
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
        let cursor = self.hover_path.iter().rev().find_map(|fiber| {
            arena
                .get(*fiber)
                .and_then(|fiber| fiber.view.as_ref())
                .and_then(|view| view.pointer_cursor())
        });
        self.set_cursor(cursor);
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
    ) -> bool {
        let Some(root) = root else {
            self.pending_focus_handle = Some(handle);
            return false;
        };
        if let Some(target) = Self::find_by_focus_handle(arena, root, handle) {
            self.pending_focus_handle = None;
            self.transition_focus_with_visibility(arena, Some(target), true)
        } else {
            self.pending_focus_handle = Some(handle);
            false
        }
    }

    /// Core event routing: hover bookkeeping → shortcut/focus pre-routing →
    /// capture → target → bubble → command application.
    pub(crate) fn route_event(
        &mut self,
        arena: &FiberArena,
        root_id: Option<FiberId>,
        event: &UiEvent,
    ) -> bool {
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
                    ImeSession::Active(_) | ImeSession::Retired => return true,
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
                if let Some(index) = self.consumed_shortcuts.iter().position(|shortcut| {
                    shortcut.key == KeyChord::new(*key, Default::default()).key()
                }) {
                    self.consumed_shortcuts.remove(index);
                    return true;
                }
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, .. }) => {
                if let Some(shortcut) = self
                    .consumed_shortcuts
                    .iter()
                    .find(|shortcut| shortcut.key == KeyChord::new(*key, Default::default()).key())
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
                    return true;
                }
            }
            _ => {}
        }
        let Some(root_id) = root_id else {
            return false;
        };

        let mut suppress_focus_navigation = false;
        let mut hover_needs_redraw = false;
        match event {
            UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Move => {
                hover_needs_redraw = self.update_hover_path(
                    arena,
                    root_id,
                    pointer.pointer_id,
                    Some(pointer.position),
                );
            }
            UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Cancel => {
                hover_needs_redraw =
                    self.update_hover_path(arena, root_id, pointer.pointer_id, None);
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
                let focused_excludes_tab_traversal = self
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
                suppress_focus_navigation = true;
            }
            UiEvent::Keyboard(KeyboardEvent::KeyDown { key, modifiers, .. }) => {
                let locally_owned = self
                    .focused_event_target(arena)
                    .and_then(|target| arena.get(target))
                    .and_then(|fiber| fiber.view.as_ref())
                    .is_some_and(|view| view.owns_editing_key(*key, *modifiers));
                if !locally_owned
                    && let Some((source, action)) =
                        self.find_shortcut(arena, root_id, *key, *modifiers)
                {
                    let outcome = self.invoke_action(arena, source, action.as_ref());
                    if outcome == Some(crate::widgets::action_handler::ActionOutcome::Consumed) {
                        self.consumed_shortcuts.push(ConsumedShortcut {
                            key: KeyChord::new(*key, Default::default()).key(),
                            action: Some((source, action)),
                            editor: None,
                        });
                        let focus_visibility_changed = self.input.focused.is_some()
                            && !self.input.focus_visible()
                            && self.transition_focus_with_visibility(
                                arena,
                                self.input.focused,
                                true,
                            );
                        let commands_committed = self.finish_event(arena, EventCtx::new());
                        let _ = (focus_visibility_changed, commands_committed);
                        return true;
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
                            return self.route_to_single(arena, captor, event) | hover_needs_redraw;
                        }
                    }
                    return hover_needs_redraw;
                }
                self.input
                    .captor(pointer.pointer_id)
                    .filter(|captor| arena.contains(*captor))
                    .or_else(|| Self::hit_test_walk(arena, root_id, pointer.position))
            }
            UiEvent::Keyboard(_) | UiEvent::ImePreedit(_) | UiEvent::Focus(_) => self.input.focused,
            UiEvent::Clipboard { .. } => return false,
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
        if suppress_focus_navigation {
            ctx.suppress_focus_navigation();
        }

        'walk: {
            ctx.set_phase(EventPhase::Capture);
            for &ancestor_id in ancestors {
                if Self::is_modal_block(arena, ancestor_id, target)
                    || Self::invoke_handler(arena, ancestor_id, event, &mut ctx)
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
        // Consumption only stops delivery. Always commit this walk, even when
        // an earlier, independently delivered hover notification requested paint.
        let event_needs_redraw = self.finish_event(arena, ctx);
        hover_needs_redraw || event_needs_redraw
    }

    pub(crate) fn route_to_single(
        &mut self,
        arena: &FiberArena,
        fiber_id: FiberId,
        event: &UiEvent,
    ) -> bool {
        let mut ctx = EventCtx::new();
        Self::invoke_handler(arena, fiber_id, event, &mut ctx);
        self.finish_event(arena, ctx)
    }

    pub(crate) fn finish_event(&mut self, arena: &FiberArena, ctx: EventCtx) -> bool {
        self.finish_event_with_depth(arena, ctx, 0)
    }

    fn finish_event_with_depth(
        &mut self,
        arena: &FiberArena,
        mut ctx: EventCtx,
        focus_depth: u8,
    ) -> bool {
        if let Some((key, editor)) = ctx.take_consumed_key() {
            let key = KeyChord::new(key, Default::default()).key();
            if !self.consumed_shortcuts.iter().any(|press| press.key == key) {
                self.consumed_shortcuts.push(ConsumedShortcut {
                    key,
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
        let external = ctx.take_external_input();
        if !external.is_empty() {
            self.pending_external_input.extend(external);
        }
        let mut target_focus = self.input.focused;
        let mut target_visible = self.input.focus_visible;
        let mut navigated_scopes = Vec::new();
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
                EventCommand::NavigateFocus { scope, forward } => {
                    if !navigated_scopes.contains(&(scope, forward)) {
                        navigated_scopes.push((scope, forward));
                        target_focus =
                            Self::find_next_focusable(arena, scope, target_focus, forward);
                        target_visible = true;
                    }
                }
                command @ (EventCommand::CapturePointer { .. }
                | EventCommand::ReleasePointer(_)) => {
                    pointer_commands.push(command);
                }
            }
        }

        let focus_needs_paint = if focus_depth < MAX_FOCUS_TRANSITION_DEPTH {
            self.transition_focus_inner(arena, target_focus, target_visible, focus_depth)
        } else {
            false
        };
        // Retire the old focus's gesture before installing this event's new
        // capture. Its FocusLost release must not revoke the new press.
        for command in pointer_commands {
            match command {
                EventCommand::CapturePointer { pointer_id, captor } => {
                    self.input.capture_pointer(pointer_id, captor);
                }
                EventCommand::ReleasePointer(pointer_id) => {
                    self.input.release_pointer(pointer_id);
                }
                EventCommand::RequestFocus(_)
                | EventCommand::RequestFocusWithVisibility { .. }
                | EventCommand::NavigateFocus { .. } => {}
            }
        }
        ctx.needs_paint() || focus_needs_paint
    }

    pub(crate) fn transition_focus(&mut self, arena: &FiberArena, next: Option<FiberId>) -> bool {
        self.transition_focus_with_visibility(arena, next, false)
    }

    fn transition_focus_with_visibility(
        &mut self,
        arena: &FiberArena,
        next: Option<FiberId>,
        next_visible: bool,
    ) -> bool {
        self.transition_focus_inner(arena, next, next_visible, 0)
    }

    fn transition_focus_inner(
        &mut self,
        arena: &FiberArena,
        next: Option<FiberId>,
        next_visible: bool,
        focus_depth: u8,
    ) -> bool {
        let previous = self.input.focused;
        let previous_visible = self.input.focus_visible;
        if previous == next && previous_visible == next_visible {
            return false;
        }
        self.input.focused = next;
        self.input.focus_visible = next_visible;
        if previous.map(|id| Self::resolve_focused_event_target(arena, id))
            != next.map(|id| Self::resolve_focused_event_target(arena, id))
        {
            self.retire_ime();
            for press in &mut self.consumed_shortcuts {
                press.editor = None;
            }
            self.last_focus_scope = next.and_then(|target| Self::focus_scope_for(arena, target));
            let notified =
                self.notify_focus_transition(arena, previous, next, next_visible, focus_depth);
            notified | self.ensure_focus_visible(arena)
        } else if let Some(fiber) = next {
            self.notify_focus(
                arena,
                fiber,
                FocusEvent::VisibilityChanged(next_visible),
                focus_depth,
            )
        } else {
            false
        }
    }

    /// Retries a reveal that was requested before committed target geometry existed.
    pub(crate) fn retry_pending_focus_visibility(&mut self, arena: &FiberArena) -> bool {
        let Some(pending) = self.pending_reveal else {
            return false;
        };
        if self.input.focused != Some(pending) || !arena.contains(pending) {
            self.pending_reveal = None;
            return false;
        }
        self.ensure_focus_visible(arena)
    }

    fn ensure_focus_visible(&mut self, arena: &FiberArena) -> bool {
        let Some(target) = self.input.focused else {
            self.pending_reveal = None;
            return false;
        };
        if !self.layout_available {
            self.pending_reveal = Some(target);
            return false;
        }
        let Some(mut target_rect) = arena.get(target).and_then(|fiber| fiber.layout_rect) else {
            self.pending_reveal = Some(target);
            return false;
        };
        if !valid_non_empty_rect(target_rect) {
            self.pending_reveal = Some(target);
            return false;
        }

        let path = Self::build_ancestor_path(arena, Some(target));
        let mut changed = false;
        let mut unavailable = false;
        for ancestor in path.iter().take(path.len().saturating_sub(1)).rev() {
            let Some(entry) = arena.get(*ancestor) else {
                unavailable = true;
                break;
            };
            let Some(view) = entry.view.as_ref() else {
                continue;
            };
            // Geometry above a Portal belongs to the declaring tree, not to
            // the escaped presentation. Revealing it must not scroll that tree.
            if view.is_portal() {
                break;
            }
            let Some(rect) = entry.layout_rect else {
                unavailable = true;
                continue;
            };
            let result = view
                .as_scrollable()
                .map_or(EnsureVisibleResult::NotApplicable, |scrollable| {
                    scrollable.ensure_visible(rect, &mut target_rect)
                });
            match result {
                EnsureVisibleResult::NotApplicable => {}
                EnsureVisibleResult::Resolved(moved) => changed |= moved,
                EnsureVisibleResult::Unavailable => unavailable = true,
            }
        }
        self.pending_reveal = unavailable.then_some(target);
        changed
    }

    fn notify_focus_transition(
        &mut self,
        arena: &FiberArena,
        previous: Option<FiberId>,
        next: Option<FiberId>,
        focus_visible: bool,
        focus_depth: u8,
    ) -> bool {
        let mut needs_paint = previous != next;
        if let Some(fiber) = previous {
            needs_paint |= self.notify_focus(arena, fiber, FocusEvent::Lost, focus_depth);
        }
        if let Some(fiber) = next {
            let gained = if focus_visible {
                FocusEvent::GainedVisible
            } else {
                FocusEvent::Gained
            };
            needs_paint |= self.notify_focus(arena, fiber, gained, focus_depth);
        }
        needs_paint
    }

    fn notify_focus(
        &mut self,
        arena: &FiberArena,
        fiber: FiberId,
        event: FocusEvent,
        focus_depth: u8,
    ) -> bool {
        if !self.window_focused {
            return false;
        }
        let fiber = Self::resolve_focused_event_target(arena, fiber);
        let mut ctx = EventCtx::new();
        if let Some(entry) = arena.get(fiber)
            && let Some(view) = entry.view.clone()
        {
            ctx.set_current_fiber(fiber);
            view.handle_event(
                &UiEvent::Focus(event),
                &mut ctx,
                entry
                    .layout_rect
                    .unwrap_or_else(|| Rect::from_min_size(Point::ZERO, crate::layout::Size::ZERO)),
            );
        }
        self.finish_event_with_depth(arena, ctx, focus_depth + 1)
    }

    fn update_hover_path(
        &mut self,
        arena: &FiberArena,
        root: FiberId,
        pointer_id: u64,
        position: Option<Point>,
    ) -> bool {
        let next_path = position
            .and_then(|point| Self::hit_test_walk(arena, root, point))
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
        let mut needs_redraw = false;
        for fiber in leaving {
            if Self::accepts_pointer_boundaries(arena, fiber) {
                needs_redraw |= self.route_to_single(
                    arena,
                    fiber,
                    &UiEvent::PointerBoundary(crate::input::event::PointerBoundaryEvent {
                        pointer_id,
                        position,
                        kind: PointerBoundaryKind::Leave,
                    }),
                );
            }
        }
        for fiber in entering {
            if Self::accepts_pointer_boundaries(arena, fiber) {
                needs_redraw |= self.route_to_single(
                    arena,
                    fiber,
                    &UiEvent::PointerBoundary(crate::input::event::PointerBoundaryEvent {
                        pointer_id,
                        position,
                        kind: PointerBoundaryKind::Enter,
                    }),
                );
            }
        }
        self.hover_path = next_path;
        self.input.hovered = self.hover_path.last().copied();

        let cursor = self.hover_path.iter().rev().find_map(|fiber| {
            arena
                .get(*fiber)
                .and_then(|fiber| fiber.view.as_ref())
                .and_then(|view| view.pointer_cursor())
        });
        self.set_cursor(cursor);
        needs_redraw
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

    fn focus_scope_for(arena: &FiberArena, target: FiberId) -> Option<FiberId> {
        let path = Self::build_ancestor_path(arena, Some(target));
        path.iter()
            .rev()
            .copied()
            .find(|fiber| {
                arena
                    .get(*fiber)
                    .and_then(|fiber| fiber.view.as_ref())
                    .is_some_and(|view| view.is_focus_scope())
            })
            .or_else(|| path.first().copied())
    }

    pub(crate) fn focused_event_target(&self, arena: &FiberArena) -> Option<FiberId> {
        self.input
            .focused
            .map(|target| Self::resolve_focused_event_target(arena, target))
    }

    fn resolve_focused_event_target(arena: &FiberArena, mut target: FiberId) -> FiberId {
        loop {
            let Some(fiber) = arena.get(target) else {
                return target;
            };
            if !fiber
                .view
                .as_ref()
                .is_some_and(|view| view.delegates_focused_events())
            {
                return target;
            }
            match fiber.children.as_slice() {
                [child] => target = *child,
                _ => return target,
            }
        }
    }

    fn navigate_focus(&mut self, arena: &FiberArena, root: FiberId, forward: bool) -> bool {
        let path = if self.input.focused.is_some() {
            Self::build_ancestor_path(arena, self.input.focused)
        } else {
            vec![root]
        };
        let scope = path
            .iter()
            .rev()
            .copied()
            .find(|id| {
                arena
                    .get(*id)
                    .and_then(|fiber| fiber.view.as_ref())
                    .is_some_and(|view| view.is_focus_scope())
            })
            .unwrap_or(root);
        let next = Self::find_next_focusable(arena, scope, self.input.focused, forward);
        self.transition_focus_with_visibility(arena, next, true)
    }

    fn find_next_focusable(
        arena: &FiberArena,
        scope: FiberId,
        current: Option<FiberId>,
        forward: bool,
    ) -> Option<FiberId> {
        let mut candidates = Vec::new();
        Self::collect_focusable(arena, scope, &mut candidates);
        candidates.sort_by_key(|(_, order, source_order)| (*order, *source_order));
        let candidates: Vec<_> = candidates.into_iter().map(|(id, _, _)| id).collect();
        if candidates.is_empty() {
            return None;
        }
        let index = current.and_then(|current| candidates.iter().position(|id| *id == current));
        let next = match index {
            Some(index) if forward => (index + 1) % candidates.len(),
            Some(index) => (index + candidates.len() - 1) % candidates.len(),
            None if forward => 0,
            None => candidates.len() - 1,
        };
        Some(candidates[next])
    }

    fn collect_focusable(arena: &FiberArena, id: FiberId, out: &mut Vec<(FiberId, i32, usize)>) {
        let Some(fiber) = arena.get(id) else {
            return;
        };
        let view = fiber.view.as_ref();
        if let Some(metadata) = view.and_then(|view| view.focus_metadata()) {
            if metadata.enabled && metadata.participates_in_tab_traversal {
                out.push((id, metadata.order, out.len()));
            }
            // A node-level Focus wrapper owns one logical tab stop and merely
            // delegates delivery to its child. Disabled wrappers suppress that
            // logical stop rather than exposing a focusable descendant.
            if view.is_some_and(|view| view.delegates_focused_events()) {
                return;
            }
        }
        for child in &fiber.children {
            Self::collect_focusable(arena, *child, out);
        }
    }

    pub(crate) fn find_first_focusable(arena: &FiberArena, fiber: FiberId) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        if let Some(view) = entry.view.as_ref()
            && let Some(metadata) = view.focus_metadata()
        {
            if metadata.enabled {
                return Some(fiber);
            }
            if view.delegates_focused_events() {
                return None;
            }
        }
        for child in &entry.children {
            if let Some(found) = Self::find_first_focusable(arena, *child) {
                return Some(found);
            }
        }
        None
    }

    fn find_by_focus_handle(arena: &FiberArena, fiber: FiberId, handle: u64) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        if let Some(view) = entry.view.as_ref()
            && let Some(metadata) = view.focus_metadata()
            && view.delegates_focused_events()
        {
            return (metadata.enabled && metadata.handle == Some(handle)).then_some(fiber);
        }
        if entry
            .view
            .as_ref()
            .and_then(|view| view.focus_metadata())
            .is_some_and(|metadata| metadata.enabled && metadata.handle == Some(handle))
        {
            return Some(fiber);
        }
        for child in &entry.children {
            if let Some(found) = Self::find_by_focus_handle(arena, *child, handle) {
                return Some(found);
            }
        }
        None
    }

    pub(crate) fn tree_has_modal(arena: &FiberArena, fiber: FiberId) -> bool {
        let Some(fiber) = arena.get(fiber) else {
            return false;
        };
        if fiber
            .view
            .as_ref()
            .is_some_and(|view| view.is_modal_scope())
        {
            return true;
        }
        fiber
            .children
            .iter()
            .any(|child| Self::tree_has_modal(arena, *child))
    }

    pub(crate) fn hit_test_walk(
        arena: &FiberArena,
        fiber: FiberId,
        point: Point,
    ) -> Option<FiberId> {
        for portal in crate::fiber::portal_roots(arena, fiber).into_iter().rev() {
            if arena
                .get(portal)
                .and_then(|f| f.layout_rect)
                .is_some_and(|rect| rect.contains(point))
                && let Some(hit) = Self::hit_test_ordinary(arena, portal, point)
            {
                return Some(hit);
            }
        }
        Self::hit_test_ordinary(arena, fiber, point)
    }

    fn hit_test_ordinary(arena: &FiberArena, fiber: FiberId, point: Point) -> Option<FiberId> {
        let entry = arena.get(fiber)?;
        let rect = entry.layout_rect?;
        if entry
            .view
            .as_ref()
            .and_then(|view| view.descendant_clip(rect))
            .is_some_and(|clip| clip.behavior() != ClipBehavior::None && !clip.contains(point))
        {
            return None;
        }
        for child in entry.children.iter().rev() {
            if arena
                .get(*child)
                .and_then(|f| f.view.as_ref())
                .is_some_and(|v| v.is_portal())
            {
                continue;
            }
            if let Some(hit) = Self::hit_test_ordinary(arena, *child, point) {
                return Some(hit);
            }
        }
        if !rect.contains(point) {
            return None;
        }
        let local_point = Point::new(point.x - rect.min.x, point.y - rect.min.y);
        let local_rect = Rect::from_min_size(Point::ZERO, rect.size());
        entry
            .view
            .as_ref()
            .filter(|view| view.hit_test(local_point, local_rect))
            .map(|_| fiber)
    }

    pub(crate) fn build_ancestor_path(arena: &FiberArena, target: Option<FiberId>) -> Vec<FiberId> {
        let mut path = Vec::new();
        let mut current = target;
        while let Some(fiber) = current {
            path.push(fiber);
            current = arena.get(fiber).and_then(|fiber| fiber.parent);
        }
        path.reverse();
        path
    }

    fn is_modal_block(arena: &FiberArena, ancestor: FiberId, target: Option<FiberId>) -> bool {
        let is_modal = arena
            .get(ancestor)
            .and_then(|fiber| fiber.view.as_ref())
            .is_some_and(|view| view.is_modal_scope());
        is_modal && !Self::is_descendant_of(arena, target, ancestor)
    }

    pub(crate) fn is_descendant_of(
        arena: &FiberArena,
        descendant: Option<FiberId>,
        ancestor: FiberId,
    ) -> bool {
        let mut current = descendant;
        while let Some(fiber) = current {
            if fiber == ancestor {
                return true;
            }
            current = arena.get(fiber).and_then(|fiber| fiber.parent);
        }
        false
    }

    fn accepts_pointer_boundaries(arena: &FiberArena, fiber: FiberId) -> bool {
        arena
            .get(fiber)
            .and_then(|fiber| fiber.view.as_ref())
            .is_some_and(|view| view.accepts_pointer_boundaries())
    }
    fn invoke_handler(
        arena: &FiberArena,
        fiber: FiberId,
        event: &UiEvent,
        ctx: &mut EventCtx,
    ) -> EventHandled {
        let rect = arena.get(fiber).and_then(|fiber| fiber.layout_rect);
        let view = arena.get(fiber).and_then(|fiber| fiber.view.clone());
        if let (Some(view), Some(rect)) = (view, rect) {
            ctx.set_current_fiber(fiber);
            view.handle_event(event, ctx, rect)
        } else {
            EventHandled::Ignored
        }
    }
}

fn valid_non_empty_rect(rect: Rect) -> bool {
    rect.min.x.is_finite()
        && rect.min.y.is_finite()
        && rect.max.x.is_finite()
        && rect.max.y.is_finite()
        && rect.max.x > rect.min.x
        && rect.max.y > rect.min.y
}

#[cfg(test)]
mod tests;
