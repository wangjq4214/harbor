//! Add one independent recipe with lossless TOML editing; preserve comments and unrelated settings.
use crate::{ProfileId, SessionProfile, SettingsLoad, candidate_from_source};
use std::path::Path;
use toml::{Table, Value};

pub fn append_profile(
    path: &Path,
    source: &str,
    profile: &SessionProfile,
) -> Result<(String, SettingsLoad), &'static str> {
    let current = candidate_from_source(path, source)
        .map_err(|_| "Configuration is invalid; correct it before saving")?;
    let name = profile.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err("Enter a non-empty name without control characters");
    }
    if current.settings.profiles.values().any(|p| p.name == name) {
        return Err("A preset with this name already exists");
    }
    let id = (1_u64..)
        .map(|n| format!("saved-{n}"))
        .find(|id| !current.settings.profiles.contains_key(id.as_str()))
        .unwrap();
    let mut recipe = Table::new();
    recipe.insert("name".into(), Value::String(name.into()));
    recipe.insert(
        "program".into(),
        Value::String(
            profile
                .launch
                .program
                .clone()
                .ok_or("Source launch program unavailable")?,
        ),
    );
    recipe.insert(
        "args".into(),
        Value::Array(
            profile
                .launch
                .args
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    if let Some(path) = &profile.launch.directory {
        recipe.insert(
            "directory".into(),
            Value::String(
                path.to_str()
                    .ok_or("Source directory is not Unicode")?
                    .into(),
            ),
        );
    }
    if !profile.launch.environment.is_empty() {
        recipe.insert(
            "environment".into(),
            Value::Table(
                profile
                    .launch
                    .environment
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect(),
            ),
        );
    }
    if let Some(project) = &profile.project {
        project.validate()?;
        recipe.insert("project".into(), project.value());
    }
    let addition = toml::to_string(&recipe).map_err(|_| "Could not serialize preset")?;
    let mut document = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| "Could not preserve configuration document")?;
    let addition = addition
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| "Could not serialize preset")?;
    if !document.contains_key("profiles") {
        document.insert("profiles", toml_edit::Item::Table(toml_edit::Table::new()));
    }
    document["profiles"]
        .as_table_like_mut()
        .ok_or("Profiles must be a table")?
        .insert(&id, toml_edit::Item::Table(addition.into_table()));
    let result = document.to_string();
    let loaded = candidate_from_source(path, &result)
        .map_err(|_| "Could not add preset to this document")?;
    let saved = &loaded.settings.profiles[&ProfileId::new(id).unwrap()];
    if saved.name != name || saved.launch != profile.launch || saved.project != profile.project {
        return Err("Saved recipe did not validate unchanged");
    }
    Ok((result, loaded))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShellSettings;
    #[test]
    fn append_retains_comments_settings_and_literal_recipe_and_rejects_duplicates() {
        let path = std::env::current_dir().unwrap().join("config.toml");
        let source = "# do not erase\n[shell]\nprogram = 'cmd.exe' # ordinary\n[profiles.old]\nname='Old'\nprogram='cmd.exe'\n";
        let profile = SessionProfile {
            project: None,
            integration: None,
            exit_behavior: None,
            name: "New\" 名".into(),
            launch: ShellSettings {
                program: Some("cmd.exe".into()),
                args: vec!["".into(), "a b".into(), "quote\"\\".into()],
                directory: Some(std::env::current_dir().unwrap()),
                environment: [("SYNTHETIC".into(), "literal $HOME".into())].into(),
                integration: true,
                exit_behavior: crate::ExitBehavior::Close,
            },
        };
        let (text, loaded) = append_profile(&path, source, &profile).unwrap();
        assert!(text.contains("# do not erase\n[shell]\nprogram = 'cmd.exe' # ordinary"));
        assert!(text.contains("[profiles.old]\nname='Old'\nprogram='cmd.exe'"));
        assert_eq!(loaded.settings.shell.program.as_deref(), Some("cmd.exe"));
        assert_eq!(loaded.settings.profiles.len(), 2);
        assert!(append_profile(&path, &text, &profile).is_err());
        assert!(append_profile(&path, "not [toml", &profile).is_err());
        let inline = "# keep\nprofiles = { old = { name = 'Old', program = 'cmd.exe' } } # inline comment\n[font]\nsize = 16.0 # unrelated\n";
        let (text, loaded) = append_profile(&path, inline, &profile).unwrap();
        assert!(text.contains("# keep"));
        assert!(text.contains("# inline comment"));
        assert!(text.contains("size = 16.0 # unrelated"));
        assert_eq!(loaded.settings.profiles.len(), 2);
        assert!(!format!("{loaded:?}").contains("literal $HOME"));
    }

    #[test]
    fn append_persists_valid_project_and_rejects_invalid_project() {
        use crate::{AgentInvocation, ProjectEnvironment, ProjectRecipe};

        let path = std::env::current_dir().unwrap().join("config.toml");
        let project = ProjectRecipe {
            environment: ProjectEnvironment::Wsl {
                distribution: "Ubuntu".into(),
            },
            directory: "/home/dev/repo".into(),
            agent: Some(AgentInvocation {
                program: "codex".into(),
                args: vec!["--model".into(), "gpt-5".into()],
            }),
        };
        let mut profile = SessionProfile {
            project: Some(project.clone()),
            integration: None,
            exit_behavior: None,
            name: "WSL Codex".into(),
            launch: ShellSettings {
                program: Some("wsl.exe".into()),
                args: vec![],
                directory: None,
                environment: Default::default(),
                integration: true,
                exit_behavior: crate::ExitBehavior::Close,
            },
        };

        let (text, loaded) = append_profile(&path, "", &profile).unwrap();
        let saved = loaded
            .settings
            .profiles
            .get(&ProfileId::new("saved-1").unwrap())
            .expect("saved-1 created when [profiles] was absent");
        assert_eq!(saved.project.as_ref(), Some(&project));
        assert_eq!(saved.name, "WSL Codex");

        // Second save must increment past existing saved-1 without collision.
        profile.name = "WSL Codex 2".into();
        let (_text2, loaded2) = append_profile(&path, &text, &profile).unwrap();
        assert!(
            loaded2
                .settings
                .profiles
                .contains_key(&ProfileId::new("saved-2").unwrap())
        );

        // Invalid project (relative path for WSL) must be rejected.
        profile.name = "Invalid Project".into();
        profile.project = Some(ProjectRecipe {
            environment: ProjectEnvironment::LocalPwsh,
            directory: "relative/path".into(),
            agent: None,
        });
        assert!(append_profile(&path, "", &profile).is_err());
    }

    #[test]
    fn append_rejects_invalid_names_missing_program_and_non_table_profiles() {
        let path = std::env::current_dir().unwrap().join("config.toml");
        let base = SessionProfile {
            project: None,
            integration: None,
            exit_behavior: None,
            name: "Valid".into(),
            launch: ShellSettings {
                program: Some("cmd.exe".into()),
                ..Default::default()
            },
        };

        for bad_name in ["", "   ", "bad\nname", "tab\tname"] {
            let mut profile = base.clone();
            profile.name = bad_name.into();
            assert!(
                append_profile(&path, "", &profile).is_err(),
                "expected error for name {bad_name:?}"
            );
        }

        let mut no_program = base.clone();
        no_program.launch.program = None;
        assert!(append_profile(&path, "", &no_program).is_err());

        // Non-table `profiles` key in source document is rejected as invalid config/table.
        assert!(append_profile(&path, "profiles = \"oops\"\n", &base).is_err());
    }
}
