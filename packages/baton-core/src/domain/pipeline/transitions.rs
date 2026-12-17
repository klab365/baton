use super::model::{PipelineRun, Status};
use crate::domain::project::{Outcome, Pipeline};

pub(crate) fn route(
    run: &mut PipelineRun,
    pipeline: &Pipeline,
    index: usize,
    outcome: Outcome,
) -> Result<(), String> {
    let position = pipeline
        .steps
        .iter()
        .position(|step| step.id == run.steps[index].step_id)
        .ok_or("Unknown step")?;
    let step = &pipeline.steps[position];
    let Some(transition) = step.transitions.iter().find(|edge| edge.outcome == outcome) else {
        run.status = Status::Failed;
        run.steps[index].status = Status::Failed;
        run.steps[index].error = Some("No configured transition for outcome".into());
        return Ok(());
    };
    run.steps[index].selected_transition = Some(transition.clone());
    let next = transition.to.clone();
    run.current_step = next;
    if run.current_step.is_none() {
        run.status = if matches!(
            outcome,
            Outcome::Failed | Outcome::Blocked | Outcome::Rejected
        ) {
            Status::Failed
        } else {
            Status::Succeeded
        };
    }
    Ok(())
}
