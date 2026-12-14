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
    let theme = design::theme(cx.theme());
    harbor_widget::view! {
        harbor_widget::ThemeProvider::new(theme).expect("valid application theme") => {
            (move |cx: &mut BuildCx| panel(&save, cx, &ui, generation))
                .keyed(format!("quick-save-owner-{generation}"));
        }
    }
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
pub(super) fn review_field(label: &str, field: impl harbor_widget::IntoChildView) -> View {
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::LABEL_GAP)
            .unwrap()
            // Conditional target fields must not retire the neighboring directory editor.
            .keyed(format!("review-field-{label}")) => {
            review_label(label);
            field;
        }
    }
}

pub(super) fn review_heading(
    title: &str,
    heading_key: &'static str,
) -> harbor_widget::Keyed<TextLabel> {
    design::text(title, TextRole::Section).keyed(heading_key)
}

fn review_header(
    save: &QuickSaveState,
    cx: &BuildCx,
    name: &str,
    generation: u64,
    dispatch: &harbor_widget::Dispatcher<AppCommandRequest>,
) -> View {
    let back = dispatch.clone();
    let quiet_style = design::control(cx, ControlRole::Quiet);
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::LABEL_GAP)
            .unwrap()
            .keyed("review-header") => {
            Focus::new().focus_handle(save.focus) => {
                design::text("Save preset", TextRole::Title);
            }
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(design::LABEL_GAP) => {
                Expanded::new() => {
                    review_line(display_value(name), "review-name");
                }
                Button::text("Edit name")
                    .style(quiet_style)
                    .unwrap()
                    .disabled(save.pending())
                    .on_click(move |_| {
                        back.dispatch(AppCommandRequest::popup(
                            AppCommand::EditQuickSave,
                            generation,
                        ))
                    })
                    .keyed("quick-save-back");
            }
        }
    }
}

fn environment_overrides_section(
    save: &QuickSaveState,
    cx: &BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
) -> View {
    // Opt-in choices and their independent acknowledgement never live in disclosure.
    let checkbox_style = design::control(cx, ControlRole::Checkbox);
    let is_empty = save.draft.launch.environment.is_empty();
    let env_count = save.draft.launch.environment.len();
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::FIELD_GAP) => {
            if !is_empty {
                review_heading("Environment variables", "overrides-heading");
            }
            review_message(
                if is_empty {
                    "No environment overrides will be saved.".into()
                } else {
                    format!(
                        "{} of {} overrides selected. Values stay hidden; unselected entries are excluded.",
                        save.selected.len(),
                        env_count
                    )
                },
                "review-overrides",
                false,
            );
            for (index, key) in save.draft.launch.environment.keys().enumerate() {
                {
                    let selected = save.selected.contains(key);
                    let key = key.clone();
                    let change = ui.clone();
                    Checkbox::new(display_value(&key), selected)
                        .style(checkbox_style.clone())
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
                        .keyed(format!("environment-{index}"))
                };
            }
            if !save.selected.is_empty() {
                {
                    let change = ui.clone();
                    Checkbox::new(
                        "Selected variables contain no passwords or tokens",
                        save.acknowledged,
                    )
                    .style(checkbox_style)
                    .unwrap()
                    .disabled(save.pending())
                    .on_change(move |checked| {
                        change.update_quick_save(generation, |save| save.acknowledged = checked)
                    })
                    .keyed("quick-save-ack")
                };
                if !save.acknowledged {
                    review_message(
                        "Check the selected variables and confirm above before saving.",
                        "override-error",
                        true,
                    );
                }
            }
        }
    }
}

fn source_details_section(
    save: &QuickSaveState,
    cx: &BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
) -> View {
    let suspicious_source = harbor_config::project::suspected_credentials(&save.draft.launch.args);
    let change = ui.clone();
    let quiet_style = design::control(cx, ControlRole::Quiet);
    let details_icon = if save.details_open {
        LucideIcon::ChevronUp
    } else {
        LucideIcon::ChevronDown
    };
    let details = save.details_open.then(|| {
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
        (arguments, directory)
    });
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::FIELD_GAP) => {
            if suspicious_source {
                review_message(
                    "Source startup arguments are hidden because they may contain credentials. They are not saved or replayed.",
                    "source-secret-warning",
                    true,
                );
            }
            Row::new() => {
                Button::icon(details_icon, "Source details")
                    .style(quiet_style)
                    .unwrap()
                    .disabled(save.pending())
                    .on_click(move |_| {
                        change.update_quick_save(generation, |save| {
                            save.details_open = !save.details_open
                        })
                    })
                    .keyed("quick-save-details");
            }
            if let Some((arguments, directory)) = details {
                review_line(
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
                );
                review_line(
                    format!("Source arguments (not replayed): {arguments}"),
                    "review-args",
                );
                review_line(
                    format!("Initial directory (not current-directory evidence): {directory}"),
                    "review-directory",
                );
                review_message(
                    "The preset uses its selected environment, project directory and included agent, not the source shell's startup arguments. History, nested environments and virtual-environment activation are not restored.",
                    "project-limitations",
                    false,
                );
            }
        }
    }
}

