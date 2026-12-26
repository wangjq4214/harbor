//! Permanent interactive Liquid Glass widget sandbox (`harbor-widget`).
//!
//! Run with:
//! `cargo run -p harbor-widget --features winit --example glass_gallery`
//!
//! Organized into modular sections (`GallerySection`) so engine and control tickets
//! (T0001–T0006, T0009) can register independent showcases without rewriting earlier sections.

use harbor_widget::input::event::PointerPhase;
use harbor_widget::prelude::*;
use harbor_widget::winit::{
    GpuWake, GpuWakeEvent, HostInitContext, WinitWindowHost, WinitWindowHostBuilder,
};
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GallerySection {
    Optics,
    GroupAndBlur,
    AutoTone,
    TransformAndLens,
}

impl GallerySection {
    const ALL: &'static [Self] = &[
        Self::Optics,
        Self::GroupAndBlur,
        Self::AutoTone,
        Self::TransformAndLens,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Optics => "Optics",
            Self::GroupAndBlur => "Group & ProgressiveBlur",
            Self::AutoTone => "Auto Tone",
            Self::TransformAndLens => "Transform & Lens",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackdropKind {
    ColorfulMesh,
    HighContrastStripes,
    TerminalGrid,
}

impl BackdropKind {
    const fn label(self) -> &'static str {
        match self {
            Self::ColorfulMesh => "Colorful Mesh",
            Self::HighContrastStripes => "High-Contrast Stripes",
            Self::TerminalGrid => "Terminal Grid",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppearanceMode {
    Dark,
    Light,
    HighContrast,
}

impl AppearanceMode {
    const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::HighContrast => "HighContrast",
        }
    }

    const fn is_dark(self) -> bool {
        !matches!(self, Self::Light)
    }

