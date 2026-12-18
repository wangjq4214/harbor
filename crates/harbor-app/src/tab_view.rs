//! Product-owned tab snapshots, responsive presentation and interaction handles.

use crate::{
    tab_drag::TabDragController,
    tab_manager::{RailItem, TabGroupId, TabGroupSnapshot, TabId, TabIndex, TabSnapshot},
    terminal_view::TerminalWidgetBridge,
};
use harbor_widget::{FocusHandle, ScrollController, signal::Signal};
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
}
impl RailPresentation {
    pub fn for_logical_width(width: f64) -> Self {
        if width.is_finite() && width >= f64::from(EXPANDED_BREAKPOINT_DP) {
            Self::Expanded
        } else {
            Self::Compact
        }
    }
    pub fn width(self) -> f32 {
        match self {
            Self::Expanded => EXPANDED_RAIL_WIDTH,
            Self::Compact => COMPACT_RAIL_WIDTH,
        }
    }
}

/// Requests are queued during widget routing and reduced by the Host afterward.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabCommand {
    New,
    NewInGroup(TabGroupId),
    Close(TabId),
    CloseActive,
    Activate(TabId),
    Next,
    Previous,
    Numeric(TabIndex),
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
    pub layout: Option<crate::pane_layout::PaneLayout>,
    pub presentation: RailPresentation,
}

/// Tab-only projection. Global notices/keybindings and the action inbox belong to the workspace.
#[derive(Clone)]
pub struct TabUiController {
    #[doc(hidden)]
    pub state: Signal<TabUiState>,
    tab_focus: Arc<Mutex<HashMap<TabId, FocusHandle>>>,
    group_focus: Arc<Mutex<HashMap<TabGroupId, FocusHandle>>>,
    drag: TabDragController,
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
        Self {
            state: Signal::new(TabUiState {
                layout: None,
                snapshots,
                groups: Vec::new(),
                rail_order,
                active_bridge,
                presentation: RailPresentation::for_logical_width(logical_width),
            }),
            tab_focus: Arc::new(Mutex::new(tab_focus)),
            group_focus: Arc::new(Mutex::new(HashMap::new())),
            drag: TabDragController::new(),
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
        layout: Option<crate::pane_layout::PaneLayout>,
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
        layout: Option<crate::pane_layout::PaneLayout>,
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
        self.state.set(TabUiState {
            layout,
            snapshots,
            groups,
            rail_order,
            active_bridge,
            presentation: RailPresentation::for_logical_width(logical_width),
        });
    }

    pub(crate) fn publish_layout(&self, layout: Option<crate::pane_layout::PaneLayout>) {
        let mut state = self.state.read().clone();
        state.layout = layout;
        self.state.set(state);
    }
    pub fn update_presentation(&self, logical_width: f64) -> bool {
        let current = self.state.read().clone();
        let presentation = RailPresentation::for_logical_width(logical_width);
        if current.presentation == presentation {
            return false;
        }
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

    pub fn scroll(&self) -> &ScrollController {
        &self.scroll
    }
}
