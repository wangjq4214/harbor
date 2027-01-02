//! In-window tab context menu (rename, color tags, pin, close) and manual rename overlay.

use crate::appearance::{
    GlassAppearance, SurfaceTier,
    design_system::{
        self as design, ControlRole, InteractiveRowStyleSpec, ProductTokens, TextRole,
    },
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    tab_model::TabColorTag,
    tab_rail::view::TabCommand,
    workspace::{ResolvedAppearance, TabContextMenuState, TabRenameState, WorkspaceUiController},
};
use harbor_widget::ext::Key;
use harbor_widget::prelude::*;

pub(crate) fn render_context_menu(
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    menu: &TabContextMenuState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let Some(tab) = ui.tab_snapshot(menu.tab_id) else {
        return SizedBox::new(Size::ZERO).expect("zero size").build(cx);
    };
    let tokens = ProductTokens::resolve(appearance);
    let glass = GlassAppearance::for_tier(SurfaceTier::ModalDialog, appearance);
    let dispatcher = ui.dispatcher();
    let dismiss_dispatch = dispatcher.clone();
    let menu_dismiss = dispatcher.clone();
    let tid = tab.id;
    let is_ungrouped = tab.group_id.is_none();
    let has_custom_title = tab.custom_title.is_some();
    let current_color = tab.color_tag;
    let pinned = tab.pinned;

    let item_style = menu_item_style(cx, &tokens);
    let danger_style = menu_danger_style(cx, &tokens);
    let anchor = Point::new(menu.anchor.0.max(8.0), menu.anchor.1.max(8.0));

    let d_rename = dispatcher.clone();
    let d_clear_name = dispatcher.clone();
    let d_pin = dispatcher.clone();
    let d_close = dispatcher.clone();

    let mut menu_widget = Menu::new().focus_handle(menu.focus).on_dismiss(move || {
        menu_dismiss.dispatch(AppCommandRequest::popup(
            AppCommand::Tab(TabCommand::ClosePopup),
            generation,
        ));
    });
    menu_widget = menu_widget.item(
        MenuItem::new("Rename tab…")
            .style(item_style.clone())
            .expect("valid menu style")
            .icon_color(tokens.foreground)
            .expect("valid icon color")
            .keyed("tab-menu-rename")
            .on_select(move || {
                d_rename.dispatch(AppCommandRequest::popup(
                    AppCommand::Tab(TabCommand::OpenRename(Some(tid))),
                    generation,
                ));
            }),
    );
    if has_custom_title {
        menu_widget = menu_widget.item(
            MenuItem::new("Clear custom name")
                .style(item_style.clone())
                .expect("valid menu style")
                .icon_color(tokens.foreground)
                .expect("valid icon color")
                .keyed("tab-menu-clear-name")
                .on_select(move || {
                    d_clear_name.dispatch(AppCommandRequest::popup(
                        AppCommand::Tab(TabCommand::ClearName(Some(tid))),
                        generation,
                    ));
                }),
        );
    }

    let pin_label = if pinned { "Unpin tab" } else { "Pin tab" };
    menu_widget = menu_widget
        .item(
            MenuItem::new(pin_label)
                .icon(Some(LucideIcon::Pin))
                .style(item_style)
                .expect("valid menu style")
                .icon_color(tokens.foreground)
                .expect("valid icon color")
                .keyed("tab-menu-toggle-pin")
                .on_select(move || {
                    d_pin.dispatch(AppCommandRequest::popup(
                        AppCommand::Tab(TabCommand::TogglePin(Some(tid))),
                        generation,
                    ));
                }),
        )
        .separator(
            Separator::horizontal()
                .color(tokens.divider)
                .expect("valid divider"),
        )
        .item(
            MenuItem::new("Close tab")
                .icon(Some(LucideIcon::X))
                .style(danger_style)
                .expect("valid menu style")
                .icon_color(tokens.status_error)
                .expect("valid icon color")
                .keyed("tab-menu-close")
                .on_select(move || {
                    d_close.dispatch(AppCommandRequest::popup(
                        AppCommand::Tab(TabCommand::Close(tid)),
                        generation,
                    ));
                }),
        );

    let tooltip_appearance = crate::appearance::terminal_overlay_appearance(
        appearance,
        ui.terminal_palette().background,
    );
    let swatch_row = is_ungrouped.then(|| {
        let color_dispatcher = dispatcher.clone();
        render_color_swatch_row(
            cx,
            current_color,
            move |color_tag| {
                color_dispatcher.dispatch(AppCommandRequest::popup(
                    AppCommand::Tab(TabCommand::SetColorTag {
                        tab_id: Some(tid),
                        color_tag,
                    }),
                    generation,
                ));
            },
            "tab-menu-color",
            &tokens,
            tooltip_appearance,
        )
    });

    harbor_widget::view! {
        AnchoredOverlay::point(anchor)
            .modal(true)
            .margin(8.0)
            .expect("valid menu margin")
            .dismiss_on_escape(false)
            .on_dismiss(move || {
                dismiss_dispatch.dispatch(AppCommandRequest::popup(
                    AppCommand::Tab(TabCommand::ClosePopup),
                    generation,
                ));
            })
            .keyed(format!("tab-context-menu-{generation}"))
            => SizedBox::width(248.0)
            => glass.glass_panel().padding_all(6.0)
            => Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(design::SPACE_1) => {
                menu_widget;
                if let Some(swatch_row) = swatch_row {
                    Separator::horizontal().color(tokens.divider).expect("valid divider");
                    Padding::trbl(2.0, 6.0, design::SPACE_1, 6.0).expect("valid swatch padding") => swatch_row;
                }
            }
    }
}

