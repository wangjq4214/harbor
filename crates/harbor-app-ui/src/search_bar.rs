//! In-window session search bar popup presentation.

use crate::appearance::{GlassAppearance, design_system::ProductTokens, search_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource},
    tab_view::TabFocusPolicy,
    workspace::{
        ResolvedAppearance, SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchScope, SearchUiState,
        WorkspaceUiController,
    },
};
use harbor_widget::{
    Align, Alignment2D, Border, BoxDecoration, BuildCx, ComponentExt as _, CrossAxisAlignment,
    DecoratedBox, Expanded, FlexOptions, FocusHandle, IconButton, Insets, LucideIcon, Portal, Row,
    Size, SizedBox, TextEditingController, TextField, TextLabel, Tooltip, View,
};

#[derive(Clone, Copy)]
pub(crate) enum SearchBarDispatch {
    Popup { generation: u64 },
    Scratchpad { generation: u64 },
}

impl SearchBarDispatch {
    fn request(self, command: AppCommand) -> AppCommandRequest {
        match self {
            Self::Popup { generation } => AppCommandRequest::popup(command, generation),
            Self::Scratchpad { .. } => AppCommandRequest {
                command,
                focus: TabFocusPolicy::Terminal,
                source: CommandSource::Direct,
            },
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SearchBarKeys {
    pub(crate) panel: Option<&'static str>,
    pub(crate) input: Option<&'static str>,
    pub(crate) case_button: Option<&'static str>,
    pub(crate) regex_button: Option<&'static str>,
    pub(crate) prev_button: Option<&'static str>,
    pub(crate) next_button: Option<&'static str>,
    pub(crate) close_button: Option<&'static str>,
}

pub(crate) struct SearchBarPanelProps<'a> {
    pub(crate) input: TextEditingController,
    pub(crate) status: &'a str,
    pub(crate) case_sensitive: bool,
    pub(crate) regex: bool,
    pub(crate) scope: Option<SearchScope>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) panel_width: f32,
    pub(crate) status_width: f32,
    pub(crate) keys: SearchBarKeys,
    pub(crate) dispatch: SearchBarDispatch,
    pub(crate) resolved_appearance: ResolvedAppearance,
}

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
    let panel = search_bar_panel(
        cx,
        controller,
        SearchBarPanelProps {
            input: search.input.clone(),
            status: &search.status,
            case_sensitive: search.case_sensitive,
            regex: search.regex,
            scope: Some(search.scope),
            focus_handle: controller.search_focus(),
            panel_width: 512.0,
            status_width: 108.0,
            keys: SearchBarKeys::default(),
            dispatch: SearchBarDispatch::Popup { generation },
            resolved_appearance,
        },
    );
    harbor_widget::view! {
        Portal::new().keyed(format!("session-search-{generation}"))
            => Align::new(Alignment2D::TOP_RIGHT).insets(Insets::all(SEARCH_PANEL_INSET))
            => panel;
    }
}

