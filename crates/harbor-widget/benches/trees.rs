#![allow(dead_code)]

use harbor_widget::input::event::{PointerEvent, PointerPhase, UiEvent};
use harbor_widget::renderer::Viewport;
use harbor_widget::runtime::Runtime;
use harbor_widget::scene::{SceneDelta, SceneGraph, SceneItem};
use harbor_widget::{
    Align, Alignment2D, Border, BorderRadius, BoxDecoration, BuildCx, Button, ClipBehavior, Color,
    Column, Component, ComponentExt, DecoratedBox, Expanded, Insets, LucideIcon, Padding, Point,
    Portal, Row, ScrollView, Signal, Size, SizedBox, Stack, TextLabel, View,
};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub enum Topology {
    WorkspaceChrome,
    TabRail,
    CommandPalette,
    DenseFormList,
}

impl Topology {
    pub const ALL: [Topology; 4] = [
        Topology::WorkspaceChrome,
        Topology::TabRail,
        Topology::CommandPalette,
        Topology::DenseFormList,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Topology::WorkspaceChrome => "workspace_chrome",
            Topology::TabRail => "tab_rail",
            Topology::CommandPalette => "command_palette",
            Topology::DenseFormList => "dense_form_list",
        }
    }

    pub fn viewport(self) -> Viewport {
        match self {
            Topology::WorkspaceChrome => Viewport::new(1440, 900, 1.0),
            Topology::TabRail => Viewport::new(260, 900, 1.0),
            Topology::CommandPalette => Viewport::new(640, 480, 1.0),
            Topology::DenseFormList => Viewport::new(1024, 900, 1.0),
        }
    }
}

pub struct BenchHarness {
    pub runtime: Runtime,
    pub signal: Signal<usize>,
    pub tick: usize,
    pub viewport_a: Viewport,
    pub viewport_b: Viewport,
    pub hover_pos_a: Point,
    pub hover_pos_b: Point,
}

impl BenchHarness {
    pub fn new(topology: Topology) -> Self {
        let signal = Signal::new(0usize);
        let viewport_a = topology.viewport();
        let viewport_b = Viewport::new(
            viewport_a.physical_size.0.saturating_sub(4),
            viewport_a.physical_size.1,
            viewport_a.scale_factor,
        );
        let mut runtime = Runtime::new();
        runtime.set_viewport(viewport_a.clone());
        match topology {
            Topology::WorkspaceChrome => runtime.set_root(WorkspaceChromeRoot {
                active: signal.clone(),
            }),
            Topology::TabRail => runtime.set_root(TabRailRoot {
                active: signal.clone(),
            }),
            Topology::CommandPalette => runtime.set_root(CommandPaletteRoot {
                active: signal.clone(),
            }),
            Topology::DenseFormList => runtime.set_root(DenseFormListRoot {
                active: signal.clone(),
            }),
        }
        runtime.update(Instant::now());
        let (hover_pos_a, hover_pos_b) = match topology {
            Topology::WorkspaceChrome => (Point::new(120.0, 20.0), Point::new(400.0, 20.0)),
            Topology::TabRail => (Point::new(120.0, 60.0), Point::new(120.0, 140.0)),
            Topology::CommandPalette => (Point::new(200.0, 90.0), Point::new(200.0, 180.0)),
            Topology::DenseFormList => (Point::new(200.0, 60.0), Point::new(200.0, 160.0)),
        };
        Self {
            runtime,
            signal,
            tick: 0,
            viewport_a,
            viewport_b,
            hover_pos_a,
            hover_pos_b,
        }
    }

    pub fn step_signal(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        self.signal.set(self.tick);
        self.runtime.update(Instant::now());
    }

    pub fn step_resize(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        let vp = if self.tick.is_multiple_of(2) {
            self.viewport_a.clone()
        } else {
            self.viewport_b.clone()
        };
        self.runtime.set_viewport(vp);
        self.runtime.update(Instant::now());
    }

    pub fn step_hover(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        let pos = if self.tick.is_multiple_of(2) {
            self.hover_pos_a
        } else {
            self.hover_pos_b
        };
        let _ = self.runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            pos,
            PointerPhase::Move,
            harbor_widget::input::event::PointerButton::Left,
            1,
        )));
        self.runtime.update(Instant::now());
    }

    pub fn snapshot_scene(&mut self) -> Vec<SceneItem> {
        harbor_widget::__bench::paint_only(&mut self.runtime)
    }
}

