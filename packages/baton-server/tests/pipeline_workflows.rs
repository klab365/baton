use baton_adapters::repositories::{
    filesystem_run::FilesystemRunRepository, filesystem_task::FilesystemTaskRepository,
};
use baton_core::{
    domain::{
        pipeline::*,
        project::{Agent, Outcome, ProjectConfig, parse_config},
    },
    features::{human_actions::resume_human, pipeline_engine::*},
    ports::{
        LeaseError, LoadError,
        runs::RunRepository,
        runtime::{
            AgentDecision, AgentRuntime, AgentRuntimeFactory, RuntimeError, RuntimeObservation,
            TurnReport, TurnRequest, TurnResult, TurnSession,
        },
        worktrees::WorktreeManager,
    },
};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Build a turn from scripted text and an optional scripted decision.
fn turn_result(output: String, decision: Option<AgentDecision>) -> TurnResult {
    TurnResult {
        output,
        report: decision.map_or(TurnReport::Missing, TurnReport::Reported),
        usage: None,
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "baton-graph-{}-{}",
            std::process::id(),
            uuid::Uuid::now_v7()
        ));
        fs::create_dir_all(&path).unwrap();
        for args in [
            vec!["init"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "test",
            ],
        ] {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&path)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        Self(path)
    }
    fn repo(&self) -> FilesystemRunRepository {
        FilesystemRunRepository(self.0.clone())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Script {
    outputs: VecDeque<String>,
    directories: Vec<PathBuf>,
    allowed: Vec<Vec<Outcome>>,
    run_ids: Vec<String>,
    history_required: Vec<bool>,
    inputs: Vec<String>,
    structured_history: Vec<StructuredHandoffAttempt>,
    retrieved_attempts: Vec<u32>,
    decision: Option<AgentDecision>,
    omit_structured_handoff_on_call: Option<usize>,
    omit_outcome: bool,
    emit_observed_activity: bool,
    usage_probe: Option<PathBuf>,
    no_session: bool,
}
impl Script {
    fn new(outputs: &[&str]) -> Self {
        Self {
            outputs: outputs.iter().map(|s| (*s).into()).collect(),
            ..Default::default()
        }
    }
}
impl Script {
    fn execute(&mut self, directory: &Path, _agent: &Agent, input: &str) -> Result<String, String> {
        assert!(directory.join(".git").exists());
        self.inputs.push(input.to_owned());
        self.directories.push(directory.into());
        let output = self
            .outputs
            .pop_front()
            .ok_or_else(|| "Unexpected agent execution".to_owned())?;
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct FixtureDecision {
            outcome: Outcome,
            output: String,
            #[serde(default)]
            final_output: Option<String>,
            #[serde(default)]
            final_output_bytes: Option<usize>,
            #[serde(default)]
            blocker_reason: Option<String>,
            #[serde(default)]
            human_action: Option<String>,
            #[serde(default)]
            structured_handoff: Option<StructuredHandoff>,
        }
        if let Ok(decision) = serde_json::from_str::<FixtureDecision>(&output) {
            let mut summary = decision.output.clone();
            if decision.outcome == Outcome::Blocked
                && let Some(reason) = decision.blocker_reason.as_deref()
            {
                summary.push_str(&format!("\n\nBlocker: {}", reason.trim()));
                if let Some(action) = decision
                    .human_action
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    summary.push_str(&format!("\nHuman action needed: {}", action.trim()));
                }
            }
            self.decision = Some(AgentDecision {
                loop_complete: true,
                outcome: decision.outcome,
                summary,
                structured_handoff: decision.structured_handoff,
            });
            Ok(decision.final_output_bytes.map_or_else(
                || decision.final_output.unwrap_or(decision.output),
                |size| "x".repeat(size),
            ))
        } else {
            Ok(output)
        }
    }
    fn execute_step(
        &mut self,
        directory: &Path,
        agent: &Agent,
        input: &str,
        allowed_outcomes: &[Outcome],
    ) -> Result<String, String> {
        self.allowed.push(allowed_outcomes.to_vec());
        let call = self.inputs.len();
        let output = self.execute(directory, agent, input)?;
        if let Some(decision) = self.decision.as_mut() {
            if self.omit_structured_handoff_on_call == Some(call) {
                decision.structured_handoff = None;
            } else if decision.structured_handoff.is_none() {
                decision.structured_handoff = Some(
                    serde_json::from_value(serde_json::json!({
                        "version": 1,
                        "summary": decision.summary.clone(),
                    }))
                    .map_err(|error| error.to_string())?,
                );
            }
        } else if !self.omit_outcome && !output.trim_start().starts_with('{') {
            let outcome = allowed_outcomes
                .iter()
                .find(|outcome| **outcome == Outcome::Completed)
                .or_else(|| allowed_outcomes.first())
                .cloned()
                .unwrap_or(Outcome::Completed);
            self.decision = Some(AgentDecision {
                loop_complete: true,
                outcome,
                summary: output.clone(),
                structured_handoff: if self.omit_structured_handoff_on_call == Some(call) {
                    None
                } else {
                    Some(
                        serde_json::from_value(serde_json::json!({
                            "version": 1,
                            "summary": output.clone(),
                        }))
                        .map_err(|error| error.to_string())?,
                    )
                },
            });
        }
        Ok(output)
    }
    fn observed_step(
        &mut self,
        directory: &Path,
        agent: &Agent,
        input: &str,
        allowed_outcomes: &[Outcome],
        observer: &mut dyn FnMut(baton_core::domain::pipeline::RunTraceEntry) -> Result<(), String>,
    ) -> Result<String, String> {
        if input.contains("Structured context limit:")
            && let Some(source) = self.structured_history.iter().find(|entry| {
                entry
                    .report
                    .findings
                    .iter()
                    .any(|finding| finding.id == "F-1")
            })
        {
            self.retrieved_attempts.push(source.attempt);
        }
        if self.emit_observed_activity {
            observer(baton_core::domain::pipeline::RunTraceEntry {
                attempt: None,
                occurred_at: baton_core::features::pipeline_engine::utc_now(),
                kind: "runtimeRequest".into(),
                content: r#"{"messageRoles":["user"],"toolNames":[]}"#.into(),
            })?;
        }
        self.execute_step(directory, agent, input, allowed_outcomes)
    }
    fn observing_step(
        &mut self,
        directory: &Path,
        agent: &Agent,
        input: &str,
        allowed_outcomes: &[Outcome],
        observer: &mut dyn FnMut(
            baton_core::ports::runtime::RuntimeObservation,
        ) -> Result<(), String>,
    ) -> Result<String, String> {
        let usage = serde_json::from_value(serde_json::json!({
            "inputTokens": 17, "outputTokens": 4, "coverage": "partial"
        }))
        .map_err(|error| error.to_string())?;
        observer(baton_core::ports::runtime::RuntimeObservation::Usage(
            Box::new(usage),
        ))?;
        if let Some(path) = self.usage_probe.take() {
            let run =
                FilesystemRunRepository(path).load(self.run_ids.last().ok_or("Missing run id")?)?;
            assert_eq!(run.status, Status::Running);
            assert_eq!(run.steps[0].usage.as_ref().unwrap().input_tokens, Some(17));
        }
        let mut trace_observer =
            |entry| observer(baton_core::ports::runtime::RuntimeObservation::Trace(entry));
        self.observed_step(
            directory,
            agent,
            input,
            allowed_outcomes,
            &mut trace_observer,
        )
    }
}
impl AgentRuntime for Script {
    fn run_turn(
        &mut self,
        request: TurnRequest<'_>,
        cancelled: &dyn Fn() -> bool,
        observer: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
    ) -> Result<TurnResult, RuntimeError> {
        if cancelled() {
            return Err(RuntimeError::Cancelled);
        }
        self.history_required
            .push(request.session == TurnSession::ResumeRequired);
        let output = self
            .observing_step(
                request.worktree,
                request.agent,
                request.prompt,
                request.allowed_outcomes,
                observer,
            )
            .map_err(RuntimeError::Failed)?;
        Ok(turn_result(output, self.decision.take()))
    }
    fn supports_session_resumption(&self, _: &Agent) -> bool {
        !self.no_session
    }
    fn set_run_id(&mut self, run_id: &str) -> Result<(), String> {
        self.run_ids.push(run_id.to_owned());
        Ok(())
    }
    fn set_structured_handoff_history(&mut self, history: Vec<StructuredHandoffAttempt>) {
        self.structured_history = history;
    }
    fn execute_shell(
        &mut self,
        directory: &Path,
        command: &str,
        timeout_seconds: u32,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<baton_core::domain::work::CheckResult, String> {
        baton_adapters::work::run_shell(directory, command, timeout_seconds, cancelled)
    }
}
fn config() -> ProjectConfig {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../../baton-core/tests/fixture_config.json")).unwrap();
    json["pipelines"][0]["steps"] = serde_json::json!([
        {"id":"plan", "name":"Plan", "type":"agent", "agentId":"writer", "includeTask":true, "transitions":[{"outcome":"completed", "to":"build"}, {"outcome":"revise", "to":"plan"}]},

        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "includeTask":true, "transitions":[{"outcome":"completed", "to":"review"}]},

        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "includeTask":true, "transitions":[
            {"outcome":"completed", "to":"human", "maxTraversals":1},
            {"outcome":"revise", "to":"build"}
        ]},
        {"id":"human", "name":"Human approval", "type":"human", "transitions":[
            {"outcome":"approved", "to":"finish", "maxTraversals":1},
            {"outcome":"failed", "to":null, "maxTraversals":1},
            {"outcome":"completed", "to":"build", "maxTraversals":1}
        ]},
        {"id":"finish", "name":"Finish", "type":"agent", "agentId":"writer", "includeTask":true, "transitions":[{"outcome":"completed", "to":null}]}
    ]);
    parse_config(&json.to_string()).unwrap()
}

fn structured_decision(outcome: &str, output: String) -> String {
    serde_json::json!({
        "outcome": outcome,
        "output": output.clone(),
        "structured_handoff": {"version": 1, "summary": output}
    })
    .to_string()
}

fn software_factory_config() -> ProjectConfig {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("../../baton-core/tests/fixture_config.json")).unwrap();
    let factory: serde_json::Value = serde_yaml_ng::from_str(include_str!(
        "../../../.baton/pipelines/software-factory.yml"
    ))
    .unwrap();
    let mut steps = factory["steps"].as_array().unwrap().clone();
    // Keep graph tests isolated from the full repository verification command.
    if let Some(verify) = steps.iter_mut().find(|step| step["id"] == "verify") {
        verify["command"] = "true".into();
    }
    let template = value["agents"][0].clone();
    let mut agents = Vec::new();
    for step in &steps {
        if let Some(id) = step["agentId"].as_str()
            && !agents
                .iter()
                .any(|agent: &serde_json::Value| agent["id"] == id)
        {
            let mut agent = template.clone();
            agent["id"] = id.into();
            agents.push(agent);
        }
    }
    value["agents"] = serde_json::Value::Array(agents);
    value["pipelines"][0]["steps"] = serde_json::Value::Array(steps);
    parse_config(&value.to_string()).unwrap()
}

#[test]
fn live_model_usage_is_saved_while_the_runtime_step_is_still_running() {
    let fixture = Fixture::new();
    let mut runtime = Script::new(&["Plan", "Build", APPROVED, APPROVED]);
    runtime.usage_probe = Some(fixture.0.clone());
    let run = start_pipeline(
        &config(),
        "draft",
        "task",
        "live-usage",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::WaitingHuman);
    assert_eq!(run.steps[0].usage.as_ref().unwrap().input_tokens, Some(17));
}

