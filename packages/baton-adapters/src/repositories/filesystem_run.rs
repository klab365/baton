use baton_core::{
    domain::pipeline::{PipelineRun, RunEvent, Status},
    features::pipeline_engine::{elapsed_ms, utc_now},
    ports::{
        LeaseError, LoadError,
        runs::{RunActionLease, RunRepository},
        worktrees::WorktreeManager,
    },
};
use std::{fs, io::Write, path::PathBuf};

// Keep the runtime and HTTP representation as strings while storing JSON transcripts
// structurally. Plain text and legacy string contents remain unchanged.
fn serialize_run(run: &PipelineRun) -> Result<Vec<u8>, serde_json::Error> {
    let mut value = serde_json::to_value(run)?;
    if let Some(trace) = value.get_mut("trace").and_then(|v| v.as_array_mut()) {
        for entry in trace {
            if let Some(content) = entry.get_mut("content")
                && let Some(text) = content.as_str()
                && let Ok(transcript) = serde_json::from_str::<serde_json::Value>(text)
                && (transcript.is_array() || transcript.is_object())
            {
                *content = serde_json::json!({ "json": transcript });
            }
        }
    }
    serde_json::to_vec_pretty(&value)
}

fn deserialize_run(bytes: &[u8]) -> Result<PipelineRun, serde_json::Error> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
    if let Some(trace) = value.get_mut("trace").and_then(|v| v.as_array_mut()) {
        for entry in trace {
            if let Some(content) = entry.get_mut("content")
                && let Some(object) = content.as_object()
                && object.len() == 1
                && let Some(transcript) = object.get("json")
                && (transcript.is_array() || transcript.is_object())
            {
                *content = serde_json::Value::String(serde_json::to_string_pretty(transcript)?);
            }
        }
    }
    serde_json::from_value(value)
}

pub struct FilesystemRunRepository(pub PathBuf);
impl FilesystemRunRepository {
    fn path(&self, id: &str) -> Result<PathBuf, String> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err("Run ID must contain only ASCII letters, digits or hyphens".into());
        }
        Ok(self.0.join(".baton/runs").join(format!("{id}.json")))
    }
    fn repository_lock(&self) -> super::locks::RepositoryLock {
        super::locks::lock(self.0.join(".baton/locks/runs"))
    }
    fn persist(&self, run: &PipelineRun, create: bool) -> Result<(), String> {
        let path = self.path(&run.id)?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let temporary = parent.join(format!("{}.{}.tmp", run.id, uuid::Uuid::new_v4()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            file.write_all(&serialize_run(run).map_err(|e| e.to_string())?)
                .and_then(|()| file.sync_all())
                .map_err(|e| e.to_string())?;
            if create {
                fs::hard_link(&temporary, &path)
            } else {
                fs::rename(&temporary, &path)
            }
            .map_err(|e| e.to_string())?;
            fs::File::open(parent)
                .and_then(|f| f.sync_all())
                .map_err(|e| e.to_string())
        })();
        let _ = fs::remove_file(temporary);
        result
    }
    pub fn list(&self) -> Result<Vec<PipelineRun>, String> {
        let _lock = self.repository_lock();
        self.list_unlocked()
    }

    fn list_unlocked(&self) -> Result<Vec<PipelineRun>, String> {
        let directory = self.0.join(".baton/runs");
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.to_string()),
        };
        let mut runs: Vec<PipelineRun> = vec![];
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().and_then(|x| x.to_str()) == Some("json") {
                let bytes = match fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        tracing::warn!(path = %path.display(), reason = "file read failed", "skipping unreadable run file");
                        continue;
                    }
                };
                let mut run: PipelineRun = match deserialize_run(&bytes) {
                    Ok(run) => run,
                    Err(_) => {
                        tracing::warn!(path = %path.display(), reason = "invalid run data", "skipping invalid run file");
                        continue;
                    }
                };
                if self.path(&run.id).ok().as_deref() != Some(path.as_path()) {
                    tracing::warn!(path = %path.display(), reason = "run ID does not match file name", "skipping invalid run file");
                    continue;
                }
                let legacy = path.with_file_name(format!("{}.events.jsonl", run.id));
                let contents = match fs::read_to_string(&legacy) {
                    Ok(contents) => Some(contents),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => {
                        tracing::warn!(path = %legacy.display(), reason = %error, "skipping unreadable run events file");
                        None
                    }
                };
                if let Some(contents) = contents {
                    let events = contents
                        .lines()
                        .map(serde_json::from_str::<RunEvent>)
                        .collect::<Result<Vec<_>, _>>();
                    match events {
                        Ok(events) => {
                            for event in events {
                                if !run.events.contains(&event) {
                                    run.events.push(event);
                                }
                            }
                            self.persist(&run, false)?;
                            fs::remove_file(legacy).map_err(|e| e.to_string())?;
                        }
                        Err(_) => {
                            tracing::warn!(path = %legacy.display(), reason = "invalid event data", "skipping invalid run events file")
                        }
                    }
                }
                runs.push(run);
            }
        }
        runs.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(runs)
    }
    pub fn recover_interrupted(&self) -> Result<(), String> {
        for mut run in self.list()? {
            if run.status == Status::Running {
                run.status = Status::Failed;
                let ended_at = utc_now();
                run.ended_at = Some(ended_at.clone());
                run.duration_ms = elapsed_ms(&run.started_at, &ended_at);
                if let Some(step) = run
                    .steps
                    .iter_mut()
                    .rev()
                    .find(|step| step.status == Status::Running)
                {
                    step.status = Status::Failed;
                    step.error = Some(
                        "Interrupted by server restart; reconcile side effects before resuming"
                            .into(),
                    );
                    step.ended_at = Some(ended_at.clone());
                    step.duration_ms = step
                        .started_at
                        .as_deref()
                        .and_then(|started| elapsed_ms(started, &ended_at));
                }
                let event = RunEvent {
                    run_id: run.id.clone(),
                    status: Status::Failed,
                    occurred_at: ended_at,
                    message: Some("Run interrupted by server restart".into()),
                };
                run.events.push(event.clone());
                self.save(&run)?;
                self.publish(&event)?;
            }
        }
        Ok(())
    }
}
struct FileRunActionLease {
    _lock: super::locks::RepositoryLock,
}
impl RunActionLease for FileRunActionLease {}

