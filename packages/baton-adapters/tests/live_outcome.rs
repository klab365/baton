use baton_adapters::{
    repositories::yaml_project_config::YamlProjectConfigRepository, runtime::ConfiguredRuntime,
    storage::project_directory,
};
use baton_core::{
    domain::project::{ConfigState, Outcome},
    ports::{
        project_config::ProjectConfigRepository,
        runtime::{AgentRuntime, TurnReport, TurnRequest, TurnSession},
    },
};
use std::path::PathBuf;

#[test]
#[ignore = "requires BATON_LIVE_PROJECT with an authenticated provider; incurs model costs"]
fn missing_outcome_is_reported_to_the_caller() {
    let project =
        PathBuf::from(std::env::var_os("BATON_LIVE_PROJECT").expect("set BATON_LIVE_PROJECT"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let ConfigState::Ready(snapshot) = runtime
        .block_on(YamlProjectConfigRepository::new(project.clone()).load())
        .unwrap()
    else {
        panic!("project configuration is unavailable")
    };
    let config = snapshot.config;
    let mut agent = config.agents.first().unwrap().clone();
    agent.skill_ids.clear();
    agent.allowed_tools = Some(vec!["report_outcome".into()]);
    agent.instructions = "For this test, answer your first request with the word READY without calling any tools. On a follow-up request, follow its instructions.".into();
    let mut runtime = ConfiguredRuntime::new(project_directory(&project).unwrap(), vec![]);
    let dir = tempfile::tempdir().unwrap();
    let turn = runtime
        .run_turn(
            TurnRequest {
                worktree: dir.path(),
                agent: &agent,
                prompt: "Answer READY first, without using tools.",
                allowed_outcomes: &[Outcome::Completed],
                session: TurnSession::ResumeIfAvailable,
            },
            &|| false,
            &mut |_| Ok(()),
        )
        .expect("provider call failed");
    // Requesting the missing report again is the pipeline engine's job, not the runtime's.
    assert!(matches!(turn.report, TurnReport::Missing));
}
