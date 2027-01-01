//! Shared data model, configuration, and keyboard navigation reducer for glass menus.

use crate::GlassStyle;
use crate::decoration::Border;
use crate::icon::LucideIcon;
use crate::input::event::{Key, Modifiers};
use crate::scene::primitive::Color;
use crate::theme::ColorConfigError;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(super) const MENU_ROW_HEIGHT_DP: f32 = 30.0;
pub(super) const MENU_SEPARATOR_HEIGHT_DP: f32 = 9.0;
pub(super) const MENU_PADDING_DP: f32 = 6.0;
pub(super) const MENU_GAP_DP: f32 = 2.0;
const TYPE_AHEAD_TIMEOUT: Duration = Duration::from_millis(650);

/// Entry inside a [`super::GlassMenu`] or [`super::GlassContextMenu`].
#[derive(Clone)]
pub enum GlassMenuEntry {
    Item(GlassMenuItem),
    Separator,
}

impl From<GlassMenuItem> for GlassMenuEntry {
    fn from(item: GlassMenuItem) -> Self {
        Self::Item(item)
    }
}

/// Interactive item inside a [`super::GlassMenu`] or [`super::GlassContextMenu`], supporting
/// optional icon, shortcut hint, disabled state, callback, and in-place submenu.
#[derive(Clone)]
pub struct GlassMenuItem {
    pub(crate) label: String,
    pub(crate) icon: Option<LucideIcon>,
    pub(crate) shortcut: Option<String>,
    pub(crate) disabled: bool,
    pub(crate) submenu: Option<Vec<GlassMenuEntry>>,
    pub(crate) on_select: Option<Rc<dyn Fn()>>,
}

impl GlassMenuItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            shortcut: None,
            disabled: false,
            submenu: None,
            on_select: None,
        }
    }

    pub const fn icon(mut self, icon: Option<LucideIcon>) -> Self {
        self.icon = icon;
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Attaches an in-place submenu opened when this item is activated or `ArrowRight` is pressed.
    pub fn submenu(mut self, entries: impl IntoIterator<Item = GlassMenuEntry>) -> Self {
        self.submenu = Some(entries.into_iter().collect());
        self
    }

    pub fn on_select(mut self, callback: impl Fn() + 'static) -> Self {
        self.on_select = Some(Rc::new(callback));
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn has_submenu(&self) -> bool {
        self.submenu
            .as_ref()
            .is_some_and(|entries| !entries.is_empty())
    }
}

/// Shared menu configuration owned by both [`super::GlassMenu`] and [`super::GlassContextMenu`].
#[derive(Clone)]
pub(super) struct MenuConfig {
    pub(super) entries: Vec<GlassMenuEntry>,
    pub(super) style: GlassStyle,
    pub(super) glass_enabled: bool,
    pub(super) menu_width: f32,
    pub(super) opaque_fill: Option<Color>,
    pub(super) opaque_border: Option<Border>,
    pub(super) on_dismiss: Option<Rc<dyn Fn()>>,
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            style: GlassStyle::regular().dark(true),
            glass_enabled: true,
            menu_width: 220.0,
            opaque_fill: None,
            opaque_border: None,
            on_dismiss: None,
        }
    }
}

impl MenuConfig {
    pub(super) fn set_menu_width(
        &mut self,
        field: &'static str,
        width: f32,
    ) -> Result<(), crate::LayoutConfigError> {
        crate::layout::configuration::validate_scalar(field, width)?;
        self.menu_width = width.max(120.0);
        Ok(())
    }

    pub(super) fn set_opaque_fill(
        &mut self,
        field: &'static str,
        color: Color,
    ) -> Result<(), ColorConfigError> {
        crate::theme::validate_color(field, color)?;
        self.opaque_fill = Some(color);
        Ok(())
    }
}

/// Shared submenu, active-row, and type-ahead navigation state.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct MenuNavState {
    pub(super) active_index: Option<usize>,
    pub(super) submenu_path: Vec<usize>,
    pub(super) type_ahead: String,
    pub(super) type_ahead_at: Option<Instant>,
}

impl MenuNavState {
    pub(super) fn clear(&mut self) {
        self.submenu_path.clear();
        self.active_index = None;
        self.clear_type_ahead();
    }

    pub(super) fn clear_type_ahead(&mut self) {
        self.type_ahead.clear();
        self.type_ahead_at = None;
    }