    const fn forces_opaque(self) -> bool {
        matches!(self, Self::HighContrast)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GalleryState {
    section: GallerySection,
    backdrop: BackdropKind,
    appearance: AppearanceMode,
    reduced_transparency: bool,
    reduced_motion: bool,
    pointer_pos: Point,
    pointer_active: bool,
    melt: f32,
    soft: f32,
    prog_edge: f32,
    auto_tone_bright_backdrop: bool,
    transform_preset: u8,
    lens_segment: usize,
    lens_fringe_enabled: bool,
}

impl Default for GalleryState {
    fn default() -> Self {
        Self {
            section: GallerySection::Optics,
            backdrop: BackdropKind::ColorfulMesh,
            appearance: AppearanceMode::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            pointer_pos: Point::new(360.0, 260.0),
            pointer_active: false,
            melt: 16.0,
            soft: 0.0,
            prog_edge: 44.0,
            auto_tone_bright_backdrop: false,
            transform_preset: 0,
            lens_segment: 1,
            lens_fringe_enabled: true,
        }
    }
}

#[derive(Clone, Default)]
struct GlassGalleryApp;

impl Component for GlassGalleryApp {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(GalleryState::default);
        let cur = *state.read();
        let opaque = cur.reduced_transparency || cur.appearance.forces_opaque();
        let dark = cur.appearance.is_dark();

        let mut theme = Theme::default();
        theme.reduced_motion = cur.reduced_motion;

        let fg = if dark {
            Color::from_srgb_u8(245, 247, 252, 255)
        } else {
            Color::from_srgb_u8(20, 24, 34, 255)
        };
        let muted = if dark {
            Color::from_srgb_u8(190, 198, 214, 235)
        } else {
            Color::from_srgb_u8(62, 70, 88, 235)
        };

        let scroll_ctrl = cx.use_state(ScrollController::new);
        let controls_bar = build_controls_bar(state.clone(), cur, fg);
        let section_body = match cur.section {
            GallerySection::Optics => build_optics_section(cur, opaque, dark, fg, muted),
            GallerySection::GroupAndBlur => build_group_and_blur_section(
                state.clone(),
                scroll_ctrl.read().clone(),
                cur,
                opaque,
                dark,
                fg,
                muted,
            ),
            GallerySection::AutoTone => {
                build_auto_tone_section(state.clone(), cur, opaque, dark, fg, muted)
            }
            GallerySection::TransformAndLens => {
                build_transform_and_lens_section(state.clone(), cur, opaque, dark, fg, muted)
            }
        };

        let state_move = state;
        let interactive_canvas = PointerListener::new()
            .on_pointer(move |event, _rect, _ctx| {
                let mut next = *state_move.read();
                match event.phase {
                    PointerPhase::Move | PointerPhase::Down | PointerPhase::Up => {
                        next.pointer_pos = event.position;
                        next.pointer_active = true;
                        state_move.set(next);
                    }
                    PointerPhase::Cancel => {
                        next.pointer_active = false;
                        state_move.set(next);
                    }
                    PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. } => {}
                }
                EventHandled::Ignored
            })
            .child(
                Stack::new()
                    .push_child(build_backdrop(cur.backdrop, dark))
                    .push_child(
                        Padding::all(20.0).unwrap().child(
                            Column::new()
                                .gap(16.0)
                                .unwrap()
                                .push_child(controls_bar)
                                .push_child(section_body),
                        ),
                    ),
            );

        ThemeProvider::new(theme)
            .unwrap()
            .child(interactive_canvas)
            .build(cx)
    }
}

fn build_controls_bar(state: Signal<GalleryState>, cur: GalleryState, fg: Color) -> View {
    let mut header_row = Row::new().gap(8.0).unwrap().push_child(
        TextLabel::new("Harbor Liquid Glass Gallery")
            .foreground(fg)
            .unwrap(),
    );
    for &sec in GallerySection::ALL {
        let label = if cur.section == sec {
            format!("[{}]", sec.label())
        } else {
            sec.label().to_string()
        };
        let st = state.clone();
        header_row = header_row.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.section = sec;
            st.set(next);
        }));
    }

    let mut toggles_row = Row::new().gap(8.0).unwrap();
    for bg in [
        BackdropKind::ColorfulMesh,
        BackdropKind::HighContrastStripes,
        BackdropKind::TerminalGrid,
    ] {
        let label = if cur.backdrop == bg {
            format!("* {}", bg.label())
        } else {
            bg.label().to_string()
        };
        let st = state.clone();
        toggles_row = toggles_row.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.backdrop = bg;
            st.set(next);
        }));
    }
    for mode in [
        AppearanceMode::Dark,
        AppearanceMode::Light,
        AppearanceMode::HighContrast,
    ] {
        let label = if cur.appearance == mode {
            format!("* {}", mode.label())
        } else {
            mode.label().to_string()
        };
        let st = state.clone();
        toggles_row = toggles_row.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.appearance = mode;
            st.set(next);
        }));
    }

    let rt_label = if cur.reduced_transparency {
        "Reduced Transparency: ON"
    } else {
        "Reduced Transparency: OFF"
    };
    let rm_label = if cur.reduced_motion {
        "Reduced Motion: ON"
    } else {
        "Reduced Motion: OFF"
    };
    let st_rt = state.clone();
    let st_rm = state;
    toggles_row = toggles_row
        .push_child(Button::text(rt_label).on_click(move |_| {
            let mut next = *st_rt.read();
            next.reduced_transparency = !next.reduced_transparency;
            st_rt.set(next);
        }))
        .push_child(Button::text(rm_label).on_click(move |_| {
            let mut next = *st_rm.read();
            next.reduced_motion = !next.reduced_motion;
            st_rm.set(next);
        }));

    let bar_bg = if cur.appearance.is_dark() {
        Color::from_srgb_u8(16, 20, 28, 224)
    } else {
        Color::from_srgb_u8(244, 247, 252, 232)
    };
    let bar_border = if cur.appearance.is_dark() {
        Color::from_srgb_u8(255, 255, 255, 36)
    } else {
        Color::from_srgb_u8(20, 28, 44, 36)
    };

    DecoratedBox::new(
        BoxDecoration::new()
            .try_paint(Paint::Solid(bar_bg))
            .unwrap()
            .border(Border::all(bar_border, 1.0).unwrap())
            .border_radius(BorderRadius::all(14.0).unwrap()),
    )
    .child(
        Padding::all(12.0).unwrap().child(
            Column::new()
                .gap(10.0)
                .unwrap()
                .push_child(header_row)
                .push_child(toggles_row),
        ),
    )
    .into_child_view()
}

