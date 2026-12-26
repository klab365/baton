use crate::{
    domain::{
        project::{Agent, ConfigSnapshot, ConfigState},
        runtime::RuntimeModel,
    },
    ports::{project_config::ProjectConfigRepository, runtime::AgentRuntimeFactory},
};
use medi_rs::{MediCommand, medi_handler, medi_module};
use std::sync::Arc;

#[derive(Debug)]
pub enum AgentError {
    NotFound,
    Conflict(String),
    Validation(String),
    Storage(String),
}

pub async fn list(repository: &dyn ProjectConfigRepository) -> Result<ConfigSnapshot, AgentError> {
    match repository.load().await.map_err(AgentError::Storage)? {
        ConfigState::Ready(snapshot) => Ok(snapshot),
        ConfigState::Missing => Err(AgentError::Conflict("Initialize the project first".into())),
        ConfigState::Invalid(message) => Err(AgentError::Conflict(message)),
    }
}

pub enum Mutation {
    Create(Agent),
    Update(String, Agent),
    Delete(String),
}

#[derive(Clone)]
pub struct AgentRepositoryResource(pub Arc<dyn ProjectConfigRepository>);

#[derive(MediCommand)]
#[medi_command(return_type = ConfigSnapshot, error_type = AgentError)]
pub struct ListAgents;

#[derive(Clone)]
pub struct AgentRuntimeResource(pub Arc<dyn AgentRuntimeFactory>);

#[derive(MediCommand)]
#[medi_command(return_type = Vec<RuntimeModel>, error_type = AgentError)]
pub struct ListPiModels;

#[medi_handler]
async fn list_pi_models_handler(
    runtime: AgentRuntimeResource,
    _command: ListPiModels,
) -> Result<Vec<RuntimeModel>, AgentError> {
    runtime
        .0
        .list_pi_models()
        .await
        .map_err(AgentError::Storage)
}

#[derive(MediCommand)]
#[medi_command(error_type = AgentError)]
pub struct MutateAgent {
    pub revision: String,
    pub mutation: Mutation,
}

pub async fn mutate(
    repository: &dyn ProjectConfigRepository,
    revision: &str,
    mutation: Mutation,
) -> Result<(), AgentError> {
    let mut snapshot = list(repository).await?;
    if snapshot.revision != revision {
        return Err(AgentError::Conflict(
            "Configuration changed; reload before saving".into(),
        ));
    }
    match mutation {
        Mutation::Create(agent) => {
            if snapshot
                .config
                .agents
                .iter()
                .any(|item| item.id == agent.id)
            {
                return Err(AgentError::Conflict("Agent ID already exists".into()));
            }
            snapshot.config.agents.push(agent);
        }
        Mutation::Update(id, agent) => {
            if id != agent.id {
                return Err(AgentError::Validation("Agent ID cannot be changed".into()));
            }
            let existing = snapshot
                .config
                .agents
                .iter_mut()
                .find(|item| item.id == id)
                .ok_or(AgentError::NotFound)?;
            *existing = agent;
        }
        Mutation::Delete(id) => {
            let index = snapshot
                .config
                .agents
                .iter()
                .position(|item| item.id == id)
                .ok_or(AgentError::NotFound)?;
            if let Some((pipeline, step)) = snapshot.config.pipelines.iter().find_map(|pipeline| {
                pipeline
                    .steps
                    .iter()
                    .find(|step| step.agent_id() == id)
                    .map(|step| (pipeline, step))
            }) {
                return Err(AgentError::Conflict(format!(
                    "Agent {id:?} is used by pipeline {:?}, step {:?}; remove or change that step before deleting the agent",
                    pipeline.id, step.name
                )));
            }
            snapshot.config.agents.remove(index);
        }
    }
    snapshot.config.validate().map_err(AgentError::Validation)?;
    repository
        .update(revision, &snapshot.config)
        .await
        .map_err(AgentError::Conflict)
}

#[medi_handler]
async fn list_agents_handler(
    repository: AgentRepositoryResource,
    _command: ListAgents,
) -> Result<ConfigSnapshot, AgentError> {
    list(repository.0.as_ref()).await
}

#[medi_handler]
async fn mutate_agent_handler(
    repository: AgentRepositoryResource,
    skills: crate::features::skills::SkillRepositoryResource,
    command: MutateAgent,
) -> Result<(), AgentError> {
    if let Mutation::Create(agent) | Mutation::Update(_, agent) = &command.mutation {
        let available = skills.0.list().map_err(AgentError::Storage)?;
        for id in &agent.skill_ids {
            if !available.iter().any(|skill| &skill.id == id) {
                return Err(AgentError::Validation(format!(
                    "Unknown assigned skill {id:?}"
                )));
            }
        }
    }
    mutate(repository.0.as_ref(), &command.revision, command.mutation).await
}

medi_module! {
    pub manifest agents_feature;
    resources {
        agent_repository: crate::features::agents::AgentRepositoryResource;
        agent_runtime: crate::features::agents::AgentRuntimeResource;
    }
    commands {
        crate::features::agents::ListPiModels => crate::features::agents::list_pi_models_handler;
        crate::features::agents::ListAgents => crate::features::agents::list_agents_handler;
        crate::features::agents::MutateAgent => crate::features::agents::mutate_agent_handler;
    }
}
