//! Pure, deterministic, step-bounded FEEL subset AST and evaluator.
//!
//! Expressions are compiled ahead-of-time by `bpmn-compiler` into [`FeelExpr`]
//! and evaluated without runtime parsing, I/O, or non-deterministic float edge cases.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::{DomainError, WorkflowValue};

/// Maps an evaluated FEEL expression to a target workflow variable name.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VariableMapping {
    pub target_variable: String,
    pub source_expr: FeelExpr,
}

/// Compile-time FEEL subset expression AST.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum FeelExpr {
    Literal(WorkflowValue),
    PathRef(Vec<String>),
    Unary {
        operator: FeelUnaryOperator,
        operand: Box<Self>,
    },
    Binary {
        operator: FeelBinaryOperator,
        left: Box<Self>,
        right: Box<Self>,
    },
    Conditional {
        condition: Box<Self>,
        then_branch: Box<Self>,
        else_branch: Box<Self>,
    },
    FunctionCall {
        name: String,
        arguments: Vec<Self>,
    },
    List(Vec<Self>),
    Map(Vec<(String, Self)>),
    InRange {
        target: Box<Self>,
        lower: Box<Self>,
        upper: Box<Self>,
        lower_inclusive: bool,
        upper_inclusive: bool,
    },
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FeelUnaryOperator {
    Not,
    Negate,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum FeelBinaryOperator {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
    In,
}

/// Variable lookup abstraction supporting scoped variable chains.
pub trait VariableLookup {
    fn get_variable(&self, name: &str) -> Option<&WorkflowValue>;
}

impl VariableLookup for BTreeMap<String, WorkflowValue> {
    fn get_variable(&self, name: &str) -> Option<&WorkflowValue> {
        self.get(name)
    }
}

/// Evaluates a compiled [`FeelExpr`] with a strict step budget.
///
/// # Errors
///
/// Returns [`DomainError`] on missing variables, type mismatches, invalid numeric
/// operations (e.g. division by zero or overflow), unsupported functions, or
/// step-budget exhaustion.
pub fn eval_feel(
    expr: &FeelExpr,
    lookup: &dyn VariableLookup,
    max_steps: u32,
) -> Result<WorkflowValue, DomainError> {
    let mut remaining = max_steps;
    eval_node(expr, lookup, &mut remaining)
}

/// Evaluates a compiled [`FeelExpr`] and requires a boolean outcome.
///
/// # Errors
///
/// Returns [`DomainError`] if evaluation fails or yields a non-boolean value.
pub fn eval_feel_bool(
    expr: &FeelExpr,
    lookup: &dyn VariableLookup,
    max_steps: u32,
) -> Result<bool, DomainError> {
    match eval_feel(expr, lookup, max_steps)? {
        WorkflowValue::Boolean(value) => Ok(value),
        other => Err(DomainError::ExpressionEvaluationFailed(format!(
            "expected boolean result, found {}",
            other.type_name()
        ))),
    }
}

#[allow(clippy::too_many_lines)]
fn eval_node(
    expr: &FeelExpr,
    lookup: &dyn VariableLookup,
    remaining: &mut u32,
) -> Result<WorkflowValue, DomainError> {
    consume_step(remaining)?;
    match expr {
        FeelExpr::Literal(value) => Ok(value.clone()),
        FeelExpr::PathRef(segments) => resolve_path(segments, lookup),
        FeelExpr::Unary { operator, operand } => {
            let value = eval_node(operand, lookup, remaining)?;
            match operator {
                FeelUnaryOperator::Not => match value {
                    WorkflowValue::Boolean(flag) => Ok(WorkflowValue::Boolean(!flag)),
                    other => Err(DomainError::ExpressionEvaluationFailed(format!(
                        "unary not expects boolean, found {}",
                        other.type_name()
                    ))),
                },
                FeelUnaryOperator::Negate => negate_value(&value),
            }
        }
        FeelExpr::Binary {
            operator,
            left,
            right,
        } => match operator {
            FeelBinaryOperator::And => {
                let lhs = expect_bool(eval_node(left, lookup, remaining)?)?;
                if !lhs {
                    return Ok(WorkflowValue::Boolean(false));
                }
                let rhs = expect_bool(eval_node(right, lookup, remaining)?)?;
                Ok(WorkflowValue::Boolean(rhs))
            }
            FeelBinaryOperator::Or => {
                let lhs = expect_bool(eval_node(left, lookup, remaining)?)?;
                if lhs {
                    return Ok(WorkflowValue::Boolean(true));
                }
                let rhs = expect_bool(eval_node(right, lookup, remaining)?)?;
                Ok(WorkflowValue::Boolean(rhs))
            }
            _ => {
                let lhs = eval_node(left, lookup, remaining)?;
                let rhs = eval_node(right, lookup, remaining)?;
                eval_binary(*operator, &lhs, &rhs)
            }
        },
        FeelExpr::Conditional {
            condition,
            then_branch,
            else_branch,
        } => {
            if expect_bool(eval_node(condition, lookup, remaining)?)? {
                eval_node(then_branch, lookup, remaining)
            } else {
                eval_node(else_branch, lookup, remaining)
            }
        }
        FeelExpr::FunctionCall { name, arguments } => {
            let mut evaluated = Vec::with_capacity(arguments.len());
            for arg in arguments {
                evaluated.push(eval_node(arg, lookup, remaining)?);
            }
            eval_function(name, &evaluated)
        }
        FeelExpr::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(eval_node(item, lookup, remaining)?);
            }
            Ok(WorkflowValue::List(out))
        }
        FeelExpr::Map(entries) => {
            let mut out = BTreeMap::new();
            for (key, value_expr) in entries {
                out.insert(key.clone(), eval_node(value_expr, lookup, remaining)?);
            }
            Ok(WorkflowValue::Map(out))
        }
        FeelExpr::InRange {
            target,
            lower,
            upper,
            lower_inclusive,
            upper_inclusive,
        } => {
            let target_val = eval_node(target, lookup, remaining)?;
            let lower_val = eval_node(lower, lookup, remaining)?;
            let upper_val = eval_node(upper, lookup, remaining)?;
            let lower_cmp = compare_values(&target_val, &lower_val)?;
            let upper_cmp = compare_values(&target_val, &upper_val)?;
            let above_lower = if *lower_inclusive {
                lower_cmp.is_ge()
            } else {
                lower_cmp.is_gt()
            };
            let below_upper = if *upper_inclusive {
                upper_cmp.is_le()
            } else {
                upper_cmp.is_lt()
            };
            Ok(WorkflowValue::Boolean(above_lower && below_upper))
        }
    }
}