fn build_backdrop(kind: BackdropKind, dark: bool) -> View {
    match kind {
        BackdropKind::ColorfulMesh => {
            let gradient = if dark {
                LinearGradient::new(
                    Point::new(0.0, 0.0),
                    Point::new(1.0, 1.0),
                    &[
                        GradientStop::new(0.0, Color::from_srgb_u8(14, 22, 48, 255)),
                        GradientStop::new(0.35, Color::from_srgb_u8(88, 28, 135, 255)),
                        GradientStop::new(0.7, Color::from_srgb_u8(14, 116, 144, 255)),
                        GradientStop::new(1.0, Color::from_srgb_u8(217, 119, 6, 255)),
                    ],
                )
                .unwrap()
            } else {
                LinearGradient::new(
                    Point::new(0.0, 0.0),
                    Point::new(1.0, 1.0),
                    &[
                        GradientStop::new(0.0, Color::from_srgb_u8(219, 234, 254, 255)),
                        GradientStop::new(0.35, Color::from_srgb_u8(243, 232, 255, 255)),
                        GradientStop::new(0.7, Color::from_srgb_u8(207, 250, 254, 255)),
                        GradientStop::new(1.0, Color::from_srgb_u8(254, 243, 199, 255)),
                    ],
                )
                .unwrap()
            };
            let orb = |top: f32, left: f32, side: f32, color: Color| {
                Padding::trbl(top, 0.0, 0.0, left).unwrap().child(
                    DecoratedBox::new(
                        BoxDecoration::new()
                            .try_paint(Paint::Solid(color))
                            .unwrap()
                            .border_radius(BorderRadius::all(side * 0.5).unwrap()),
                    )
                    .child(SizedBox::new(Size::new(side, side)).unwrap()),
                )
            };
            Stack::new()
                .push_child(
                    DecoratedBox::new(BoxDecoration::new().try_paint(gradient.into()).unwrap())
                        .child(SizedBox::new(Size::new(1600.0, 1000.0)).unwrap()),
                )
                .push_child(orb(
                    130.0,
                    110.0,
                    240.0,
                    Color::from_srgb_u8(236, 72, 153, 210),
                ))
                .push_child(orb(
                    220.0,
                    480.0,
                    260.0,
                    Color::from_srgb_u8(34, 211, 238, 200),
                ))
                .push_child(orb(
                    340.0,
                    820.0,
                    220.0,
                    Color::from_srgb_u8(250, 204, 21, 190),
                ))
                .into_child_view()
        }
        BackdropKind::HighContrastStripes => {
            let colors = [
                Color::from_srgb_u8(239, 68, 68, 255),
                Color::from_srgb_u8(249, 115, 22, 255),
                Color::from_srgb_u8(234, 179, 8, 255),
                Color::from_srgb_u8(34, 197, 94, 255),
                Color::from_srgb_u8(6, 182, 212, 255),
                Color::from_srgb_u8(59, 130, 246, 255),
                Color::from_srgb_u8(168, 85, 247, 255),
                Color::from_srgb_u8(15, 23, 42, 255),
                Color::from_srgb_u8(248, 250, 252, 255),
            ];
            let mut row = Row::new();
            for i in 0..18 {
                let c = colors[i % colors.len()];
                row = row.push_child(
                    SizedBox::new(Size::new(72.0, 1000.0))
                        .unwrap()
                        .background(c)
                        .unwrap(),
                );
            }
            row.into_child_view()
        }
        BackdropKind::TerminalGrid => {
            let bg = if dark {
                Color::from_srgb_u8(12, 15, 22, 255)
            } else {
                Color::from_srgb_u8(246, 248, 251, 255)
            };
            let code_fg = if dark {
                Color::from_srgb_u8(125, 211, 252, 255)
            } else {
                Color::from_srgb_u8(3, 105, 161, 255)
            };
            let accent = if dark {
                Color::from_srgb_u8(134, 239, 172, 255)
            } else {
                Color::from_srgb_u8(21, 128, 61, 255)
            };
            let mut col = Column::new().gap(8.0).unwrap();
            for i in 0..26 {
                let color = if i % 2 == 0 { code_fg } else { accent };
                col = col.push_child(
                    TextLabel::new(format!(
                        "{i:02}  fn glass_optics(lod: f32) -> vec4<f32> {{ /* 13-tap pyramid + squircle SDF */ }}"
                    ))
                    .foreground(color)
                    .unwrap(),
                );
            }
            DecoratedBox::new(BoxDecoration::new().try_paint(Paint::Solid(bg)).unwrap())
                .child(Padding::all(24.0).unwrap().child(col))
                .into_child_view()
        }
    }
}

fn glass_card(
    title: &str,
    subtitle: &str,
    size: Size,
    radius_dp: f32,
    spec: GlassSpec,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
) -> View {
    let radius = BorderRadius::all(radius_dp).unwrap();
    let content = Padding::all(18.0).unwrap().child(
        Column::new()
            .gap(8.0)
            .unwrap()
            .push_child(TextLabel::new(title).foreground(fg).unwrap())
            .push_child(TextLabel::new(subtitle).wrap().foreground(muted).unwrap()),
    );

    if opaque {
        let solid_bg = if dark {
            Color::from_srgb_u8(28, 33, 44, 255)
        } else {
            Color::from_srgb_u8(242, 245, 250, 255)
        };
        let border_color = if dark {
            Color::from_srgb_u8(245, 247, 252, 210)
        } else {
            Color::from_srgb_u8(15, 23, 42, 210)
        };
        return DecoratedBox::new(
            BoxDecoration::new()
                .try_paint(Paint::Solid(solid_bg))
                .unwrap()
                .border(Border::all(border_color, 1.5).unwrap())
                .border_radius(radius),
        )
        .child(SizedBox::new(size).unwrap().child(content))
        .into_child_view();
    }

    BackdropFilter::glass(spec)
        .border_radius(radius)
        .child(SizedBox::new(size).unwrap().child(content))
        .into_child_view()
}

