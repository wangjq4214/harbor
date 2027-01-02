use crate::ComponentExt as _;
use crate::SizedBox;
use crate::icon::LucideIcon;
use crate::input::event::{Key, KeyboardEvent, Modifiers, UiEvent};
use crate::input::event_ctx::{EventCtx, EventHandled};
use crate::layout::{
    BoxConstraints, ChildMeasurer, CrossAxisAlignment, LayoutError, ParentLayout, Point, Rect, Size,
};
use crate::scene::primitive::Color;
use crate::signal::Signal;
use crate::text::TextMetrics;
use crate::theme::{ColorConfigError, ControlStyle};
use crate::view::{AnyView, BuildCx, Component, FocusMetadata, View};
use crate::widgets::{
    Column, Expanded, FlexOptions, FocusHandle, Icon, InteractiveRegion, Row, Separator,
    text_label::TextLabel,
};
use std::rc::Rc;

/// An entry in a [`Menu`]: either an interactive [`MenuItem`] or a horizontal separator.
#[derive(Clone)]
pub enum MenuEntry {
    Item(MenuItem),
    Separator(Separator),
}

impl From<MenuItem> for MenuEntry {
    fn from(item: MenuItem) -> Self {
        Self::Item(item)
    }
}

impl From<Separator> for MenuEntry {
    fn from(separator: Separator) -> Self {
        Self::Separator(separator)
    }
}

/// Interactive menu item with fixed-width leading icon/check slot, label, and
/// optional trailing accessory (e.g., shortcut badge).
#[derive(Clone)]
pub struct MenuItem {
    label: String,
    icon: Option<LucideIcon>,
    icon_color: Option<Color>,
    trailing: Option<View>,
    disabled: bool,
    style: Option<Box<ControlStyle>>,
    on_select: Option<Rc<dyn Fn()>>,
    key: Option<crate::Key>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            icon_color: None,
            trailing: None,
            disabled: false,
            style: None,
            key: None,
            on_select: None,
        }
    }

    pub fn icon(mut self, icon: Option<LucideIcon>) -> Self {
        self.icon = icon;
        self
    }

    pub fn icon_color(mut self, color: Color) -> Result<Self, ColorConfigError> {
        crate::theme::validate_color("MenuItem.icon_color", color)?;
        self.icon_color = Some(color);
        Ok(self)
    }

    pub fn trailing(mut self, trailing: impl crate::IntoChildView) -> Self {
        self.trailing = Some(trailing.into_child_view());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn style(mut self, style: ControlStyle) -> Result<Self, crate::theme::AppearanceError> {
        style.validate()?;
        self.style = Some(Box::new(style));
        Ok(self)
    }

    pub fn keyed(mut self, key: impl Into<crate::Key>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_select(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }

    fn build_region(&self, default_style: &ControlStyle, selected: bool) -> InteractiveRegion {
        let style = self
            .style
            .as_deref()
            .cloned()
            .unwrap_or_else(|| default_style.clone());
        let style_for_child = style.clone();
        let label = self.label.clone();
        let icon = self.icon;
        let icon_color = self.icon_color;
        let trailing = self.trailing.clone();
        let on_select = self.on_select.clone();
        let mut region = InteractiveRegion::new()
            .style(style)
            .expect("validated menu item style")
            .focusable(false)
            .disabled(self.disabled)
            .selected(selected);
        if let Some(on_select) = on_select {
            region = region.on_activate(move |_| on_select());
        }
        region.child_with(move |_cx, interaction| {
            let fg = style_for_child.resolve_state(&interaction).foreground;
            let row_icon_color = match icon_color {
                Some(color) if color != Color::TRANSPARENT => color,
                _ => fg,
            };
            crate::view! {
                Row::with_options(FlexOptions {
                    gap: 8.0,
                    cross_axis_alignment: CrossAxisAlignment::Center,
                    ..Default::default()
                })
                .expect("valid menu item row options") => {
                    SizedBox::width(16.0) => {
                        if let Some(icon) = icon {
                            Icon::new(icon)
                                .size(14.0)
                                .expect("valid icon size")
                                .foreground(row_icon_color)
                                .expect("valid icon color");
                        }
                    }
                    Expanded::new() => {
                        TextLabel::new(label.clone())
                            .foreground(fg)
                            .expect("valid label color")
                            .ellipsis();
                    }
                    if let Some(trailing) = trailing.clone() {
                        trailing;
                    }
                }
            }
        })
    }
}

/// Vertical menu container with separator support and keyboard navigation
/// (`ArrowUp`/`ArrowDown`/`Home`/`End`, `Enter`/`Space`, `Escape`).
#[derive(Clone)]
pub struct Menu {
    entries: Vec<MenuEntry>,
    gap: f32,
    focus_handle: Option<FocusHandle>,
    on_dismiss: Option<Rc<dyn Fn()>>,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            gap: 2.0,
            focus_handle: None,
            on_dismiss: None,
        }
    }

    pub fn gap(mut self, gap: f32) -> Result<Self, crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar("Menu.gap", gap)?;
        self.gap = gap;
        Ok(self)
    }

    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus_handle = Some(handle);
        self
    }

    pub fn on_dismiss(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(callback));
        self
    }

    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    pub fn separator(mut self, separator: Separator) -> Self {
        self.entries.push(MenuEntry::Separator(separator));
        self
    }

    pub fn entry(mut self, entry: impl Into<MenuEntry>) -> Self {
        self.entries.push(entry.into());
        self
    }

    pub fn entries(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.entries.extend(entries);
        self
    }
}