#[test]
fn agent_gets_a_bounded_repair_request_when_structured_handoff_is_missing() {
    let fixture = Fixture::new();
    let graph = config();
    let repaired_build = structured_decision("completed", "Build repaired".into());
    let mut runtime = Script::new(&[
        "Plan",
        "Build without a structured report",
        &repaired_build,
        APPROVED,
    ]);
    runtime.omit_structured_handoff_on_call = Some(1);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "required-handoff",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::WaitingHuman);
    assert_eq!(runtime.inputs.len(), 4);
    assert!(runtime.inputs[2].contains("Baton rejected your previous report"));
    assert!(
        runtime.inputs[2]
            .contains("Preserve completed work and continue unfinished work if needed")
    );
    let build = run
        .steps
        .iter()
        .find(|step| step.step_id == "build")
        .unwrap();
    assert_eq!(build.status, Status::Succeeded);
    assert!(build.structured_handoff.is_some());
    assert!(run.trace.iter().any(|entry| {
        entry.kind == "ralphIterationFinished"
            && entry.attempt == Some(build.attempt)
            && entry
                .content
                .contains(" ms; report: completion reported; repair round: 1")
    }));
    assert!(
        build
            .input
            .as_deref()
            .unwrap()
            .contains("Baton report-repair request")
    );
}

#[test]
fn branching_agent_gets_a_repair_request_for_a_missing_handoff() {
    let fixture = Fixture::new();
    let graph = config();
    let mut runtime = Script::new(&["Plan", "Build", APPROVED, APPROVED]);
    runtime.omit_structured_handoff_on_call = Some(2);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "required-review-handoff",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::WaitingHuman);
    assert!(runtime.inputs[3].contains("Baton rejected your previous report"));
    let review = run
        .steps
        .iter()
        .find(|step| step.step_id == "review")
        .unwrap();
    assert_eq!(review.status, Status::Succeeded);
    assert!(review.structured_handoff.is_some());
}

#[test]
fn invalid_structured_handoff_gets_a_repair_request() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = vec![
        serde_json::from_value(serde_json::json!({
            "id":"write","name":"Write","type":"agent","agentId":"writer",
            "transitions":[{"outcome":"completed","to":null}]
        }))
        .unwrap(),
    ];
    let mut runtime = Script::new(&[
        r#"{"outcome":"completed","output":"First","structured_handoff":{"version":1,"summary":" "}}"#,
        r#"{"outcome":"completed","output":"Corrected","structured_handoff":{"version":1,"summary":"Valid report"}}"#,
    ]);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "invalid-structured-handoff",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::Succeeded);
    assert_eq!(runtime.inputs.len(), 2);
    assert!(runtime.inputs[1].contains("Baton rejected your previous report"));
    assert!(runtime.inputs[1].contains("summary must not be blank"));
    assert_eq!(
        run.steps[0].structured_handoff.as_ref().unwrap().summary,
        "Valid report"
    );
}

#[test]
fn invalid_handoff_retries_are_bounded_and_fail_closed() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = vec![
        serde_json::from_value(serde_json::json!({
            "id":"write","name":"Write","type":"agent","agentId":"writer",
            "transitions":[{"outcome":"completed","to":null}]
        }))
        .unwrap(),
    ];
    let mut runtime = Script::new(&["not a report", "still not a report", "no report again"]);
    runtime.omit_outcome = true;
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "invalid-handoff",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::Failed);
    assert_eq!(runtime.inputs.len(), 3);
    assert!(runtime.inputs[1].contains("Baton rejected your previous report"));
    assert!(runtime.inputs[2].contains("Baton rejected your previous report"));
    assert!(
        run.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("without reporting")
    );
}

#[test]
fn reviewer_can_request_revisions_for_open_structured_findings() {
    let fixture = Fixture::new();
    let graph = config();
    let mut runtime = Script::new(&[
        "Plan",
        r#"{"outcome":"completed","output":"Build","structured_handoff":{"version":1,"summary":"Build","findings":[{"id":"F-1","status":"open","description":"Add regression test"}]}}"#,
        r#"{"outcome":"revise","output":"Add regression test","structured_handoff":{"version":1,"summary":"Review","findings":[{"id":"F-1","status":"open","description":"Add regression test"}]}}"#,
        r#"{"outcome":"completed","output":"Fixed","structured_handoff":{"version":1,"summary":"Fixed","findings":[{"id":"F-1","status":"resolved","description":"Added regression test"}]}}"#,
        r#"{"outcome":"completed","output":"Approved","structured_handoff":{"version":1,"summary":"Verified","findings":[{"id":"F-1","status":"resolved","description":"Added regression test"}]}}"#,
    ]);

    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "approval-gate",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::WaitingHuman);
    let gated_review = run
        .steps
        .iter()
        .find(|step| step.step_id == "review" && step.attempt == 3)
        .unwrap();
    assert_eq!(gated_review.outcome, Some(Outcome::Revise));
    assert_eq!(
        run.steps
            .iter()
            .filter(|step| step.step_id == "build")
            .count(),
        2
    );
    let final_review = run
        .steps
        .iter()
        .find(|step| step.step_id == "review" && step.attempt == 5)
        .unwrap();
    assert_eq!(final_review.outcome, Some(Outcome::Completed));
}

#[test]
fn sequential_agent_steps_require_structured_handoffs_without_changing_text_flow() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"build","name":"Build","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":"finish"}]},
        {"id":"finish","name":"Finish","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":null}]}
    ]))
    .unwrap();
    let report = serde_json::json!({"version":1,"summary":"Keep tracking","findings":[{"id":"F-SEQ","status":"open","description":"Check generated output"}]});
    let output = serde_json::json!({"outcome":"completed","output":"legacy free text remains authoritative","structured_handoff":report}).to_string();
    let mut runtime = Script::new(&[&output, "finished"]);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "sequential-structured",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert_eq!(
        run.steps[0].output.as_deref(),
        Some("legacy free text remains authoritative")
    );
    assert_eq!(
        run.steps[0].structured_handoff.as_ref().unwrap().findings[0].id,
        "F-SEQ"
    );
    assert!(runtime.inputs[1].contains("F-SEQ"));
}

#[test]
fn later_agent_can_retrieve_and_resolve_a_finding_omitted_from_bounded_context() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"one","name":"One","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":"two"}]},
        {"id":"two","name":"Two","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":"three"}]},
        {"id":"three","name":"Three","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":"four"}]},
        {"id":"four","name":"Four","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":null}]}
    ]))
    .unwrap();
    let report = |start: u32, count: u32| {
        serde_json::json!({
            "version":1,"summary":"Progress","findings":(start..start+count).map(|n| serde_json::json!({"id":format!("F-{n}"),"status":"open","description":"Investigate the identified behavior"})).collect::<Vec<_>>()
        })
    };
    let outputs = [
        serde_json::json!({"outcome":"completed","output":"First","structured_handoff":report(1,128)}).to_string(),
        serde_json::json!({"outcome":"completed","output":"Second","structured_handoff":report(129,60)}).to_string(),
        serde_json::json!({"outcome":"completed","output":"Resolved F-1","structured_handoff":{"version":1,"summary":"Resolved","findings":[{"id":"F-1","status":"resolved","description":"Investigate the identified behavior"}]}}).to_string(),
        "final consumer".into(),
    ];
    let output_refs = outputs.iter().map(String::as_str).collect::<Vec<_>>();
    let mut runtime = Script::new(&output_refs);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "history-retrieval",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert!(runtime.inputs[2].contains("Structured context limit:"));
    assert!(runtime.retrieved_attempts.contains(&1));
    let forwarded = runtime.inputs[3]
        .lines()
        .find(|line| line.starts_with("{\"version\":1"))
        .map(|line| serde_json::from_str::<StructuredHandoff>(line).unwrap())
        .unwrap();
    let finding = forwarded
        .findings
        .iter()
        .find(|finding| finding.id == "F-1")
        .unwrap();
    assert_eq!(
        finding.status,
        baton_core::domain::pipeline::FindingStatus::Resolved
    );
}

