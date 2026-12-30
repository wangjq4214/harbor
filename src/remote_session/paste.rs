//! Clipboard text and image paste handling for `RemoteSessionCoordinator`.

use harbor_app::command::{AppCommand, CommandCompletion};
use harbor_ipc::protocol::ClientMessage;
use harbor_terminal::input::PasteDisposition;

use super::{HostEffects as CommandEffect, RemoteSessionCoordinator};

impl RemoteSessionCoordinator {
    pub(super) fn handle_paste_command(
        &mut self,
        from_palette: bool,
        command: AppCommand,
    ) -> CommandEffect {
        let Some(sid) = self.panes.target_terminal_session_id(&self.workspace_ui) else {
            return CommandEffect::default();
        };
        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(_) => {
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                return CommandEffect::default();
            }
        };
        if let Ok(text) = clipboard.get_text()
            && !text.is_empty()
        {
            let modes = self
                .panes
                .get(&sid)
                .map(|p| p.remote.input_modes())
                .unwrap_or_default();
            return match PasteDisposition::decide(modes, &text) {
                PasteDisposition::SendDirect => {
                    self.ipc.send(&ClientMessage::PasteText {
                        session_id: sid,
                        text,
                    });
                    self.complete_palette(command, from_palette, CommandCompletion::Applied);
                    CommandEffect::default()
                }
                PasteDisposition::Confirm { raw_text } => {
                    let preview_lines: Vec<String> = raw_text
                        .lines()
                        .map(harbor_terminal::ext::safe_preview_line)
                        .collect();
                    let preview = preview_lines.join("\n");
                    let req = harbor_app::overlay::confirmation::ConfirmationRequest::paste(
                        raw_text.lines().count(),
                        preview,
                    );
                    let (generation, focus) = self.workspace_ui.open_confirmation(req);
                    self.paste
                        .confirmation
                        .open(generation, sid, raw_text, from_palette);
                    CommandEffect::focus_and_frame(focus)
                }
            };
        }

        if !self.paste.image_path {
            self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
            return CommandEffect::default();
        }
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(_) => {
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                return CommandEffect::default();
            }
        };
        match decide_clipboard_image_paste(
            self.paste.image_path,
            self.panes.is_remote_ssh_session(sid),
            &self.paste.clipboard_images_dir,
            image.width,
            image.height,
            &image.bytes,
            std::time::SystemTime::now(),
        ) {
            ClipboardImagePasteOutcome::Inject(path) => {
                self.ipc.send(&ClientMessage::PasteImagePath {
                    session_id: sid,
                    path: path.to_string_lossy().into_owned(),
                });
                self.complete_palette(command, from_palette, CommandCompletion::Applied);
                CommandEffect::default()
            }
            ClipboardImagePasteOutcome::Notice(message) => {
                self.workspace_ui.publish_configuration_notice(
                    harbor_app::overlay::notifications::ConfigurationNoticeSource::Operation,
                    Some(message),
                );
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                CommandEffect::frame()
            }
            ClipboardImagePasteOutcome::Unchanged => {
                self.complete_palette(command, from_palette, CommandCompletion::Unchanged);
                CommandEffect::default()
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ClipboardImagePasteOutcome {
    Inject(std::path::PathBuf),
    Notice(String),
    Unchanged,
}

fn decide_clipboard_image_paste(
    enabled: bool,
    is_remote_ssh: bool,
    dir: &std::path::Path,
    width: usize,
    height: usize,
    rgba: &[u8],
    now: std::time::SystemTime,
) -> ClipboardImagePasteOutcome {
    if !enabled {
        return ClipboardImagePasteOutcome::Unchanged;
    }
    if is_remote_ssh {
        return ClipboardImagePasteOutcome::Notice(
            "Remote SSH sessions do not support clipboard image upload or path injection."
                .to_owned(),
        );
    }
    let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else {
        return ClipboardImagePasteOutcome::Notice(format!(
            "Clipboard image paste failed: {}",
            crate::clipboard_image::ClipboardImageError::InvalidDimensions
        ));
    };
    match crate::clipboard_image::save_rgba_png(dir, w, h, rgba, now) {
        Ok(path) => ClipboardImagePasteOutcome::Inject(path),
        Err(err) => {
            ClipboardImagePasteOutcome::Notice(format!("Clipboard image paste failed: {err}"))
        }
    }
}

#[cfg(test)]
mod clipboard_image_paste_tests {
    use super::*;

    #[test]
    fn disabled_and_ssh_refuse_without_writing_temp_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("clipboard-images");
        let rgba = vec![255u8; 4 * 2 * 2];
        let now = std::time::SystemTime::now();

        assert_eq!(
            decide_clipboard_image_paste(false, false, &dir, 2, 2, &rgba, now),
            ClipboardImagePasteOutcome::Unchanged
        );
        assert!(!dir.exists());

        match decide_clipboard_image_paste(true, true, &dir, 2, 2, &rgba, now) {
            ClipboardImagePasteOutcome::Notice(msg) => {
                assert!(msg.contains("Remote SSH"));
            }
            other => panic!("expected SSH notice, got {other:?}"),
        }
        assert!(!dir.exists(), "SSH refusal must happen before writing PNG");

        match decide_clipboard_image_paste(true, false, &dir, 2, 2, &rgba, now) {
            ClipboardImagePasteOutcome::Inject(path) => {
                assert!(path.exists());
                let long_dir = crate::temp_store::to_long_path(dir.clone());
                assert!(
                    path.starts_with(&long_dir),
                    "expected {path:?} to start with {long_dir:?}"
                );
            }
            other => panic!("expected inject outcome, got {other:?}"),
        }
    }

    #[test]
    fn invalid_image_reports_non_leaky_notice() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("secret-dir-sentinel");
        let now = std::time::SystemTime::now();
        match decide_clipboard_image_paste(true, false, &dir, 2, 2, &[0u8; 4], now) {
            ClipboardImagePasteOutcome::Notice(msg) => {
                assert!(!msg.contains("secret-dir-sentinel"));
            }
            other => panic!("expected notice, got {other:?}"),
        }
        assert!(!dir.exists());
    }
}
