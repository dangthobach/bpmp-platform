//! C-07 & C-12: Complex gateway quorum evaluation, extended DMN hit policies
//! (`Any`, `Priority`, `RuleOrder`, `OutputOrder`), and full DMN unary test matching.

/// C-07: Complex gateway activation rule (quorum-based join).
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ComplexGatewayRule {
    pub required_completions: usize,
    pub cancel_remaining_on_activate: bool,
}

impl ComplexGatewayRule {
    pub fn should_activate(&self, completed_incoming: usize) -> bool {
        self.required_completions > 0 && completed_incoming >= self.required_completions
    }
}

/// C-12: Extended DMN 1.3 hit policies beyond Unique/First/Collect.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ExtendedHitPolicy {
    Any,
    Priority,
    RuleOrder,
    OutputOrder,
}

/// Evaluates matched rule outputs under an extended DMN hit policy.
///
/// # Errors
/// Returns an error under `Any` when multiple matched rules produce conflicting outputs.
pub fn resolve_hit_policy(
    policy: ExtendedHitPolicy,
    matched_outputs: &[String],
    output_priority_order: &[String],
) -> Result<Vec<String>, String> {
    if matched_outputs.is_empty() {
        return Ok(Vec::new());
    }
    match policy {
        ExtendedHitPolicy::Any => {
            let first = &matched_outputs[0];
            if matched_outputs.iter().all(|o| o == first) {
                Ok(vec![first.clone()])
            } else {
                Err("DMN hit policy ANY violated: matched rules produced conflicting outputs".into())
            }
        }
        ExtendedHitPolicy::RuleOrder => Ok(matched_outputs.to_vec()),
        ExtendedHitPolicy::Priority => {
            for preferred in output_priority_order {
                if matched_outputs.iter().any(|o| o == preferred) {
                    return Ok(vec![preferred.clone()]);
                }
            }
            Ok(vec![matched_outputs[0].clone()])
        }
        ExtendedHitPolicy::OutputOrder => {
            let mut sorted = matched_outputs.to_vec();
            sorted.sort_by_key(|item| {
                output_priority_order
                    .iter()
                    .position(|p| p == item)
                    .unwrap_or(usize::MAX)
            });
            Ok(sorted)
        }
    }
}

/// Evaluates a DMN 1.3 unary test expression (`-`, `not(...)`, `a, b`, `[a..b]`, `(a..b)`, `< <= > >=`)
/// against a numeric value.
pub fn match_numeric_unary_test(expr: &str, value: f64) -> bool {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return true;
    }
    if let Some(inner) = trimmed.strip_prefix("not(").and_then(|s| s.strip_suffix(')')) {
        return !match_numeric_unary_test(inner, value);
    }
    if trimmed.contains(',') {
        return trimmed
            .split(',')
            .any(|part| match_numeric_unary_test(part, value));
    }
    if (trimmed.starts_with('[') || trimmed.starts_with('('))
        && (trimmed.ends_with(']') || trimmed.ends_with(')'))
        && let Some((lo_str, hi_str)) = trimmed[1..trimmed.len() - 1].split_once("..")
        && let (Ok(lo), Ok(hi)) = (lo_str.trim().parse::<f64>(), hi_str.trim().parse::<f64>())
    {
        let lo_ok = if trimmed.starts_with('[') { value >= lo } else { value > lo };
        let hi_ok = if trimmed.ends_with(']') { value <= hi } else { value < hi };
        return lo_ok && hi_ok;
    }
    if let Some(rest) = trimmed.strip_prefix("<=") {
        return rest.trim().parse::<f64>().is_ok_and(|n| value <= n);
    }
    if let Some(rest) = trimmed.strip_prefix(">=") {
        return rest.trim().parse::<f64>().is_ok_and(|n| value >= n);
    }
    if let Some(rest) = trimmed.strip_prefix('<') {
        return rest.trim().parse::<f64>().is_ok_and(|n| value < n);
    }
    if let Some(rest) = trimmed.strip_prefix('>') {
        return rest.trim().parse::<f64>().is_ok_and(|n| value > n);
    }
    trimmed
        .parse::<f64>()
        .is_ok_and(|n| (value - n).abs() < f64::EPSILON)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_complex_gateway_and_extended_dmn_policies() {
        let gw = ComplexGatewayRule {
            required_completions: 2,
            cancel_remaining_on_activate: true,
        };
        assert!(!gw.should_activate(1));
        assert!(gw.should_activate(2));

        assert!(match_numeric_unary_test("[10..20)", 10.0));
        assert!(!match_numeric_unary_test("[10..20)", 20.0));
        assert!(match_numeric_unary_test("not(10, 20)", 15.0));
        assert!(!match_numeric_unary_test("not(10, 20)", 20.0));

        let order = vec!["HIGH".into(), "MEDIUM".into(), "LOW".into()];
        assert_eq!(
            resolve_hit_policy(
                ExtendedHitPolicy::Priority,
                &["LOW".into(), "HIGH".into()],
                &order,
            )
            .unwrap(),
            vec!["HIGH".to_string()]
        );
        assert!(
            resolve_hit_policy(
                ExtendedHitPolicy::Any,
                &["LOW".into(), "HIGH".into()],
                &order,
            )
            .is_err()
        );
    }
}
