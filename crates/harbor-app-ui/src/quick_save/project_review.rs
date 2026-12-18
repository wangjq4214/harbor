//! Review-only project correction presentation.

use super::{display_value, review_field, review_heading, review_line, review_message};
use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, ControlRole, ProductTokens, TextRole},
};
use harbor_app::workspace::{ProjectReview, WorkspaceUiController};
use harbor_config::{ProjectEnvironment, project::suspected_credentials};
use harbor_widget::{
    Button, Checkbox, Column, ComponentExt as _, CrossAxisAlignment, DecoratedBox, Expanded,
    Padding, Row, SegmentedControl, TextField,
    view::{BuildCx, View},
};

fn correction_fields(
    project: &ProjectReview,
    cx: &BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    pending: bool,
    tokens: &ProductTokens,
) -> View {
    let appearance = GlassAppearance::for_appearance(tokens.appearance, true);
    let change = ui.clone();
    let environment = SegmentedControl::new(
        [
            ("pwsh".into(), "Local pwsh".into()),
            ("wsl".into(), "WSL bash".into()),
            ("ssh".into(), "Direct SSH bash".into()),
        ],
        project.kind.clone(),
    )
    .gap(design::LABEL_GAP)
    .unwrap()
    .style(design::control_with_tokens(
        cx,
        ControlRole::Selection,
        tokens,
    ))
    .unwrap()
    .disabled(pending)
    .on_change(move |kind| {
        change.update_quick_save(generation, |s| {
            if s.project.kind != kind {
                s.project.kind = kind;
                s.project.target.set_text("");
                s.project.correction_error = None;
            }
        })
    })
    .keyed("project-environment");
    let environment = harbor_widget::view! {
        DecoratedBox::new(appearance.input()) => {
            Padding::all(4.0) => {
                environment;
            }
        }
    };
    let target_field = (project.kind != "pwsh").then(|| {
        let target_change = ui.clone();
        let (label, example) = if project.kind == "wsl" {
            ("WSL distribution", "e.g. Ubuntu")
        } else {
            ("SSH destination", "e.g. user@host or a config alias")
        };
        let target = TextField::new(project.target.clone())
            .decoration(appearance.input())
            .padding(design::INPUT_PADDING)
            .unwrap()
            .foreground(tokens.foreground)
            .unwrap()
            .disabled(pending)
            .placeholder(example)
            .on_change(move |_| target_change.update_quick_save(generation, |_| {}))
            .keyed("project-target");
        review_field(label, target, tokens)
    });
    let directory_change = ui.clone();
    let directory = harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::LABEL_GAP) => {
            TextField::new(project.directory.clone())
                .decoration(appearance.input())
                .padding(design::INPUT_PADDING)
                .unwrap()
                .foreground(tokens.foreground)
                .unwrap()
                .disabled(pending)
                .placeholder(if project.kind == "pwsh" {
                    "e.g. C:\\work\\project"
                } else {
                    "e.g. /home/user/project"
                })
                .on_change(move |_| directory_change.update_quick_save(generation, |_| {}))
                .keyed("project-directory");
            review_message(
                match project.kind.as_str() {
                    "wsl" => "Absolute path inside the selected WSL distribution, not a Windows path.",
                    "ssh" => "Absolute path on the SSH destination, not a local Windows path.",
                    _ => "Absolute path on this computer for local PowerShell.",
                },
                "project-directory-help",
                false,
                tokens,
            );
        }
    };
    let change = ui.clone();
    let secondary_style = design::control_with_tokens(cx, ControlRole::Secondary, tokens);
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::FIELD_GAP) => {
            review_field("Execution environment", environment, tokens);
            if let Some(target_field) = target_field {
                target_field;
            }
            review_field("Project directory", directory, tokens);
            Row::new() => {
                Button::text("Confirm launch location")
                    .style(secondary_style)
                    .unwrap()
                    .disabled(pending)
                    .on_click(move |_| {
                        change.update_quick_save(generation, |s| {
                            s.project.correction_error = s.project.apply().err().map(str::to_owned);
                        })
                    })
                    .keyed("project-apply");
            }
            if let Some(error) = &project.correction_error {
                review_message(error.clone(), "context-error", true, tokens);
            }
        }
    }
}

