use baton_core::domain::{
    project as domain,
    runtime::{RuntimeKind as CoreRuntimeKind, RuntimeModel as CoreRuntimeModel},
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectConfig {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    pub agents: Vec<Agent>,
    pub pipelines: Vec<Pipeline>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    #[serde(alias = "systemPrompt")]
    pub instructions: String,
    #[serde(rename = "provider", default)]
    #[ts(rename = "provider")]
    pub runtime_kind: RuntimeKind,
    #[serde(with = "agent_model")]
    #[ts(type = "string | null")]
    pub model: Option<RuntimeModel>,
    pub credential_id: Option<String>,
    pub skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(
        optional,
        type = "\"off\" | \"minimal\" | \"low\" | \"medium\" | \"high\" | \"xhigh\" | \"max\""
    )]
    pub thinking_level: Option<domain::ThinkingLevel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pipeline {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_attempts: Option<u32>,
    pub steps: Vec<PipelineStep>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct PipelineStep {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_attempts: Option<u32>,
    #[serde(flatten)]
    pub kind: PipelineStepKind,
    #[serde(default)]
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[ts(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PipelineStepKind {
    Agent {
        agent_id: String,
        #[serde(default)]
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        include_task: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        timeout_seconds: Option<u32>,
    },
    Human,
    Shell {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        timeout_seconds: Option<u32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Progress,
    Completed,
    Approved,
    Responded,
    Revise,
    Blocked,
    Failed,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub outcome: Outcome,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub metadata: String,
    pub instructions: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeKind {
    #[default]
    Rig,
    Fake,
    Pi,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeModel {
    pub provider: String,
    pub model: String,
}

mod agent_model {
    use super::{CoreRuntimeModel, RuntimeModel};
    use serde::{Deserialize, Serialize};

    pub fn serialize<S: serde::Serializer>(
        model: &Option<RuntimeModel>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        model
            .as_ref()
            .map(|model| CoreRuntimeModel {
                provider: model.provider.clone(),
                model: model.model.clone(),
            })
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<RuntimeModel>, D::Error> {
        Ok(Option::<CoreRuntimeModel>::deserialize(deserializer)?.map(Into::into))
    }
}

impl From<domain::ProjectConfig> for ProjectConfig {
    fn from(value: domain::ProjectConfig) -> Self {
        Self {
            schema_version: value.schema_version,
            project_id: value.project_id,
            agents: value.agents.into_iter().map(Into::into).collect(),
            pipelines: value.pipelines.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<ProjectConfig> for domain::ProjectConfig {
    fn from(value: ProjectConfig) -> Self {
        Self {
            schema_version: value.schema_version,
            project_id: value.project_id,
            agents: value.agents.into_iter().map(Into::into).collect(),
            pipelines: value.pipelines.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<domain::Agent> for Agent {
    fn from(value: domain::Agent) -> Self {
        Self {
            allowed_tools: value.allowed_tools,
            thinking_level: value.thinking_level,
            id: value.id,
            instructions: value.instructions,
            runtime_kind: value.runtime_kind.into(),
            model: value.model.map(Into::into),
            credential_id: value.credential_id,
            skill_ids: value.skill_ids,
        }
    }
}

impl From<Agent> for domain::Agent {
    fn from(value: Agent) -> Self {
        Self {
            allowed_tools: value.allowed_tools,
            thinking_level: value.thinking_level,
            id: value.id,
            instructions: value.instructions,
            runtime_kind: value.runtime_kind.into(),
            model: value.model.map(Into::into),
            credential_id: value.credential_id,
            skill_ids: value.skill_ids,
        }
    }
}

impl From<domain::Pipeline> for Pipeline {
    fn from(value: domain::Pipeline) -> Self {
        Self {
            id: value.id,
            max_attempts: value.max_attempts,
            steps: value.steps.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Pipeline> for domain::Pipeline {
    fn from(value: Pipeline) -> Self {
        Self {
            id: value.id,
            max_attempts: value.max_attempts,
            steps: value.steps.into_iter().map(Into::into).collect(),
        }
    }
}

impl<'de> Deserialize<'de> for PipelineStep {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        domain::PipelineStep::deserialize(deserializer).map(Into::into)
    }
}

impl From<domain::PipelineStep> for PipelineStep {
    fn from(value: domain::PipelineStep) -> Self {
        Self {
            id: value.id,
            name: value.name,
            max_attempts: value.max_attempts,
            kind: match value.kind {
                domain::PipelineStepKind::Agent {
                    agent_id,
                    prompt,
                    include_task,
                    timeout_seconds,
                } => PipelineStepKind::Agent {
                    agent_id,
                    prompt,
                    include_task,
                    timeout_seconds,
                },
                domain::PipelineStepKind::Human => PipelineStepKind::Human,
                domain::PipelineStepKind::Shell {
                    command,
                    timeout_seconds,
                } => PipelineStepKind::Shell {
                    command,
                    timeout_seconds,
                },
            },
            transitions: value.transitions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<PipelineStep> for domain::PipelineStep {
    fn from(value: PipelineStep) -> Self {
        Self {
            id: value.id,
            name: value.name,
            max_attempts: value.max_attempts,
            kind: match value.kind {
                PipelineStepKind::Agent {
                    agent_id,
                    prompt,
                    include_task,
                    timeout_seconds,
                } => domain::PipelineStepKind::Agent {
                    agent_id,
                    prompt,
                    include_task,
                    timeout_seconds,
                },
                PipelineStepKind::Human => domain::PipelineStepKind::Human,
                PipelineStepKind::Shell {
                    command,
                    timeout_seconds,
                } => domain::PipelineStepKind::Shell {
                    command,
                    timeout_seconds,
                },
            },
            transitions: value.transitions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<domain::Outcome> for Outcome {
    fn from(value: domain::Outcome) -> Self {
        match value {
            domain::Outcome::Progress => Self::Progress,
            domain::Outcome::Completed => Self::Completed,
            domain::Outcome::Approved => Self::Approved,
            domain::Outcome::Responded => Self::Responded,
            domain::Outcome::Revise => Self::Revise,
            domain::Outcome::Blocked => Self::Blocked,
            domain::Outcome::Failed => Self::Failed,
            domain::Outcome::Rejected => Self::Rejected,
        }
    }
}

impl From<Outcome> for domain::Outcome {
    fn from(value: Outcome) -> Self {
        match value {
            Outcome::Progress => Self::Progress,
            Outcome::Completed => Self::Completed,
            Outcome::Approved => Self::Approved,
            Outcome::Responded => Self::Responded,
            Outcome::Revise => Self::Revise,
            Outcome::Blocked => Self::Blocked,
            Outcome::Failed => Self::Failed,
            Outcome::Rejected => Self::Rejected,
        }
    }
}

impl From<domain::Transition> for Transition {
    fn from(value: domain::Transition) -> Self {
        Self {
            outcome: value.outcome.into(),
            to: value.to,
        }
    }
}

impl From<Transition> for domain::Transition {
    fn from(value: Transition) -> Self {
        Self {
            outcome: value.outcome.into(),
            to: value.to,
        }
    }
}

impl From<domain::Skill> for Skill {
    fn from(value: domain::Skill) -> Self {
        Self {
            id: value.id,
            description: value.description,
            metadata: value.metadata,
            instructions: value.instructions,
        }
    }
}

impl From<Skill> for domain::Skill {
    fn from(value: Skill) -> Self {
        Self {
            id: value.id,
            description: value.description,
            metadata: value.metadata,
            instructions: value.instructions,
        }
    }
}

impl From<CoreRuntimeKind> for RuntimeKind {
    fn from(value: CoreRuntimeKind) -> Self {
        match value {
            CoreRuntimeKind::Rig => Self::Rig,
            CoreRuntimeKind::Fake => Self::Fake,
            CoreRuntimeKind::Pi => Self::Pi,
        }
    }
}

impl From<RuntimeKind> for CoreRuntimeKind {
    fn from(value: RuntimeKind) -> Self {
        match value {
            RuntimeKind::Rig => Self::Rig,
            RuntimeKind::Fake => Self::Fake,
            RuntimeKind::Pi => Self::Pi,
        }
    }
}

impl From<CoreRuntimeModel> for RuntimeModel {
    fn from(value: CoreRuntimeModel) -> Self {
        Self {
            provider: value.provider,
            model: value.model,
        }
    }
}

impl From<RuntimeModel> for CoreRuntimeModel {
    fn from(value: RuntimeModel) -> Self {
        Self {
            provider: value.provider,
            model: value.model,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_config_dto_round_trips_without_changing_the_json_contract() {
        let config: domain::ProjectConfig = serde_json::from_str(include_str!(
            "../../../baton-core/tests/fixture_config.json"
        ))
        .unwrap();
        let expected = serde_json::to_value(&config).unwrap();
        let dto: ProjectConfig = config.clone().into();
        assert_eq!(serde_json::to_value(&dto).unwrap(), expected);
        let restored: domain::ProjectConfig = dto.into();
        assert_eq!(restored, config);
    }
}