fn consume_step(remaining: &mut u32) -> Result<(), DomainError> {
    if *remaining == 0 {
        return Err(DomainError::ExpressionStepLimitExceeded);
    }
    *remaining -= 1;
    Ok(())
}

fn resolve_path(
    segments: &[String],
    lookup: &dyn VariableLookup,
) -> Result<WorkflowValue, DomainError> {
    let Some((first, rest)) = segments.split_first() else {
        return Err(DomainError::ExpressionEvaluationFailed(
            "empty path reference".into(),
        ));
    };
    let mut current = lookup
        .get_variable(first)
        .ok_or_else(|| DomainError::GuardVariableMissing(first.clone()))?;
    for segment in rest {
        match current {
            WorkflowValue::Map(map) => {
                current = map.get(segment).ok_or_else(|| {
                    DomainError::GuardVariableMissing(format!("{}.{segment}", segments[0]))
                })?;
            }
            WorkflowValue::List(items) => {
                let index = segment.parse::<usize>().map_err(|_| {
                    DomainError::ExpressionEvaluationFailed(format!(
                        "invalid list index segment `{segment}`"
                    ))
                })?;
                current = items.get(index).ok_or_else(|| {
                    DomainError::ExpressionEvaluationFailed(format!(
                        "list index {index} out of bounds"
                    ))
                })?;
            }
            other => {
                return Err(DomainError::ExpressionEvaluationFailed(format!(
                    "cannot access property `{segment}` on {}",
                    other.type_name()
                )));
            }
        }
    }
    Ok(current.clone())
}

fn expect_bool(value: WorkflowValue) -> Result<bool, DomainError> {
    match value {
        WorkflowValue::Boolean(flag) => Ok(flag),
        other => Err(DomainError::ExpressionEvaluationFailed(format!(
            "expected boolean, found {}",
            other.type_name()
        ))),
    }
}

fn negate_value(value: &WorkflowValue) -> Result<WorkflowValue, DomainError> {
    match value {
        WorkflowValue::Integer(n) => n
            .checked_neg()
            .map(WorkflowValue::Integer)
            .ok_or_else(|| DomainError::ExpressionEvaluationFailed("integer overflow".into())),
        WorkflowValue::Float(bits) => WorkflowValue::float(-bits.value()),
        WorkflowValue::Decimal(raw) => {
            let (mantissa, scale) = parse_decimal(raw)?;
            let negated = mantissa
                .checked_neg()
                .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))?;
            Ok(WorkflowValue::Decimal(format_decimal(negated, scale)))
        }
        other => Err(DomainError::ExpressionEvaluationFailed(format!(
            "cannot negate {}",
            other.type_name()
        ))),
    }
}

