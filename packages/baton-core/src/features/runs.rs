use crate::{
    domain::{
        pipeline::{PipelineRun, RunEvent, Status},
        project::Outcome,
    },
    features::{
        human_actions::prepare_human_resume,
        pipeline_engine::{elapsed_ms, execute_graph, publish, start_pipeline, utc_now},
    },
    ports::{
        LeaseError, LoadError, runs::RunRepository, runtime::AgentRuntimeFactory,
        tasks::TaskRepository,
    },
};
use medi_rs::{MediCommand, medi_handler, medi_module};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    NotFound,
    Conflict(String),
    Invalid(String),
    Storage(String),
}
impl std::fmt::Display for RunError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => formatter.write_str("Run not found"),
            Self::Conflict(message) | Self::Invalid(message) | Self::Storage(message) => {
                formatter.write_str(message)
            }
        }
    }
}
impl std::error::Error for RunError {}
impl From<LoadError> for RunError {
    fn from(error: LoadError) -> Self {
        match error {
            LoadError::NotFound => Self::NotFound,
            LoadError::Failed(message) => Self::Storage(message),
        }
    }
}
impl From<LeaseError> for RunError {
    fn from(error: LeaseError) -> Self {
        match error {
            LeaseError::Busy(message) => Self::Conflict(message),
            LeaseError::Failed(message) => Self::Storage(message),
        }
    }
}
/// Untyped failures come from validating an action against the run's saved graph.
impl From<String> for RunError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}
impl From<&str> for RunError {
    fn from(message: &str) -> Self {
        Self::Invalid(message.into())
    }
}
impl From<RunError> for String {
    fn from(error: RunError) -> Self {
        error.to_string()
    }
}

/// Run blocking repository or pipeline work off the async workers.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())
}

#[derive(Clone)]
pub struct RunFeatureResources {
    pub runs: Arc<dyn RunRepository>,
    pub tasks: Arc<dyn TaskRepository>,
    pub runtime_factory: Arc<dyn AgentRuntimeFactory>,
}

#[derive(MediCommand)]
#[medi_command(return_type = PipelineRun, error_type = String)]
pub struct StartManagedRun {
    pub config: crate::domain::project::ProjectConfig,
    pub pipeline_id: String,
    pub task: String,
    pub run_id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = Vec<PipelineRun>, error_type = String)]
pub struct ListRuns;

#[derive(MediCommand)]
#[medi_command(return_type = Vec<PipelineRun>, error_type = String)]
pub struct ListTaskRuns {
    pub task_id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = PipelineRun, error_type = RunError)]
pub struct GetRun {
    pub id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = PipelineRun, error_type = RunError)]
pub struct CancelRun {
    pub id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = PipelineRun, error_type = RunError)]
pub struct RespondToRun {
    pub id: String,
    pub outcome: Outcome,
    pub response: String,
}

#[medi_handler]
async fn start_managed_run_handler(
    resources: RunFeatureResources,
    command: StartManagedRun,
) -> Result<PipelineRun, String> {
    let mut runtime = resources
        .runtime_factory
        .create(&command.config, &command.pipeline_id)?;
    blocking(move || {
        start_pipeline(
            &command.config,
            &command.pipeline_id,
            &command.task,
            &command.run_id,
            runtime.as_mut(),
            resources.runs.as_ref(),
        )
    })
    .await?
}

#[medi_handler]
async fn list_runs_handler(
    resources: RunFeatureResources,
    _command: ListRuns,
) -> Result<Vec<PipelineRun>, String> {
    blocking(move || resources.runs.list()).await?
}

#[medi_handler]
async fn list_task_runs_handler(
    resources: RunFeatureResources,
    command: ListTaskRuns,
) -> Result<Vec<PipelineRun>, String> {
    Ok(blocking(move || resources.runs.list())
        .await??
        .into_iter()
        .filter(|run| run.task_id.as_deref() == Some(&command.task_id))
        .collect())
}

#[medi_handler]
async fn get_run_handler(
    resources: RunFeatureResources,
    command: GetRun,
) -> Result<PipelineRun, RunError> {
    Ok(blocking(move || resources.runs.load(&command.id)).await??)
}

#[medi_handler]
async fn cancel_run_handler(
    resources: RunFeatureResources,
    command: CancelRun,
) -> Result<PipelineRun, RunError> {
    blocking(move || cancel_run(resources.runs.as_ref(), &command.id)).await?
}

/// Shared cancellation policy for managed runs and externally executed work.
pub fn cancel_run(repository: &dyn RunRepository, id: &str) -> Result<PipelineRun, RunError> {
    let never_cancelled = || false;
    let _lease = crate::features::pipeline_engine::acquire_action_lease_retry(
        repository,
        id,
        &never_cancelled,
    )?;
    let mut run = repository.load(id)?;
    if !matches!(run.status, Status::Running | Status::WaitingHuman) {
        return Err(RunError::Conflict(
            "Only running or waiting runs can be cancelled".into(),
        ));
    }
    run.status = Status::Cancelled;
    run.review_pause = None;
    run.pending_actions.clear();
    let now = utc_now();
    for step in &mut run.steps {
        if matches!(step.status, Status::Running | Status::WaitingHuman) {
            step.status = Status::Cancelled;
            step.ended_at = Some(now.clone());
            step.duration_ms = step
                .started_at
                .as_deref()
                .and_then(|started| elapsed_ms(started, &now));
        }
    }
    run.ended_at = Some(now.clone());
    run.duration_ms = elapsed_ms(&run.started_at, &now);
    let event = RunEvent {
        run_id: run.id.clone(),
        status: Status::Cancelled,
        occurred_at: now,
        message: Some("Cancellation requested".into()),
    };
    run.events.push(event.clone());
    repository.save(&run).map_err(RunError::Storage)?;
    repository.publish(&event).map_err(RunError::Storage)?;
    Ok(run)
}

