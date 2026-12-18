//! In-window session search bar popup presentation.

use crate::appearance::{GlassAppearance, design_system::ProductTokens, popup_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    workspace::{
        ResolvedAppearance, SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchUiState,
        WorkspaceUiController,
    },
};
use harbor_widget::{
    Align, Alignment2D, ComponentExt as _, CrossAxisAlignment, Expanded, FlexOptions, IconButton,
    Insets, LucideIcon, Portal, Row, SizedBox, TextField,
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
    let style = popup_icon_button_style(cx, resolved_appearance);
    let button = |icon, label, command| {
        let dispatcher = controller.dispatcher();
        IconButton::new(icon, label)
            .style(style.clone())
            .expect("valid popup icon button style")
            .on_click(move |_| dispatcher.dispatch(AppCommandRequest::popup(command, generation)))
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
                                button(LucideIcon::ChevronUp, "Previous match", AppCommand::SearchPrevious);
                                button(LucideIcon::ChevronDown, "Next match", AppCommand::SearchNext);
                                button(LucideIcon::X, "Close search", AppCommand::SearchClose);
                            }
                        }
                    }
                }
            }
        }
    }
}