fn eval_binary(
    operator: FeelBinaryOperator,
    lhs: &WorkflowValue,
    rhs: &WorkflowValue,
) -> Result<WorkflowValue, DomainError> {
    match operator {
        FeelBinaryOperator::Eq => Ok(WorkflowValue::Boolean(values_equal(lhs, rhs)?)),
        FeelBinaryOperator::Neq => Ok(WorkflowValue::Boolean(!values_equal(lhs, rhs)?)),
        FeelBinaryOperator::Lt => Ok(WorkflowValue::Boolean(compare_values(lhs, rhs)?.is_lt())),
        FeelBinaryOperator::Lte => Ok(WorkflowValue::Boolean(compare_values(lhs, rhs)?.is_le())),
        FeelBinaryOperator::Gt => Ok(WorkflowValue::Boolean(compare_values(lhs, rhs)?.is_gt())),
        FeelBinaryOperator::Gte => Ok(WorkflowValue::Boolean(compare_values(lhs, rhs)?.is_ge())),
        FeelBinaryOperator::In => eval_in(lhs, rhs),
        FeelBinaryOperator::Add => eval_add(lhs, rhs),
        FeelBinaryOperator::Sub => eval_numeric(lhs, rhs, NumericOp::Sub),
        FeelBinaryOperator::Mul => eval_numeric(lhs, rhs, NumericOp::Mul),
        FeelBinaryOperator::Div => eval_numeric(lhs, rhs, NumericOp::Div),
        FeelBinaryOperator::Mod => eval_numeric(lhs, rhs, NumericOp::Mod),
        FeelBinaryOperator::And | FeelBinaryOperator::Or => unreachable!("handled with short-circuit"),
    }
}

fn eval_in(needle: &WorkflowValue, haystack: &WorkflowValue) -> Result<WorkflowValue, DomainError> {
    match haystack {
        WorkflowValue::List(items) => {
            for item in items {
                if values_equal(needle, item)? {
                    return Ok(WorkflowValue::Boolean(true));
                }
            }
            Ok(WorkflowValue::Boolean(false))
        }
        other => Err(DomainError::ExpressionEvaluationFailed(format!(
            "`in` operator expects list on right-hand side, found {}",
            other.type_name()
        ))),
    }
}

fn eval_add(lhs: &WorkflowValue, rhs: &WorkflowValue) -> Result<WorkflowValue, DomainError> {
    if let (WorkflowValue::String(a), WorkflowValue::String(b)) = (lhs, rhs) {
        return Ok(WorkflowValue::String(format!("{a}{b}")));
    }
    eval_numeric(lhs, rhs, NumericOp::Add)
}

#[derive(Clone, Copy)]
enum NumericOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

fn eval_numeric(
    lhs: &WorkflowValue,
    rhs: &WorkflowValue,
    op: NumericOp,
) -> Result<WorkflowValue, DomainError> {
    match (lhs, rhs) {
        (WorkflowValue::Integer(a), WorkflowValue::Integer(b)) => {
            let result = match op {
                NumericOp::Add => a.checked_add(*b),
                NumericOp::Sub => a.checked_sub(*b),
                NumericOp::Mul => a.checked_mul(*b),
                NumericOp::Div => {
                    if *b == 0 {
                        return Err(DomainError::ExpressionEvaluationFailed(
                            "division by zero".into(),
                        ));
                    }
                    a.checked_div(*b)
                }
                NumericOp::Mod => {
                    if *b == 0 {
                        return Err(DomainError::ExpressionEvaluationFailed(
                            "modulo by zero".into(),
                        ));
                    }
                    a.checked_rem(*b)
                }
            }
            .ok_or_else(|| DomainError::ExpressionEvaluationFailed("integer overflow".into()))?;
            Ok(WorkflowValue::Integer(result))
        }
        (WorkflowValue::Decimal(_), _) | (_, WorkflowValue::Decimal(_)) => {
            eval_decimal_op(lhs, rhs, op)
        }
        (WorkflowValue::Float(_), _) | (_, WorkflowValue::Float(_)) => {
            let a = to_f64(lhs)?;
            let b = to_f64(rhs)?;
            let result = match op {
                NumericOp::Add => a + b,
                NumericOp::Sub => a - b,
                NumericOp::Mul => a * b,
                NumericOp::Div => {
                    if b == 0.0 {
                        return Err(DomainError::ExpressionEvaluationFailed(
                            "division by zero".into(),
                        ));
                    }
                    a / b
                }
                NumericOp::Mod => {
                    if b == 0.0 {
                        return Err(DomainError::ExpressionEvaluationFailed(
                            "modulo by zero".into(),
                        ));
                    }
                    a % b
                }
            };
            WorkflowValue::float(result)
        }
        _ => Err(DomainError::ExpressionEvaluationFailed(format!(
            "arithmetic not supported for {} and {}",
            lhs.type_name(),
            rhs.type_name()
        ))),
    }
}