pub fn make_diff_inputs(
    items: &[SceneItem],
) -> (
    SceneGraph,
    Vec<SceneItem>,
    Vec<SceneItem>,
    SceneDelta,
    SceneDelta,
) {
    let mut graph = SceneGraph::new();
    let initial = graph.diff(items.to_vec());
    let mut one_modified = items.to_vec();
    if let Some(last) = one_modified.last_mut() {
        last.paint_order = last.paint_order.saturating_add(1);
    }
    let mut mod_items = one_modified.clone();
    if let Some(first) = mod_items.first_mut() {
        first.paint_order = first.paint_order.saturating_add(1);
    }
    let mut second_graph = SceneGraph::new();
    let _ = second_graph.diff(items.to_vec());
    let delta_b = second_graph.diff(mod_items);
    (graph, items.to_vec(), one_modified, initial, delta_b)
}

fn bg_color(r: f32, g: f32, b: f32) -> Color {
    Color { r, g, b, a: 1.0 }
}

fn panel(color: Color, radius: f32, child: impl harbor_widget::IntoChildView) -> DecoratedBox {
    DecoratedBox::new(
        BoxDecoration::new()
            .try_color(color)
            .unwrap()
            .border(Border::all(bg_color(0.24, 0.27, 0.34), 1.0).unwrap())
            .border_radius(BorderRadius::all(radius).unwrap()),
    )
    .clip_behavior(ClipBehavior::AntiAlias)
    .child(child)
}

// ── 1. Workspace Chrome ──────────────────────────────────────────────────────

#[derive(Clone)]
struct WorkspaceChromeRoot {
    active: Signal<usize>,
}

#[derive(Clone)]
struct PaneStatusCounter {
    active: Signal<usize>,
}

impl Component for PaneStatusCounter {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.active);
        let value = *self.active.read();
        TextLabel::new(format!("Status #{value}")).build(cx)
    }
}

impl Component for WorkspaceChromeRoot {
    fn build(&self, cx: &mut BuildCx) -> View {
        let header = panel(
            bg_color(0.11, 0.13, 0.17),
            0.0,
            Padding::all(4.0).unwrap().child(
                Row::new()
                    .push_child(Button::icon(LucideIcon::Plus, "New Tab"))
                    .push_child(Button::text("Split H"))
                    .push_child(Button::text("Split V"))
                    .push_child(Button::text("Palette")),
            ),
        );
        let panes = Column::new()
            .push_child(
                Expanded::new().child(
                    Row::new()
                        .push_child(Expanded::new().child(make_pane(0)))
                        .push_child(
                            SizedBox::new(Size::new(2.0, 400.0))
                                .unwrap()
                                .background(bg_color(0.2, 0.22, 0.28))
                                .unwrap(),
                        )
                        .push_child(Expanded::new().child(make_pane(1))),
                ),
            )
            .push_child(
                SizedBox::new(Size::new(1400.0, 2.0))
                    .unwrap()
                    .background(bg_color(0.2, 0.22, 0.28))
                    .unwrap(),
            )
            .push_child(
                Expanded::new().child(
                    Row::new()
                        .push_child(Expanded::new().child(make_pane(2)))
                        .push_child(
                            SizedBox::new(Size::new(2.0, 400.0))
                                .unwrap()
                                .background(bg_color(0.2, 0.22, 0.28))
                                .unwrap(),
                        )
                        .push_child(Expanded::new().child(make_pane(3))),
                ),
            );
        let footer = panel(
            bg_color(0.10, 0.12, 0.16),
            0.0,
            Padding::new(Insets {
                top: 4.0,
                bottom: 4.0,
                left: 8.0,
                right: 8.0,
            })
            .unwrap()
            .child(
                Row::new()
                    .push_child(PaneStatusCounter {
                        active: self.active.clone(),
                    })
                    .push_child(TextLabel::new("UTF-8 | CRLF | pwsh")),
            ),
        );
        let notice = Portal::new().child(
            Align::new(Alignment2D::BOTTOM_RIGHT).child(
                Padding::all(12.0).unwrap().child(panel(
                    bg_color(0.16, 0.19, 0.25),
                    8.0,
                    Padding::all(8.0)
                        .unwrap()
                        .child(TextLabel::new("Config reloaded")),
                )),
            ),
        );
        Stack::new()
            .push_child(
                Column::new()
                    .push_child(header)
                    .push_child(Expanded::new().child(panes))
                    .push_child(footer),
            )
            .push_child(notice)
            .build(cx)
    }
}