#[test]
fn structured_handoff_survives_wait_reload_and_reaches_next_agent() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"human"}]},
        {"id":"human", "name":"Human", "type":"human", "transitions":[{"outcome":"completed", "to":"finish"}, {"outcome":"approved", "to":null}, {"outcome":"failed", "to":null}]},
        {"id":"finish", "name":"Finish", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":null}]}
    ])).unwrap();
    let report = serde_json::json!({"version":1,"summary":"Build ready","findings":[{"id":"F-1","status":"open","description":"Check lockfile"}]});
    let mut runtime = Script::new(&[&serde_json::json!({"outcome":"completed","output":"Build ready","structured_handoff":report}).to_string()]);
    let waiting = start_pipeline(
        &graph,
        "draft",
        "task",
        "structured-resume",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    assert_eq!(
        waiting.steps[0]
            .structured_handoff
            .as_ref()
            .unwrap()
            .findings[0]
            .id,
        "F-1"
    );
    fixture.repo().recover_interrupted().unwrap();
    let recovered = fixture.repo().load("structured-resume").unwrap();
    let mut continuation = Script::new(&["finished"]);
    let completed = resume_human(
        "structured-resume",
        Outcome::Completed,
        "Continue",
        &mut continuation,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(completed.status, Status::Succeeded);
    assert!(continuation.inputs[0].contains("F-1"));
    assert!(continuation.inputs[0].contains("Continue"));
    assert_eq!(
        recovered.steps[0].structured_handoff,
        waiting.steps[0].structured_handoff
    );
}

#[test]
fn repeated_review_findings_pause_and_resume_after_repository_reload() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"review"}]},
        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "transitions":[
            {"outcome":"revise", "to":"build"}, {"outcome":"completed", "to":null}
        ]}
    ]))
    .unwrap();
    let repo = fixture.repo();
    let mut script = Script::new(&[
        "build 1",
        r#"{"outcome":"revise","output":"Missing test"}"#,
        "build 2",
        r#"{"outcome":"revise","output":"Missing test"}"#,
        "build 3",
        r#"{"outcome":"revise","output":"Missing test"}"#,
    ]);
    let paused =
        start_pipeline(&graph, "draft", "task", "loop-review", &mut script, &repo).unwrap();
    assert_eq!(paused.status, Status::WaitingHuman);
    assert!(paused.ended_at.is_none());
    assert_eq!(paused.current_step.as_deref(), Some("build"));
    assert!(paused.events.iter().any(|event| {
        event
            .message
            .as_deref()
            .is_some_and(|message| message.contains("threshold 3"))
    }));
    let worktree = paused.worktree.clone();
    fixture.repo().recover_interrupted().unwrap();
    let recovered = fixture.repo().load("loop-review").unwrap();
    assert_eq!(recovered, paused);
    assert!(
        resume_human(
            "loop-review",
            Outcome::Approved,
            "",
            &mut Script::default(),
            &fixture.repo()
        )
        .is_err()
    );
    assert_eq!(fixture.repo().load("loop-review").unwrap(), paused);
    let mut continuation =
        Script::new(&["fixed", r#"{"outcome":"completed","output":"Verified"}"#]);
    let resumed = resume_human(
        "loop-review",
        Outcome::Completed,
        "Add the missing test",
        &mut continuation,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
    assert_eq!(resumed.worktree, worktree);
    assert!(
        resumed
            .review_decisions
            .iter()
            .any(|decision| decision.decision.contains("Add the missing test"))
    );
    assert!(resumed.steps.iter().any(|step| {
        step.input
            .as_deref()
            .is_some_and(|input| input.contains("Add the missing test"))
    }));
}

#[test]
fn repeated_open_finding_pauses_server_run_with_persisted_reason() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "transitions":[
            {"outcome":"revise", "to":"review"}, {"outcome":"completed", "to":null}
        ]}
    ]))
    .unwrap();
    let finding = |text: &str| {
        serde_json::json!({
        "outcome":"revise", "output":text,
        "structured_handoff":{"version":1,"summary":text,"findings":[{"id":"F-17","status":"open","description":"Still unresolved"}]}
    }).to_string()
    };
    let mut script = Script::new(&[
        &finding("Review A"),
        &finding("Review B"),
        &finding("Review C"),
    ]);
    let paused = start_pipeline(
        &graph,
        "draft",
        "task",
        "finding-loop",
        &mut script,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(paused.status, Status::WaitingHuman);
    assert!(paused.review_pause.as_deref().unwrap().contains("F-17"));
    assert!(
        fixture
            .repo()
            .load("finding-loop")
            .unwrap()
            .review_pause
            .is_some()
    );
    let mut legacy = paused;
    legacy.id = "legacy-loop-pause".into();
    legacy.review_pause = None;
    fixture.repo().save(&legacy).unwrap();
    let mut continuation = Script::new(&[r#"{"outcome":"completed","output":"Done"}"#]);
    let resumed = resume_human(
        "legacy-loop-pause",
        Outcome::Responded,
        "Continue old run",
        &mut continuation,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
}

#[test]
fn finding_loop_response_can_continue_into_a_later_human_step() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "transitions":[
            {"outcome":"revise", "to":"review"}, {"outcome":"completed", "to":"help"}
        ]},
        {"id":"help", "name":"Help", "type":"human", "transitions":[{"outcome":"completed", "to":"finish"}]},
        {"id":"finish", "name":"Finish", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":null}]}
    ])).unwrap();
    let finding = |text: &str| {
        serde_json::json!({
        "outcome":"revise", "output":text,
        "structured_handoff":{"version":1,"summary":text,"findings":[{"id":"F-17","status":"open","description":"Still unresolved"}]}
    }).to_string()
    };
    let mut script = Script::new(&[
        &finding("Review A"),
        &finding("Review B"),
        &finding("Review C"),
    ]);
    let paused = start_pipeline(
        &graph,
        "draft",
        "task",
        "finding-human",
        &mut script,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(paused.status, Status::WaitingHuman);
    let mut cancellable = paused.clone();
    cancellable.id = "finding-cancel".into();
    fixture.repo().save(&cancellable).unwrap();
    assert_eq!(
        baton_core::features::runs::cancel_run(&fixture.repo(), "finding-cancel")
            .unwrap()
            .status,
        Status::Cancelled
    );
    let mut after_review = Script::new(&[
        &finding("Review D"),
        &finding("Review E"),
        r#"{"outcome":"completed","output":"Review complete"}"#,
    ]);
    let waiting_for_human = resume_human(
        "finding-human",
        Outcome::Responded,
        "Continue",
        &mut after_review,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(waiting_for_human.status, Status::WaitingHuman);
    assert!(waiting_for_human.review_pause.is_none());
    assert_eq!(waiting_for_human.current_step.as_deref(), Some("help"));
    let mut finish = Script::new(&[r#"{"outcome":"completed","output":"Done"}"#]);
    let done = resume_human(
        "finding-human",
        Outcome::Completed,
        "Human decision",
        &mut finish,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(done.status, Status::Succeeded);
    assert_eq!(done.review_decisions.len(), 1);
    assert!(done.review_decisions[0].decision.contains("Continue"));
    assert!(!done.review_decisions[0].decision.contains("F-17"));
}

#[test]
fn interleaved_server_steps_still_count_reviewer_findings() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "transitions":[{"outcome":"revise", "to":"build"}]},
        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"review"}]}
    ])).unwrap();
    let finding = |text: &str| {
        serde_json::json!({
        "outcome":"revise", "output":text,
        "structured_handoff":{"version":1,"summary":text,"findings":[{"id":"F-17","status":"open","description":"Still unresolved"}]}
    }).to_string()
    };
    let mut script = Script::new(&[
        &finding("Review A"),
        r#"{"outcome":"completed","output":"Build A"}"#,
        &finding("Review B"),
        r#"{"outcome":"completed","output":"Build B"}"#,
        &finding("Review C"),
    ]);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "interleaved-finding",
        &mut script,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::WaitingHuman);
    assert!(run.review_pause.as_deref().unwrap().contains("F-17"));
}

#[test]
fn finding_loop_does_not_add_pause_before_a_configured_human_step() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "transitions":[
            {"outcome":"revise", "to":"build"}, {"outcome":"failed", "to":"help"}
        ]},
        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"review"}]},
        {"id":"help", "name":"Help", "type":"human", "transitions":[{"outcome":"completed", "to":null}]}
    ])).unwrap();
    let finding = |outcome: &str, text: &str| {
        serde_json::json!({
        "outcome":outcome, "output":text,
        "structured_handoff":{"version":1,"summary":text,"findings":[{"id":"F-17","status":"open","description":"Still unresolved"}]}
    }).to_string()
    };
    let mut script = Script::new(&[
        &finding("revise", "Review A"),
        r#"{"outcome":"completed","output":"Build A"}"#,
        &finding("revise", "Review B"),
        r#"{"outcome":"completed","output":"Build B"}"#,
        &finding("failed", "Review C"),
    ]);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "human-priority",
        &mut script,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::WaitingHuman);
    assert_eq!(run.current_step.as_deref(), Some("help"));
    assert!(run.review_pause.is_none());
}

#[test]
fn changing_review_findings_do_not_pause_productive_iterations() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = serde_json::from_value(serde_json::json!([
        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"review"}]},
        {"id":"review", "name":"Review", "type":"agent", "agentId":"reviewer", "transitions":[
            {"outcome":"revise", "to":"build"}, {"outcome":"completed", "to":null}
        ]}
    ]))
    .unwrap();
    let mut script = Script::new(&[
        "build",
        r#"{"outcome":"revise","output":"Fix A"}"#,
        "build",
        r#"{"outcome":"revise","output":"Fix B"}"#,
        "build",
        r#"{"outcome":"revise","output":"Fix C"}"#,
        "build",
        r#"{"outcome":"completed","output":"Verified"}"#,
    ]);
    let run = start_pipeline(
        &graph,
        "draft",
        "task",
        "productive-review",
        &mut script,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert!(!run.events.iter().any(|event| {
        event
            .message
            .as_deref()
            .is_some_and(|message| message.starts_with("Possible unproductive loop:"))
    }));
}

