use crate::common;

use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

struct Fixture {
    _temp: tempfile::TempDir,
    path: PathBuf,
    vault: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        let output = Command::new("git").arg("init").arg(&path).output().unwrap();
        assert!(output.status.success());
        fs::create_dir(path.join(".baton")).unwrap();
        let example =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/session-factory/.baton");
        fs::copy(example.join("project.yml"), path.join(".baton/project.yml")).unwrap();
        for name in ["agents", "pipelines"] {
            fs::create_dir(path.join(".baton").join(name)).unwrap();
            for entry in fs::read_dir(example.join(name)).unwrap() {
                let entry = entry.unwrap();
                fs::copy(
                    entry.path(),
                    path.join(".baton").join(name).join(entry.file_name()),
                )
                .unwrap();
            }
        }
        fs::write(path.join("uncommitted"), "preserve").unwrap();
        let vault = path.join("vault");
        Self {
            _temp: temp,
            path,
            vault,
        }
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_baton"));
        command
            .current_dir(&self.path)
            .env("BATON_CREDENTIAL_DIR", &self.vault);
        command
    }
    fn work(&self, args: &[&str]) -> Output {
        self.command().arg("work").args(args).output().unwrap()
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command().arg("run").args(args).output().unwrap()
    }
    fn value(&self, args: &[&str]) -> Value {
        let output = self.work(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn automatic_run_executes_managed_pipeline_with_fake_runtime() {
    let fixture = Fixture::new();
    for entry in fs::read_dir(fixture.path.join(".baton/agents")).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            text.replacen("provider: pi\n", "provider: fake\n", 1),
        )
        .unwrap();
    }
    fs::write(
        fixture.path.join(".baton/pipelines/factory.yml"),
        "---\nid: factory\nsteps:\n- id: execute\n  name: Execute\n  agentId: implementer\n  transitions:\n  - outcome: completed\n    to: human\n  type: agent\n- id: human\n  name: Human\n  transitions:\n  - outcome: approved\n    to: null\n  - outcome: failed\n    to: null\n  - outcome: completed\n    to: null\n  type: human\n",
    )
    .unwrap();
    let git = Command::new("git")
        .current_dir(&fixture.path)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ])
        .output()
        .unwrap();
    assert!(git.status.success());
    let output = fixture
        .command()
        .args([
            "run",
            fixture.path.to_str().unwrap(),
            "factory",
            "task prompt",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(run.get("id").is_some());
    assert_eq!(run["status"], "waitingHuman");
    assert_eq!(run["worktree"]["owner"], run["id"]);
}

#[test]
fn automatic_run_pause_can_be_resolved_through_server_api() {
    let fixture = Fixture::new();
    for entry in fs::read_dir(fixture.path.join(".baton/agents")).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            text.replacen("provider: pi\n", "provider: fake\n", 1),
        )
        .unwrap();
    }
    fs::write(
        fixture.path.join(".baton/pipelines/factory.yml"),
        "---\nid: factory\nsteps:\n- id: execute\n  name: Execute\n  agentId: implementer\n  transitions:\n  - outcome: completed\n    to: human\n  type: agent\n- id: human\n  name: Human\n  transitions:\n  - outcome: approved\n    to: null\n  - outcome: failed\n    to: null\n  - outcome: completed\n    to: null\n  type: human\n",
    )
    .unwrap();
    let git = Command::new("git")
        .current_dir(&fixture.path)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ])
        .output()
        .unwrap();
    assert!(git.status.success());
    let output = fixture
        .command()
        .args([
            "run",
            fixture.path.to_str().unwrap(),
            "factory",
            "task prompt",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = run["id"].as_str().unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut server = Server(
        fixture
            .command()
            .env("BATON_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(server.0.try_wait().unwrap().is_none(), "server exited");
        assert!(Instant::now() < deadline, "server startup timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let response = Command::new("curl")
        .args([
            "-sS",
            "-X",
            "POST",
            "-H",
            "content-type: application/json",
            "-d",
            r#"{"outcome":"approved","response":"approved"}"#,
            &format!("http://127.0.0.1:{port}/api/runs/{id}/actions"),
        ])
        .output()
        .unwrap();
    assert!(
        response.status.success(),
        "status={} stderr={} body={}",
        response.status,
        String::from_utf8_lossy(&response.stderr),
        String::from_utf8_lossy(&response.stdout)
    );
    let updated: Value = serde_json::from_slice(&response.stdout).unwrap();
    assert_eq!(
        updated["id"],
        id,
        "{}",
        String::from_utf8_lossy(&response.stdout)
    );
    assert_eq!(updated["status"], "succeeded");
}

#[test]
fn automatic_run_reports_invalid_pipeline_from_managed_start_command() {
    let fixture = Fixture::new();
    let output = fixture
        .command()
        .args([
            "run",
            fixture.path.to_str().unwrap(),
            "missing-pipeline",
            "task prompt",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Selected pipeline does not exist"));
}

#[test]
fn run_auto_escape_consumes_flag_and_uses_positional_form() {
    let fixture = Fixture::new();
    let output = fixture
        .command()
        .args(["run", "--auto", "missing-project", "factory", "task"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(!error.contains("Usage: baton run"));
}

#[test]
fn run_stepwise_alias_and_work_alias_produce_same_pipeline_listing() {
    let fixture = Fixture::new();
    let old = fixture.work(&["pipelines"]);
    let new = fixture.run(&["pipelines"]);
    assert_eq!(old.status.success(), new.status.success());
    assert_eq!(old.stdout, new.stdout);
    assert_eq!(old.stderr, new.stderr);
}

#[cfg(unix)]
#[test]
fn cli_persists_reported_handoff_instead_of_pi_final_response() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.path.join("fake-bin");
    fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    fs::write(&pi, r##"#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = '--session-dir' ]; then shift; session="$1"; fi
  if [ "$1" = '--session-id' ]; then shift; id="$1"; fi
  shift
done
mkdir -p "$session"
prompt=$(cat)
printf '%s\\n' "$prompt" >> "$session/inputs"
printf '{"type":"session","id":"%s","cwd":"%s"}\n{"type":"message","message":{"role":"user","content":"prior-conversation"}}\n{"type":"message","message":{"role":"assistant"}}\n' "$id" "$PWD" > "$session/test_$id.jsonl"
printf '{"loop_complete":true,"outcome":"completed","summary":"TOOL HANDOFF","structured_handoff":{"version":1,"summary":"TOOL HANDOFF"}}' > "$BATON_PI_OUTCOME_FILE"
printf 'FINAL ANSWER'
"##).unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Implement", "provider":"pi", "skillIds":[], "allowedTools":["report_outcome"]}],
            "pipelines": [{"id":"factory", "steps":[{"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":"review"}]}, {"id":"review", "name":"Review", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":null}]}]}]
        }),
    );
    let start = f.value(&["start", "--issue", "Implement feature"]);
    let output = f
        .command()
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .args(["work", "execute", "--run", start["id"].as_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status = f.value(&["status", "--run", start["id"].as_str().unwrap()]);
    assert_eq!(status["steps"][0]["output"], "TOOL HANDOFF");
    assert_eq!(status["currentStep"], "review");
    let next = f.value(&["next", "--run", start["id"].as_str().unwrap()]);
    assert!(next.to_string().contains("TOOL HANDOFF"), "{next}");
    assert!(
        !status["steps"][0]["output"]
            .as_str()
            .unwrap()
            .contains("FINAL ANSWER")
    );
}

#[cfg(unix)]
#[test]
fn agent_timeout_fails_and_persists_without_retrying() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.path.join("fake-bin");
    fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    fs::write(
        &pi,
        "#!/bin/sh\ncat >/dev/null\necho ready > \"$PI_READY\"\nsleep 5\n",
    )
    .unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Implement", "provider":"pi", "skillIds":[]}],
            "pipelines": [{"id":"factory", "steps":[
                {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "timeoutSeconds":1, "transitions":[{"outcome":"completed", "to":null}]}
            ]}]
        }),
    );
    let ready = f.path.join("pi-ready");
    let start = f.value(&["start", "--issue", "Implement feature"]);
    let mut command = f.command();
    command
        .env("PI_READY", &ready)
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .args(["work", "execute", "--run", start["id"].as_str().unwrap()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut process = command.spawn().unwrap();
    let watchdog = Instant::now();
    loop {
        if process.try_wait().unwrap().is_some() {
            break;
        }
        if watchdog.elapsed() > Duration::from_secs(10) {
            let _ = process.kill();
            let _ = process.wait();
            panic!("baton work execute exceeded the test watchdog");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = process.wait_with_output().unwrap();
    assert!(ready.exists(), "fake Pi did not start");
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("Step build timed out after 1 seconds"),
        "{message}"
    );
    let run = f.value(&["status", "--run", start["id"].as_str().unwrap()]);
    assert_eq!(run["status"], "failed");
    assert_eq!(run["steps"].as_array().unwrap().len(), 1);
    assert_eq!(run["steps"][0]["status"], "failed");
    assert!(
        run["steps"][0]["error"]
            .as_str()
            .unwrap()
            .contains("Step build timed out after 1 seconds")
    );
}

#[cfg(unix)]
#[test]
fn report_corrections_are_recorded_and_do_not_use_up_iterations() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.path.join("fake-bin");
    fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    // The first report lacks the handoff summary; the second one is valid. No final text.
    fs::write(&pi, r##"#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = '--session-dir' ]; then shift; session="$1"; fi
  if [ "$1" = '--session-id' ]; then shift; id="$1"; fi
  if [ "$1" = '--session' ]; then shift; file="$1"; fi
  shift
done
prompt=$(cat)
[ "$BATON_PI_TERMINATE_ON_REPORT" = 1 ] || exit 9
if [ -z "$file" ]; then
  file="$session/test_$id.jsonl"
  printf '{"type":"session","id":"%s","cwd":"%s"}\n' "$id" "$PWD" > "$file"
fi
printf '{"type":"message","message":{"role":"user"}}\n{"type":"message","message":{"role":"assistant","usage":{"input":10,"output":5,"cacheRead":90,"cacheWrite":0,"cost":{"total":0.001}}}}\n' >> "$file"
case "$prompt" in
  *'Baton rejected your previous report'*) handoff='{"summary":"Done"}' ;;
  *) handoff='{"findings":[]}' ;;
esac
printf '{"loop_complete":true,"outcome":"completed","summary":"Done","structured_handoff":%s}' "$handoff" > "$BATON_PI_OUTCOME_FILE"
"##).unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Implement", "provider":"pi", "skillIds":[]}],
            "pipelines": [{"id":"factory", "steps":[
                {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "maxAttempts":1, "transitions":[{"outcome":"completed", "to":"check"}]},
                {"id":"check", "name":"Check", "type":"shell", "command":"true", "transitions":[{"outcome":"completed", "to":null}]}
            ]}]
        }),
    );
    let start = f.value(&["start", "--issue", "Implement feature"]);
    let id = start["id"].as_str().unwrap();
    for _ in 0..2 {
        let output = f
            .command()
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .args(["work", "execute", "--run", id])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let run = f.value(&["status", "--run", id]);
    assert_eq!(run["status"], "succeeded");
    let contents = |kind: &str| -> Vec<String> {
        run["trace"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == kind)
            .map(|entry| entry["content"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(contents("ralphIteration"), ["Ralph loop 1/1"]);
    let rejected = contents("reportRejected");
    assert_eq!(rejected.len(), 1);
    assert!(
        rejected[0].contains("missing field `summary`"),
        "{rejected:?}"
    );
    assert!(
        run["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| { event["message"] == "Baton rejected the agent's report" })
    );
    let usage = &run["steps"][0]["usage"];
    assert_eq!(usage["inputTokens"], 200);
    assert_eq!(usage["cacheReadTokens"], 180);
    assert_eq!(usage["estimatedCost"], "0.002");
    let progress = f.value(&["progress", "--run", id]);
    assert_eq!(progress["usageSummary"]["cost"], "0.002");
}

#[cfg(unix)]
#[test]
fn a_revise_outcome_ends_the_review_step_even_if_the_task_is_unfinished() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.path.join("fake-bin");
    fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    let calls = f.path.join("calls");
    fs::write(&pi, format!(r##"#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = '--session-dir' ]; then shift; session="$1"; fi
  if [ "$1" = '--session-id' ]; then shift; id="$1"; fi
  shift
done
cat > /dev/null
printf x >> '{}'
printf '{{"type":"session","id":"%s","cwd":"%s"}}\n{{"type":"message","message":{{"role":"user"}}}}\n{{"type":"message","message":{{"role":"assistant"}}}}\n' "$id" "$PWD" > "$session/test_$id.jsonl"
printf '{{"loop_complete":false,"outcome":"revise","summary":"Needs work","structured_handoff":{{"summary":"Needs work"}}}}' > "$BATON_PI_OUTCOME_FILE"
"##, calls.display())).unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Review", "provider":"pi", "skillIds":[]}],
            "pipelines": [{"id":"factory", "steps":[
                {"id":"review", "name":"Review", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":null}, {"outcome":"revise", "to":"build"}]},
                {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":null}]}
            ]}]
        }),
    );
    let start = f.value(&["start", "--issue", "Implement feature"]);
    let id = start["id"].as_str().unwrap();
    let output = f
        .command()
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .args(["work", "execute", "--run", id])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(calls).unwrap(), "x");
    let run = f.value(&["status", "--run", id]);
    assert_eq!(run["steps"][0]["outcome"], "revise");
    assert_eq!(run["currentStep"], "build");
}

#[cfg(unix)]
#[test]
fn refine_reuses_pi_conversation_in_the_same_worktree_and_rejects_missing_history() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.path.join("fake-bin");
    fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    fs::write(
        &pi,
        r##"#!/bin/sh
session_dir=""
existing=""
session_id=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --session-dir) shift; session_dir="$1" ;;
    --session) shift; existing="$1" ;;
    --session-id) shift; session_id="$1" ;;
  esac
  shift