/// Resume a server-interrupted agent step in its existing worktree.
pub fn resume_interrupted_run(
    id: &str,
    runs: &dyn RunRepository,
    tasks: &dyn TaskRepository,
    factory: &dyn AgentRuntimeFactory,
) -> Result<PipelineRun, String> {
    let _lease = runs.acquire_action_lease(id)?;
    let mut run = runs.load(id)?;
    if run.status != Status::Failed
        || !run.events.last().is_some_and(|event| {
            event.message.as_deref() == Some("Run interrupted by server restart")
        })
    {
        return Err("Run was not interrupted by server restart".into());
    }
    let _task_lease = run
        .task_id
        .as_deref()
        .map(|id| tasks.acquire_operation_lease(id))
        .transpose()?;
    let config = run
        .config_snapshot
        .clone()
        .ok_or("Run has no configuration snapshot")?;
    config.validate()?;
    let pipeline = config
        .pipelines
        .iter()
        .find(|pipeline| pipeline.id == run.pipeline_id)
        .ok_or("Unknown pipeline")?;
    let step = pipeline
        .steps
        .iter()
        .find(|step| Some(&step.id) == run.current_step.as_ref())
        .ok_or("Unknown current step")?;
    if step.is_human() || step.command().is_some() {
        return Err("Interrupted human or shell step requires manual reconciliation".into());
    }
    let workspace = run.worktree.as_ref().ok_or("Missing isolated worktree")?;
    runs.worktree_manager()?
        .validate(&workspace.owner, workspace)?;
    let mut runtime = factory.create(&config, &run.pipeline_id)?;
    if let Some(attempt) = run.steps.iter_mut().rev().find(|attempt| {
        attempt.status == Status::Running
            || attempt.error.as_deref()
                == Some("Interrupted by server restart; reconcile side effects before resuming")
    }) {
        attempt.status = Status::Failed;
        attempt.error =
            Some("Interrupted by server restart; outcome and side effects are unknown".into());
    }
    run.status = Status::Running;
    run.ended_at = None;
    publish(
        runs,
        &mut run,
        Some("Resuming interrupted agent step in existing worktree".into()),
    )?;
    drop(_lease);
    let run = execute_graph(&config, run, runtime.as_mut(), runs)?;
    if run.status == Status::Succeeded
        && let Some(id) = &run.task_id
    {
        let mut task = tasks.load(id)?;
        task.status = crate::domain::tasks::TaskStatus::Done;
        task.updated_at = utc_now().max(task.updated_at.clone());
        tasks.save(&task)?;
    }
    Ok(run)
}

#[medi_handler]
async fn respond_to_run_handler(
    resources: RunFeatureResources,
    command: RespondToRun,
) -> Result<PipelineRun, RunError> {
    let lease = resources.runs.acquire_action_lease(&command.id)?;
    let run = resources.runs.load(&command.id)?;
    let task_lease = run
        .task_id
        .as_deref()
        .map(|id| resources.tasks.acquire_operation_lease(id))
        .transpose()
        .map_err(RunError::Conflict)?;
    let config = run
        .config_snapshot
        .clone()
        .ok_or("Run has no configuration snapshot")?;
    let mut runtime = resources
        .runtime_factory
        .create(&config, &run.pipeline_id)?;
    let runs = resources.runs;
    let tasks = resources.tasks;
    blocking(move || {
        let _task_lease = task_lease;
        let (config, run) = prepare_human_resume(
            &command.id,
            command.outcome,
            &command.response,
            runs.as_ref(),
        )?;
        drop(lease);
        let run = execute_graph(&config, run, runtime.as_mut(), runs.as_ref())?;
        if run.status == Status::Succeeded
            && let Some(id) = &run.task_id
        {
            let mut task = tasks.load(id)?;
            task.status = crate::domain::tasks::TaskStatus::Done;
            task.updated_at = utc_now().max(task.updated_at.clone());
            tasks.save(&task)?;
        }
        Ok(run)
    })
    .await?
}

medi_module! {
    pub manifest runs_feature;
    resources { run_resources: crate::features::runs::RunFeatureResources; }
    commands {
        crate::features::runs::StartManagedRun => crate::features::runs::start_managed_run_handler;
        crate::features::runs::ListRuns => crate::features::runs::list_runs_handler;
        crate::features::runs::ListTaskRuns => crate::features::runs::list_task_runs_handler;
        crate::features::runs::GetRun => crate::features::runs::get_run_handler;
        crate::features::runs::CancelRun => crate::features::runs::cancel_run_handler;
        crate::features::runs::RespondToRun => crate::features::runs::respond_to_run_handler;
    }
}
