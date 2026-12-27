use std::collections::HashSet;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectConfig {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub agents: Vec<Agent>,
    pub pipelines: Vec<Pipeline>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pipeline {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    pub steps: Vec<PipelineStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub instructions: String,
    #[serde(default, rename = "provider")]
    pub runtime_kind: crate::domain::runtime::RuntimeKind,
    #[serde(default)]
    pub model: Option<crate::domain::runtime::RuntimeModel>,
    pub skill_ids: Vec<String>,
    /// None allows all tools; Some([]) disables all tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<ThinkingLevel>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingLevel {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl Agent {
    pub const TOOLS: &'static [&'static str] =
        &["read", "list", "search", "shell", "write", "edit"];

    pub fn allows_tool(&self, tool: &str) -> bool {
        self.allowed_tools
            .as_ref()
            .is_none_or(|tools| tools.iter().any(|name| name == tool))
    }
}
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStep {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    #[serde(flatten)]
    pub kind: PipelineStepKind,
    #[serde(default)]
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PipelineStepKind {
    Agent {
        agent_id: String,
        #[serde(default)]
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_task: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_seconds: Option<u32>,
    },
    Human,
    Shell {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_seconds: Option<u32>,
    },
}

impl<'de> Deserialize<'de> for PipelineStep {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "type",
            rename_all = "snake_case",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Wire {
            Agent {
                id: String,
                name: String,
                agent_id: String,
                #[serde(default)]
                prompt: String,
                #[serde(default)]
                include_task: Option<bool>,
                #[serde(default)]
                timeout_seconds: Option<u32>,
                #[serde(default)]
                transitions: Vec<Transition>,
                #[serde(default)]
                max_attempts: Option<u32>,
            },
            Human {
                id: String,
                name: String,
                #[serde(default)]
                transitions: Vec<Transition>,
                #[serde(default)]
                max_attempts: Option<u32>,
            },
            Shell {
                id: String,
                name: String,
                command: String,
                #[serde(default)]
                timeout_seconds: Option<u32>,
                #[serde(default)]
                transitions: Vec<Transition>,
                #[serde(default)]
                max_attempts: Option<u32>,
            },
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Agent {
                id,
                name,
                agent_id,
                prompt,
                include_task,
                timeout_seconds,
                transitions,
                max_attempts,
            } => Self {
                id,
                name,
                max_attempts,
                kind: PipelineStepKind::Agent {
                    agent_id,
                    prompt,
                    include_task,
                    timeout_seconds,
                },
                transitions,
            },
            Wire::Human {
                id,
                name,
                transitions,
                max_attempts,
            } => Self {
                id,
                name,
                max_attempts,
                kind: PipelineStepKind::Human,
                transitions,
            },
            Wire::Shell {
                id,
                name,
                command,
                timeout_seconds,
                transitions,
                max_attempts,
            } => Self {
                id,
                name,
                max_attempts,
                kind: PipelineStepKind::Shell {
                    command,
                    timeout_seconds,
                },
                transitions,
            },
        })
    }
}

impl PipelineStep {
    pub fn requires_structured_handoff(&self) -> bool {
        matches!(self.kind, PipelineStepKind::Agent { .. })
    }