done
prompt=$(cat)
printf '%s\t%s\n' "$session_dir" "$existing" >> "$PI_CALL_LOG"
printf '%s\n---END---\n' "$prompt" >> "$PI_PROMPT_LOG"
mkdir -p "$session_dir"
if [ -z "$existing" ]; then
  printf '{"type":"session","id":"%s","cwd":"%s"}\n{"type":"message","message":{"role":"user"}}\n{"type":"message","message":{"role":"assistant"}}\n' "$session_id" "$PWD" > "$session_dir/session_$session_id.jsonl"
fi
printf '{"loop_complete":true,"outcome":"completed","summary":"agent summary","structured_handoff":{"version":1,"summary":"agent summary"}}' > "$BATON_PI_OUTCOME_FILE"
printf 'completed'
"##,
    )
    .unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Implement", "provider":"pi", "skillIds":[], "allowedTools":["report_outcome"]}],
            "pipelines": [{"id":"factory", "steps":[{"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":null}]}]}]
        }),
    );
    let call_log = f.path.join("pi-calls.log");
    let prompt_log = f.path.join("pi-prompts.log");
    let env_path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let original = f.value(&["start", "--issue", "Implement feature"]);
    let original_id = original["id"].as_str().unwrap();
    let execute = |id: &str| {
        f.command()
            .env("PATH", &env_path)
            .env("PI_CALL_LOG", &call_log)
            .env("PI_PROMPT_LOG", &prompt_log)
            .args(["work", "execute", "--run", id])
            .output()
            .unwrap()
    };
    let completed = execute(original_id);
    assert!(
        completed.status.success(),
        "{}",
        String::from_utf8_lossy(&completed.stderr)
    );
    assert_eq!(
        f.value(&["status", "--run", original_id])["status"],
        "succeeded"
    );
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Updated instructions", "provider":"pi", "skillIds":[], "allowedTools":["report_outcome"]}],
            "pipelines": [{"id":"factory", "steps":[{"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":null}]}]}]
        }),
    );

    let refined = f.value(&[
        "refine",
        "--run",
        original_id,
        "--instruction",
        "Fix the remaining edge case",
    ]);
    let refined_id = refined["id"].as_str().unwrap();
    assert_ne!(refined_id, original_id);
    let old_status = f.value(&["status", "--run", original_id]);
    let new_status = f.value(&["status", "--run", refined_id]);
    assert_eq!(old_status["status"], "succeeded");
    assert_eq!(new_status["status"], "running");
    assert_eq!(new_status["session"]["workspace"], f.path.to_str().unwrap());
    assert_eq!(new_status["session"]["conversationId"], original_id);
    assert_eq!(
        new_status["session"]["conversationAgents"],
        json!(["worker"])
    );
    assert_eq!(
        new_status["configSnapshot"]["agents"][0]["instructions"],
        "Updated instructions"
    );
    assert!(
        new_status["handoff"]
            .as_str()
            .unwrap()
            .contains("agent summary"),
        "{new_status}"
    );
    assert!(
        new_status["handoff"]
            .as_str()
            .unwrap()
            .contains("Fix the remaining edge case")
    );

    let completed_refinement = execute(refined_id);
    assert!(
        completed_refinement.status.success(),
        "{}",
        String::from_utf8_lossy(&completed_refinement.stderr)
    );
    assert_eq!(
        f.value(&["status", "--run", refined_id])["status"],
        "succeeded"
    );
    let calls = fs::read_to_string(&call_log).unwrap();
    let calls: Vec<_> = calls.lines().collect();
    assert_eq!(calls.len(), 2);
    let (first_dir, first_session) = calls[0].split_once('\t').unwrap();
    let (second_dir, second_session) = calls[1].split_once('\t').unwrap();
    assert_eq!(first_dir, second_dir);
    assert!(first_session.is_empty());
    assert!(second_session.starts_with(first_dir));
    let prompts = fs::read_to_string(&prompt_log).unwrap();
    let refined_prompt = prompts.split("---END---").nth(1).unwrap();
    assert!(refined_prompt.contains("agent summary"));
    assert!(refined_prompt.contains("Fix the remaining edge case"));

    let final_refinement = f.value(&[
        "refine",
        "--run",
        refined_id,
        "--instruction",
        "Check missing conversation recovery",
    ]);
    let final_id = final_refinement["id"].as_str().unwrap();
    let conversation = PathBuf::from(first_dir);
    fs::remove_dir_all(&conversation).unwrap();
    let missing = execute(final_id);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("session is missing"));
    assert_eq!(f.value(&["status", "--run", final_id])["status"], "failed");
}

