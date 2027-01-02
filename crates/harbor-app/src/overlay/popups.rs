//! Application popup lifecycle: a single slot, not a catalog of panel kinds.
use crate::{command::ResolvedKeybindings, workspace::WorkspaceUiController};
use harbor_widget::prelude::{BuildCx, FocusHandle, View};
use std::{any::Any, rc::Rc};

/// Typed reference to the active popup state for presentation crates (`harbor-app-ui`).
///
/// Using vtable dispatch avoids cross-`cdylib` `TypeId` downcasts while keeping
/// presentation rendering out of `harbor-app`.
pub enum ActivePopupRef<'a> {
    Search(&'a crate::workspace::SearchUiState),
    Confirmation(&'a crate::overlay::confirmation::ConfirmationOverlayState),
    Palette(&'a crate::workspace::PaletteState),
    QuickSave(&'a crate::workspace::QuickSaveState),
    GroupContextMenu(&'a crate::workspace::GroupContextMenuState),
    GroupEditor(&'a crate::workspace::GroupEditorState),
    TabContextMenu(&'a crate::workspace::TabContextMenuState),
    TabRename(&'a crate::workspace::TabRenameState),
    Resume(&'a crate::overlay::resume::ResumeOverlayState),
    QuickSelect(&'a crate::overlay::quick_select::QuickSelectOverlayState),
    CopyMode(&'a crate::overlay::copy_mode::CopyModeOverlayState),
    Custom(&'a dyn Popup),
}

/// Application consumers supply their own content, focus and retirement behavior.
/// No terminal/session/command effects are executed by the slot itself.
pub trait Popup: Any {
    fn as_active_ref(&self) -> Option<ActivePopupRef<'_>> {
        None
    }
    /// Fallback builder for custom/test popups not rendered by `harbor-app-ui`.
    fn build(
        &self,
        _cx: &mut BuildCx,
        _ui: &WorkspaceUiController,
        _bindings: &ResolvedKeybindings,
        _generation: u64,
    ) -> View {
        panic!("Popup::build called without a harbor-app-ui renderer")
    }
    fn focus(&self) -> FocusHandle;
    fn close(&self);
    fn blocks_shortcuts(&self) -> bool {
        false
    }
    /// Whether this active popup permits `request` to proceed to command dispatch.
    ///
    /// Returns `true` by default for non-restrictive popups. Modal popups override
    /// this to enforce their own command allowlists instead of centralizing checks.
    fn admits_command(&self, _request: crate::command::AppCommandRequest) -> bool {
        true
    }
    /// Whether opening this popup dismisses an open rail hover overlay.
    ///
    /// Returning `false` both skips immediate dismissal and holds an open rail
    /// overlay open until the popup closes.
    fn dismisses_rail_hover(&self) -> bool {
        true
    }
    fn notification_inset(&self) -> f32 {
        0.0
    }
}

#[derive(Clone)]
struct ActivePopup {
    generation: u64,
    content: Rc<dyn Popup>,
}

/// Clones are publication snapshots, not independently owned popup lifetimes.
/// Only explicit close/replacement retires a lifetime, never dropping a snapshot.
#[derive(Clone, Default)]
pub struct PopupSlot {
    active: Option<ActivePopup>,
    generation: u64,
}

impl PopupSlot {
    pub fn get<T: Popup>(&self) -> Option<&T> {
        let content: &dyn Any = self.active.as_ref()?.content.as_ref();
        content.downcast_ref()
    }

    pub fn is_open<T: Popup>(&self) -> bool {
        self.get::<T>().is_some()
    }

    pub fn generation_of<T: Popup>(&self) -> Option<u64> {
        self.get::<T>()?;
        self.generation()
    }

    pub fn is_current_of<T: Popup>(&self, generation: u64) -> bool {
        self.is_current(generation) && self.is_open::<T>()
    }

    pub fn generation(&self) -> Option<u64> {
        self.active.as_ref().map(|active| active.generation)
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation() == Some(generation)
    }

    pub fn active(&self) -> Option<&dyn Popup> {
        self.active.as_ref().map(|active| active.content.as_ref())
    }

    pub fn active_ref(&self) -> Option<ActivePopupRef<'_>> {
        let popup = self.active()?;
        Some(
            popup
                .as_active_ref()
                .unwrap_or(ActivePopupRef::Custom(popup)),
        )
    }

    pub fn open<T: Popup>(&mut self, make: impl FnOnce(u64) -> T) -> FocusHandle {
        if let Some(old) = self.active.take() {
            old.content.close();
        }
        self.generation = self
            .generation
            .checked_add(1)
            .expect("popup lifetime exhausted");
        let content = Rc::new(make(self.generation));
        let focus = content.focus();
        self.active = Some(ActivePopup {
            generation: self.generation,
            content,
        });
        focus
    }

    pub fn close(&mut self, generation: u64) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        self.active.take().unwrap().content.close();
        true
    }

    pub fn close_if<T: Popup>(&mut self, generation: u64) -> bool {
        self.get::<T>().is_some() && self.close(generation)
    }

    pub fn close_active_if<T: Popup>(&mut self) -> bool {
        if self.get::<T>().is_none() {
            return false;
        }
        let generation = self.generation().expect("active popup generation");
        self.close(generation)
    }

    /// Publish a content edit without replacing or retiring its lifetime.
    pub fn update<T: Popup + Clone>(&mut self, edit: impl FnOnce(&mut T)) {
        let Some(mut content) = self.get::<T>().cloned() else {
            return;
        };
        edit(&mut content);
        self.active.as_mut().unwrap().content = Rc::new(content);
    }
}
