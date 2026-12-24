//! Private state and OS lock for standalone Work invocations; no server/project-identity lock.
use baton_core::{
    domain::pipeline::{PipelineRun, Status},
    ports::{
        LeaseError, LoadError,
        runs::{RunActionLease, RunRepository},
    },
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Create the workspace-local state directory and keep its contents out of version control.
pub(crate) fn work_directory(workspace: &Path) -> std::io::Result<PathBuf> {
    let directory = workspace.join(".baton/work");
    fs::create_dir_all(&directory)?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join(".gitignore"))
    {
        Ok(mut file) => file.write_all(b"*\n")?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    Ok(directory)
}

fn open_lock_file(path: &Path) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|e| e.to_string())
}

pub struct WorkProcessLock {
    _file: fs::File,
}
impl WorkProcessLock {
    pub fn acquire(workspace: &Path) -> Result<Self, String> {
        Self::acquire_named(workspace, "process.lock", false)
    }

    pub fn acquire_wait(workspace: &Path) -> Result<Self, String> {
        Self::acquire_named(workspace, "process.lock", true)
    }

    pub fn acquire_execution(workspace: &Path) -> Result<Self, String> {
        Self::acquire_named(workspace, "execution.lock", false)
    }

    fn acquire_named(workspace: &Path, name: &str, wait: bool) -> Result<Self, String> {
        let directory = work_directory(workspace).map_err(|e| e.to_string())?;
        let file = open_lock_file(&directory.join(name))?;
        let result = if wait {
            file.lock().map_err(|e| e.to_string())
        } else {
            file.try_lock().map_err(|e| e.to_string())
        };
        result.map_err(|e| {
            format!(
                "Another work command is using this workspace, or its lock cannot be acquired: {e}"
            )
        })?;
        Ok(Self { _file: file })
    }
}

impl Drop for WorkProcessLock {
    fn drop(&mut self) {
        // A concurrently spawned child may briefly retain the same open file description.
        let _ = self._file.unlock();
    }
}

pub struct FilesystemWorkRepository(pub PathBuf);
impl FilesystemWorkRepository {
    fn directory(&self) -> PathBuf {
        self.0.join(".baton/work")
    }
    fn path(&self, id: &str) -> Result<PathBuf, String> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err("Work ID must contain only ASCII letters, digits or hyphens".into());
        }
        Ok(self.directory().join(format!("{id}.json")))
    }
    fn persist(&self, run: &PipelineRun, create: bool) -> Result<(), String> {
        let path = self.path(&run.id)?;
        let directory = self.directory();
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let temporary = directory.join(format!("{}.tmp", uuid::Uuid::now_v7()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|e| e.to_string())?;
        let result = (|| {
            file.write_all(&serde_json::to_vec_pretty(run).map_err(|e| e.to_string())?)
                .and_then(|()| file.sync_all())
                .map_err(|e| e.to_string())?;
            if create {
                fs::hard_link(&temporary, &path)
            } else {
                fs::rename(&temporary, &path)
            }
            .map_err(|e| e.to_string())?;
            fs::File::open(&directory)
                .and_then(|f| f.sync_all())
                .map_err(|e| e.to_string())
        })();
        let _ = fs::remove_file(&temporary);
        result
    }
}
/// An OS file lock: `execute` and `cancel` run in separate processes.
struct ActionLease(fs::File);
impl RunActionLease for ActionLease {}
impl Drop for ActionLease {
    fn drop(&mut self) {
        // A concurrently spawned child may briefly retain the same open file description.
        let _ = self.0.unlock();
    }
}
impl RunRepository for FilesystemWorkRepository {
    fn acquire_action_lease(&self, id: &str) -> Result<Box<dyn RunActionLease>, LeaseError> {
        self.path(id)?;
        let directory = work_directory(&self.0)
            .map_err(|e| e.to_string())?
            .join("actions");
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let file = open_lock_file(&directory.join(format!("{id}.lock")))?;
        match file.try_lock() {
            Ok(()) => Ok(Box::new(ActionLease(file))),
            Err(fs::TryLockError::WouldBlock) => Err(LeaseError::Busy(
                "Work action is already in progress".into(),
            )),
            Err(fs::TryLockError::Error(error)) => Err(LeaseError::Failed(error.to_string())),
        }
    }
    fn create(&self, run: &PipelineRun) -> Result<(), String> {
        self.persist(run, true)
    }
    fn save(&self, run: &PipelineRun) -> Result<(), String> {
        // Cancellation is terminal, even if a caller still holds an older snapshot.
        if run.status != Status::Cancelled
            && self
                .load(&run.id)
                .is_ok_and(|existing| existing.status == Status::Cancelled)
        {
            return Ok(());
        }
        self.persist(run, false)
    }
    fn load(&self, id: &str) -> Result<PipelineRun, LoadError> {
        serde_json::from_slice(&fs::read(self.path(id)?)?)
            .map_err(|e| LoadError::Failed(e.to_string()))
    }
    fn list(&self) -> Result<Vec<PipelineRun>, String> {
        let entries = match fs::read_dir(self.directory()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.to_string()),
        };
        let mut runs: Vec<PipelineRun> = vec![];
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().and_then(|s| s.to_str()) == Some("json") {
                runs.push(
                    serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?,
                );
            }
        }
        runs.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(runs)
    }
}

