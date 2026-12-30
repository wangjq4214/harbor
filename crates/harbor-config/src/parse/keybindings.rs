use toml::Value;

use crate::{Diagnostic, RawKeybinding, RawKeybindings};

use super::helpers::error;

pub(super) fn parse_keybindings(
    value: Option<&Value>,
    settings: &mut RawKeybindings,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(value) = value else { return };
    let Some(namespaces) = value.as_table() else {
        invalidate_keybindings(
            settings,
            diagnostics,
            "keybindings must be a table of namespace tables",
        );
        return;
    };

    for (namespace, value) in namespaces {
        let path = format!("keybindings.{namespace}");
        let Some(commands) = value.as_table() else {
            invalidate_keybindings(
                settings,
                diagnostics,
                format!("{path} must be a table of command tables"),
            );
            continue;
        };

        for (command, value) in commands {
            let path = format!("{path}.{command}");
            let Some(command_table) = value.as_table() else {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path} must be a table containing `bindings`"),
                );
                continue;
            };
            for field in command_table
                .keys()
                .filter(|field| field.as_str() != "bindings")
            {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.{field} is not a supported keybinding field"),
                );
            }

            let Some(value) = command_table.get("bindings") else {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.bindings is required"),
                );
                continue;
            };
            let Some(records) = value.as_array() else {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.bindings must be an array of binding records"),
                );
                continue;
            };

            let mut bindings = Vec::with_capacity(records.len());
            for (index, record) in records.iter().enumerate() {
                if let Some(binding) =
                    parse_raw_keybinding(record, &path, index, settings, diagnostics)
                {
                    bindings.push(binding);
                }
            }
            settings
                .entries
                .insert(format!("{namespace}.{command}"), bindings);
        }
    }
}

fn parse_raw_keybinding(
    value: &Value,
    command_path: &str,
    index: usize,
    settings: &mut RawKeybindings,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<RawKeybinding> {
    let path = format!("{command_path}.bindings[{index}]");
    let Some(record) = value.as_table() else {
        invalidate_keybindings(
            settings,
            diagnostics,
            format!("{path} must be a table with `modifiers` and `key`"),
        );
        return None;
    };
    let mut structurally_valid = true;
    for field in record
        .keys()
        .filter(|field| !matches!(field.as_str(), "modifiers" | "key"))
    {
        invalidate_keybindings(
            settings,
            diagnostics,
            format!("{path}.{field} is not a supported binding field"),
        );
        structurally_valid = false;
    }

    let modifiers = match record.get("modifiers").and_then(Value::as_array) {
        Some(values) => match values
            .iter()
            .map(Value::as_str)
            .map(|value| value.map(str::to_owned))
            .collect::<Option<Vec<_>>>()
        {
            Some(modifiers) => modifiers,
            None => {
                invalidate_keybindings(
                    settings,
                    diagnostics,
                    format!("{path}.modifiers must be an array of strings"),
                );
                structurally_valid = false;
                Vec::new()
            }
        },
        None => {
            invalidate_keybindings(
                settings,
                diagnostics,
                format!("{path}.modifiers must be an array of strings"),
            );
            structurally_valid = false;
            Vec::new()
        }
    };
    let key = match record.get("key").and_then(Value::as_str) {
        Some(key) => key.to_owned(),
        None => {
            invalidate_keybindings(
                settings,
                diagnostics,
                format!("{path}.key must be a string"),
            );
            structurally_valid = false;
            String::new()
        }
    };

    structurally_valid.then_some(RawKeybinding { modifiers, key })
}

fn invalidate_keybindings(
    settings: &mut RawKeybindings,
    diagnostics: &mut Vec<Diagnostic>,
    message: impl Into<String>,
) {
    settings.valid = false;
    diagnostics.push(error(format!(
        "{}; using keybinding defaults",
        message.into()
    )));
}
