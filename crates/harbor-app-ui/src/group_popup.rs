//! In-window vertical tab group context menu and create/edit modal overlay.

use std::rc::Rc;

use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, ControlRole, ProductTokens, TextRole},
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, TabGroupCommand},
    tab_view::TabCommand,
    workspace::{
        GroupContextMenuState, GroupEditorMode, GroupEditorState, ResolvedAppearance,
        ResolvedAppearancePreset, WorkspaceUiController,
    },
};
use harbor_widget::{
    ActionHandler, ActionOutcome, Align, Alignment2D, Button, Checkbox, Column, ComponentExt as _,
    ConstrainedBox, ControlColors, ControlStyle, CrossAxisAlignment, Expanded, FocusScope, Icon,
    Insets, KeyChord, LucideIcon, MainAxisAlignment, Padding, Portal, PositionAlignment, Row,
    Separator, ShortcutMap, SizedBox, Stack, TextField,
    input::{
        event::{Key, Modifiers, PointerPhase, UiEvent},
        event_ctx::{EventCtx, EventHandled},
    },
    layout::{BoxConstraints, Size},
    scene::primitive::{Color, Primitive},
    text::TextMetrics,
    view::{BuildCx, Component as _, PrimitiveLeaf, View},
    widgets::text_label::TextLabel,
};

struct DismissiblePointerBarrier {
    on_dismiss: Rc<dyn Fn()>,
}

impl PrimitiveLeaf for DismissiblePointerBarrier {
    fn intrinsic_size(&self, constraints: BoxConstraints, _metrics: &TextMetrics) -> Size {
        let width = if constraints.max.width.is_finite() {
            constraints.max.width
        } else {
            0.0
        };
        let height = if constraints.max.height.is_finite() {
            constraints.max.height
        } else {
            0.0
        };
        constraints.constrain(Size::new(width, height))
    }

    fn paint_primitives(
        &self,
        _rect: harbor_widget::layout::Rect,
        _metrics: &TextMetrics,
    ) -> Vec<Primitive> {
        Vec::new()
    }

    fn handle_event(
        &self,
        event: &UiEvent,
        _ctx: &mut EventCtx,
        _rect: harbor_widget::layout::Rect,
    ) -> EventHandled {
        match event {
            UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Down => {
                (self.on_dismiss)();
                EventHandled::Handled
            }
            UiEvent::Pointer(_) | UiEvent::PointerBoundary(_) => EventHandled::Handled,
            _ => EventHandled::Ignored,
        }
    }
}

