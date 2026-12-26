use super::*;
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use baton_core::features::tasks::{
    CreateTask, DeleteTask, GetTask, ListTaskRuns, ListTasks, StartTaskRun,
    UpdateTask as UpdateTaskCommand,
};
use baton_core::{
    domain::{
        pipeline::PipelineRun,
        tasks::{Task, TaskInput},
    },
    features::{
        pipeline_engine::utc_now,
        tasks::{TaskError, TaskRunStartError},
    },
};

impl From<TaskError> for ApiError {
    fn from(error: TaskError) -> Self {
        let status = match error {
            TaskError::NotFound => StatusCode::NOT_FOUND,
            TaskError::Conflict(_) => StatusCode::CONFLICT,
            TaskError::Invalid(_) => StatusCode::BAD_REQUEST,
            TaskError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self {
            status,
            message: error.to_string(),
        }
    }
}

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/tasks", get(list).post(create))
        .route("/api/tasks/events", get(updates))
        .route("/api/tasks/{id}", get(get_one).put(update).delete(delete))
        .route("/api/tasks/{id}/runs", get(list_runs).post(start_run))
}

async fn updates(
    State(state): State<AppState>,
) -> axum::response::sse::Sse<
    impl tokio_stream::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
> {
    use tokio_stream::StreamExt;
    let changes =
        tokio_stream::wrappers::BroadcastStream::new(state.run_updates.subscribe()).map(|_| {
            Ok(axum::response::sse::Event::default()
                .event("update")
                .data("changed"))
        });
    let initial = tokio_stream::once(Ok(axum::response::sse::Event::default()
        .event("update")
        .data("connected")));
    axum::response::sse::Sse::new(initial.chain(changes))
        .keep_alive(axum::response::sse::KeepAlive::default())
}

fn now() -> String {
    utc_now()
}
fn bad(message: impl Into<String>) -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        message: message.into(),
    }
}
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<Task>>, ApiError> {
    Ok(Json(state.mediator.send(ListTasks).await?))
}
pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Task>, ApiError> {
    Ok(Json(state.mediator.send(GetTask { id }).await?))
}
pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<TaskInput>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let id = uuid::Uuid::now_v7().to_string();
    let task = state
        .mediator
        .send(CreateTask {
            id,
            input,
            now: now(),
        })
        .await?;
    Ok((StatusCode::CREATED, Json(task)))
}
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<TaskInput>,
) -> Result<Json<Task>, ApiError> {
    let task = state
        .mediator
        .send(UpdateTaskCommand {
            id,
            input,
            now: now(),
        })
        .await?;
    Ok(Json(task))
}
async fn list_runs(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<PipelineRun>>, ApiError> {
    Ok(Json(
        state.mediator.send(ListTaskRuns { task_id: id }).await?,
    ))
}

async fn start_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<PipelineRun>), ApiError> {
    let run_id = uuid::Uuid::now_v7().to_string();
    let run = state
        .mediator
        .send(StartTaskRun {
            task_id: id,
            run_id,
        })
        .await
        .map_err(|error| match error {
            TaskRunStartError::NotFound => ApiError {
                status: StatusCode::NOT_FOUND,
                message: "Task not found".into(),
            },
            TaskRunStartError::Conflict(message) => ApiError::conflict(message),
            TaskRunStartError::Infrastructure(message) => ApiError::internal(message),
            TaskRunStartError::Pipeline(message) => bad(message),
        })?;
    Ok((StatusCode::CREATED, Json(run)))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.mediator.send(DeleteTask { id }).await?;
    Ok(StatusCode::NO_CONTENT)
}
