//! Liquid-glass confirmation overlay for persisted OSC 7577 resume records.

use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, ControlRole, ProductTokens, TextRole},
};
use harbor_app::command::{AppCommand, AppCommandRequest};
use harbor_app::resume_overlay::{ResumeOverlayState, ResumeRecordView};
use harbor_app::workspace::{ResolvedAppearance, WorkspaceUiController};
use harbor_widget::{
    ActionHandler, ActionOutcome, Button, ClipBehavior, Column, ComponentExt as _, ControlStyle,
    CrossAxisAlignment, DecoratedBox, Dispatcher, Expanded, Flexible, Icon, IntoChildView as _,
    KeyChord, LucideIcon, MainAxisAlignment, Padding, Row, ScrollView, Separator, ShortcutMap,
    input::event::{Key, Modifiers},
    view::{BuildCx, View},
    widgets::text_label::TextLabel,
};

pub(crate) fn render_with_appearance(
    _cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    overlay: &ResumeOverlayState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let overlay = overlay.clone();
    let ui = ui.clone();
    (move |cx: &mut BuildCx| panel(&overlay, cx, &ui, generation, appearance))
        .keyed(format!("resume-owner-{generation}"))
        .into_child_view()
}

fn resume_row(
    record: ResumeRecordView,
    dispatcher: &Dispatcher<AppCommandRequest>,
    generation: u64,
    tokens: &ProductTokens,
    cancel_style: &ControlStyle,
    confirm_style: &ControlStyle,
) -> View {
    let row_id = record.id;
    let discard_dispatch = dispatcher.clone();
    let resume_dispatch = dispatcher.clone();
    let row_discard_style = cancel_style.clone();
    let row_resume_style = confirm_style.clone();
    let cwd_label = record.cwd.map(|dir| format!("cwd: {dir}"));
    let warning_label = record.warning;
    harbor_widget::view! {
        Column::new()
            .shrink_wrap(true)
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(4.0)
            .expect("valid resume row gap")
            .keyed(format!("resume-row-{row_id}")) => {
            TextLabel::new(record.escaped_command)
                .foreground(tokens.foreground)
                .expect("valid resume cmd color");
            if let Some(cwd_text) = cwd_label {
                design::text_with_tokens(cwd_text, TextRole::Supporting, tokens);
            }
            if let Some(warn_text) = warning_label {
                Row::new()
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .gap(6.0)
                    .expect("valid warn row gap") => {
                    Icon::new(LucideIcon::TriangleAlert)
                        .size(14.0)
                        .expect("valid warn icon size")
                        .foreground(tokens.warning)
                        .expect("valid warn icon color");
                    TextLabel::new(warn_text)
                        .foreground(tokens.warning)
                        .expect("valid warn text color");
                }
            }
            Row::new()
                .main_axis_alignment(MainAxisAlignment::End)
                .gap(8.0) => {
                Button::text("Discard")
                    .style(row_discard_style)
                    .expect("valid discard button style")
                    .on_click(move |_| {
                        discard_dispatch.dispatch(AppCommandRequest::popup(
                            AppCommand::DiscardPendingRecord(row_id),
                            generation,
                        ));
                    })
                    .keyed(format!("resume-discard-{row_id}"));
                Button::text("Resume")
                    .style(row_resume_style)
                    .expect("valid resume button style")
                    .on_click(move |_| {
                        resume_dispatch.dispatch(AppCommandRequest::popup(
                            AppCommand::ResumePendingRecord(row_id),
                            generation,
                        ));
                    })
                    .keyed(format!("resume-accept-{row_id}"));
            }
            Separator::horizontal().color(tokens.divider);
        }
    }
}