fn build_optics_section(
    cur: GalleryState,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
) -> View {
    let glow = if cur.pointer_active && !cur.reduced_motion {
        GlassGlow::new(cur.pointer_pos, 0.85).unwrap_or(GlassGlow::NONE)
    } else {
        GlassGlow::NONE
    };

    let regular_card = glass_card(
        "Regular Glass (Large Panel)",
        "13-tap Mipmap pyramid, Squircle corners, dual-ray refraction, edge bleed, vivid rim & shadow",
        Size::new(340.0, 190.0),
        26.0,
        GlassSpec::regular(dark).glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    let clear_card = glass_card(
        "Clear Glass (High Clarity)",
        "Lighter depth blur, crisper dual-ray refraction + ovalization, interactive pointer glow",
        Size::new(340.0, 190.0),
        26.0,
        GlassSpec::clear(dark).glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    let tinted_card = glass_card(
        "Tinted Regular Glass",
        "Luminance-adaptive 3x4 tint_matrix over colorful backdrops",
        Size::new(280.0, 190.0),
        24.0,
        GlassSpec::regular(dark)
            .tint(Some(Color::from_srgb_u8(56, 189, 248, 86)))
            .glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    let lens_chip = glass_card(
        "Lens",
        "High ovalization dome",
        Size::new(170.0, 74.0),
        20.0,
        GlassSpec::new(GlassMaterial::Lens, dark).glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    let knob_chip = glass_card(
        "Knob",
        "Tactile handle optics",
        Size::new(170.0, 74.0),
        20.0,
        GlassSpec::new(GlassMaterial::Knob, dark).glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    let thumb_chip = glass_card(
        "Thumb",
        "Compact pill optics",
        Size::new(170.0, 74.0),
        20.0,
        GlassSpec::new(GlassMaterial::Thumb, dark).glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    let small_regular = glass_card(
        "Small Regular (64dp)",
        "Size-interpolated optics",
        Size::new(220.0, 64.0),
        18.0,
        GlassSpec::regular(dark).glow(glow),
        opaque,
        dark,
        fg,
        muted,
    );

    Column::new()
        .gap(22.0)
        .unwrap()
        .push_child(
            Row::new()
                .gap(22.0)
                .unwrap()
                .push_child(regular_card)
                .push_child(clear_card)
                .push_child(tinted_card),
        )
        .push_child(
            Row::new()
                .gap(20.0)
                .unwrap()
                .push_child(lens_chip)
                .push_child(knob_chip)
                .push_child(thumb_chip)
                .push_child(small_regular),
        )
        .into_child_view()
}

fn build_group_and_blur_section(
    state: Signal<GalleryState>,
    scroll_ctrl: ScrollController,
    cur: GalleryState,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
) -> View {
    let glow = if cur.pointer_active && !cur.reduced_motion {
        GlassGlow::new(cur.pointer_pos, 0.75).unwrap_or(GlassGlow::NONE)
    } else {
        GlassGlow::NONE
    };
    let group_spec = GlassSpec::regular(dark).glow(glow);

    // Parameter presets for live melt, soft, and progressive blur band tuning.
    let mut param_row = Row::new()
        .gap(8.0)
        .unwrap()
        .push_child(TextLabel::new("Melt:").foreground(fg).unwrap());
    for m in [0.0f32, 10.0, 16.0, 24.0] {
        let label = if (cur.melt - m).abs() < 0.1 {
            format!("[{m:.0}dp]")
        } else {
            format!("{m:.0}dp")
        };
        let st = state.clone();
        param_row = param_row.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.melt = m;
            st.set(next);
        }));
    }
    param_row = param_row.push_child(TextLabel::new("  Soft:").foreground(fg).unwrap());
    for s in [0.0f32, 4.0, 10.0] {
        let label = if (cur.soft - s).abs() < 0.1 {
            format!("[{s:.0}dp]")
        } else {
            format!("{s:.0}dp")
        };
        let st = state.clone();
        param_row = param_row.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.soft = s;
            st.set(next);
        }));
    }
    param_row = param_row.push_child(TextLabel::new("  Edge Band:").foreground(fg).unwrap());
    for e in [0.0f32, 28.0, 44.0, 64.0] {
        let label = if (cur.prog_edge - e).abs() < 0.1 {
            format!("[{e:.0}dp]")
        } else {
            format!("{e:.0}dp")
        };
        let st = state.clone();
        param_row = param_row.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.prog_edge = e;
            st.set(next);
        }));
    }

    // 1. Adjacent pills inside a GlassGroup demonstrating smooth-union melting.
    let pill = |label: &str, w: f32| {
        glass_card(
            label,
            "",
            Size::new(w, 54.0),
            27.0,
            group_spec,
            opaque,
            dark,
            fg,
            muted,
        )
    };
    let melted_cluster: View = {
        let row = Row::new()
            .gap(8.0)
            .unwrap()
            .push_child(pill("New Tab", 118.0))
            .push_child(pill("Profiles", 118.0))
            .push_child(pill("Split", 96.0))
            .push_child(pill("Search", 104.0));
        if opaque {
            row.into_child_view()
        } else {
            GlassGroup::new(group_spec)
                .melt(cur.melt)
                .unwrap()
                .soft(cur.soft)
                .unwrap()
                .child(row)
                .into_child_view()
        }
    };

    // 2. Overlapping shapes demonstrating Clark `soft` morph blending.
    let overlapping_morph: View = {
        let pair = Stack::new()
            .push_child(glass_card(
                "Trigger",
                "Base pill",
                Size::new(130.0, 60.0),
                24.0,
                group_spec,
                opaque,
                dark,
                fg,
                muted,
            ))
            .push_child(
                Padding::trbl(22.0, 0.0, 0.0, 96.0)
                    .unwrap()
                    .child(glass_card(
                        "Morph Panel",
                        "Overlapping SDF with Clark soft",
                        Size::new(220.0, 96.0),
                        24.0,
                        group_spec,
                        opaque,
                        dark,
                        fg,
                        muted,
                    )),
            );
        if opaque {
            pair.into_child_view()
        } else {
            GlassGroup::new(group_spec)
                .melt(cur.melt.max(8.0))
                .unwrap()
                .soft(cur.soft.max(4.0))
                .unwrap()
                .child(pair)
                .into_child_view()
        }
    };

    // 3. ScrollView wrapped in 5-band directional ProgressiveBlur (top & bottom fade, sharp middle).
    let mut list_col = Column::new().gap(8.0).unwrap();
    for i in 1..=18 {
        let row_bg = if dark {
            Color::from_srgb_u8(255, 255, 255, if i % 2 == 0 { 22 } else { 14 })
        } else {
            Color::from_srgb_u8(15, 23, 42, if i % 2 == 0 { 22 } else { 12 })
        };
        list_col = list_col.push_child(
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(row_bg))
                    .unwrap()
                    .border_radius(BorderRadius::all(10.0).unwrap()),
            )
            .child(
                Padding::symmetric(14.0, 10.0).unwrap().child(
                    TextLabel::new(format!(
                        "Session #{i:02}  —  Scroll to inspect 5-band ProgressiveBlur edges"
                    ))
                    .foreground(fg)
                    .unwrap(),
                ),
            ),
        );
    }

    let scroll_list = SizedBox::new(Size::new(460.0, 230.0)).unwrap().child(
        ScrollView::new()
            .controller(scroll_ctrl)
            .child(Padding::all(12.0).unwrap().child(list_col)),
    );
    let blurred_list: View = if opaque {
        DecoratedBox::new(
            BoxDecoration::new()
                .try_paint(Paint::Solid(if dark {
                    Color::from_srgb_u8(28, 33, 44, 255)
                } else {
                    Color::from_srgb_u8(242, 245, 250, 255)
                }))
                .unwrap()
                .border_radius(BorderRadius::all(20.0).unwrap()),
        )
        .child(scroll_list)
        .into_child_view()
    } else {
        BackdropFilter::glass(GlassSpec::regular(dark))
            .border_radius(BorderRadius::all(20.0).unwrap())
            .child(
                ProgressiveBlur::vertical(cur.prog_edge, cur.prog_edge)
                    .unwrap()
                    .border_radius(BorderRadius::all(20.0).unwrap())
                    .child(scroll_list),
            )
            .into_child_view()
    };

    Column::new()
        .gap(18.0)
        .unwrap()
        .push_child(param_row)
        .push_child(
            Row::new()
                .gap(28.0)
                .unwrap()
                .push_child(
                    Column::new()
                        .gap(16.0)
                        .unwrap()
                        .push_child(
                            TextLabel::new("GlassGroup Smooth-Union Melt (Adjacent Controls)")
                                .foreground(fg)
                                .unwrap(),
                        )
                        .push_child(melted_cluster)
                        .push_child(
                            TextLabel::new("GlassGroup Clark Soft Blend (Overlapping Shapes)")
                                .foreground(fg)
                                .unwrap(),
                        )
                        .push_child(overlapping_morph),
                )
                .push_child(
                    Column::new()
                        .gap(10.0)
                        .unwrap()
                        .push_child(
                            TextLabel::new("5-Band Directional ProgressiveBlur (Scrollable List)")
                                .foreground(fg)
                                .unwrap(),
                        )
                        .push_child(blurred_list),
                ),
        )
        .into_child_view()
}

