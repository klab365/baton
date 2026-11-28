use baton_core::{domain::project::Agent, ports::runtime::AgentRuntime};
/// Deterministic spike adapter: records calls and prefixes each input with the agent ID.
#[derive(Default)]
pub struct FakeRuntime {
    pub calls: Vec<(String, String)>,
    pub directories: Vec<std::path::PathBuf>,
    pub fail_agent: Option<String>,
    pub decision: Option<baton_core::ports::runtime::AgentDecision>,
    pub structured_handoff_required: bool,
    pub usage: Option<baton_core::domain::pipeline::ModelUsage>,
}
impl AgentRuntime for FakeRuntime {
    fn set_run_id(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_history_required(&mut self, _: bool) {}
    fn set_structured_handoff_required(&mut self, required: bool) {
        self.structured_handoff_required = required;
    }
    fn execute_shell(
        &mut self,
        _: &std::path::Path,
        _: &str,
        _: u32,
        _: &dyn Fn() -> bool,
    ) -> Result<baton_core::domain::work::CheckResult, String> {
        Err("Shell execution is not configured".into())
    }
    fn list_models(&mut self) -> Result<Vec<baton_core::domain::runtime::RuntimeModel>, String> {
        Err("This runtime does not expose model discovery".into())
    }
    fn execute_cancellable(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        if cancelled() {
            return Err("Run cancelled".into());
        }
        self.execute(directory, agent, input)
    }
    fn execute_pipeline_step(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        _: &[baton_core::domain::project::Outcome],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        self.execute_cancellable(directory, agent, input, cancelled)
    }
    fn execute_pipeline_step_observed(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        outcomes: &[baton_core::domain::project::Outcome],
        cancelled: &dyn Fn() -> bool,
        _: &mut dyn FnMut(baton_core::domain::pipeline::RunTraceEntry) -> Result<(), String>,
    ) -> Result<String, String> {
        self.execute_pipeline_step(directory, agent, input, outcomes, cancelled)
    }
    fn execute_pipeline_step_observing(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        outcomes: &[baton_core::domain::project::Outcome],
        cancelled: &dyn Fn() -> bool,
        observer: &mut dyn FnMut(
            baton_core::ports::runtime::RuntimeObservation,
        ) -> Result<(), String>,
    ) -> Result<String, String> {
        if let Some(usage) = self.usage.clone() {
            observer(baton_core::ports::runtime::RuntimeObservation::Usage(
                Box::new(usage),
            ))?;
        }
        let mut trace_observer =
            |entry| observer(baton_core::ports::runtime::RuntimeObservation::Trace(entry));
        self.execute_pipeline_step_observed(
            directory,
            agent,
            input,
            outcomes,
            cancelled,
            &mut trace_observer,
        )
    }
    fn take_decision(&mut self) -> Option<baton_core::ports::runtime::AgentDecision> {
        self.decision.take()
    }
    fn take_events(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn take_usage(&mut self) -> Option<baton_core::domain::pipeline::ModelUsage> {
        self.usage.take()
    }
    fn take_trace(&mut self) -> Vec<baton_core::domain::pipeline::RunTraceEntry> {
        Vec::new()
    }
    fn supports_session_resumption(&self, _agent: &Agent) -> bool {
        false
    }

    fn execute(
        &mut self,
        _directory: &std::path::Path,
        agent: &Agent,
        input: &str,
    ) -> Result<String, String> {
        self.directories.push(_directory.to_path_buf());
        self.calls.push((agent.id.clone(), input.into()));
        if self.fail_agent.as_deref() == Some(&agent.id) {
            return Err("Simulated agent failure".into());
        }
        let output = format!("{}: {input}", agent.id);
        self.decision = if self.structured_handoff_required {
            Some(baton_core::ports::runtime::AgentDecision {
                loop_complete: true,
                outcome: baton_core::domain::project::Outcome::Completed,
                summary: output.clone(),
                structured_handoff: Some(
                    serde_json::from_value(serde_json::json!({
                        "version": 1,
                        "summary": output,
                    }))
                    .map_err(|error| error.to_string())?,
                ),
            })
        } else {
            None
        };
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_explicit_usage_through_typed_observer_before_completion() {
        let mut runtime = FakeRuntime {
            usage: Some(
                serde_json::from_value(serde_json::json!({
                    "inputTokens": 7, "outputTokens": 2, "coverage": "partial"
                }))
                .unwrap(),
            ),
            ..Default::default()
        };
        let agent: Agent = serde_json::from_value(serde_json::json!({
            "id":"writer", "instructions":"", "provider":"fake", "model":"fake/model", "skillIds":[], "allowedTools":[]
        })).unwrap();
        let mut events = Vec::new();
        runtime
            .execute_pipeline_step_observing(
                std::path::Path::new("."),
                &agent,
                "prompt",
                &[],
                &|| false,
                &mut |event| {
                    events.push(event);
                    Ok(())
                },
            )
            .unwrap();
        assert!(matches!(
            events.first(),
            Some(baton_core::ports::runtime::RuntimeObservation::Usage(usage))
                if usage.input_tokens == Some(7)
        ));
    }

    #[test]
    fn take_usage_returns_only_explicitly_supplied_usage_once() {
        let mut runtime = FakeRuntime::default();
        assert_eq!(runtime.take_usage(), None);
        runtime.usage = Some(baton_core::domain::pipeline::ModelUsage {
            input_tokens: Some(7),
            output_tokens: Some(2),
            cache_read_tokens: None,
            cache_write_tokens: None,
            estimated_cost: None,
            price_source: None,
            price_checked_at: None,
            currency: None,
            price_unit: None,
            coverage: Some("partial".into()),
            price_snapshot: None,
            input_price: None,
            output_price: None,
            cache_read_price: None,
            cache_write_price: None,
        });
        assert_eq!(runtime.take_usage().unwrap().input_tokens, Some(7));
        assert_eq!(runtime.take_usage(), None);
    }
}
