//! Application-owned quick-save naming and in-window review presentation.

mod project_review;

use crate::{
    appearance::{
        GlassAppearance,
        design_system::{self as design, ControlRole, TextRole},
        glass_icon_button_style,
    },
    search_bar::popup_icon_button,
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    notifications::ConfigurationNoticeSource,
    workspace::{QuickSaveLifetime, QuickSaveState, WorkspaceUiController},
};
use harbor_widget::{
    ActionHandler, ActionOutcome, Align, Alignment2D, Button, Checkbox, Column, ComponentExt as _,
    ConstrainedBox, CrossAxisAlignment, Expanded, Focus, FocusScope, Insets, KeyChord, LucideIcon,
    Padding, Portal, Row, ScrollView, ShortcutMap, TextEditingController, TextField,
    input::event::{Key, Modifiers},
    view::{BuildCx, Component, View},
    widgets::text_label::TextLabel,
};

pub(crate) fn render(
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    save: &QuickSaveState,
    generation: u64,
) -> View {
    let save = save.clone();
    let ui = ui.clone();
    harbor_widget::ThemeProvider::new(design::theme(cx.theme()))
        .expect("valid application theme")
        .child(
            (move |cx: &mut BuildCx| panel(&save, cx, &ui, generation))
                .keyed(format!("quick-save-owner-{generation}")),
        )
        .build(cx)
}

/// Keep control characters inert without exposing Rust's Debug formatting.
pub(super) fn display_value(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '\\' | '"' | '\'' => ch.to_string(),
            _ => ch.escape_debug().to_string(),
        })
        .collect()
}

/// Borderless, selectable text keeps long captured values accessible by keyboard.
pub(super) fn review_line(text: String, key: &'static str) -> View {
    View::deferred(
        (move |cx: &mut BuildCx| {
            let input = cx.use_state(|| TextEditingController::new(text.clone()));
            if input.read().text() != text {
                input.read().set_text(text.clone());
            }
            harbor_widget::EditableText::new(input.read().clone())
                .read_only(true)
                .foreground(design::FOREGROUND)
                .unwrap()
                .build(cx)
        })
        .keyed(key),
    )
}

/// Explanations use UI text geometry; captured values remain selectable editors.
pub(super) fn review_message(text: impl Into<String>, key: &'static str, warning: bool) -> View {
    View::deferred(
        design::text(
            text,
            if warning {
                TextRole::Warning
            } else {
                TextRole::Supporting
            },
        )
        .keyed(key),
    )
}

fn review_label(text: &str) -> TextLabel {
    design::text(text, TextRole::Label)
}

fn review_divider(key: &'static str) -> View {
    View::deferred(
        harbor_widget::Separator::horizontal()
            .color(design::DIVIDER)
            .unwrap()
            .keyed(key),
    )
}

/// A label stays closer to its field than to the next field or section.
pub(super) fn review_field(cx: &mut BuildCx, label: &str, field: View) -> View {
    Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::LABEL_GAP)
        .unwrap()
        .push_child(review_label(label).build(cx))
        .push_child(field)
        // Conditional target fields must not retire the neighboring directory editor.
        .keyed(format!("review-field-{label}"))
        .build(cx)
}

pub(super) fn review_block(cx: &mut BuildCx, title: &str, heading_key: &'static str) -> Column {
    Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::FIELD_GAP)
        .unwrap()
        .push_child(
            design::text(title, TextRole::Section)
                .keyed(heading_key)
                .build(cx),
        )
}

fn review_header(
    save: &QuickSaveState,
    cx: &mut BuildCx,
    name: &str,
    generation: u64,
    dispatch: &harbor_widget::Dispatcher<AppCommandRequest>,
) -> View {
    let back = dispatch.clone();
    Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::LABEL_GAP)
        .unwrap()
        .push_child(
            Focus::new()
                .focus_handle(save.focus)
                .child(design::text("Save preset", TextRole::Title))
                .build(cx),
        )
        .push_child(
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(design::LABEL_GAP)
                .unwrap()
                .push_child(Expanded::new().child(review_line(display_value(name), "review-name")))
                .push_child(
                    Button::text("Edit name")
                        .style(design::control(cx, ControlRole::Quiet))
                        .unwrap()
                        .disabled(save.pending())
                        .on_click(move |_| {
                            back.dispatch(AppCommandRequest::popup(
                                AppCommand::EditQuickSave,
                                generation,
                            ))
                        })
                        .keyed("quick-save-back"),
                )
                .build(cx),
        )
        .keyed("review-header")
        .build(cx)
}