#[derive(Clone, Copy)]
struct AutoToneAdaptiveLabel {
    title: &'static str,
    fallback_dark: bool,
}

impl Component for AutoToneAdaptiveLabel {
    fn build(&self, cx: &mut BuildCx) -> View {
        let tone = cx
            .glass_tone()
            .unwrap_or_else(|| GlassTone::from_dark(self.fallback_dark));
        let (ink, sub_ink, tone_name) = match tone {
            GlassTone::Dark => (
                Color::from_srgb_u8(246, 249, 255, 255),
                Color::from_srgb_u8(205, 214, 232, 235),
                "GlassTone::Dark (light ink)",
            ),
            GlassTone::Light => (
                Color::from_srgb_u8(16, 20, 30, 255),
                Color::from_srgb_u8(54, 62, 80, 235),
                "GlassTone::Light (dark ink)",
            ),
        };
        Padding::symmetric(18.0, 10.0)
            .unwrap()
            .child(
                Column::new()
                    .gap(2.0)
                    .unwrap()
                    .push_child(TextLabel::new(self.title).foreground(ink).unwrap())
                    .push_child(TextLabel::new(tone_name).foreground(sub_ink).unwrap()),
            )
            .build(cx)
    }
}

fn build_auto_tone_badge(
    title: &'static str,
    spec: GlassSpec,
    opaque: bool,
    dark: bool,
    size: Size,
) -> View {
    let content = View::deferred(AutoToneAdaptiveLabel {
        title,
        fallback_dark: dark,
    });
    if opaque {
        SizedBox::new(size)
            .unwrap()
            .child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(if dark {
                            Color::from_srgb_u8(32, 37, 48, 255)
                        } else {
                            Color::from_srgb_u8(236, 240, 248, 255)
                        }))
                        .unwrap()
                        .border_radius(BorderRadius::all(22.0).unwrap()),
                )
                .child(content),
            )
            .into_child_view()
    } else {
        SizedBox::new(size)
            .unwrap()
            .child(
                BackdropFilter::glass(spec)
                    .border_radius(BorderRadius::all(22.0).unwrap())
                    .child(content),
            )
            .into_child_view()
    }
}