fn review_footer(
    save: &QuickSaveState,
    cx: &BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    recipe_blocked: bool,
    dispatch: &harbor_widget::Dispatcher<AppCommandRequest>,
) -> View {
    let cancel = dispatch.clone();
    let commit = ui.clone();
    let quiet_style = design::control(cx, ControlRole::Quiet);
    let primary_style = design::control(cx, ControlRole::Primary);
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(8.0)
            .unwrap()
            .keyed("review-footer") => {
            review_divider("actions-divider");
            Row::new()
                .wrap(true)
                .main_axis_alignment(harbor_widget::MainAxisAlignment::End)
                .gap(8.0) => {
                Button::text("Cancel")
                    .style(quiet_style)
                    .unwrap()
                    .disabled(save.pending())
                    .on_click(move |_| {
                        cancel.dispatch(AppCommandRequest::popup(
                            AppCommand::CancelQuickSave,
                            generation,
                        ))
                    })
                    .keyed("quick-save-cancel");
                Button::text(if save.pending() { "Saving…" } else { "Save" })
                    .style(primary_style)
                    .unwrap()
                    .disabled(save.pending() || recipe_blocked || !save.overrides_approved())
                    .on_click(move |_| commit.queue_quick_save(generation))
                    .keyed("quick-save-final");
            }
        }
    }
}

fn naming_step(
    save: &QuickSaveState,
    cx: &BuildCx,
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
    harbor_widget::view! {
        ConstrainedBox::new().max_height_with(|metrics| metrics.line_height + 12.0) => {
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(4.0) => {
                Expanded::new() => {
                    input.keyed(format!("save-editor-{generation}"));
                }
                button.keyed("save-advance");
            }
        }
    }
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
    let cancel = dispatch.clone();
    let actions = ActionHandler::new(move |command| {
        cancel.dispatch(AppCommandRequest::popup(command, generation));
        ActionOutcome::Consumed
    });
    let shortcuts = ShortcutMap::new().bind(
        KeyChord::new(Key::Escape, Modifiers::default()),
        AppCommand::CancelQuickSave,
    );
    let review_sections = save.review_name.as_ref().map(|name| {
        let recipe_error = save.project.recipe().err();
        let header = review_header(save, cx, name, generation, &dispatch);
        let body = harbor_widget::view! {
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(design::SECTION_GAP) => {
                project_review::panel(
                    &save.project,
                    cx,
                    ui,
                    generation,
                    save.pending(),
                    recipe_error,
                );
                environment_overrides_section(save, cx, ui, generation);
                source_details_section(save, cx, ui, generation);
                if let Some(error) = &save.error {
                    // Keep complete errors next to the footer, but in the scrolling body:
                    // a long filesystem error must not consume the fixed controls' budget.
                    review_message(error.clone(), "save-error", true);
                }
            }
        };
        let footer = review_footer(save, cx, ui, generation, recipe_error.is_some(), &dispatch);
        (header, body, footer)
    });
    harbor_widget::view! {
        Portal::new().keyed(format!("quick-save-{generation}")) => {
            Align::new(Alignment2D::new(
                harbor_widget::PositionAlignment::Center,
                harbor_widget::PositionAlignment::Start,
            ))
            .insets(Insets::all(12.0)) => {
                ConstrainedBox::new()
                    .max_width(if reviewing { 600.0 } else { 620.0 })
                    .max_height(720.0) => {
                    FocusScope::new().modal(true) => {
                        actions => {
                            shortcuts => {
                                appearance.glass_panel() => {
                                    if let Some((header, body, footer)) = review_sections {
                                        Padding::new(Insets {
                                            left: design::PANEL_PADDING,
                                            right: design::PANEL_PADDING,
                                            top: design::INPUT_PADDING,
                                            bottom: design::INPUT_PADDING,
                                        }) => {
                                            Column::new()
                                                .shrink_wrap(true)
                                                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                                .gap(design::LABEL_GAP) => {
                                                header;
                                                harbor_widget::Flexible::new() => {
                                                    ScrollView::new()
                                                        .controller(save.review_scroll.clone())
                                                        .shrink_wrap(true)
                                                        .keyed("review-body") => {
                                                        Padding::new(Insets {
                                                            right: 10.0,
                                                            ..Insets::default()
                                                        }) => {
                                                            body;
                                                        }
                                                    }
                                                }
                                                footer;
                                            }
                                        }
                                    } else {
                                        Padding::all(design::INPUT_PADDING) => {
                                            ScrollView::new().shrink_wrap(true) => {
                                                Column::new()
                                                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                                    .gap(design::FIELD_GAP) => {
                                                    naming_step(
                                                        save,
                                                        cx,
                                                        ui,
                                                        generation,
                                                        &appearance,
                                                        &dispatch,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
