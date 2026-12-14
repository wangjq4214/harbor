use crate::fiber::FiberId;
use std::collections::HashMap;

// ── InputState ──────────────────────────────────────────────────────────────

/// Per-Runtime input state: focus, hover, and pointer captures.
///
/// Focus transitions and command orchestration are owned by `EventRouter`.
pub struct InputState {
    pub(crate) focused: Option<FiberId>,
    pub(crate) hovered: Option<FiberId>,
    pub(crate) focus_visible: bool,
    pointer_captures: HashMap<u64, FiberId>,
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

impl InputState {
    pub fn new() -> Self {
        InputState {
            focused: None,
            hovered: None,
            focus_visible: false,
            pointer_captures: HashMap::new(),
        }
    }

    /// Fiber currently receiving keyboard / focus events, if any.
    pub fn focused(&self) -> Option<FiberId> {
        self.focused
    }

    /// Whether the current focus target should render a keyboard focus affordance.
    pub(crate) fn focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// Fiber currently under the pointer, if tracked.
    pub fn hovered(&self) -> Option<FiberId> {
        self.hovered
    }

    /// Returns the fiber that has captured the given pointer, if any.
    pub fn captor(&self, pointer_id: u64) -> Option<FiberId> {
        self.pointer_captures.get(&pointer_id).copied()
    }

    /// Returns all pointer ids currently captured by widgets.
    pub(crate) fn captured_pointer_ids(&self) -> Vec<u64> {
        self.pointer_captures.keys().copied().collect()
    }

    pub(crate) fn capture_pointer(&mut self, pointer_id: u64, captor: FiberId) {
        self.pointer_captures.insert(pointer_id, captor);
    }

    pub(crate) fn release_pointer(&mut self, pointer_id: u64) {
        self.pointer_captures.remove(&pointer_id);
    }

    /// Clears focus when the current live target no longer satisfies its contract.
    pub(crate) fn clear_focus_if(&mut self, should_clear: impl FnOnce(FiberId) -> bool) -> bool {
        if self.focused.is_some_and(should_clear) {
            self.focused = None;
            self.focus_visible = false;
            true
        } else {
            false
        }
    }

    /// Removes captures whose still-live targets have become ineligible.
    pub(crate) fn clear_capture_if(&mut self, mut retains: impl FnMut(FiberId) -> bool) {
        self.pointer_captures.retain(|_, fid| retains(*fid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fiber::{Fiber, FiberArena};

    fn make_fiber(arena: &mut FiberArena) -> FiberId {
        arena.insert(Fiber::new(None, std::any::TypeId::of::<()>(), None))
    }

    #[test]
    fn new_state_empty() {
        let state = InputState::new();
        assert!(state.focused.is_none());
        assert!(state.hovered.is_none());
        assert!(state.captor(0).is_none());
    }

    #[test]
    fn capture_and_release_pointer() {
        let mut state = InputState::new();
        let mut arena = FiberArena::new();
        let fid = make_fiber(&mut arena);

        state.capture_pointer(1, fid);
        assert_eq!(state.captor(1), Some(fid));

        state.release_pointer(1);
        assert!(state.captor(1).is_none());
    }

    #[test]
    fn clear_focus_if_dead() {
        let mut state = InputState::new();
        let mut arena = FiberArena::new();
        let fid = make_fiber(&mut arena);

        state.focused = Some(fid);
        state.focus_visible = true;
        assert!(!state.clear_focus_if(|id| !arena.contains(id)));
        assert_eq!(state.focused, Some(fid));
        assert!(state.focus_visible());

        arena.remove(fid);
        assert!(state.clear_focus_if(|id| !arena.contains(id)));
        assert!(state.focused.is_none());
        assert!(!state.focus_visible());
        assert!(!state.clear_focus_if(|_| panic!("empty focus must not invoke the predicate")));
    }

    #[test]
    fn clear_capture_if_dead() {
        let mut state = InputState::new();
        let mut arena = FiberArena::new();
        let fid = make_fiber(&mut arena);
        let live = make_fiber(&mut arena);

        state.capture_pointer(1, fid);
        state.capture_pointer(2, live);
        state.clear_capture_if(|id| arena.contains(id));
        assert_eq!(state.captor(1), Some(fid));
        assert_eq!(state.captor(2), Some(live));

        arena.remove(fid);
        state.clear_capture_if(|id| arena.contains(id));
        assert!(state.captor(1).is_none());
        assert_eq!(state.captor(2), Some(live));
    }

    #[test]
    fn capture_pointer_overwrites() {
        let mut state = InputState::new();
        let mut arena = FiberArena::new();
        let fid = make_fiber(&mut arena);
        let fid2 = make_fiber(&mut arena);

        state.capture_pointer(1, fid);
        assert_eq!(state.captor(1), Some(fid));

        state.capture_pointer(1, fid2);
        assert_eq!(state.captor(1), Some(fid2)); // overwrites
    }
}