fn build_auto_tone_section(
    state: Signal<GalleryState>,
    cur: GalleryState,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
) -> View {
    let toggle_label = if cur.auto_tone_bright_backdrop {
        "Backdrop: Bright (Click to Switch to Dark)"
    } else {
        "Backdrop: Dark (Click to Switch to Bright)"
    };
    let st = state;
    let controls = Row::new()
        .gap(12.0)
        .unwrap()
        .push_child(Button::text(toggle_label).on_click(move |_| {
            let mut next = *st.read();
            next.auto_tone_bright_backdrop = !next.auto_tone_bright_backdrop;
            st.set(next);
        }))
        .push_child(
            TextLabel::new(if cur.reduced_motion {
                "Reduced Motion ON: tone snaps immediately"
            } else {
                "Smooth 0.3 s darkness transition + descendant BuildCx::glass_tone()"
            })
            .foreground(muted)
            .unwrap(),
        );

    let auto_spec = GlassSpec::regular(dark).auto_tone();
    let live_bg = if cur.auto_tone_bright_backdrop {
        Color::from_srgb_u8(248, 250, 255, 255)
    } else {
        Color::from_srgb_u8(12, 15, 24, 255)
    };
    let live_card = SizedBox::new(Size::new(360.0, 140.0)).unwrap().child(
        Stack::new()
            .push_child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(live_bg))
                        .unwrap()
                        .border_radius(BorderRadius::all(20.0).unwrap()),
                )
                .child(SizedBox::new(Size::new(360.0, 140.0)).unwrap()),
            )
            .push_child(
                Padding::symmetric(50.0, 38.0)
                    .unwrap()
                    .child(build_auto_tone_badge(
                        "Live Auto Tone (64 dp)",
                        auto_spec,
                        opaque,
                        dark,
                        Size::new(260.0, 64.0),
                    )),
            ),
    );

    let dark_well = SizedBox::new(Size::new(280.0, 128.0)).unwrap().child(
        Stack::new()
            .push_child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(Color::from_srgb_u8(10, 12, 20, 255)))
                        .unwrap()
                        .border_radius(BorderRadius::all(20.0).unwrap()),
                )
                .child(SizedBox::new(Size::new(280.0, 128.0)).unwrap()),
            )
            .push_child(
                Padding::symmetric(20.0, 32.0)
                    .unwrap()
                    .child(build_auto_tone_badge(
                        "Over Dark Backdrop",
                        auto_spec,
                        opaque,
                        dark,
                        Size::new(240.0, 64.0),
                    )),
            ),
    );

    let bright_well = SizedBox::new(Size::new(280.0, 128.0)).unwrap().child(
        Stack::new()
            .push_child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(Color::from_srgb_u8(250, 252, 255, 255)))
                        .unwrap()
                        .border_radius(BorderRadius::all(20.0).unwrap()),
                )
                .child(SizedBox::new(Size::new(280.0, 128.0)).unwrap()),
            )
            .push_child(
                Padding::symmetric(20.0, 32.0)
                    .unwrap()
                    .child(build_auto_tone_badge(
                        "Over Bright Backdrop",
                        auto_spec,
                        opaque,
                        dark,
                        Size::new(240.0, 64.0),
                    )),
            ),
    );

    let tinted_spec = GlassSpec::regular(dark)
        .auto_tone()
        .tint(Some(Color::from_srgb(0.18, 0.48, 0.96, 0.35)));
    let ineligible_tinted = SizedBox::new(Size::new(280.0, 128.0)).unwrap().child(
        Stack::new()
            .push_child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(Color::from_srgb_u8(250, 252, 255, 255)))
                        .unwrap()
                        .border_radius(BorderRadius::all(20.0).unwrap()),
                )
                .child(SizedBox::new(Size::new(280.0, 128.0)).unwrap()),
            )
            .push_child(
                Padding::symmetric(20.0, 32.0)
                    .unwrap()
                    .child(build_auto_tone_badge(
                        "Tinted (Ineligible -> Base)",
                        tinted_spec,
                        opaque,
                        dark,
                        Size::new(240.0, 64.0),
                    )),
            ),
    );

    Column::new()
        .gap(18.0)
        .unwrap()
        .push_child(controls)
        .push_child(
            TextLabel::new("Interactive Auto Tone Surface (Toggle Backdrop Dark <-> Bright)")
                .foreground(fg)
                .unwrap(),
        )
        .push_child(live_card)
        .push_child(
            TextLabel::new("Side-by-Side Local Luminance Adaptation & Tinted Exclusion")
                .foreground(fg)
                .unwrap(),
        )
        .push_child(
            Row::new()
                .gap(20.0)
                .unwrap()
                .push_child(dark_well)
                .push_child(bright_well)
                .push_child(ineligible_tinted),
        )
        .into_child_view()
}

