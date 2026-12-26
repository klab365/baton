#![cfg(unix)]

use crate::common;
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_server(project: &Path, vault: &Path, port: u16, bin: &Path) -> Server {
    let path = std::env::join_paths(std::iter::once(bin.to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    Server(
        Command::new(env!("CARGO_BIN_EXE_baton-server"))
            .env("BATON_PROJECT_DIR", project)
            .env("BATON_CREDENTIAL_DIR", vault)
            .env("BATON_PORT", port.to_string())
            .env("PATH", path)
            .env("PI_TEST_PROMPTS", bin.join("prompts"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    )
}

async fn wait_until<F, Fut>(mut predicate: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if predicate().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("timed out waiting for server state");
}

fn git(project: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(project)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn api_stops_interrupted_pi_run_for_manual_reconciliation() {
    let temp = tempfile::tempdir().unwrap();
    let project: PathBuf = temp.path().join("project");
    std::fs::create_dir_all(project.join(".baton")).unwrap();
    git(&project, &["init", "-q"]);
    git(
        &project,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "initial",
        ],
    );
    common::write_config(
        &project,
        &json!({
            "schemaVersion":7,
            "agents":[{"id":"worker", "instructions":"Complete the task", "provider":"pi", "skillIds":[]}],
            "pipelines":[{"id":"factory", "steps":[
                {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "includeTask":true, "transitions":[{"outcome":"completed", "to":"approval"}]},
                {"id":"approval", "name":"Human approval", "type":"human", "transitions":[{"outcome":"approved", "to":null}, {"outcome":"failed", "to":null}, {"outcome":"completed", "to":null}]}
            ]}]
        }),
    );

    let bin = temp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    std::fs::write(
        &pi,
        r#"#!/bin/sh
server_pid=$PPID
printf 'started\n' >> "$PI_TEST_PROMPTS"
cat >> "$PI_TEST_PROMPTS"
printf '\n' >> "$PI_TEST_PROMPTS"
while kill -0 "$server_pid" 2>/dev/null; do sleep 0.05; done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
    let prompts = bin.join("prompts");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();
    let vault = temp.path().join("vault");
    let mut server = start_server(&project, &vault, port, &bin);
    wait_until(|| async { client.get(format!("{base}/api/runs")).send().await.is_ok() }).await;
    let task: Value = client
        .post(format!("{base}/api/tasks"))
        .json(&json!({
            "title":"Restart test", "description":"Finish after restart", "pipelineId":"factory"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let task_id = task["id"].as_str().unwrap().to_owned();
    let start_client = client.clone();
    let start_url = format!("{base}/api/tasks/{task_id}/runs");
    let original_request = tokio::spawn(async move { start_client.post(start_url).send().await });
    wait_until(|| async {
        std::fs::read_to_string(&prompts)
            .is_ok_and(|prompt| prompt.contains("Finish after restart"))
    })
    .await;
    let runs: Vec<Value> = client
        .get(format!("{base}/api/runs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    let run_id = runs[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(runs[0]["status"], "running");
    let worktree = runs[0]["worktree"]["path"].as_str().unwrap().to_owned();
    std::fs::write(Path::new(&worktree).join("preserved.txt"), "keep").unwrap();

    server.0.kill().unwrap();
    server.0.wait().unwrap();
    drop(server);
    let _server = start_server(&project, &vault, port, &bin);
    wait_until(|| async { client.get(format!("{base}/api/runs")).send().await.is_ok() }).await;
    let run_url = format!("{base}/api/runs/{run_id}");
    wait_until(|| async {
        match client.get(&run_url).send().await {
            Ok(response) => response.json::<Value>().await.is_ok_and(|run| {
                run["status"] == "failed"
                    && run["endedAt"].is_string()
                    && run["events"].as_array().is_some_and(|events| {
                        events.iter().any(|event| event["message"] == "Run stopped")
                    })
                    && run["steps"].as_array().is_some_and(|steps| {
                        steps.iter().any(|step| {
                            step["error"]
                                .as_str()
                                .is_some_and(|error| error.contains("reconcile side effects"))
                        })
                    })
            }),
            Err(_) => false,
        }
    })
    .await;
    let run: Value = client
        .get(&run_url)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(run["id"], run_id);
    assert_eq!(run["worktree"]["path"], worktree);
    assert_eq!(
        std::fs::read_to_string(Path::new(&worktree).join("preserved.txt")).unwrap(),
        "keep"
    );
    assert_eq!(run["steps"][0]["status"], "failed");
    assert!(run["startedAt"].is_string());
    assert!(run["endedAt"].is_string());
    assert!(run["durationMs"].is_number());
    assert!(run["steps"][0]["startedAt"].is_string());
    assert!(run["steps"][0]["endedAt"].is_string());
    assert!(run["steps"][0]["durationMs"].is_number());
    assert!(run["steps"].as_array().unwrap().iter().any(|step| {
        step["error"]
            .as_str()
            .is_some_and(|error| error.contains("reconcile side effects"))
    }));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        std::fs::read_to_string(prompts)
            .unwrap()
            .lines()
            .filter(|line| *line == "started")
            .count(),
        1,
        "interrupted agent must not be replayed automatically"
    );
    original_request.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminating_the_server_stops_shell_steps_and_leaves_the_run_recoverable() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir_all(project.join(".baton")).unwrap();
    git(&project, &["init", "-q"]);
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    git(
        &project,
        &[
            &identity[..],
            &["commit", "--allow-empty", "-qm", "initial"],
        ]
        .concat(),
    );
    let pid_file = temp.path().join("step.pid");
    common::write_config(
        &project,
        &json!({
            "schemaVersion":7, "agents":[],
            "pipelines":[{"id":"shell", "steps":[
                {"id":"wait", "name":"Wait", "type":"shell", "timeoutSeconds":60,
                 "command":format!("echo $$ > '{}'; sleep 60", pid_file.display()),
                 "transitions":[{"outcome":"completed", "to":null}, {"outcome":"failed", "to":null}]}
            ]}]
        }),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();
    let vault = temp.path().join("vault");
    let mut server = start_server(&project, &vault, port, temp.path());
    wait_until(|| async { client.get(format!("{base}/api/runs")).send().await.is_ok() }).await;
    let task: Value = client
        .post(format!("{base}/api/tasks"))
        .json(&json!({"title":"Stop", "description":"Stop", "pipelineId":"shell"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let start_url = format!("{base}/api/tasks/{}/runs", task["id"].as_str().unwrap());
    let request = tokio::spawn(client.post(start_url).send());
    let step_pid = || {
        std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|pid| pid.trim().parse::<u32>().ok())
    };
    wait_until(|| async { step_pid().is_some() }).await;
    let alive = |pid: u32| {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    let pid = step_pid().unwrap();
    assert!(alive(pid));

    let signalled = std::time::Instant::now();
    let server_pid = server.0.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &server_pid])
            .status()
            .unwrap()
            .success()
    );
    assert!(server.0.wait().unwrap().success());
    assert!(signalled.elapsed() < Duration::from_secs(10));
    wait_until(|| async { !alive(pid) }).await;
    request.abort();

    // The step was interrupted by the shutdown; it must not be recorded as an ordinary failure.
    let run = std::fs::read_dir(project.join(".baton/runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .unwrap();
    let run: Value = serde_json::from_slice(&std::fs::read(run).unwrap()).unwrap();
    assert_eq!(run["status"], "running");
}
