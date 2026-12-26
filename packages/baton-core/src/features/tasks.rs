use crate::{
    domain::{
        pipeline::{PipelineRun, Status, TaskRunContext},
        project::{ConfigState, ProjectConfig},
    },
    features::{
        pipeline_engine::{start_pipeline_for_task_with_worktree, utc_now},
        runs::blocking,
    },
    ports::{
        LoadError,
        project_config::ProjectConfigRepository,
        runs::RunRepository,
        runtime::{AgentRuntime, AgentRuntimeFactory, MAX_HANDOFF_BYTES},
        skills::SkillRepository,
        tasks::TaskRepository,
    },
};
use medi_rs::{MediCommand, medi_handler, medi_module};
use std::sync::Arc;

pub use crate::domain::tasks::{Task, TaskInput, TaskStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskRunStartError {
    NotFound,
    Conflict(String),
    Infrastructure(String),
    Pipeline(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskError {
    NotFound,
    Conflict(String),
    Invalid(String),
    Storage(String),
}
impl std::fmt::Display for TaskError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => formatter.write_str("Task not found"),
            Self::Conflict(message) | Self::Invalid(message) | Self::Storage(message) => {
                formatter.write_str(message)
            }
        }
    }
}
impl std::error::Error for TaskError {}
impl From<LoadError> for TaskError {
    fn from(error: LoadError) -> Self {
        match error {
            LoadError::NotFound => Self::NotFound,
            LoadError::Failed(message) => Self::Storage(message),
        }
    }
}
/// Untyped failures come from repositories and the blocking executor.
impl From<String> for TaskError {
    fn from(message: String) -> Self {
        Self::Storage(message)
    }
}

#[derive(Clone)]
pub struct TaskFeatureResources {
    pub tasks: Arc<dyn TaskRepository>,
    pub runs: Arc<dyn RunRepository>,
    pub project_config: Arc<dyn ProjectConfigRepository>,
    pub runtime_factory: Arc<dyn AgentRuntimeFactory>,
    pub skills: Arc<dyn SkillRepository>,
}

#[derive(MediCommand)]
#[medi_command(return_type = Vec<Task>, error_type = TaskError)]
pub struct ListTasks;

#[derive(MediCommand)]
#[medi_command(return_type = Task, error_type = TaskError)]
pub struct GetTask {
    pub id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = Vec<PipelineRun>, error_type = TaskError)]
pub struct ListTaskRuns {
    pub task_id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = Task, error_type = TaskError)]
pub struct CreateTask {
    pub id: String,
    pub input: TaskInput,
    pub now: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = Task, error_type = TaskError)]
pub struct UpdateTask {
    pub id: String,
    pub input: TaskInput,
    pub now: String,
}

#[derive(MediCommand)]
#[medi_command(error_type = TaskError)]
pub struct DeleteTask {
    pub id: String,
}

#[derive(MediCommand)]
#[medi_command(return_type = PipelineRun, error_type = TaskRunStartError)]
pub struct StartTaskRun {
    pub task_id: String,
    pub run_id: String,
}

