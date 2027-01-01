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
    Motion,
    ReusableControls,
    FollowUpControls,
}

impl GallerySection {
    const ALL: &'static [Self] = &[
        Self::Optics,
        Self::GroupAndBlur,
        Self::AutoTone,
        Self::TransformAndLens,
        Self::Motion,
        Self::ReusableControls,
        Self::FollowUpControls,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Optics => "Optics",
            Self::GroupAndBlur => "Group & Blur",
            Self::AutoTone => "Auto Tone",
            Self::TransformAndLens => "Transform & Lens",
            Self::Motion => "Motion Physics",
            Self::ReusableControls => "Reusable Controls",
            Self::FollowUpControls => "Switch / Slider / Pad",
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
    melt: f32,
    soft: f32,
    prog_edge: f32,
    auto_tone_bright_backdrop: bool,
    transform_preset: u8,
    lens_segment: usize,
    lens_lifted: bool,
}

impl Default for GalleryState {
    fn default() -> Self {
        Self {
            section: GallerySection::Optics,
            backdrop: BackdropKind::ColorfulMesh,
            appearance: AppearanceMode::Dark,
            reduced_transparency: false,
            reduced_motion: false,
            melt: 16.0,
            soft: 0.0,
            prog_edge: 44.0,
            auto_tone_bright_backdrop: false,
            transform_preset: 0,
            lens_segment: 1,
            lens_lifted: true,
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

        let theme = Theme {
            reduced_motion: cur.reduced_motion,
            ..Default::default()
        };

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
            GallerySection::Motion => MotionPlayground {
                opaque,
                dark,
                fg,
                muted,
            }
            .into_child_view(),
            GallerySection::ReusableControls => ReusableControlsShowcase {
                opaque,
                dark,
                fg,
                muted,
            }
            .into_child_view(),
            GallerySection::FollowUpControls => FollowUpControlsShowcase {
                opaque,
                dark,
                fg,
                muted,
            }
            .into_child_view(),
        };

        let interactive_canvas = Stack::new()
            .push_child(build_backdrop(cur.backdrop, dark))
            .push_child(
                Padding::all(20.0).unwrap().child(
                    Column::new()
                        .gap(16.0)
                        .unwrap()
                        .push_child(controls_bar)
                        .push_child(section_body),
                ),
            );

        ThemeProvider::new(theme)
            .unwrap()
            .child(interactive_canvas)
            .build(cx)
    }
}

fn build_controls_bar(state: Signal<GalleryState>, cur: GalleryState, fg: Color) -> View {
    let mut header_row = Row::new().gap(8.0).unwrap();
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
                .push_child(
                    TextLabel::new("Harbor Liquid Glass Gallery")
                        .foreground(fg)
                        .unwrap(),
                )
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

struct GlassCardProps<'a> {
    title: &'a str,
    subtitle: &'a str,
    size: Size,
    radius_dp: f32,
    style: GlassStyle,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
}

fn glass_card(props: GlassCardProps<'_>) -> View {
    let GlassCardProps {
        title,
        subtitle,
        size,
        radius_dp,
        style,
        opaque,
        dark,
        fg,
        muted,
    } = props;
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

    BackdropFilter::glass(style)
        .border_radius(radius)
        .child(SizedBox::new(size).unwrap().child(content))
        .into_child_view()
}

