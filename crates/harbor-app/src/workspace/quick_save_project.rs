//! Review-only project correction state. Editors never directly authorize a save.
use super::*;
use harbor_config::{ProjectEnvironment, ProjectRecipe};

#[derive(Clone)]
pub struct ProjectReview {
    pub kind: String,
    pub target: TextEditingController,
    pub directory: TextEditingController,
    pub applied: Option<ProjectRecipe>,
    pub include_agent: bool,
    pub checked_arguments: bool,
    pub changed: bool,
    pub correction_error: Option<String>,
    pub editing: bool,
}
impl ProjectReview {
    pub fn location_valid(project: &ProjectRecipe) -> bool {
        ProjectRecipe {
            environment: project.environment.clone(),
            directory: project.directory.clone(),
            agent: None,
        }
        .validate()
        .is_ok()
    }

    /// Returns whether the applied project's recognized agent arguments contain suspected credentials.
    pub fn agent_has_suspected_credentials(&self) -> bool {
        self.applied
            .as_ref()
            .and_then(|project| project.agent.as_ref())
            .is_some_and(|agent| harbor_config::project::suspected_credentials(&agent.args))
    }

    pub(super) fn new(project: Option<ProjectRecipe>) -> Self {
        // Invalid recognition must be corrected, but agent safety is a separate gate.
        let editing = project
            .as_ref()
            .is_none_or(|project| !Self::location_valid(project));
        Self {
            editing,
            kind: project
                .as_ref()
                .map_or("pwsh", |p| p.environment.kind())
                .into(),
            target: TextEditingController::new(
                project.as_ref().map_or("", |p| p.environment.target()),
            ),
            directory: TextEditingController::new(
                project.as_ref().map_or("", |p| p.directory.as_str()),
            ),
            applied: project,
            include_agent: true,
            checked_arguments: false,
            changed: false,
            correction_error: None,
        }
    }
    pub(super) fn retire_editors(&mut self) {
        self.target = TextEditingController::new(self.target.text());
        self.directory = TextEditingController::new(self.directory.text());
    }
    pub(super) fn clear_editors(&self) {
        self.target.set_text("");
        self.directory.set_text("");
    }
    pub fn pending_correction(&self) -> bool {
        self.applied.as_ref().is_none_or(|p| {
            p.environment.kind() != self.kind
                || p.environment.target() != self.target.text()
                || p.directory != self.directory.text()
        })
    }
    pub fn recipe(&self) -> Result<ProjectRecipe, &'static str> {
        if self.target.value().composition.is_some() || self.directory.value().composition.is_some()
        {
            return Err("Finish composing the context correction first");
        }
        if self.pending_correction() {
            return Err("Unknown or edited context: confirm the launch location before saving");
        }
        let mut recipe = self
            .applied
            .clone()
            .ok_or("Current environment/directory is unknown")?;
        if !self.include_agent {
            recipe.agent = None;
        }
        recipe.validate()?;
        if recipe.agent.is_some() && !self.checked_arguments {
            return Err("Review agent arguments and confirm they contain no credentials");
        }
        Ok(recipe)
    }
    pub fn apply(&mut self) -> Result<(), &'static str> {
        if self.target.value().composition.is_some() || self.directory.value().composition.is_some()
        {
            return Err("Finish composing the correction first");
        }
        let environment = ProjectEnvironment::new(&self.kind, &self.target.text()).ok_or(
            "Enter a valid environment target (SSH config alias/user@host or WSL distribution)",
        )?;
        let mut recipe = ProjectRecipe {
            environment,
            directory: self.directory.text(),
            agent: None,
        };
        recipe.validate()?;
        // An environment correction never borrows a different environment's agent record.
        if let Some(previous) = &self.applied
            && previous.environment == recipe.environment
        {
            recipe.agent = previous.agent.clone();
        }
        self.applied = Some(recipe);
        self.changed = true;
        self.checked_arguments = false;
        self.editing = false;
        // Unmounted editors must not deliver late clipboard/IME edits to the summary.
        self.retire_editors();
        Ok(())
    }
}