#[cfg(test)]
mod tests {
    use super::{FilesystemWorkRepository, WorkProcessLock};
    use baton_core::{
        domain::pipeline::{PipelineRun, Status},
        ports::runs::RunRepository,
    };

    #[test]
    fn work_action_contention_is_retried_until_available() {
        let workspace = tempfile::tempdir().unwrap();
        let repository = FilesystemWorkRepository(workspace.path().to_path_buf());
        let lease = repository.acquire_action_lease("work-run").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(25));
            drop(lease);
        });
        let not_cancelled = || false;
        let _lease = baton_core::features::pipeline_engine::acquire_action_lease_retry(
            &repository,
            "work-run",
            &not_cancelled,
        )
        .unwrap();
        release.join().unwrap();
    }

    #[test]
    fn stale_snapshot_cannot_undo_cancellation() {
        let workspace = tempfile::tempdir().unwrap();
        let repository = FilesystemWorkRepository(workspace.path().to_path_buf());
        let stale: PipelineRun = serde_json::from_value(serde_json::json!({
            "id":"work-run", "pipelineId":"p", "task":"t", "startedAt":"now",
            "status":"running", "steps":[]
        }))
        .unwrap();
        repository.create(&stale).unwrap();
        let mut cancelled = stale.clone();
        cancelled.status = Status::Cancelled;
        repository.save(&cancelled).unwrap();
        repository.save(&stale).unwrap();
        assert_eq!(
            repository.load("work-run").unwrap().status,
            Status::Cancelled
        );
    }

    #[test]
    fn action_lease_is_visible_to_other_processes() {
        let workspace = tempfile::tempdir().unwrap();
        let repository = FilesystemWorkRepository(workspace.path().to_path_buf());
        let path = workspace.path().join(".baton/work/actions/work-run.lock");
        let lease = repository.acquire_action_lease("work-run").unwrap();
        // An independent open file description behaves like another process.
        let other = std::fs::File::open(&path).unwrap();
        assert!(other.try_lock().is_err());
        drop(lease);
        other.try_lock().unwrap();
        assert!(repository.acquire_action_lease("work-run").is_err());
    }

    #[test]
    fn lock_is_released_even_if_a_descriptor_is_inherited() {
        let workspace = tempfile::tempdir().unwrap();
        let lock = WorkProcessLock::acquire(workspace.path()).unwrap();
        let inherited = lock._file.try_clone().unwrap();
        assert!(WorkProcessLock::acquire(workspace.path()).is_err());
        drop(lock);
        let next = WorkProcessLock::acquire(workspace.path()).unwrap();
        assert!(WorkProcessLock::acquire(workspace.path()).is_err());
        drop(next);
        drop(inherited);
    }
}
