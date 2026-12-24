//! DEC private/standard mode dispatch, Kitty keyboard stack, focus reporting, and synced output.

use super::focus_reporting::FocusReporting;
use super::synchronized_output::SynchronizedOutput;
use super::{ModeStatus, Screen};

impl Screen {
    pub fn set_private_mode(&mut self, param: usize, enabled: bool) {
        match param {
            FocusReporting::MODE => self.focus_reporting.set_enabled(enabled),
            9001 => self.win32_input_mode = enabled,
            47 => {
                if enabled {
                    self.request_alt_enter(false);
                } else {
                    self.request_alt_exit();
                }
            }
            1047 | 1049 => {
                if enabled {
                    self.request_alt_enter(true);
                } else {
                    self.request_alt_exit();
                }
            }
            1048 => {
                if enabled {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            SynchronizedOutput::MODE => {
                if enabled {
                    self.synchronized_output.enable();
                } else {
                    self.synchronized_output.disable();
                }
            }
            other => {
                if !self.active.cursor.set_private_mode(other, enabled) {
                    tracing::warn!("unsupported private mode: ?{}", other);
                }
            }
        }
    }

    pub fn set_standard_mode(&mut self, param: usize, enabled: bool) {
        if !self.active.cursor.set_standard_mode(param, enabled) {
            tracing::warn!("unsupported standard mode: {}", param);
        }
    }

    pub(crate) fn mode_status(&self, private: bool, param: usize) -> ModeStatus {
        let enabled = if private {
            match param {
                FocusReporting::MODE => return self.focus_reporting.mode_status(),
                9001 => return ModeStatus::from(self.win32_input_mode),
                47 | 1047 | 1049 => Some(self.is_alt()),
                1048 => Some(self.active.cursor.cursor.saved.is_some()),
                SynchronizedOutput::MODE => return self.synchronized_output.mode_status(),
                _ => self.active.cursor.private_mode_enabled(param),
            }
        } else {
            self.active.cursor.standard_mode_enabled(param)
        };
        enabled.map(ModeStatus::from).unwrap_or(ModeStatus::Unknown)
    }

    pub fn set_application_keypad(&mut self, enabled: bool) {
        self.active.cursor.set_application_keypad(enabled);
    }

    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.active.cursor.modes.kitty_keyboard.active_effective()
    }

    #[cfg(test)]
    pub(crate) fn kitty_keyboard_raw_flags(&self) -> u8 {
        self.active.cursor.modes.kitty_keyboard.active_raw()
    }

    pub fn push_kitty_keyboard_flags(&mut self, flags: usize) {
        self.active.cursor.modes.kitty_keyboard.push(flags);
    }

    pub fn pop_kitty_keyboard_flags(&mut self, count: usize) {
        self.active.cursor.modes.kitty_keyboard.pop(count);
    }

    pub fn set_kitty_keyboard_flags(&mut self, flags: usize, mode: usize) {
        self.active.cursor.modes.kitty_keyboard.set(flags, mode);
    }

    pub fn modify_other_keys(&self) -> u8 {
        self.active.cursor.modes.modify_other_keys
    }

    pub fn set_modify_other_keys(&mut self, level: u8) {
        if matches!(level, 0..=2) {
            self.active.cursor.modes.modify_other_keys = level;
        }
    }

    #[cfg(test)]
    pub(crate) fn kitty_keyboard_stack_len(&self) -> usize {
        self.active.cursor.modes.kitty_keyboard.len()
    }

    pub(crate) fn ordinary_present_eligible(&self) -> bool {
        self.synchronized_output.ordinary_present_eligible()
    }

    pub(crate) fn observe_focus(&mut self, event: crate::input::TerminalFocusEvent) -> bool {
        self.focus_reporting.observe(event)
    }

    pub(crate) fn clear_synchronized_output(&mut self) {
        self.synchronized_output.clear();
    }
}