#[derive(Clone)]
struct MenuNavItem {
    disabled: bool,
    on_select: Option<Rc<dyn Fn()>>,
}

#[derive(Clone)]
struct MenuState {
    active_entry: Signal<Option<usize>>,
}

impl MenuState {
    fn active(&self) -> Option<usize> {
        *self.active_entry.read()
    }

    fn set_active(&self, index: Option<usize>) {
        if *self.active_entry.read() != index {
            self.active_entry.set(index);
        }
    }
}

impl Component for Menu {
    fn build(&self, cx: &mut BuildCx) -> View {
        let active_entry = cx.use_state(|| None::<usize>);
        cx.track(&active_entry);
        let state = MenuState { active_entry };
        let active_index = state.active().filter(
            |&idx| matches!(self.entries.get(idx), Some(MenuEntry::Item(item)) if !item.disabled),
        );
        state.set_active(active_index);

        let nav_items: Vec<Option<MenuNavItem>> = self
            .entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Item(item) => Some(MenuNavItem {
                    disabled: item.disabled,
                    on_select: item.on_select.clone(),
                }),
                MenuEntry::Separator(_) => None,
            })
            .collect();

        let default_style = &cx.theme().button;
        let column = crate::view! {
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(self.gap)
                .expect("validated menu gap") => {
                for (index, entry) in self.entries.iter().enumerate() {
                    match entry {
                        MenuEntry::Item(item) => {
                            if let Some(key) = &item.key {
                                item.build_region(default_style, active_index == Some(index))
                                    .keyed(key.clone());
                            } else {
                                item.build_region(default_style, active_index == Some(index));
                            }
                        }
                        MenuEntry::Separator(separator) => {
                            separator.clone();
                        }
                    }
                }
            }
        };

        View::new(
            MenuKeySurface {
                nav_items,
                state,
                focus_handle: self.focus_handle,
                on_dismiss: self.on_dismiss.clone(),
            },
            vec![column],
            None,
        )
    }
}

struct MenuKeySurface {
    nav_items: Vec<Option<MenuNavItem>>,
    state: MenuState,
    focus_handle: Option<FocusHandle>,
    on_dismiss: Option<Rc<dyn Fn()>>,
}