fn build_transform_and_lens_section(
    state: Signal<GalleryState>,
    cur: GalleryState,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
) -> View {
    let presets: &[(u8, &str, (f32, f32), (f32, f32))] = &[
        (0, "Identity (1.0x)", (1.0, 1.0), (0.0, 0.0)),
        (1, "Scale 1.12x", (1.12, 1.12), (0.0, 0.0)),
        (2, "Flex (1.16x, 0.94x)", (1.16, 0.94), (0.0, -4.0)),
        (3, "Translate (+18, -8)", (1.0, 1.0), (18.0, -8.0)),
    ];
    let mut transform_controls = Row::new().gap(8.0).unwrap();
    for &(idx, label, _, _) in presets {
        let text = if cur.transform_preset == idx {
            format!("[{label}]")
        } else {
            label.to_string()
        };
        let st = state.clone();
        transform_controls =
            transform_controls.push_child(Button::text(text).on_click(move |_| {
                let mut next = *st.read();
                next.transform_preset = idx;
                st.set(next);
            }));
    }

    let (_, active_label, (sx, sy), (tx, ty)) = presets
        .iter()
        .copied()
        .find(|p| p.0 == cur.transform_preset)
        .unwrap_or(presets[0]);

    let make_transform_card = |title: &'static str, subtitle: &str, tf: Transform| {
        let card_body = SizedBox::new(Size::new(260.0, 96.0)).unwrap().child(
            Padding::symmetric(18.0, 16.0).unwrap().child(
                Column::new()
                    .gap(6.0)
                    .unwrap()
                    .push_child(TextLabel::new(title).foreground(fg).unwrap())
                    .push_child(TextLabel::new(subtitle).foreground(muted).unwrap()),
            ),
        );
        let glass_card: View = if opaque {
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(if dark {
                        Color::from_srgb_u8(34, 39, 50, 255)
                    } else {
                        Color::from_srgb_u8(236, 240, 248, 255)
                    }))
                    .unwrap()
                    .border_radius(BorderRadius::all(22.0).unwrap()),
            )
            .child(card_body)
            .into_child_view()
        } else {
            BackdropFilter::glass(GlassSpec::regular(dark))
                .border_radius(BorderRadius::all(22.0).unwrap())
                .child(card_body)
                .into_child_view()
        };
        tf.child(glass_card)
    };

    let identity_card = make_transform_card(
        "Identity Transform (Fast Path)",
        "Pixel-exact resting glyphs & icons",
        Transform::identity(),
    );
    let active_transform = Transform::scale_xy(sx, sy)
        .unwrap()
        .with_translate(tx, ty)
        .unwrap();
    let transformed_card =
        make_transform_card("Layout-Neutral Transform", active_label, active_transform);

    let segments = ["Day", "Week", "Month", "Year"];
    let seg_w = 104.0f32;
    let seg_h = 46.0f32;
    let mut lens_controls = Row::new().gap(8.0).unwrap();
    for (i, &seg) in segments.iter().enumerate() {
        let label = if cur.lens_segment == i {
            format!("[Lens: {seg}]")
        } else {
            format!("Lens: {seg}")
        };
        let st = state.clone();
        lens_controls = lens_controls.push_child(Button::text(label).on_click(move |_| {
            let mut next = *st.read();
            next.lens_segment = i;
            st.set(next);
        }));
    }
    let st_fringe = state;
    lens_controls = lens_controls.push_child(
        Button::text(if cur.lens_fringe_enabled {
            "* 7-Tap RGB Fringe: ON"
        } else {
            "7-Tap RGB Fringe: OFF"
        })
        .on_click(move |_| {
            let mut next = *st_fringe.read();
            next.lens_fringe_enabled = !next.lens_fringe_enabled;
            st_fringe.set(next);
        }),
    );

    let mut labels_row = Row::new();
    for &seg in &segments {
        labels_row = labels_row.push_child(
            SizedBox::new(Size::new(seg_w, seg_h)).unwrap().child(
                Padding::symmetric(24.0, 14.0)
                    .unwrap()
                    .child(TextLabel::new(seg).foreground(fg).unwrap()),
            ),
        );
    }

    let lens_offset_x = (cur.lens_segment.min(segments.len() - 1) as f32) * seg_w;
    let mut lens_content = LensContentSpec::default();
    if !cur.lens_fringe_enabled {
        lens_content.fringe = 0.0;
    }
    let lens_spec = GlassSpec::lens(dark).lens_content(Some(lens_content));
    let lifted_lens: View = if opaque {
        Padding::trbl(0.0, 0.0, 0.0, lens_offset_x)
            .unwrap()
            .child(
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(Color::from_srgb_u8(90, 140, 255, 80)))
                        .unwrap()
                        .border_radius(BorderRadius::all(22.0).unwrap()),
                )
                .child(SizedBox::new(Size::new(seg_w, seg_h)).unwrap()),
            )
            .into_child_view()
    } else {
        Padding::trbl(0.0, 0.0, 0.0, lens_offset_x)
            .unwrap()
            .child(
                Transform::scale_xy(1.06, 1.12).unwrap().child(
                    BackdropFilter::glass(lens_spec)
                        .border_radius(BorderRadius::all(22.0).unwrap())
                        .child(SizedBox::new(Size::new(seg_w, seg_h)).unwrap()),
                ),
            )
            .into_child_view()
    };

    let track_w = seg_w * segments.len() as f32;
    let track_bg = DecoratedBox::new(
        BoxDecoration::new()
            .try_paint(Paint::Solid(if dark {
                Color::from_srgb_u8(24, 28, 38, 170)
            } else {
                Color::from_srgb_u8(230, 236, 246, 190)
            }))
            .unwrap()
            .border_radius(BorderRadius::all(24.0).unwrap()),
    )
    .child(SizedBox::new(Size::new(track_w, seg_h)).unwrap());

    let lens_demo = Stack::new().push_child(track_bg).push_child(
        LensContentCapture::new()
            .child(Stack::new().push_child(labels_row).push_child(lifted_lens)),
    );

    Column::new()
        .gap(18.0)
        .unwrap()
        .push_child(
            TextLabel::new("1. Layout-Neutral 2D Visual Transform (Zero-Resampling at Identity)")
                .foreground(fg)
                .unwrap(),
        )
        .push_child(transform_controls)
        .push_child(
            Row::new()
                .gap(28.0)
                .unwrap()
                .push_child(identity_card)
                .push_child(transformed_card),
        )
        .push_child(
            TextLabel::new(
                "2. Lifted Lens with Scoped uContent Foreground Capture & 7-Tap RGB Edge Fringe",
            )
            .foreground(fg)
            .unwrap(),
        )
        .push_child(lens_controls)
        .push_child(Padding::symmetric(8.0, 12.0).unwrap().child(lens_demo))
        .into_child_view()
}