pub(super) fn panel(
    project_review: &ProjectReview,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    pending: bool,
    recipe_error: Option<&'static str>,
    tokens: &ProductTokens,
) -> View {
    let context_blocked = project_review.pending_correction()
        || project_review
            .applied
            .as_ref()
            .is_some_and(|project| !ProjectReview::location_valid(project))
        || project_review.target.value().composition.is_some()
        || project_review.directory.value().composition.is_some();
    let quiet_style = design::control_with_tokens(cx, ControlRole::Quiet, tokens);
    let checkbox_style = design::control_with_tokens(cx, ControlRole::Checkbox, tokens);
    let edit_ui = ui.clone();
    let applied_environment =
        project_review
            .applied
            .as_ref()
            .map(|project| match &project.environment {
                ProjectEnvironment::LocalPwsh => "Local · PowerShell".to_owned(),
                _ => format!(
                    "{} · bash · {}",
                    if project.environment.kind() == "wsl" {
                        "WSL"
                    } else {
                        "SSH"
                    },
                    display_value(project.environment.target())
                ),
            });
    let correction_view = project_review
        .editing
        .then(|| correction_fields(project_review, cx, ui, generation, pending, tokens));
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::SECTION_GAP) => {
            Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(design::FIELD_GAP) => {
                Row::new()
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .gap(design::LABEL_GAP)
                    .unwrap()
                    .keyed("project-heading") => {
                    Expanded::new() => {
                        design::text_with_tokens("Launch location", TextRole::Section, tokens);
                    }
                    if !project_review.editing {
                        Button::text("Edit")
                            .style(quiet_style)
                            .unwrap()
                            .disabled(pending)
                            .on_click(move |_| {
                                edit_ui.update_quick_save(generation, |s| {
                                    s.project.editing = true;
                                })
                            })
                            .keyed("project-edit");
                    }
                }
                if let Some(correction_view) = correction_view {
                    review_message(
                        if project_review.applied.is_none() {
                            "Launch location unknown. Confirm the environment and current project directory; the initial directory is not current-directory evidence."
                        } else {
                            "Confirm changes before saving. Changing environments clears the captured agent."
                        },
                        "project-status",
                        project_review.applied.is_none(),
                        tokens,
                    );
                    correction_view;
                } else if let Some(project) = &project_review.applied {
                    review_line(
                        applied_environment.unwrap_or_default(),
                        "project-location",
                        tokens,
                    );
                    review_line(display_value(&project.directory), "project-recipe", tokens);
                    if project_review.changed {
                        review_message("Context explicitly corrected.", "project-status", false, tokens);
                    }
                }
                if context_blocked {
                    if let Some(error) = recipe_error {
                        review_message(error, "project-error", true, tokens);
                    }
                }
            }
            if let Some(project) = &project_review.applied {
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .gap(design::FIELD_GAP) => {
                    review_heading("Launch contents", "launch-heading", tokens);
                    if let Some(agent) = &project.agent {
                        if suspected_credentials(&agent.args) {
                            review_message(
                                "Agent arguments are hidden: suspected credentials. Omit this invocation to save; credentials cannot be persisted.",
                                "agent-secret-warning",
                                true,
                                tokens,
                            );
                        } else {
                            review_line(
                                format!(
                                    "Last agent: {} {}",
                                    agent.program,
                                    agent
                                        .args
                                        .iter()
                                        .map(|a| format!("{a:?}"))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                ),
                                "project-agent",
                                tokens,
                            );
                        }
                        {
                            let change = ui.clone();
                            Checkbox::new(
                                "Include last recognized agent",
                                project_review.include_agent,
                            )
                            .style(checkbox_style.clone())
                            .unwrap()
                            .disabled(pending)
                            .on_change(move |checked| {
                                change.update_quick_save(generation, |s| {
                                    s.project.include_agent = checked;
                                    s.project.checked_arguments = false;
                                })
                            })
                            .keyed("project-agent-include")
                        };
                        review_message(
                            if project_review.include_agent {
                                "The displayed invocation will be included only after the required argument review. Secret detection is limited."
                            } else {
                                "Agent explicitly omitted — this is not an exact invocation copy. Only the project shell will open."
                            },
                            "agent-inclusion",
                            false,
                            tokens,
                        );
                        if project_review.include_agent && !suspected_credentials(&agent.args) {
                            {
                                let change = ui.clone();
                                Checkbox::new(
                                    "I checked agent arguments: no passwords/tokens",
                                    project_review.checked_arguments,
                                )
                                .style(checkbox_style)
                                .unwrap()
                                .disabled(pending)
                                .on_change(move |checked| {
                                    change.update_quick_save(generation, |s| {
                                        s.project.checked_arguments = checked
                                    })
                                })
                                .keyed("project-agent-ack")
                            };
                        }
                    } else {
                        review_message(
                            "Project shell only — no recognized agent in this environment.",
                            "project-no-agent",
                            false,
                            tokens,
                        );
                    }
                    if !context_blocked {
                        if let Some(error) = recipe_error {
                            review_message(error, "project-error", true, tokens);
                        }
                    }
                }
            }
        }
    }
}
