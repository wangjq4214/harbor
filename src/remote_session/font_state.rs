//! Terminal font sizing, DPI scaling, zoom, and shared GPU font resource state.

use anyhow::Result;
use harbor_config::{FONT_SIZE_MAX, FONT_SIZE_MIN, FontSettings};
use harbor_terminal::render::{
    SharedTerminalRenderResources, TerminalGpuAccess, TextMetrics, load_system_fonts,
};

const FONT_ZOOM_STEP: f32 = 1.0;
const MAX_PHYSICAL_FONT_SIZE: f32 = 512.0;

fn sanitize_scale_factor(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    }
}

fn physical_font_size(logical_size: f32, scale_factor: f32) -> f32 {
    if !logical_size.is_finite() || logical_size <= 0.0 {
        return logical_size;
    }
    (logical_size * sanitize_scale_factor(scale_factor)).min(MAX_PHYSICAL_FONT_SIZE)
}

fn physical_font_settings(logical: &FontSettings, scale_factor: f32) -> FontSettings {
    let mut physical = logical.clone();
    physical.size = physical_font_size(logical.size, scale_factor);
    physical
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FontZoomAction {
    In,
    Out,
    Reset,
}

pub(super) fn next_zoom_font_size(
    current: f32,
    baseline: f32,
    action: FontZoomAction,
) -> Option<f32> {
    let target = match action {
        FontZoomAction::In => (current + FONT_ZOOM_STEP).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX),
        FontZoomAction::Out => (current - FONT_ZOOM_STEP).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX),
        FontZoomAction::Reset => baseline.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX),
    };
    ((target - current).abs() > f32::EPSILON).then_some(target)
}

fn same_terminal_fonts(a: &FontSettings, b: &FontSettings) -> bool {
    a.family == b.family && a.size == b.size && a.fallback == b.fallback
}

pub(super) struct TerminalFontState {
    configured: FontSettings,
    pub(super) effective: FontSettings,
    pub(super) runtime_size: Option<f32>,
    pub(super) scale_factor: f32,
    pub(super) effective_physical_size: f32,
    pub(super) shared_resources: SharedTerminalRenderResources,
}

impl TerminalFontState {
    pub(super) fn new(
        gpu: TerminalGpuAccess<'_>,
        font_settings: FontSettings,
        scale_factor: f32,
    ) -> Result<Self> {
        let scale_factor = sanitize_scale_factor(scale_factor);
        let load_settings = physical_font_settings(&font_settings, scale_factor);
        let effective_physical_size = load_settings.size;
        let fonts = load_system_fonts(&load_settings)?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let shared_resources = SharedTerminalRenderResources::new(gpu, fonts, metrics)?;
        Ok(Self {
            configured: font_settings.clone(),
            effective: font_settings,
            runtime_size: None,
            scale_factor,
            effective_physical_size,
            shared_resources,
        })
    }

    pub(super) fn metrics(&self) -> TextMetrics {
        self.shared_resources.metrics()
    }

    pub(super) fn apply_config(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        next_fonts: FontSettings,
    ) -> bool {
        self.configured = next_fonts.clone();
        self.runtime_size = None;
        self.apply_effective(gpu, next_fonts, self.scale_factor)
    }

    pub(super) fn apply_zoom(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        action: FontZoomAction,
    ) -> bool {
        let Some(target_size) =
            next_zoom_font_size(self.effective.size, self.configured.size, action)
        else {
            if matches!(action, FontZoomAction::Reset) {
                self.runtime_size = None;
            }
            return false;
        };
        let next_fonts = FontSettings {
            family: self.configured.family.clone(),
            size: target_size,
            fallback: self.configured.fallback.clone(),
            ui: self.configured.ui.clone(),
        };
        if !self.apply_effective(gpu, next_fonts, self.scale_factor) {
            return false;
        }
        self.runtime_size = match action {
            FontZoomAction::Reset => None,
            FontZoomAction::In | FontZoomAction::Out => Some(target_size),
        };
        true
    }

    pub(super) fn apply_scale_factor(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        next_scale: f32,
    ) -> bool {
        if !next_scale.is_finite() || next_scale <= 0.0 {
            return false;
        }
        self.apply_effective(gpu, self.effective.clone(), next_scale)
    }

    fn apply_effective(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        next_fonts: FontSettings,
        next_scale: f32,
    ) -> bool {
        let next_scale = sanitize_scale_factor(next_scale);
        if same_terminal_fonts(&next_fonts, &self.effective)
            && (next_scale - self.scale_factor).abs() <= f32::EPSILON
        {
            self.effective.ui = next_fonts.ui;
            return false;
        }
        let load_settings = physical_font_settings(&next_fonts, next_scale);
        let next_physical_size = load_settings.size;
        let fonts = match load_system_fonts(&load_settings) {
            Ok(fonts) => fonts,
            Err(err) => {
                tracing::warn!(%err, "failed to load updated terminal fonts");
                return false;
            }
        };
        let candidate = match self.shared_resources.prepare_font_swap(gpu, fonts) {
            Ok(candidate) => candidate,
            Err(err) => {
                tracing::warn!(%err, "failed to prepare updated shared terminal fonts");
                return false;
            }
        };
        self.shared_resources.commit_font_swap(candidate);
        self.effective = next_fonts;
        self.scale_factor = next_scale;
        self.effective_physical_size = next_physical_size;
        true
    }
}