impl RunRepository for FilesystemRunRepository {
    fn acquire_action_lease(&self, id: &str) -> Result<Box<dyn RunActionLease>, LeaseError> {
        self.path(id)?;
        let lock = super::locks::try_lock(self.0.join(".baton/locks/run-actions").join(id))
            .map_err(|()| LeaseError::Busy("Run action is already in progress".into()))?;
        Ok(Box::new(FileRunActionLease { _lock: lock }))
    }

    fn worktree_manager(&self) -> Result<Box<dyn WorktreeManager>, String> {
        Ok(Box::new(crate::worktrees::GitWorktreeManager {
            repository: self.0.clone(),
            base_revision: std::env::var("BATON_BASE_REVISION").unwrap_or_else(|_| "HEAD".into()),
        }))
    }
    fn create(&self, run: &PipelineRun) -> Result<(), String> {
        let _lock = self.repository_lock();
        self.persist(run, true)
    }
    fn save(&self, run: &PipelineRun) -> Result<(), String> {
        let _lock = self.repository_lock();
        if let Ok(existing) = fs::read(self.path(&run.id)?)
            && let Ok(existing) = deserialize_run(&existing)
            && existing.status == Status::Cancelled
            && run.status != Status::Cancelled
        {
            return Ok(());
        }
        self.persist(run, false)
    }
    fn list(&self) -> Result<Vec<PipelineRun>, String> {
        FilesystemRunRepository::list(self)
    }
    fn load(&self, id: &str) -> Result<PipelineRun, LoadError> {
        let _lock = self.repository_lock();
        let run = deserialize_run(&fs::read(self.path(id)?)?)
            .map_err(|e| LoadError::Failed(e.to_string()))?;
        if run.id != id {
            return Err(LoadError::Failed("Run ID does not match file name".into()));
        }
        Ok(run)
    }
    fn publish(&self, event: &RunEvent) -> Result<(), String> {
        let _lock = self.repository_lock();
        let path = self.path(&event.run_id)?;
        let mut run: PipelineRun =
            deserialize_run(&fs::read(path).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?;
        if run.events.last() != Some(event) {
            run.events.push(event.clone());
            self.persist(&run, false)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn trace_files_are_structured_and_legacy_contents_remain_readable() {
        use baton_core::domain::pipeline::RunTraceEntry;

        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let legacy = serde_json::json!({
            "id": "run-1", "pipelineId": "pipeline", "task": "task",
            "startedAt": "2026-01-01T00:00:00Z", "endedAt": null,
            "durationMs": null, "status": "succeeded", "steps": [],
            "trace": [
                {"occurredAt": "now", "kind": "runtimeTranscript", "content": "[{\"role\":\"assistant\"}]"},
                {"occurredAt": "now", "kind": "text", "content": "not JSON"}
            ]
        });
        let run = deserialize_run(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        repository.create(&run).unwrap();
        let path = directory.path().join(".baton/runs/run-1.json");
        let stored: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            stored["trace"][0]["content"]["json"][0]["role"],
            "assistant"
        );
        assert_eq!(stored["trace"][1]["content"], "not JSON");
        let loaded = repository.load("run-1").unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&loaded.trace[0].content).unwrap(),
            serde_json::json!([{"role": "assistant"}])
        );
        assert_eq!(
            loaded.trace[1],
            RunTraceEntry {
                attempt: None,
                occurred_at: "now".into(),
                kind: "text".into(),
                content: "not JSON".into()
            }
        );
        assert_eq!(repository.list().unwrap(), vec![loaded.clone()]);
        let mut assigned = loaded;
        assigned.trace[0].attempt = Some(3);
        repository.save(&assigned).unwrap();
        assert_eq!(repository.load("run-1").unwrap(), assigned);
    }

    #[test]
    fn run_usage_and_pricing_provenance_survive_repository_reload() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let value = serde_json::json!({
            "id":"run-usage", "pipelineId":"p", "task":"task",
            "startedAt":"2026-01-01T00:00:00Z", "endedAt":null, "durationMs":null,
            "events":[], "status":"succeeded", "configSnapshot":null,
            "steps":[{"stepId":"build","agentId":"agent","status":"succeeded",
                "input":null,"output":null,"error":null,"usage":{
                    "inputTokens":100,"outputTokens":20,"cacheReadTokens":10,"cacheWriteTokens":5,
                    "estimatedCost":"0.0003","currency":"USD","priceUnit":"perMillionTokens",
                    "coverage":"complete","priceSource":"models.dev","priceCheckedAt":"2026-01-01T00:00:00Z",
                    "inputPrice":"2","outputPrice":"8","cacheReadPrice":"0.2","cacheWritePrice":"1",
                    "priceSnapshot":{"input":"2","output":"8","cacheRead":"0.2","cacheWrite":"1"}
                }}]
        });
        let run = deserialize_run(&serde_json::to_vec(&value).unwrap()).unwrap();
        repository.create(&run).unwrap();
        let reloaded = repository.load("run-usage").unwrap();
        assert_eq!(reloaded.steps[0].usage, run.steps[0].usage);
    }

