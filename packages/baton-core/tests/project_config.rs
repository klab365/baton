use baton_core::domain::project::{ProjectConfig, parse_config};

fn example() -> serde_json::Value {
    serde_json::json!({
        "schemaVersion": 7,
        "agents":[{"id":"writer", "instructions":"Write clearly", "provider":"pi", "model":"openai/gpt-4.1", "skillIds":["style"]}],
        "pipelines":[{"id":"draft", "steps":[
            {"id":"plan", "name":"Plan", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"build"}]},
            {"id":"build", "name":"Build", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":"review"}]},
            {"id":"review", "name":"Review", "type":"agent", "agentId":"writer", "transitions":[{"outcome":"completed", "to":null}]}
        ]}]
    })
}

#[test]
fn agent_thinking_level_is_optional_and_round_trips() {
    let mut value = example();
    value["agents"][0]["thinkingLevel"] = serde_json::json!("high");
    let config = parse_config(&value.to_string()).unwrap();
    let saved = serde_json::to_value(config).unwrap();
    assert_eq!(saved["agents"][0]["thinkingLevel"], "high");
    assert!(parse_config(&example().to_string()).is_ok());
    value["agents"][0]["thinkingLevel"] = serde_json::json!("unlimited");
    assert!(parse_config(&value.to_string()).is_err());
}

#[test]
fn demo_factory_pipeline_requires_human_approval_before_commit() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/demo/.baton/pipelines/software-factory.yml");
    let source = std::fs::read_to_string(path).unwrap();
    let pipeline: baton_core::domain::project::Pipeline = serde_yaml_ng::from_str(&source).unwrap();
    let commit = pipeline
        .steps
        .iter()
        .find(|step| step.id == "commit")
        .unwrap();
    assert_eq!(commit.agent_id(), "factory-committer");
    assert!(commit.transitions.iter().any(|transition| {
        transition.outcome == baton_core::domain::project::Outcome::Completed
            && transition.to.is_none()
    }));
    let approval = pipeline
        .steps
        .iter()
        .find(|step| step.id == "approval")
        .unwrap();
    assert!(approval.is_human());
    assert!(approval.transitions.iter().any(|transition| {
        transition.outcome == baton_core::domain::project::Outcome::Approved
            && transition.to.as_deref() == Some("commit")
    }));
    let review = pipeline
        .steps
        .iter()
        .find(|step| step.id == "review")
        .unwrap();
    assert!(review.transitions.iter().any(|transition| {
        transition.outcome == baton_core::domain::project::Outcome::Completed
            && transition.to.as_deref() == Some("approval")
    }));
    assert!(review.transitions.iter().any(|transition| {
        transition.outcome == baton_core::domain::project::Outcome::Revise
            && transition.to.as_deref() == Some("build")
    }));
}

#[test]
fn roundtrip_preserves_pipeline_step_order_and_configuration() {
    let config = parse_config(&example().to_string()).unwrap();
    assert_eq!(
        parse_config(&serde_json::to_string(&config).unwrap()).unwrap(),
        config
    );
    assert_eq!(config.pipelines[0].steps[2].id, "review");
}

#[test]
fn step_prompt_is_optional() {
    let config: ProjectConfig = serde_json::from_value(serde_json::json!({
        "schemaVersion": 7,
        "agents": [{"id":"writer", "instructions":"Write clearly", "skillIds":[]}],
        "pipelines": [{"id":"draft", "steps":[{"id":"write", "name":"Write", "type":"agent", "agentId":"writer"}]}]
    })).unwrap();
    assert_eq!(config.agents[0].instructions, "Write clearly");
    let saved = serde_json::to_value(config).unwrap();
    assert_eq!(saved["agents"][0]["instructions"], "Write clearly");
    assert_eq!(saved["pipelines"][0]["steps"][0]["prompt"], "");
}

#[test]
fn outcomes_are_restricted_by_step_type() {
    let mut value = example();
    value["pipelines"][0]["steps"][0]["transitions"] =
        serde_json::json!([{"outcome":"revise", "to":"plan"}]);
    assert!(parse_config(&value.to_string()).is_ok());

    value["pipelines"][0]["steps"][0]["transitions"] =
        serde_json::json!([{"outcome":"approved", "to":null}]);
    assert!(
        parse_config(&value.to_string())
            .unwrap_err()
            .contains("outcome is not valid for this step type")
    );

    value["pipelines"][0]["steps"][0]["type"] = serde_json::json!("human");
    value["pipelines"][0]["steps"][0]
        .as_object_mut()
        .unwrap()
        .remove("agentId");
    value["pipelines"][0]["steps"][0]["transitions"] = serde_json::json!([
        {"outcome":"approved", "to":null},
        {"outcome":"responded", "to":null},
        {"outcome":"rejected", "to":null}
    ]);
    assert!(parse_config(&value.to_string()).is_ok());
}

#[test]
fn actionable_validation_failures() {
    for (pointer, replacement, message) in [
        (
            "/pipelines/0/steps/0/id",
            serde_json::json!("bad id"),
            "invalid ID",
        ),
        (
            "/pipelines/0/steps/0/name",
            serde_json::json!(" "),
            "name must not be empty",
        ),
        (
            "/pipelines/0/steps/0/transitions",
            serde_json::json!([]),
            "at least one transition is required",
        ),
        (
            "/agents/0/model",
            serde_json::json!(" /gpt"),
            "invalid provider or model",
        ),
        (
            "/agents/0/skillIds",
            serde_json::json!(["bad id"]),
            "skillIds: invalid ID",
        ),
        (
            "/pipelines/0/steps/0/agentId",
            serde_json::json!("missing"),
            "agentId: unknown reference",
        ),
        (
            "/agents/0/instructions",
            serde_json::json!(" "),
            "agent.instructions must not be empty",
        ),
        (
            "/pipelines/0/steps/1/id",
            serde_json::json!("plan"),
            "duplicate ID",
        ),
        (
            "/pipelines/0/steps",
            serde_json::json!([]),
            "at least one step",
        ),
        (
            "/schemaVersion",
            serde_json::json!(99),
            "Unsupported schemaVersion",
        ),
        (
            "/schemaVersion",
            serde_json::json!(5),
            "Unsupported schemaVersion",
        ),
    ] {
        let mut value = example();
        *value.pointer_mut(pointer).unwrap() = replacement;
        let error = parse_config(&value.to_string()).unwrap_err();
        assert!(error.contains(message), "{error}");
    }
    for collection in ["agents", "pipelines"] {
        let mut value = example();
        let items = value[collection].as_array_mut().unwrap();
        items.push(items[0].clone());
        assert!(
            parse_config(&value.to_string())
                .unwrap_err()
                .contains("duplicate ID")
        );
    }
    let mut value = example();
    value["pipelines"][0]["steps"][0]["apiKey"] = serde_json::json!("not allowed");
    assert!(
        parse_config(&value.to_string())
            .unwrap_err()
            .contains("apiKey")
    );
}
