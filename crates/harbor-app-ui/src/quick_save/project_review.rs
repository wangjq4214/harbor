//! Review-only project correction presentation.

use super::{display_value, review_block, review_field, review_line, review_message};
use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, ControlRole, TextRole},
};
use harbor_app::workspace::{ProjectReview, WorkspaceUiController};
use harbor_config::{ProjectEnvironment, project::suspected_credentials};
use harbor_widget::{
    Button, Checkbox, Column, ComponentExt as _, CrossAxisAlignment, DecoratedBox, Expanded,
    Padding, Row, SegmentedControl, TextField,
    view::{BuildCx, Component, View},
};

fn correction_fields(
    project: &ProjectReview,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    pending: bool,
) -> View {
    let appearance = GlassAppearance::command_palette();
    let mut column = Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::FIELD_GAP)
        .unwrap();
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
    .style(design::control(cx, ControlRole::Selection))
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
    let environment = DecoratedBox::new(appearance.input())
        .child(Padding::all(4.0).unwrap().child(environment))
        .build(cx);
    column = column.push_child(review_field(cx, "Execution environment", environment));
    if project.kind != "pwsh" {
        let target_change = ui.clone();
        let (label, example) = if project.kind == "wsl" {
            ("WSL distribution", "e.g. Ubuntu")
        } else {
            ("SSH destination", "e.g. user@host or a config alias")
        };
        let target = View::deferred(
            TextField::new(project.target.clone())
                .decoration(appearance.input())
                .padding(design::INPUT_PADDING)
                .unwrap()
                .foreground(design::FOREGROUND)
                .unwrap()
                .disabled(pending)
                .placeholder(example)
                .on_change(move |_| target_change.update_quick_save(generation, |_| {}))
                .keyed("project-target"),
        );
        column = column.push_child(review_field(cx, label, target));
    }
    let directory_change = ui.clone();
    let directory = View::deferred(
        TextField::new(project.directory.clone())
            .decoration(appearance.input())
            .padding(design::INPUT_PADDING)
            .unwrap()
            .foreground(design::FOREGROUND)
            .unwrap()
            .disabled(pending)
            .placeholder(if project.kind == "pwsh" {
                "e.g. C:\\work\\project"
            } else {
                "e.g. /home/user/project"
            })
            .on_change(move |_| directory_change.update_quick_save(generation, |_| {}))
            .keyed("project-directory"),
    );
    let directory = Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::LABEL_GAP)
        .unwrap()
        .push_child(directory)
        .push_child(review_message(
            match project.kind.as_str() {
                "wsl" => "Absolute path inside the selected WSL distribution, not a Windows path.",
                "ssh" => "Absolute path on the SSH destination, not a local Windows path.",
                _ => "Absolute path on this computer for local PowerShell.",
            },
            "project-directory-help",
            false,
        ))
        .build(cx);
    column = column.push_child(review_field(cx, "Project directory", directory));
    let change = ui.clone();
    column = column.push_child(
        Row::new()
            .push_child(View::deferred(
                Button::text("Confirm launch location")
                    .style(design::control(cx, ControlRole::Secondary))
                    .unwrap()
                    .disabled(pending)
                    .on_click(move |_| {
                        change.update_quick_save(generation, |s| {
                            s.project.correction_error = s.project.apply().err().map(str::to_owned);
                        })
                    })
                    .keyed("project-apply"),
            ))
            .build(cx),
    );
    if let Some(error) = &project.correction_error {
        column = column.push_child(review_message(error.clone(), "context-error", true));
    }
    column.build(cx)
}

