use baton_core::{
    domain::{pipeline::ModelUsage, project::Agent, project::Outcome},
    ports::runtime::{
        AgentDecision, AgentRuntime, RuntimeError, RuntimeObservation, TurnReport, TurnRequest,
        TurnResult,
    },
};

/// Deterministic spike adapter: records calls and prefixes each input with the agent ID.
#[derive(Default)]
pub struct FakeRuntime {
    pub calls: Vec<(String, String)>,
    pub directories: Vec<std::path::PathBuf>,
    pub fail_agent: Option<String>,
    pub structured_handoff_required: bool,
    /// Reported by the next turn only.
    pub usage: Option<ModelUsage>,
}
impl AgentRuntime for FakeRuntime {
    fn run_turn(
        &mut self,
        request: TurnRequest<'_>,
        cancelled: &dyn Fn() -> bool,
        observer: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
    ) -> Result<TurnResult, RuntimeError> {
        if cancelled() {
            return Err(RuntimeError::Cancelled);
        }
        let usage = self.usage.take();
        if let Some(usage) = usage.clone() {
            observer(RuntimeObservation::Usage(Box::new(usage))).map_err(RuntimeError::Failed)?;
        }
        let id = &request.agent.id;
        self.directories.push(request.worktree.to_path_buf());
        self.calls.push((id.clone(), request.prompt.into()));
        if self.fail_agent.as_ref() == Some(id) {
            return Err(RuntimeError::Failed("Simulated agent failure".into()));
        }
        let output = format!("{id}: {}", request.prompt);
        let report = if self.structured_handoff_required {
            let handoff = serde_json::json!({"version": 1, "summary": output});
            TurnReport::Reported(AgentDecision {
                loop_complete: true,
                outcome: Outcome::Completed,
                summary: output.clone(),
                structured_handoff: Some(
                    serde_json::from_value(handoff)
                        .map_err(|error| RuntimeError::Failed(error.to_string()))?,
                ),
            })
        } else {
            TurnReport::Missing
        };
        Ok(TurnResult {
            output,
            report,
            usage,
        })
    }
    fn set_run_id(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_structured_handoff_required(&mut self, required: bool) {
        self.structured_handoff_required = required;
    }
    fn supports_session_resumption(&self, _agent: &Agent) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use baton_core::ports::runtime::TurnSession;

    #[test]
    fn reports_explicit_usage_once_through_observer_and_result() {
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
        let mut turn = || {
            runtime
                .run_turn(
                    TurnRequest {
                        worktree: std::path::Path::new("."),
                        agent: &agent,
                        prompt: "prompt",
                        allowed_outcomes: &[],
                        session: TurnSession::ResumeIfAvailable,
                    },
                    &|| false,
                    &mut |event| {
                        events.push(event);
                        Ok(())
                    },
                )
                .unwrap()
        };
        assert_eq!(turn().usage.unwrap().input_tokens, Some(7));
        assert_eq!(turn().usage, None);
        assert!(matches!(
            events.as_slice(),
            [RuntimeObservation::Usage(usage)] if usage.input_tokens == Some(7)
        ));
    }
}