impl MenuKeySurface {
    fn enabled_indices(&self) -> Vec<usize> {
        self.nav_items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| item.as_ref().filter(|i| !i.disabled).map(|_| idx))
            .collect()
    }

    fn move_next(&self) -> bool {
        let enabled = self.enabled_indices();
        if enabled.is_empty() {
            return false;
        }
        let next = match self.state.active() {
            Some(current) => enabled
                .iter()
                .copied()
                .find(|&idx| idx > current)
                .unwrap_or(enabled[0]),
            None => enabled[0],
        };
        self.state.set_active(Some(next));
        true
    }

    fn move_previous(&self) -> bool {
        let enabled = self.enabled_indices();
        if enabled.is_empty() {
            return false;
        }
        let prev = match self.state.active() {
            Some(current) => enabled
                .iter()
                .rev()
                .copied()
                .find(|&idx| idx < current)
                .unwrap_or(*enabled.last().unwrap()),
            None => *enabled.last().unwrap(),
        };
        self.state.set_active(Some(prev));
        true
    }

    fn move_first(&self) -> bool {
        let enabled = self.enabled_indices();
        let Some(&first) = enabled.first() else {
            return false;
        };
        self.state.set_active(Some(first));
        true
    }

    fn move_last(&self) -> bool {
        let enabled = self.enabled_indices();
        let Some(&last) = enabled.last() else {
            return false;
        };
        self.state.set_active(Some(last));
        true
    }
}

impl AnyView for MenuKeySurface {
    fn focus_metadata(&self) -> Option<FocusMetadata> {
        Some(FocusMetadata {
            enabled: true,
            participates_in_tab_traversal: true,
            order: 0,
            handle: self.focus_handle.map(|handle| handle.0),
        })
    }

    fn layout(
        &self,
        constraints: BoxConstraints,
        children: &mut dyn ChildMeasurer,
        _metrics: &TextMetrics,
    ) -> Result<ParentLayout, LayoutError> {
        let size = if children.len() > 0 {
            children.measure(0, constraints)?
        } else {
            constraints.constrain(Size::ZERO)
        };
        Ok(ParentLayout {
            size,
            placements: if children.len() > 0 {
                vec![(0, Point::ZERO)]
            } else {
                Vec::new()
            },
            diagnostics: Vec::new(),
        })
    }

    fn hit_test(&self, point: Point, rect: Rect) -> bool {
        rect.contains(point)
    }