/// Prepare and execute a run for a task, including its persistent task worktree.
pub fn start_task_run(
    task: &mut Task,
    task_repository: &dyn TaskRepository,
    runs: &dyn RunRepository,
    config: &ProjectConfig,
    run_id: &str,
    runtime: &mut dyn AgentRuntime,
) -> Result<PipelineRun, TaskRunStartError> {
    let related = runs
        .list()
        .map_err(TaskRunStartError::Infrastructure)?
        .into_iter()
        .filter(|run| run.task_id.as_deref() == Some(&task.id))
        .collect::<Vec<_>>();
    if related
        .iter()
        .any(|run| matches!(run.status, Status::Running | Status::WaitingHuman))
    {
        return Err(TaskRunStartError::Conflict(
            "This task already has an active run".into(),
        ));
    }
    let worktree = match task.worktree.clone() {
        Some(worktree) if worktree.lifecycle == "retained" => worktree,
        Some(_) => {
            return Err(TaskRunStartError::Conflict(
                "Task worktree has already been removed".into(),
            ));
        }
        None => {
            let previous = related
                .iter()
                .filter(|run| {
                    run.worktree
                        .as_ref()
                        .is_some_and(|workspace| workspace.lifecycle == "retained")
                })
                .max_by(|left, right| left.started_at.cmp(&right.started_at))
                .and_then(|run| run.worktree.clone());
            let worktree = match previous {
                Some(worktree) => worktree,
                None => runs
                    .worktree_manager()
                    .map_err(TaskRunStartError::Infrastructure)?
                    .allocate(&task.id)
                    .map_err(TaskRunStartError::Infrastructure)?,
            };
            task.worktree = Some(worktree.clone());
            task_repository
                .save(task)
                .map_err(TaskRunStartError::Infrastructure)?;
            worktree
        }
    };
    let prompt =
        follow_up_prompt(&task.description, &related).map_err(TaskRunStartError::Pipeline)?;
    let previous_status = task.status;
    task.status = TaskStatus::Doing;
    task.updated_at = utc_now().max(task.updated_at.clone());
    task_repository
        .save(task)
        .map_err(TaskRunStartError::Infrastructure)?;
    match start_pipeline_for_task_with_worktree(
        config,
        &task.pipeline_id,
        &prompt,
        run_id,
        TaskRunContext {
            task_id: Some(task.id.clone()),
            worktree: Some(worktree),
        },
        runtime,
        runs,
    ) {
        Ok(run) => {
            if run.status == Status::Succeeded {
                task.status = TaskStatus::Done;
                task.updated_at = utc_now().max(task.updated_at.clone());
                task_repository
                    .save(task)
                    .map_err(TaskRunStartError::Infrastructure)?;
            }
            Ok(run)
        }
        Err(message) => {
            if previous_status != TaskStatus::Doing
                && !runs
                    .list()
                    .map_err(TaskRunStartError::Infrastructure)?
                    .iter()
                    .any(|run| run.id == run_id)
            {
                task.status = previous_status;
                task.updated_at = utc_now().max(task.updated_at.clone());
                task_repository
                    .save(task)
                    .map_err(TaskRunStartError::Infrastructure)?;
            }
            Err(TaskRunStartError::Pipeline(message))
        }
    }
}

fn follow_up_prompt(description: &str, runs: &[PipelineRun]) -> Result<String, String> {
    let Some(previous) = runs
        .iter()
        .filter(|run| run.status == Status::Succeeded)
        .max_by(|a, b| a.started_at.cmp(&b.started_at))
    else {
        return Ok(description.to_owned());
    };
    let header = format!(
        "\n\nHandoffs from previous successful run {} (chronological):",
        previous.id
    );
    let budget = MAX_HANDOFF_BYTES
        .saturating_sub(description.len())
        .min(8 * 1024);
    if header.len() > budget {
        return Err("Task description is too long to include the previous run reference".into());
    }
    let mut context = header;
    let mut steps: Vec<_> = previous
        .steps
        .iter()
        .filter(|step| {
            step.attempt > 0
                && step.status == Status::Succeeded
                && step
                    .output
                    .as_ref()
                    .is_some_and(|output| !output.is_empty())
        })
        .collect();
    steps.sort_by_key(|step| step.attempt);
    for step in steps {
        let entry = format!(
            "\n\n{}. {}:\n{}",
            step.attempt,
            step.step_id,
            step.output.as_deref().unwrap_or_default()
        );
        if context.len() + entry.len() > budget {
            let marker = "\n\n[Further handoffs omitted due to size limit.]";
            if context.len() + marker.len() <= budget {
                let available = budget - context.len() - marker.len();
                let mut end = available.min(entry.len());
                while !entry.is_char_boundary(end) {
                    end -= 1;
                }
                context.push_str(&entry[..end]);
                context.push_str(marker);
            }
            break;
        }
        context.push_str(&entry);
    }
    Ok(format!("{description}{context}"))
}

#[cfg(test)]
mod follow_up_tests {
    use super::*;

