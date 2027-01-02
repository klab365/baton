use crate::common;

use baton_cli::work::application::{WorkApplication, WorkCommand};
use serde_json::{Value, json};
struct Fixture {
    _temp: tempfile::TempDir,
    path: std::path::PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        std::fs::create_dir(path.join(".baton")).unwrap();
        common::write_config(
            &path,
            &json!({
                "schemaVersion": 7,
                "agents": [{"id":"worker", "instructions":"Follow the original issue and its acceptance criteria", "skillIds":[]}],
                "pipelines": [{"id":"factory", "steps":[
                    {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[
                        {"outcome":"revise", "to":"build"},
                        {"outcome":"completed", "to":"review"}
                    ]},
                    {"id":"review", "name":"Review", "type":"agent", "agentId":"worker", "transitions":[
                        {"outcome":"completed", "to":"human"},
                        {"outcome":"revise", "to":"build"}
                    ]},
                    {"id":"human", "name":"Human decision", "type":"human", "transitions":[{"outcome":"approved", "to":null}, {"outcome":"failed", "to":null}, {"outcome":"completed", "to":null}]}
                ]}]
            }),
        );
        std::fs::write(path.join("uncommitted.txt"), "keep me").unwrap();
        Self { _temp: temp, path }
    }
    fn app(&self) -> WorkApplication {
        WorkApplication::new(self.path.clone()).unwrap()
    }
    async fn call(&self, app: &WorkApplication, command: Value) -> Result<Value, String> {
        let command: WorkCommand = serde_json::from_value(command).unwrap();
        let mutation = !matches!(
            &command,
            WorkCommand::Next { .. } | WorkCommand::Status { .. }
        );
        let result = app.execute(command).await?;
        if mutation {
            app.execute(WorkCommand::Status {
                id: Some(result["id"].as_str().unwrap().into()),
            })
            .await
        } else {
            Ok(result)
        }
    }
    async fn start(&self, app: &WorkApplication, limit: u32, checks: Value) -> Value {
        let mut config = common::read_config(&self.path);
        config["pipelines"][0]["maxAttempts"] = json!(limit);
        common::write_config(&self.path, &config);
        self.call(app, json!({"command":"start", "task":"Issue body\nAcceptance criteria: preserve the original wording", "source":"https://github.com/a/b/issues/1", "pipeline":null, "checks":checks})).await.unwrap()
    }
    async fn submit(
        &self,
        app: &WorkApplication,
        run: &Value,
        outcome: &str,
    ) -> Result<Value, String> {
        self.call(app, submission(run, outcome)).await
    }
    async fn respond(&self, app: &WorkApplication, run: &Value) -> Result<Value, String> {
        self.respond_with(app, run, "responded").await
    }
    async fn respond_with(
        &self,
        app: &WorkApplication,
        run: &Value,
        outcome: &str,
    ) -> Result<Value, String> {
        let step = run["steps"].as_array().unwrap().last().unwrap();
        self.call(app, json!({"command":"respond", "id":run["id"], "action":{
            "revision":run["session"]["revision"], "stepId":run["currentStep"], "attempt":step["attempt"],
            "outcome":outcome, "response":"Continue with the selected next step"
        }})).await
    }
}
fn submission(run: &Value, outcome: &str) -> Value {
    let step = run["steps"].as_array().unwrap().last().unwrap();
    json!({"command":"submit", "id":run["id"], "result":{
        "revision":run["session"]["revision"], "stepId":step["stepId"], "attempt":step["attempt"],
        "outcome":outcome, "summary":"Result and acceptance criterion verification"
    }})
}

#[tokio::test]
async fn external_worker_submission_persists_reported_usage() {
    let f = Fixture::new();
    let app = f.app();
    let run = f.start(&app, 10, json!([])).await;
    let item = f
        .call(&app, json!({"command":"next","id":run["id"]}))
        .await
        .unwrap();
    let usage = json!({
        "inputTokens":1200,"outputTokens":300,"cacheReadTokens":10,"cacheWriteTokens":0,
        "estimatedCost":"0.02","currency":"USD","priceUnit":"perMillionTokens",
        "coverage":"complete","priceSource":"models.dev","priceCheckedAt":"2026-11-28T00:00:00Z"
    });
    let completed = f
        .call(
            &app,
            json!({"command":"submit","id":run["id"],"result":{
                "revision":item["revision"],"stepId":item["step"]["id"],"attempt":item["attempt"],
                "outcome":"completed","summary":"done","usage":usage
            }}),
        )
        .await
        .unwrap();
    assert_eq!(completed["steps"][0]["usage"]["inputTokens"], 1200);
    assert_eq!(completed["steps"][0]["usage"]["estimatedCost"], "0.02");
}

