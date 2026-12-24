use crate::domain::{
    pipeline::RunTraceEntry,
    project::{Agent, Outcome, ProjectConfig},
    runtime::RuntimeModel,
};

/// Maximum size for a runtime prompt, response, or pipeline handoff.
pub const MAX_HANDOFF_BYTES: usize = 16 * 1024;

/// A branching pipeline decision reported separately from an agent's prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDecision {
    pub loop_complete: bool,
    pub outcome: Outcome,
    pub summary: String,
    pub structured_handoff: Option<crate::domain::pipeline::StructuredHandoff>,
}

impl AgentDecision {
    /// Parses and validates the runtime-independent `report_outcome` payload.
    pub fn from_report(
        value: serde_json::Value,
        allowed_outcomes: &[Outcome],
    ) -> Result<Self, String> {
        #[derive(serde::Deserialize)]
        struct Report {
            loop_complete: bool,
            outcome: Outcome,
            summary: String,
            blocker_reason: Option<String>,
            human_action: Option<String>,
            #[serde(alias = "structuredHandoff")]
            structured_handoff: Option<serde_json::Value>,
        }

        let report: Report = serde_json::from_value(value)
            .map_err(|error| format!("Invalid report_outcome payload: {error}"))?;
        let outcome_allowed = if allowed_outcomes.is_empty() {
            report.outcome == Outcome::Completed
        } else {
            allowed_outcomes.contains(&report.outcome)
        };
        if !outcome_allowed {
            return Err("Outcome is not configured for this pipeline step".into());
        }

        let mut summary = report.summary.trim().to_owned();
        if summary.is_empty() {
            return Err("Summary must not be empty".into());
        }
        if report.outcome == Outcome::Blocked {
            let reason = report.blocker_reason.as_deref().unwrap_or_default().trim();
            if reason.is_empty() {
                return Err("Blocked outcomes require a blocker reason".into());
            }
            summary.push_str(&format!("\n\nBlocker: {reason}"));
            if let Some(action) = report.human_action.as_deref().map(str::trim)
                && !action.is_empty()
            {
                summary.push_str(&format!("\nHuman action needed: {action}"));
            }
        }
        if summary.len() > MAX_HANDOFF_BYTES {
            return Err(format!(
                "Summary must contain 1 to {MAX_HANDOFF_BYTES} bytes"
            ));
        }
        let structured_handoff = report
            .structured_handoff
            .map(|value| {
                crate::domain::pipeline::StructuredHandoff::parse(
                    &serde_json::to_vec(&value).map_err(|error| error.to_string())?,
                )
            })
            .transpose()?;

        let decision = Self {
            loop_complete: report.loop_complete,
            outcome: report.outcome,
            summary,
            structured_handoff,
        };
        decision.validate(allowed_outcomes)?;
        Ok(decision)
    }

    pub fn validate(&self, allowed_outcomes: &[Outcome]) -> Result<(), String> {
        let outcome_allowed = if allowed_outcomes.is_empty() {
            self.outcome == Outcome::Completed
        } else {
            allowed_outcomes.contains(&self.outcome)
        };
        if !outcome_allowed {
            return Err("Agent reported an outcome not allowed by this pipeline step".into());
        }
        if self.summary.trim().is_empty() {
            return Err("Pipeline outcome summary must not be empty".into());
        }
        if self.summary.len() > MAX_HANDOFF_BYTES {
            return Err("Pipeline outcome summary exceeds 16384 bytes".into());
        }
        if let Some(handoff) = &self.structured_handoff {
            handoff.validate()?;
        }
        Ok(())
    }
}