fn panel(
    overlay: &ResumeOverlayState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    resolved_appearance: ResolvedAppearance,
) -> View {
    let dispatcher = ui.dispatcher();
    let tokens = ProductTokens::resolve(resolved_appearance);
    let glass = GlassAppearance::for_appearance(resolved_appearance, true);
    let cancel_style = design::control_with_tokens(cx, ControlRole::Secondary, &tokens);
    let confirm_style = design::control_with_tokens(cx, ControlRole::Primary, &tokens);

    let esc_dispatch = dispatcher.clone();
    let actions = ActionHandler::new(move |_: ResumeShortcut| {
        esc_dispatch.dispatch(AppCommandRequest::popup(
            AppCommand::CloseResumeOverlay,
            generation,
        ));
        ActionOutcome::Consumed
    });
    let shortcuts = ShortcutMap::new().bind(
        KeyChord::new(Key::Escape, Modifiers::default()),
        ResumeShortcut::Close,
    );

    let records = overlay.records().to_vec();
    let count = records.len();
    let title = if count == 1 {
        "Resume 1 interrupted session?".to_owned()
    } else {
        format!("Resume {count} interrupted sessions?")
    };

    let close_dispatch = dispatcher.clone();
    let discard_all_dispatch = dispatcher.clone();
    let resume_all_dispatch = dispatcher.clone();

    let content = harbor_widget::view! {
        actions => {
            shortcuts => {
                Column::new()
                    .shrink_wrap(true)
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .gap(10.0) => {
                    Row::new()
                        .cross_axis_alignment(CrossAxisAlignment::Center)
                        .gap(10.0)
                        .expect("valid resume header gap")
                        .keyed("resume-header") => {
                        Icon::new(LucideIcon::TriangleAlert)
                            .size(20.0)
                            .expect("valid resume icon size")
                            .foreground(tokens.warning)
                            .expect("valid resume icon color")
                            .keyed("resume-icon");
                        Expanded::new() => {
                            design::text_with_tokens(title, TextRole::Title, &tokens)
                                .keyed("resume-title");
                        }
                    }
                    Flexible::new() => {
                        DecoratedBox::new(glass.input())
                            .clip_behavior(ClipBehavior::None)
                            .keyed("resume-list-frame") => {
                            Padding::all(6.0).expect("valid resume padding") => {
                                ScrollView::new()
                                    .controller(overlay.scroll_controller())
                                    .shrink_wrap(true)
                                    .keyed("resume-list-scroll") => {
                                    Column::new()
                                        .shrink_wrap(true)
                                        .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                        .gap(8.0) => {
                                        for record in records {
                                            resume_row(
                                                record,
                                                &dispatcher,
                                                generation,
                                                &tokens,
                                                &cancel_style,
                                                &confirm_style,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Column::new()
                        .cross_axis_alignment(CrossAxisAlignment::Stretch)
                        .gap(10.0)
                        .expect("valid resume footer gap")
                        .keyed("resume-footer") => {
                        Row::new()
                            .wrap(true)
                            .main_axis_alignment(MainAxisAlignment::End)
                            .gap(10.0) => {
                            Button::text("Close")
                                .style(cancel_style.clone())
                                .expect("valid close button style")
                                .focus_handle(overlay.close_focus())
                                .on_click(move |_| {
                                    close_dispatch.dispatch(AppCommandRequest::popup(
                                        AppCommand::CloseResumeOverlay,
                                        generation,
                                    ));
                                })
                                .keyed("resume-close");
                            Button::text("Discard All")
                                .style(cancel_style)
                                .expect("valid discard all button style")
                                .on_click(move |_| {
                                    discard_all_dispatch.dispatch(AppCommandRequest::popup(
                                        AppCommand::DiscardAllPendingRecords,
                                        generation,
                                    ));
                                })
                                .keyed("resume-discard-all");
                            Button::text("Resume All")
                                .style(confirm_style)
                                .expect("valid resume all button style")
                                .on_click(move |_| {
                                    resume_all_dispatch.dispatch(AppCommandRequest::popup(
                                        AppCommand::ResumeAllPendingRecords,
                                        generation,
                                    ));
                                })
                                .keyed("resume-accept-all");
                        }
                    }
                }
            }
        }
    };

    crate::appearance::modal_dialog_with_appearance(
        format!("resume-{generation}"),
        640.0,
        Some(520.0),
        12.0,
        resolved_appearance,
        content,
    )
}

#[derive(Clone, Copy)]
enum ResumeShortcut {
    Close,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use crate::workspace::tab_workspace;
    use harbor_app::resume_overlay::ResumeRecordView;
    use harbor_app::tab_manager::{PaneBinding, PaneId, SessionId, TabId, TabSnapshot};
    use harbor_app::terminal_view::TerminalWidgetBridge;
    use harbor_app::workspace::WorkspaceUiController;
    use harbor_widget::{renderer::Viewport, runtime::Runtime, scene::primitive::ExternalDrawId};

    #[test]
    #[allow(clippy::arc_with_non_send_sync)]
    fn resume_overlay_renders_normal_and_credential_warning_rows_without_panicking() {
        let snapshots = vec![TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            title: "Terminal 1".into(),
            unread: false,
            draw_id: ExternalDrawId::new(1),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            progress: harbor_app::tab_manager::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
        }];
        let (bridge, _handle) = TerminalWidgetBridge::new_remote(
            ExternalDrawId::new(1),
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        let ui = WorkspaceUiController::new(snapshots, Some(bridge), 1024.0);
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(1024, 720, 1.0));
        runtime.set_root(tab_workspace(ui.clone(), false));
        runtime.update(Instant::now());

        let opened = ui.open_or_update_resume_overlay(
            vec![
                ResumeRecordView {
                    id: 1,
                    escaped_command: "pi --session s1".into(),
                    program: "pi".into(),
                    arg_count: 3,
                    cwd: Some(r"C:\work".into()),
                    report_time: 100,
                    suspected_credentials: false,
                    warning: None,
                },
                ResumeRecordView {
                    id: 2,
                    escaped_command: "other --token=redacted".into(),
                    program: "other".into(),
                    arg_count: 2,
                    cwd: None,
                    report_time: 101,
                    suspected_credentials: true,
                    warning: Some("Suspected credential arguments detected.".into()),
                },
            ],
            true,
        );
        assert!(opened.is_some());
        assert!(ui.resume_overlay_is_open());
        runtime.update(Instant::now());
        assert!(ui.close_active_resume_overlay());
        assert!(!ui.resume_overlay_is_open());
    }
}