pub(crate) fn render_color_swatch_row(
    cx: &BuildCx,
    current: Option<TabColorTag>,
    on_select: impl Fn(Option<TabColorTag>) + Clone + 'static,
    key_prefix: &str,
    tokens: &ProductTokens,
    tooltip_appearance: ResolvedAppearance,
) -> View {
    let tooltip_style = GlassAppearance::tooltip_for(tooltip_appearance);
    let clear_selected = current.is_none();
    let clear_border = if clear_selected {
        Border::all(Color::WHITE, design::BORDER_HIGH_CONTRAST).expect("valid border")
    } else {
        Border::all(tokens.border_subtle, design::BORDER_HAIRLINE).expect("valid border")
    };
    let clear_decoration = BoxDecoration::new()
        .try_color(Color::TRANSPARENT)
        .expect("valid color")
        .border_radius(BorderRadius::all(design::RADIUS_PILL).expect("valid radius"))
        .border(clear_border);
    let mut base_swatch_style = cx.theme().button.clone();
    base_swatch_style.min_height = 0.0;
    base_swatch_style.horizontal_padding = 0.0;
    base_swatch_style.border_width = design::BORDER_NONE;
    base_swatch_style.radius = design::RADIUS_PILL;
    base_swatch_style.normal = ControlColors {
        background: Color::TRANSPARENT,
        foreground: tokens.foreground,
        border: Color::TRANSPARENT,
    };
    base_swatch_style.hovered = base_swatch_style.normal;
    base_swatch_style.pressed = base_swatch_style.normal;
    base_swatch_style.selected = base_swatch_style.normal;
    base_swatch_style.disabled = base_swatch_style.normal;
    base_swatch_style.normal_backdrop = None;
    base_swatch_style.hovered_backdrop = None;
    base_swatch_style.selected_backdrop = None;

    let swatches: Vec<View> = TabColorTag::ALL
        .iter()
        .copied()
        .map(|tag| {
            let color = tokens.tab_color_tag(tag);
            let selected = current == Some(tag);
            let select = on_select.clone();
            let ring_border = if selected {
                Border::all(Color::WHITE, design::BORDER_HIGH_CONTRAST).expect("valid ring border")
            } else {
                Border::all(Color::TRANSPARENT, design::BORDER_HAIRLINE).expect("valid ring border")
            };
            let outer_dec = BoxDecoration::new()
                .border_radius(BorderRadius::all(design::RADIUS_PILL).expect("valid swatch radius"))
                .border(ring_border);
            let inner_dec = BoxDecoration::new()
                .try_color(color)
                .expect("valid swatch color")
                .border_radius(BorderRadius::all(design::RADIUS_PILL).expect("valid dot radius"));
            harbor_widget::view! {
                Tooltip::new(tag.label())
                    .style(tooltip_style)
                    .keyed(format!("{key_prefix}-{}", tag.id()))
                    => InteractiveRegion::new()
                        .style(base_swatch_style.clone())
                        .expect("valid swatch style")
                        .selected(selected)
                        .on_activate(move |_| {
                            select(Some(tag));
                        })
                        => SizedBox::new(Size::new(22.0, 22.0)).expect("valid swatch size")
                        => DecoratedBox::new(outer_dec)
                        => Align::new(Alignment2D::CENTER)
                        => SizedBox::new(Size::new(14.0, 14.0)).expect("valid dot size")
                        => DecoratedBox::new(inner_dec);
            }
        })
        .collect();

    let mut clear_style = base_swatch_style;
    clear_style.normal.foreground = tokens.secondary;
    clear_style.hovered = clear_style.normal;
    clear_style.pressed = clear_style.normal;
    clear_style.selected = clear_style.normal;
    clear_style.disabled = clear_style.normal;
    let clear_select = on_select;

    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(design::SPACE_1) => {
            design::text_with_tokens("Color tag", TextRole::Supporting, tokens);
            Row::with_options(FlexOptions {
                gap: 5.0,
                cross_axis_alignment: CrossAxisAlignment::Center,
                ..Default::default()
            }) => {
                for swatch in swatches {
                    swatch;
                }
                Tooltip::new("Clear color")
                    .style(tooltip_style)
                    .keyed(format!("{key_prefix}-clear"))
                    => InteractiveRegion::new()
                        .style(clear_style)
                        .expect("valid clear style")
                        .selected(clear_selected)
                        .on_activate(move |_| {
                            clear_select(None);
                        })
                        => SizedBox::new(Size::new(22.0, 22.0)).expect("valid clear size")
                        => DecoratedBox::new(clear_decoration)
                        => Align::new(Alignment2D::CENTER)
                        => Icon::new(LucideIcon::X)
                            .size(design::ICON_XS)
                            .expect("valid icon size")
                            .foreground(tokens.secondary)
                            .expect("valid icon color");
            }
        }
    }
}

