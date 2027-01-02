//! Product-owned tab snapshots, responsive presentation and interaction handles.

use crate::{
    tab_model::{RailItem, TabGroupId, TabGroupSnapshot, TabId, TabIndex, TabSnapshot},
    tab_rail::drag::TabDragController,
    tab_rail::hover::RailHoverController,
    terminal_view::TerminalWidgetBridge,
};
use harbor_widget::prelude::{FocusHandle, ScrollController};
use harbor_widget::state::Signal;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub const EXPANDED_BREAKPOINT_DP: f32 = 900.0;
const EXPANDED_RAIL_WIDTH: f32 = 200.0;
pub const COMPACT_RAIL_WIDTH: f32 = 56.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RailPresentation {
    Expanded,
    Compact,
    Hidden,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DockedRailPreference {
    Expanded,
    Compact,
}

impl DockedRailPreference {
    pub fn for_logical_width(width: f64) -> Self {
        if is_wide_width(width) {
            Self::Expanded
        } else {
            Self::Compact
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::Expanded => Self::Compact,
            Self::Compact => Self::Expanded,
        }
    }

    pub fn to_presentation(self) -> RailPresentation {
        match self {
            Self::Expanded => RailPresentation::Expanded,
            Self::Compact => RailPresentation::Compact,
        }
    }
}

fn is_wide_width(width: f64) -> bool {
    width.is_finite() && width >= f64::from(EXPANDED_BREAKPOINT_DP)
}

#[derive(Clone, Copy, Debug)]
struct RailPresentationState {
    docked_preference: DockedRailPreference,
    hidden: bool,
    last_logical_width: f64,
}

impl RailPresentationState {
    fn new(logical_width: f64) -> Self {
        Self {
            docked_preference: DockedRailPreference::for_logical_width(logical_width),
            hidden: false,
            last_logical_width: logical_width,
        }
    }

    fn effective(self) -> RailPresentation {
        if self.hidden {
            RailPresentation::Hidden
        } else if is_wide_width(self.last_logical_width) {
            self.docked_preference.to_presentation()
        } else {
            RailPresentation::Compact
        }
    }
}

impl RailPresentation {
    pub fn for_logical_width(width: f64) -> Self {
        if is_wide_width(width) {
            Self::Expanded
        } else {
            Self::Compact
        }
    }
    pub fn width(self) -> f32 {
        match self {
            Self::Expanded => EXPANDED_RAIL_WIDTH,
            Self::Compact => COMPACT_RAIL_WIDTH,
            Self::Hidden => 0.0,
        }
    }
}

/// Requests are queued during widget routing and reduced by the Host afterward.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TabCommand {
    New,
    NewInGroup(TabGroupId),
    Close(TabId),
    CloseActive,
    Activate(TabId),
    Next,
    Previous,
    Numeric(TabIndex),
    OpenContextMenu {
        tab_id: TabId,
        x: i32,
        y: i32,
    },
    OpenRename(Option<TabId>),
    CommitRename,
    ClearName(Option<TabId>),
    SetColorTag {
        tab_id: Option<TabId>,
        color_tag: Option<crate::tab_model::TabColorTag>,
    },
    TogglePin(Option<TabId>),
    ClosePopup,
}

/// Focus disposition attached at the event source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabFocusPolicy {
    PreserveRail,
    RailTab(TabId),
    Terminal,
}

#[derive(Clone)]
pub struct TabUiState {
    pub snapshots: Vec<TabSnapshot>,
    pub groups: Vec<TabGroupSnapshot>,
    pub rail_order: Vec<RailItem>,
    pub active_bridge: Option<TerminalWidgetBridge>,
    pub layout: Option<crate::pane::layout::PaneLayout>,
    pub presentation: RailPresentation,
}

/// Tab-only projection. Global notices/keybindings and the action inbox belong to the workspace.
#[derive(Clone)]
pub struct TabUiController {
    #[doc(hidden)]
    pub state: Signal<TabUiState>,
    tab_focus: Arc<Mutex<HashMap<TabId, FocusHandle>>>,
    group_focus: Arc<Mutex<HashMap<TabGroupId, FocusHandle>>>,
    presentation_state: Arc<Mutex<RailPresentationState>>,
    drag: TabDragController,
    hover: RailHoverController,
    #[doc(hidden)]
    pub scroll: ScrollController,
}

impl TabUiController {
    pub fn new(
        snapshots: Vec<TabSnapshot>,
        active_bridge: Option<TerminalWidgetBridge>,
        logical_width: f64,
    ) -> Self {
        let tab_focus = snapshots
            .iter()
            .map(|snapshot| (snapshot.id, FocusHandle::new()))
            .collect();
        let rail_order = snapshots.iter().map(|s| RailItem::Tab(s.id)).collect();
        let presentation_state = RailPresentationState::new(logical_width);
        Self {
            state: Signal::new(TabUiState {
                layout: None,
                snapshots,
                groups: Vec::new(),
                rail_order,
                active_bridge,
                presentation: presentation_state.effective(),
            }),
            tab_focus: Arc::new(Mutex::new(tab_focus)),
            group_focus: Arc::new(Mutex::new(HashMap::new())),
            presentation_state: Arc::new(Mutex::new(presentation_state)),
            drag: TabDragController::new(),
            hover: RailHoverController::new(),
            scroll: ScrollController::new(),
        }
    }

