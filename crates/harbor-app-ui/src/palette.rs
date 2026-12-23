//! Command palette and profile chooser presentation.

use crate::appearance::{GlassAppearance, design_system::ProductTokens, popup_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandContext, ResolvedKeybindings},
    tab_manager::TabSnapshot,
    workspace::{
        PaletteEditorLifetime, PaletteEntry, PaletteLevel, PaletteState, ResolvedAppearance,
        WorkspaceUiController, palette_availability,
    },
};
use harbor_widget::{
    Column, ComponentExt as _, ConstrainedBox, ControlColors, ControlStyle, CrossAxisAlignment,
    Expanded, IconButton, InteractiveRegion, LucideIcon, ModalOverlay, Row, ScrollView,
    ShortcutBadge, TextField,
    decoration::{Border, BorderRadius, BoxDecoration},
    layout::{BoxConstraints, Rect, Size},
    scene::primitive::{Color, Primitive},
    text::TextMetrics,
    view::{BuildCx, Component, PrimitiveLeaf, View},
    widgets::{padding::Padding, text_label::TextLabel},
};

// A zero-width sizing leaf keeps all rows equal without adding fake text lines.
struct PaletteRowHeight {
    shortcut_rows: usize,
}

impl PaletteRowHeight {
    fn height(shortcut_rows: usize, metrics: &TextMetrics) -> f32 {
        let shortcuts_height = shortcut_rows as f32 * (metrics.line_height + 2.0)
            + shortcut_rows.saturating_sub(1) as f32 * 2.0;
        (metrics.line_height * 2.0).max(shortcuts_height)
    }
}

impl PrimitiveLeaf for PaletteRowHeight {
    fn intrinsic_size(&self, constraints: BoxConstraints, metrics: &TextMetrics) -> Size {
        constraints.constrain(Size::new(0.0, Self::height(self.shortcut_rows, metrics)))
    }

    fn paint_primitives(&self, _rect: Rect, _metrics: &TextMetrics) -> Vec<Primitive> {
        Vec::new()
    }
}

struct PaletteCtx<'a> {
    controller: &'a WorkspaceUiController,
    palette: &'a PaletteState,
    snapshots: &'a [TabSnapshot],
    context: Option<CommandContext>,
    shortcut_map: &'a std::collections::HashMap<AppCommand, Vec<harbor_widget::KeyChord>>,
    shortcut_rows: usize,
    profiles_revision: u64,
    tokens: &'a ProductTokens,
}

fn transparent_row_style(theme: &harbor_widget::Theme, foreground: Color) -> ControlStyle {
    let mut style = theme.button.clone();
    let transparent = ControlColors {
        background: Color::TRANSPARENT,
        border: Color::TRANSPARENT,
        foreground,
    };
    style.min_height = 0.0;
    style.horizontal_padding = 0.0;
    style.border_width = 0.0;
    style.radius = crate::appearance::design_system::PANEL_RADIUS;
    style.normal = transparent;
    style.hovered = transparent;
    style.pressed = transparent;
    style.selected = transparent;
    style.disabled = transparent;
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style
}

fn shortcut_badges(
    chords: &[harbor_widget::KeyChord],
    foreground: Color,
    tokens: &ProductTokens,
) -> View {
    let keycap = BoxDecoration::new()
        .try_color(tokens.keycap_fill)
        .unwrap()
        .border(Border::all(tokens.keycap_border, 1.0).unwrap())
        .border_radius(BorderRadius::all(4.0).unwrap());
    harbor_widget::view! {
        Column::new()
            .cross_axis_alignment(CrossAxisAlignment::End)
            .gap(2.0) => {
            if chords.is_empty() {
                TextLabel::new("Unbound")
                    .foreground(foreground)
                    .expect("valid color");
            } else {
                for &chord in chords {
                    ShortcutBadge::new(chord)
                        .decoration(keycap.clone())
                        .foreground(foreground)
                        .expect("valid color");
                }
            }
        }
    }
}