    pub fn is_human(&self) -> bool {
        matches!(self.kind, PipelineStepKind::Human)
    }
    pub fn agent_id(&self) -> &str {
        match &self.kind {
            PipelineStepKind::Agent { agent_id, .. } => agent_id,
            _ => "",
        }
    }
    pub fn command(&self) -> Option<&str> {
        match &self.kind {
            PipelineStepKind::Shell { command, .. } => Some(command),
            _ => None,
        }
    }
    pub fn timeout_seconds(&self) -> Option<u32> {
        match self.kind {
            PipelineStepKind::Shell {
                timeout_seconds, ..
            }
            | PipelineStepKind::Agent {
                timeout_seconds, ..
            } => timeout_seconds,
            PipelineStepKind::Human => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Approved,
    Responded,
    Revise,
    Blocked,
    Failed,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub outcome: Outcome,
    // Null is an explicit terminal transition.
    pub to: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub description: String,
    /// Original SKILL.md frontmatter, retained to preserve source-specific metadata.
    #[serde(default)]
    pub metadata: String,
    pub instructions: String,
}

impl ProjectConfig {
    pub const CURRENT: Self = Self {
        schema_version: 7,
        project_id: None,
        agents: Vec::new(),
        pipelines: Vec::new(),
    };

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != Self::CURRENT.schema_version {
            return Err(format!(
                "Unsupported schemaVersion {}; expected 7",
                self.schema_version
            ));
        }
        if let Some(id) = &self.project_id
            && (id.len() != 36
                || !id.bytes().enumerate().all(|(index, byte)| {
                    if matches!(index, 8 | 13 | 18 | 23) {
                        byte == b'-'
                    } else {
                        byte.is_ascii_hexdigit()
                    }
                }))
        {
            return Err("projectId must be a UUID".into());
        }
        ids("pipelines", self.pipelines.iter().map(|x| x.id.as_str()))?;
        let agents = ids("agents", self.agents.iter().map(|x| x.id.as_str()))?;
        for agent in &self.agents {
            nonempty("agent.instructions", &agent.instructions)?;
            if agent.model.as_ref().is_some_and(|model| {
                model.provider.trim().is_empty() || model.model.trim().is_empty()
            }) {
                return Err(format!(
                    "Agent {:?} has an invalid provider or model",
                    agent.id
                ));
            }
            ids("agent.skillIds", agent.skill_ids.iter().map(String::as_str))?;
            if let Some(tools) = &agent.allowed_tools {
                ids("agent.allowedTools", tools.iter().map(String::as_str))?;
                for tool in tools {
                    if !Agent::TOOLS.contains(&tool.as_str()) {
                        return Err(format!("Agent {:?} has unknown tool {tool:?}", agent.id));
                    }
                }
            }
        }
        for pipeline in &self.pipelines {
            let path = format!("pipelines[{}]", pipeline.id);
            if pipeline.steps.is_empty() {
                return Err(format!("{path}.steps must contain at least one step"));
            }
            ids(
                &format!("{path}.steps"),
                pipeline.steps.iter().map(|x| x.id.as_str()),
            )?;
            if pipeline
                .max_attempts
                .is_some_and(|limit| !(1..=1000).contains(&limit))
            {
                return Err(format!("{path}: maxAttempts must be between 1 and 1000"));
            }
            for step in &pipeline.steps {
                let step_path = format!("{path}.steps[{}]", step.id);
                if step.transitions.is_empty() {
                    return Err(format!("{step_path}: at least one transition is required"));
                }
                if step
                    .max_attempts
                    .is_some_and(|limit| !(1..=100).contains(&limit))
                {
                    return Err(format!(
                        "{step_path}: maxAttempts must be between 1 and 100"
                    ));
                }
                nonempty(&format!("{step_path}.name"), &step.name)?;
                match &step.kind {
                    PipelineStepKind::Shell {
                        command,
                        timeout_seconds,
                    } => {
                        nonempty(&format!("{step_path}.command"), command)?;
                        if timeout_seconds.is_some_and(|timeout| !(1..=86400).contains(&timeout)) {
                            return Err(format!(
                                "{step_path}: timeoutSeconds must be between 1 and 86400"
                            ));
                        }
                    }
                    PipelineStepKind::Human => {}
                    PipelineStepKind::Agent {
                        agent_id,
                        timeout_seconds,
                        ..
                    } => {
                        reference(&format!("{step_path}.agentId"), agent_id, &agents)?;
                        if timeout_seconds.is_some_and(|timeout| !(1..=86400).contains(&timeout)) {
                            return Err(format!(
                                "{step_path}: timeoutSeconds must be between 1 and 86400"
                            ));
                        }
                    }
                }
                let mut outcomes = Vec::new();
                for transition in &step.transitions {
                    if step.command().is_some()
                        && !matches!(transition.outcome, Outcome::Completed | Outcome::Failed)
                    {
                        return Err(format!(
                            "{step_path}: shell transitions require completed or failed"
                        ));
                    }
                    let valid_outcome = if step.is_human() {
                        matches!(
                            transition.outcome,
                            Outcome::Approved
                                | Outcome::Responded
                                | Outcome::Rejected
                                | Outcome::Completed
                                | Outcome::Failed
                        )
                    } else if step.command().is_some() {
                        matches!(transition.outcome, Outcome::Completed | Outcome::Failed)
                    } else {
                        matches!(
                            transition.outcome,
                            Outcome::Completed
                                | Outcome::Blocked
                                | Outcome::Failed
                                | Outcome::Revise
                        )
                    };
                    if !valid_outcome {
                        return Err(format!(
                            "{step_path}: outcome is not valid for this step type"
                        ));
                    }
                    if outcomes.contains(&transition.outcome) {
                        return Err(format!("{step_path}: ambiguous outcome transition"));
                    }
                    outcomes.push(transition.outcome.clone());
                    if let Some(target) = &transition.to
                        && !pipeline.steps.iter().any(|s| &s.id == target)
                    {
                        return Err(format!("{step_path}: unknown transition target {target}"));
                    }
                }
            }
        }
        Ok(())
    }
}

fn nonempty(path: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        Err(format!("{path} must not be empty"))
    } else {
        Ok(())
    }
}