fn to_f64(value: &WorkflowValue) -> Result<f64, DomainError> {
    match value {
        WorkflowValue::Float(f) => Ok(f.value()),
        #[allow(clippy::cast_precision_loss)]
        WorkflowValue::Integer(i) => Ok(*i as f64),
        other => Err(DomainError::ExpressionEvaluationFailed(format!(
            "expected numeric value, found {}",
            other.type_name()
        ))),
    }
}

fn eval_decimal_op(
    lhs: &WorkflowValue,
    rhs: &WorkflowValue,
    op: NumericOp,
) -> Result<WorkflowValue, DomainError> {
    let (m1, s1) = to_decimal(lhs)?;
    let (m2, s2) = to_decimal(rhs)?;
    match op {
        NumericOp::Add | NumericOp::Sub => {
            let scale = s1.max(s2);
            let a = rescale(m1, s1, scale)?;
            let b = rescale(m2, s2, scale)?;
            let res = if matches!(op, NumericOp::Add) {
                a.checked_add(b)
            } else {
                a.checked_sub(b)
            }
            .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))?;
            Ok(WorkflowValue::Decimal(format_decimal(res, scale)))
        }
        NumericOp::Mul => {
            let res = m1
                .checked_mul(m2)
                .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))?;
            let scale = s1
                .checked_add(s2)
                .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal scale overflow".into()))?;
            Ok(WorkflowValue::Decimal(format_decimal(res, scale)))
        }
        NumericOp::Div => {
            if m2 == 0 {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "division by zero".into(),
                ));
            }
            // Fixed 6 fractional digits extra precision for deterministic division.
            let target_scale = s1.max(s2).max(6);
            let factor_exp = target_scale + s2 - s1;
            let scaled_a = pow10_i128(factor_exp)?
                .checked_mul(m1)
                .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))?;
            let res = scaled_a
                .checked_div(m2)
                .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))?;
            Ok(WorkflowValue::Decimal(format_decimal(res, target_scale)))
        }
        NumericOp::Mod => {
            if m2 == 0 {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "modulo by zero".into(),
                ));
            }
            let scale = s1.max(s2);
            let a = rescale(m1, s1, scale)?;
            let b = rescale(m2, s2, scale)?;
            let res = a
                .checked_rem(b)
                .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))?;
            Ok(WorkflowValue::Decimal(format_decimal(res, scale)))
        }
    }
}

fn values_equal(lhs: &WorkflowValue, rhs: &WorkflowValue) -> Result<bool, DomainError> {
    if matches!(lhs, WorkflowValue::Null) || matches!(rhs, WorkflowValue::Null) {
        return Ok(matches!(
            (lhs, rhs),
            (WorkflowValue::Null, WorkflowValue::Null)
        ));
    }
    if lhs.is_numeric() && rhs.is_numeric() {
        return Ok(compare_values(lhs, rhs)?.is_eq());
    }
    Ok(lhs == rhs)
}

/// Deterministic comparison supporting cross-numeric comparisons (`Integer`/`Decimal`/`Float`).
///
/// # Errors
///
/// Returns [`DomainError::ExpressionEvaluationFailed`] for incompatible types.
pub fn compare_values(lhs: &WorkflowValue, rhs: &WorkflowValue) -> Result<Ordering, DomainError> {
    if let Some(ordering) = lhs.same_type_cmp(rhs) {
        return Ok(ordering);
    }
    if lhs.is_numeric() && rhs.is_numeric() {
        if matches!(lhs, WorkflowValue::Decimal(_)) || matches!(rhs, WorkflowValue::Decimal(_)) {
            let (m1, s1) = to_decimal(lhs)?;
            let (m2, s2) = to_decimal(rhs)?;
            let scale = s1.max(s2);
            let a = rescale(m1, s1, scale)?;
            let b = rescale(m2, s2, scale)?;
            return Ok(a.cmp(&b));
        }
        let a = to_f64(lhs)?;
        let b = to_f64(rhs)?;
        return a.partial_cmp(&b).ok_or_else(|| {
            DomainError::ExpressionEvaluationFailed("non-finite float comparison".into())
        });
    }
    Err(DomainError::ExpressionEvaluationFailed(format!(
        "cannot compare {} with {}",
        lhs.type_name(),
        rhs.type_name()
    )))
}