    #[test]
    fn orphaned_temporary_file_does_not_block_writes_or_recovery() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let runs_dir = directory.path().join(".baton/runs");
        fs::create_dir_all(&runs_dir).unwrap();
        let orphan = runs_dir.join("run-1.tmp");
        fs::write(&orphan, b"orphan").unwrap();
        let value = serde_json::json!({
            "id": "run-1", "pipelineId": "pipeline", "task": "task",
            "startedAt": "2026-01-01T00:00:00Z", "status": "running", "steps": []
        });
        let run = deserialize_run(&serde_json::to_vec(&value).unwrap()).unwrap();

        repository.create(&run).unwrap();
        repository.save(&run).unwrap();
        repository.recover_interrupted().unwrap();

        let recovered = repository.load("run-1").unwrap();
        assert_eq!(recovered.status, Status::Failed);
        assert_eq!(
            recovered.events.last().unwrap().message.as_deref(),
            Some("Run interrupted by server restart")
        );
        assert_eq!(fs::read(orphan).unwrap(), b"orphan");
        assert!(repository.create(&run).is_err());
    }

    #[test]
    fn invalid_legacy_events_do_not_hide_run_or_change_file() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let run = PipelineRun {
            id: "run-events".into(),
            task_id: None,
            worktree: None,
            setup_error: None,
            session: None,
            pipeline_id: "pipeline".into(),
            task: "task".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            ended_at: None,
            duration_ms: None,
            events: vec![],
            trace: vec![],
            status: Status::Succeeded,
            steps: vec![],
            config_snapshot: None,
            current_step: None,
            handoff: None,
            pending_actions: vec![],
            review_pause: None,
            review_reset: Vec::new(),
            review_decisions: Vec::new(),
            decision_sequence: 0,
        };
        repository.create(&run).unwrap();
        let legacy = directory.path().join(".baton/runs/run-events.events.jsonl");
        let marker = b"PRIVATE_EVENT_CONTENT_MARKER";
        let bytes = [marker.as_slice(), b"\n"].concat();
        fs::write(&legacy, &bytes).unwrap();
        let output = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer({
                let output = output.clone();
                move || Capture(output.clone())
            })
            .finish();

        let listed = tracing::subscriber::with_default(subscriber, || repository.list()).unwrap();

        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, run.id);
        assert_eq!(fs::read(legacy).unwrap(), bytes);
        let warning = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(warning.contains("run-events.events.jsonl"), "{warning}");
        assert!(
            !warning.contains(std::str::from_utf8(marker).unwrap()),
            "{warning}"
        );
    }

    #[test]
    fn unreadable_utf8_legacy_events_do_not_hide_run_or_change_file() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let run = PipelineRun {
            id: "run-events".into(),
            task_id: None,
            worktree: None,
            setup_error: None,
            session: None,
            pipeline_id: "pipeline".into(),
            task: "task".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            ended_at: None,
            duration_ms: None,
            events: vec![],
            trace: vec![],
            status: Status::Succeeded,
            steps: vec![],
            config_snapshot: None,
            current_step: None,
            handoff: None,
            pending_actions: vec![],
            review_pause: None,
            review_reset: Vec::new(),
            review_decisions: Vec::new(),
            decision_sequence: 0,
        };
        repository.create(&run).unwrap();
        let legacy = directory.path().join(".baton/runs/run-events.events.jsonl");
        let bytes = [0xff, 0xfe];
        fs::write(&legacy, bytes).unwrap();

        let listed = repository.list().unwrap();

        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, run.id);
        assert_eq!(fs::read(legacy).unwrap(), bytes);
    }

    #[test]
    fn valid_legacy_events_are_imported_and_removed() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let run = PipelineRun {
            id: "run-events".into(),
            task_id: None,
            worktree: None,
            setup_error: None,
            session: None,
            pipeline_id: "pipeline".into(),
            task: "task".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            ended_at: None,
            duration_ms: None,
            events: vec![],
            trace: vec![],
            status: Status::Succeeded,
            steps: vec![],
            config_snapshot: None,
            current_step: None,
            handoff: None,
            pending_actions: vec![],
            review_pause: None,
            review_reset: Vec::new(),
            review_decisions: Vec::new(),
            decision_sequence: 0,
        };
        repository.create(&run).unwrap();
        let legacy = directory.path().join(".baton/runs/run-events.events.jsonl");
        let event = RunEvent {
            run_id: run.id.clone(),
            status: Status::Succeeded,
            occurred_at: "2026-01-01T00:00:01Z".into(),
            message: Some("done".into()),
        };
        fs::write(
            &legacy,
            format!("{}\n", serde_json::to_string(&event).unwrap()),
        )
        .unwrap();

        let listed = repository.list().unwrap();

        assert_eq!(listed[0].events, vec![event]);
        assert!(!legacy.exists());
    }

    #[test]
    fn mismatched_run_id_is_skipped_without_overwriting_its_file() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let runs_dir = directory.path().join(".baton/runs");
        fs::create_dir_all(&runs_dir).unwrap();
        let path = runs_dir.join("file-name.json");
        let bytes = br#"{"id":"","pipelineId":"p","task":"t","startedAt":"now","status":"running","steps":[]}"#;
        fs::write(&path, bytes).unwrap();

        repository.recover_interrupted().unwrap();

        assert!(repository.list().unwrap().is_empty());
        assert_eq!(fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn run_action_lease_excludes_duplicate_actions_and_releases_on_drop() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let lease = repository.acquire_action_lease("run-1").unwrap();

        assert!(repository.acquire_action_lease("run-1").is_err());
        drop(lease);
        assert!(repository.acquire_action_lease("run-1").is_ok());
    }

    #[test]
    fn stale_run_saves_cannot_overwrite_cancellation() {
        let directory = tempfile::tempdir().unwrap();
        let repository = FilesystemRunRepository(directory.path().to_path_buf());
        let cancelled = PipelineRun {
            id: "run-1".into(),
            task_id: None,
            worktree: None,
            setup_error: None,
            session: None,
            pipeline_id: "pipeline".into(),
            task: "task".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            ended_at: Some("2026-01-01T00:00:01Z".into()),
            duration_ms: Some(1),
            events: vec![],
            trace: vec![],
            status: Status::Cancelled,
            steps: vec![],
            config_snapshot: None,
            current_step: None,
            handoff: None,
            pending_actions: vec![],
            review_pause: None,
            review_reset: Vec::new(),
            review_decisions: Vec::new(),
            decision_sequence: 0,
        };
        repository.create(&cancelled).unwrap();
        let mut stale = cancelled.clone();
        stale.status = Status::Running;
        stale.ended_at = None;

        repository.save(&stale).unwrap();

        assert_eq!(repository.load("run-1").unwrap().status, Status::Cancelled);
    }
}