struct ResumeFactory;
impl AgentRuntimeFactory for ResumeFactory {
    fn create(&self, _: &ProjectConfig, _: &str) -> Result<Box<dyn AgentRuntime>, String> {
        let mut runtime = Script::new(&[r#"{"outcome":"completed","output":"Verified"}"#]);
        runtime.emit_observed_activity = true;
        Ok(Box::new(runtime))
    }
}

#[test]
fn interrupted_agent_resumes_in_same_worktree_with_reconciliation_warning() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.max_attempts = Some(2);
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    config.pipelines[0].steps = vec![step];
    let repo = fixture.repo();
    let mut run = start_pipeline(
        &config,
        "draft",
        "task",
        "resume-agent",
        &mut Script::new(&[r#"{"outcome":"completed","output":"original"}"#]),
        &repo,
    )
    .unwrap();
    let worktree = run.worktree.clone();
    run.status = Status::Running;
    run.current_step = Some("review".into());
    run.steps[0].status = Status::Running;
    run.steps[0].output = None;
    run.steps[0].outcome = None;
    run.steps[0].selected_transition = None;
    run.handoff = Some("previous step handoff".into());
    repo.save(&run).unwrap();
    repo.recover_interrupted().unwrap();
    let tasks = FilesystemTaskRepository(fixture.0.clone());
    let resumed = baton_core::features::runs::resume_interrupted_run(
        "resume-agent",
        &repo,
        &tasks,
        &ResumeFactory,
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
    assert_eq!(resumed.worktree, worktree);
    assert_eq!(resumed.steps[0].status, Status::Failed);
    assert_eq!(resumed.steps[1].attempt, 2);
    assert!(
        resumed.steps[1]
            .input
            .as_deref()
            .unwrap()
            .contains("previous step handoff")
    );
    assert!(resumed.trace.iter().any(|entry| entry.attempt == Some(2)));
    assert!(
        resumed.steps[1]
            .input
            .as_ref()
            .unwrap()
            .contains("do not repeat side effects blindly")
    );
    assert!(
        baton_core::features::runs::resume_interrupted_run(
            "resume-agent",
            &repo,
            &tasks,
            &ResumeFactory
        )
        .is_err()
    );
}

#[test]
fn interrupted_shell_is_not_replayed_automatically() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[0].clone();
    step.kind = baton_core::domain::project::PipelineStepKind::Shell {
        command: "true".into(),
        timeout_seconds: None,
    };
    step.transitions = vec![
        baton_core::domain::project::Transition {
            outcome: Outcome::Completed,
            to: None,
        },
        baton_core::domain::project::Transition {
            outcome: Outcome::Failed,
            to: None,
        },
    ];
    config.pipelines[0].steps = vec![step];
    let repo = fixture.repo();
    let mut run = start_pipeline(
        &config,
        "draft",
        "task",
        "resume-shell",
        &mut Script::default(),
        &repo,
    )
    .unwrap();
    run.status = Status::Running;
    run.current_step = Some("plan".into());
    run.steps[0].status = Status::Running;
    repo.save(&run).unwrap();
    repo.recover_interrupted().unwrap();
    let tasks = FilesystemTaskRepository(fixture.0.clone());
    let error = baton_core::features::runs::resume_interrupted_run(
        "resume-shell",
        &repo,
        &tasks,
        &ResumeFactory,
    )
    .unwrap_err();
    assert!(error.contains("manual reconciliation"));
    assert_eq!(repo.load("resume-shell").unwrap().status, Status::Failed);
}

#[test]
fn planning_blocker_human_response_returns_to_plan_with_both_contexts() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = vec![
        serde_json::from_value(serde_json::json!({"id":"plan","name":"Plan","type":"agent","agentId":"writer","transitions":[{"outcome":"blocked","to":"plan-help"},{"outcome":"completed","to":null}]})).unwrap(),
        serde_json::from_value(serde_json::json!({"id":"plan-help","name":"Clarify plan","type":"human","transitions":[{"outcome":"responded","to":"plan"}]})).unwrap(),
    ];
    let repository = fixture.repo();
    let waiting = start_pipeline(
        &graph,
        "draft",
        "task",
        "planning-blocked",
        &mut Script::new(&[r#"{"outcome":"blocked","output":"Need product decision","blocker_reason":"unclear acceptance"}"#]),
        &repository,
    ).unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    assert_eq!(waiting.current_step.as_deref(), Some("plan-help"));
    let human_index = waiting
        .steps
        .iter()
        .position(|step| step.step_id == "plan-help")
        .unwrap();
    let original = waiting.clone();
    assert!(
        resume_human(
            "planning-blocked",
            Outcome::Approved,
            "wrong action",
            &mut Script::default(),
            &repository
        )
        .is_err()
    );
    assert_eq!(repository.load("planning-blocked").unwrap(), original);
    let mut runtime = Script::new(&[r#"{"outcome":"completed","output":"Revised plan"}"#]);
    let resumed = resume_human(
        "planning-blocked",
        Outcome::Responded,
        "Use acceptance criteria A",
        &mut runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded, "{:#?}", resumed.steps);
    let selected = resumed
        .steps
        .iter()
        .find(|step| step.step_id == "plan-help")
        .unwrap();
    assert_eq!(selected.outcome, Some(Outcome::Responded));
    assert_eq!(
        selected
            .selected_transition
            .as_ref()
            .and_then(|edge| edge.to.as_deref()),
        Some("plan")
    );
    let resumed_plan = resumed
        .steps
        .iter()
        .find(|step| {
            step.step_id == "plan"
                && step.attempt
                    > waiting
                        .steps
                        .iter()
                        .find(|step| step.step_id == "plan")
                        .unwrap()
                        .attempt
        })
        .unwrap();
    assert!(
        resumed_plan
            .input
            .as_deref()
            .unwrap()
            .contains("Use acceptance criteria A")
    );
    assert!(
        resumed_plan
            .input
            .as_deref()
            .unwrap()
            .contains("unclear acceptance")
    );
    assert_eq!(
        resumed.steps[human_index].output.as_deref(),
        Some("Use acceptance criteria A")
    );
}

#[test]
fn managed_repeated_blocker_warns_and_preserves_transition_after_reload() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = vec![
        serde_json::from_value(serde_json::json!({"id":"plan","name":"Plan","type":"agent","agentId":"writer","transitions":[{"outcome":"blocked","to":"help"},{"outcome":"completed","to":null}]})).unwrap(),
        serde_json::from_value(serde_json::json!({"id":"help","name":"Help","type":"human","transitions":[{"outcome":"completed","to":"plan"}]})).unwrap(),
    ];
    let repository = fixture.repo();
    let waiting = start_pipeline(
        &graph,
        "draft",
        "task",
        "repeated-blocker",
        &mut Script::new(&[
            r#"{"outcome":"blocked","output":"Need decision","blocker_reason":"unclear"}"#,
        ]),
        &repository,
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    let resumed = resume_human(
        "repeated-blocker",
        Outcome::Completed,
        "Use A",
        &mut Script::new(&[
            r#"{"outcome":"blocked","output":"Need decision","blocker_reason":"unclear"}"#,
        ]),
        &repository,
    )
    .unwrap();
    assert_eq!(resumed.status, Status::WaitingHuman);
    assert_eq!(resumed.current_step.as_deref(), Some("help"));
    let reloaded = repository.load("repeated-blocker").unwrap();
    assert!(reloaded.events.iter().any(|event| event.message.as_deref()
        == Some("Step plan repeated an identical blocker after a human response")));
    assert_eq!(
        reloaded
            .steps
            .iter()
            .filter(|step| step.step_id == "plan" && step.outcome == Some(Outcome::Blocked))
            .count(),
        2
    );
}

#[test]
fn implementation_blocker_can_reach_human_after_assistance() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = vec![
        serde_json::from_value(serde_json::json!({"id":"plan","name":"Plan","type":"agent","agentId":"writer","transitions":[{"outcome":"completed","to":"build"}]})).unwrap(),
        serde_json::from_value(serde_json::json!({"id":"build","name":"Build","type":"agent","agentId":"writer","transitions":[{"outcome":"blocked","to":"assist"},{"outcome":"completed","to":null}]})).unwrap(),
        serde_json::from_value(serde_json::json!({"id":"assist","name":"Assist","type":"agent","agentId":"reviewer","transitions":[{"outcome":"blocked","to":"build-help"}]})).unwrap(),
        serde_json::from_value(serde_json::json!({"id":"build-help","name":"Resolve blocker","type":"human","transitions":[{"outcome":"completed","to":"build"}]})).unwrap(),
    ];
    let repository = fixture.repo();
    let waiting = start_pipeline(
        &graph, "draft", "task", "build-blocked",
        &mut Script::new(&[r#"{"outcome":"completed","output":"Plan"}"#, r#"{"outcome":"blocked","output":"Compilation fails","blocker_reason":"missing dependency"}"#, r#"{"outcome":"blocked","output":"Assistance needs credentials","blocker_reason":"private registry access"}"#]),
        &repository,
    ).unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    assert_eq!(waiting.current_step.as_deref(), Some("build-help"));
    let mut runtime = Script::new(&[r#"{"outcome":"completed","output":"Build fixed"}"#]);
    let resumed = resume_human(
        "build-blocked",
        Outcome::Completed,
        "Use approved mirror",
        &mut runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
    let help = resumed
        .steps
        .iter()
        .find(|step| step.step_id == "build-help")
        .unwrap();
    assert_eq!(
        help.selected_transition
            .as_ref()
            .and_then(|edge| edge.to.as_deref()),
        Some("build")
    );
    let build = resumed
        .steps
        .iter()
        .filter(|step| step.step_id == "build")
        .max_by_key(|step| step.attempt)
        .unwrap();
    let input = build.input.as_deref().unwrap();
    assert!(input.contains("private registry access"));
    assert!(input.contains("Use approved mirror"));
}

#[test]
fn configured_human_wait_resumes_from_frozen_snapshot_after_restart() {
    let fixture = Fixture::new();
    let mut graph = config();
    graph.pipelines[0].steps = vec![
        serde_json::from_value(serde_json::json!({"id":"build","name":"Build","type":"agent","agentId":"writer","transitions":[{"outcome":"blocked","to":"build-help"},{"outcome":"completed","to":null}]})).unwrap(),
        serde_json::from_value(serde_json::json!({"id":"build-help","name":"Help","type":"human","transitions":[{"outcome":"completed","to":"build"}]})).unwrap(),
    ];
    let repository = fixture.repo();
    let waiting = start_pipeline(&graph, "draft", "task", "frozen-help", &mut Script::new(&[r#"{"outcome":"blocked","output":"Build blocked","blocker_reason":"registry unavailable"}"#]), &repository).unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "pipeline_workflows::configured_human_restart_reader",
        ])
        .env("BATON_CONFIGURED_RESTART", &fixture.0)
        .status()
        .unwrap();
    assert!(status.success());
    let resumed = repository.load("frozen-help").unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
    let help = resumed
        .steps
        .iter()
        .find(|step| step.step_id == "build-help")
        .unwrap();
    assert_eq!(
        help.selected_transition
            .as_ref()
            .and_then(|edge| edge.to.as_deref()),
        Some("build")
    );
    let build = resumed
        .steps
        .iter()
        .filter(|step| step.step_id == "build")
        .max_by_key(|step| step.attempt)
        .unwrap();
    assert!(
        build
            .input
            .as_deref()
            .unwrap()
            .contains("registry unavailable")
    );
    assert!(
        build
            .input
            .as_deref()
            .unwrap()
            .contains("Use cached artifact")
    );
}

#[test]
fn configured_human_restart_reader() {
    let Some(path) = std::env::var_os("BATON_CONFIGURED_RESTART") else {
        return;
    };
    let repository = FilesystemRunRepository(path.into());
    repository.recover_interrupted().unwrap();
    assert_eq!(
        repository.load("frozen-help").unwrap().status,
        Status::WaitingHuman
    );
    let mut runtime = Script::new(&[r#"{"outcome":"completed","output":"Build complete"}"#]);
    let resumed = resume_human(
        "frozen-help",
        Outcome::Completed,
        "Use cached artifact",
        &mut runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
}

#[test]
fn human_resume_releases_action_lease_before_live_observation() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut human = config.pipelines[0].steps[3].clone();
    human
        .transitions
        .retain(|transition| transition.outcome == Outcome::Approved);
    let finish = config.pipelines[0].steps[4].clone();
    config.pipelines[0].steps = vec![human, finish];
    let repository = fixture.repo();
    let waiting = start_pipeline(
        &config,
        "draft",
        "task",
        "human-observed-resume",
        &mut Script::default(),
        &repository,
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    let lease = repository.acquire_action_lease(&waiting.id).unwrap();
    let (config, run) = baton_core::features::human_actions::prepare_human_resume(
        &waiting.id,
        Outcome::Approved,
        "Approved",
        &repository,
    )
    .unwrap();
    drop(lease);
    let mut runtime = Script::new(&["Finished after approval"]);
    runtime.emit_observed_activity = true;
    let resumed = baton_core::features::pipeline_engine::execute_graph(
        &config,
        run,
        &mut runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(resumed.status, Status::Succeeded);
    assert!(resumed.trace.iter().any(|entry| entry.attempt == Some(2)));
}

#[test]
fn cancellation_after_step_start_is_serialized_before_agent_side_effects() {
    use std::sync::{Mutex, mpsc};

    struct PauseStartRepository {
        inner: FilesystemRunRepository,
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl RunRepository for PauseStartRepository {
        fn acquire_action_lease(
            &self,
            id: &str,
        ) -> Result<Box<dyn baton_core::ports::runs::RunActionLease>, LeaseError> {
            self.inner.acquire_action_lease(id)
        }
        fn worktree_manager(&self) -> Result<Box<dyn WorktreeManager>, String> {
            self.inner.worktree_manager()
        }
        fn create(&self, run: &PipelineRun) -> Result<(), String> {
            self.inner.create(run)
        }
        fn save(&self, run: &PipelineRun) -> Result<(), String> {
            self.inner.save(run)
        }
        fn load(&self, id: &str) -> Result<PipelineRun, LoadError> {
            self.inner.load(id)
        }
        fn list(&self) -> Result<Vec<PipelineRun>, String> {
            self.inner.list()
        }
        fn publish(&self, event: &baton_core::domain::pipeline::RunEvent) -> Result<(), String> {
            if event.message.as_deref() == Some("Step plan started") {
                self.started.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
            }
            self.inner.publish(event)
        }
    }
    struct WaitForCancellation;
    impl AgentRuntime for WaitForCancellation {
        fn run_turn(
            &mut self,
            _: TurnRequest<'_>,
            cancelled: &dyn Fn() -> bool,
            _: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
        ) -> Result<TurnResult, RuntimeError> {
            while !cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(RuntimeError::Cancelled)
        }
        fn set_run_id(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn supports_session_resumption(&self, _: &Agent) -> bool {
            true
        }
    }

    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[0].clone();
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    config.pipelines[0].steps = vec![step];
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let repository = PauseStartRepository {
        inner: FilesystemRunRepository(fixture.0.clone()),
        started: started_tx,
        release: Mutex::new(release_rx),
    };
    let run_config = config.clone();
    let execution = std::thread::spawn(move || {
        start_pipeline(
            &run_config,
            "draft",
            "task",
            "step-start-cancel",
            &mut WaitForCancellation,
            &repository,
        )
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let cancel_repo = FilesystemRunRepository(fixture.0.clone());
    let cancellation = std::thread::spawn(move || {
        baton_core::features::runs::cancel_run(&cancel_repo, "step-start-cancel")
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    release_tx.send(()).unwrap();
    assert_eq!(
        cancellation.join().unwrap().unwrap().status,
        Status::Cancelled
    );
    let final_run = execution.join().unwrap().unwrap();
    assert_eq!(final_run.status, Status::Cancelled);
}

#[test]
fn cancellation_wins_over_a_non_observer_terminal_write() {
    use std::sync::mpsc;

    struct ContendedRepository {
        root: PathBuf,
        lease_contended: mpsc::Sender<()>,
    }
    impl ContendedRepository {
        fn inner(&self) -> FilesystemRunRepository {
            FilesystemRunRepository(self.root.clone())
        }
    }
    impl RunRepository for ContendedRepository {
        fn acquire_action_lease(
            &self,
            id: &str,
        ) -> Result<Box<dyn baton_core::ports::runs::RunActionLease>, LeaseError> {
            let lease = self.inner().acquire_action_lease(id);
            if lease.is_err() {
                let _ = self.lease_contended.send(());
            }
            lease
        }
        fn worktree_manager(&self) -> Result<Box<dyn WorktreeManager>, String> {
            self.inner().worktree_manager()
        }
        fn create(&self, run: &PipelineRun) -> Result<(), String> {
            self.inner().create(run)
        }
        fn save(&self, run: &PipelineRun) -> Result<(), String> {
            self.inner().save(run)
        }
        fn load(&self, id: &str) -> Result<PipelineRun, LoadError> {
            self.inner().load(id)
        }
        fn list(&self) -> Result<Vec<PipelineRun>, String> {
            self.inner().list()
        }
        fn publish(&self, event: &baton_core::domain::pipeline::RunEvent) -> Result<(), String> {
            self.inner().publish(event)
        }
    }
    struct PausedRuntime(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl PausedRuntime {
        fn execute(&mut self, _: &Path, _: &Agent, _: &str) -> Result<String, String> {
            self.0.send(()).unwrap();
            self.1.recv().unwrap();
            Ok("Completed just as cancellation arrived".into())
        }
    }
    impl AgentRuntime for PausedRuntime {
        fn run_turn(
            &mut self,
            request: TurnRequest<'_>,
            cancelled: &dyn Fn() -> bool,
            _: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
        ) -> Result<TurnResult, RuntimeError> {
            if cancelled() {
                return Err(RuntimeError::Cancelled);
            }
            let output = self
                .execute(request.worktree, request.agent, request.prompt)
                .map_err(RuntimeError::Failed)?;
            Ok(turn_result(output, None))
        }
        fn set_run_id(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn supports_session_resumption(&self, _: &Agent) -> bool {
            true
        }
    }

    let fixture = Fixture::new();
    let mut cfg = config();
    let mut step = cfg.pipelines[0].steps[0].clone();
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    cfg.pipelines[0].steps = vec![step];
    let base = fixture.repo();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (lease_tx, lease_rx) = mpsc::channel();
    let run_repository = ContendedRepository {
        root: fixture.0.clone(),
        lease_contended: lease_tx,
    };
    let run_config = cfg.clone();
    let execution = std::thread::spawn(move || {
        start_pipeline(
            &run_config,
            "draft",
            "task",
            "terminal-cancel-race",
            &mut PausedRuntime(entered_tx, release_rx),
            &run_repository,
        )
    });
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let lease = base.acquire_action_lease("terminal-cancel-race").unwrap();
    release_tx.send(()).unwrap();
    lease_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let mut run = base.load("terminal-cancel-race").unwrap();
    assert_eq!(run.status, Status::Running);
    run.status = Status::Cancelled;
    run.ended_at = Some(baton_core::features::pipeline_engine::utc_now());
    run.steps[0].status = Status::Cancelled;
    base.save(&run).unwrap();
    drop(lease);
    assert_eq!(execution.join().unwrap().unwrap().status, Status::Cancelled);
    assert_eq!(
        base.load("terminal-cancel-race").unwrap().status,
        Status::Cancelled
    );
}

#[test]
fn terminal_steps_reject_oversized_final_handoffs() {
    let fixture = Fixture::new();
    let mut config = config();
    config.pipelines[0].steps = vec![config.pipelines[0].steps[2].clone()];
    config.pipelines[0].steps[0].transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    let oversized = "x".repeat(16 * 1024 + 1);
    let mut runtime = Script::new(&[&oversized, &oversized, &oversized]);
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "linear-handoff-test",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Failed);
    assert!(
        run.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("16384 bytes")
    );
}

#[test]
fn branching_steps_reject_empty_and_oversized_reported_handoffs() {
    for reported_handoff in [String::new(), "x".repeat(16 * 1024 + 1)] {
        let fixture = Fixture::new();
        let mut config = config();
        let mut step = config.pipelines[0].steps[2].clone();
        step.transitions = vec![baton_core::domain::project::Transition {
            outcome: Outcome::Completed,
            to: None,
        }];
        config.pipelines[0].steps = vec![step];
        let decision = serde_json::json!({"outcome":"completed", "output":reported_handoff});
        let response = decision.to_string();
        let mut runtime = Script::new(&[&response, &response, &response]);
        let run = start_pipeline(
            &config,
            "draft",
            "task",
            "invalid-handoff-test",
            &mut runtime,
            &fixture.repo(),
        )
        .unwrap();
        assert_eq!(run.status, Status::Failed);
        assert!(run.steps[0].error.as_deref().unwrap().contains("summary"));
    }
}

#[test]
fn routed_agent_rework_continues_with_handoff_before_completion() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.transitions = vec![
        baton_core::domain::project::Transition {
            outcome: Outcome::Revise,
            to: Some(step.id.clone()),
        },
        baton_core::domain::project::Transition {
            outcome: Outcome::Completed,
            to: None,
        },
    ];
    config.pipelines[0].steps = vec![step];
    let mut runtime = Script::new(&[
        r#"{"outcome":"revise","output":"Tool handoff","final_output_bytes":16385}"#,
        r#"{"outcome":"revise","output":"Second","final_output":""}"#,
        r#"{"outcome":"revise","output":"Third"}"#,
        r#"{"outcome":"revise","output":"Fourth"}"#,
        r#"{"outcome":"completed","output":"Verified"}"#,
    ]);
    runtime.emit_observed_activity = true;
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "progress-test",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert_eq!(run.steps.len(), 5, "{:#?}", run.steps);
    assert_eq!(run.steps[0].output.as_deref(), Some("Tool handoff"));
    assert_eq!(run.handoff.as_deref(), Some("Verified"));
    assert_eq!(run.trace.len(), 15);
    for (index, traces) in run.trace.as_chunks::<3>().0.iter().enumerate() {
        assert!(
            traces
                .iter()
                .all(|trace| trace.attempt == Some((index + 1) as u32))
        );
        assert_eq!(traces[2].kind, "ralphIterationFinished");
    }
    assert!(
        run.events
            .iter()
            .any(|event| event.message.as_deref()
                == Some("Observed runtime activity: runtimeRequest"))
    );
    let stored = fixture.repo().load("progress-test").unwrap();
    assert_eq!(stored.trace.len(), run.trace.len());
    assert_eq!(
        stored
            .trace
            .iter()
            .map(|trace| trace.attempt)
            .collect::<Vec<_>>(),
        run.trace
            .iter()
            .map(|trace| trace.attempt)
            .collect::<Vec<_>>()
    );
    assert_eq!(stored.events, run.events);
    assert_eq!(run.steps[0].outcome, Some(Outcome::Revise));
    assert!(
        run.steps[1]
            .input
            .as_ref()
            .unwrap()
            .contains("Tool handoff")
    );
    assert_eq!(runtime.directories[0], runtime.directories[1]);
    assert_eq!(runtime.run_ids, ["progress-test"]);
    assert_eq!(runtime.history_required, [false, true, true, true, true]);
    assert!(
        runtime
            .allowed
            .iter()
            .all(|allowed| allowed.contains(&Outcome::Revise))
    );
}

#[test]
fn unconfigured_progress_fails_after_bounded_report_retries() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    config.pipelines[0].steps = vec![step];
    let progress = r#"{"outcome":"progress","output":"next"}"#;
    let mut runtime = Script::new(&[progress, progress, progress]);
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "progress-limit",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Failed);
    assert_eq!(runtime.directories.len(), 3);
    assert!(
        runtime
            .allowed
            .iter()
            .all(|allowed| !allowed.contains(&Outcome::Progress))
    );
    assert!(
        run.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("not allowed")
    );
}

#[test]
fn missing_configured_outcome_fails_after_bounded_report_retries() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    config.pipelines[0].steps = vec![step];
    let mut runtime = Script::new(&["No structured outcome"; 3]);
    runtime.omit_outcome = true;
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "missing-outcome",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Failed);
    assert_eq!(runtime.directories.len(), 3);
    assert!(
        run.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("without reporting")
    );
}

#[test]
fn shell_success_runs_in_task_worktree() {
    let fixture = Fixture::new();
    let mut config = config();
    let pipeline = &mut config.pipelines[0];
    let mut shell = pipeline.steps[0].clone();
    shell.kind = baton_core::domain::project::PipelineStepKind::Shell {
        command: "test -e .git && echo ok".into(),
        timeout_seconds: None,
    };
    shell.transitions = vec![
        baton_core::domain::project::Transition {
            outcome: Outcome::Completed,
            to: None,
        },
        baton_core::domain::project::Transition {
            outcome: Outcome::Failed,
            to: None,
        },
    ];
    pipeline.steps = vec![shell];
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "shell-success",
        &mut Script::default(),
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert!(run.steps[0].output.as_ref().unwrap().contains("ok"));
}

#[test]
fn shell_timeout_routes_as_failure() {
    let fixture = Fixture::new();
    let mut config = config();
    let pipeline = &mut config.pipelines[0];
    let mut shell = pipeline.steps[0].clone();
    shell.kind = baton_core::domain::project::PipelineStepKind::Shell {
        command: "sleep 30".into(),
        timeout_seconds: Some(1),
    };
    shell.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Failed,
        to: Some("build".into()),
    }];
    let mut next = pipeline.steps[1].clone();
    next.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    pipeline.steps = vec![shell, next];
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "shell-timeout",
        &mut Script::new(&["fixed"]),
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert!(
        run.steps[1]
            .input
            .as_ref()
            .unwrap()
            .contains("timed out after 1 seconds")
    );
}

#[test]
fn shell_failure_routes_with_output_to_next_step() {
    let fixture = Fixture::new();
    let mut config = config();
    let pipeline = &mut config.pipelines[0];
    let mut shell = pipeline.steps[0].clone();
    shell.id = "check".into();
    shell.kind = baton_core::domain::project::PipelineStepKind::Shell {
        command: "echo diagnostic >&2; exit 7".into(),
        timeout_seconds: None,
    };
    shell.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Failed,
        to: Some("build".into()),
    }];
    let mut next = pipeline.steps[1].clone();
    next.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    pipeline.steps = vec![shell, next];
    let mut runtime = Script::new(&["fixed"]);
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "shell",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert_eq!(run.steps[0].outcome, Some(Outcome::Failed));
    assert!(
        run.steps[0]
            .output
            .as_ref()
            .unwrap()
            .contains("Exit status: 7")
    );
    assert!(run.steps[1].input.as_ref().unwrap().contains("diagnostic"));
}

#[test]
fn configured_factory_reinspection_runs_full_graph_without_duplicate_commit() {
    let fixture = Fixture::new();
    let config = software_factory_config();
    let task_id = "existing-task";
    let repository = fixture.repo();
    let worktree = repository
        .worktree_manager()
        .unwrap()
        .allocate(task_id)
        .unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&worktree.path)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let head = git(&["rev-parse", "HEAD"]);
    let branch = git(&["branch", "--show-current"]);
    let initial_outputs = [
        structured_decision("completed", "Inspect existing PR https://github.com/example/repo/pull/42; branch BRANCH; repo example/repo; head HEAD".into()),
        structured_decision("completed", "No new implementation changes; retain branch and PR identity".into()),
        structured_decision("completed", "Reviewed committed diff against base HEAD; head HEAD".into()),
        structured_decision("completed", "No changes to publish; no commit or push; example/repo BRANCH PR URL HEAD".into()),
    ];
    let initial_outputs: Vec<String> = initial_outputs
        .iter()
        .map(|s| s.replace("BRANCH", &branch).replace("HEAD", &head))
        .collect();
    let initial_refs: Vec<&str> = initial_outputs.iter().map(String::as_str).collect();
    let mut first_runtime = Script::new(&initial_refs);
    let first = start_pipeline_for_task_with_worktree(
        &config,
        "draft",
        "Reinspect existing PR https://github.com/example/repo/pull/42",
        "factory-original",
        TaskRunContext {
            task_id: Some(task_id.into()),
            worktree: Some(worktree.clone()),
        },
        &mut first_runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(first.status, Status::Succeeded);
    assert_eq!(
        first
            .steps
            .iter()
            .filter(|s| s.attempt > 0)
            .map(|s| s.step_id.as_str())
            .collect::<Vec<_>>(),
        ["plan", "build", "verify", "review", "commit"]
    );
    let first_commit = first.steps.iter().find(|s| s.step_id == "commit").unwrap();
    assert!(
        first_commit
            .output
            .as_deref()
            .unwrap()
            .contains("no commit or push")
    );
    let head_before = head.clone();

    let rerun_task = format!(
        "Reinspect existing PR https://github.com/example/repo/pull/42\n\nHandoffs from previous successful run {} (chronological):\n\n5. ci:\nPENDING: required checks queued for {head}",
        first.id
    );
    let reinspection_outputs = [
        structured_decision("completed", "Reinspect existing PR https://github.com/example/repo/pull/42; branch BRANCH; repo example/repo; head HEAD".into()),
        structured_decision("completed", "No new implementation changes".into()),
        structured_decision("completed", "Reviewed committed diff against base HEAD; head HEAD".into()),
        structured_decision("completed", "No changes to publish; no commit or push; example/repo BRANCH PR URL HEAD".into()),
    ];
    let reinspection_outputs: Vec<String> = reinspection_outputs
        .iter()
        .map(|s| s.replace("BRANCH", &branch).replace("HEAD", &head))
        .collect();
    let reinspection_refs: Vec<&str> = reinspection_outputs.iter().map(String::as_str).collect();
    let mut rerun_runtime = Script::new(&reinspection_refs);
    let rerun = start_pipeline_for_task_with_worktree(
        &config,
        "draft",
        &rerun_task,
        "factory-reinspection",
        TaskRunContext {
            task_id: Some(task_id.into()),
            worktree: Some(worktree.clone()),
        },
        &mut rerun_runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(rerun.status, Status::Succeeded);
    assert_eq!(rerun.worktree.as_ref().unwrap().path, worktree.path);
    assert!(rerun.steps[0].input.as_deref().unwrap().contains("PENDING"));
    let rerun_commit = rerun.steps.iter().find(|s| s.step_id == "commit").unwrap();
    assert!(rerun_commit.input.as_deref().unwrap().contains(&head));
    assert!(
        rerun_commit
            .output
            .as_deref()
            .unwrap()
            .contains("no commit or push")
    );
    let head_after = Command::new("git")
        .arg("-C")
        .arg(&worktree.path)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(head_after.status.success());
    assert_eq!(
        String::from_utf8(head_after.stdout).unwrap().trim(),
        head_before
    );
    let status = Command::new("git")
        .arg("-C")
        .arg(&worktree.path)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(status.status.success());
    let status = String::from_utf8(status.stdout).unwrap();
    // Shell execution persists diagnostic logs under .baton/work in the task
    // worktree. Those files are expected and must not make this reinspection
    // test look like it changed the task's source tree.
    assert!(
        status.lines().all(|line| line == "?? .baton/"),
        "unexpected worktree changes after reinspection: {status}"
    );
}

fn run_configured_factory_partial_publication(remote_branch_exists: bool) {
    let fixture = Fixture::new();
    let config = software_factory_config();
    let repository = fixture.repo();
    let task_id = "partial-publication-task";
    let manager = repository.worktree_manager().unwrap();
    let worktree = manager.allocate(task_id).unwrap();
    let bare_remote = fixture.0.join("origin.git");
    assert!(
        Command::new("git")
            .args(["init", "--bare"])
            .arg(&bare_remote)
            .output()
            .unwrap()
            .status
            .success()
    );
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&worktree.path)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let target_base = git(&["rev-parse", "HEAD"]);
    for n in 1..=2 {
        let path = format!("prior-{n}.txt");
        fs::write(worktree.path.join(&path), format!("prior {n}\n")).unwrap();
        git(&["add", &path]);
        let prior = Command::new("git")
            .arg("-C")
            .arg(&worktree.path)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                &format!("feat: prior task change {n}"),
            ])
            .output()
            .unwrap();
        assert!(
            prior.status.success(),
            "{}",
            String::from_utf8_lossy(&prior.stderr)
        );
    }
    let precommit_head = git(&["rev-parse", "HEAD"]);
    assert_ne!(target_base, precommit_head);
    git(&["remote", "add", "origin", bare_remote.to_str().unwrap()]);
    if remote_branch_exists {
        git(&["push", "origin", "HEAD:refs/heads/task-reinspect"]);
    }
    fs::write(worktree.path.join("reviewed.txt"), "reviewed change\n").unwrap();
    git(&["add", "reviewed.txt"]);
    let commit = Command::new("git")
        .arg("-C")
        .arg(&worktree.path)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "fix: add reviewed change",
        ])
        .output()
        .unwrap();
    assert!(
        commit.status.success(),
        "{}",
        String::from_utf8_lossy(&commit.stderr)
    );
    let commit_sha = git(&["rev-parse", "HEAD"]);
    assert_eq!(git(&["rev-parse", "HEAD^"]), precommit_head);
    let patch = Command::new("git")
        .arg("-C")
        .arg(&worktree.path)
        .args(["diff", "--binary", &precommit_head, &commit_sha])
        .output()
        .unwrap();
    assert!(patch.status.success());
    let patch_file = fixture.0.join("reviewed.patch");
    fs::write(&patch_file, patch.stdout).unwrap();
    let patch_fingerprint = git(&["hash-object", patch_file.to_str().unwrap()]);
    fs::remove_file(patch_file).unwrap();
    let remote_expected = if remote_branch_exists {
        precommit_head.as_str()
    } else {
        "ABSENT"
    };
    let pr_url = if remote_branch_exists {
        "https://github.com/example/repo/pull/42"
    } else {
        "ABSENT"
    };
    let review_facts = format!(
        "repository example/repo; branch task-reinspect; PR URL {pr_url}; target branch base SHA {target_base}; pre-commit task HEAD SHA {precommit_head}; reviewed paths prior-1.txt, prior-2.txt, reviewed.txt; incremental reviewed patch fingerprint {patch_fingerprint}; expected remote task-branch SHA {remote_expected}"
    );
    let first_outputs = [
        structured_decision(
            "completed",
            "Reinspect repository example/repo branch task-reinspect".into(),
        ),
        structured_decision(
            "completed",
            "No new changes; existing reviewed commit present".into(),
        ),
        structured_decision("completed", review_facts.clone()),
        serde_json::json!({
            "outcome":"blocked",
            "output":format!("Publication failed after local commit {commit_sha} with parent {precommit_head}; remote remains {remote_expected}; push failed; {review_facts}"),
            "blocker_reason":"Retry publishing the exact reviewed commit",
            "structured_handoff":{"version":1,"summary":"Publication blocked"}
        }).to_string(),
    ];
    let first_refs: Vec<&str> = first_outputs.iter().map(String::as_str).collect();
    let mut first_runtime = Script::new(&first_refs);
    let waiting = start_pipeline_for_task_with_worktree(
        &config,
        "draft",
        if remote_branch_exists {
            "Reinspect existing PR https://github.com/example/repo/pull/42"
        } else {
            "Publish reviewed task branch task-reinspect; no PR exists yet"
        },
        "partial-publication",
        TaskRunContext {
            task_id: Some(task_id.into()),
            worktree: Some(worktree.clone()),
        },
        &mut first_runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    assert_eq!(waiting.current_step.as_deref(), Some("commit-help"));
    let blocked_commit = waiting
        .steps
        .iter()
        .find(|s| s.step_id == "commit" && s.outcome == Some(Outcome::Blocked))
        .unwrap();
    assert!(
        blocked_commit
            .output
            .as_deref()
            .unwrap()
            .contains(&commit_sha)
    );
    assert!(
        blocked_commit
            .output
            .as_deref()
            .unwrap()
            .contains(&target_base)
    );
    assert!(
        blocked_commit
            .output
            .as_deref()
            .unwrap()
            .contains(&precommit_head)
    );
    assert!(
        blocked_commit
            .output
            .as_deref()
            .unwrap()
            .contains(&patch_fingerprint)
    );
    assert!(
        blocked_commit
            .output
            .as_deref()
            .unwrap()
            .contains(remote_expected)
    );
    let remote_before = Command::new("git")
        .arg("--git-dir")
        .arg(&bare_remote)
        .args(["rev-parse", "refs/heads/task-reinspect"])
        .output()
        .unwrap();
    if remote_branch_exists {
        assert!(remote_before.status.success());
        assert_eq!(
            String::from_utf8(remote_before.stdout).unwrap().trim(),
            precommit_head
        );
    } else {
        assert!(!remote_before.status.success());
    }

    // Simulate the missing publication operation; the existing local commit is the
    // reviewed change and must not be recreated during the committer retry.
    git(&["push", "origin", "HEAD:refs/heads/task-reinspect"]);
    let retry_outputs = [
        structured_decision(
            "completed",
            "Verified existing commit; no new commit; repository example/repo branch task-reinspect PR https://github.com/example/repo/pull/42 head COMMIT_SHA"
                .replace("COMMIT_SHA", &commit_sha),
        ),
    ];
    let retry_refs: Vec<&str> = retry_outputs.iter().map(String::as_str).collect();
    let mut retry_runtime = Script::new(&retry_refs);
    let completed = resume_human(
        &waiting.id,
        Outcome::Completed,
        "Retry non-force publication of the existing reviewed commit",
        &mut retry_runtime,
        &repository,
    )
    .unwrap();
    assert_eq!(completed.status, Status::Succeeded);
    let commit_attempts: Vec<_> = completed
        .steps
        .iter()
        .filter(|s| s.step_id == "commit")
        .collect();
    assert_eq!(commit_attempts.len(), 2);
    let retry_input = commit_attempts[1].input.as_deref().unwrap();
    for fact in [
        &target_base,
        &precommit_head,
        &patch_fingerprint,
        remote_expected,
        &commit_sha,
        "reviewed paths prior-1.txt, prior-2.txt, reviewed.txt",
    ] {
        assert!(
            retry_input.contains(fact),
            "missing commit-help context: {fact}"
        );
    }
    assert!(
        commit_attempts[1]
            .input
            .as_deref()
            .unwrap()
            .contains("Retry non-force publication")
    );
    assert!(
        commit_attempts[1]
            .output
            .as_deref()
            .unwrap()
            .contains("no new commit")
    );
    assert_eq!(git(&["rev-parse", "HEAD"]), commit_sha);
    assert_eq!(git(&["rev-parse", "HEAD^"]), precommit_head);
    assert_eq!(
        git(&["rev-list", "--count", &format!("{target_base}..HEAD")]),
        "3"
    );
    let remote_sha = Command::new("git")
        .arg("--git-dir")
        .arg(&bare_remote)
        .args(["rev-parse", "refs/heads/task-reinspect"])
        .output()
        .unwrap();
    assert!(remote_sha.status.success());
    assert_eq!(
        String::from_utf8(remote_sha.stdout).unwrap().trim(),
        commit_sha
    );
}

#[test]
fn configured_factory_recovers_partial_publish_for_existing_and_absent_remote_branches() {
    run_configured_factory_partial_publication(true);
    run_configured_factory_partial_publication(false);
}

#[test]
fn configured_factory_allows_only_one_automatic_review_rework_round() {
    let fixture = Fixture::new();
    let mut config = software_factory_config();
    // This test covers bounded behavior explicitly; omitted limits are unlimited.
    for step in &mut config.pipelines[0].steps {
        if matches!(
            step.kind,
            baton_core::domain::project::PipelineStepKind::Agent { .. }
        ) {
            step.max_attempts = Some(2);
        }
    }
    let outputs = [
        structured_decision("completed", "Plan".into()),
        structured_decision("completed", "Build".into()),
        structured_decision("revise", "Fix one".into()),
        structured_decision("completed", "Fixed once".into()),
        structured_decision("revise", "Still needs work".into()),
    ];
    let output_refs = outputs.iter().map(String::as_str).collect::<Vec<_>>();
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "bounded-review-loop",
        &mut Script::new(&output_refs),
        &fixture.repo(),
    )
    .unwrap();

    assert_eq!(run.status, Status::LimitExhausted);
    assert_eq!(
        run.steps
            .iter()
            .filter(|step| step.step_id == "build" && step.status == Status::Succeeded)
            .count(),
        2
    );
    assert_eq!(
        run.steps
            .iter()
            .filter(|step| step.step_id == "review" && step.status == Status::Succeeded)
            .count(),
        2
    );
    assert!(
        run.steps
            .iter()
            .any(|step| { step.step_id == "build" && step.status == Status::Pending })
    );
    assert!(
        !run.steps
            .iter()
            .any(|step| { step.step_id == "commit" && step.status != Status::Pending })
    );
}

#[test]
fn configured_factory_omits_optional_attempt_limits_without_extra_diagnostic_or_ci_steps() {
    let config = software_factory_config();
    let pipeline = &config.pipelines[0];
    assert!(
        !pipeline
            .steps
            .iter()
            .any(|step| matches!(step.id.as_str(), "ci" | "debug"))
    );
    for step_id in ["plan", "build", "review", "commit"] {
        let step = pipeline
            .steps
            .iter()
            .find(|step| step.id == step_id)
            .unwrap();
        let expected_include_task = step_id != "build";
        assert!(
            matches!(
                &step.kind,
                baton_core::domain::project::PipelineStepKind::Agent { include_task, .. }
                    if *include_task == Some(expected_include_task)
            ),
            "factory step {step_id} includeTask configuration changed"
        );
        assert_eq!(step.max_attempts, None, "{step_id} is unlimited by default");
    }
    let review = pipeline
        .steps
        .iter()
        .find(|step| step.id == "review")
        .unwrap();
    assert!(review.transitions.iter().any(|transition| {
        transition.outcome == Outcome::Revise && transition.to.as_deref() == Some("build")
    }));
    let commit = pipeline
        .steps
        .iter()
        .find(|step| step.id == "commit")
        .unwrap();
    assert!(
        commit.transitions.iter().any(|transition| {
            transition.outcome == Outcome::Completed && transition.to.is_none()
        })
    );
}

#[test]
fn blocked_handoffs_route_to_agent_and_human_and_are_persisted() {
    for (destination, action, expected) in [
        (
            "agent",
            None,
            "Cannot access service\n\nBlocker: Missing credentials",
        ),
        (
            "human",
            Some("Grant access"),
            "Cannot access service\n\nBlocker: Missing credentials\nHuman action needed: Grant access",
        ),
    ] {
        let fixture = Fixture::new();
        let mut json: serde_json::Value =
            serde_json::from_str(include_str!("../../baton-core/tests/fixture_config.json"))
                .unwrap();
        json["pipelines"][0]["steps"] = if destination == "agent" {
            serde_json::json!([
                {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"blocked", "to":"assist"}]},
                {"id":"assist", "name":"Assist", "type":"agent", "agentId":"reviewer", "transitions":[{"outcome":"completed", "to":null}]}
            ])
        } else {
            serde_json::json!([
                {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"blocked", "to":"assist"}]},
                {"id":"assist", "name":"Human assistance", "type":"human", "transitions":[{"outcome":"completed", "to":null}, {"outcome":"failed", "to":null}, {"outcome":"approved", "to":null}]}
            ])
        };
        let config = parse_config(&json.to_string()).unwrap();
        let outcome = serde_json::json!({"outcome":"blocked", "output":"Cannot access service", "blocker_reason":"Missing credentials", "human_action":action});
        let mut runtime = if destination == "agent" {
            Script::new(&[
                &outcome.to_string(),
                r#"{"outcome":"completed","output":"Resolved"}"#,
            ])
        } else {
            Script::new(&[&outcome.to_string()])
        };
        let run = start_pipeline(
            &config,
            "draft",
            "task",
            destination,
            &mut runtime,
            &fixture.repo(),
        )
        .unwrap();
        assert_eq!(
            run.status,
            if destination == "agent" {
                Status::Succeeded
            } else {
                Status::WaitingHuman
            }
        );
        let stored = fixture.repo().load(destination).unwrap();
        assert_eq!(stored, run);
        assert_eq!(run.steps[0].output.as_deref(), Some(expected));
        assert!(run.steps[1].input.as_deref().unwrap().contains(expected));
    }
}

#[test]
fn blocked_step_can_route_to_an_assisting_agent() {
    let fixture = Fixture::new();
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../../baton-core/tests/fixture_config.json")).unwrap();
    json["pipelines"][0]["steps"] = serde_json::json!([
        {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "includeTask":false, "transitions":[
            {"outcome":"blocked", "to":"assist"}, {"outcome":"completed", "to":null}
        ]},
        {"id":"assist", "name":"Assist", "type":"agent", "agentId":"reviewer", "transitions":[
            {"outcome":"revise", "to":"build"}
        ]}
    ]);
    let config = parse_config(&json.to_string()).unwrap();
    let mut runtime = Script::new(&[
        r#"{"outcome":"blocked","output":"specific blocker"}"#,
        r#"{"outcome":"revise","output":"specific diagnosis"}"#,
        r#"{"outcome":"completed","output":"fixed"}"#,
    ]);
    let run = start_pipeline(
        &config,
        "draft",
        "original task",
        "agent-assist",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Succeeded);
    let assist = run
        .steps
        .iter()
        .find(|step| step.step_id == "assist")
        .unwrap();
    assert!(
        assist
            .input
            .as_deref()
            .unwrap()
            .contains("specific blocker")
    );
    let build = run
        .steps
        .iter()
        .find(|step| step.step_id == "build" && step.attempt == 3)
        .unwrap();
    let input = build.input.as_deref().unwrap();
    assert!(input.contains("specific diagnosis"));
    assert!(!input.contains("specific blocker"));
    assert!(!input.contains("original task"));
    assert_eq!(fixture.repo().load("agent-assist").unwrap(), run);
}

const APPROVED: &str = r#"{"outcome":"completed","output":"Ready for a human"}"#;
const REWORK: &str = r#"{"outcome":"revise","output":"Fix the build"}"#;

#[test]
fn review_rework_handoffs_and_explicit_approval_survive_restart() {
    let fixture = Fixture::new();
    let mut runtime = Script::new(&["plan", "build", REWORK, "fixed", APPROVED]);
    let mut graph = config();
    if let baton_core::domain::project::PipelineStepKind::Agent { include_task, .. } =
        &mut graph.pipelines[0].steps[1].kind
    {
        *include_task = Some(false);
    }
    let waiting = start_pipeline(
        &graph,
        "draft",
        "task",
        "review",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    assert_eq!(waiting.current_step.as_deref(), Some("human"));
    assert_eq!(
        waiting
            .steps
            .iter()
            .filter(|s| s.step_id == "build")
            .count(),
        2
    );
    let rework = waiting
        .steps
        .iter()
        .find(|s| s.outcome == Some(Outcome::Revise))
        .unwrap();
    assert_eq!(
        rework.selected_transition.as_ref().unwrap().to.as_deref(),
        Some("build")
    );
    let second_build = waiting
        .steps
        .iter()
        .find(|s| s.step_id == "build" && s.attempt > 2)
        .unwrap();
    assert!(
        second_build
            .input
            .as_deref()
            .unwrap()
            .contains("Fix the build")
    );
    assert!(
        !second_build
            .input
            .as_deref()
            .unwrap()
            .contains("Original task:")
    );
    let first_build = waiting
        .steps
        .iter()
        .find(|s| s.step_id == "build" && s.attempt == 2)
        .unwrap();
    assert!(first_build.input.as_deref().unwrap().contains("plan"));
    assert!(
        !first_build
            .input
            .as_deref()
            .unwrap()
            .contains("Original task:")
    );
    let review = waiting
        .steps
        .iter()
        .find(|s| s.step_id == "review" && s.attempt == 3)
        .unwrap();
    assert!(review.input.as_deref().unwrap().contains("build"));
    assert!(review.input.as_deref().unwrap().contains("Original task:"));
    assert!(!review.input.as_deref().unwrap().contains("plan"));
    assert_eq!(
        runtime.directories,
        vec![waiting.worktree.as_ref().unwrap().path.clone(); 5]
    );
    let repo = fixture.repo();
    repo.recover_interrupted().unwrap();
    assert_eq!(repo.load("review").unwrap(), waiting);
    assert!(resume_human("review", Outcome::Revise, "bad", &mut runtime, &repo).is_err());
    assert_eq!(repo.load("review").unwrap(), waiting);
    // A separate process reopens the durable wait, performs startup recovery,
    // and resumes only in response to an explicit human action.
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "pipeline_workflows::human_restart_reader"])
        .env("BATON_GRAPH_RESTART", &fixture.0)
        .status()
        .unwrap();
    assert!(status.success());
    let complete = repo.load("review").unwrap();
    assert_eq!(complete.status, Status::Succeeded);
    assert_eq!(complete.worktree, waiting.worktree);
    assert_eq!(complete.steps.last().unwrap().step_id, "review"); // retained attempt vector is not graph order
    let final_input = complete
        .steps
        .iter()
        .find(|s| s.step_id == "finish")
        .unwrap()
        .input
        .as_deref()
        .unwrap();
    assert!(final_input.contains("Ship it"));
    assert!(final_input.contains("Original task:"));
    assert!(resume_human("review", Outcome::Approved, "again", &mut runtime, &repo).is_err());
}

#[test]
fn human_restart_reader() {
    let Some(path) = std::env::var_os("BATON_GRAPH_RESTART") else {
        return;
    };
    let repo = FilesystemRunRepository(path.into());
    repo.recover_interrupted().unwrap();
    assert_eq!(repo.load("review").unwrap().status, Status::WaitingHuman);
    let mut runtime = Script::new(&["Finished"]);
    let run = resume_human("review", Outcome::Approved, "Ship it", &mut runtime, &repo).unwrap();
    assert_eq!(run.status, Status::Succeeded);
    assert_eq!(runtime.directories.len(), 1);
}

#[test]
fn repeated_agent_fails_when_runtime_cannot_resume() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Revise,
        to: Some(step.id.clone()),
    }];
    config.pipelines[0].steps = vec![step];
    let mut runtime = Script::new(&[r#"{"outcome":"revise","output":"first"}"#]);
    runtime.no_session = true;
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "no-session",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::Failed);
    assert_eq!(runtime.directories.len(), 1);
    assert!(
        run.steps[1]
            .error
            .as_deref()
            .unwrap()
            .contains("does not support resuming")
    );
}

#[test]
fn review_can_repeat_rework_without_a_traversal_limit() {
    let fixture = Fixture::new();
    let mut runtime = Script::new(&[
        "plan",
        "build",
        r#"{"outcome":"revise","output":"Fix first issue"}"#,
        "fixed",
        r#"{"outcome":"revise","output":"Fix second issue"}"#,
        "another build",
        r#"{"outcome":"revise","output":"Fix third issue"}"#,
        "final build",
        APPROVED,
    ]);
    let run = start_pipeline(
        &config(),
        "draft",
        "task",
        "limit",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(run.status, Status::WaitingHuman);
    assert_eq!(runtime.directories.len(), 9);
    assert!(run.ended_at.is_none());
    let attempt = run.steps.last().unwrap();
    assert_eq!(attempt.outcome, Some(Outcome::Completed));
    assert!(attempt.error.is_none());
    fixture.repo().recover_interrupted().unwrap();
    assert_eq!(fixture.repo().load("limit").unwrap(), run);
}

#[test]
fn global_attempt_limit_counts_human_visits_across_resume_and_freezes_snapshot() {
    let fixture = Fixture::new();
    let mut cfg = config();
    let mut human = cfg.pipelines[0].steps[3].clone();
    human.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: Some("human".into()),
    }];
    cfg.pipelines[0].steps = vec![human];
    cfg.pipelines[0].max_attempts = Some(1);
    let mut runtime = Script::new(&[]);
    let waiting = start_pipeline(
        &cfg,
        "draft",
        "task",
        "global-human",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    assert_eq!(
        waiting.config_snapshot.as_ref().unwrap().pipelines[0].max_attempts,
        Some(1)
    );
    let resumed = resume_human(
        "global-human",
        Outcome::Completed,
        "again",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(resumed.status, Status::LimitExhausted);
    assert!(resumed.events.iter().any(|event| {
        event
            .message
            .as_deref()
            .is_some_and(|m| m == "Pipeline exhausted maxAttempts limit of 1")
    }));
    assert_eq!(
        resumed
            .steps
            .iter()
            .filter(|step| step.status != Status::Pending)
            .count(),
        1
    );
}

#[test]
fn legacy_managed_snapshot_without_global_limit_remains_unlimited_after_resume() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.transitions = vec![];
    config.pipelines[0].steps = vec![step];
    let mut snapshot = serde_json::to_value(&config).unwrap();
    snapshot["pipelines"][0]
        .as_object_mut()
        .unwrap()
        .remove("maxAttempts");
    let mut run: PipelineRun = serde_json::from_value(serde_json::json!({
        "id":"legacy-unlimited", "pipelineId":"draft", "task":"task", "startedAt":"2026-01-01T00:00:00Z",
        "status":"failed", "currentStep":"review", "steps":[], "configSnapshot":snapshot,
        "worktree":{"owner":"legacy-unlimited","path":"/tmp/legacy","branch":"task/legacy","baseRevision":"abc","lifecycle":"active","cleanupOutcome":"retained"},
        "events":[{"runId":"legacy-unlimited","status":"failed","occurredAt":"2026-01-01T00:00:00Z","message":"Run interrupted by server restart"}]
    })).unwrap();
    run.steps = (1..=50)
        .map(|attempt| StepRun {
            step_id: "plan".into(),
            agent_id: "writer".into(),
            status: Status::Failed,
            input: None,
            output: None,
            error: Some("interrupted".into()),
            outcome: None,
            structured_handoff: None,
            selected_transition: None,
            attempt,
            started_at: None,
            ended_at: None,
            duration_ms: None,
            model: None,
            usage: None,
            human_decision_sequence: None,
        })
        .collect();
    let repo = fixture.repo();
    let worktree = repo
        .worktree_manager()
        .unwrap()
        .allocate("legacy-unlimited")
        .unwrap();
    run.worktree = Some(worktree);
    run.status = Status::Running;
    run.current_step = Some("review".into());
    run.steps.last_mut().unwrap().status = Status::Running;
    repo.create(&run).unwrap();
    repo.recover_interrupted().unwrap();
    let tasks = FilesystemTaskRepository(fixture.0.clone());
    let resumed = baton_core::features::runs::resume_interrupted_run(
        "legacy-unlimited",
        &repo,
        &tasks,
        &ResumeFactory,
    )
    .unwrap();
    assert_ne!(
        resumed.status,
        Status::LimitExhausted,
        "{}",
        resumed
            .events
            .last()
            .and_then(|e| e.message.as_deref())
            .unwrap_or("no event")
    );
    assert_eq!(resumed.steps.len(), 51);
    assert_eq!(resumed.steps.last().unwrap().status, Status::Succeeded);
    assert_eq!(
        resumed.steps.last().unwrap().output.as_deref(),
        Some("Verified")
    );
    let persisted = repo.load("legacy-unlimited").unwrap();
    assert_eq!(persisted.steps.len(), 51);
    assert_eq!(persisted.steps.last().unwrap().status, Status::Succeeded);
    assert_eq!(
        persisted.config_snapshot.as_ref().unwrap().pipelines[0].max_attempts,
        None
    );
}

#[test]
fn per_step_attempt_limit_stops_before_the_next_runtime_call_and_persists_reason() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut step = config.pipelines[0].steps[2].clone();
    step.id = "review".into();
    step.max_attempts = Some(2);
    step.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Revise,
        to: Some("review".into()),
    }];
    config.pipelines[0].steps = vec![step];
    let mut runtime = Script::new(&[
        r#"{"outcome":"revise","output":"again"}"#,
        r#"{"outcome":"revise","output":"again"}"#,
        r#"{"outcome":"revise","output":"unexpected third call"}"#,
    ]);
    let run = start_pipeline(
        &config,
        "draft",
        "task",
        "per-step-limit",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(runtime.directories.len(), 2);
    assert_eq!(run.status, Status::LimitExhausted);
    assert!(run.events.iter().any(|event| {
        event
            .message
            .as_deref()
            .is_some_and(|message| message.contains("review") && message.contains("2"))
    }));
    assert_eq!(fixture.repo().load("per-step-limit").unwrap(), run);
}