pub(super) fn panel(
    project_review: &ProjectReview,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    pending: bool,
    recipe_error: Option<&'static str>,
) -> View {
    let mut sections = Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::SECTION_GAP)
        .unwrap();
    let mut column = Column::new()
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(design::FIELD_GAP)
        .unwrap();
    let mut heading = Row::new()
        .cross_axis_alignment(CrossAxisAlignment::Center)
        .gap(design::LABEL_GAP)
        .unwrap()
        .push_child(Expanded::new().child(design::text("Launch location", TextRole::Section)));
    if !project_review.editing {
        let change = ui.clone();
        heading = heading.push_child(
            Button::text("Edit")
                .style(design::control(cx, ControlRole::Quiet))
                .unwrap()
                .disabled(pending)
                .on_click(move |_| {
                    change.update_quick_save(generation, |s| {
                        s.project.editing = true;
                    })
                })
                .keyed("project-edit"),
        );
    }
    column = column.push_child(heading.keyed("project-heading").build(cx));
    if project_review.editing {
        column = column.push_child(review_message(
            if project_review.applied.is_none() {
                "Launch location unknown. Confirm the environment and current project directory; the initial directory is not current-directory evidence."
            } else {
                "Confirm changes before saving. Changing environments clears the captured agent."
            },
            "project-status",
            project_review.applied.is_none(),
        ));
        column = column.push_child(correction_fields(
            project_review,
            cx,
            ui,
            generation,
            pending,
        ));
    } else if let Some(project) = &project_review.applied {
        let environment = match &project.environment {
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
        };
        column = column
            .push_child(review_line(environment, "project-location"))
            .push_child(review_line(
                display_value(&project.directory),
                "project-recipe",
            ));
        if project_review.changed {
            column = column.push_child(review_message(
                "Context explicitly corrected.",
                "project-status",
                false,
            ));
        }
    }
    let context_blocked = project_review.pending_correction()
        || project_review
            .applied
            .as_ref()
            .is_some_and(|project| !ProjectReview::location_valid(project))
        || project_review.target.value().composition.is_some()
        || project_review.directory.value().composition.is_some();
    if context_blocked && let Some(error) = recipe_error {
        column = column.push_child(review_message(error, "project-error", true));
    }
    sections = sections.push_child(column.build(cx));
    let Some(project) = &project_review.applied else {
        return sections.build(cx);
    };
    let mut column = review_block(cx, "Launch contents", "launch-heading");
    if let Some(agent) = &project.agent {
        let suspicious = suspected_credentials(&agent.args);
        if suspicious {
            column = column.push_child(review_message(
                "Agent arguments are hidden: suspected credentials. Omit this invocation to save; credentials cannot be persisted.",
                "agent-secret-warning",
                true,
            ));
        } else {
            let arguments = agent
                .args
                .iter()
                .map(|a| format!("{a:?}"))
                .collect::<Vec<_>>()
                .join(" ");
            column = column.push_child(review_line(
                format!("Last agent: {} {arguments}", agent.program),
                "project-agent",
            ));
        }
        let change = ui.clone();
        column = column.push_child(View::deferred(
            Checkbox::new(
                "Include last recognized agent",
                project_review.include_agent,
            )
            .style(design::control(cx, ControlRole::Checkbox))
            .unwrap()
            .disabled(pending)
            .on_change(move |checked| {
                change.update_quick_save(generation, |s| {
                    s.project.include_agent = checked;
                    s.project.checked_arguments = false;
                })
            })
            .keyed("project-agent-include"),
        ));
        column = column.push_child(review_message(
            if project_review.include_agent {
                "The displayed invocation will be included only after the required argument review. Secret detection is limited."
            } else {
                "Agent explicitly omitted — this is not an exact invocation copy. Only the project shell will open."
            },
            "agent-inclusion",
            false,
        ));
        if project_review.include_agent && !suspicious {
            let change = ui.clone();
            column = column.push_child(View::deferred(
                Checkbox::new(
                    "I checked agent arguments: no passwords/tokens",
                    project_review.checked_arguments,
                )
                .style(design::control(cx, ControlRole::Checkbox))
                .unwrap()
                .disabled(pending)
                .on_change(move |checked| {
                    change.update_quick_save(generation, |s| s.project.checked_arguments = checked)
                })
                .keyed("project-agent-ack"),
            ));
        }
    } else {
        column = column.push_child(review_message(
            "Project shell only — no recognized agent in this environment.",
            "project-no-agent",
            false,
        ));
    }
    if !context_blocked && let Some(error) = recipe_error {
        column = column.push_child(review_message(error, "project-error", true));
    }
    sections.push_child(column.build(cx)).build(cx)
}