    fn run(id: &str, status: &str, started: &str, output: &str) -> PipelineRun {
        serde_json::from_value(serde_json::json!({
            "id": id, "pipelineId": "p", "task": "old task", "startedAt": started,
            "endedAt": null, "durationMs": null, "status": status,
            "steps": [{"stepId": "build", "agentId": "agent", "status": "succeeded",
                "input": "secret input", "output": output, "error": null, "attempt": 1}],
            "trace": [{"occurredAt": "time", "kind": "event", "content": "secret trace"}]
        }))
        .unwrap()
    }

    #[test]
    fn uses_only_latest_successful_run_and_limits_handoffs() {
        let runs = vec![
            run("old", "succeeded", "1", "old output"),
            run("chosen", "succeeded", "2", &"ä".repeat(10000)),
            run("failed", "failed", "3", "failed output"),
        ];
        let prompt = follow_up_prompt("Follow up", &runs).unwrap();
        assert!(prompt.contains("run chosen"));
        assert!(!prompt.contains("old output") && !prompt.contains("failed output"));
        assert!(!prompt.contains("secret input") && !prompt.contains("secret trace"));
        assert!(prompt.contains("omitted due to size limit"));
        assert!(prompt.len() <= "Follow up".len() + 8192);
        assert!(follow_up_prompt(&"x".repeat(MAX_HANDOFF_BYTES), &runs).is_err());
        assert_eq!(follow_up_prompt("First run", &[]).unwrap(), "First run");
    }
}

fn validate_task_readiness(
    config: &ProjectConfig,
    pipeline_id: &str,
    skills: &dyn SkillRepository,
) -> Result<(), String> {
    let pipeline = config
        .pipelines
        .iter()
        .find(|pipeline| pipeline.id == pipeline_id)
        .ok_or_else(|| format!("Pipeline {pipeline_id:?} does not exist"))?;
    let available = skills
        .list()
        .map_err(|error| format!("Could not validate skills: {error}"))?;
    for step in &pipeline.steps {
        if step.is_human() || step.command().is_some() {
            continue;
        }
        let agent = config
            .agents
            .iter()
            .find(|agent| agent.id == step.agent_id())
            .ok_or_else(|| {
                format!(
                    "Pipeline step {:?} references missing agent {:?}",
                    step.id,
                    step.agent_id()
                )
            })?;
        for skill_id in &agent.skill_ids {
            if !available.iter().any(|skill| &skill.id == skill_id) {
                return Err(format!(
                    "Agent {:?} references missing skill {:?}; restore the skill or remove its assignment before starting the task",
                    agent.id, skill_id
                ));
            }
        }
    }
    Ok(())
}

async fn load_task_project_config(
    resources: &TaskFeatureResources,
) -> Result<ProjectConfig, TaskError> {
    match resources.project_config.load().await? {
        ConfigState::Ready(snapshot) => Ok(snapshot.config),
        ConfigState::Missing => Err(TaskError::Invalid(
            "A valid project configuration is required".into(),
        )),
        ConfigState::Invalid(message) => Err(TaskError::Invalid(message)),
    }
}

#[medi_handler]
async fn list_tasks_handler(
    resources: TaskFeatureResources,
    _command: ListTasks,
) -> Result<Vec<Task>, TaskError> {
    blocking(move || {
        let mut tasks = resources.tasks.list()?;
        if tasks.iter().any(|task| task.status == TaskStatus::Doing) {
            let runs = resources.runs.list()?;
            for task in &mut tasks {
                reconcile_completed_task(
                    resources.tasks.as_ref(),
                    resources.runs.as_ref(),
                    &runs,
                    task,
                )?;
            }
        }
        tasks.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(tasks)
    })
    .await?
}

#[medi_handler]
async fn get_task_handler(
    resources: TaskFeatureResources,
    command: GetTask,
) -> Result<Task, TaskError> {
    blocking(move || {
        let mut task = resources.tasks.load(&command.id)?;
        if task.status == TaskStatus::Doing {
            let runs = resources.runs.list()?;
            reconcile_completed_task(
                resources.tasks.as_ref(),
                resources.runs.as_ref(),
                &runs,
                &mut task,
            )?;
        }
        Ok(task)
    })
    .await?
}