#[test]
fn per_step_limits_are_independent_and_reset_for_each_run() {
    let fixture = Fixture::new();
    let mut config = config();
    let mut first = config.pipelines[0].steps[2].clone();
    first.id = "first".into();
    first.max_attempts = Some(1);
    first.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: Some("second".into()),
    }];
    let mut second = first.clone();
    second.id = "second".into();
    second.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: None,
    }];
    config.pipelines[0].steps = vec![first, second];
    for id in ["independent-steps-one", "independent-steps-two"] {
        let mut runtime = Script::new(&[
            r#"{"outcome":"completed","output":"first complete"}"#,
            "second complete",
        ]);
        let run =
            start_pipeline(&config, "draft", "task", id, &mut runtime, &fixture.repo()).unwrap();
        assert_eq!(run.status, Status::Succeeded);
        assert_eq!(runtime.directories.len(), 2);
        assert_eq!(
            run.steps
                .iter()
                .filter(|step| step.step_id == "first")
                .count(),
            1
        );
        assert_eq!(
            run.steps
                .iter()
                .filter(|step| step.step_id == "second")
                .count(),
            1
        );
        assert_eq!(fixture.repo().load(id).unwrap(), run);
    }
}

#[test]
fn human_pause_and_resume_retain_the_step_attempt_count() {
    let fixture = Fixture::new();
    let mut cfg = config();
    let mut human = cfg.pipelines[0].steps[3].clone();
    human.max_attempts = Some(1);
    human.transitions = vec![baton_core::domain::project::Transition {
        outcome: Outcome::Completed,
        to: Some("human".into()),
    }];
    cfg.pipelines[0].steps = vec![human];
    let mut runtime = Script::new(&[]);
    let waiting = start_pipeline(
        &cfg,
        "draft",
        "task",
        "human-limit",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(waiting.status, Status::WaitingHuman);
    let resumed = resume_human(
        "human-limit",
        Outcome::Completed,
        "continue",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    assert_eq!(resumed.status, Status::LimitExhausted);
    assert_eq!(
        resumed
            .steps
            .iter()
            .filter(|step| step.step_id == "human" && step.status != Status::Pending)
            .count(),
        1
    );
    assert!(resumed.events.iter().any(|event| {
        event
            .message
            .as_deref()
            .is_some_and(|message| message.contains("human") && message.contains("1"))
    }));
}

#[test]
fn unknown_outcomes_and_unconfigured_routes_fail_without_advancing() {
    for (id, output) in [
        ("unknown", r#"{"outcome":"merge_now","output":"bad"}"#),
        ("missing", r#"{"outcome":"blocked","output":"help"}"#),
        (
            "destination",
            r#"{"outcome":"completed","output":"bad","to":"finish"}"#,
        ),
    ] {
        let fixture = Fixture::new();
        let mut runtime = Script::new(&["plan", "build", output, output, output]);
        let run = start_pipeline(
            &config(),
            "draft",
            "task",
            id,
            &mut runtime,
            &fixture.repo(),
        )
        .unwrap();
        assert_eq!(run.status, Status::Failed, "case {id}");
        assert_eq!(runtime.directories.len(), 5);
        assert_eq!(run.steps[2].status, Status::Failed);
        assert!(run.steps[2].error.is_some());
        assert_eq!(fixture.repo().load(id).unwrap(), run);
    }
}

#[test]
fn invalid_graphs_are_rejected_before_allocating_a_worktree() {
    for change in ["target", "duplicate", "human"] {
        let fixture = Fixture::new();
        let mut cfg = config();
        let review = &mut cfg.pipelines[0].steps[2];
        match change {
            "target" => review.transitions[0].to = Some("missing".into()),
            "duplicate" => review.transitions.push(review.transitions[0].clone()),
            "human" => cfg.pipelines[0].steps[3].transitions[0].outcome = Outcome::Revise,
            _ => unreachable!(),
        }
        assert!(
            start_pipeline(
                &cfg,
                "draft",
                "task",
                "invalid",
                &mut Script::default(),
                &fixture.repo()
            )
            .is_err()
        );
        assert!(fixture.repo().list().unwrap().is_empty());
    }
}

#[test]
fn rejection_is_terminal_and_wait_cannot_resume_in_a_different_worktree() {
    let fixture = Fixture::new();
    let mut cfg = config();
    for transition in &mut cfg.pipelines[0].steps[3].transitions {
        if transition.outcome == Outcome::Failed {
            transition.outcome = Outcome::Rejected;
        }
    }
    let mut runtime = Script::new(&["plan", "build", APPROVED]);
    let waiting = start_pipeline(
        &cfg,
        "draft",
        "task",
        "reject",
        &mut runtime,
        &fixture.repo(),
    )
    .unwrap();
    let repo = fixture.repo();
    let mut tampered = waiting.clone();
    tampered.worktree.as_mut().unwrap().path = fixture.0.clone();
    repo.save(&tampered).unwrap();
    assert!(resume_human("reject", Outcome::Approved, "ok", &mut runtime, &repo).is_err());
    assert_eq!(runtime.directories.len(), 3);
    repo.save(&waiting).unwrap();
    let rejected = resume_human(
        "reject",
        Outcome::Rejected,
        "Needs manual work",
        &mut runtime,
        &repo,
    )
    .unwrap();
    assert_eq!(rejected.status, Status::Failed);
    assert_eq!(rejected.steps[3].outcome, Some(Outcome::Rejected));
    assert_eq!(runtime.directories.len(), 3);
}

#[tokio::test]
async fn human_action_api_exposes_graph_history_and_explicit_abort() {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;
    let fixture = Fixture::new();
    let mut cfg = config();
    let mut human = cfg.pipelines[0].steps[3].clone();
    human
        .transitions
        .retain(|t| t.outcome != Outcome::Completed);
    for t in &mut human.transitions {
        t.to = None;
    }
    cfg.pipelines[0].steps = vec![human];
    for id in ["approve", "abort"] {
        let run = start_pipeline(
            &cfg,
            "draft",
            "task",
            id,
            &mut Script::default(),
            &fixture.repo(),
        )
        .unwrap();
        assert_eq!(run.status, Status::WaitingHuman);
    }
    let app = baton_server::router(baton_server::AppState::new(fixture.0.clone()));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/runs/approve")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let json: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(json["currentStep"], "human");
    assert_eq!(json["status"], "waitingHuman");
    assert_eq!(json["steps"][0]["input"], "task");
    assert_eq!(
        json["configSnapshot"]["pipelines"][0]["steps"][0]["type"],
        "human"
    );
    for (outcome, status) in [
        ("completed", StatusCode::BAD_REQUEST),
        ("revise", StatusCode::BAD_REQUEST),
        ("approved", StatusCode::OK),
        ("approved", StatusCode::CONFLICT),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/runs/approve/actions")
                    .header("content-type", "application/json")
                    .body(Body::from(format!(
                        r#"{{"outcome":"{outcome}","response":"User decision"}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    assert_eq!(
        fixture.repo().load("approve").unwrap().status,
        Status::Succeeded
    );
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/runs/abort/cancel")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let aborted = fixture.repo().load("abort").unwrap();
    assert_eq!(aborted.status, Status::Cancelled);
    assert!(aborted.worktree.unwrap().path.exists());
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/runs/abort/actions")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"outcome":"approved"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
}