fn ids<'a>(path: &str, values: impl Iterator<Item = &'a str>) -> Result<HashSet<&'a str>, String> {
    let mut seen = HashSet::new();
    for id in values {
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Err(format!(
                "{path}: invalid ID {id:?}; use ASCII letters, digits, '-', '_' or '.'"
            ));
        }
        if !seen.insert(id) {
            return Err(format!("{path}: duplicate ID {id:?}"));
        }
    }
    Ok(seen)
}

fn reference(path: &str, id: &str, targets: &HashSet<&str>) -> Result<(), String> {
    if targets.contains(id) {
        Ok(())
    } else {
        Err(format!("{path}: unknown reference {id:?}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSnapshot {
    pub config: ProjectConfig,
    /// Exact bytes read, used as an optimistic concurrency token (not serialized).
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigState {
    Missing,
    Ready(ConfigSnapshot),
    Invalid(String),
}

pub fn parse_config(contents: &str) -> Result<ProjectConfig, String> {
    let config: ProjectConfig = serde_json::from_str(contents)
        .map_err(|error| format!("Invalid project configuration: {error}"))?;
    config.validate()?;
    Ok(config)
}

#[cfg(test)]
mod project_identity_tests {
    use super::parse_config;

    #[test]
    fn outcome_names_deserialize_to_distinct_variants() {
        use super::Outcome;
        for (name, expected) in [
            ("revise", Outcome::Revise),
            ("responded", Outcome::Responded),
            ("rejected", Outcome::Rejected),
        ] {
            assert_eq!(
                serde_json::from_str::<Outcome>(&format!("\"{name}\"")).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn step_type_is_explicit_and_rejects_incompatible_fields() {
        use super::{PipelineStep, PipelineStepKind};
        for (json, kind) in [
            (
                r#"{"id":"a","name":"Agent","type":"agent","agentId":"worker","timeoutSeconds":30}"#,
                PipelineStepKind::Agent {
                    agent_id: "worker".into(),
                    prompt: String::new(),
                    include_task: None,
                    timeout_seconds: Some(30),
                },
            ),
            (
                r#"{"id":"h","name":"Human","type":"human"}"#,
                PipelineStepKind::Human,
            ),
            (
                r#"{"id":"s","name":"Shell","type":"shell","command":"true"}"#,
                PipelineStepKind::Shell {
                    command: "true".into(),
                    timeout_seconds: None,
                },
            ),
        ] {
            let step: PipelineStep = serde_json::from_str(json).unwrap();
            assert_eq!(step.kind, kind);
            assert_eq!(
                serde_json::from_str::<PipelineStep>(&serde_json::to_string(&step).unwrap())
                    .unwrap(),
                step
            );
            let yaml = serde_yaml_ng::to_string(&step).unwrap();
            assert_eq!(
                serde_yaml_ng::from_str::<PipelineStep>(&yaml).unwrap(),
                step
            );
        }
        for invalid in [
            r#"{"id":"a","name":"Agent","agentId":"worker"}"#,
            r#"{"id":"a","name":"Agent","type":"agent","agentId":"worker","human":true}"#,
            r#"{"id":"h","name":"Human","type":"human","agentId":"worker"}"#,
            r#"{"id":"s","name":"Shell","type":"shell","command":"true","agentId":"worker"}"#,
        ] {
            assert!(
                serde_json::from_str::<PipelineStep>(invalid).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn pipeline_global_max_attempts_is_optional_and_validated() {
        let mut config: super::ProjectConfig =
            serde_json::from_str(include_str!("../../tests/fixture_config.json")).unwrap();
        assert_eq!(config.pipelines[0].max_attempts, None);
        config.pipelines[0].max_attempts = Some(2);
        assert!(config.validate().is_ok());
        let wire = serde_json::to_value(&config.pipelines[0]).unwrap();
        assert_eq!(wire["maxAttempts"], 2);
        config.pipelines[0].max_attempts = Some(0);
        assert!(config.validate().unwrap_err().contains("maxAttempts"));
        config.pipelines[0].max_attempts = Some(1001);
        assert!(config.validate().unwrap_err().contains("maxAttempts"));
        let absent: super::Pipeline =
            serde_json::from_value(serde_json::json!({"id":"x", "steps":[]})).unwrap();
        assert_eq!(absent.max_attempts, None);
    }

    #[test]
    fn step_max_attempts_is_optional_and_limited_to_ten() {
        use super::PipelineStep;
        let valid: PipelineStep =
            serde_json::from_str(r#"{"id":"h","name":"Human","type":"human","maxAttempts":2}"#)
                .unwrap();
        assert_eq!(valid.max_attempts, Some(2));
        assert_eq!(
            serde_json::from_str::<PipelineStep>(r#"{"id":"h","name":"Human","type":"human"}"#)
                .unwrap()
                .max_attempts,
            None
        );
        let mut config: super::ProjectConfig =
            serde_json::from_str(include_str!("../../tests/fixture_config.json")).unwrap();
        config.pipelines[0].steps[0].max_attempts = Some(0);
        assert!(
            config
                .validate()
                .unwrap_err()
                .contains("maxAttempts must be between 1 and 100")
        );
        config.pipelines[0].steps[0].max_attempts = Some(1);
        assert!(config.validate().is_ok());
        config.pipelines[0].steps[0].max_attempts = Some(101);
        assert!(
            config
                .validate()
                .unwrap_err()
                .contains("maxAttempts must be between 1 and 100")
        );
        assert!(
            serde_json::from_str::<PipelineStep>(
                r#"{"id":"h","name":"Human","type":"human","maxAttempts":-1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<PipelineStep>(
                r#"{"id":"h","name":"Human","type":"human","maxAttempts":1.5}"#
            )
            .is_err()
        );
    }

    #[test]
    fn shell_and_agent_timeouts_must_be_in_range() {
        let mut config: super::ProjectConfig =
            serde_json::from_str(include_str!("../../tests/fixture_config.json")).unwrap();
        config.pipelines[0].steps[0].kind = super::PipelineStepKind::Agent {
            agent_id: config.agents[0].id.clone(),
            prompt: String::new(),
            include_task: None,
            timeout_seconds: Some(1),
        };
        assert!(config.validate().is_ok());
        config.pipelines[0].steps[0].kind = super::PipelineStepKind::Agent {
            agent_id: config.agents[0].id.clone(),
            prompt: String::new(),
            include_task: None,
            timeout_seconds: Some(86400),
        };
        assert!(config.validate().is_ok());
        for timeout in [0, 86401] {
            config.pipelines[0].steps[0].kind = super::PipelineStepKind::Agent {
                agent_id: config.agents[0].id.clone(),
                prompt: String::new(),
                include_task: None,
                timeout_seconds: Some(timeout),
            };
            assert!(config.validate().is_err());
        }
        config.pipelines[0].steps[0].kind = super::PipelineStepKind::Shell {
            command: "true".into(),
            timeout_seconds: Some(1),
        };
        assert!(config.validate().is_ok());
        for timeout in [0, 86401] {
            config.pipelines[0].steps[0].kind = super::PipelineStepKind::Shell {
                command: "true".into(),
                timeout_seconds: Some(timeout),
            };
            assert!(config.validate().is_err());
        }
    }

    #[test]
    fn tool_configuration_preserves_defaults_and_validates_transitions() {
        let agent = r#"{"id":"planner","instructions":"plan","skillIds":[]}"#;
        let parsed: super::Agent = serde_json::from_str(agent).unwrap();
        assert!(parsed.allowed_tools.is_none());
        assert!(parsed.allows_tool("write"));
        assert!(
            !serde_json::to_string(&parsed)
                .unwrap()
                .contains("allowedTools")
        );

        let explicit = agent.replace("\"skillIds\":[]", "\"skillIds\":[],\"allowedTools\":[]");
        let parsed: super::Agent = serde_json::from_str(&explicit).unwrap();
        assert!(!parsed.allows_tool("write"));
        assert_eq!(
            serde_json::from_str::<super::Agent>(&serde_json::to_string(&parsed).unwrap()).unwrap(),
            parsed
        );
        let pipeline = r#"[{"id":"p","steps":[{"id":"s","name":"Step","type":"agent","agentId":"planner","transitions":[{"outcome":"completed","to":null}]}]}]"#;
        let config =
            format!(r#"{{"schemaVersion":7,"agents":[{explicit}],"pipelines":{pipeline}}}"#);
        assert!(parse_config(&config).is_ok());
        assert!(
            parse_config(&config.replace(
                "\"allowedTools\":[]",
                "\"allowedTools\":[\"report_outcome\"]"
            ))
            .is_err()
        );
        assert!(parse_config(&config.replace(pipeline, "[]")).is_ok());
        assert!(
            parse_config(&config.replace("\"allowedTools\":[]", "\"allowedTools\":[\"unknown\"]"))
                .is_err()
        );
    }

    #[test]
    fn project_id_is_optional_and_validated() {
        let without_id = r#"{"schemaVersion":7,"agents":[],"pipelines":[]}"#;
        assert!(parse_config(without_id).unwrap().project_id.is_none());
        let with_id = r#"{"schemaVersion":7,"projectId":"018f0000-0000-7000-8000-000000000001","agents":[],"pipelines":[]}"#;
        let parsed = parse_config(with_id).unwrap();
        assert_eq!(
            parse_config(&serde_json::to_string(&parsed).unwrap()).unwrap(),
            parsed
        );
        let invalid = with_id.replace("018f0000-0000-7000-8000-000000000001", "../unsafe");
        assert!(parse_config(&invalid).is_err());
    }
}