    pub fn sync(
        &self,
        snapshots: Vec<TabSnapshot>,
        active_bridge: Option<TerminalWidgetBridge>,
        logical_width: f64,
    ) {
        self.sync_with_layout(snapshots, active_bridge, None, logical_width);
    }

    pub fn sync_with_layout(
        &self,
        snapshots: Vec<TabSnapshot>,
        active_bridge: Option<TerminalWidgetBridge>,
        layout: Option<crate::pane::layout::PaneLayout>,
        logical_width: f64,
    ) {
        let rail_order = snapshots.iter().map(|s| RailItem::Tab(s.id)).collect();
        self.sync_with_layout_and_groups(
            snapshots,
            Vec::new(),
            rail_order,
            active_bridge,
            layout,
            logical_width,
        );
    }

    pub fn sync_with_layout_and_groups(
        &self,
        snapshots: Vec<TabSnapshot>,
        groups: Vec<TabGroupSnapshot>,
        rail_order: Vec<RailItem>,
        active_bridge: Option<TerminalWidgetBridge>,
        layout: Option<crate::pane::layout::PaneLayout>,
        logical_width: f64,
    ) {
        if let Ok(mut handles) = self.tab_focus.lock() {
            handles.retain(|id, _| snapshots.iter().any(|snapshot| snapshot.id == *id));
            for snapshot in &snapshots {
                handles.entry(snapshot.id).or_insert_with(FocusHandle::new);
            }
        }
        if let Ok(mut handles) = self.group_focus.lock() {
            handles.retain(|id, _| groups.iter().any(|group| group.id == *id));
            for group in &groups {
                handles.entry(group.id).or_insert_with(FocusHandle::new);
            }
        }
        self.drag.prune_rects(&snapshots, &groups);
        let presentation = self
            .presentation_state
            .lock()
            .map(|mut pstate| {
                pstate.last_logical_width = logical_width;
                pstate.effective()
            })
            .unwrap_or_else(|_| RailPresentation::for_logical_width(logical_width));
        self.state.set(TabUiState {
            layout,
            snapshots,
            groups,
            rail_order,
            active_bridge,
            presentation,
        });
    }

    pub fn update_presentation(&self, logical_width: f64) -> bool {
        let presentation = self
            .presentation_state
            .lock()
            .map(|mut pstate| {
                pstate.last_logical_width = logical_width;
                pstate.effective()
            })
            .unwrap_or_else(|_| RailPresentation::for_logical_width(logical_width));
        self.apply_presentation(presentation)
    }

    pub fn toggle_compact(&self) -> bool {
        let presentation = self
            .presentation_state
            .lock()
            .map(|mut pstate| {
                pstate.hidden = false;
                pstate.docked_preference = pstate.docked_preference.toggled();
                pstate.effective()
            })
            .unwrap_or(RailPresentation::Compact);
        self.apply_presentation(presentation)
    }

    pub fn toggle_hidden(&self) -> bool {
        let presentation = self
            .presentation_state
            .lock()
            .map(|mut pstate| {
                pstate.hidden = !pstate.hidden;
                pstate.effective()
            })
            .unwrap_or(RailPresentation::Hidden);
        self.apply_presentation(presentation)
    }

    #[cfg(test)]
    pub fn restore_from_hidden(&self) -> bool {
        let presentation = self
            .presentation_state
            .lock()
            .map(|mut pstate| {
                if !pstate.hidden {
                    return None;
                }
                pstate.hidden = false;
                Some(pstate.effective())
            })
            .ok()
            .flatten();
        presentation.is_some_and(|next| self.apply_presentation(next))
    }

    #[cfg(test)]
    pub fn docked_preference(&self) -> DockedRailPreference {
        self.presentation_state
            .lock()
            .map(|pstate| pstate.docked_preference)
            .unwrap_or(DockedRailPreference::Expanded)
    }

    pub fn is_hidden(&self) -> bool {
        self.presentation_state
            .lock()
            .map(|pstate| pstate.hidden)
            .unwrap_or(false)
    }

    fn apply_presentation(&self, presentation: RailPresentation) -> bool {
        let current = self.state.read().clone();
        if current.presentation == presentation {
            return false;
        }
        self.hover.dismiss_immediately();
        self.state.set(TabUiState {
            presentation,
            ..current
        });
        true
    }

    pub fn tab_focus(&self, id: TabId) -> Option<FocusHandle> {
        self.tab_focus.lock().ok()?.get(&id).copied()
    }

