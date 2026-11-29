use baton_core::{
    domain::project::Outcome,
    ports::runtime::{AgentDecision, outcome_name, report_outcome_description},
};
use rig::tool::{Tool, ToolContext, ToolExecutionError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

#[derive(Deserialize, JsonSchema, Serialize)]
pub(crate) struct ReportOutcomeArgs {
    loop_complete: bool,
    outcome: String,
    summary: String,
    /// For blocked outcomes, explain why work cannot continue; otherwise omit it or use an empty string.
    #[serde(default)]
    blocker_reason: String,
    /// Optional actionable human request for blocked outcomes; otherwise use an empty string.
    #[serde(default)]
    human_action: String,
    /// Optional versioned structured handoff; summary remains the legacy text handoff.
    #[serde(default)]
    structured_handoff: Option<serde_json::Value>,
}

#[derive(Clone)]
pub(crate) struct ReportOutcome {
    allowed: Vec<Outcome>,
    decision: Arc<Mutex<Option<AgentDecision>>>,
    report_error: Arc<Mutex<Option<String>>>,
    submitted: Arc<Mutex<bool>>,
}
impl ReportOutcome {
    #[cfg(test)]
    pub(crate) fn new(allowed: Vec<Outcome>, decision: Arc<Mutex<Option<AgentDecision>>>) -> Self {
        Self::with_report_error(allowed, decision, Arc::new(Mutex::new(None)))
    }

    pub(crate) fn with_report_error(
        allowed: Vec<Outcome>,
        decision: Arc<Mutex<Option<AgentDecision>>>,
        report_error: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self {
            allowed: allowed
                .into_iter()
                .filter(|outcome| *outcome != Outcome::Progress)
                .collect(),
            decision,
            report_error,
            submitted: Arc::new(Mutex::new(false)),
        }
    }
}

impl Tool for ReportOutcome {
    const NAME: &'static str = "report_outcome";
    type Args = ReportOutcomeArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        report_outcome_description(&self.allowed)
    }

    fn parameters(&self) -> serde_json::Value {
        let mut schema = rig::__core::tool::args_schema::<ReportOutcomeArgs>();
        let choices = if self.allowed.is_empty() {
            vec![Outcome::Completed]
        } else {
            self.allowed.clone()
        };
        schema["properties"]["outcome"]["enum"] = serde_json::Value::Array(
            choices
                .iter()
                .map(outcome_name)
                .map(serde_json::Value::String)
                .collect(),
        );
        schema
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: ReportOutcomeArgs,
    ) -> Result<String, ToolExecutionError> {
        let report = serde_json::to_value(args)
            .map_err(|error| ToolExecutionError::invalid_args(error.to_string()))?;
        let mut submitted = self
            .submitted
            .lock()
            .map_err(|_| ToolExecutionError::other("Outcome state is unavailable"))?;
        if *submitted {
            return Err(ToolExecutionError::invalid_args(
                "An outcome has already been reported for this step",
            ));
        }
        *submitted = true;
        let result = AgentDecision::from_report(report, &self.allowed);
        let mut decision = self
            .decision
            .lock()
            .map_err(|_| ToolExecutionError::other("Outcome state is unavailable"))?;
        let mut report_error = self
            .report_error
            .lock()
            .map_err(|_| ToolExecutionError::other("Outcome state is unavailable"))?;
        match result {
            Ok(parsed) => {
                *decision = Some(parsed);
                *report_error = None;
            }
            Err(error) => {
                *decision = None;
                *report_error = Some(error);
            }
        }
        Ok("Report submitted to Baton".into())
    }
}