fn make_pane(index: usize) -> DecoratedBox {
    let mut col = Column::new().push_child(panel(
        bg_color(0.13, 0.15, 0.20),
        0.0,
        Padding::all(4.0).unwrap().child(
            Row::new()
                .push_child(TextLabel::new(format!("Pane {index} - pwsh")))
                .push_child(Button::text("x")),
        ),
    ));
    for line in 0..8 {
        col = col.push_child(
            Padding::all(2.0)
                .unwrap()
                .child(TextLabel::new(format!("pane {index} line {line}: ready"))),
        );
    }
    panel(bg_color(0.08, 0.09, 0.12), 4.0, col)
}

// ── 2. Tab Rail ──────────────────────────────────────────────────────────────

#[derive(Clone)]
struct TabRailRoot {
    active: Signal<usize>,
}

#[derive(Clone)]
struct TabRowItem {
    index: usize,
    active: Signal<usize>,
}

impl Component for TabRowItem {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.active);
        let selected = *self.active.read() % 24 == self.index;
        Button::text(format!("Tab {} - workspace", self.index))
            .selected(selected)
            .build(cx)
    }
}

impl Component for TabRailRoot {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut col = Column::new();
        for group in 0..4 {
            col = col.push_child(panel(
                bg_color(0.12, 0.14, 0.18),
                4.0,
                Padding::all(4.0)
                    .unwrap()
                    .child(TextLabel::new(format!("Group {group}"))),
            ));
            for offset in 0..6 {
                let index = group * 6 + offset;
                col = col.push_child(
                    Padding::new(Insets {
                        top: 2.0,
                        bottom: 2.0,
                        left: 6.0,
                        right: 6.0,
                    })
                    .unwrap()
                    .child(TabRowItem {
                        index,
                        active: self.active.clone(),
                    }),
                );
            }
        }
        panel(
            bg_color(0.09, 0.10, 0.14),
            0.0,
            ScrollView::new().child(col),
        )
        .build(cx)
    }
}

// ── 3. Command Palette ───────────────────────────────────────────────────────

#[derive(Clone)]
struct CommandPaletteRoot {
    active: Signal<usize>,
}

#[derive(Clone)]
struct PaletteHighlightRow {
    index: usize,
    active: Signal<usize>,
}

impl Component for PaletteHighlightRow {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.active);
        let selected = *self.active.read() % 32 == self.index;
        panel(
            if selected {
                bg_color(0.18, 0.28, 0.44)
            } else {
                bg_color(0.11, 0.13, 0.17)
            },
            4.0,
            Padding::all(4.0).unwrap().child(
                Row::new()
                    .push_child(TextLabel::new(format!("app.command-{}", self.index)))
                    .push_child(TextLabel::new("Ctrl+Shift+P")),
            ),
        )
        .build(cx)
    }
}

impl Component for CommandPaletteRoot {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut rows = Column::new();
        for index in 0..32 {
            rows = rows.push_child(PaletteHighlightRow {
                index,
                active: self.active.clone(),
            });
        }
        panel(
            bg_color(0.10, 0.12, 0.16),
            10.0,
            Column::new()
                .push_child(
                    Padding::all(8.0).unwrap().child(panel(
                        bg_color(0.07, 0.08, 0.11),
                        6.0,
                        Padding::all(6.0)
                            .unwrap()
                            .child(TextLabel::new("Filter commands...")),
                    )),
                )
                .push_child(Expanded::new().child(ScrollView::new().child(rows))),
        )
        .build(cx)
    }
}

// ── 4. Dense Form / List ─────────────────────────────────────────────────────

#[derive(Clone)]
struct DenseFormListRoot {
    active: Signal<usize>,
}

#[derive(Clone)]
struct FormRowValue {
    index: usize,
    active: Signal<usize>,
}

impl Component for FormRowValue {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(&self.active);
        let value = if self.index == 0 {
            *self.active.read()
        } else {
            self.index
        };
        TextLabel::new(format!("val={value}")).build(cx)
    }
}

impl Component for DenseFormListRoot {
    fn build(&self, cx: &mut BuildCx) -> View {
        let mut keyed_rows = Column::new();
        for index in 0..30 {
            let row = panel(
                bg_color(0.11, 0.13, 0.17),
                4.0,
                Padding::all(4.0).unwrap().child(
                    Row::new()
                        .push_child(TextLabel::new(format!("setting.key.{index}")))
                        .push_child(FormRowValue {
                            index,
                            active: self.active.clone(),
                        })
                        .push_child(Button::text("Edit")),
                ),
            );
            keyed_rows = keyed_rows.push_child(row.keyed(format!("row-{index}")));
        }

        let mut unkeyed_rows = Column::new();
        for index in 0..30 {
            let row = Padding::all(3.0).unwrap().child(
                Row::new()
                    .push_child(TextLabel::new(format!("Item {index}")))
                    .push_child(TextLabel::new("Enabled"))
                    .push_child(Button::text("Toggle")),
            );
            unkeyed_rows = unkeyed_rows.push_child(row);
        }

        ScrollView::new()
            .child(
                Column::new()
                    .push_child(keyed_rows)
                    .push_child(unkeyed_rows),
            )
            .build(cx)
    }
}