pub(crate) fn render_context_menu(
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    menu: &GroupContextMenuState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let Some(group) = ui.group_snapshot(menu.group_id) else {
        return SizedBox::new(Size::ZERO).expect("zero size").build(cx);
    };
    let tokens = ProductTokens::resolve(appearance);
    let glass = GlassAppearance::for_appearance(appearance, true);
    let dispatcher = ui.dispatcher();
    let dismiss_dispatch = dispatcher.clone();
    let shortcut_dispatch = dispatcher.clone();
    let gid = group.id;

    let shortcuts = ShortcutMap::new().bind(
        KeyChord::new(Key::Escape, Modifiers::default()),
        AppCommand::Group(TabGroupCommand::ClosePopup),
    );
    let actions = ActionHandler::new(move |command| {
        shortcut_dispatch.dispatch(AppCommandRequest::popup(command, generation));
        ActionOutcome::Consumed
    });

    let item_style = menu_item_style(cx, &tokens);
    let danger_style = menu_danger_style(cx, &tokens);
    let collapse_label = if group.collapsed {
        "Expand group"
    } else {
        "Collapse group"
    };
    let left_inset = menu.anchor.0.max(8.0);
    let top_inset = menu.anchor.1.max(8.0);

    let d_new = dispatcher.clone();
    let d_edit = dispatcher.clone();
    let d_persist = dispatcher.clone();
    let d_collapse = dispatcher.clone();
    let d_delete = dispatcher;

    harbor_widget::view! {
        Portal::new().keyed(format!("group-context-menu-{generation}")) => {
            Stack::new() => {
                View::leaf(DismissiblePointerBarrier {
                    on_dismiss: Rc::new(move || {
                        dismiss_dispatch.dispatch(AppCommandRequest::popup(
                            AppCommand::Group(TabGroupCommand::ClosePopup),
                            generation,
                        ));
                    }),
                });
                Align::new(Alignment2D::new(
                    PositionAlignment::Start,
                    PositionAlignment::Start,
                ))
                .insets(Insets {
                    top: top_inset,
                    right: 8.0,
                    bottom: 8.0,
                    left: left_inset,
                }) => {
                    SizedBox::width(236.0) => {
                        FocusScope::new().modal(true) => {
                            actions => {
                                shortcuts => {
                                    glass.glass_panel() => {
                                        Padding::all(6.0) => {
                                            Column::new()
                                                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                                .gap(2.0) => {
                                                menu_item_button(
                                                    "New tab in group",
                                                    Some(LucideIcon::Plus),
                                                    item_style.clone(),
                                                    tokens.foreground,
                                                    move || {
                                                        d_new.dispatch(AppCommandRequest::popup(
                                                            AppCommand::Tab(TabCommand::NewInGroup(gid)),
                                                            generation,
                                                        ));
                                                    },
                                                )
                                                .focus_handle(menu.focus)
                                                .keyed("group-menu-new-tab");
                                                menu_item_button(
                                                    "Rename / Edit directory",
                                                    None,
                                                    item_style.clone(),
                                                    tokens.foreground,
                                                    move || {
                                                        d_edit.dispatch(AppCommandRequest::popup(
                                                            AppCommand::Group(TabGroupCommand::OpenEditEditor(Some(gid))),
                                                            generation,
                                                        ));
                                                    },
                                                ).keyed("group-menu-edit");
                                                menu_item_button(
                                                    "Persist across restarts",
                                                    group.persistent.then_some(LucideIcon::Check),
                                                    item_style.clone(),
                                                    tokens.foreground,
                                                    move || {
                                                        d_persist.dispatch(AppCommandRequest::popup(
                                                            AppCommand::Group(TabGroupCommand::TogglePersistent(Some(gid))),
                                                            generation,
                                                        ));
                                                    },
                                                ).keyed("group-menu-persist");
                                                menu_item_button(
                                                    collapse_label,
                                                    Some(if group.collapsed {
                                                        LucideIcon::ChevronDown
                                                    } else {
                                                        LucideIcon::ChevronUp
                                                    }),
                                                    item_style,
                                                    tokens.foreground,
                                                    move || {
                                                        d_collapse.dispatch(AppCommandRequest::popup(
                                                            AppCommand::Group(TabGroupCommand::ToggleCollapse(Some(gid))),
                                                            generation,
                                                        ));
                                                    },
                                                ).keyed("group-menu-collapse");
                                                Separator::horizontal().color(tokens.divider).expect("valid divider");
                                                menu_item_button(
                                                    "Delete group (ungroup tabs)",
                                                    Some(LucideIcon::X),
                                                    danger_style,
                                                    tokens.status_error,
                                                    move || {
                                                        d_delete.dispatch(AppCommandRequest::popup(
                                                            AppCommand::Group(TabGroupCommand::Delete(Some(gid))),
                                                            generation,
                                                        ));
                                                    },
                                                ).keyed("group-menu-delete");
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

pub(crate) fn render_group_editor(
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    editor: &GroupEditorState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let glass = GlassAppearance::for_appearance(appearance, true);
    let dispatcher = ui.dispatcher();
    let dismiss_dispatch = dispatcher.clone();
    let shortcut_dispatch = dispatcher.clone();
    let shortcuts = ShortcutMap::new()
        .bind(
            KeyChord::new(Key::Escape, Modifiers::default()),
            AppCommand::Group(TabGroupCommand::ClosePopup),
        )
        .bind(
            KeyChord::new(Key::Enter, Modifiers::default()),
            AppCommand::Group(TabGroupCommand::CommitEditor),
        );
    let actions = ActionHandler::new(move |command| {
        shortcut_dispatch.dispatch(AppCommandRequest::popup(command, generation));
        ActionOutcome::Consumed
    });

    let is_create = matches!(editor.mode, GroupEditorMode::Create);
    let title = if is_create {
        "New Tab Group"
    } else {
        "Edit Tab Group"
    };
    let confirm_label = if is_create { "Create" } else { "Save" };

    let name_submit = dispatcher.clone();
    let name_escape = dispatcher.clone();
    let name_field = TextField::new(editor.name_input.clone())
        .decoration(glass.input())
        .foreground(tokens.foreground)
        .expect("valid text field color")
        .padding(6.0)
        .expect("valid padding")
        .placeholder("Group name")
        .focus_handle(editor.name_focus)
        .on_submit(move |_| {
            name_submit.dispatch(AppCommandRequest::popup(
                AppCommand::Group(TabGroupCommand::CommitEditor),
                generation,
            ));
        })
        .on_escape(move || {
            name_escape.dispatch(AppCommandRequest::popup(
                AppCommand::Group(TabGroupCommand::ClosePopup),
                generation,
            ));
        });

    let dir_submit = dispatcher.clone();
    let dir_escape = dispatcher.clone();
    let dir_field = TextField::new(editor.directory_input.clone())
        .decoration(glass.input())
        .foreground(tokens.foreground)
        .expect("valid text field color")
        .padding(6.0)
        .expect("valid padding")
        .placeholder("Optional (e.g. ~/projects/repo)")
        .focus_handle(editor.directory_focus)
        .on_submit(move |_| {
            dir_submit.dispatch(AppCommandRequest::popup(
                AppCommand::Group(TabGroupCommand::CommitEditor),
                generation,
            ));
        })
        .on_escape(move || {
            dir_escape.dispatch(AppCommandRequest::popup(
                AppCommand::Group(TabGroupCommand::ClosePopup),
                generation,
            ));
        });

    let cancel_style = design::control_with_tokens(cx, ControlRole::Secondary, &tokens);
    let confirm_style = design::control_with_tokens(cx, ControlRole::Primary, &tokens);
    let checkbox_style = design::control_with_tokens(cx, ControlRole::Checkbox, &tokens);
    let ui_persist = ui.clone();
    let persistent = editor.persistent;
    let cancel_dispatch = dispatcher.clone();
    let save_dispatch = dispatcher;

    harbor_widget::view! {
        Portal::new().keyed(format!("group-editor-{generation}")) => {
            Stack::new() => {
                View::leaf(DismissiblePointerBarrier {
                    on_dismiss: Rc::new(move || {
                        dismiss_dispatch.dispatch(AppCommandRequest::popup(
                            AppCommand::Group(TabGroupCommand::ClosePopup),
                            generation,
                        ));
                    }),
                });
                Align::new(Alignment2D::CENTER).insets(Insets::all(12.0)) => {
                    ConstrainedBox::new().max_width(440.0) => {
                        FocusScope::new().modal(true) => {
                            actions => {
                                shortcuts => {
                                    glass.glass_panel() => {
                                        Padding::all(design::PANEL_PADDING) => {
                                            Column::new()
                                                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                                .gap(design::FIELD_GAP) => {
                                                design::text_with_tokens(title, TextRole::Title, &tokens);
                                                Column::new()
                                                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                                    .gap(design::LABEL_GAP) => {
                                                    design::text_with_tokens("Group name", TextRole::Label, &tokens);
                                                    ConstrainedBox::new().max_height_with(|metrics| metrics.line_height + 12.0) => {
                                                        name_field.keyed(format!("group-editor-name-{generation}"));
                                                    }
                                                }
                                                Column::new()
                                                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                                    .gap(design::LABEL_GAP) => {
                                                    design::text_with_tokens("Default directory", TextRole::Label, &tokens);
                                                    ConstrainedBox::new().max_height_with(|metrics| metrics.line_height + 12.0) => {
                                                        dir_field.keyed(format!("group-editor-directory-{generation}"));
                                                    }
                                                    design::text_with_tokens(
                                                        "Overrides [shell].directory for tabs opened in this group. Supports ~ expansion.",
                                                        TextRole::Supporting,
                                                        &tokens,
                                                    );
                                                }
                                                if is_create {
                                                    Checkbox::new("Persist group across restarts", persistent)
                                                        .style(checkbox_style)
                                                        .expect("valid checkbox style")
                                                        .on_change(move |checked| {
                                                            ui_persist.set_group_editor_persistent(generation, checked);
                                                        })
                                                        .keyed("group-editor-persistent");
                                                }
                                                Separator::horizontal().color(tokens.divider).expect("valid divider");
                                                Row::new()
                                                    .main_axis_alignment(MainAxisAlignment::End)
                                                    .gap(10.0) => {
                                                    Button::text("Cancel")
                                                        .style(cancel_style)
                                                        .expect("valid cancel style")
                                                        .on_click(move |_| {
                                                            cancel_dispatch.dispatch(AppCommandRequest::popup(
                                                                AppCommand::Group(TabGroupCommand::ClosePopup),
                                                                generation,
                                                            ));
                                                        })
                                                        .keyed("group-editor-cancel");
                                                    Button::text(confirm_label)
                                                        .style(confirm_style)
                                                        .expect("valid confirm style")
                                                        .on_click(move |_| {
                                                            save_dispatch.dispatch(AppCommandRequest::popup(
                                                                AppCommand::Group(TabGroupCommand::CommitEditor),
                                                                generation,
                                                            ));
                                                        })
                                                        .keyed("group-editor-save");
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

fn menu_item_button(
    label: &str,
    icon: Option<LucideIcon>,
    style: ControlStyle,
    icon_color: Color,
    on_click: impl Fn() + 'static,
) -> harbor_widget::InteractiveRegion {
    let label_owned = label.to_owned();
    let style_for_child = style.clone();
    harbor_widget::InteractiveRegion::new()
        .style(style)
        .expect("valid menu style")
        .on_activate(move |_| on_click())
        .child_with(move |_cx, interaction| {
            let fg = style_for_child.resolve_state(&interaction).foreground;
            let row_icon_color = if icon_color == Color::TRANSPARENT {
                fg
            } else {
                icon_color
            };
            harbor_widget::view! {
                Row::with_options(harbor_widget::FlexOptions {
                    gap: 8.0,
                    cross_axis_alignment: CrossAxisAlignment::Center,
                    ..Default::default()
                }) => {
                    SizedBox::width(16.0) => {
                        if let Some(icon) = icon {
                            Icon::new(icon).size(14.0).expect("valid icon size").foreground(row_icon_color).expect("valid icon color");
                        }
                    }
                    Expanded::new() => {
                        TextLabel::new(label_owned.clone()).foreground(fg).expect("valid label color").ellipsis();
                    }
                }
            }
        })
}

fn menu_item_style(cx: &BuildCx, tokens: &ProductTokens) -> ControlStyle {
    menu_row_style(cx, tokens.foreground, tokens)
}

fn menu_danger_style(cx: &BuildCx, tokens: &ProductTokens) -> ControlStyle {
    menu_row_style(cx, tokens.status_error, tokens)
}

fn menu_row_style(cx: &BuildCx, foreground: Color, tokens: &ProductTokens) -> ControlStyle {
    let mut style = cx.theme().button.clone();
    let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
    let tint = |alpha: f32| Color {
        a: alpha,
        ..foreground
    };
    let colors = |alpha: f32, border: Color| ControlColors {
        background: if is_hc && alpha > 0.0 {
            Color {
                a: alpha,
                ..tokens.accent
            }
        } else {
            tint(alpha)
        },
        border,
        foreground,
    };
    style.min_height = 30.0;
    style.horizontal_padding = 8.0;
    style.border_width = if is_hc { 1.0 } else { 0.0 };
    style.radius = design::RAIL_ROW_RADIUS;
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style.normal = colors(0.0, Color::TRANSPARENT);
    style.hovered = colors(
        tokens.rail_hover_alpha,
        if is_hc {
            tokens.border_subtle
        } else {
            Color::TRANSPARENT
        },
    );
    style.pressed = colors(
        tokens.rail_pressed_alpha,
        if is_hc {
            tokens.border_strong
        } else {
            Color::TRANSPARENT
        },
    );
    style.selected = colors(tokens.rail_selected_alpha, Color::TRANSPARENT);
    style.focus_ring = tokens.focus_ring;
    style.pressed_feedback = !tokens.appearance.reduced_motion;
    style
}
