//! In-window session search bar popup presentation.

use crate::appearance::{GlassAppearance, design_system::ProductTokens, search_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    workspace::{
        ResolvedAppearance, SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchScope, SearchUiState,
        WorkspaceUiController,
    },
};
use harbor_widget::{
    Align, Alignment2D, Border, BoxDecoration, ComponentExt as _, CrossAxisAlignment, DecoratedBox,
    Expanded, FlexOptions, IconButton, Insets, LucideIcon, Portal, Row, SizedBox, TextField,
    Tooltip,
    layout::{PositionAlignment, Size},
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
    let is_error = matches!(
        search.status.as_str(),
        "Invalid regex" | "Regex too large" | "Query exceeds 128 UTF-8 bytes"
    );
    let mut input_decoration = appearance.input();
    if is_error {
        input_decoration = input_decoration
            .border(Border::all(tokens.status_error, 1.0).expect("valid search error border"));
    }
    let input = search.input.clone();
    let changed_ui = controller.clone();
    let submit = controller.dispatcher();
    let close = controller.dispatcher();
    let entry = TextField::new(input)
        .decoration(input_decoration)
        .foreground(tokens.foreground)
        .expect("valid search input foreground")
        .padding(5.0)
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
    let style = search_icon_button_style(cx, resolved_appearance);
    let icon_button = |icon, label: String, selected: bool, command| {
        let dispatcher = controller.dispatcher();
        let button = IconButton::new(icon, label.clone())
            .style(style.clone())
            .expect("valid search icon button style")
            .selected(selected)
            .on_click(move |_| dispatcher.dispatch(AppCommandRequest::popup(command, generation)));
        Tooltip::new(label).child(button)
    };
    let divider_color = tokens.divider;
    let divider = || {
        SizedBox::new(Size::new(1.0, 18.0))
            .expect("valid search divider size")
            .child(DecoratedBox::new(
                BoxDecoration::new()
                    .try_color(divider_color)
                    .expect("valid search divider color"),
            ))
    };
    let case_label = if search.case_sensitive {
        "Match case (On)".to_owned()
    } else {
        "Match case (Off)".to_owned()
    };
    let regex_label = if search.regex {
        "Regular expression (On)".to_owned()
    } else {
        "Regular expression (Off)".to_owned()
    };
    let (scope_icon, scope_selected) = match search.scope {
        SearchScope::CurrentPane => (LucideIcon::Square, false),
        SearchScope::CurrentTab => (LucideIcon::Columns2, true),
        SearchScope::AllTabs => (LucideIcon::Layers, true),
    };
    let scope_label = format!("Search scope: {}", search.scope.label());
    let status = search.status.clone();
    let status_foreground = if is_error {
        tokens.status_error
    } else {
        tokens.secondary
    };
    harbor_widget::view! {
        Portal::new().keyed(format!("session-search-{generation}")) => {
            Align::new(Alignment2D::TOP_RIGHT).insets(Insets::all(SEARCH_PANEL_INSET)) => {
                SizedBox::new(Size::new(512.0, SEARCH_PANEL_HEIGHT)) => {
                    appearance.glass_panel() => {
                        Padding::all(7.0) => {
                            Row::with_options(FlexOptions {
                                gap: 3.0,
                                cross_axis_alignment: CrossAxisAlignment::Center,
                                ..Default::default()
                            }) => {
                                Expanded::new() => { entry; }
                                icon_button(
                                    LucideIcon::CaseSensitive,
                                    case_label,
                                    search.case_sensitive,
                                    AppCommand::SearchToggleCaseSensitive,
                                );
                                icon_button(
                                    LucideIcon::Regex,
                                    regex_label,
                                    search.regex,
                                    AppCommand::SearchToggleRegex,
                                );
                                icon_button(
                                    scope_icon,
                                    scope_label,
                                    scope_selected,
                                    AppCommand::SearchCycleScope,
                                );
                                divider();
                                // Status text changes frequently; reserve a right-aligned slot instead of resizing the editor.
                                SizedBox::width(108.0) => {
                                    Align::new(Alignment2D::new(
                                        PositionAlignment::End,
                                        PositionAlignment::Center,
                                    )) => {
                                        harbor_widget::widgets::text_label::TextLabel::new(status)
                                            .foreground(status_foreground)
                                            .expect("valid color")
                                            .scale(0.88)
                                            .expect("valid status label scale")
                                            .ellipsis();
                                    }
                                }
                                icon_button(
                                    LucideIcon::ChevronUp,
                                    "Previous match".to_owned(),
                                    false,
                                    AppCommand::SearchPrevious,
                                );
                                icon_button(
                                    LucideIcon::ChevronDown,
                                    "Next match".to_owned(),
                                    false,
                                    AppCommand::SearchNext,
                                );
                                divider();
                                icon_button(
                                    LucideIcon::X,
                                    "Close search".to_owned(),
                                    false,
                                    AppCommand::SearchClose,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