#[allow(clippy::too_many_lines)]
fn eval_function(name: &str, args: &[WorkflowValue]) -> Result<WorkflowValue, DomainError> {
    match name {
        "is_null" | "is null" => {
            expect_arity(name, args, 1)?;
            Ok(WorkflowValue::Boolean(matches!(
                args[0],
                WorkflowValue::Null
            )))
        }
        "count" => {
            expect_arity(name, args, 1)?;
            match &args[0] {
                WorkflowValue::List(items) => Ok(WorkflowValue::Integer(
                    i64::try_from(items.len()).map_err(|_| {
                        DomainError::ExpressionEvaluationFailed("list length overflow".into())
                    })?,
                )),
                WorkflowValue::Map(entries) => Ok(WorkflowValue::Integer(
                    i64::try_from(entries.len()).map_err(|_| {
                        DomainError::ExpressionEvaluationFailed("map length overflow".into())
                    })?,
                )),
                other => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "count() expects list or map, found {}",
                    other.type_name()
                ))),
            }
        }
        "contains" => {
            expect_arity(name, args, 2)?;
            match (&args[0], &args[1]) {
                (WorkflowValue::String(haystack), WorkflowValue::String(needle)) => {
                    Ok(WorkflowValue::Boolean(haystack.contains(needle.as_str())))
                }
                (WorkflowValue::List(items), needle) => {
                    for item in items {
                        if values_equal(item, needle)? {
                            return Ok(WorkflowValue::Boolean(true));
                        }
                    }
                    Ok(WorkflowValue::Boolean(false))
                }
                (a, b) => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "contains() unsupported for ({}, {})",
                    a.type_name(),
                    b.type_name()
                ))),
            }
        }
        "starts_with" | "starts with" => {
            expect_arity(name, args, 2)?;
            match (&args[0], &args[1]) {
                (WorkflowValue::String(text), WorkflowValue::String(prefix)) => {
                    Ok(WorkflowValue::Boolean(text.starts_with(prefix.as_str())))
                }
                _ => Err(DomainError::ExpressionEvaluationFailed(
                    "starts_with() expects (string, string)".into(),
                )),
            }
        }
        "ends_with" | "ends with" => {
            expect_arity(name, args, 2)?;
            match (&args[0], &args[1]) {
                (WorkflowValue::String(text), WorkflowValue::String(suffix)) => {
                    Ok(WorkflowValue::Boolean(text.ends_with(suffix.as_str())))
                }
                _ => Err(DomainError::ExpressionEvaluationFailed(
                    "ends_with() expects (string, string)".into(),
                )),
            }
        }
        "string_length" | "string length" => {
            expect_arity(name, args, 1)?;
            match &args[0] {
                WorkflowValue::String(text) => Ok(WorkflowValue::Integer(
                    i64::try_from(text.chars().count()).map_err(|_| {
                        DomainError::ExpressionEvaluationFailed("string length overflow".into())
                    })?,
                )),
                _ => Err(DomainError::ExpressionEvaluationFailed(
                    "string_length() expects string".into(),
                )),
            }
        }
        "lower_case" | "lower case" => {
            expect_arity(name, args, 1)?;
            match &args[0] {
                WorkflowValue::String(text) => Ok(WorkflowValue::String(text.to_lowercase())),
                _ => Err(DomainError::ExpressionEvaluationFailed(
                    "lower_case() expects string".into(),
                )),
            }
        }
        "upper_case" | "upper case" => {
            expect_arity(name, args, 1)?;
            match &args[0] {
                WorkflowValue::String(text) => Ok(WorkflowValue::String(text.to_uppercase())),
                _ => Err(DomainError::ExpressionEvaluationFailed(
                    "upper_case() expects string".into(),
                )),
            }
        }
        "abs" => {
            expect_arity(name, args, 1)?;
            match &args[0] {
                WorkflowValue::Integer(n) => n
                    .checked_abs()
                    .map(WorkflowValue::Integer)
                    .ok_or_else(|| DomainError::ExpressionEvaluationFailed("integer overflow".into())),
                WorkflowValue::Float(f) => WorkflowValue::float(f.value().abs()),
                WorkflowValue::Decimal(raw) => {
                    let (m, s) = parse_decimal(raw)?;
                    let abs = m.checked_abs().ok_or_else(|| {
                        DomainError::ExpressionEvaluationFailed("decimal overflow".into())
                    })?;
                    Ok(WorkflowValue::Decimal(format_decimal(abs, s)))
                }
                other => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "abs() expects numeric value, found {}",
                    other.type_name()
                ))),
            }
        }
        "floor" => {
            expect_arity(name, args, 1)?;
            #[allow(clippy::cast_possible_truncation)]
            match &args[0] {
                WorkflowValue::Integer(n) => Ok(WorkflowValue::Integer(*n)),
                WorkflowValue::Float(f) => Ok(WorkflowValue::Integer(f.value().floor() as i64)),
                WorkflowValue::Decimal(raw) => {
                    let (m, s) = parse_decimal(raw)?;
                    let unit = pow10_i128(s)?;
                    let mut q = m / unit;
                    if m < 0 && m % unit != 0 {
                        q -= 1;
                    }
                    let result = i64::try_from(q).map_err(|_| {
                        DomainError::ExpressionEvaluationFailed("floor overflow".into())
                    })?;
                    Ok(WorkflowValue::Integer(result))
                }
                other => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "floor() expects numeric value, found {}",
                    other.type_name()
                ))),
            }
        }
        "ceiling" => {
            expect_arity(name, args, 1)?;
            #[allow(clippy::cast_possible_truncation)]
            match &args[0] {
                WorkflowValue::Integer(n) => Ok(WorkflowValue::Integer(*n)),
                WorkflowValue::Float(f) => Ok(WorkflowValue::Integer(f.value().ceil() as i64)),
                WorkflowValue::Decimal(raw) => {
                    let (m, s) = parse_decimal(raw)?;
                    let unit = pow10_i128(s)?;
                    let mut q = m / unit;
                    if m > 0 && m % unit != 0 {
                        q += 1;
                    }
                    let result = i64::try_from(q).map_err(|_| {
                        DomainError::ExpressionEvaluationFailed("ceiling overflow".into())
                    })?;
                    Ok(WorkflowValue::Integer(result))
                }
                other => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "ceiling() expects numeric value, found {}",
                    other.type_name()
                ))),
            }
        }
        "sum" => eval_aggregate(name, args, AggregateKind::Sum),
        "min" => eval_aggregate(name, args, AggregateKind::Min),
        "max" => eval_aggregate(name, args, AggregateKind::Max),
        "mean" => {
            let items: &[WorkflowValue] = if args.len() == 1 {
                if let WorkflowValue::List(list) = &args[0] {
                    list.as_slice()
                } else {
                    args
                }
            } else {
                args
            };
            if items.is_empty() {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "mean() requires at least one argument".into(),
                ));
            }
            let total = eval_aggregate("sum", items, AggregateKind::Sum)?;
            let count = i64::try_from(items.len()).map_err(|_| {
                DomainError::ExpressionEvaluationFailed("mean() list length overflow".into())
            })?;
            match total {
                WorkflowValue::Integer(n) => Ok(WorkflowValue::Integer(n / count)),
                WorkflowValue::Float(f) => {
                    #[allow(clippy::cast_precision_loss)]
                    WorkflowValue::float(f.value() / (count as f64))
                }
                other => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "mean() unsupported for {}",
                    other.type_name()
                ))),
            }
        }
        "trim" => {
            expect_arity(name, args, 1)?;
            match &args[0] {
                WorkflowValue::String(text) => Ok(WorkflowValue::String(text.trim().to_owned())),
                _ => Err(DomainError::ExpressionEvaluationFailed(
                    "trim() expects string".into(),
                )),
            }
        }
        "substring" => {
            if args.len() != 2 && args.len() != 3 {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "substring() expects 2 or 3 arguments".into(),
                ));
            }
            let WorkflowValue::String(text) = &args[0] else {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "substring() expects string as first argument".into(),
                ));
            };
            let WorkflowValue::Integer(start_pos) = args[1] else {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "substring() expects integer start position".into(),
                ));
            };
            let chars: Vec<char> = text.chars().collect();
            let len = i64::try_from(chars.len()).unwrap_or(i64::MAX);
            // DMN FEEL 1-based indexing (negative counts from end).
            let zero_start = if start_pos > 0 {
                usize::try_from(start_pos - 1).unwrap_or(chars.len())
            } else if start_pos < 0 {
                usize::try_from((len + start_pos).max(0)).unwrap_or(0)
            } else {
                0
            };
            if zero_start >= chars.len() {
                return Ok(WorkflowValue::String(String::new()));
            }
            let slice = if let Some(length_arg) = args.get(2) {
                let WorkflowValue::Integer(take_len) = *length_arg else {
                    return Err(DomainError::ExpressionEvaluationFailed(
                        "substring() expects integer length".into(),
                    ));
                };
                if take_len <= 0 {
                    &[][..]
                } else {
                    let take = usize::try_from(take_len).unwrap_or(chars.len());
                    let end = zero_start.saturating_add(take).min(chars.len());
                    &chars[zero_start..end]
                }
            } else {
                &chars[zero_start..]
            };
            Ok(WorkflowValue::String(slice.iter().collect()))
        }
        "string" => {
            expect_arity(name, args, 1)?;
            let rendered = match &args[0] {
                WorkflowValue::Null => "null".into(),
                WorkflowValue::Boolean(b) => b.to_string(),
                WorkflowValue::Integer(n) => n.to_string(),
                WorkflowValue::Float(f) => f.value().to_string(),
                WorkflowValue::Decimal(d) | WorkflowValue::String(d) => d.clone(),
                other => format!("{other:?}"),
            };
            Ok(WorkflowValue::String(rendered))
        }
        "all" => {
            let items: &[WorkflowValue] = if args.len() == 1 {
                if let WorkflowValue::List(list) = &args[0] {
                    list.as_slice()
                } else {
                    args
                }
            } else {
                args
            };
            for item in items {
                match item {
                    WorkflowValue::Boolean(true) => {}
                    WorkflowValue::Boolean(false) => return Ok(WorkflowValue::Boolean(false)),
                    other => {
                        return Err(DomainError::ExpressionEvaluationFailed(format!(
                            "all() expects boolean elements, found {}",
                            other.type_name()
                        )));
                    }
                }
            }
            Ok(WorkflowValue::Boolean(true))
        }
        "any" => {
            let items: &[WorkflowValue] = if args.len() == 1 {
                if let WorkflowValue::List(list) = &args[0] {
                    list.as_slice()
                } else {
                    args
                }
            } else {
                args
            };
            for item in items {
                match item {
                    WorkflowValue::Boolean(true) => return Ok(WorkflowValue::Boolean(true)),
                    WorkflowValue::Boolean(false) => {}
                    other => {
                        return Err(DomainError::ExpressionEvaluationFailed(format!(
                            "any() expects boolean elements, found {}",
                            other.type_name()
                        )));
                    }
                }
            }
            Ok(WorkflowValue::Boolean(false))
        }
        "list_contains" | "list contains" => {
            expect_arity(name, args, 2)?;
            let WorkflowValue::List(items) = &args[0] else {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "list_contains() expects list as first argument".into(),
                ));
            };
            for item in items {
                if values_equal(item, &args[1])? {
                    return Ok(WorkflowValue::Boolean(true));
                }
            }
            Ok(WorkflowValue::Boolean(false))
        }
        "append" => {
            if args.len() < 2 {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "append() expects a list and at least one item".into(),
                ));
            }
            let WorkflowValue::List(mut items) = args[0].clone() else {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "append() expects list as first argument".into(),
                ));
            };
            items.extend_from_slice(&args[1..]);
            Ok(WorkflowValue::List(items))
        }
        "reverse" => {
            expect_arity(name, args, 1)?;
            let WorkflowValue::List(mut items) = args[0].clone() else {
                return Err(DomainError::ExpressionEvaluationFailed(
                    "reverse() expects list".into(),
                ));
            };
            items.reverse();
            Ok(WorkflowValue::List(items))
        }
        "not" => {
            expect_arity(name, args, 1)?;
            match args[0] {
                WorkflowValue::Boolean(b) => Ok(WorkflowValue::Boolean(!b)),
                ref other => Err(DomainError::ExpressionEvaluationFailed(format!(
                    "not() expects boolean, found {}",
                    other.type_name()
                ))),
            }
        }
        _ => Err(DomainError::ExpressionEvaluationFailed(format!(
            "unsupported FEEL function `{name}`"
        ))),
    }
}