#[cfg(unix)]
#[test]
fn pi_policy_failure_is_persisted_without_provider_diagnostics() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let bin = f.path.join("fake-bin");
    fs::create_dir(&bin).unwrap();
    let pi = bin.join("pi");
    fs::write(&pi, r##"#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = '--session-dir' ]; then shift; session="$1"; fi
  if [ "$1" = '--session-id' ]; then shift; id="$1"; fi
  shift
done
cat >/dev/null
printf '{"type":"session","id":"%s","cwd":"%s"}\n{"type":"message","message":{"role":"user"}}\n{"type":"message","message":{"role":"assistant","stopReason":"error","errorMessage":"content_policy secret-provider-diagnostic"}}\n' "$id" "$PWD" > "$session/test_$id.jsonl"
exit 1
"##).unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion":7,
            "agents":[{"id":"worker","systemPrompt":"Implement","provider":"pi","skillIds":[],"allowedTools":["report_outcome"]}],
            "pipelines":[{"id":"factory","steps":[{"id":"build","name":"Build","type":"agent","agentId":"worker","transitions":[{"outcome":"completed","to":null}]}]}]
        }),
    );
    let run = f.value(&["start", "--issue", "Implement feature"]);
    let id = run["id"].as_str().unwrap();
    let output = f
        .command()
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .args(["work", "execute", "--run", id])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("content policy"));
    assert!(!error.contains("secret-provider-diagnostic"));
    let status = f.value(&["status", "--run", id]);
    assert_eq!(status["status"], "failed");
    assert!(
        status["steps"][0]["error"]
            .as_str()
            .unwrap()
            .contains("content policy")
    );
    assert!(!status.to_string().contains("secret-provider-diagnostic"));
    assert_eq!(
        fs::read_to_string(f.path.join("uncommitted")).unwrap(),
        "preserve"
    );
}

