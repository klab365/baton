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

/// Sanitized runtime observation independent of the bounded activity trace.
#[derive(Debug, Clone)]
pub enum RuntimeObservation {
    Trace(RunTraceEntry),
    Usage(Box<crate::domain::pipeline::ModelUsage>),
}

/// Executes one pipeline agent step. Implementations may expose the optional
/// pipeline outcome control tool when `allowed_outcomes` is non-empty.
pub trait AgentRuntime: Send {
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
pub trait AgentRuntimeFactory: Send + Sync {
    fn create(
        &self,
        config: &ProjectConfig,
        pipeline_id: &str,
    ) -> Result<Box<dyn AgentRuntime>, String>;
}