// ── 5. Workspace Chrome + External Terminal Surface ──────────────────────────

#[derive(Clone)]
struct WorkspaceExternalRoot {
    active: Signal<usize>,
    dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Component for WorkspaceExternalRoot {
    fn build(&self, cx: &mut BuildCx) -> View {
        let dirty_flag = std::sync::Arc::clone(&self.dirty);
        let schedule: std::sync::Arc<harbor_widget::scene::primitive::ExternalScheduleFn> =
            std::sync::Arc::new(move |_id, _now| {
                let redraw_now = dirty_flag.swap(false, std::sync::atomic::Ordering::Relaxed);
                harbor_widget::scene::primitive::ExternalScheduleDemand {
                    redraw_now,
                    deadline: None,
                    ordinary_present_eligible: true,
                }
            });
        let ime: std::sync::Arc<harbor_widget::scene::primitive::ExternalImeFn> =
            std::sync::Arc::new(|_rect, _viewport| None);
        let terminal = harbor_widget::ExternalSurface::new(1001)
            .schedule_with(schedule)
            .ime_with(ime);
        let header = panel(
            bg_color(0.11, 0.13, 0.17),
            0.0,
            Padding::all(4.0).unwrap().child(
                Row::new()
                    .push_child(Button::icon(LucideIcon::Plus, "New Tab"))
                    .push_child(Button::text("Split H"))
                    .push_child(Button::text("Split V"))
                    .push_child(Button::text("Palette")),
            ),
        );
        let panes = Column::new()
            .push_child(
                Expanded::new().child(
                    Row::new()
                        .push_child(Expanded::new().child(terminal))
                        .push_child(
                            SizedBox::new(Size::new(2.0, 400.0))
                                .unwrap()
                                .background(bg_color(0.2, 0.22, 0.28))
                                .unwrap(),
                        )
                        .push_child(Expanded::new().child(make_pane(1))),
                ),
            )
            .push_child(
                SizedBox::new(Size::new(1400.0, 2.0))
                    .unwrap()
                    .background(bg_color(0.2, 0.22, 0.28))
                    .unwrap(),
            )
            .push_child(
                Expanded::new().child(
                    Row::new()
                        .push_child(Expanded::new().child(make_pane(2)))
                        .push_child(
                            SizedBox::new(Size::new(2.0, 400.0))
                                .unwrap()
                                .background(bg_color(0.2, 0.22, 0.28))
                                .unwrap(),
                        )
                        .push_child(Expanded::new().child(make_pane(3))),
                ),
            );
        let footer = panel(
            bg_color(0.10, 0.12, 0.16),
            0.0,
            Padding::new(Insets {
                top: 4.0,
                bottom: 4.0,
                left: 8.0,
                right: 8.0,
            })
            .unwrap()
            .child(
                Row::new()
                    .push_child(PaneStatusCounter {
                        active: self.active.clone(),
                    })
                    .push_child(TextLabel::new("UTF-8 | CRLF | pwsh")),
            ),
        );
        let notice = Portal::new().child(
            Align::new(Alignment2D::BOTTOM_RIGHT).child(
                Padding::all(12.0).unwrap().child(panel(
                    bg_color(0.16, 0.19, 0.25),
                    8.0,
                    Padding::all(8.0)
                        .unwrap()
                        .child(TextLabel::new("Config reloaded")),
                )),
            ),
        );
        Stack::new()
            .push_child(
                Column::new()
                    .push_child(header)
                    .push_child(Expanded::new().child(panes))
                    .push_child(footer),
            )
            .push_child(notice)
            .build(cx)
    }
}

pub struct ExternalBenchHarness {
    pub runtime: Runtime,
    pub dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ExternalBenchHarness {
    pub fn new() -> Self {
        let signal = Signal::new(0usize);
        let dirty = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(1440, 900, 1.0));
        runtime.set_root(WorkspaceExternalRoot {
            active: signal,
            dirty: std::sync::Arc::clone(&dirty),
        });
        runtime.update(Instant::now());
        Self { runtime, dirty }
    }

    pub fn mark_external_dirty(&self) {
        self.dirty.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Default for ExternalBenchHarness {
    fn default() -> Self {
        Self::new()
    }
}