fn build_optics_section(
    _cur: GalleryState,
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
) -> View {
    let regular_card = glass_card(GlassCardProps {
        title: "Regular Glass (Large Panel)",
        subtitle: "13-tap Mipmap pyramid, Squircle corners, dual-ray refraction, edge bleed, vivid rim & shadow",
        size: Size::new(340.0, 190.0),
        radius_dp: 26.0,
        style: GlassStyle::regular().dark(dark),
        opaque,
        dark,
        fg,
        muted,
    });

    let clear_card = glass_card(GlassCardProps {
        title: "Clear Glass (High Clarity)",
        subtitle: "Lighter depth blur, crisper dual-ray refraction + ovalization",
        size: Size::new(340.0, 190.0),
        radius_dp: 26.0,
        style: GlassStyle::clear().dark(dark),
        opaque,
        dark,
        fg,
        muted,
    });

    let tinted_card = glass_card(GlassCardProps {
        title: "Tinted Regular Glass",
        subtitle: "Luminance-adaptive 3x4 tint matrix over colorful backdrops",
        size: Size::new(280.0, 190.0),
        radius_dp: 24.0,
        style: GlassStyle::regular()
            .dark(dark)
            .tint(Some(Color::from_srgb_u8(56, 189, 248, 86))),
        opaque,
        dark,
        fg,
        muted,
    });

    let interactive_chip = GlassSurface::with_style(GlassStyle::regular().dark(dark))
        .glass_enabled(!opaque)
        .interactive(true)
        .border_radius(BorderRadius::all(20.0).unwrap())
        .padding(16.0)
        .unwrap()
        .child(
            SizedBox::new(Size::new(220.0, 42.0)).unwrap().child(
                Column::new()
                    .gap(4.0)
                    .unwrap()
                    .push_child(
                        TextLabel::new("Interactive GlassSurface")
                            .foreground(fg)
                            .unwrap(),
                    )
                    .push_child(
                        TextLabel::new("Press & drag for Flex + Glow")
                            .foreground(muted)
                            .unwrap(),
                    ),
            ),
        );

    let clear_chip = glass_card(GlassCardProps {
        title: "Clear Chip",
        subtitle: "High-clarity accent",
        size: Size::new(190.0, 74.0),
        radius_dp: 20.0,
        style: GlassStyle::clear().dark(dark),
        opaque,
        dark,
        fg,
        muted,
    });

    let small_regular = glass_card(GlassCardProps {
        title: "Small Regular (64dp)",
        subtitle: "Size-interpolated optics",
        size: Size::new(220.0, 64.0),
        radius_dp: 18.0,
        style: GlassStyle::regular().dark(dark),
        opaque,
        dark,
        fg,
        muted,
    });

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
                .push_child(interactive_chip)
                .push_child(clear_chip)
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
    let group_spec = GlassStyle::regular().dark(dark);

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
        glass_card(GlassCardProps {
            title: label,
            subtitle: "",
            size: Size::new(w, 54.0),
            radius_dp: 27.0,
            style: group_spec,
            opaque,
            dark,
            fg,
            muted,
        })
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
            .push_child(glass_card(GlassCardProps {
                title: "Trigger",
                subtitle: "Base pill",
                size: Size::new(130.0, 60.0),
                radius_dp: 24.0,
                style: group_spec,
                opaque,
                dark,
                fg,
                muted,
            }))
            .push_child(
                Padding::trbl(22.0, 0.0, 0.0, 96.0)
                    .unwrap()
                    .child(glass_card(GlassCardProps {
                        title: "Morph Panel",
                        subtitle: "Overlapping SDF with Clark soft",
                        size: Size::new(220.0, 96.0),
                        radius_dp: 24.0,
                        style: group_spec,
                        opaque,
                        dark,
                        fg,
                        muted,
                    })),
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
        BackdropFilter::glass(GlassStyle::regular().dark(dark))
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
    style: GlassStyle,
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
                BackdropFilter::glass(style)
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

    let auto_spec = GlassStyle::regular().dark(dark).auto_tone();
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

    let tinted_spec = GlassStyle::regular()
        .dark(dark)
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
    type TransformPreset = (u8, &'static str, (f32, f32), (f32, f32));
    let presets: &[TransformPreset] = &[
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
            BackdropFilter::glass(GlassStyle::regular().dark(dark))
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
    let st_fringe = state.clone();
    lens_controls = lens_controls.push_child(
        Button::text(if cur.lens_lifted {
            "* Preview Lifted Lens: ON"
        } else {
            "Preview Lifted Lens: OFF"
        })
        .on_click(move |_| {
            let mut next = *st_fringe.read();
            next.lens_lifted = !next.lens_lifted;
            st_fringe.set(next);
        }),
    );

    let st_seg = state;
    let lens_demo = SizedBox::width(416.0).unwrap().child(
        GlassSegmentedControl::new(
            segments
                .iter()
                .enumerate()
                .map(|(i, seg)| (i.to_string(), (*seg).to_string())),
            cur.lens_segment.to_string(),
        )
        .glass_style(GlassStyle::regular().dark(dark))
        .glass_enabled(!opaque)
        .preview_lifted(cur.lens_lifted)
        .on_change(move |val| {
            if let Ok(idx) = val.parse::<usize>() {
                let mut next = *st_seg.read();
                next.lens_segment = idx;
                st_seg.set(next);
            }
        }),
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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct MotionPlaygroundState {
    lens_segment: usize,
    lens_lifted: bool,
    morph_open: bool,
}

#[derive(Clone, Copy)]
struct MotionPlayground {
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
}

impl Component for MotionPlayground {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(MotionPlaygroundState::default);
        let cur = *state.read();
        let opaque = self.opaque;
        let dark = self.dark;
        let fg = self.fg;
        let muted = self.muted;

        let style = GlassStyle::regular().dark(dark);

        // 1. Interactive Flex + Glow surface (press growth, drag lean/stretch, pointer glow)
        let flex_card = GlassSurface::with_style(style)
            .glass_enabled(!opaque)
            .interactive(true)
            .border_radius(BorderRadius::all(22.0).unwrap())
            .padding(18.0)
            .unwrap()
            .child(
                SizedBox::new(Size::new(244.0, 76.0)).unwrap().child(
                    Column::new()
                        .gap(6.0)
                        .unwrap()
                        .push_child(
                            TextLabel::new("Flex Card (Press & Drag Me)")
                                .foreground(fg)
                                .unwrap(),
                        )
                        .push_child(
                            TextLabel::new("Tactile Flex deformation + pointer glow")
                                .foreground(muted)
                                .unwrap(),
                        ),
                ),
            );

        // 2. Lifted Lens + Drift segmented bar
        let st_seg = state.clone();
        let lens_track = SizedBox::width(416.0).unwrap().child(
            GlassSegmentedControl::new(
                [("0", "Day"), ("1", "Week"), ("2", "Month"), ("3", "Year")]
                    .map(|(k, v)| (k.to_string(), v.to_string())),
                cur.lens_segment.to_string(),
            )
            .glass_style(style)
            .glass_enabled(!opaque)
            .preview_lifted(cur.lens_lifted)
            .on_change(move |val| {
                if let Ok(idx) = val.parse::<usize>() {
                    let mut next = *st_seg.read();
                    next.lens_segment = idx;
                    st_seg.set(next);
                }
            }),
        );

        // 3. Morph liquid menu controller (two-shape GlassGroup + soft/melt + content cut)
        let trigger_rect = Rect::from_min_size(Point::new(0.0, 0.0), Size::new(150.0, 40.0));
        let menu_rect = Rect::from_min_size(Point::new(0.0, 48.0), Size::new(220.0, 136.0));
        let morph_out = Morph::use_motion(
            cx,
            MorphConfig::default(),
            MorphInput {
                open: cur.morph_open,
                trigger_rect,
                menu_rect,
            },
        );
        let st_morph = state.clone();
        let morph_trigger_btn = Button::text(if cur.morph_open {
            "Close Morph Menu"
        } else {
            "Open Morph Menu"
        })
        .on_click(move |_| {
            let mut next = *st_morph.read();
            next.morph_open = !next.morph_open;
            st_morph.set(next);
        });

        let trigger_glass: View = if opaque {
            DecoratedBox::new(
                BoxDecoration::new()
                    .try_paint(Paint::Solid(if dark {
                        Color::from_srgb_u8(40, 46, 58, 255)
                    } else {
                        Color::from_srgb_u8(232, 236, 245, 255)
                    }))
                    .unwrap()
                    .border_radius(BorderRadius::all(14.0).unwrap()),
            )
            .child(
                SizedBox::new(trigger_rect.size())
                    .unwrap()
                    .child(Padding::all(4.0).unwrap().child(morph_trigger_btn)),
            )
            .into_child_view()
        } else {
            BackdropFilter::glass(style)
                .border_radius(BorderRadius::all(14.0).unwrap())
                .child(
                    SizedBox::new(trigger_rect.size())
                        .unwrap()
                        .child(Padding::all(4.0).unwrap().child(morph_trigger_btn)),
                )
                .into_child_view()
        };

        let menu_layer: View = if morph_out.mounted {
            let m_rect = morph_out.menu_shape.rect;
            let m_size = m_rect.size();
            let m_radius = morph_out.menu_shape.corner_radii[0];
            let menu_items = Padding::all(12.0).unwrap().child(
                Column::new()
                    .gap(8.0)
                    .unwrap()
                    .push_child(TextLabel::new("New Terminal Tab").foreground(fg).unwrap())
                    .push_child(TextLabel::new("Split Pane Right").foreground(fg).unwrap())
                    .push_child(
                        TextLabel::new(format!(
                            "p={:.2} soft={:.1} melt={:.1}",
                            morph_out.progress, morph_out.soft, morph_out.melt
                        ))
                        .foreground(muted)
                        .unwrap(),
                    ),
            );
            let menu_surface: View = if opaque {
                DecoratedBox::new(
                    BoxDecoration::new()
                        .try_paint(Paint::Solid(if dark {
                            Color::from_srgb_u8(34, 40, 52, 255)
                        } else {
                            Color::from_srgb_u8(236, 240, 248, 255)
                        }))
                        .unwrap()
                        .border_radius(BorderRadius::all(m_radius).unwrap()),
                )
                .child(SizedBox::new(m_size).unwrap().child(menu_items))
                .into_child_view()
            } else {
                BackdropFilter::glass(style)
                    .border_radius(BorderRadius::all(m_radius).unwrap())
                    .child(SizedBox::new(m_size).unwrap().child(menu_items))
                    .into_child_view()
            };
            Padding::trbl(m_rect.min.y.max(0.0), 0.0, 0.0, m_rect.min.x.max(0.0))
                .unwrap()
                .child(menu_surface)
                .into_child_view()
        } else {
            SizedBox::new(Size::ZERO).unwrap().into_child_view()
        };

        // Keep trigger_glass last in the Stack so Padding's bounding box for menu_layer
        // never occludes hit-testing on the "Open/Close Morph Menu" button, and keep both
        // child indices stable across open/close transitions.
        let morph_stack = Stack::new()
            .push_child(menu_layer)
            .push_child(trigger_glass);

        let morph_demo: View = if opaque {
            morph_stack.into_child_view()
        } else {
            GlassGroup::new(style)
                .melt(morph_out.melt)
                .unwrap()
                .soft(morph_out.soft)
                .unwrap()
                .child(morph_stack)
                .into_child_view()
        };

        let st_lift = state;
        let controls = Row::new().gap(8.0).unwrap().push_child(
            Button::text(if cur.lens_lifted {
                "* Lens Lifted: ON"
            } else {
                "Lens Lifted: OFF"
            })
            .on_click(move |_| {
                let mut next = *st_lift.read();
                next.lens_lifted = !next.lens_lifted;
                st_lift.set(next);
            }),
        );

        let lens_status = format!("lifted_preview={}", cur.lens_lifted);

        Column::new()
            .gap(16.0)
            .unwrap()
            .push_child(controls)
            .push_child(
                Row::new()
                    .gap(28.0)
                    .unwrap()
                    .push_child(
                        Column::new()
                            .gap(8.0)
                            .unwrap()
                            .push_child(
                                TextLabel::new("1. Flex (Press Growth, Drag Lean & Glow)")
                                    .foreground(fg)
                                    .unwrap(),
                            )
                            .push_child(flex_card),
                    )
                    .push_child(
                        Column::new()
                            .gap(8.0)
                            .unwrap()
                            .push_child(
                                TextLabel::new("3. Morph (Two-Shape SDF Liquid Menu)")
                                    .foreground(fg)
                                    .unwrap(),
                            )
                            .push_child(morph_demo),
                    ),
            )
            .push_child(
                Column::new()
                    .gap(8.0)
                    .unwrap()
                    .push_child(
                        TextLabel::new("2. Lens + Drift (Drag Across Segments)")
                            .foreground(fg)
                            .unwrap(),
                    )
                    .push_child(TextLabel::new(lens_status).foreground(muted).unwrap())
                    .push_child(lens_track),
            )
            .into_child_view()
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ControlsShowcaseState {
    selected_tab: String,
    selected_segment: String,
    clicks: usize,
    last_action: String,
    highlight_row: Option<usize>,
}

impl Default for ControlsShowcaseState {
    fn default() -> Self {
        Self {
            selected_tab: "terminal".to_string(),
            selected_segment: "regular".to_string(),
            clicks: 0,
            last_action: "Interact with any glass control below".to_string(),
            highlight_row: Some(0),
        }
    }
}

#[derive(Clone)]
struct ReusableControlsShowcase {
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
}

impl Component for ReusableControlsShowcase {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(ControlsShowcaseState::default);
        cx.track(&state);
        let cur = state.read().clone();
        let glass_enabled = !self.opaque;
        let regular = GlassStyle::regular().dark(self.dark);
        let clear = GlassStyle::clear().dark(self.dark);

        // 1. GlassToolbar with GlassToolbarSeparator + GlassToolbarSpacer splitting into 2 GlassGroups
        let st_new = state.clone();
        let st_split = state.clone();
        let st_search = state.clone();
        let st_settings = state.clone();
        let toolbar = GlassToolbar::new()
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .melt(6.0)
            .expect("valid melt")
            .gap(10.0)
            .expect("valid gap")
            .push_child(
                GlassButton::icon(LucideIcon::Plus, "New Tab")
                    .glass_style(regular)
                    .glass_enabled(glass_enabled)
                    .on_click(move |_| {
                        let mut next = st_new.read().clone();
                        next.clicks += 1;
                        next.last_action = format!("Toolbar: New Tab (#{})", next.clicks);
                        st_new.set(next);
                    }),
            )
            .push_child(GlassToolbarSeparator::new())
            .push_child(
                GlassButton::icon(LucideIcon::Columns2, "Split")
                    .glass_style(regular)
                    .glass_enabled(glass_enabled)
                    .shape(GlassButtonShape::Rounded(12.0))
                    .expect("valid radius")
                    .on_click(move |_| {
                        let mut next = st_split.read().clone();
                        next.clicks += 1;
                        next.last_action = format!("Toolbar: Split (#{})", next.clicks);
                        st_split.set(next);
                    }),
            )
            .push_child(GlassToolbarSpacer::new())
            .push_child(
                GlassButton::icon_only(LucideIcon::Bell)
                    .glass_style(clear)
                    .glass_enabled(glass_enabled)
                    .on_click(move |_| {
                        let mut next = st_search.read().clone();
                        next.clicks += 1;
                        next.last_action = format!("Toolbar: Alerts (#{})", next.clicks);
                        st_search.set(next);
                    }),
            )
            .push_child(
                GlassButton::icon_only(LucideIcon::Ellipsis)
                    .glass_style(clear)
                    .glass_enabled(glass_enabled)
                    .on_click(move |_| {
                        let mut next = st_settings.read().clone();
                        next.clicks += 1;
                        next.last_action = format!("Toolbar: More (#{})", next.clicks);
                        st_settings.set(next);
                    }),
            );

        // 2. GlassTabBar & GlassSegmentedControl (drag-lifted Lens + uContent + rubber-banding)
        let st_tab = state.clone();
        let tab_bar = SizedBox::width(440.0).expect("width").child(
            GlassTabBar::new(
                [
                    GlassTabItem::new("terminal", "Terminal").icon(LucideIcon::Terminal),
                    GlassTabItem::new("editor", "Editor").icon(LucideIcon::Layers),
                    GlassTabItem::new("logs", "Logs").icon(LucideIcon::LayoutPanelLeft),
                ],
                cur.selected_tab.clone(),
            )
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .on_select(move |id| {
                let mut next = st_tab.read().clone();
                next.selected_tab = id.clone();
                next.last_action = format!("GlassTabBar selected: {id}");
                st_tab.set(next);
            }),
        );

        let st_seg = state.clone();
        let segmented = SizedBox::width(380.0).expect("width").child(
            GlassSegmentedControl::new(
                [
                    ("regular".to_string(), "Regular".to_string()),
                    ("clear".to_string(), "Clear".to_string()),
                    ("lens".to_string(), "Lens".to_string()),
                ],
                cur.selected_segment.clone(),
            )
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .on_change(move |val| {
                let mut next = st_seg.read().clone();
                next.selected_segment = val.clone();
                next.last_action = format!("GlassSegmentedControl selected: {val}");
                st_seg.set(next);
            }),
        );

        // 3. Interactive GlassSurface + GlassMenu (Morph + press-drag-release + in-place submenu)
        let interactive_surface = GlassSurface::with_style(regular)
            .glass_enabled(glass_enabled)
            .interactive(true)
            .padding(14.0)
            .expect("valid padding")
            .child(
                Column::new()
                    .gap(4.0)
                    .expect("gap")
                    .push_child(
                        TextLabel::new("Interactive GlassSurface")
                            .foreground(self.fg)
                            .expect("fg"),
                    )
                    .push_child(
                        TextLabel::new("Press & drag for Flex + Glow")
                            .foreground(self.muted)
                            .expect("muted"),
                    ),
            );

        let st_m1 = state.clone();
        let st_m2 = state.clone();
        let st_sub1 = state.clone();
        let st_sub2 = state.clone();
        let glass_menu = GlassMenu::new("Actions")
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .item(
                GlassMenuItem::new("New Window")
                    .icon(Some(LucideIcon::Plus))
                    .shortcut("Ctrl+N")
                    .on_select(move || {
                        let mut next = st_m1.read().clone();
                        next.last_action = "GlassMenu: New Window".to_string();
                        st_m1.set(next);
                    }),
            )
            .item(
                GlassMenuItem::new("Split Layout")
                    .icon(Some(LucideIcon::Columns2))
                    .submenu([
                        GlassMenuEntry::Item(GlassMenuItem::new("Split Right").on_select(
                            move || {
                                let mut next = st_sub1.read().clone();
                                next.last_action = "Submenu: Split Right".to_string();
                                st_sub1.set(next);
                            },
                        )),
                        GlassMenuEntry::Item(GlassMenuItem::new("Split Down").on_select(
                            move || {
                                let mut next = st_sub2.read().clone();
                                next.last_action = "Submenu: Split Down".to_string();
                                st_sub2.set(next);
                            },
                        )),
                    ]),
            )
            .separator()
            .item(
                GlassMenuItem::new("Clear Scrollback")
                    .icon(Some(LucideIcon::X))
                    .on_select(move || {
                        let mut next = st_m2.read().clone();
                        next.last_action = "GlassMenu: Clear Scrollback".to_string();
                        st_m2.set(next);
                    }),
            );

        // 4. GlassHighlight sliding capsule over rows + GlassContextMenu right-click target
        let highlight_rect = cur.highlight_row.map(|row| {
            Rect::from_min_size(Point::new(0.0, row as f32 * 34.0), Size::new(240.0, 30.0))
        });
        let mut highlight_rows = Column::new().gap(4.0).expect("gap");
        for (idx, label) in ["Command Palette", "Workspace Tabs", "Split Panes"]
            .into_iter()
            .enumerate()
        {
            let st_hl = state.clone();
            highlight_rows = highlight_rows.push_child(
                PointerListener::new()
                    .on_pointer(move |ev, _ctx, rect| {
                        if matches!(ev.phase, PointerPhase::Move | PointerPhase::Down)
                            && rect.contains(ev.position)
                        {
                            let mut next = st_hl.read().clone();
                            if next.highlight_row != Some(idx) {
                                next.highlight_row = Some(idx);
                                st_hl.set(next);
                            }
                        }
                        EventHandled::Ignored
                    })
                    .child(
                        SizedBox::new(Size::new(240.0, 30.0))
                            .expect("row size")
                            .child(
                                Padding::new(Insets::symmetric(12.0, 6.0))
                                    .expect("row pad")
                                    .child(TextLabel::new(label).foreground(self.fg).expect("fg")),
                            ),
                    ),
            );
        }
        let highlight_demo = GlassHighlight::new()
            .glass_style(clear)
            .glass_enabled(glass_enabled)
            .target_rect(highlight_rect)
            .child(highlight_rows);

        let st_ctx1 = state.clone();
        let st_ctx2 = state;
        let context_menu = GlassContextMenu::new()
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .item(GlassMenuItem::new("Copy Selection").on_select(move || {
                let mut next = st_ctx1.read().clone();
                next.last_action = "GlassContextMenu: Copy Selection".to_string();
                st_ctx1.set(next);
            }))
            .item(GlassMenuItem::new("Paste").on_select(move || {
                let mut next = st_ctx2.read().clone();
                next.last_action = "GlassContextMenu: Paste".to_string();
                st_ctx2.set(next);
            }))
            .child(
                GlassSurface::with_style(clear)
                    .glass_enabled(glass_enabled)
                    .padding(14.0)
                    .expect("pad")
                    .child(
                        TextLabel::new("Right-click here for GlassContextMenu")
                            .foreground(self.fg)
                            .expect("fg"),
                    ),
            );

        Column::new()
            .gap(16.0)
            .expect("gap")
            .push_child(
                TextLabel::new(format!(
                    "Reusable Liquid Glass Controls (All 8 Widgets) — {}",
                    cur.last_action
                ))
                .foreground(self.fg)
                .expect("fg"),
            )
            .push_child(toolbar)
            .push_child(
                Row::new()
                    .gap(20.0)
                    .expect("gap")
                    .push_child(tab_bar)
                    .push_child(segmented),
            )
            .push_child(
                Row::new()
                    .gap(20.0)
                    .expect("gap")
                    .push_child(interactive_surface)
                    .push_child(glass_menu)
                    .push_child(highlight_demo)
                    .push_child(context_menu),
            )
            .build(cx)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct FollowUpControlsState {
    switch_a: bool,
    switch_b: bool,
    continuous_slider: f32,
    ticked_slider: f32,
    last_commit: String,
    pad_x: f32,
    pad_y: f32,
}

impl Default for FollowUpControlsState {
    fn default() -> Self {
        Self {
            switch_a: true,
            switch_b: false,
            continuous_slider: 0.42,
            ticked_slider: 50.0,
            last_commit: "Drag/flick sliders, toggle switches, or drag 2D pad".to_string(),
            pad_x: 0.65,
            pad_y: 0.35,
        }
    }
}

#[derive(Clone)]
struct FollowUpControlsShowcase {
    opaque: bool,
    dark: bool,
    fg: Color,
    muted: Color,
}

impl Component for FollowUpControlsShowcase {
    fn build(&self, cx: &mut BuildCx) -> View {
        let state = cx.use_state(FollowUpControlsState::default);
        cx.track(&state);
        let cur = state.read().clone();
        let glass_enabled = !self.opaque;
        let regular = GlassStyle::regular().dark(self.dark);

        let st_sw1 = state.clone();
        let switch_on = GlassSwitch::new(cur.switch_a)
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .on_change(move |val| {
                let mut next = st_sw1.read().clone();
                next.switch_a = val;
                next.last_commit = format!("GlassSwitch A -> {val}");
                st_sw1.set(next);
            });

        let st_sw2 = state.clone();
        let switch_off = GlassSwitch::new(cur.switch_b)
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .on_change(move |val| {
                let mut next = st_sw2.read().clone();
                next.switch_b = val;
                next.last_commit = format!("GlassSwitch B -> {val}");
                st_sw2.set(next);
            });

        let switch_lifted_preview = GlassSwitch::new(true)
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .preview_lifted(true);

        let switch_disabled = GlassSwitch::new(true)
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .disabled(true);

        let st_sl1_chg = state.clone();
        let st_sl1_cmt = state.clone();
        let continuous_slider = SizedBox::width(320.0).expect("width").child(
            GlassSlider::new(cur.continuous_slider)
                .glass_style(regular)
                .glass_enabled(glass_enabled)
                .on_change(move |v| {
                    let mut next = st_sl1_chg.read().clone();
                    next.continuous_slider = v;
                    st_sl1_chg.set(next);
                })
                .on_commit(move |v| {
                    let mut next = st_sl1_cmt.read().clone();
                    next.continuous_slider = v;
                    next.last_commit = format!("Continuous Slider committed: {v:.2}");
                    st_sl1_cmt.set(next);
                }),
        );

        let st_sl2_chg = state.clone();
        let st_sl2_cmt = state.clone();
        let ticked_slider = SizedBox::width(320.0).expect("width").child(
            GlassSlider::new(cur.ticked_slider)
                .range(0.0, 100.0)
                .expect("range")
                .step(5.0)
                .expect("step")
                .ticks([0.0, 25.0, 50.0, 75.0, 100.0])
                .glass_style(regular)
                .glass_enabled(glass_enabled)
                .on_change(move |v| {
                    let mut next = st_sl2_chg.read().clone();
                    next.ticked_slider = v;
                    st_sl2_chg.set(next);
                })
                .on_commit(move |v| {
                    let mut next = st_sl2_cmt.read().clone();
                    next.ticked_slider = v;
                    next.last_commit = format!("Ticked Slider committed: {v:.0}");
                    st_sl2_cmt.set(next);
                }),
        );

        let slider_disabled = SizedBox::width(320.0).expect("width").child(
            GlassSlider::new(0.6)
                .glass_style(regular)
                .glass_enabled(glass_enabled)
                .disabled(true),
        );

        let pad_gradient = LinearGradient::new(
            Point::new(0.0, 0.0),
            Point::new(1.0, 1.0),
            &[
                GradientStop::new(0.0, Color::from_srgb_u8(56, 132, 255, 220)),
                GradientStop::new(0.5, Color::from_srgb_u8(168, 85, 247, 220)),
                GradientStop::new(1.0, Color::from_srgb_u8(244, 114, 182, 220)),
            ],
        )
        .expect("valid pad gradient");

        let st_pad_chg = state.clone();
        let st_pad_cmt = state;
        let pad_interactive = GlassPad::new(cur.pad_x, cur.pad_y)
            .size(Size::new(260.0, 170.0))
            .expect("size")
            .fill(Paint::LinearGradient(pad_gradient))
            .expect("fill")
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .on_change(move |x, y| {
                let mut next = st_pad_chg.read().clone();
                next.pad_x = x;
                next.pad_y = y;
                st_pad_chg.set(next);
            })
            .on_commit(move |x, y| {
                let mut next = st_pad_cmt.read().clone();
                next.pad_x = x;
                next.pad_y = y;
                next.last_commit = format!("GlassPad committed: ({x:.2}, {y:.2})");
                st_pad_cmt.set(next);
            });

        let pad_lifted_preview = GlassPad::new(0.5, 0.5)
            .size(Size::new(180.0, 130.0))
            .expect("size")
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .preview_lifted(true);

        let pad_disabled = GlassPad::new(0.3, 0.7)
            .size(Size::new(140.0, 130.0))
            .expect("size")
            .glass_style(regular)
            .glass_enabled(glass_enabled)
            .disabled(true);

        Column::new()
            .gap(16.0)
            .expect("gap")
            .push_child(
                TextLabel::new(format!(
                    "T0009 Follow-Up Controls (Switch / Slider / Pad) — {}",
                    cur.last_commit
                ))
                .foreground(self.fg)
                .expect("fg"),
            )
            .push_child(
                GlassSurface::with_style(regular)
                    .glass_enabled(glass_enabled)
                    .padding(14.0)
                    .expect("pad")
                    .child(
                        Row::new()
                            .gap(18.0)
                            .expect("gap")
                            .cross_axis_alignment(CrossAxisAlignment::Center)
                            .push_child(
                                TextLabel::new("GlassSwitch:")
                                    .foreground(self.fg)
                                    .expect("fg"),
                            )
                            .push_child(switch_on)
                            .push_child(switch_off)
                            .push_child(
                                TextLabel::new("Lifted Knob:")
                                    .foreground(self.muted)
                                    .expect("fg"),
                            )
                            .push_child(switch_lifted_preview)
                            .push_child(
                                TextLabel::new("Disabled:")
                                    .foreground(self.muted)
                                    .expect("fg"),
                            )
                            .push_child(switch_disabled),
                    ),
            )
            .push_child(
                GlassSurface::with_style(regular)
                    .glass_enabled(glass_enabled)
                    .padding(14.0)
                    .expect("pad")
                    .child(
                        Column::new()
                            .gap(12.0)
                            .expect("gap")
                            .push_child(
                                Row::new()
                                    .gap(14.0)
                                    .expect("gap")
                                    .cross_axis_alignment(CrossAxisAlignment::Center)
                                    .push_child(
                                        TextLabel::new(format!(
                                            "Continuous ({:.2}):",
                                            cur.continuous_slider
                                        ))
                                        .foreground(self.fg)
                                        .expect("fg"),
                                    )
                                    .push_child(continuous_slider),
                            )
                            .push_child(
                                Row::new()
                                    .gap(14.0)
                                    .expect("gap")
                                    .cross_axis_alignment(CrossAxisAlignment::Center)
                                    .push_child(
                                        TextLabel::new(format!(
                                            "Ticks + Step 5 ({:.0}):",
                                            cur.ticked_slider
                                        ))
                                        .foreground(self.fg)
                                        .expect("fg"),
                                    )
                                    .push_child(ticked_slider),
                            )
                            .push_child(
                                Row::new()
                                    .gap(14.0)
                                    .expect("gap")
                                    .cross_axis_alignment(CrossAxisAlignment::Center)
                                    .push_child(
                                        TextLabel::new("Disabled:")
                                            .foreground(self.muted)
                                            .expect("fg"),
                                    )
                                    .push_child(slider_disabled),
                            ),
                    ),
            )
            .push_child(
                GlassSurface::with_style(regular)
                    .glass_enabled(glass_enabled)
                    .padding(14.0)
                    .expect("pad")
                    .child(
                        Row::new()
                            .gap(18.0)
                            .expect("gap")
                            .cross_axis_alignment(CrossAxisAlignment::Center)
                            .push_child(
                                Column::new()
                                    .gap(6.0)
                                    .expect("gap")
                                    .push_child(
                                        TextLabel::new(format!(
                                            "GlassPad ({:.2}, {:.2})",
                                            cur.pad_x, cur.pad_y
                                        ))
                                        .foreground(self.fg)
                                        .expect("fg"),
                                    )
                                    .push_child(pad_interactive),
                            )
                            .push_child(
                                Column::new()
                                    .gap(6.0)
                                    .expect("gap")
                                    .push_child(
                                        TextLabel::new("Lifted Knob Preview")
                                            .foreground(self.muted)
                                            .expect("fg"),
                                    )
                                    .push_child(pad_lifted_preview),
                            )
                            .push_child(
                                Column::new()
                                    .gap(6.0)
                                    .expect("gap")
                                    .push_child(
                                        TextLabel::new("Disabled")
                                            .foreground(self.muted)
                                            .expect("fg"),
                                    )
                                    .push_child(pad_disabled),
                            ),
                    ),
            )
            .build(cx)
    }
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
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 740.0));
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
