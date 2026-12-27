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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pipeline {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    pub steps: Vec<PipelineStep>,
}

impl<'de> Deserialize<'de> for Pipeline {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct CompatiblePipeline {
            id: String,
            steps: Vec<PipelineStep>,
            #[serde(default)]
            max_attempts: Option<u32>,
            #[serde(default, rename = "name")]
            _legacy_name: Option<serde::de::IgnoredAny>,
        }
        let value = CompatiblePipeline::deserialize(deserializer)?;
        Ok(Self {
            id: value.id,
            max_attempts: value.max_attempts,
            steps: value.steps,
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    #[serde(alias = "systemPrompt")]
    pub instructions: String,
    #[serde(default, rename = "provider")]
    pub runtime_kind: crate::domain::runtime::RuntimeKind,
    #[serde(default)]
    pub model: Option<crate::domain::runtime::RuntimeModel>,
    #[serde(default)]
    pub credential_id: Option<String>,
    pub skill_ids: Vec<String>,
    /// None preserves the legacy default; Some([]) disables all tools.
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

    /// Accepted in existing configuration files but never user-configurable.
    pub const LEGACY_CONTROL_TOOLS: &'static [&'static str] = &["report_outcome"];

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
    /// Retained only to deserialize outcomes recorded by older runs.
    Progress,
    Completed,
    Approved,
    Responded,
    #[serde(alias = "revise_build", alias = "revise_plan")]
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
            if agent.credential_id.as_ref().is_some_and(|id| {
                id.is_empty()
                    || !id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
            }) {
                return Err(format!("Agent {:?} has an invalid credential ID", agent.id));
            }
            ids("agent.skillIds", agent.skill_ids.iter().map(String::as_str))?;
            if let Some(tools) = &agent.allowed_tools {
                ids("agent.allowedTools", tools.iter().map(String::as_str))?;
                for tool in tools {
                    if !Agent::TOOLS.contains(&tool.as_str())
                        && !Agent::LEGACY_CONTROL_TOOLS.contains(&tool.as_str())
                    {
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
                    if transition.outcome == Outcome::Progress {
                        return Err(format!(
                            "{step_path}: progress is only supported in historical run data"
                        ));
                    }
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

fn parse_snapshot(mut value: serde_json::Value) -> Result<ProjectConfig, String> {
    if let Some(pipelines) = value
        .get_mut("pipelines")
        .and_then(serde_json::Value::as_array_mut)
    {
        for pipeline in pipelines {
            if let Some(steps) = pipeline
                .get_mut("steps")
                .and_then(serde_json::Value::as_array_mut)
            {
                for step in steps {
                    let Some(object) = step.as_object_mut() else {
                        continue;
                    };
                    if object.contains_key("type") {
                        continue;
                    }
                    let human = match object.remove("human") {
                        None => false,
                        Some(serde_json::Value::Bool(value)) => value,
                        Some(_) => return Err("Invalid legacy step human flag".into()),
                    };
                    let agent = match object.remove("agentId") {
                        None => String::new(),
                        Some(serde_json::Value::String(value)) => value,
                        Some(_) => return Err("Invalid legacy step agentId".into()),
                    };
                    let command = match object.remove("command") {
                        None | Some(serde_json::Value::Null) => None,
                        Some(serde_json::Value::String(value)) => Some(value),
                        Some(_) => return Err("Invalid legacy step command".into()),
                    };
                    let timeout = object.remove("timeoutSeconds");
                    let kind = if let Some(command) = command {
                        if human || !agent.is_empty() {
                            return Err("Invalid legacy shell step".into());
                        }
                        object.insert("command".into(), command.into());
                        if let Some(timeout) = timeout.filter(|value| !value.is_null()) {
                            object.insert("timeoutSeconds".into(), timeout);
                        }
                        "shell"
                    } else if human {
                        if !agent.is_empty() || timeout.is_some_and(|value| !value.is_null()) {
                            return Err("Invalid legacy human step".into());
                        }
                        "human"
                    } else {
                        if timeout.is_some_and(|value| !value.is_null()) {
                            return Err("Invalid legacy agent step".into());
                        }
                        object.insert("agentId".into(), agent.into());
                        "agent"
                    };
                    object.insert("type".into(), kind.into());
                }
            }
        }
    }
    migrate_snapshot_transitions(&mut value);
    parse_config(&value.to_string())
}

fn migrate_snapshot_transitions(value: &mut serde_json::Value) {
    let Some(pipelines) = value
        .get_mut("pipelines")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for pipeline in pipelines {
        let Some(steps) = pipeline
            .get_mut("steps")
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        let ids = steps
            .iter()
            .map(|step| step.get("id").cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        for (index, step) in steps.iter_mut().enumerate() {
            let step_type = step
                .get("type")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            if let Some(edges) = step
                .get_mut("transitions")
                .and_then(serde_json::Value::as_array_mut)
            {
                for edge in edges.iter_mut() {
                    let Some(outcome) = edge.get("outcome").and_then(serde_json::Value::as_str)
                    else {
                        continue;
                    };
                    let canonical = match (step_type.as_deref(), outcome) {
                        (Some("agent"), "approved") => "completed",
                        (Some("human"), "responded") => "responded",
                        (Some("human"), "rejected") => "rejected",
                        (_, "revise_build" | "revise_plan") => "revise",
                        (_, "responded") => "completed",
                        (_, "rejected") => "failed",
                        _ => continue,
                    };
                    edge["outcome"] = serde_json::Value::String(canonical.into());
                }
                // Old role-specific revise edges collapse; keep the first explicit destination.
                let mut outcomes = HashSet::new();
                edges.retain(|edge| {
                    let Some(outcome) = edge.get("outcome").and_then(serde_json::Value::as_str)
                    else {
                        return true;
                    };
                    outcomes.insert(outcome.to_owned())
                });
                if !edges.is_empty() {
                    continue;
                }
            }
            let next = ids
                .get(index + 1)
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let edge = |outcome: &str, to: serde_json::Value| serde_json::json!({"outcome": outcome, "to": to});
            let transitions = match step.get("type").and_then(serde_json::Value::as_str) {
                Some("human") => vec![
                    edge("approved", next.clone()),
                    edge("responded", next),
                    edge("rejected", serde_json::Value::Null),
                ],
                Some("shell") => vec![
                    edge("completed", next),
                    edge("failed", serde_json::Value::Null),
                ],
                _ => vec![edge("completed", next)],
            };
            if let Some(object) = step.as_object_mut() {
                object.insert("transitions".into(), serde_json::Value::Array(transitions));
            }
        }
    }
}

/// Read historical snapshots without accepting legacy step syntax in new configuration.
pub fn deserialize_snapshot<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ProjectConfig, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    parse_snapshot(value).map_err(serde::de::Error::custom)
}

pub fn deserialize_optional_snapshot<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ProjectConfig>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    value
        .map(|value| parse_snapshot(value).map_err(serde::de::Error::custom))
        .transpose()
}

pub fn parse_config(contents: &str) -> Result<ProjectConfig, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct LegacyConfig {
        schema_version: u32,
    }

    // Only the exact v1 marker is migrated. Never discard unknown legacy data.
    if let Ok(legacy) = serde_json::from_str::<LegacyConfig>(contents)
        && legacy.schema_version == 1
    {
        return Ok(ProjectConfig::CURRENT);
    }
    let mut value: serde_json::Value = serde_json::from_str(contents)
        .map_err(|error| format!("Invalid project configuration: {error}"))?;
    if value
        .get("pipelines")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|pipeline| pipeline.get("steps").and_then(serde_json::Value::as_array))
        .flatten()
        .filter_map(|step| {
            step.get("transitions")
                .and_then(serde_json::Value::as_array)
        })
        .flatten()
        .filter_map(|edge| edge.get("outcome").and_then(serde_json::Value::as_str))
        .any(|outcome| matches!(outcome, "revise_build" | "revise_plan"))
    {
        return Err(
            "Legacy outcomes are not supported in new pipeline configuration; use revise".into(),
        );
    }
    if value
        .get("skills")
        .and_then(serde_json::Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        value.as_object_mut().unwrap().remove("skills");
    }
    // Early external-work snapshots used a per-step execution mode. Execution is
    // now selected by the host, but those snapshots must remain resumable.
    if let Some(pipelines) = value
        .get_mut("pipelines")
        .and_then(serde_json::Value::as_array_mut)
    {
        for pipeline in pipelines {
            if let Some(steps) = pipeline
                .get_mut("steps")
                .and_then(serde_json::Value::as_array_mut)
            {
                for step in steps {
                    if let Some(step) = step.as_object_mut()
                        && let Some(execution) = step.remove("execution")
                        && !matches!(execution.as_str(), Some("inline" | "subagent"))
                    {
                        return Err("Unknown legacy step execution mode".into());
                    }
                }
            }
        }
    }
    // Rules were folded into the system prompt. Accept and discard the removed
    // field so existing project configurations remain loadable.
    if let Some(agents) = value
        .get_mut("agents")
        .and_then(serde_json::Value::as_array_mut)
    {
        for agent in agents {
            if let Some(agent) = agent.as_object_mut() {
                agent.remove("rules");
            }
        }
    }
    if matches!(value["schemaVersion"].as_u64(), Some(2..=6)) {
        return Err(
            "Legacy runtime profiles are no longer supported; update the project configuration"
                .into(),
        );
    }
    let config: ProjectConfig = serde_json::from_value(value)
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
        for (legacy, expected) in [
            ("revise_build", Outcome::Revise),
            ("revise_plan", Outcome::Revise),
            ("responded", Outcome::Responded),
            ("rejected", Outcome::Rejected),
        ] {
            assert_eq!(
                serde_json::from_str::<Outcome>(&format!("\"{legacy}\"")).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn legacy_outcome_names_are_rejected_in_new_configuration() {
        let config = serde_json::json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker","systemPrompt":"work","skillIds":[]}],
            "pipelines": [{"id":"p","steps":[{"id":"a","name":"A","type":"agent","agentId":"worker","transitions":[{"outcome":"revise_build","to":null}]}]}]
        });
        assert!(
            parse_config(&config.to_string())
                .unwrap_err()
                .contains("Legacy outcomes are not supported")
        );
    }

    #[test]
    fn historical_outcome_migration_uses_step_type_context() {
        let mut snapshot = serde_json::json!({
            "pipelines": [{"steps": [
                {"id":"review", "type":"agent", "transitions":[
                    {"outcome":"approved", "to":"approval"},
                    {"outcome":"revise_build", "to":"build"},
                    {"outcome":"revise_plan", "to":"plan"}
                ]},
                {"id":"help", "type":"human", "transitions":[
                    {"outcome":"responded", "to":"build"},
                    {"outcome":"rejected", "to":null}
                ]}
            ]}]
        });
        super::migrate_snapshot_transitions(&mut snapshot);
        let steps = snapshot["pipelines"][0]["steps"].as_array().unwrap();
        assert_eq!(steps[0]["transitions"].as_array().unwrap().len(), 2);
        assert_eq!(steps[0]["transitions"][0]["outcome"], "completed");
        assert_eq!(steps[0]["transitions"][1]["outcome"], "revise");
        assert_eq!(steps[1]["transitions"][0]["outcome"], "responded");
        assert_eq!(steps[1]["transitions"][1]["outcome"], "rejected");

        let mut snapshot: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixture_config.json")).unwrap();
        snapshot["pipelines"][0]["steps"][1]["transitions"] = serde_json::json!([
            {"outcome":"approved", "to":null},
            {"outcome":"revise_build", "to":"write"},
            {"outcome":"revise_plan", "to":"write"}
        ]);
        let parsed = super::parse_snapshot(snapshot).unwrap();
        assert_eq!(parsed.pipelines[0].steps[1].transitions.len(), 2);
        assert_eq!(
            parsed.pipelines[0].steps[1].transitions[0].outcome,
            super::Outcome::Completed
        );
        assert_eq!(
            parsed.pipelines[0].steps[1].transitions[1].outcome,
            super::Outcome::Revise
        );
    }

    #[test]
    fn legacy_run_snapshots_are_read_and_written_with_explicit_types() {
        use crate::domain::pipeline::PipelineRun;
        let snapshot = serde_json::json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"work", "skillIds":[]}],
            "pipelines": [{"id":"p", "steps":[
                {"id":"a", "name":"Agent", "agentId":"worker", "human":false},
                {"id":"h", "name":"Human", "agentId":"", "human":true},
                {"id":"s", "name":"Shell", "agentId":"", "human":false, "command":"true", "timeoutSeconds":2}
            ]}]
        });
        let run = serde_json::json!({"id":"run", "pipelineId":"p", "task":"task", "startedAt":"now", "endedAt":null, "durationMs":null, "status":"running", "steps":[], "configSnapshot":snapshot});
        let parsed: PipelineRun = serde_json::from_value(run.clone()).unwrap();
        let saved = serde_json::to_value(parsed).unwrap();
        let steps = saved["configSnapshot"]["pipelines"][0]["steps"]
            .as_array()
            .unwrap();
        assert_eq!(
            steps
                .iter()
                .map(|step| step["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["agent", "human", "shell"]
        );
        assert!(steps.iter().all(|step| step.get("human").is_none()));
        assert!(
            steps
                .iter()
                .all(|step| !step["transitions"].as_array().unwrap().is_empty())
        );
        assert_eq!(steps[0]["transitions"][0]["to"], "h");
        assert_eq!(steps[1]["transitions"][0]["to"], "s");
        assert_eq!(steps[2]["transitions"][0]["to"], serde_json::Value::Null);
        let mut invalid = run;
        invalid["configSnapshot"]["pipelines"][0]["steps"][1]["agentId"] = "worker".into();
        assert!(serde_json::from_value::<PipelineRun>(invalid).is_err());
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
        let agent = r#"{"id":"planner","systemPrompt":"plan","skillIds":[]}"#;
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
            .is_ok()
        );
        assert!(parse_config(&config.replace(pipeline, "[]")).is_ok());
        assert!(
            parse_config(&config.replace("\"allowedTools\":[]", "\"allowedTools\":[\"unknown\"]"))
                .is_err()
        );
    }

    #[test]
    fn accepts_legacy_configs_and_preserves_valid_project_ids() {
        let legacy = r#"{"schemaVersion":7,"agents":[],"pipelines":[]}"#;
        assert!(parse_config(legacy).unwrap().project_id.is_none());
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