    pub(super) fn pop_submenu(&mut self) -> bool {
        if self.submenu_path.pop().is_some() {
            self.active_index = None;
            self.clear_type_ahead();
            true
        } else {
            false
        }
    }

    pub(super) fn activate_entry(
        &mut self,
        entries: &[GlassMenuEntry],
        idx: usize,
    ) -> Option<MenuStepOutcome> {
        let outcome =
            step_menu_activation(entries, &mut self.submenu_path, &mut self.active_index, idx)?;
        match &outcome {
            MenuStepOutcome::EnteredSubmenu => self.clear_type_ahead(),
            MenuStepOutcome::ActivatedLeaf(_) => self.clear(),
        }
        Some(outcome)
    }
}

pub(super) enum MenuStepOutcome {
    EnteredSubmenu,
    ActivatedLeaf(Option<Rc<dyn Fn()>>),
}

pub(super) enum MenuKeyOutcome {
    Ignored,
    Handled,
    Dismiss,
    ActivatedLeaf(Option<Rc<dyn Fn()>>),
}

/// Resolves an item activation against `entries` + `submenu_path`.
pub(super) fn step_menu_activation(
    entries: &[GlassMenuEntry],
    submenu_path: &mut Vec<usize>,
    active_index: &mut Option<usize>,
    idx: usize,
) -> Option<MenuStepOutcome> {
    let (cur_entries, _) = resolve_submenu(entries, submenu_path);
    let GlassMenuEntry::Item(item) = cur_entries.get(idx)? else {
        return None;
    };
    if item.disabled {
        return None;
    }
    if item.has_submenu() {
        submenu_path.push(idx);
        let (sub_entries, _) = resolve_submenu(entries, submenu_path);
        *active_index = enabled_entry_indices(sub_entries).first().copied();
        Some(MenuStepOutcome::EnteredSubmenu)
    } else {
        Some(MenuStepOutcome::ActivatedLeaf(item.on_select.clone()))
    }
}