#[derive(Clone, Copy)]
enum AggregateKind {
    Sum,
    Min,
    Max,
}

fn eval_aggregate(
    name: &str,
    args: &[WorkflowValue],
    kind: AggregateKind,
) -> Result<WorkflowValue, DomainError> {
    let items: &[WorkflowValue] = if args.len() == 1 {
        if let WorkflowValue::List(list) = &args[0] {
            list.as_slice()
        } else {
            args
        }
    } else {
        args
    };
    let Some((first, rest)) = items.split_first() else {
        return Err(DomainError::ExpressionEvaluationFailed(format!(
            "{name}() requires at least one argument"
        )));
    };
    let mut acc = first.clone();
    for item in rest {
        acc = match kind {
            AggregateKind::Sum => eval_numeric(&acc, item, NumericOp::Add)?,
            AggregateKind::Min => {
                if compare_values(item, &acc)?.is_lt() {
                    item.clone()
                } else {
                    acc
                }
            }
            AggregateKind::Max => {
                if compare_values(item, &acc)?.is_gt() {
                    item.clone()
                } else {
                    acc
                }
            }
        };
    }
    Ok(acc)
}

fn expect_arity(name: &str, args: &[WorkflowValue], expected: usize) -> Result<(), DomainError> {
    if args.len() == expected {
        Ok(())
    } else {
        Err(DomainError::ExpressionEvaluationFailed(format!(
            "{name}() expects {expected} argument(s), got {}",
            args.len()
        )))
    }
}