pub(crate) fn search_bar_panel(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    props: SearchBarPanelProps<'_>,
) -> View {
    let SearchBarPanelProps {
        input,
        status,
        case_sensitive,
        regex,
        scope,
        focus_handle,
        panel_width,
        status_width,
        keys,
        dispatch,
        resolved_appearance,
    } = props;
    let effective_appearance = crate::appearance::terminal_overlay_appearance(
        resolved_appearance,
        controller.terminal_palette().background,
    );
    let tokens = ProductTokens::resolve(effective_appearance);
    let appearance = GlassAppearance::for_appearance(effective_appearance, false);
    let is_error = matches!(
        status,
        "Invalid regex" | "Regex too large" | "Query exceeds 128 UTF-8 bytes"
    );
    let mut input_decoration = appearance.input();
    if is_error {
        input_decoration = input_decoration
            .border(Border::all(tokens.status_error, 1.0).expect("valid search error border"));
    }
    let changed_ui = controller.clone();
    let submit = controller.dispatcher();
    let close = controller.dispatcher();
    let entry = TextField::new(input)
        .decoration(input_decoration)
        .foreground(tokens.foreground)
        .expect("valid search input foreground")
        .padding(Insets::symmetric(5.0, 2.0))
        .expect("valid field padding")
        .placeholder("Find…")
        .focus_handle(focus_handle)
        .on_change(move |_| {
            match dispatch {
                SearchBarDispatch::Popup { generation } => {
                    if !changed_ui.is_popup_generation_current(generation) {
                        return;
                    }
                    changed_ui.publish_search_status("No Result");
                }
                SearchBarDispatch::Scratchpad { generation } => {
                    if !changed_ui
                        .scratchpad()
                        .is_search_generation_current(generation)
                    {
                        return;
                    }
                    changed_ui.scratchpad().publish_search_status("No Result");
                }
            }
            changed_ui
                .dispatcher()
                .dispatch(dispatch.request(AppCommand::SearchChanged));
        })
        .on_submit(move |modifiers| {
            submit.dispatch(dispatch.request(if modifiers.shift {
                AppCommand::SearchPrevious
            } else {
                AppCommand::SearchNext
            }))
        })
        .on_escape(move || close.dispatch(dispatch.request(AppCommand::SearchClose)));
    let entry_view = match keys.input {
        Some(key) => harbor_widget::view! { entry.keyed(key); },
        None => harbor_widget::view! { entry; },
    };
    let style = search_icon_button_style(cx, effective_appearance);
    let icon_button = |icon, label: String, selected: bool, command, key: Option<&'static str>| {
        let dispatcher = controller.dispatcher();
        let button = IconButton::new(icon, label.clone())
            .style(style.clone())
            .expect("valid search icon button style")
            .selected(selected)
            .on_click(move |_| dispatcher.dispatch(dispatch.request(command)));
        match key {
            Some(key) => harbor_widget::view! { Tooltip::new(label) => button.keyed(key); },
            None => harbor_widget::view! { Tooltip::new(label) => button; },
        }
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
    let case_label = if case_sensitive {
        "Match case (On)".to_owned()
    } else {
        "Match case (Off)".to_owned()
    };
    let regex_label = if regex {
        "Regular expression (On)".to_owned()
    } else {
        "Regular expression (Off)".to_owned()
    };
    let scope_button = scope.map(|scope| {
        let (scope_icon, scope_selected) = match scope {
            SearchScope::CurrentPane => (LucideIcon::Square, false),
            SearchScope::CurrentTab => (LucideIcon::Columns2, true),
            SearchScope::AllTabs => (LucideIcon::Layers, true),
        };
        let scope_label = format!("Search scope: {}", scope.label());
        icon_button(
            scope_icon,
            scope_label,
            scope_selected,
            AppCommand::SearchCycleScope,
            None,
        )
    });
    let status = status.to_owned();
    let status_foreground = if is_error {
        tokens.status_error
    } else {
        tokens.secondary
    };
    let panel_row = harbor_widget::view! {
        Row::with_options(FlexOptions {
            gap: 3.0,
            cross_axis_alignment: CrossAxisAlignment::Center,
            ..Default::default()
        }) => {
            Expanded::new()
                => SizedBox::height(28.0).expect("valid search input height")
                => entry_view;
            icon_button(
                LucideIcon::CaseSensitive,
                case_label,
                case_sensitive,
                AppCommand::SearchToggleCaseSensitive,
                keys.case_button,
            );
            icon_button(
                LucideIcon::Regex,
                regex_label,
                regex,
                AppCommand::SearchToggleRegex,
                keys.regex_button,
            );
            if let Some(scope_button) = scope_button {
                scope_button;
            }
            divider();
            // Status text changes frequently; reserve a right-aligned slot instead of resizing the editor.
            SizedBox::width(status_width)
                => Align::new(Alignment2D::CENTER_RIGHT)
                => TextLabel::new(status)
                    .foreground(status_foreground)
                    .expect("valid color")
                    .scale(0.88)
                    .expect("valid status label scale")
                    .ellipsis();
            icon_button(
                LucideIcon::ChevronUp,
                "Previous match".to_owned(),
                false,
                AppCommand::SearchPrevious,
                keys.prev_button,
            );
            icon_button(
                LucideIcon::ChevronDown,
                "Next match".to_owned(),
                false,
                AppCommand::SearchNext,
                keys.next_button,
            );
            divider();
            icon_button(
                LucideIcon::X,
                "Close search".to_owned(),
                false,
                AppCommand::SearchClose,
                keys.close_button,
            );
        }
    };
    let glass = appearance.glass_panel().padding_all(7.0);
    let glass_view = match keys.panel {
        Some(key) => harbor_widget::view! {
            glass.keyed(key) => panel_row;
        },
        None => harbor_widget::view! {
            glass => panel_row;
        },
    };
    harbor_widget::view! {
        SizedBox::new(Size::new(panel_width, SEARCH_PANEL_HEIGHT))
            .expect("valid search bar size")
            => glass_view;
    }
}