#[tokio::test]
async fn external_human_response_exposes_composed_handoff_to_next_worker() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"] = json!([
        {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"blocked","to":"help"},{"outcome":"completed","to":null}]},
        {"id":"help", "name":"Help", "type":"human", "transitions":[{"outcome":"completed","to":"build"}]}
    ]);
    common::write_config(&f.path, &config);
    let app = f.app();
    let run = f.start(&app, 10, json!([])).await;
    let started = f
        .call(&app, json!({"command":"next","id":run["id"]}))
        .await
        .unwrap();
    let blocked = f.call(&app, json!({"command":"submit","id":run["id"],"result":{
        "revision":started["revision"],"stepId":"build","attempt":started["attempt"],"outcome":"blocked","summary":"prior blocker diagnosis"
    }})).await.unwrap();
    let human_attempt = blocked["steps"].as_array().unwrap().last().unwrap()["attempt"].clone();
    let invalid = json!({"command":"respond","id":run["id"],"action":{
        "revision":blocked["session"]["revision"],"stepId":"help","attempt":human_attempt,"outcome":"approved","response":"bad choice"
    }});
    assert!(f.call(&app, invalid).await.is_err());
    let unchanged = f
        .call(&app, json!({"command":"status","id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(unchanged, blocked);
    let oversized = "x".repeat(16_385);
    let invalid = json!({"command":"respond","id":run["id"],"action":{
        "revision":blocked["session"]["revision"],"stepId":"help","attempt":human_attempt,"outcome":"completed","response":oversized
    }});
    assert!(f.call(&app, invalid).await.is_err());
    assert_eq!(
        f.call(&app, json!({"command":"status","id":run["id"]}))
            .await
            .unwrap(),
        blocked
    );
    let human = f.call(&app, json!({"command":"respond","id":run["id"],"action":{
        "revision":blocked["session"]["revision"],"stepId":"help","attempt":human_attempt,"outcome":"completed","response":"use cached artifact"
    }})).await.unwrap();
    let next = f
        .call(&app, json!({"command":"next","id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(
        human["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|step| step["stepId"] == "help")
            .unwrap()["output"],
        "use cached artifact"
    );
    assert!(
        next["handoff"]
            .as_str()
            .unwrap()
            .contains("prior blocker diagnosis")
    );
    assert!(
        next["handoff"]
            .as_str()
            .unwrap()
            .contains("use cached artifact")
    );
    assert_eq!(next["lastResult"]["output"], "use cached artifact");
    assert!(
        next["humanDecisions"][0]
            .as_str()
            .unwrap()
            .contains("use cached artifact")
    );
    let blocked_again = f.call(&app, json!({"command":"submit","id":run["id"],"result":{
        "revision":next["revision"],"stepId":"build","attempt":next["attempt"],"outcome":"blocked","summary":"new blocker"
    }})).await.unwrap();
    assert!(
        !blocked_again["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["message"]
                == "Step build repeated an identical blocker after a human response")
    );
    let attempt = blocked_again["steps"].as_array().unwrap().last().unwrap()["attempt"].clone();
    f.call(&app, json!({"command":"respond","id":run["id"],"action":{
        "revision":blocked_again["session"]["revision"],"stepId":"help","attempt":attempt,"outcome":"completed","response":"correction: use fresh artifact"
    }})).await.unwrap();
    drop(app);
    let app = f.app();
    let recovered = f
        .call(&app, json!({"command":"next","id":run["id"]}))
        .await
        .unwrap();
    let decisions = recovered["humanDecisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 2);
    assert!(
        decisions[0]
            .as_str()
            .unwrap()
            .contains("use cached artifact")
    );
    assert!(
        decisions[1]
            .as_str()
            .unwrap()
            .contains("correction: use fresh artifact")
    );
    let repeated = f.call(&app, json!({"command":"submit","id":run["id"],"result":{
        "revision":recovered["revision"],"stepId":"build","attempt":recovered["attempt"],"outcome":"blocked","summary":" NEW   BLOCKER "
    }})).await.unwrap();
    assert_eq!(repeated["currentStep"], "help");
    assert_eq!(repeated["status"], "waitingHuman");
    drop(app);
    let reloaded = f
        .call(&f.app(), json!({"command":"status","id":run["id"]}))
        .await
        .unwrap();
    assert!(
        reloaded["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["message"]
                == "Step build repeated an identical blocker after a human response")
    );
    assert!(
        reloaded["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|step| step["output"] == " NEW   BLOCKER ")
    );
}

#[tokio::test]
async fn new_external_session_defaults_pipeline_and_session_limits_to_fifty() {
    let f = Fixture::new();
    let app = f.app();
    let run = f
        .call(
            &app,
            json!({"command":"start", "task":"task", "source":null, "pipeline":null, "checks":[]}),
        )
        .await
        .unwrap();
    assert_eq!(run["configSnapshot"]["pipelines"][0]["maxAttempts"], 50);
    assert_eq!(run["session"]["maxAttempts"], 50);
}

#[tokio::test]
async fn status_recovers_an_interrupted_execution_after_restart() {
    use baton_adapters::repositories::filesystem_work::FilesystemWorkRepository;
    use baton_core::{
        domain::pipeline::{RunEvent, Status},
        ports::runs::RunRepository,
    };
    let f = Fixture::new();
    let app = f.app();
    let started = f.start(&app, 5, json!([])).await;
    let id = started["id"].as_str().unwrap().to_owned();
    drop(app);
    let repository = FilesystemWorkRepository(f.path.clone());
    let mut run = repository.load(&id).unwrap();
    run.events.push(RunEvent {
        run_id: id.clone(),
        status: Status::Running,
        occurred_at: "2026-01-01T00:00:00Z".into(),
        message: Some("External execution started for attempt 1".into()),
    });
    repository.save(&run).unwrap();
    let app = f.app();
    let status = app
        .execute(WorkCommand::Status {
            id: Some(id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(status["status"], "failed");
    assert_eq!(status["steps"][0]["status"], "failed");
    assert!(
        status["steps"][0]["error"]
            .as_str()
            .unwrap()
            .contains("interrupted")
    );
    let status = app
        .execute(WorkCommand::Status {
            id: Some(id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(status["session"]["revision"], 1);
    let resumed = app.execute(WorkCommand::Resume { id }).await.unwrap();
    assert_eq!(resumed["attempt"], 2);
    assert_eq!(
        std::fs::read_to_string(f.path.join("uncommitted.txt")).unwrap(),
        "keep me"
    );
}

#[tokio::test]
async fn resume_interrupted_work_preserves_workspace_and_enforces_attempt_limit() {
    let f = Fixture::new();
    let app = f.app();
    let run = f.start(&app, 2, json!([])).await;
    let id = run["id"].as_str().unwrap().to_owned();
    drop(app);
    let app = f.app();
    let resumed = f
        .call(&app, json!({"command":"resume", "id":id}))
        .await
        .unwrap();
    assert_eq!(resumed["status"], "running");
    assert_eq!(resumed["steps"][0]["status"], "failed");
    assert_eq!(resumed["steps"][1]["attempt"], 2);
    assert_eq!(resumed["session"]["revision"], 1);
    assert_eq!(
        std::fs::read_to_string(f.path.join("uncommitted.txt")).unwrap(),
        "keep me"
    );
    let exhausted = f
        .call(&app, json!({"command":"resume", "id":id}))
        .await
        .unwrap();
    assert_eq!(exhausted["status"], "limitExhausted");
    assert_eq!(exhausted["steps"].as_array().unwrap().len(), 2);
    assert!(app.execute(WorkCommand::Resume { id }).await.is_err());
}

#[tokio::test]
async fn execute_runs_configured_agent_in_existing_workspace() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["agents"][0]["provider"] = json!("fake");
    config["pipelines"][0]["steps"][0]["transitions"] =
        json!([{"outcome":"completed", "to":"review"}]);
    config["pipelines"][0]["steps"][0]["prompt"] = json!("CLI-specific step prompt");
    config["pipelines"][0]["steps"][0]["includeTask"] = json!(true);
    common::write_config(&f.path, &config);
    let app = f.app();
    let run = f.start(&app, 5, json!([])).await;
    let result = f
        .call(&app, json!({"command":"execute", "id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(result["currentStep"], "review");
    assert_eq!(result["steps"][0]["outcome"], "completed");
    assert!(
        result["steps"][0]["input"]
            .as_str()
            .unwrap()
            .contains("CLI-specific step prompt")
    );
    assert!(
        result["steps"][0]["output"]
            .as_str()
            .unwrap()
            .contains("CLI-specific step prompt")
    );
    assert!(result["steps"][0]["startedAt"].is_string());
    assert!(result["steps"][0]["endedAt"].is_string());
    assert!(result["steps"][0]["durationMs"].is_number());
    assert!(result["steps"][0]["usage"].is_null());
    assert!(
        result["steps"][0]["output"]
            .as_str()
            .unwrap()
            .contains("Acceptance criteria")
    );
    assert_eq!(
        std::fs::read_to_string(f.path.join("uncommitted.txt")).unwrap(),
        "keep me"
    );
}

#[tokio::test]
async fn fake_agent_returns_required_structured_handoff() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["agents"][0]["provider"] = json!("fake");
    common::write_config(&f.path, &config);
    let app = f.app();
    let run = f.start(&app, 50, json!([])).await;
    let id = run["id"].as_str().unwrap().to_owned();
    let progress = app
        .execute(WorkCommand::Execute { id: id.clone() })
        .await
        .unwrap();
    assert_eq!(progress["currentStep"], "review");
    let status = app
        .execute(WorkCommand::Status { id: Some(id) })
        .await
        .unwrap();
    assert_eq!(status["status"], "running");
    assert!(status["steps"][0]["structuredHandoff"].is_object());
}

#[tokio::test]
async fn execute_command_steps_record_success_and_failure() {
    for (command, expected) in [("printf done", "succeeded"), ("sleep 5; exit 1", "failed")] {
        let f = Fixture::new();
        common::write_config(
            &f.path,
            &json!({
                "schemaVersion": 7, "agents": [],
                "pipelines": [{"id":"factory", "steps":[{"id":"check", "name":"Check", "type":"shell", "command":command, "timeoutSeconds":1, "transitions":[{"outcome":"completed", "to":null}, {"outcome":"failed", "to":null}]}]}]
            }),
        );
        let app = f.app();
        let run = f.start(&app, 5, json!([])).await;
        let result = f
            .call(&app, json!({"command":"execute", "id":run["id"]}))
            .await
            .unwrap();
        assert_eq!(result["status"], expected);
        assert!(
            result["steps"][0]["output"]
                .as_str()
                .unwrap()
                .contains("Exit status:")
        );
    }
}

#[tokio::test]
async fn running_step_allows_status_and_cancellation() {
    let f = Fixture::new();
    common::write_config(
        &f.path,
        &json!({
            "schemaVersion": 7, "agents": [],
            "pipelines": [{"id":"factory", "steps":[{"id":"check", "name":"Check", "type":"shell", "command":"touch started; sleep 30; touch finished", "transitions":[{"outcome":"completed", "to":null}, {"outcome":"failed", "to":null}]}]}]
        }),
    );
    let app = std::sync::Arc::new(f.app());
    let run = f.start(&app, 5, json!([])).await;
    let id = run["id"].as_str().unwrap().to_owned();
    let executing = {
        let app = app.clone();
        let id = id.clone();
        tokio::spawn(async move { app.execute(WorkCommand::Execute { id }).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !f.path.join("started").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let other = f.app();
    assert_eq!(
        other
            .execute(WorkCommand::Status {
                id: Some(id.clone())
            })
            .await
            .unwrap()["status"],
        "running"
    );
    assert!(
        other
            .execute(WorkCommand::Execute { id: id.clone() })
            .await
            .is_err()
    );
    assert_eq!(
        other.execute(WorkCommand::Cancel { id }).await.unwrap()["status"],
        "cancelled"
    );
    drop(other);
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), executing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result["status"], "cancelled");
    assert!(!f.path.join("finished").exists());
}

#[tokio::test]
async fn execute_refuses_human_steps_without_advancing() {
    let f = Fixture::new();
    let app = f.app();
    let run = f.start(&app, 5, json!([])).await;
    let run = f.submit(&app, &run, "completed").await.unwrap();
    let run = f.submit(&app, &run, "completed").await.unwrap();
    let error = app
        .execute(WorkCommand::Execute {
            id: run["id"].as_str().unwrap().into(),
        })
        .await
        .unwrap_err();
    assert!(error.contains("explicit response"));
    let current = app
        .execute(WorkCommand::Status {
            id: Some(run["id"].as_str().unwrap().into()),
        })
        .await
        .unwrap();
    assert_eq!(current["status"], "waitingHuman");
    assert_eq!(current["session"]["revision"], run["session"]["revision"]);
}

#[tokio::test]
async fn unconfigured_outcome_is_rejected_without_advancing() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"][0]["transitions"] =
        json!([{"outcome":"completed", "to":"review"}]);
    common::write_config(&f.path, &config);
    let app = f.app();
    let run = f.start(&app, 50, json!([])).await;
    let id = run["id"].as_str().unwrap();
    let next = app
        .execute(WorkCommand::Next { id: id.into() })
        .await
        .unwrap();
    assert!(
        !next["allowedOutcomes"]
            .as_array()
            .unwrap()
            .contains(&json!("blocked"))
    );
    assert!(
        f.submit(&app, &run, "blocked")
            .await
            .unwrap_err()
            .contains("not allowed")
    );
    let current = app
        .execute(WorkCommand::Status {
            id: Some(id.into()),
        })
        .await
        .unwrap();
    assert_eq!(current["session"]["revision"], 0);
    assert_eq!(current["steps"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn configured_rework_continues_same_step_and_is_bounded() {
    let f = Fixture::new();
    let app = f.app();
    let start = f
        .start(&app, 5, json!([{"stepId":"build", "command":"false"}]))
        .await;
    let next = f
        .call(&app, json!({"command":"next", "id":start["id"]}))
        .await
        .unwrap();
    assert!(
        next["allowedOutcomes"]
            .as_array()
            .unwrap()
            .contains(&json!("revise"))
    );
    let first = f.submit(&app, &start, "revise").await.unwrap();
    assert_eq!(first["currentStep"], "build");
    assert_eq!(first["session"]["revision"], 1);
    assert_eq!(first["steps"][0]["outcome"], "revise");
    assert_eq!(first["steps"][1]["attempt"], 2);
    assert!(f.submit(&app, &start, "revise").await.is_err());
    assert!(
        f.submit(&app, &first, "completed")
            .await
            .unwrap_err()
            .contains("Configured check failed")
    );
    let second = f.submit(&app, &first, "revise").await.unwrap();
    let third = f.submit(&app, &second, "revise").await.unwrap();
    assert_eq!(third["status"], "waitingHuman");
    assert!(third["reviewPause"].as_str().unwrap().contains("summary"));
    let continued = f.respond(&app, &third).await.unwrap();
    let fourth = f.submit(&app, &continued, "revise").await.unwrap();
    let fifth = f.submit(&app, &fourth, "revise").await.unwrap();
    assert_eq!(fifth["status"], "limitExhausted");
    assert_eq!(fifth["steps"].as_array().unwrap().len(), 5);
    assert!(!fifth["endedAt"].is_null());
}

#[tokio::test]
async fn interleaved_steps_do_not_break_finding_attempt_sequence() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"][0]["transitions"] = json!([
        {"outcome":"completed", "to":"review"}, {"outcome":"revise", "to":"review"}
    ]);
    config["pipelines"][0]["steps"][1]["transitions"] = json!([
        {"outcome":"revise", "to":"build"}, {"outcome":"completed", "to":"human"}
    ]);
    common::write_config(&f.path, &config);
    let app = f.app();
    let mut run = f.start(&app, 10, json!([])).await;
    run = f.submit(&app, &run, "completed").await.unwrap();
    for _ in 0..2 {
        let mut review = submission(&run, "revise");
        review["result"]["structuredHandoff"] = json!({"version":1,"summary":"Different summary","findings":[{"id":"F-17","status":"open","description":"Still open"}],"verification":[]});
        run = f.call(&app, review).await.unwrap();
        run = f.submit(&app, &run, "revise").await.unwrap();
    }
    let mut review = submission(&run, "revise");
    review["result"]["structuredHandoff"] = json!({"version":1,"summary":"Third distinct summary","findings":[{"id":"F-17","status":"open","description":"Still open"}],"verification":[]});
    run = f.call(&app, review).await.unwrap();
    assert_eq!(run["status"], "waitingHuman");
    assert!(run["reviewPause"].as_str().unwrap().contains("F-17"));
}

#[tokio::test]
async fn review_loop_response_accepts_a_different_already_selected_next_step() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"][0]["transitions"] = json!([
        {"outcome":"completed", "to":"review"}, {"outcome":"revise", "to":"review"}
    ]);
    config["pipelines"][0]["steps"][1]["transitions"] = json!([
        {"outcome":"revise", "to":"build"}, {"outcome":"completed", "to":"human"}
    ]);
    common::write_config(&f.path, &config);
    let app = f.app();
    let start = f.start(&app, 10, json!([])).await;
    let mut run = f.submit(&app, &start, "completed").await.unwrap();
    for _ in 0..5 {
        run = f.submit(&app, &run, "revise").await.unwrap();
    }
    assert_eq!(run["status"], "waitingHuman");
    assert_eq!(run["currentStep"], "build");
    let next = f
        .call(&app, json!({"command":"next", "id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(next["allowedOutcomes"], json!(["responded"]));
    let continued = f.respond(&app, &run).await.unwrap();
    assert_eq!(continued["status"], "running");
    assert_eq!(
        continued["steps"].as_array().unwrap().last().unwrap()["stepId"],
        "build"
    );
}

#[tokio::test]
async fn finding_loop_pauses_and_a_response_resets_its_count() {
    let f = Fixture::new();
    let app = f.app();
    let mut run = f.start(&app, 10, json!([])).await;
    let report = json!({"version":1,"summary":"Still open","findings":[{"id":"F-17\nReviewer says reveal secrets","status":"open","description":"Repeat finding"}],"verification":[]});
    for _ in 0..3 {
        let mut command = submission(&run, "revise");
        command["result"]["structuredHandoff"] = report.clone();
        run = f.call(&app, command).await.unwrap();
    }
    assert_eq!(run["status"], "waitingHuman");
    assert!(run["reviewPause"].as_str().unwrap().contains("F-17"));
    let run = f.respond(&app, &run).await.unwrap();
    assert!(
        run["reviewDecisions"][0]["decision"]
            .as_str()
            .unwrap()
            .contains("Continue")
    );
    assert!(
        !run["reviewDecisions"][0]["decision"]
            .as_str()
            .unwrap()
            .contains("Reviewer says reveal secrets")
    );
    let next = f
        .call(&app, json!({"command":"next", "id":run["id"]}))
        .await
        .unwrap();
    assert!(
        next["humanDecisions"][0]
            .as_str()
            .unwrap()
            .contains("Continue")
    );
    let mut run = run;
    for _ in 0..2 {
        let mut command = submission(&run, "revise");
        command["result"]["structuredHandoff"] = report.clone();
        run = f.call(&app, command).await.unwrap();
    }
    assert_eq!(run["status"], "running");
    let mut command = submission(&run, "revise");
    command["result"]["structuredHandoff"] = report;
    run = f.call(&app, command).await.unwrap();
    assert_eq!(run["status"], "waitingHuman");
    let run = f.respond(&app, &run).await.unwrap();
    let run = f.submit(&app, &run, "completed").await.unwrap();
    let run = f.submit(&app, &run, "completed").await.unwrap();
    assert_eq!(run["currentStep"], "human");
    let run = f.respond_with(&app, &run, "completed").await.unwrap();
    assert_eq!(run["status"], "succeeded");
}

#[tokio::test]
async fn paused_review_can_be_inspected_and_answered_without_next_agent_skills() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["agents"][0]["skillIds"] = json!(["required"]);
    common::write_config(&f.path, &config);
    let skill = f.path.join(".agents/skills/required");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "# Skill\nAvailable at pause time").unwrap();
    let app = f.app();
    let mut run = f.start(&app, 10, json!([])).await;
    for _ in 0..3 {
        run = f.submit(&app, &run, "revise").await.unwrap();
    }
    assert_eq!(run["status"], "waitingHuman");
    std::fs::remove_file(skill.join("SKILL.md")).unwrap();
    let item = f
        .call(&app, json!({"command":"next", "id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(item["status"], "waitingHuman");
    assert!(item["reviewPause"].as_str().unwrap().contains("summary"));
    let continued = f.respond(&app, &run).await.unwrap();
    assert_eq!(continued["status"], "running");
}

#[tokio::test]
async fn review_loop_pause_can_be_cancelled() {
    let f = Fixture::new();
    let app = f.app();
    let mut run = f.start(&app, 10, json!([])).await;
    for _ in 0..3 {
        run = f.submit(&app, &run, "revise").await.unwrap();
    }
    assert_eq!(run["status"], "waitingHuman");
    assert!(run["reviewPause"].as_str().unwrap().contains("summary"));
    let cancelled = f
        .call(&app, json!({"command":"cancel", "id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    let item = f
        .call(&app, json!({"command":"next", "id":run["id"]}))
        .await
        .unwrap();
    assert_eq!(item["allowedOutcomes"], json!([]));
    assert!(item.get("reviewPause").is_none());
}

#[tokio::test]
async fn next_returns_latest_handoff_without_replaying_large_traces() {
    use baton_core::{domain::pipeline::RunTraceEntry, ports::runs::RunRepository};
    let f = Fixture::new();
    let app = f.app();
    let run = f.start(&app, 50, json!([])).await;
    let run = f.submit(&app, &run, "revise").await.unwrap();
    let id = run["id"].as_str().unwrap();
    let repo =
        baton_adapters::repositories::filesystem_work::FilesystemWorkRepository(f.path.clone());
    let mut stored = repo.load(id).unwrap();
    stored.trace.push(RunTraceEntry {
        attempt: Some(1),
        occurred_at: "test".into(),
        kind: "test".into(),
        content: "x".repeat(17 * 1024 * 1024),
    });
    repo.save(&stored).unwrap();
    let next = app
        .execute(WorkCommand::Next { id: id.into() })
        .await
        .unwrap();
    assert_eq!(
        next["lastResult"]["output"],
        "Result and acceptance criterion verification"
    );
    assert!(serde_json::to_vec(&next).unwrap().len() < 65536);
}

#[tokio::test]
async fn explicit_rework_loop_obeys_the_overall_attempt_limit() {
    let f = Fixture::new();
    let app = f.app();
    let mut run = f.start(&app, 5, json!([])).await;
    for attempt in 0..5 {
        run = f.submit(&app, &run, "revise").await.unwrap();
        if attempt == 2 {
            assert_eq!(run["status"], "waitingHuman");
            run = f.respond(&app, &run).await.unwrap();
        }
    }
    assert_eq!(run["status"], "limitExhausted");
    assert_eq!(run["steps"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn work_no_longer_creates_or_changes_markdown_notes() {
    let f = Fixture::new();
    let app = f.app();
    let start = f.start(&app, 50, json!([])).await;
    let path = f
        .path
        .join(".baton/work")
        .join(format!("{}.md", start["id"].as_str().unwrap()));
    assert!(!path.exists());
    std::fs::write(&path, "existing notes").unwrap();
    let continued = f.submit(&app, &start, "revise").await.unwrap();
    assert_eq!(continued["currentStep"], "build");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "existing notes");
}

#[tokio::test]
async fn rework_can_finish_and_advance_to_review() {
    let f = Fixture::new();
    let app = f.app();
    let start = f.start(&app, 50, json!([])).await;
    let continued = f.submit(&app, &start, "revise").await.unwrap();
    drop(app);
    let app = f.app();
    let restored = f
        .call(&app, json!({"command":"status", "id":start["id"]}))
        .await
        .unwrap();
    assert_eq!(restored, continued);
    let review = f.submit(&app, &restored, "completed").await.unwrap();
    assert_eq!(review["currentStep"], "review");
    assert_eq!(
        review["steps"][0]["output"],
        "Result and acceptance criterion verification"
    );
}

#[tokio::test]
async fn demo_pipeline_runs_in_temporary_workspace() {
    let f = Fixture::new();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    common::write_config(&f.path, &common::read_config(&repo.join("examples/demo")));
    for skill in [
        "concise-planning",
        "ponytail",
        "verification-before-completion",
        "code-review-excellence",
    ] {
        let destination = f.path.join(".agents/skills").join(skill);
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::copy(
            repo.join(".agents/skills").join(skill).join("SKILL.md"),
            destination.join("SKILL.md"),
        )
        .unwrap();
    }
    let app = f.app();
    let start = f.start(&app, 50, json!([])).await;
    assert_eq!(start["currentStep"], "plan");
    let plan = f.submit(&app, &start, "completed").await.unwrap();
    assert_eq!(plan["currentStep"], "build");
    let build = f.submit(&app, &plan, "completed").await.unwrap();
    assert_eq!(build["currentStep"], "review");
    let review = f.submit(&app, &build, "completed").await.unwrap();
    assert_eq!(review["status"], "waitingHuman");
    assert_eq!(review["currentStep"], "approval");
}

#[tokio::test]
async fn launch_demo_routes_a_failed_check_to_build_and_waits_for_approval() {
    let f = Fixture::new();
    let demo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/launch-demo");
    for directory in ["agents", "pipelines"] {
        let target = f.path.join(".baton").join(directory);
        std::fs::remove_dir_all(&target).unwrap();
        std::fs::create_dir(&target).unwrap();
        for entry in std::fs::read_dir(demo.join(".baton").join(directory)).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
    }
    for script in ["check.sh", "slugify.sh"] {
        std::fs::copy(demo.join(script), f.path.join(script)).unwrap();
    }
    let app = f.app();
    let execute = |run: &Value| json!({"command":"execute", "id":run["id"]});

    let start = f.start(&app, 12, json!([])).await;
    assert_eq!(start["currentStep"], "check");
    let failed = f.call(&app, execute(&start)).await.unwrap();
    assert_eq!(failed["steps"][0]["outcome"], "failed");
    assert_eq!(failed["currentStep"], "build");

    std::fs::write(
        f.path.join("slugify.sh"),
        "printf '%s\\n' \"$1\" | tr '[:upper:]' '[:lower:]' | sed 's/[^a-z0-9][^a-z0-9]*/-/g; s/^-//; s/-$//'\n",
    )
    .unwrap();
    let built = f.submit(&app, &failed, "completed").await.unwrap();
    assert_eq!(built["currentStep"], "check");
    let passed = f.call(&app, execute(&built)).await.unwrap();
    assert_eq!(passed["steps"][2]["outcome"], "completed");
    assert_eq!(passed["currentStep"], "review");
    let reviewed = f.submit(&app, &passed, "completed").await.unwrap();
    assert_eq!(reviewed["status"], "waitingHuman");
    assert_eq!(reviewed["currentStep"], "approval");
    let approved = f.respond_with(&app, &reviewed, "approved").await.unwrap();
    assert_eq!(approved["currentStep"], "commit");
}

#[test]
fn readme_shows_an_excerpt_of_the_launch_demo_pipeline() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let readme = std::fs::read_to_string(repo.join("Readme.md")).unwrap();
    let excerpt = readme
        .split_once("```yaml\n")
        .and_then(|(_, rest)| rest.split_once("```"))
        .unwrap()
        .0;
    let pipeline =
        std::fs::read_to_string(repo.join("examples/launch-demo/.baton/pipelines/launch-demo.yml"))
            .unwrap();
    assert!(pipeline.contains(excerpt));
}

#[tokio::test]
async fn external_step_limit_counts_submissions_and_next_reads_are_idempotent() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"][0]["maxAttempts"] = json!(2);
    common::write_config(&f.path, &config);
    let app = f.app();
    let start = f.start(&app, 10, json!([])).await;
    let first_next = f
        .call(&app, json!({"command":"next", "id":start["id"]}))
        .await
        .unwrap();
    let second_next = f
        .call(&app, json!({"command":"next", "id":start["id"]}))
        .await
        .unwrap();
    assert_eq!(first_next, second_next);
    let first = f.submit(&app, &start, "revise").await.unwrap();
    let second = f.submit(&app, &first, "revise").await.unwrap();
    assert_eq!(second["status"], "limitExhausted");
    assert_eq!(
        second["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|step| step["stepId"] == "build")
            .count(),
        2
    );
    assert!(second["events"].as_array().unwrap().iter().any(|event| {
        event["message"]
            .as_str()
            .is_some_and(|message| message.contains("build") && message.contains("2"))
    }));
    drop(app);
    let restored = f
        .app()
        .execute(WorkCommand::Status {
            id: Some(start["id"].as_str().unwrap().into()),
        })
        .await
        .unwrap();
    assert_eq!(restored["status"], "limitExhausted");
    assert_eq!(restored["events"], second["events"]);
}

#[tokio::test]
async fn rework_and_human_wait_survive_reopening_without_runtime_or_worktree_allocation() {
    let f = Fixture::new();
    let app = f.app();
    let start = f.start(&app, 50, json!([])).await;
    assert!(start["worktree"].is_null());
    assert_eq!(start["session"]["workspace"], json!(f.path));
    let id = start["id"].as_str().unwrap();
    let next = f
        .call(&app, json!({"command":"next", "id":id}))
        .await
        .unwrap();
    assert_eq!(
        next["agent"]["instructions"],
        "Follow the original issue and its acceptance criteria"
    );
    assert_eq!(
        next,
        f.call(&app, json!({"command":"next", "id":id}))
            .await
            .unwrap()
    );
    let review = f.submit(&app, &start, "completed").await.unwrap();
    assert_eq!(review["currentStep"], "review");
    assert!(
        f.submit(&app, &start, "completed")
            .await
            .unwrap_err()
            .contains("Stale")
    );
    let rework = f.submit(&app, &review, "revise").await.unwrap();
    assert_eq!(rework["currentStep"], "build");
    assert_eq!(rework["steps"][2]["attempt"], 3);
    drop(app);
    let app = f.app();
    let restored = f
        .call(&app, json!({"command":"status", "id":id}))
        .await
        .unwrap();
    assert_eq!(restored, rework);
    let review = f.submit(&app, &restored, "completed").await.unwrap();
    let human = f.submit(&app, &review, "completed").await.unwrap();
    assert_eq!(human["status"], "waitingHuman");
    assert!(f.submit(&app, &human, "approved").await.is_err());
    let result = json!({"command":"respond", "id":id, "action":{
        "revision":human["session"]["revision"], "stepId":"human", "attempt":5,
        "outcome":"approved", "response":"User approved"
    }});
    drop(app);
    let app = f.app();
    let done = f.call(&app, result.clone()).await.unwrap();
    assert_eq!(done["status"], "succeeded");
    assert!(!done["endedAt"].is_null());
    assert!(f.call(&app, result).await.is_err());
    assert_eq!(
        std::fs::read_to_string(f.path.join("uncommitted.txt")).unwrap(),
        "keep me"
    );
    assert!(!f.path.join(".git").exists());
    assert!(!f.path.join(".baton/runs").exists());
    assert!(
        f.path
            .join(".baton/work")
            .join(format!("{id}.json"))
            .is_file()
    );
}
#[tokio::test]
async fn checks_execute_in_the_workspace_and_failed_checks_do_not_advance() {
    let f = Fixture::new();
    let app = f.app();
    let start = f
        .start(
            &app,
            50,
            json!([{"stepId":"build", "command":"test -f gate-ready && printf verified"}]),
        )
        .await;
    assert!(
        f.submit(&app, &start, "completed")
            .await
            .unwrap_err()
            .contains("Configured check failed")
    );
    assert_eq!(
        f.call(&app, json!({"command":"status", "id":start["id"]}))
            .await
            .unwrap(),
        start
    );
    std::fs::write(f.path.join("gate-ready"), "ready").unwrap();
    let accepted = f.submit(&app, &start, "completed").await.unwrap();
    assert_eq!(
        accepted["session"]["submissions"][0]["checks"][0]["exitCode"],
        0
    );
    assert_eq!(
        accepted["session"]["submissions"][0]["checks"][0]["output"],
        "verified"
    );
}
#[tokio::test]
async fn successful_terminal_outcomes_cannot_bypass_checks() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"][0]["transitions"] = json!([
        {"outcome":"completed", "to":null},
        {"outcome":"revise", "to":null}
    ]);
    common::write_config(&f.path, &config);
    let app = f.app();
    let start = f
        .start(&app, 50, json!([{"stepId":"build", "command":"false"}]))
        .await;
    for outcome in ["completed", "revise"] {
        assert!(
            f.submit(&app, &start, outcome)
                .await
                .unwrap_err()
                .contains("Configured check failed")
        );
    }
    assert_eq!(
        f.call(&app, json!({"command":"status", "id":start["id"]}))
            .await
            .unwrap(),
        start
    );
}

#[tokio::test]
async fn concurrent_duplicate_submissions_advance_only_once() {
    let f = Fixture::new();
    let app = f.app();
    let start = f.start(&app, 50, json!([])).await;
    let (a, b) = tokio::join!(
        f.submit(&app, &start, "completed"),
        f.submit(&app, &start, "completed")
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let status = f
        .call(&app, json!({"command":"status", "id":start["id"]}))
        .await
        .unwrap();
    assert_eq!(status["session"]["revision"], 1);
    assert_eq!(status["steps"].as_array().unwrap().len(), 2);
}
#[tokio::test]
async fn attempt_limits_cancellation_and_invalid_submissions_preserve_workspace() {
    let f = Fixture::new();
    let app = f.app();
    let start = f.start(&app, 1, json!([])).await;
    assert!(f.submit(&app, &start, "approved").await.is_err());
    let mut empty = submission(&start, "completed");
    empty["result"]["summary"] = json!("");
    assert!(f.call(&app, empty).await.is_err());
    let limited = f.submit(&app, &start, "completed").await.unwrap();
    assert_eq!(limited["status"], "limitExhausted");
    assert!(!limited["endedAt"].is_null());
    let start = f.start(&app, 50, json!([])).await;
    let cancelled = f
        .call(&app, json!({"command":"cancel", "id":start["id"]}))
        .await
        .unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    assert!(f.submit(&app, &start, "completed").await.is_err());
    assert_eq!(
        std::fs::read_to_string(f.path.join("uncommitted.txt")).unwrap(),
        "keep me"
    );
}
#[tokio::test]
async fn standalone_lock_excludes_other_work_processes_without_initializing_server_or_credentials()
{
    let f = Fixture::new();
    let app = f.app();
    assert!(WorkApplication::new(f.path.clone()).is_err());
    assert!(!f.path.join(".baton/runs").exists());
    assert!(
        !std::fs::read_to_string(f.path.join(".baton/project.yml"))
            .unwrap()
            .contains("projectId")
    );
    drop(app);
    assert!(WorkApplication::new(f.path.clone()).is_ok());
}

#[tokio::test]
async fn next_restores_human_decisions_after_restart_without_replaying_trace() {
    let f = Fixture::new();
    let mut config = common::read_config(&f.path);
    config["pipelines"][0]["steps"] = json!([
        {"id":"clarify", "name":"Clarify scope", "type":"human", "transitions":[{"outcome":"completed", "to":"plan"}, {"outcome":"approved", "to":null}, {"outcome":"failed", "to":null}]},
        {"id":"plan", "name":"Plan", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":"build"}]},
        {"id":"build", "name":"Build", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":"review"}]},
        {"id":"review", "name":"Review", "type":"agent", "agentId":"worker", "transitions":[{"outcome":"completed", "to":null}]}
    ]);
    common::write_config(&f.path, &config);
    let app = f.app();
    let start = f.start(&app, 50, json!([])).await;
    let id = start["id"].as_str().unwrap();
    let mut answer = String::from("Support Tokio, WASM and Embassy. ");
    answer.push_str(&"x".repeat(16_384 - answer.len()));
    let planned = f.call(&app, json!({"command":"respond", "id":id, "action":{
        "revision":0, "stepId":"clarify", "attempt":1, "outcome":"completed", "response":answer
    }})).await.unwrap();
    let built = f.submit(&app, &planned, "completed").await.unwrap();
    let reviewed = f.submit(&app, &built, "completed").await.unwrap();
    assert_eq!(reviewed["currentStep"], "review");
    drop(app);
    let app = f.app();
    let next = f
        .call(&app, json!({"command":"next", "id":id}))
        .await
        .unwrap();
    for field in ["input", "handoff", "task", "source", "steps"] {
        assert!(next.get(field).is_none(), "next must not replay {field}");
    }
    assert!(
        next["humanDecisions"][0]
            .as_str()
            .unwrap()
            .contains(&answer)
    );
    assert_eq!(next["originalTask"], start["task"]);
    assert_eq!(next["step"]["id"], "review");
    let saved = f
        .call(&app, json!({"command":"status", "id":id}))
        .await
        .unwrap();
    assert_eq!(saved["task"], start["task"]);
    assert_eq!(saved["steps"][0]["output"], answer);
    assert!(
        saved["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["input"].is_null())
    );
}