fn to_decimal(value: &WorkflowValue) -> Result<(i128, u32), DomainError> {
    match value {
        WorkflowValue::Decimal(raw) => parse_decimal(raw),
        WorkflowValue::Integer(n) => Ok((i128::from(*n), 0)),
        WorkflowValue::Float(f) => parse_decimal(&format!("{}", f.value())),
        other => Err(DomainError::ExpressionEvaluationFailed(format!(
            "expected numeric value, found {}",
            other.type_name()
        ))),
    }
}

/// Validates and parses an exact base-10 decimal string into `(mantissa, scale)`.
///
/// # Errors
///
/// Returns [`DomainError::ExpressionEvaluationFailed`] on invalid syntax or overflow.
pub fn parse_decimal(raw: &str) -> Result<(i128, u32), DomainError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DomainError::ExpressionEvaluationFailed(
            "empty decimal literal".into(),
        ));
    }
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let (whole, frac) = match unsigned.split_once('.') {
        Some((w, f)) => {
            if f.is_empty() || f.contains('.') {
                return Err(DomainError::ExpressionEvaluationFailed(format!(
                    "invalid decimal `{raw}`"
                )));
            }
            (w, f)
        }
        None => (unsigned, ""),
    };
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(DomainError::ExpressionEvaluationFailed(format!(
            "invalid decimal `{raw}`"
        )));
    }
    let scale = u32::try_from(frac.len())
        .map_err(|_| DomainError::ExpressionEvaluationFailed("decimal scale overflow".into()))?;
    let mut digits = String::with_capacity(whole.len() + frac.len() + usize::from(negative));
    if negative {
        digits.push('-');
    }
    digits.push_str(whole);
    digits.push_str(frac);
    let mantissa = digits
        .parse::<i128>()
        .map_err(|_| DomainError::ExpressionEvaluationFailed(format!("decimal overflow `{raw}`")))?;
    Ok((mantissa, scale))
}