pub(crate) fn render_with_appearance(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    bindings: &ResolvedKeybindings,
    palette: &PaletteState,
    resolved_appearance: ResolvedAppearance,
) -> View {
    let generation = palette.generation;
    let changed = controller.clone();
    let navigate = controller.clone();
    let submit = controller.clone();
    let close = controller.dispatcher();
    let dismiss = controller.dispatcher();
    let profiles_level = palette.level == PaletteLevel::Profiles;
    let tokens = ProductTokens::resolve(resolved_appearance);
    let appearance = GlassAppearance::for_appearance(resolved_appearance, true);
    let input = TextField::new(palette.input.clone())
        .decoration(appearance.input())
        .foreground(tokens.foreground)
        .expect("valid input foreground")
        .padding(6.0)
        .expect("valid field padding")
        .placeholder(if palette.level == PaletteLevel::Profiles {
            "Filter profiles by name or ID…"
        } else {
            "Type a command label or ID…"
        })
        .focus_handle(controller.palette_focus())
        .on_change(move |_| changed.palette_changed(generation))
        .on_vertical_navigation(move |direction| navigate.palette_navigate(generation, direction))
        .on_submit(move |_| submit.palette_submit(generation))
        .on_escape(move || {
            close.dispatch(AppCommandRequest::shortcut(if profiles_level {
                AppCommand::BackToCommands(generation)
            } else {
                AppCommand::CloseCommandPalette(generation)
            }))
        });
    let editor_owner = controller.clone();
    let input = move |cx: &mut BuildCx| {
        cx.use_state(|| {
            std::rc::Rc::new(PaletteEditorLifetime {
                controller: editor_owner.clone(),
                generation,
            })
        });
        input.build(cx)
    };
    let (entries, profiles_revision, snapshots, context) =
        controller.palette_view_snapshot(palette);
    let foreground = tokens.foreground;
    let mut shortcut_map: std::collections::HashMap<AppCommand, Vec<harbor_widget::KeyChord>> =
        std::collections::HashMap::new();
    for (chord, command) in bindings.bindings() {
        shortcut_map.entry(command).or_default().push(chord);
    }
    let shortcut_rows = shortcut_map
        .values()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .max(1);
    let pctx = PaletteCtx {
        controller,
        palette,
        snapshots: &snapshots,
        context,
        shortcut_map: &shortcut_map,
        shortcut_rows,
        profiles_revision,
        tokens: &tokens,
    };
    let entries_count = entries.len();
    let input = input.keyed(format!("palette-editor-{generation}"));
    let visible = entries.len().min(5);
    let row_height = palette.row_height.clone();
    let scroll = palette.scroll.clone();
    harbor_widget::view! {
    ModalOverlay::new()
        .alignment(harbor_widget::Alignment2D::new(
            harbor_widget::PositionAlignment::Center,
            harbor_widget::PositionAlignment::Start,
        ))
        .dismiss_on_escape(false)
        .on_dismiss(move || {
            dismiss.dispatch(AppCommandRequest::popup(
                AppCommand::CloseCommandPalette(generation),
                generation,
            ))
        })
        .max_width(620.0)
        .keyed("command-palette") => {
        harbor_widget::SizedBox::width(620.0) => {
            appearance.glass_panel() => {
                Padding::all(8.0) => {
                            ConstrainedBox::new().max_height_with(move |metrics| {
                                let editor = metrics.line_height + 12.0;
                                if visible == 0 {
                                    editor + 4.0 + metrics.line_height
                                } else {
                                    editor
                                        + 8.0
                                        + metrics.line_height
                                        + visible as f32
                                            * (PaletteRowHeight::height(shortcut_rows, metrics)
                                                + 12.0)
                                        + visible.saturating_sub(1) as f32 * 4.0
                                }
                            }) => {
                                Column::new()
                                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                    .gap(4.0) => {
                                        if profiles_level {
                                        profile_input_row(cx, &pctx, &entries, input)
                                        .keyed(format!("profile-input-row-{generation}"));
                                    } else {
                                        input;
                                    }
                                    if entries.is_empty() {
                                        Expanded::new() => {
                                            ScrollView::new().controller(scroll.clone()) => {
                                                Column::new()
                                                    .cross_axis_alignment(
                                                        CrossAxisAlignment::Stretch,
                                                    )
                                                    .gap(4.0) => {
                                                    TextLabel::new(if profiles_level {
                                                        "No matching profiles"
                                                    } else {
                                                        "No matching commands"
                                                    })
                                                    .foreground(foreground)
                                                    .expect("valid color");
                                                }
                                            }
                                        }
                                    } else {
                                        Expanded::new() => {
                                            ScrollView::new().controller(scroll) => {
                                                // Reserve the 10dp overlay hit target plus a 4dp gap outside row glass.
                                                // Keep ScrollView's geometry and scrolling behavior unchanged.
                                                Padding::new(harbor_widget::Insets {
                                                    top: 0.0,
                                                    right: 14.0,
                                                    bottom: 0.0,
                                                    left: 0.0,
                                                }) => {
                                                    // Uniform rows let committed content geometry determine the exact row height.
                                                    harbor_widget::LayoutObserver::new(move |rect| {
                                                        row_height.set(
                                                            (rect.size().height + 4.0)
                                                                / entries_count as f32
                                                                - 4.0,
                                                        );
                                                    }) => {
                                                        Column::new()
                                                            .cross_axis_alignment(
                                                                CrossAxisAlignment::Stretch,
                                                            )
                                                            .gap(4.0) => {
                                                            for (index, entry) in
                                                                entries.iter().enumerate()
                                                            {
                                                                palette_entry_row(
                                                                    cx,
                                                                    &pctx,
                                                                    index,
                                                                    entry,
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        palette_footer(
                                            cx,
                                            palette.selected,
                                            entries.len(),
                                            profiles_level,
                                            tokens.secondary,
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

fn profile_input_row<I: Component + Clone + 'static>(
    cx: &BuildCx,
    pctx: &PaletteCtx<'_>,
    entries: &[PaletteEntry],
    input: I,
) -> impl Component + use<I> {
    let controller = pctx.controller;
    let palette = pctx.palette;
    let snapshots = pctx.snapshots;
    let context = pctx.context;
    let revision = pctx.profiles_revision;
    let generation = palette.generation;
    let back = controller.dispatcher();
    let confirm = controller.clone();
    let style = popup_icon_button_style(cx, pctx.tokens.appearance);
    let pending = palette.invocation.is_some();
    let confirm_disabled = pending
        || entries.get(palette.selected).is_none_or(|entry| {
            palette_availability(
                entry.command,
                palette.target,
                snapshots,
                context.expect("non-empty entries computed command context"),
            )
            .is_err()
        });
    let selection = entries
        .get(palette.selected)
        .map(|entry| entry.id.clone())
        .unwrap_or_default();
    // A separate component owns button hooks; command/profile levels cannot
    // shift the parent palette's retained ScrollView hook sequence.
    move |_cx: &mut BuildCx| {
        let back = back.clone();
        let confirm = confirm.clone();
        let back = IconButton::new(LucideIcon::ArrowLeft, "Back to commands")
            .style(style.clone())
            .expect("valid popup icon button style")
            .focusable(false)
            .disabled(pending)
            .on_click(move |_| {
                back.dispatch(AppCommandRequest::popup(
                    AppCommand::BackToCommands(generation),
                    generation,
                ))
            });
        let confirm = IconButton::new(LucideIcon::Check, "Launch selected profile")
            .style(style.clone())
            .expect("valid popup icon button style")
            .focusable(false)
            .disabled(confirm_disabled)
            .on_click(move |_| confirm.palette_submit(generation));
        // Bound the stretch row to one editor line, not the whole results panel.
        // Runtime text metrics can differ from the headless fixture's 20dp line.
        harbor_widget::view! {
            ConstrainedBox::new().max_height_with(|metrics| metrics.line_height + 12.0) => {
                Row::new()
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .gap(4.0) => {
                    back.keyed("profile-back");
                    Expanded::new() => { input.clone(); }
                    // Retire a press if reload/navigation changes the selected recipe.
                    confirm.keyed(format!("profile-confirm-{revision}-{selection}"));
                }
            }
        }
    }
}

fn palette_entry_row(
    cx: &mut BuildCx,
    pctx: &PaletteCtx<'_>,
    index: usize,
    entry: &PaletteEntry,
) -> impl Component + use<> {
    let controller = pctx.controller;
    let palette = pctx.palette;
    let shortcut_rows = pctx.shortcut_rows;
    let profiles_revision = pctx.profiles_revision;
    let snapshots = pctx.snapshots;
    let context = pctx
        .context
        .expect("non-empty entries computed command context");
    let tokens = pctx.tokens;
    let generation = palette.generation;
    let profiles_level = palette.level == PaletteLevel::Profiles;
    let disabled = palette.invocation.is_some()
        || palette_availability(entry.command, palette.target, snapshots, context).is_err();
    let foreground = if disabled {
        cx.theme().button.disabled.foreground
    } else if index == palette.selected
        && tokens.appearance.preset == harbor_app::workspace::ResolvedAppearancePreset::HighContrast
    {
        Color::WHITE
    } else {
        tokens.foreground
    };
    let (highlight_fg, highlight_bg) = if disabled {
        (
            cx.theme().button.disabled.foreground,
            Some(Color {
                a: tokens.match_highlight_bg.a * 0.45,
                ..tokens.match_highlight_bg
            }),
        )
    } else {
        (tokens.match_highlight_fg, Some(tokens.match_highlight_bg))
    };
    let mut label = TextLabel::new(entry.label.clone())
        .foreground(foreground)
        .expect("valid color")
        .ellipsis();
    if !entry.label_highlights.is_empty() {
        label = label
            .highlight_ranges(entry.label_highlights.clone(), highlight_fg, highlight_bg)
            .expect("valid highlight color");
    }
    let profile_id_label = profiles_level.then(|| {
        let mut id_label = TextLabel::new(entry.id.clone())
            .foreground(foreground)
            .expect("valid color");
        if !entry.id_highlights.is_empty() {
            id_label = id_label
                .highlight_ranges(entry.id_highlights.clone(), highlight_fg, highlight_bg)
                .expect("valid highlight color");
        }
        id_label
    });
    let shortcuts = (!profiles_level).then(|| {
        let chords = pctx
            .shortcut_map
            .get(&entry.command)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        shortcut_badges(chords, foreground, tokens)
    });
    let row = harbor_widget::view! {
        Row::new().cross_axis_alignment(CrossAxisAlignment::Center) => {
            View::leaf(PaletteRowHeight { shortcut_rows });
            Expanded::new() => { label; }
            Padding::new(harbor_widget::Insets {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 12.0,
            }) => {
                if let Some(profile_id_label) = profile_id_label {
                    profile_id_label;
                } else if let Some(shortcuts) = shortcuts {
                    shortcuts;
                }
            }
        }
    };
    let activate = controller.clone();
    let selected_entry = entry.clone();
    let style = transparent_row_style(cx.theme(), foreground);
    let resolved_appearance = tokens.appearance;
    let region = InteractiveRegion::new()
        .style(style)
        .expect("valid control style")
        .focusable(false)
        .selected(index == palette.selected)
        .disabled(disabled)
        .on_activate(move |_| activate.palette_submit_entry(generation, selected_entry.clone()))
        .child_with(move |_cx, state| {
            let content = harbor_widget::view! {
                Padding::new(harbor_widget::Insets {
                    top: 6.0,
                    right: 8.0,
                    bottom: 6.0,
                    left: 8.0,
                }) => {
                    row.clone();
                }
            };
            match GlassAppearance::command_palette_row_for(resolved_appearance, foreground, state) {
                Some(glass) => harbor_widget::view! {
                    glass.glass_panel() => { content; }
                },
                None => content,
            }
        });
    region.keyed(if profiles_level {
        format!("palette-row-{generation}-{}-{profiles_revision}", entry.id)
    } else {
        format!("palette-row-{generation}-{}", entry.id)
    })
}

fn palette_footer(
    cx: &mut BuildCx,
    selected: usize,
    entry_count: usize,
    profiles_level: bool,
    foreground: Color,
) -> View {
    TextLabel::new(format!(
        "{} / {} · ↑↓ select · Enter / click run · Esc {}",
        if selected < entry_count {
            selected + 1
        } else {
            0
        },
        entry_count,
        if profiles_level { "back" } else { "close" }
    ))
    .foreground(foreground)
    .expect("valid color")
    .build(cx)
}