#[test]
fn start_rejects_removed_max_attempts_flag_and_help_omits_it() {
    let f = Fixture::new();
    let output = f.work(&["start", "--issue", "task", "--max-attempts", "3"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("max-attempts"));
    let output = f.work(&["--help"]);
    let help: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!help["help"].as_str().unwrap().contains("max-attempts"));
}

#[test]
fn pipelines_lists_configured_ids_and_reports_invalid_configuration() {
    let f = Fixture::new();
    let pipelines = f.value(&["pipelines"]);
    assert!(pipelines.as_array().unwrap().contains(&json!("factory")));

    common::write_config(
        &f.path,
        &json!({"schemaVersion": 7, "agents": [], "pipelines": []}),
    );
    assert_eq!(f.value(&["pipelines"]), json!([]));

    fs::write(f.path.join(".baton/project.yml"), "not: [valid").unwrap();
    let output = f.work(&["pipelines"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("Invalid"));
}

#[test]
fn progress_is_read_only_and_never_returns_runtime_trace_strings() {
    let f = Fixture::new();
    let start = f.value(&["start", "--issue", "task"]);
    let id = start["id"].as_str().unwrap();
    let empty_progress = f.value(&["progress", "--run", id]);
    assert_eq!(empty_progress["activity"], serde_json::Value::Null);
    assert_eq!(empty_progress["available"], false);
    assert_eq!(empty_progress["truncated"], false);
    let path = f.path.join(".baton/work").join(format!("{id}.json"));
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["trace"] = json!([
        {
            "attempt": 999,
            "occurredAt": "now",
            "kind": "credential=secret",
            "content": "DO NOT LEAK THIS"
        },
        {
            "attempt": 999,
            "occurredAt": "now",
            "kind": "traceTruncated",
            "content": "private marker content"
        }
    ]);
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let before = fs::read(&path).unwrap();
    let progress = f.value(&["progress", "--run", id]);
    assert_eq!(progress["activity"], serde_json::Value::Null);
    assert_eq!(progress["available"], false);
    assert_eq!(progress["truncated"], true);
    assert!(!progress.to_string().contains("private marker content"));
    assert!(!progress.to_string().contains("DO NOT LEAK THIS"));
    assert!(!progress.to_string().contains("credential=secret"));
    assert_eq!(fs::read(&path).unwrap(), before);
    record["trace"].as_array_mut().unwrap().pop();
    let current_attempt = record["steps"].as_array().unwrap().last().unwrap()["attempt"].clone();
    record["trace"].as_array_mut().unwrap().push(json!({
        "attempt": current_attempt,
        "occurredAt": "now",
        "kind": "toolCall",
        "content": "sensitive tool details"
    }));
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let current = f.value(&["progress", "--run", id]);
    assert_eq!(current["activity"], "Tool activity");
    assert_eq!(current["available"], true);
    assert!(!current.to_string().contains("sensitive tool details"));
    record["trace"].as_array_mut().unwrap().last_mut().unwrap()["kind"] = json!("modelRequest");
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let model = f.value(&["progress", "--run", id]);
    assert_eq!(model["activity"], "Agent activity");
    record["trace"].as_array_mut().unwrap().last_mut().unwrap()["kind"] = json!("ralphIteration");
    record["trace"].as_array_mut().unwrap().last_mut().unwrap()["content"] =
        json!("Ralph loop 2/100");
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let loop_progress = f.value(&["progress", "--run", id]);
    assert_eq!(loop_progress["activity"], "Ralph loop 2/100");
    record["steps"].as_array_mut().unwrap().last_mut().unwrap()["attempt"] = json!(2);
    record["trace"].as_array_mut().unwrap().push(json!({
        "attempt": 1,
        "occurredAt": "now",
        "kind": "traceTruncated",
        "content": "Run trace limits reached; later events omitted"
    }));
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let exhausted = f.value(&["progress", "--run", id]);
    assert_eq!(exhausted["attempt"], 2);
    assert_eq!(exhausted["activity"], serde_json::Value::Null);
    assert_eq!(exhausted["available"], false);
    assert_eq!(exhausted["truncated"], true);
}

#[test]
fn cli_persists_steps_across_processes_and_emits_parseable_errors() {
    let f = Fixture::new();
    let start = f.value(&[
        "start",
        "--issue",
        "Fix login. Acceptance criteria: expired sessions recover",
        "--check",
        "build=test -f uncommitted",
    ]);
    let id = start["id"].as_str().unwrap();
    let listed = f.value(&["status"]);
    assert_eq!(listed[0]["id"], id);
    assert!(listed[0].get("steps").is_none());
    assert!(listed[0].get("task").is_none());
    let next = f.value(&["next", "--run", id]);
    assert!(next.get("task").is_none());
    assert!(start.get("task").is_none());
    assert!(start.get("steps").is_none());
    assert_eq!(next["step"]["id"], "build");
    let result = f.path.join("result.json");
    fs::write(&result, json!({"revision":0,"stepId":"build","attempt":1,"outcome":"completed","summary":"Changed and tested login"}).to_string()).unwrap();
    let result = result.to_str().unwrap();
    let submitted = f.value(&["submit", "--run", id, "--result", result]);
    assert_eq!(submitted["currentStep"], "review");
    assert!(submitted.get("steps").is_none());
    assert!(submitted.get("session").is_none());
    assert_eq!(submitted["revision"], 1);
    assert_eq!(
        f.value(&["status", "--run", id])["session"]["submissions"][0]["checks"][0]["exitCode"],
        0
    );
    let duplicate = f.work(&["submit", "--run", id, "--result", result]);
    assert!(!duplicate.status.success());
    let error: Value = serde_json::from_slice(&duplicate.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("Stale"));
    assert_eq!(f.value(&["status", "--run", id])["session"]["revision"], 1);
    assert_eq!(f.value(&["cancel", "--run", id])["status"], "cancelled");
    assert_eq!(
        fs::read_to_string(f.path.join("uncommitted")).unwrap(),
        "preserve"
    );
}

#[test]
fn cli_execute_runs_runtime_and_saves_result_across_processes() {
    let f = Fixture::new();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "systemPrompt":"Implement", "provider":"fake", "skillIds":[]}],
            "pipelines": [{"id":"factory", "steps":[{"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "includeTask":true, "transitions":[{"outcome":"completed", "to":null}]}]}]
        }),
    );
    let start = f.value(&["start", "--issue", "Implement feature"]);
    let id = start["id"].as_str().unwrap();
    assert_eq!(f.value(&["execute", "--run", id])["status"], "succeeded");
    let status = f.value(&["status", "--run", id]);
    assert_eq!(status["steps"][0]["outcome"], "completed");
    assert!(
        status["steps"][0]["input"]
            .as_str()
            .unwrap()
            .contains("Implement feature")
    );
    assert_eq!(
        fs::read_to_string(f.path.join("uncommitted")).unwrap(),
        "preserve"
    );
}