    fn handle_event(&self, event: &UiEvent, _ctx: &mut EventCtx, _rect: Rect) -> EventHandled {
        let UiEvent::Keyboard(KeyboardEvent::KeyDown { key, modifiers, .. }) = event else {
            return EventHandled::Ignored;
        };
        if *modifiers != Modifiers::default() {
            return EventHandled::Ignored;
        }
        match key {
            Key::ArrowDown => {
                if self.move_next() {
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            Key::ArrowUp => {
                if self.move_previous() {
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            Key::Home => {
                if self.move_first() {
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            Key::End => {
                if self.move_last() {
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            }
            Key::Enter | Key::Space => {
                if let Some(index) = self.state.active()
                    && let Some(Some(item)) = self.nav_items.get(index)
                    && !item.disabled
                {
                    if let Some(on_select) = &item.on_select {
                        on_select();
                    }
                    return EventHandled::Handled;
                }
                EventHandled::Ignored
            }
            Key::Escape => {
                if let Some(on_dismiss) = &self.on_dismiss {
                    on_dismiss();
                    return EventHandled::Handled;
                }
                EventHandled::Ignored
            }
            _ => EventHandled::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::KeyboardEvent;
    use crate::renderer::Viewport;
    use crate::runtime::Runtime;
    use crate::scene::primitive::Primitive;
    use std::cell::Cell;
    use std::cell::RefCell;
    use std::time::Instant;

    fn tap(runtime: &mut Runtime, key: Key) {
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            key,
            Modifiers::default(),
        )));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            key,
            Modifiers::default(),
        )));
        runtime.update(Instant::now());
    }

    #[test]
    fn menu_keyboard_navigation_skips_disabled_wraps_and_aligns_leading_slots() {
        let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let dismissed = Rc::new(Cell::new(0));
        let focus = FocusHandle::new();

        let l1 = log.clone();
        let l2 = log.clone();
        let l3 = log.clone();
        let dm = dismissed.clone();

        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 300, 1.0));
        runtime.set_root(move |_cx: &mut BuildCx| {
            let l1 = l1.clone();
            let l2 = l2.clone();
            let l3 = l3.clone();
            let dm = dm.clone();
            crate::view! {
                Menu::new()
                    .focus_handle(focus)
                    .on_dismiss(move || dm.set(dm.get() + 1))
                    .item(
                        MenuItem::new("First")
                            .icon(Some(LucideIcon::Plus))
                            .on_select(move || l1.borrow_mut().push("first")),
                    )
                    .item(
                        MenuItem::new("Disabled")
                            .disabled(true)
                            .on_select(move || l2.borrow_mut().push("disabled")),
                    )
                    .separator(Separator::horizontal())
                    .item(
                        MenuItem::new("Last")
                            .on_select(move || l3.borrow_mut().push("last")),
                    );
            }
        });
        runtime.request_focus(&focus);
        runtime.update(Instant::now());

        let added = &runtime.pending_delta().unwrap().added;
        let label_xs: Vec<f32> = added
            .iter()
            .filter_map(|item| match &item.primitive {
                Primitive::Text { text, origin, .. }
                    if matches!(text.as_ref(), "First" | "Last") =>
                {
                    Some(origin.x)
                }
                _ => None,
            })
            .collect();
        assert_eq!(label_xs.len(), 2);
        assert_eq!(
            label_xs[0], label_xs[1],
            "items with and without icons must align labels at the same x"
        );

        // ArrowDown selects First -> ArrowDown skips Disabled and selects Last -> ArrowDown wraps to First.
        tap(&mut runtime, Key::ArrowDown);
        tap(&mut runtime, Key::ArrowDown);
        tap(&mut runtime, Key::Enter);
        assert_eq!(*log.borrow(), vec!["last"]);

        tap(&mut runtime, Key::ArrowDown);
        tap(&mut runtime, Key::Space);
        assert_eq!(*log.borrow(), vec!["last", "first"]);

        tap(&mut runtime, Key::End);
        tap(&mut runtime, Key::Enter);
        assert_eq!(*log.borrow(), vec!["last", "first", "last"]);

        tap(&mut runtime, Key::Home);
        tap(&mut runtime, Key::Enter);
        assert_eq!(*log.borrow(), vec!["last", "first", "last", "first"]);

        tap(&mut runtime, Key::ArrowUp);
        tap(&mut runtime, Key::Enter);
        assert_eq!(
            *log.borrow(),
            vec!["last", "first", "last", "first", "last"]
        );

        tap(&mut runtime, Key::Escape);
        assert_eq!(dismissed.get(), 1);
    }

    #[test]
    fn dynamic_menu_reordering_preserves_keyed_child_fiber_state() {
        let items = Signal::new(vec!["alpha", "beta"]);
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(300, 300, 1.0));
        let items_for_root = items.clone();
        runtime.set_root(move |cx: &mut BuildCx| {
            cx.track(&items_for_root);
            let mut menu = Menu::new();
            for label in items_for_root.read().iter() {
                menu = menu.item(MenuItem::new(*label).keyed(format!("item-{label}")));
            }
            menu.build(cx)
        });
        runtime.update(Instant::now());

        let find_fiber = |rt: &Runtime, key: &str| {
            let mut pending = vec![rt.root_id().unwrap()];
            while let Some(id) = pending.pop() {
                let f = rt.arena().get(id).unwrap();
                pending.extend_from_slice(f.children());
                if f.key().is_some_and(|k| k.text() == key) {
                    return Some((id, f.layout_rect()));
                }
            }
            None
        };

        let (alpha_id_before, alpha_rect) = find_fiber(&runtime, "item-alpha").unwrap();
        let (beta_id_before, _) = find_fiber(&runtime, "item-beta").unwrap();
        let alpha_rect = alpha_rect.unwrap();
        let center = Point::new(
            (alpha_rect.min.x + alpha_rect.max.x) * 0.5,
            (alpha_rect.min.y + alpha_rect.max.y) * 0.5,
        );
        // Hover alpha so its InteractiveRegion owns hover state on its child Fiber.
        runtime.dispatch(UiEvent::Pointer(crate::input::event::PointerEvent::new(
            center,
            crate::input::event::PointerPhase::Move,
            crate::input::event::PointerButton::Left,
            0,
        )));

        // Reorder and prepend a separator — keyed child Fibers must stay isolated.
        items.set(vec!["gamma", "beta", "alpha"]);
        runtime.update(Instant::now());

        let (alpha_id_after, _) = find_fiber(&runtime, "item-alpha").unwrap();
        let (beta_id_after, _) = find_fiber(&runtime, "item-beta").unwrap();
        assert_eq!(alpha_id_before, alpha_id_after);
        assert_eq!(beta_id_before, beta_id_after);
    }
}