fn environment_overrides_section(
    save: &QuickSaveState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
) -> View {
    // Opt-in choices and their independent acknowledgement never live in disclosure.
    let mut overrides = if save.draft.launch.environment.is_empty() {
        Column::new().cross_axis_alignment(CrossAxisAlignment::Stretch)
    } else {
        review_block(cx, "Environment variables", "overrides-heading")
    };
    overrides = overrides.push_child(review_message(
        if save.draft.launch.environment.is_empty() {
            "No environment overrides will be saved.".into()
        } else {
            format!(
                "{} of {} overrides selected. Values stay hidden; unselected entries are excluded.",
                save.selected.len(),
                save.draft.launch.environment.len()
            )
        },
        "review-overrides",
        false,
    ));
    for (index, key) in save.draft.launch.environment.keys().enumerate() {
        let selected = save.selected.contains(key);
        let key = key.clone();
        let change = ui.clone();
        overrides = overrides.push_child(View::deferred(
            Checkbox::new(display_value(&key), selected)
                .style(design::control(cx, ControlRole::Checkbox))
                .unwrap()
                .disabled(save.pending())
                .on_change(move |checked| {
                    change.update_quick_save(generation, |save| {
                        if checked {
                            save.selected.insert(key.clone());
                        } else {
                            save.selected.remove(&key);
                        }
                        save.acknowledged = false;
                    });
                })
                .keyed(format!("environment-{index}")),
        ));
    }
    if !save.selected.is_empty() {
        let change = ui.clone();
        overrides = overrides.push_child(View::deferred(
            Checkbox::new(
                "Selected variables contain no passwords or tokens",
                save.acknowledged,
            )
            .style(design::control(cx, ControlRole::Checkbox))
            .unwrap()
            .disabled(save.pending())
            .on_change(move |checked| {
                change.update_quick_save(generation, |save| save.acknowledged = checked)
            })
            .keyed("quick-save-ack"),
        ));
        if !save.acknowledged {
            overrides = overrides.push_child(review_message(
                "Check the selected variables and confirm above before saving.",
                "override-error",
                true,
            ));
        }
    }
    overrides.build(cx)
}