#[derive(Debug)]
enum UserEvent {
    Gpu(GpuWakeEvent),
}

impl From<GpuWakeEvent> for UserEvent {
    fn from(event: GpuWakeEvent) -> Self {
        Self::Gpu(event)
    }
}

struct GalleryRunner {
    wake: GpuWake,
    host: Option<WinitWindowHost>,
}

impl ApplicationHandler<UserEvent> for GalleryRunner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.host.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Harbor Liquid Glass Gallery (T0001 Optics)")
            .with_inner_size(winit::dpi::LogicalSize::new(1120.0, 700.0));
        let builder =
            WinitWindowHostBuilder::new(attrs, |_ctx: HostInitContext<'_>, _setup: &()| {
                Ok::<_, anyhow::Error>(GlassGalleryApp)
            })
            .with_gpu_wake(self.wake.clone());

        match pollster::block_on(builder.build(event_loop)) {
            Ok(host) => self.host = Some(host),
            Err(err) => {
                eprintln!("failed to start glass_gallery: {err}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let UserEvent::Gpu(_) = event;
        if let Some(host) = &self.host
            && host.gpu_fault().is_some()
        {
            eprintln!("GPU fault detected; exiting glass_gallery");
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(host) = &mut self.host else {
            return;
        };
        if host.window_id() != window_id {
            return;
        }
        if matches!(event, WindowEvent::CloseRequested) {
            event_loop.exit();
            return;
        }
        let outcome = host.handle_window_event(&event);
        if outcome.fatal.is_some() {
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(host) = &mut self.host else {
            return;
        };
        let idle = host.about_to_wait(Instant::now(), None);
        if idle.fatal.is_some() {
            event_loop.exit();
            return;
        }
        match idle.wait {
            Some(harbor_widget::ControlFlowEffect::Poll) => {
                event_loop.set_control_flow(ControlFlow::Poll)
            }
            Some(harbor_widget::ControlFlowEffect::WaitUntil(deadline)) => {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline))
            }
            Some(harbor_widget::ControlFlowEffect::Wait) | None => {
                event_loop.set_control_flow(ControlFlow::Wait)
            }
        }
    }
}

fn main() -> anyhow::Result<()> {
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let wake = GpuWake::new(event_loop.create_proxy());
    let mut runner = GalleryRunner { wake, host: None };
    event_loop.run_app(&mut runner)?;
    Ok(())
}