pub fn outcome_name(outcome: &Outcome) -> String {
    serde_json::to_value(outcome)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub fn report_outcome_description(allowed_outcomes: &[Outcome]) -> String {
    let allowed = if allowed_outcomes.is_empty() {
        "completed".to_owned()
    } else {
        allowed_outcomes
            .iter()
            .map(outcome_name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "Use this control tool to report each agent turn. Set loop_complete=false to continue the same step and true only when finished. Allowed outcomes: {allowed}. For blocked outcomes, include a blocker_reason; human_action is optional. Include the complete handoff in summary. The version-1 structured_handoff requires a nonblank summary and may include findings (stable unique ID, open/resolved/accepted status, nonblank description), verification evidence (description and result), and nextAction. Maximum 128 findings and 16384 JSON bytes. Agent verification is an assertion, not independently verified."
    )
}

#[cfg(test)]
mod report_outcome_tests {
    use super::{AgentDecision, report_outcome_description};
    use crate::domain::project::Outcome;
    use serde_json::json;

    #[test]
    fn report_parsing_applies_blocker_details_and_validates_allowed_outcomes() {
        let decision = AgentDecision::from_report(
            json!({
                "loop_complete": true,
                "outcome": "blocked",
                "summary": " Waiting ",
                "blocker_reason": " missing access ",
                "human_action": " grant access ",
                "structured_handoff": {"version": 1, "summary": "Waiting"}
            }),
            &[Outcome::Blocked],
        )
        .unwrap();
        assert_eq!(
            decision.summary,
            "Waiting\n\nBlocker: missing access\nHuman action needed: grant access"
        );
        assert!(
            AgentDecision::from_report(
                json!({"loop_complete": true, "outcome": "revise", "summary": "Ready"}),
                &[Outcome::Completed]
            )
            .is_err()
        );
    }

    #[test]
    fn empty_outcomes_allow_only_completed_and_shared_description_is_stable() {
        let report = json!({"loop_complete": true, "outcome": "completed", "summary": "Ready"});
        assert_eq!(
            AgentDecision::from_report(report, &[]).unwrap().outcome,
            Outcome::Completed
        );
        assert!(
            AgentDecision::from_report(
                json!({"loop_complete": true, "outcome": "revise", "summary": "Ready"}),
                &[]
            )
            .is_err()
        );
        assert_eq!(
            report_outcome_description(&[]),
            report_outcome_description(&[Outcome::Completed])
        );
    }

    #[test]
    fn report_parser_rejects_invalid_handoffs_and_blank_blockers() {
        assert!(AgentDecision::from_report(
            json!({"loop_complete": true, "outcome": "completed", "summary": "Ready", "structured_handoff": {"version": 2, "summary": "Bad"}}),
            &[Outcome::Completed]
        )
        .is_err());
        assert!(AgentDecision::from_report(
            json!({"loop_complete": true, "outcome": "blocked", "summary": "Waiting", "blocker_reason": " "}),
            &[Outcome::Blocked]
        )
        .is_err());
    }
}

/// Sanitized runtime observation independent of the bounded activity trace.
#[derive(Debug, Clone)]
pub enum RuntimeObservation {
    Trace(RunTraceEntry),
    Usage(Box<crate::domain::pipeline::ModelUsage>),
}

/// The current managed runtimes scope conversations to a Baton run and agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnSession {
    ResumeIfAvailable,
    ResumeRequired,
}

pub struct TurnRequest<'a> {
    pub worktree: &'a std::path::Path,
    pub agent: &'a Agent,
    pub prompt: &'a str,
    pub allowed_outcomes: &'a [Outcome],
    pub session: TurnSession,
}

#[derive(Debug)]
pub enum TurnReport {
    Reported(AgentDecision),
    Missing,
    Invalid(String),
}

#[derive(Debug)]
pub struct TurnResult {
    pub output: String,
    pub report: TurnReport,
    pub usage: Option<crate::domain::pipeline::ModelUsage>,
}

#[derive(Debug)]
pub enum RuntimeError {
    Cancelled,
    SessionUnavailable,
    Failed(String),
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("Run cancelled"),
            Self::SessionUnavailable => {
                formatter.write_str("Runtime does not support resuming this agent's session")
            }
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for RuntimeError {}

/// Executes one pipeline agent step. Interactive runtimes expose Baton’s
/// outcome control tool; deterministic runtimes may synthesize the decision.
/// The core validates all submitted decisions before applying transitions.
pub trait AgentRuntime: Send {
    /// Executes one turn. The caller owns iteration, validation and transitions.
    /// Existing runtimes use this bridge until they implement the turn contract directly.
    fn run_turn(
        &mut self,
        request: TurnRequest<'_>,
        cancelled: &dyn Fn() -> bool,
        observer: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
    ) -> Result<TurnResult, RuntimeError> {
        if cancelled() {
            return Err(RuntimeError::Cancelled);
        }
        let history_required = request.session == TurnSession::ResumeRequired;
        if history_required && !self.supports_session_resumption(request.agent) {
            return Err(RuntimeError::SessionUnavailable);
        }
        self.set_history_required(history_required);
        let output = self
            .execute_pipeline_step_observing(
                request.worktree,
                request.agent,
                request.prompt,
                request.allowed_outcomes,
                cancelled,
                observer,
            )
            .map_err(|error| {
                if cancelled() {
                    RuntimeError::Cancelled
                } else {
                    RuntimeError::Failed(error)
                }
            })?;
        let report = match (self.take_report_error(), self.take_decision()) {
            (Some(error), _) => TurnReport::Invalid(error),
            (None, Some(decision)) => TurnReport::Reported(decision),
            (None, None) => TurnReport::Missing,
        };
        Ok(TurnResult {
            output,
            report,
            usage: self.take_usage(),
        })
    }