#[cfg(test)]
mod tests {
    use super::ReportOutcome;
    use baton_core::{domain::project::Outcome, ports::runtime::AgentDecision};
    use rig::tool::{Tool, ToolContext};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn invalid_report_preserves_core_validation_error() {
        let decision = Arc::new(Mutex::new(None));
        let report_error = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::with_report_error(
            vec![Outcome::Completed],
            decision.clone(),
            report_error.clone(),
        );
        tool.call(
            &mut ToolContext::default(),
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "completed".into(),
                summary: "Ready".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: Some(serde_json::json!({"version": 2, "summary": "Bad"})),
            },
        )
        .await
        .unwrap();
        assert!(decision.lock().unwrap().is_none());
        assert_eq!(
            report_error.lock().unwrap().as_deref(),
            Some("Unsupported structured handoff version: 2")
        );
    }

    #[tokio::test]
    async fn blocked_requires_reason_and_accepts_optional_human_action() {
        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Blocked], decision.clone());
        let schema = tool.parameters();
        let description = tool.description();
        assert!(description.contains("open/resolved/accepted status"));
        assert!(description.contains("verification is an assertion"));
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("blocker_reason"))
        );
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("human_action"))
        );
        let mut context = ToolContext::default();
        tool.call(
            &mut context,
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "blocked".into(),
                summary: "Cannot continue".into(),
                blocker_reason: "  ".into(),
                human_action: String::new(),
                structured_handoff: None,
            },
        )
        .await
        .unwrap();
        assert!(decision.lock().unwrap().is_none());

        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Blocked], decision.clone());
        tool.call(
            &mut context,
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "blocked".into(),
                summary: "Cannot continue".into(),
                blocker_reason: "Missing credentials".into(),
                human_action: String::new(),
                structured_handoff: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            decision.lock().unwrap().as_ref().unwrap().summary,
            "Cannot continue\n\nBlocker: Missing credentials"
        );

        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Blocked], decision.clone());
        tool.call(
            &mut context,
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "blocked".into(),
                summary: "Cannot continue".into(),
                blocker_reason: "Missing credentials".into(),
                human_action: "Provide credentials".into(),
                structured_handoff: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            decision.lock().unwrap().as_ref().unwrap().summary,
            "Cannot continue\n\nBlocker: Missing credentials\nHuman action needed: Provide credentials"
        );
    }

    #[test]
    fn blocker_reason_can_be_omitted_from_non_blocked_calls() {
        let args: super::ReportOutcomeArgs = serde_json::from_value(serde_json::json!({
            "loop_complete": true,
            "outcome": "approved",
            "summary": "Looks good"
        }))
        .unwrap();
        assert_eq!(args.blocker_reason, "");
    }

    #[tokio::test]
    async fn report_outcome_rejects_legacy_progress() {
        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(
            vec![Outcome::Progress, Outcome::Completed],
            decision.clone(),
        );
        assert_eq!(
            tool.parameters()["properties"]["outcome"]["enum"],
            serde_json::json!(["completed"])
        );
        tool.call(
            &mut ToolContext::default(),
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "progress".into(),
                summary: "Partial work".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: None,
            },
        )
        .await
        .unwrap();
        assert!(decision.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn sequential_report_outcome_is_optional_and_accepts_only_completed() {
        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![], decision.clone());
        let description = tool.description();
        assert!(description.contains("Use this control tool to report each agent turn"));
        assert!(description.contains("Allowed outcomes: completed"));
        assert_eq!(
            description,
            ReportOutcome::new(vec![Outcome::Completed], Arc::new(Mutex::new(None))).description()
        );
        assert_eq!(
            tool.parameters()["properties"]["outcome"]["enum"],
            serde_json::json!(["completed"])
        );
        let report = serde_json::json!({"version":1,"summary":"Ready"});
        tool.call(
            &mut ToolContext::default(),
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "completed".into(),
                summary: "Ready".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: Some(report),
            },
        )
        .await
        .unwrap();
        assert!(
            decision
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .structured_handoff
                .is_some()
        );
        let unused = Arc::new(Mutex::new(None));
        let _optional_tool = ReportOutcome::new(vec![], unused.clone());
        assert!(unused.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn report_outcome_accepts_valid_structured_handoff_and_rejects_unknown_fields() {
        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Approved], decision.clone());
        let valid = serde_json::json!({
            "version": 1, "summary": "Ready", "findings": [], "verification": [],
            "nextAction": "Review"
        });
        tool.call(
            &mut ToolContext::default(),
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "approved".into(),
                summary: "Ready".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: Some(valid),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            decision
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .structured_handoff
                .as_ref()
                .unwrap()
                .next_action
                .as_deref(),
            Some("Review")
        );

        let invalid = serde_json::json!({ "version": 1, "summary": "Ready", "summery": "typo" });
        let rejected = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Approved], rejected.clone());
        tool.call(
            &mut ToolContext::default(),
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "approved".into(),
                summary: "Ready".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: Some(invalid),
            },
        )
        .await
        .unwrap();
        assert!(rejected.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn report_outcome_records_only_configured_choices() {
        let decision = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Approved], decision.clone());
        assert_eq!(
            tool.parameters()["properties"]["outcome"]["enum"],
            serde_json::json!(["approved"])
        );
        let mut context = ToolContext::default();
        tool.call(
            &mut context,
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "approved".into(),
                summary: "  Review passed.  ".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            *decision.lock().unwrap(),
            Some(AgentDecision {
                loop_complete: true,
                outcome: Outcome::Approved,
                summary: "Review passed.".into(),
                structured_handoff: None,
            })
        );
        let invalid = Arc::new(Mutex::new(None));
        let tool = ReportOutcome::new(vec![Outcome::Approved], invalid.clone());
        tool.call(
            &mut context,
            super::ReportOutcomeArgs {
                loop_complete: true,
                outcome: "blocked".into(),
                summary: "Not configured".into(),
                blocker_reason: String::new(),
                human_action: String::new(),
                structured_handoff: None,
            },
        )
        .await
        .unwrap();
        assert!(invalid.lock().unwrap().is_none());
    }
}
