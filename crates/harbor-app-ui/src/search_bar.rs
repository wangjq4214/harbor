//! In-window session search bar popup presentation and shared translucent popup icon button.

use crate::appearance::{GlassAppearance, design_system::ProductTokens, glass_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    workspace::{
        ResolvedAppearance, SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchUiState,
        WorkspaceUiController,
    },
};
use harbor_widget::{
    Align, Alignment2D, BorderRadius, ComponentExt as _, CrossAxisAlignment, Expanded, FlexOptions,
    Icon, Insets, InteractionState, InteractiveRegion, LucideIcon, Portal, Row, SizedBox,
    TextField,
    view::{BuildCx, View},
    widgets::padding::Padding,
};

#[cfg(test)]
pub(crate) fn search_bar(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    search: &SearchUiState,
    generation: u64,
) -> View {
    search_bar_with_appearance(
        cx,
        controller,
        search,
        generation,
        controller.resolved_appearance(),
    )
}

pub(crate) fn search_bar_with_appearance(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    search: &SearchUiState,
    generation: u64,
    resolved_appearance: ResolvedAppearance,
) -> View {
    let tokens = ProductTokens::resolve(resolved_appearance);
    let appearance = GlassAppearance::for_appearance(resolved_appearance, false);
    let input = search.input.clone();
    let changed_ui = controller.clone();
    let submit = controller.dispatcher();
    let close = controller.dispatcher();
    let entry = TextField::new(input)
        .decoration(appearance.input())
        .foreground(tokens.foreground)
        .expect("valid search input foreground")
        .padding(6.0)
        .expect("valid field padding")
        .placeholder("Find…")
        .focus_handle(controller.search_focus())
        .on_change(move |_| {
            if !changed_ui.is_popup_generation_current(generation) {
                return;
            }
            changed_ui.publish_search_status("No Result");
            changed_ui.dispatcher().dispatch(AppCommandRequest::popup(
                AppCommand::SearchChanged,
                generation,
            ));
        })
        .on_submit(move |modifiers| {
            submit.dispatch(AppCommandRequest::popup(
                if modifiers.shift {
                    AppCommand::SearchPrevious
                } else {
                    AppCommand::SearchNext
                },
                generation,
            ))
        })
        .on_escape(move || {
            close.dispatch(AppCommandRequest::popup(
                AppCommand::SearchClose,
                generation,
            ))
        });
    let style = glass_icon_button_style(cx);
    let button = |icon, command| {
        let dispatcher = controller.dispatcher();
        popup_icon_button_for(icon, style.clone(), resolved_appearance).on_activate(move |_| {
            dispatcher.dispatch(AppCommandRequest::popup(command, generation))
        })
    };
    let status = search.status.clone();
    let status_foreground = tokens.foreground;
    harbor_widget::view! {
        Portal::new().keyed(format!("session-search-{generation}")) => {
            Align::new(Alignment2D::TOP_RIGHT).insets(Insets::all(SEARCH_PANEL_INSET)) => {
                SizedBox::new(harbor_widget::layout::Size::new(440.0, SEARCH_PANEL_HEIGHT)) => {
                    appearance.glass_panel() => {
                        Padding::all(8.0) => {
                            Row::with_options(FlexOptions {
                                gap: 4.0,
                                cross_axis_alignment: CrossAxisAlignment::Center,
                                ..Default::default()
                            }) => {
                                Expanded::new() => { entry; }
                                // Status text changes frequently; reserve its slot instead of resizing the editor.
                                SizedBox::width(120.0) => {
                                    harbor_widget::widgets::text_label::TextLabel::new(status)
                                        .foreground(status_foreground)
                                        .expect("valid color")
                                        .ellipsis();
                                }
                                button(LucideIcon::ChevronUp, AppCommand::SearchPrevious);
                                button(LucideIcon::ChevronDown, AppCommand::SearchNext);
                                button(LucideIcon::X, AppCommand::SearchClose);
                            }
                        }
                    }
                }
            }
        }
    }
}

// Keep the IconButton hit box and focus behavior, but include its padding inside
// the material so hover feedback covers the entire control, not just the glyph.
#[cfg(test)]
pub(crate) fn popup_icon_button(
    icon: LucideIcon,
    style: harbor_widget::theme::ControlStyle,
) -> InteractiveRegion {
    popup_icon_button_for(icon, style, ResolvedAppearance::default())
}

pub(crate) fn popup_icon_button_for(
    icon: LucideIcon,
    mut style: harbor_widget::theme::ControlStyle,
    resolved_appearance: ResolvedAppearance,
) -> InteractiveRegion {
    let width = style.icon_size + style.horizontal_padding * 2.0;
    style.horizontal_padding = 0.0;
    style.radius = 12.0; // Match the search panel's outer corners.
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    InteractiveRegion::new()
        .style(style.clone())
        .expect("valid control style")
        .child_with(move |_cx, state| {
            // Center Icon's fixed-size artwork in the actual control allocation.
            // A shorter parent (e.g. a palette field) must not squeeze the glyph
            // with padding computed from the search button's 32dp minimum.
            let content = harbor_widget::view! {
                SizedBox::width(width) => {
                    harbor_widget::ConstrainedBox::new().min_height(style.min_height) => {
                        Icon::new(icon)
                            .size(style.icon_size)
                            .expect("valid icon size")
                            .foreground(style.resolve_state(&state).foreground)
                            .expect("valid color");
                    }
                }
            };
            if state.disabled || !(state.hovered || state.pressed) {
                return content;
            }
            // Use the palette's selected-row treatment rather than its faint
            // hover-only tint. This is a visual state, not a selected command.
            let glass = GlassAppearance::command_palette_row_for(
                resolved_appearance,
                style.normal.foreground,
                InteractionState {
                    selected: true,
                    ..state
                },
            )
            .unwrap();
            let panel = GlassAppearance {
                radius: BorderRadius::all(style.radius).unwrap(),
                ..glass
            }
            .glass_panel();
            harbor_widget::view! {
                panel => { content; }
            }
        })
}
