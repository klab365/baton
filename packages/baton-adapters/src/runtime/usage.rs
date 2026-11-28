use baton_core::domain::pipeline::ModelUsage;

/// Aggregates provider-reported turn counters without turning missing values into zero.
#[derive(Default, bevy_ecs::prelude::Resource)]
pub(crate) struct UsageAccumulator {
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    overflowed: bool,
    changed: bool,
}

impl UsageAccumulator {
    pub(crate) fn record(&mut self, usage: &rig::completion::Usage) {
        let before = (self.input, self.output, self.cache_read, self.cache_write);
        let overflowed_before = self.overflowed;
        self.overflowed |= add(&mut self.input, usage.input_tokens);
        self.overflowed |= add(&mut self.output, usage.output_tokens);
        self.overflowed |= add(&mut self.cache_read, usage.cached_input_tokens);
        self.overflowed |= add(&mut self.cache_write, usage.cache_creation_input_tokens);
        self.changed |= before != (self.input, self.output, self.cache_read, self.cache_write)
            || overflowed_before != self.overflowed;
    }

    pub(crate) fn take_snapshot(&mut self) -> Option<ModelUsage> {
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        self.snapshot()
    }

    pub(crate) fn finish(&self) -> Option<ModelUsage> {
        (!self.overflowed).then(|| self.snapshot()).flatten()
    }

    fn snapshot(&self) -> Option<ModelUsage> {
        if self.overflowed {
            return Some(ModelUsage {
                input_tokens: None,
                output_tokens: None,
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
        }
        if self.input.is_none()
            && self.output.is_none()
            && self.cache_read.is_none()
            && self.cache_write.is_none()
        {
            return None;
        }
        Some(ModelUsage {
            input_tokens: self.input,
            output_tokens: self.output,
            cache_read_tokens: self.cache_read,
            cache_write_tokens: self.cache_write,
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
        })
    }
}

fn add(total: &mut Option<u64>, value: Option<u64>) -> bool {
    if let Some(value) = value {
        if let Some(sum) = total.unwrap_or_default().checked_add(value) {
            *total = Some(sum);
            false
        } else {
            true
        }
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::completion::Usage;

    #[test]
    fn accumulates_reported_turns_and_keeps_unreported_categories_unknown() {
        let mut usage = UsageAccumulator::default();
        usage.record(
            &Usage::new()
                .input_tokens(10)
                .output_tokens(2)
                .cached_input_tokens(3),
        );
        usage.record(
            &Usage::new()
                .input_tokens(7)
                .output_tokens(1)
                .cache_creation_input_tokens(2),
        );
        let usage = usage.finish().unwrap();
        assert_eq!(usage.input_tokens, Some(17));
        assert_eq!(usage.output_tokens, Some(3));
        assert_eq!(usage.cache_read_tokens, Some(3));
        assert_eq!(usage.cache_write_tokens, Some(2));
    }

    #[test]
    fn emits_one_cumulative_snapshot_after_each_reported_turn() {
        let mut usage = UsageAccumulator::default();
        usage.record(&Usage::new().input_tokens(10).output_tokens(2));
        let first = usage.take_snapshot().unwrap();
        assert_eq!(first.input_tokens, Some(10));
        assert!(usage.take_snapshot().is_none());
        usage.record(&Usage::new().input_tokens(7).output_tokens(1));
        let second = usage.take_snapshot().unwrap();
        assert_eq!(second.input_tokens, Some(17));
        assert_eq!(second.output_tokens, Some(3));
    }

    #[test]
    fn overflow_makes_aggregate_unavailable_instead_of_wrapping() {
        let mut usage = UsageAccumulator::default();
        usage.record(&Usage::new().input_tokens(u64::MAX));
        usage.record(&Usage::new().input_tokens(1));
        assert_eq!(usage.finish(), None);
    }

    #[test]
    fn overflow_snapshot_clears_previously_reported_totals() {
        let mut usage = UsageAccumulator::default();
        usage.record(&Usage::new().input_tokens(10));
        assert_eq!(usage.take_snapshot().unwrap().input_tokens, Some(10));
        usage.record(&Usage::new().input_tokens(u64::MAX));
        let snapshot = usage.take_snapshot().unwrap();
        assert_eq!(snapshot.input_tokens, None);
        assert_eq!(snapshot.coverage.as_deref(), Some("partial"));
    }

    #[test]
    fn no_reported_counters_is_unavailable_not_zero() {
        let mut usage = UsageAccumulator::default();
        usage.record(&Usage::new());
        assert_eq!(usage.finish(), None);
    }
}