    /// Whether this runtime can resume this agent's conversation within a run.
    /// Implementations must report support explicitly; unsupported runtimes must
    /// not be treated as having retained conversation history.
    fn supports_session_resumption(&self, agent: &Agent) -> bool;

    /// Scope persisted runtime state to a single Baton run.
    fn set_run_id(&mut self, run_id: &str) -> Result<(), String>;

    /// Whether this agent previously completed an attempt in this run.
    fn set_history_required(&mut self, required: bool);

    /// Whether the active pipeline step must return a structured handoff.
    fn set_structured_handoff_required(&mut self, _required: bool) {}

    /// Supplies persisted handoff reports for bounded, on-demand retrieval by managed tools.
    fn set_structured_handoff_history(
        &mut self,
        _history: Vec<crate::domain::pipeline::StructuredHandoffAttempt>,
    ) {
    }

    fn execute_shell(
        &mut self,
        _directory: &std::path::Path,
        _command: &str,
        _timeout_seconds: u32,
        _cancelled: &dyn Fn() -> bool,
    ) -> Result<crate::domain::work::CheckResult, String>;

    /// Lists models exposed by this explicitly selected runtime without reading credentials.
    fn list_models(&mut self) -> Result<Vec<RuntimeModel>, String>;

    fn execute_cancellable(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String>;

    /// Executes a pipeline step with the outcomes its transitions allow.
    fn execute_pipeline_step(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        _allowed_outcomes: &[Outcome],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String>;

    /// Executes a step while forwarding bounded, sanitized activity as it is observed.
    fn execute_pipeline_step_observed(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        allowed_outcomes: &[Outcome],
        cancelled: &dyn Fn() -> bool,
        _observer: &mut dyn FnMut(RunTraceEntry) -> Result<(), String>,
    ) -> Result<String, String>;

    /// Executes a step and forwards typed usage independently from activity traces.
    /// Legacy runtimes inherit the trace-only behavior and report final usage on completion.
    fn execute_pipeline_step_observing(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
        allowed_outcomes: &[Outcome],
        cancelled: &dyn Fn() -> bool,
        observer: &mut dyn FnMut(RuntimeObservation) -> Result<(), String>,
    ) -> Result<String, String> {
        let mut trace_observer = |entry| observer(RuntimeObservation::Trace(entry));
        self.execute_pipeline_step_observed(
            directory,
            agent,
            input,
            allowed_outcomes,
            cancelled,
            &mut trace_observer,
        )
    }

    /// Takes the structured decision reported by the last pipeline step, if any.
    fn take_decision(&mut self) -> Option<AgentDecision>;

    /// Takes the Baton validator's error for the last submitted report, if any.
    fn take_report_error(&mut self) -> Option<String> {
        None
    }

    /// Sanitized metadata only; never raw runtime diagnostics or authentication data.
    fn take_events(&mut self) -> Vec<String>;

    /// Provider-reported usage from the most recent pipeline attempt, when available.
    /// Implementations must return `None` rather than fabricated zeroes when unsupported.
    fn take_usage(&mut self) -> Option<crate::domain::pipeline::ModelUsage> {
        None
    }

    /// Complete sanitized transcript captured by the runtime, including messages
    /// and tool activity where the runtime exposes it.
    fn take_trace(&mut self) -> Vec<RunTraceEntry>;

    /// Executes in the isolated task worktree. Implementations must not change
    /// global process state such as the current working directory.
    fn execute(
        &mut self,
        directory: &std::path::Path,
        agent: &Agent,
        input: &str,
    ) -> Result<String, String>;
}

/// Constructs an agent runtime for a snapshotted pipeline configuration.
#[async_trait::async_trait]
pub trait AgentRuntimeFactory: Send + Sync {
    async fn list_pi_models(&self) -> Result<Vec<RuntimeModel>, String> {
        Err("Pi model discovery is not available".into())
    }

    fn create(
        &self,
        config: &ProjectConfig,
        pipeline_id: &str,
    ) -> Result<Box<dyn AgentRuntime>, String>;
}