fn pow10_i128(exp: u32) -> Result<i128, DomainError> {
    10_i128
        .checked_pow(exp)
        .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal scale overflow".into()))
}

fn rescale(mantissa: i128, from_scale: u32, to_scale: u32) -> Result<i128, DomainError> {
    if to_scale == from_scale {
        return Ok(mantissa);
    }
    let factor = pow10_i128(to_scale - from_scale)?;
    mantissa
        .checked_mul(factor)
        .ok_or_else(|| DomainError::ExpressionEvaluationFailed("decimal overflow".into()))
}

fn format_decimal(mantissa: i128, scale: u32) -> String {
    if scale == 0 {
        return mantissa.to_string();
    }
    let negative = mantissa < 0;
    let abs = mantissa.unsigned_abs().to_string();
    let scale_usize = scale as usize;
    let sign = if negative { "-" } else { "" };
    if abs.len() <= scale_usize {
        let padding = "0".repeat(scale_usize - abs.len());
        let frac = format!("{padding}{abs}");
        let trimmed = frac.trim_end_matches('0');
        if trimmed.is_empty() {
            "0".into()
        } else {
            format!("{sign}0.{trimmed}")
        }
    } else {
        let split = abs.len() - scale_usize;
        let whole = &abs[..split];
        let frac = abs[split..].trim_end_matches('0');
        if frac.is_empty() {
            format!("{sign}{whole}")
        } else {
            format!("{sign}{whole}.{frac}")
        }
    }
}
