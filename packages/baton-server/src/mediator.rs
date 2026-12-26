// Composition wires independent feature resources; medi-rs also generates a
// constructor with one parameter per resource.
#![allow(clippy::too_many_arguments)]

use baton_core::{
    agents_feature,
    features::{
        agents::{AgentRepositoryResource, AgentRuntimeResource},
        pipelines::PipelineRepositoryResource,
        runs::RunFeatureResources,
        skills::{SkillDownloaderResource, SkillRepositoryResource},
        tasks::TaskFeatureResources,
    },
    pipelines_feature,
    ports::project_config::ProjectConfigRepository,
    project_config, runs_feature, skills_feature, tasks_feature,
};
use medi_rs::mediator;
use std::sync::Arc;

mediator! {
    pub struct ServerMediator {
        event_queue_capacity: 1;
        event_workers: 1;
        modules: [
            project_config,
            agents_feature,
            pipelines_feature,
            tasks_feature,
            runs_feature,
            skills_feature
        ];
    }
}

pub fn new(
    repository: Arc<dyn ProjectConfigRepository>,
    task_resources: TaskFeatureResources,
    run_resources: RunFeatureResources,
    skills: Arc<dyn baton_core::ports::skills::SkillRepository>,
    skill_downloader: Arc<dyn baton_core::ports::skill_downloader::SkillDownloader>,
) -> ServerMediator {
    ServerMediator::builder()
        .repository(repository.clone())
        .agent_repository(AgentRepositoryResource(repository.clone()))
        .agent_runtime(AgentRuntimeResource(run_resources.runtime_factory.clone()))
        .pipeline_repository(PipelineRepositoryResource(repository.clone()))
        .task_resources(task_resources)
        .run_resources(run_resources)
        .skill_repository(SkillRepositoryResource(skills, repository))
        .skill_downloader(SkillDownloaderResource(skill_downloader))
        .build()
}