#[test]
fn cli_rejects_execution_of_a_legacy_rig_agent() {
    let f = Fixture::new();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7,
            "agents": [{"id":"worker", "instructions":"Implement", "provider":"rig", "skillIds":[]}],
            "pipelines": [{"id":"factory", "steps":[{"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed","to":null}]}]}]
        }),
    );
    let start = f.value(&[
        "start",
        "--issue",
        "Implement feature",
        "--pipeline",
        "factory",
    ]);
    let result = f.work(&["execute", "--run", start["id"].as_str().unwrap()]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Rig execution was removed"));
}

#[test]
fn cli_is_independent_of_a_running_server_and_rejects_removed_server_option() {
    let f = Fixture::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut server = Server(
        f.command()
            .env("BATON_PORT", port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(server.0.try_wait().unwrap().is_none(), "server exited");
        assert!(Instant::now() < deadline, "server startup timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut command = f.command();
    let output = command
        .env("BATON_PORT", port.to_string())
        .args(["work", "start", "--issue", "Fix login"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let start: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        f.value(&["next", "--run", start["id"].as_str().unwrap()])["attempt"],
        1
    );
    let server_runs =
        baton_adapters::repositories::filesystem_run::FilesystemRunRepository(f.path.clone());
    assert!(server_runs.list().unwrap().is_empty());
    assert!(
        f.path
            .join(".baton/work")
            .join(format!("{}.json", start["id"].as_str().unwrap()))
            .exists()
    );
    let output = f.work(&["status", "--server", "http://127.0.0.1:1"]);
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("--server"));
}

#[test]
fn start_treats_urls_ids_and_requests_as_literal_task_text() {
    let f = Fixture::new();
    for task in [
        "123",
        "https://github.com/klab365/baton/issues/87",
        "Löse Issue https://example.com/issues/123",
    ] {
        let start = f.value(&["start", "--issue", task]);
        let saved = f.value(&["status", "--run", start["id"].as_str().unwrap()]);
        assert_eq!(saved["task"], task);
        assert!(saved["session"]["source"].is_null());
        assert_eq!(start["currentStep"], "build");
    }
}

#[test]
fn warnings_go_to_stderr_and_keep_stdout_valid_json() {
    let f = Fixture::new();
    let skill = f.path.join(".agents/skills/broken");
    fs::create_dir_all(&skill).unwrap();
    // The missing closing delimiter makes the skill invalid; no agent uses it.
    fs::write(skill.join("SKILL.md"), "---\nname: PRIVATE_MARKER").unwrap();
    let output = f
        .command()
        .env_remove("RUST_LOG")
        .args(["work", "start", "--issue", "Implement feature"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(run["status"], "running");
    assert!(stderr.contains("Skipping invalid skill"), "{stderr}");
    assert!(!stderr.contains("PRIVATE_MARKER"), "{stderr}");
}

#[test]
fn work_help_and_errors_are_json_without_a_format_flag() {
    let f = Fixture::new();
    for args in [vec![], vec!["--help"], vec!["-h"]] {
        let output = f.work(&args);
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let help: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(help["help"].as_str().unwrap().contains("baton work"));
    }
    let invalid = f.path.join("invalid.json");
    fs::write(&invalid, "not JSON").unwrap();
    for args in [
        vec!["next"],
        vec!["status", "--json"],
        vec![
            "submit",
            "--run",
            "some-run",
            "--result",
            invalid.to_str().unwrap(),
        ],
        vec!["start", "--issue", "test", "--pipeline", "unknown-pipeline"],
    ] {
        let output = f.work(&args);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert!(!error["error"].as_str().unwrap().is_empty());
    }
}