fn latest_run_succeeded(runs: &[PipelineRun], task_id: &str) -> bool {
    runs.iter()
        .filter(|run| run.task_id.as_deref() == Some(task_id))
        .max_by(|a, b| a.started_at.cmp(&b.started_at))
        .is_some_and(|run| run.status == Status::Succeeded)
}

/// Mark a task done if a restart hid the completion of its latest run. `known_runs` only
/// selects candidates; the decision uses state read again under the task lease.
fn reconcile_completed_task(
    tasks: &dyn TaskRepository,
    runs: &dyn RunRepository,
    known_runs: &[PipelineRun],
    task: &mut Task,
) -> Result<(), TaskError> {
    if task.status != TaskStatus::Doing || !latest_run_succeeded(known_runs, &task.id) {
        return Ok(());
    }
    let Ok(_lease) = tasks.acquire_operation_lease(&task.id) else {
        return Ok(());
    };
    *task = tasks.load(&task.id)?;
    if task.status == TaskStatus::Doing && latest_run_succeeded(&runs.list()?, &task.id) {
        task.status = TaskStatus::Done;
        task.updated_at = utc_now().max(task.updated_at.clone());
        tasks.save(task)?;
    }
    Ok(())
}

#[medi_handler]
async fn list_task_runs_handler(
    resources: TaskFeatureResources,
    command: ListTaskRuns,
) -> Result<Vec<PipelineRun>, TaskError> {
    blocking(move || {
        resources.tasks.load(&command.task_id)?;
        Ok(resources
            .runs
            .list()?
            .into_iter()
            .filter(|run| run.task_id.as_deref() == Some(&command.task_id))
            .collect())
    })
    .await?
}

#[medi_handler]
async fn create_task_handler(
    resources: TaskFeatureResources,
    command: CreateTask,
) -> Result<Task, TaskError> {
    let config = load_task_project_config(&resources).await?;
    let task =
        Task::create(command.id, command.input, config, command.now).map_err(TaskError::Invalid)?;
    resources.tasks.save(&task)?;
    Ok(task)
}

#[medi_handler]
async fn update_task_handler(
    resources: TaskFeatureResources,
    command: UpdateTask,
) -> Result<Task, TaskError> {
    let config = load_task_project_config(&resources).await?;
    let tasks = resources.tasks;
    let runs = resources.runs;
    blocking(move || {
        update_task(
            tasks.as_ref(),
            runs.as_ref(),
            &command.id,
            command.input,
            config,
            command.now,
        )
    })
    .await?
}

#[medi_handler]
async fn delete_task_handler(
    resources: TaskFeatureResources,
    command: DeleteTask,
) -> Result<(), TaskError> {
    let tasks = resources.tasks;
    let runs = resources.runs;
    blocking(move || delete_task(tasks.as_ref(), runs.as_ref(), &command.id)).await?
}

#[medi_handler]
async fn start_task_run_handler(
    resources: TaskFeatureResources,
    command: StartTaskRun,
) -> Result<PipelineRun, TaskRunStartError> {
    let lease = resources
        .tasks
        .acquire_operation_lease(&command.task_id)
        .map_err(|_| TaskRunStartError::Conflict("This task already has an active run".into()))?;
    let mut task = resources
        .tasks
        .load(&command.task_id)
        .map_err(|error| match error {
            LoadError::NotFound => TaskRunStartError::NotFound,
            LoadError::Failed(message) => TaskRunStartError::Infrastructure(message),
        })?;
    let config = match resources
        .project_config
        .load()
        .await
        .map_err(TaskRunStartError::Infrastructure)?
    {
        ConfigState::Ready(snapshot) => snapshot.config,
        ConfigState::Missing => {
            return Err(TaskRunStartError::Pipeline(
                "A valid project configuration is required".into(),
            ));
        }
        ConfigState::Invalid(message) => return Err(TaskRunStartError::Pipeline(message)),
    };
    validate_task_readiness(&config, &task.pipeline_id, resources.skills.as_ref())
        .map_err(TaskRunStartError::Pipeline)?;
    let mut runtime = resources
        .runtime_factory
        .create(&config, &task.pipeline_id)
        .map_err(TaskRunStartError::Pipeline)?;
    let tasks = resources.tasks;
    let runs = resources.runs;
    let run_id = command.run_id;
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        start_task_run(
            &mut task,
            tasks.as_ref(),
            runs.as_ref(),
            &config,
            &run_id,
            runtime.as_mut(),
        )
    })
    .await
    .map_err(|error| TaskRunStartError::Infrastructure(error.to_string()))?
}