fn source_details_section(
    save: &QuickSaveState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
) -> View {
    let mut details = Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::FIELD_GAP)
        .unwrap();
    let suspicious_source = harbor_config::project::suspected_credentials(&save.draft.launch.args);
    if suspicious_source {
        details = details.push_child(review_message(
            "Source startup arguments are hidden because they may contain credentials. They are not saved or replayed.",
            "source-secret-warning",
            true,
        ));
    }
    let change = ui.clone();
    details = details.push_child(
        Row::new()
            .push_child(View::deferred(
                Button::icon(
                    if save.details_open {
                        LucideIcon::ChevronUp
                    } else {
                        LucideIcon::ChevronDown
                    },
                    "Source details",
                )
                .style(design::control(cx, ControlRole::Quiet))
                .unwrap()
                .disabled(save.pending())
                .on_click(move |_| {
                    change.update_quick_save(generation, |save| {
                        save.details_open = !save.details_open
                    })
                })
                .keyed("quick-save-details"),
            ))
            .build(cx),
    );
    if save.details_open {
        let arguments = if suspicious_source {
            "[hidden: suspected credentials]".into()
        } else if save.draft.launch.args.is_empty() {
            "None".into()
        } else {
            save.draft
                .launch
                .args
                .iter()
                .map(|arg| {
                    if arg.is_empty() || arg.chars().any(|ch| ch.is_whitespace() || ch == '"') {
                        format!("{arg:?}")
                    } else {
                        display_value(arg)
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let directory = save
            .draft
            .launch
            .directory
            .as_ref()
            .map(|path| display_value(&path.to_string_lossy()))
            .unwrap_or_else(|| "Unknown".into());
        details = details
            .push_child(review_line(
                format!(
                    "Source program (provenance): {}",
                    display_value(
                        save.draft
                            .launch
                            .program
                            .as_deref()
                            .unwrap_or("Default shell")
                    )
                ),
                "review-program",
            ))
            .push_child(review_line(
                format!("Source arguments (not replayed): {arguments}"),
                "review-args",
            ))
            .push_child(review_line(
                format!("Initial directory (not current-directory evidence): {directory}"),
                "review-directory",
            ))
            .push_child(review_message(
                "The preset uses its selected environment, project directory and included agent, not the source shell's startup arguments. History, nested environments and virtual-environment activation are not restored.",
                "project-limitations",
                false,
            ));
    }
    details.build(cx)
}

fn review_footer(
    save: &QuickSaveState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    recipe_blocked: bool,
    dispatch: &harbor_widget::Dispatcher<AppCommandRequest>,
) -> View {
    let cancel = dispatch.clone();
    let commit = ui.clone();
    Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(8.0)
        .unwrap()
        .push_child(review_divider("actions-divider"))
        .push_child(
            Row::new()
                .wrap(true)
                .main_axis_alignment(harbor_widget::MainAxisAlignment::End)
                .gap(8.0)
                .unwrap()
                .push_child(View::deferred(
                    Button::text("Cancel")
                        .style(design::control(cx, ControlRole::Quiet))
                        .unwrap()
                        .disabled(save.pending())
                        .on_click(move |_| {
                            cancel.dispatch(AppCommandRequest::popup(
                                AppCommand::CancelQuickSave,
                                generation,
                            ))
                        })
                        .keyed("quick-save-cancel"),
                ))
                .push_child(View::deferred(
                    Button::text(if save.pending() { "Saving…" } else { "Save" })
                        .style(design::control(cx, ControlRole::Primary))
                        .unwrap()
                        .disabled(save.pending() || recipe_blocked || !save.overrides_approved())
                        .on_click(move |_| commit.queue_quick_save(generation))
                        .keyed("quick-save-final"),
                ))
                .build(cx),
        )
        .keyed("review-footer")
        .build(cx)
}

fn naming_step(
    save: &QuickSaveState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    appearance: &GlassAppearance,
    dispatch: &harbor_widget::Dispatcher<AppCommandRequest>,
) -> View {
    let changed = ui.clone();
    let submit = dispatch.clone();
    let cancel = dispatch.clone();
    let input = TextField::new(save.input.clone())
        .decoration(appearance.input())
        .foreground(design::FOREGROUND)
        .unwrap()
        .padding(6.0)
        .unwrap()
        .placeholder("Preset name…")
        .focus_handle(save.focus)
        .on_change(move |_| {
            if changed.is_popup_generation_current(generation) {
                changed.publish_configuration_notice(ConfigurationNoticeSource::QuickSave, None);
            }
        })
        .on_submit(move |_| {
            submit.dispatch(AppCommandRequest::popup(
                AppCommand::AdvanceQuickSave,
                generation,
            ))
        })
        .on_escape(move || {
            cancel.dispatch(AppCommandRequest::popup(
                AppCommand::CancelQuickSave,
                generation,
            ))
        });
    let advance = dispatch.clone();
    let button = popup_icon_button(LucideIcon::Check, glass_icon_button_style(cx))
        .disabled(save.pending())
        .on_activate(move |_| {
            advance.dispatch(AppCommandRequest::popup(
                AppCommand::AdvanceQuickSave,
                generation,
            ))
        });
    ConstrainedBox::new()
        .max_height_with(|metrics| metrics.line_height + 12.0)
        .child(
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(4.0)
                .unwrap()
                .push_child(
                    Expanded::new()
                        .child(View::deferred(
                            input.keyed(format!("save-editor-{generation}")),
                        ))
                        .build(cx),
                )
                .push_child(View::deferred(button.keyed("save-advance")))
                .build(cx),
        )
        .build(cx)
}

fn panel(
    save: &QuickSaveState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
) -> View {
    cx.use_state(|| {
        std::rc::Rc::new(QuickSaveLifetime {
            ui: ui.clone(),
            generation,
        })
    });
    let reviewing = save.review_name.is_some();
    let appearance = if reviewing {
        GlassAppearance::command_palette()
    } else {
        GlassAppearance::default()
    };
    let dispatch = ui.dispatcher();
    let mut content = Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(if reviewing {
            design::SECTION_GAP
        } else {
            design::FIELD_GAP
        })
        .unwrap();
    let mut review_header_view = None;
    let mut review_footer_view = None;
    if let Some(name) = &save.review_name {
        let recipe_error = save.project.recipe().err();
        review_header_view = Some(review_header(save, cx, name, generation, &dispatch));
        content = content
            .push_child(project_review::panel(
                &save.project,
                cx,
                ui,
                generation,
                save.pending(),
                recipe_error,
            ))
            .push_child(environment_overrides_section(save, cx, ui, generation))
            .push_child(source_details_section(save, cx, ui, generation));
        if let Some(error) = &save.error {
            // Keep complete errors next to the footer, but in the scrolling body:
            // a long filesystem error must not consume the fixed controls' budget.
            content = content.push_child(review_message(error.clone(), "save-error", true));
        }
        review_footer_view = Some(review_footer(
            save,
            cx,
            ui,
            generation,
            recipe_error.is_some(),
            &dispatch,
        ));
    } else {
        content = content.push_child(naming_step(
            save,
            cx,
            ui,
            generation,
            &appearance,
            &dispatch,
        ));
    }
    let cancel = dispatch;
    let actions = ActionHandler::new(move |command| {
        cancel.dispatch(AppCommandRequest::popup(command, generation));
        ActionOutcome::Consumed
    });
    let content = if let (Some(header), Some(footer)) = (review_header_view, review_footer_view) {
        let body = ScrollView::new()
            .controller(save.review_scroll.clone())
            .shrink_wrap(true)
            .child(
                Padding::new(Insets {
                    right: 10.0,
                    ..Insets::default()
                })
                .unwrap()
                .child(content)
                .build(cx),
            )
            .keyed("review-body")
            .build(cx);
        Padding::new(Insets {
            left: design::PANEL_PADDING,
            right: design::PANEL_PADDING,
            top: design::INPUT_PADDING,
            bottom: design::INPUT_PADDING,
        })
        .unwrap()
        .child(
            Column::new()
                .shrink_wrap(true)
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(design::LABEL_GAP)
                .unwrap()
                .push_child(header)
                .push_child(harbor_widget::Flexible::new().child(body))
                .push_child(footer)
                .build(cx),
        )
        .build(cx)
    } else {
        Padding::all(design::INPUT_PADDING)
            .unwrap()
            .child(ScrollView::new().shrink_wrap(true).child(content).build(cx))
            .build(cx)
    };
    let card = appearance.panel(cx, content);
    let card = actions
        .child(
            ShortcutMap::new()
                .bind(
                    KeyChord::new(Key::Escape, Modifiers::default()),
                    AppCommand::CancelQuickSave,
                )
                .child(card),
        )
        .build(cx);
    let aligned = Align::new(Alignment2D::new(
        harbor_widget::PositionAlignment::Center,
        harbor_widget::PositionAlignment::Start,
    ))
    .insets(Insets::all(12.0))
    .unwrap()
    .child(
        ConstrainedBox::new()
            .max_width(if reviewing { 600.0 } else { 620.0 })
            .max_height(720.0)
            .child(FocusScope::new().modal(true).child(card).build(cx))
            .build(cx),
    )
    .build(cx);
    Portal::new()
        .child(aligned)
        .keyed(format!("quick-save-{generation}"))
        .build(cx)
}