    pub fn group_focus(&self, id: TabGroupId) -> Option<FocusHandle> {
        self.group_focus.lock().ok()?.get(&id).copied()
    }

    pub fn state(&self) -> &Signal<TabUiState> {
        &self.state
    }

    pub fn drag(&self) -> &TabDragController {
        &self.drag
    }

    pub fn hover(&self) -> &RailHoverController {
        &self.hover
    }

    pub fn scroll(&self) -> &ScrollController {
        &self.scroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller(logical_width: f64) -> TabUiController {
        TabUiController::new(Vec::new(), None, logical_width)
    }

    #[test]
    fn rail_widths_match_three_state_contract() {
        assert_eq!(RailPresentation::Expanded.width(), 200.0);
        assert_eq!(RailPresentation::Compact.width(), 56.0);
        assert_eq!(RailPresentation::Hidden.width(), 0.0);
    }

    #[test]
    fn wide_manual_preference_persists_across_resizes_and_syncs() {
        let tabs = controller(1200.0);
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
        assert_eq!(tabs.docked_preference(), DockedRailPreference::Expanded);

        // User toggles to Compact on a wide window.
        assert!(tabs.toggle_compact());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert_eq!(tabs.docked_preference(), DockedRailPreference::Compact);

        // Wide resizes and tab syncs must NOT revert manual Compact back to Expanded.
        assert!(!tabs.update_presentation(950.0));
        assert!(!tabs.update_presentation(1400.0));
        tabs.sync(Vec::new(), None, 1100.0);
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert_eq!(tabs.docked_preference(), DockedRailPreference::Compact);

        // Narrow resize keeps effective presentation Compact and retains preference.
        assert!(!tabs.update_presentation(800.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);

        // Toggling back to Expanded on wide window restores Expanded and survives resizes.
        assert!(!tabs.update_presentation(1000.0));
        assert!(tabs.toggle_compact());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
        assert!(!tabs.update_presentation(900.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
    }

    #[test]
    fn narrow_width_and_non_finite_clamp_docked_presentation_to_compact() {
        let tabs = controller(1200.0);
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);

        assert!(tabs.update_presentation(899.9));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        // Remembered preference remains Expanded, so widening back restores it.
        assert_eq!(tabs.docked_preference(), DockedRailPreference::Expanded);
        assert!(tabs.update_presentation(900.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);

        // Non-finite widths also clamp to Compact.
        assert!(tabs.update_presentation(f64::NAN));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert!(tabs.update_presentation(1000.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
        assert!(tabs.update_presentation(f64::INFINITY));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
    }

    #[test]
    fn initial_narrow_window_starts_compact_and_stays_compact_until_toggled() {
        let tabs = controller(800.0);
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert_eq!(tabs.docked_preference(), DockedRailPreference::Compact);

        assert!(!tabs.update_presentation(1100.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);

        assert!(tabs.toggle_compact());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
    }

    #[test]
    fn hidden_restore_returns_remembered_preference_clamped_when_narrow() {
        let tabs = controller(1200.0);
        assert!(tabs.toggle_compact());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);

        // Hide -> restore remembers Compact on wide window.
        assert!(tabs.toggle_hidden());
        assert!(tabs.is_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Hidden);
        assert!(tabs.toggle_hidden());
        assert!(!tabs.is_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);

        // Switch to Expanded, hide, resize narrow, restore -> clamped to Compact.
        assert!(tabs.toggle_compact());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
        assert!(tabs.toggle_hidden());
        assert!(!tabs.update_presentation(700.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Hidden);
        assert!(tabs.restore_from_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert!(!tabs.restore_from_hidden());

        // Widening afterward honors the remembered Expanded preference.
        assert!(tabs.update_presentation(1000.0));
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);
    }

    #[test]
    fn toggle_compact_while_hidden_unhides_into_toggled_docked_state() {
        let tabs = controller(1200.0);
        assert!(tabs.toggle_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Hidden);

        // Was Expanded before hide -> toggle_compact unhides directly into Compact.
        assert!(tabs.toggle_compact());
        assert!(!tabs.is_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);

        // Hide again -> toggle_compact on wide window unhides into Expanded.
        assert!(tabs.toggle_hidden());
        assert!(tabs.toggle_compact());
        assert!(!tabs.is_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Expanded);

        // Hide again -> resize narrow -> toggle_compact unhides clamped to Compact.
        assert!(tabs.toggle_hidden());
        assert!(!tabs.update_presentation(750.0));
        assert!(tabs.toggle_compact());
        assert!(!tabs.is_hidden());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert_eq!(tabs.docked_preference(), DockedRailPreference::Compact);
    }

    #[test]
    fn toggle_compact_on_narrow_docked_window_stays_compact() {
        let tabs = controller(800.0);
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
        assert!(!tabs.toggle_compact());
        assert_eq!(tabs.state().read().presentation, RailPresentation::Compact);
    }
}
