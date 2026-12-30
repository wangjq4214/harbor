//! Structured TOML keybinding parsing and atomic conflict resolution.

use std::collections::{HashMap, HashSet};

use harbor_config::{RawKeybinding, RawKeybindings};
use harbor_widget::ext::{Key, Modifiers};
use harbor_widget::prelude::KeyChord;

use super::registry::command_registry_slice;
use super::{AppCommand, CommandDescriptor};

/// A complete, conflict-free keybinding table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedKeybindings {
    bindings: Vec<(KeyChord, AppCommand)>,
}

impl ResolvedKeybindings {
    pub fn bindings(&self) -> impl Iterator<Item = (KeyChord, AppCommand)> + '_ {
        self.bindings.iter().copied()
    }

    /// Formats the first resolved chord bound to `command` (for example `"Ctrl+Shift+M"`),
    /// or returns `None` when the command is unbound.
    pub fn format_first_shortcut(&self, command: AppCommand) -> Option<String> {
        self.bindings
            .iter()
            .find(|(_, bound)| *bound == command)
            .map(|(chord, _)| chord.display_parts().join("+"))
    }
}

/// Result of resolving raw startup settings against the command registry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindingResolution {
    pub keybindings: ResolvedKeybindings,
    pub diagnostics: Vec<String>,
    pub used_defaults: bool,
}

pub(super) fn default_bindings(registry: &[CommandDescriptor]) -> ResolvedKeybindings {
    ResolvedKeybindings {
        bindings: registry
            .iter()
            .flat_map(|entry| {
                entry
                    .default_chords
                    .iter()
                    .copied()
                    .map(|chord| (chord, entry.command))
            })
            .collect(),
    }
}

/// Resolves a live candidate without exposing startup fallback as acceptance.
pub fn validate_keybindings(raw: &RawKeybindings) -> Result<ResolvedKeybindings, Vec<String>> {
    let resolution = resolve_keybindings(raw);
    if resolution.used_defaults {
        Err(resolution.diagnostics)
    } else {
        Ok(resolution.keybindings)
    }
}

/// Resolves all overrides atomically. Any semantic error restores all defaults.
pub fn resolve_keybindings(raw: &RawKeybindings) -> KeybindingResolution {
    let registry = command_registry_slice();
    let defaults = default_bindings(registry);
    let mut diagnostics = Vec::new();
    if !raw.valid {
        diagnostics.push("keybindings: invalid value shape; using all defaults".to_owned());
        return KeybindingResolution {
            keybindings: defaults,
            diagnostics,
            used_defaults: true,
        };
    }

    let by_id: HashMap<_, _> = registry.iter().map(|entry| (entry.id, entry)).collect();
    for id in raw.entries.keys() {
        if !by_id.contains_key(id.as_str()) {
            diagnostics.push(format!("keybindings: unknown command `{id}`"));
        }
    }

    let mut bindings = Vec::new();
    let mut owners: HashMap<KeyChord, &str> = HashMap::new();
    for entry in registry {
        let configured = raw.entries.get(entry.id);
        let mut local = HashSet::new();
        if let Some(raw_bindings) = configured {
            for (index, raw_binding) in raw_bindings.iter().enumerate() {
                match parse_keybinding(raw_binding) {
                    Ok(chord) => {
                        if !local.insert(chord) {
                            diagnostics.push(format!(
                                "keybindings.{}.bindings[{index}] repeats a binding",
                                entry.id
                            ));
                            continue;
                        }
                        if let Some(owner) = owners.insert(chord, entry.id) {
                            diagnostics.push(format!(
                                "keybindings.{}.bindings[{index}] conflicts with `{owner}`",
                                entry.id
                            ));
                        }
                        bindings.push((chord, entry.command));
                    }
                    Err(reason) => diagnostics.push(format!(
                        "keybindings.{}.bindings[{index}] {reason}",
                        entry.id
                    )),
                }
            }
        } else {
            for chord in &entry.default_chords {
                if let Some(owner) = owners.insert(*chord, entry.id) {
                    diagnostics.push(format!(
                        "default keybinding conflict between `{owner}` and `{}`",
                        entry.id
                    ));
                }
                bindings.push((*chord, entry.command));
            }
        }
    }

    if diagnostics.is_empty() {
        KeybindingResolution {
            keybindings: ResolvedKeybindings { bindings },
            diagnostics,
            used_defaults: false,
        }
    } else {
        KeybindingResolution {
            keybindings: defaults,
            diagnostics,
            used_defaults: true,
        }
    }
}

/// Parses one documented structured single-stroke binding with an exact modifier set.
pub(super) fn parse_keybinding(raw: &RawKeybinding) -> Result<KeyChord, &'static str> {
    let mut modifiers = Modifiers::default();
    for raw_modifier in &raw.modifiers {
        let modifier = raw_modifier.trim().to_ascii_lowercase();
        match modifier.as_str() {
            "ctrl" | "control" if !modifiers.ctrl => modifiers.ctrl = true,
            "shift" if !modifiers.shift => modifiers.shift = true,
            "alt" if !modifiers.alt => modifiers.alt = true,
            "meta" | "super" | "win" if !modifiers.meta => modifiers.meta = true,
            "ctrl" | "control" | "shift" | "alt" | "meta" | "super" | "win" => {
                return Err("contains a repeated modifier");
            }
            _ => return Err("contains an unsupported modifier"),
        }
    }

    let key = raw.key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return Err("key must not be empty");
    }
    Ok(KeyChord::new(parse_key(&key)?, modifiers))
}

pub(super) fn parse_key(token: &str) -> Result<Key, &'static str> {
    let named = match token {
        "tab" => Some(Key::Tab),
        "enter" => Some(Key::Enter),
        "space" => Some(Key::Space),
        "escape" | "esc" => Some(Key::Escape),
        "backspace" => Some(Key::Backspace),
        "insert" => Some(Key::Insert),
        "delete" => Some(Key::Delete),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" | "page-up" => Some(Key::PageUp),
        "pagedown" | "page-down" => Some(Key::PageDown),
        "up" => Some(Key::ArrowUp),
        "down" => Some(Key::ArrowDown),
        "left" => Some(Key::ArrowLeft),
        "right" => Some(Key::ArrowRight),
        "f1" => Some(Key::F1),
        "f2" => Some(Key::F2),
        "f3" => Some(Key::F3),
        "f4" => Some(Key::F4),
        "f5" => Some(Key::F5),
        "f6" => Some(Key::F6),
        "f7" => Some(Key::F7),
        "f8" => Some(Key::F8),
        "f9" => Some(Key::F9),
        "f10" => Some(Key::F10),
        "f11" => Some(Key::F11),
        "f12" => Some(Key::F12),
        _ => None,
    };
    if let Some(key) = named {
        return Ok(key);
    }
    let mut chars = token.chars();
    match (chars.next(), chars.next()) {
        (Some(character), None) if !character.is_control() => Ok(Key::Character(character)),
        _ => Err("contains an unsupported key"),
    }
}