pub(super) fn resolve_submenu<'a>(
    root: &'a [GlassMenuEntry],
    path: &[usize],
) -> (&'a [GlassMenuEntry], Option<&'a str>) {
    let mut current = root;
    let mut title = None;
    for &idx in path {
        match current.get(idx) {
            Some(GlassMenuEntry::Item(item)) => {
                if let Some(sub) = &item.submenu {
                    title = Some(item.label.as_str());
                    current = sub.as_slice();
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    (current, title)
}

pub(super) fn enabled_entry_indices(entries: &[GlassMenuEntry]) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match e {
            GlassMenuEntry::Item(item) if !item.disabled => Some(i),
            _ => None,
        })
        .collect()
}

pub(super) fn menu_panel_height(entries: &[GlassMenuEntry], has_back_header: bool) -> f32 {
    let mut h = 2.0 * MENU_PADDING_DP;
    let mut rows = 0usize;
    if has_back_header {
        h += MENU_ROW_HEIGHT_DP;
        rows += 1;
    }
    for entry in entries {
        h += match entry {
            GlassMenuEntry::Item(_) => MENU_ROW_HEIGHT_DP,
            GlassMenuEntry::Separator => MENU_SEPARATOR_HEIGHT_DP,
        };
        rows += 1;
    }
    if rows > 1 {
        h += (rows - 1) as f32 * MENU_GAP_DP;
    }
    h.max(MENU_ROW_HEIGHT_DP + 2.0 * MENU_PADDING_DP)
}

/// Maps a Y coordinate relative to the top of the menu panel to either `Back` (`Err(())`)
/// or an entry index (`Ok(Some(idx))`).
pub(super) fn hit_test_menu_row(
    entries: &[GlassMenuEntry],
    has_back_header: bool,
    local_y: f32,
) -> Result<Option<usize>, ()> {
    let mut y = MENU_PADDING_DP;
    if has_back_header {
        if local_y >= y && local_y <= y + MENU_ROW_HEIGHT_DP {
            return Err(());
        }
        y += MENU_ROW_HEIGHT_DP + MENU_GAP_DP;
    }
    for (idx, entry) in entries.iter().enumerate() {
        let row_h = match entry {
            GlassMenuEntry::Item(_) => MENU_ROW_HEIGHT_DP,
            GlassMenuEntry::Separator => MENU_SEPARATOR_HEIGHT_DP,
        };
        if local_y >= y && local_y <= y + row_h {
            return Ok(matches!(entry, GlassMenuEntry::Item(_)).then_some(idx));
        }
        y += row_h + MENU_GAP_DP;
    }
    Ok(None)
}

fn apply_type_ahead(
    nav: &mut MenuNavState,
    entries: &[GlassMenuEntry],
    ch: &str,
    now: Instant,
) -> bool {
    let timed_out = nav
        .type_ahead_at
        .is_none_or(|prev| now.saturating_duration_since(prev) > TYPE_AHEAD_TIMEOUT);
    if timed_out {
        nav.type_ahead.clear();
    }
    nav.type_ahead.push_str(&ch.to_lowercase());
    nav.type_ahead_at = Some(now);

    let enabled = enabled_entry_indices(entries);
    if enabled.is_empty() {
        return false;
    }
    let find_match = |prefix: &str, start_after: Option<usize>| -> Option<usize> {
        let start_pos = start_after
            .and_then(|cur| enabled.iter().position(|&i| i == cur))
            .map_or(0, |p| (p + 1) % enabled.len());
        for offset in 0..enabled.len() {
            let idx = enabled[(start_pos + offset) % enabled.len()];
            if let Some(GlassMenuEntry::Item(item)) = entries.get(idx)
                && item.label.to_lowercase().starts_with(prefix)
            {
                return Some(idx);
            }
        }
        None
    };

    if let Some(found) = find_match(&nav.type_ahead, None) {
        nav.active_index = Some(found);
        return true;
    }
    // Fallback: single-character cycling from after current index.
    let single = ch.to_lowercase();
    if let Some(found) = find_match(&single, nav.active_index) {
        nav.type_ahead = single;
        nav.active_index = Some(found);
        return true;
    }
    false
}

/// Shared keyboard navigation reducer for open menus.
pub(super) fn handle_menu_key(
    nav: &mut MenuNavState,
    root_entries: &[GlassMenuEntry],
    key: &Key,
    modifiers: Modifiers,
    now: Instant,
) -> MenuKeyOutcome {
    let (cur_entries, _) = resolve_submenu(root_entries, &nav.submenu_path);
    let enabled = enabled_entry_indices(cur_entries);

    match key {
        Key::Escape => MenuKeyOutcome::Dismiss,
        Key::ArrowDown => {
            if !enabled.is_empty() {
                nav.active_index = Some(match nav.active_index {
                    Some(cur) => enabled
                        .iter()
                        .copied()
                        .find(|&i| i > cur)
                        .unwrap_or(enabled[0]),
                    None => enabled[0],
                });
            }
            MenuKeyOutcome::Handled
        }
        Key::ArrowUp => {
            if !enabled.is_empty() {
                nav.active_index = Some(match nav.active_index {
                    Some(cur) => enabled
                        .iter()
                        .rev()
                        .copied()
                        .find(|&i| i < cur)
                        .unwrap_or(*enabled.last().unwrap()),
                    None => *enabled.last().unwrap(),
                });
            }
            MenuKeyOutcome::Handled
        }
        Key::Home => {
            nav.active_index = enabled.first().copied();
            MenuKeyOutcome::Handled
        }
        Key::End => {
            nav.active_index = enabled.last().copied();
            MenuKeyOutcome::Handled
        }
        Key::ArrowRight => {
            if let Some(idx) = nav.active_index
                && let Some(GlassMenuEntry::Item(item)) = cur_entries.get(idx)
                && !item.disabled
                && item.has_submenu()
            {
                let _ = nav.activate_entry(root_entries, idx);
                MenuKeyOutcome::Handled
            } else {
                MenuKeyOutcome::Ignored
            }
        }
        Key::ArrowLeft => {
            if nav.pop_submenu() {
                MenuKeyOutcome::Handled
            } else {
                MenuKeyOutcome::Ignored
            }
        }
        Key::Enter | Key::NumpadEnter | Key::Space => {
            if let Some(idx) = nav.active_index {
                match nav.activate_entry(root_entries, idx) {
                    Some(MenuStepOutcome::ActivatedLeaf(cb)) => MenuKeyOutcome::ActivatedLeaf(cb),
                    Some(MenuStepOutcome::EnteredSubmenu) | None => MenuKeyOutcome::Handled,
                }
            } else {
                MenuKeyOutcome::Ignored
            }
        }
        Key::Character(ch) if !modifiers.ctrl && !modifiers.alt && !modifiers.meta => {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            if apply_type_ahead(nav, cur_entries, s, now) {
                MenuKeyOutcome::Handled
            } else {
                MenuKeyOutcome::Ignored
            }
        }
        _ => MenuKeyOutcome::Ignored,
    }
}