medi_module! {
    pub manifest tasks_feature;
    resources { task_resources: crate::features::tasks::TaskFeatureResources; }
    commands {
        crate::features::tasks::ListTasks => crate::features::tasks::list_tasks_handler;
        crate::features::tasks::GetTask => crate::features::tasks::get_task_handler;
        crate::features::tasks::ListTaskRuns => crate::features::tasks::list_task_runs_handler;
        crate::features::tasks::CreateTask => crate::features::tasks::create_task_handler;
        crate::features::tasks::UpdateTask => crate::features::tasks::update_task_handler;
        crate::features::tasks::DeleteTask => crate::features::tasks::delete_task_handler;
        crate::features::tasks::StartTaskRun => crate::features::tasks::start_task_run_handler;
    }
}

/// Apply task lifecycle rules without coupling callers to HTTP or filesystem APIs.
pub fn update_task(
    repository: &dyn TaskRepository,
    runs: &dyn RunRepository,
    id: &str,
    input: TaskInput,
    config: ProjectConfig,
    now: String,
) -> Result<Task, TaskError> {
    let _lease = repository
        .acquire_operation_lease(id)
        .map_err(TaskError::Conflict)?;
    let mut task = repository.load(id)?;
    let was_done = task.status == TaskStatus::Done;
    let new_status = input.status;
    if new_status == TaskStatus::Done && !was_done && !latest_run_succeeded(&runs.list()?, id) {
        return Err(TaskError::Invalid(
            "A task can only be marked done after a successful run".into(),
        ));
    }
    task.update(input, config, now)
        .map_err(TaskError::Invalid)?;
    repository.save(&task)?;
    Ok(task)
}

pub fn delete_task(
    repository: &dyn TaskRepository,
    runs: &dyn RunRepository,
    id: &str,
) -> Result<(), TaskError> {
    let _lease = repository
        .acquire_operation_lease(id)
        .map_err(TaskError::Conflict)?;
    let mut task = repository.load(id)?;
    cleanup_task_worktrees(runs, &mut task).map_err(TaskError::Conflict)?;
    Ok(repository.delete(id)?)
}

fn cleanup_task_worktrees(runs: &dyn RunRepository, task: &mut Task) -> Result<(), String> {
    let mut related = runs
        .list()?
        .into_iter()
        .filter(|run| run.task_id.as_deref() == Some(&task.id))
        .collect::<Vec<_>>();
    if related
        .iter()
        .any(|run| matches!(run.status, Status::Running | Status::WaitingHuman))
    {
        return Err("Cannot change or delete this task while it has an active run".into());
    }
    let mut worktrees = Vec::new();
    if let Some(worktree) = task.worktree.clone() {
        worktrees.push(worktree);
    }
    for worktree in related.iter().filter_map(|run| run.worktree.clone()) {
        if !worktrees
            .iter()
            .any(|existing| existing.owner == worktree.owner)
        {
            worktrees.push(worktree);
        }
    }
    for worktree in &mut worktrees {
        if worktree.lifecycle != "removed" {
            runs.worktree_manager()?
                .cleanup(&worktree.owner.clone(), worktree)?;
        }
    }
    task.worktree = worktrees
        .iter()
        .find(|worktree| worktree.owner == task.id)
        .cloned()
        .or_else(|| worktrees.first().cloned());
    for run in &mut related {
        if let Some(worktree) = run.worktree.as_ref().and_then(|old| {
            worktrees
                .iter()
                .find(|worktree| worktree.owner == old.owner)
        }) {
            run.worktree = Some(worktree.clone());
            runs.save(run)?;
        }
    }
    Ok(())
}
