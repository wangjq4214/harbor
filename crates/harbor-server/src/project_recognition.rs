//! OSC 777 wire-protocol parser and per-terminal project/agent recognition state.

use std::collections::BTreeMap;

use harbor_config::project::{AgentInvocation, ProjectEnvironment, ProjectRecipe};

/// Only decoded metadata; Debug never includes argument values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProjectEvent {
    Unknown,
    Context {
        environment: ProjectEnvironment,
        directory: String,
    },
    Agent {
        environment: ProjectEnvironment,
        directory: String,
        invocation: AgentInvocation,
    },
    Record {
        environment: ProjectEnvironment,
        directory: String,
        invocation: AgentInvocation,
    },
}

impl ProjectEvent {
    /// OSC 777;harbor;1;{busy|context|agent};HEX(kind);HEX(target);HEX(cwd)[;HEX(agent);HEX(argv)...]
    pub(crate) fn parse(payload: &[u8]) -> Self {
        fn decode(value: &str) -> Option<String> {
            if !value.len().is_multiple_of(2) {
                return None;
            }
            let bytes = value
                .as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    let hi = (pair[0] as char).to_digit(16)?;
                    let lo = (pair[1] as char).to_digit(16)?;
                    Some((hi * 16 + lo) as u8)
                })
                .collect::<Option<Vec<_>>>()?;
            let text = String::from_utf8(bytes).ok()?;
            (!text.contains('\0')).then_some(text)
        }
        fn parse(payload: &[u8]) -> Option<ProjectEvent> {
            if payload.len() > 4000 {
                return None;
            }
            let text = std::str::from_utf8(payload).ok()?;
            let mut parts = text.strip_prefix("harbor;1;")?.split(';');
            let action = parts.next()?;
            if action == "busy" && parts.next().is_none() {
                return Some(ProjectEvent::Unknown);
            }
            let kind = decode(parts.next()?)?;
            let target = decode(parts.next()?)?;
            let directory = decode(parts.next()?)?;
            let environment = ProjectEnvironment::new(&kind, &target)?;
            ProjectRecipe {
                environment: environment.clone(),
                directory: directory.clone(),
                agent: None,
            }
            .validate()
            .ok()?;
            match action {
                "context" if parts.next().is_none() => Some(ProjectEvent::Context {
                    environment,
                    directory,
                }),
                "agent" | "record" => {
                    let program = decode(parts.next()?)?;
                    let args = parts.map(decode).collect::<Option<Vec<_>>>()?;
                    let invocation = AgentInvocation { program, args };
                    invocation.valid().then_some(if action == "agent" {
                        ProjectEvent::Agent {
                            environment,
                            directory,
                            invocation,
                        }
                    } else {
                        ProjectEvent::Record {
                            environment,
                            directory,
                            invocation,
                        }
                    })
                }
                _ => None,
            }
        }
        parse(payload).unwrap_or(Self::Unknown)
    }
}

/// One per terminal, never global. Bounded environment records; evicted records are unknown.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProjectRecognition {
    current: Option<(ProjectEnvironment, String)>,
    agents: BTreeMap<ProjectEnvironment, AgentInvocation>,
}

impl ProjectRecognition {
    pub(crate) fn apply(&mut self, event: ProjectEvent) {
        let is_current = matches!(event, ProjectEvent::Agent { .. });
        match event {
            ProjectEvent::Unknown => self.current = None,
            ProjectEvent::Context {
                environment,
                directory,
            } => self.current = Some((environment, directory)),
            ProjectEvent::Agent {
                environment,
                directory,
                invocation,
            }
            | ProjectEvent::Record {
                environment,
                directory,
                invocation,
            } => {
                if self.agents.len() >= 16 && !self.agents.contains_key(&environment) {
                    self.agents.clear();
                }
                self.agents.insert(environment.clone(), invocation);
                self.current = is_current.then_some((environment, directory));
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Option<ProjectRecipe> {
        let (environment, directory) = self.current.as_ref()?;
        Some(ProjectRecipe {
            environment: environment.clone(),
            directory: directory.clone(),
            agent: self.agents.get(environment).cloned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_is_bounded_secret_redacted_and_environment_scoped() {
        let hex = |s: &str| {
            s.as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let event = |action: &str, kind: &str, target: &str, cwd: &str, args: &[&str]| {
            let fields = [kind, target, cwd]
                .into_iter()
                .chain(args.iter().copied())
                .map(hex)
                .collect::<Vec<_>>()
                .join(";");
            ProjectEvent::parse(format!("harbor;1;{action};{fields}").as_bytes())
        };
        let mut state = ProjectRecognition::default();
        state.apply(event(
            "agent",
            "ssh",
            "one",
            "/before",
            &["pi", "", "a b", "--resume"],
        ));
        let running = state.snapshot().unwrap();
        state.apply(ProjectEvent::Unknown);
        assert!(state.snapshot().is_none());
        state.apply(event("context", "ssh", "one", "/after", &[]));
        let exited = state.snapshot().unwrap();
        assert_eq!(running.agent, exited.agent);
        assert_eq!(exited.directory, "/after");
        state.apply(event("context", "ssh", "two", "/other", &[]));
        assert!(state.snapshot().unwrap().agent.is_none());
        state.apply(event(
            "record",
            "ssh",
            "one",
            "/before",
            &["codex", "--token", "synthetic-private"],
        ));
        assert!(state.snapshot().is_none());
        state.apply(event("context", "ssh", "one", "/now", &[]));
        assert_eq!(state.snapshot().unwrap().agent.unwrap().program, "codex");
        assert!(!format!("{state:?}").contains("synthetic-private"));
        assert!(state.snapshot().unwrap().validate().is_err());
        assert!(ProjectRecognition::default().snapshot().is_none());
        for malformed in [
            "harbor;1;context;ff;;ab".to_owned(),
            "harbor;1;other".into(),
            "x".repeat(4001),
        ] {
            state.apply(ProjectEvent::parse(malformed.as_bytes()));
            assert!(state.snapshot().is_none());
        }
    }
}