pub(crate) fn render_rename_dialog(
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    editor: &TabRenameState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let glass = GlassAppearance::for_tier(SurfaceTier::ModalDialog, appearance);
    let dispatcher = ui.dispatcher();
    let dismiss_dispatch = dispatcher.clone();
    let shortcut_dispatch = dispatcher.clone();
    let shortcuts = ShortcutMap::new()
        .bind(
            KeyChord::new(Key::Escape, Modifiers::default()),
            AppCommand::Tab(TabCommand::ClosePopup),
        )
        .bind(
            KeyChord::new(Key::Enter, Modifiers::default()),
            AppCommand::Tab(TabCommand::CommitRename),
        );
    let actions = ActionHandler::new(move |command| {
        shortcut_dispatch.dispatch(AppCommandRequest::popup(command, generation));
        ActionOutcome::Consumed
    });

    let title_submit = dispatcher.clone();
    let title_escape = dispatcher.clone();
    let title_field = TextField::new(editor.title_input.clone())
        .decoration(glass.input())
        .foreground(tokens.foreground)
        .expect("valid text field color")
        .padding(6.0)
        .expect("valid padding")
        .placeholder("Custom tab title")
        .focus_handle(editor.focus)
        .on_submit(move |_| {
            title_submit.dispatch(AppCommandRequest::popup(
                AppCommand::Tab(TabCommand::CommitRename),
                generation,
            ));
        })
        .on_escape(move || {
            title_escape.dispatch(AppCommandRequest::popup(
                AppCommand::Tab(TabCommand::ClosePopup),
                generation,
            ));
        });

    let cancel_style = design::control_with_tokens(cx, ControlRole::Secondary, &tokens);
    let confirm_style = design::control_with_tokens(cx, ControlRole::Primary, &tokens);
    let cancel_dispatch = dispatcher.clone();
    let save_dispatch = dispatcher;

    harbor_widget::view! {
        ModalOverlay::new()
            .max_width(420.0)
            .dismiss_on_escape(false)
            .on_dismiss(move || {
                dismiss_dispatch.dispatch(AppCommandRequest::popup(
                    AppCommand::Tab(TabCommand::ClosePopup),
                    generation,
                ));
            })
            .keyed(format!("tab-rename-{generation}"))
            => actions
            => shortcuts
            => glass.glass_panel().padding_all(design::PANEL_PADDING)
            => Column::new()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(design::FIELD_GAP) => {
                design::text_with_tokens("Rename Tab", TextRole::Title, &tokens);
                FormField::new(design::text_with_tokens("Title", TextRole::Label, &tokens))
                    .gap(design::LABEL_GAP)
                    .expect("valid label gap")
                    .supporting(design::text_with_tokens(
                        "Leave empty to restore the dynamic shell title.",
                        TextRole::Supporting,
                        &tokens,
                    ))
                    => ConstrainedBox::new().max_height_with(|metrics| metrics.line_height + 12.0)
                    => title_field.keyed(format!("tab-rename-input-{generation}"));
                Separator::horizontal().color(tokens.divider).expect("valid divider");
                Row::new()
                    .main_axis_alignment(MainAxisAlignment::End)
                    .gap(design::SPACE_2) => {
                    Button::text("Cancel")
                        .style(cancel_style)
                        .expect("valid cancel style")
                        .on_click(move |_| {
                            cancel_dispatch.dispatch(AppCommandRequest::popup(
                                AppCommand::Tab(TabCommand::ClosePopup),
                                generation,
                            ));
                        })
                        .keyed("tab-rename-cancel");
                    Button::text("Save")
                        .style(confirm_style)
                        .expect("valid confirm style")
                        .on_click(move |_| {
                            save_dispatch.dispatch(AppCommandRequest::popup(
                                AppCommand::Tab(TabCommand::CommitRename),
                                generation,
                            ));
                        })
                        .keyed("tab-rename-save");
                }
            }
    }
}

fn menu_item_style(cx: &BuildCx, tokens: &ProductTokens) -> ControlStyle {
    menu_row_style(cx, tokens.foreground, tokens)
}

fn menu_danger_style(cx: &BuildCx, tokens: &ProductTokens) -> ControlStyle {
    menu_row_style(cx, tokens.status_error, tokens)
}

fn menu_row_style(cx: &BuildCx, foreground: Color, tokens: &ProductTokens) -> ControlStyle {
    design::interactive_row_style(
        cx,
        tokens,
        InteractiveRowStyleSpec {
            foreground,
            min_height: 30.0,
            horizontal_padding: design::SPACE_2,
            hc_border_width: design::BORDER_HAIRLINE,
            hc_selected_border: false,
        },
    )
}
