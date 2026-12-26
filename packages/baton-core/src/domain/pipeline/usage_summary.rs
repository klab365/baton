use super::StepRun;
use serde_json::{Value, json};

pub fn merge_model_usage(
    mut previous: super::ModelUsage,
    next: super::ModelUsage,
) -> super::ModelUsage {
    let sum =
        |left: Option<u64>, right: Option<u64>| left.zip(right).and_then(|(a, b)| a.checked_add(b));
    let prices_match = previous.price_source == next.price_source
        && previous.currency == next.currency
        && previous.price_unit == next.price_unit
        && previous.price_snapshot == next.price_snapshot
        && previous.input_price == next.input_price
        && previous.output_price == next.output_price
        && previous.cache_read_price == next.cache_read_price
        && previous.cache_write_price == next.cache_write_price;
    let cost = if prices_match
        && previous.coverage.as_deref() == Some("complete")
        && next.coverage.as_deref() == Some("complete")
    {
        previous
            .estimated_cost
            .as_deref()
            .zip(next.estimated_cost.as_deref())
            .and_then(|(left, right)| add_decimal_costs(left, right))
    } else {
        None
    };
    previous.input_tokens = sum(previous.input_tokens, next.input_tokens);
    previous.output_tokens = sum(previous.output_tokens, next.output_tokens);
    previous.cache_read_tokens = sum(previous.cache_read_tokens, next.cache_read_tokens);
    previous.cache_write_tokens = sum(previous.cache_write_tokens, next.cache_write_tokens);
    previous.estimated_cost = cost;
    previous.price_checked_at = next.price_checked_at;
    previous.coverage = Some(
        if previous.estimated_cost.is_some() {
            "complete"
        } else {
            "partial"
        }
        .into(),
    );
    if !prices_match {
        previous.price_source = None;
        previous.price_checked_at = None;
        previous.price_snapshot = None;
        previous.input_price = None;
        previous.output_price = None;
        previous.cache_read_price = None;
        previous.cache_write_price = None;
    }
    previous
}

fn add_decimal_costs(left: &str, right: &str) -> Option<String> {
    fn parse(value: &str) -> Option<(u128, usize)> {
        let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
        if whole.is_empty()
            || !whole.bytes().all(|byte| byte.is_ascii_digit())
            || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        Some((format!("{whole}{fraction}").parse().ok()?, fraction.len()))
    }
    let (left, left_scale) = parse(left)?;
    let (right, right_scale) = parse(right)?;
    let scale = left_scale.max(right_scale);
    let left = left.checked_mul(10u128.checked_pow((scale - left_scale) as u32)?)?;
    let right = right.checked_mul(10u128.checked_pow((scale - right_scale) as u32)?)?;
    let total = left.checked_add(right)?;
    if scale == 0 {
        return Some(total.to_string());
    }
    let digits = format!("{total:0>width$}", width = scale + 1);
    let split = digits.len() - scale;
    let fraction = digits[split..].trim_end_matches('0');
    Some(if fraction.is_empty() {
        digits[..split].to_string()
    } else {
        format!("{}.{}", &digits[..split], fraction)
    })
}

/// Totals estimates only when every agent attempt has a complete comparable cost.
/// Shell and human steps have no agent, use no model and therefore cost nothing.
pub fn usage_summary(steps: &[StepRun]) -> Value {
    let steps: Vec<_> = steps
        .iter()
        .filter(|step| !step.agent_id.is_empty())
        .collect();
    let unavailable =
        || json!({"cost":null,"currency":null,"priceUnit":null,"coverage":"unavailable"});
    let Some(first) = steps
        .first()
        .and_then(|step| step.usage.as_ref())
        .filter(|usage| usage.coverage.as_deref() == Some("complete"))
    else {
        return unavailable();
    };
    let (Some(currency), Some(unit)) = (&first.currency, &first.price_unit) else {
        return unavailable();
    };
    let values: Option<Vec<_>> = steps
        .iter()
        .map(|step| {
            let usage = step.usage.as_ref()?;
            if usage.coverage.as_deref() != Some("complete")
                || usage.currency.as_ref() != Some(currency)
                || usage.price_unit.as_ref() != Some(unit)
            {
                return None;
            }
            usage.estimated_cost.as_deref()
        })
        .collect();
    let Some(values) = values.filter(|_| !steps.is_empty()) else {
        return unavailable();
    };
    let parsed: Option<Vec<_>> = values
        .iter()
        .map(|value| {
            let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
            if whole.is_empty()
                || !whole.bytes().all(|b| b.is_ascii_digit())
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            Some((whole, fraction))
        })
        .collect();
    let Some(parsed) = parsed else {
        return unavailable();
    };
    let scale = parsed
        .iter()
        .map(|(_, fraction)| fraction.len())
        .max()
        .unwrap_or(0);
    let Some(total) = parsed.iter().try_fold(0u128, |sum, (whole, fraction)| {
        sum.checked_add(format!("{whole}{fraction:0<scale$}").parse::<u128>().ok()?)
    }) else {
        return unavailable();
    };
    let digits = format!("{total:0>width$}", width = scale + 1);
    let cost = if scale == 0 {
        digits
    } else {
        let split = digits.len() - scale;
        let fraction = digits[split..].trim_end_matches('0');
        if fraction.is_empty() {
            digits[..split].to_string()
        } else {
            format!("{}.{}", &digits[..split], fraction)
        }
    };
    json!({"cost":cost,"currency":currency,"priceUnit":unit,"coverage":"complete"})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(cost: &str, currency: &str, unit: &str) -> StepRun {
        serde_json::from_value(json!({
            "stepId":"build", "agentId":"worker", "status":"succeeded",
            "input":null, "output":null, "error":null,
            "usage":{"estimatedCost":cost,"currency":currency,"priceUnit":unit,"coverage":"complete"}
        })).unwrap()
    }

    #[test]
    fn steps_without_an_agent_do_not_hide_the_total() {
        let mut shell = step("0", "USD", "perMillionTokens");
        shell.agent_id.clear();
        shell.usage = None;
        let agent = step("0.1", "USD", "perMillionTokens");
        assert_eq!(
            usage_summary(&[shell.clone(), agent.clone()])["cost"],
            "0.1"
        );
        let mut unreported = agent.clone();
        unreported.usage = None;
        assert_eq!(
            usage_summary(&[agent, unreported])["coverage"],
            "unavailable"
        );
        assert_eq!(usage_summary(&[shell])["coverage"], "unavailable");
    }

    #[test]
    fn adds_exactly_and_rejects_incomparable_costs() {
        assert_eq!(
            usage_summary(&[
                step("0.1", "USD", "perMillionTokens"),
                step("0.02", "USD", "perMillionTokens"),
            ])["cost"],
            "0.12"
        );
        assert_eq!(
            usage_summary(&[
                step("0.1", "USD", "perMillionTokens"),
                step("0.02", "EUR", "perMillionTokens"),
            ])["coverage"],
            "unavailable"
        );
        assert_eq!(
            usage_summary(&[
                step("0.1", "USD", "perMillionTokens"),
                step("0.02", "USD", "perToken"),
            ])["coverage"],
            "unavailable"
        );
    }
}
