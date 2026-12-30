use toml::{Table, Value};

use crate::{Diagnostic, Palette, Rgba};

use super::helpers::{error, warn_unknown};

pub(super) fn parse_colors(value: &Value, diagnostics: &mut Vec<Diagnostic>) -> Option<Palette> {
    let table = value.as_table()?;
    warn_unknown(
        table,
        &[
            "foreground",
            "background",
            "background_opacity",
            "cursor",
            "selection",
            "selection_foreground",
            "normal",
            "bright",
        ],
        "colors",
        diagnostics,
    );
    let mut palette = Palette::default();

    parse_color_field(table, "foreground", &mut palette.foreground, diagnostics)?;
    parse_color_field(table, "background", &mut palette.background, diagnostics)?;
    // Fold the optional override into the palette so startup, OSC resets and
    // configuration reload all share one effective background alpha.
    if let Some(value) = table.get("background_opacity") {
        let opacity = value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64));
        let Some(opacity) =
            opacity.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        else {
            diagnostics.push(error(
                "colors.background_opacity must be a finite number from 0 to 1",
            ));
            return None;
        };
        let [red, green, blue, _] = palette.background.components();
        palette.background = Rgba::new(red, green, blue, opacity as f32);
    }
    parse_color_field(table, "cursor", &mut palette.cursor, diagnostics)?;
    parse_color_field(table, "selection", &mut palette.selection, diagnostics)?;
    if let Some(color) = parse_color_entry(table, "selection_foreground", diagnostics)? {
        palette.selection_foreground = Some(color);
    }
    parse_color_group(
        table.get("normal"),
        "colors.normal",
        &mut palette.normal,
        diagnostics,
    )?;
    parse_color_group(
        table.get("bright"),
        "colors.bright",
        &mut palette.bright,
        diagnostics,
    )?;
    Some(palette)
}

fn parse_color_entry(
    table: &Table,
    key: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Option<Rgba>> {
    let Some(value) = table.get(key) else {
        return Some(None);
    };
    match parse_color(value) {
        Ok(color) => Some(Some(color)),
        Err(reason) => {
            diagnostics.push(error(format!("colors.{key} {reason}")));
            None
        }
    }
}

fn parse_color_field(
    table: &Table,
    key: &str,
    target: &mut Rgba,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<()> {
    if let Some(color) = parse_color_entry(table, key, diagnostics)? {
        *target = color;
    }
    Some(())
}

fn parse_color_group(
    value: Option<&Value>,
    path: &str,
    target: &mut [Rgba; 8],
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<()> {
    let Some(value) = value else { return Some(()) };
    let Some(table) = value.as_table() else {
        diagnostics.push(error(format!("{path} must be a table")));
        return None;
    };
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    warn_unknown(table, &NAMES, path, diagnostics);
    for (index, name) in NAMES.iter().enumerate() {
        let Some(value) = table.get(*name) else {
            continue;
        };
        match parse_color(value) {
            Ok(color) => target[index] = color,
            Err(reason) => {
                diagnostics.push(error(format!("{path}.{name} {reason}")));
                return None;
            }
        }
    }
    Some(())
}

fn parse_color(value: &Value) -> Result<Rgba, &'static str> {
    value.as_str().ok_or("must be a string")?.parse::<Rgba>()
}
