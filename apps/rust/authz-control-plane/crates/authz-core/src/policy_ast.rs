//! Pure, deterministic JSON Policy AST -> Rego v1 compiler (P1.5).
//!
//! Compiles tenant-authored `DataAccessPolicyDoc` ASTs into Rego v1 modules
//! enforcing:
//! - Default deny (`default include := false`, `default denied := false`)
//! - Explicit `DENY` wins over any `ALLOW` via `not denied`
//! - Multiple `ALLOW` policies OR-ed via separate Rego `include` rules
//! - Semantic `org_subtree_match(...)` and `org_direct_child_match(...)` predicates
//!   (no `IN (...)` descendant ID explosion)
//! - Default-deny field masking (`default masks.<resource>.<field> := {"replace": {"value": ...}}`
//!   with conditional `{}` unmask rules)
//! - Max nesting depth guard (`<= 3` levels of `AND`/`OR`)
//! - Strict identifier allowlist validation to prevent Rego injection

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::AuthzError;

/// Maximum permitted nesting depth of `AND` / `OR` boolean group nodes.
pub const MAX_NESTING_DEPTH: usize = 3;

/// Maximum total AST nodes per policy document to bound compilation cost.
pub const MAX_CONDITION_NODES: usize = 64;

/// Maximum number of elements allowed in a literal array operand.
pub const MAX_LITERAL_ARRAY_LEN: usize = 100;

const DEFAULT_PACKAGE_NAME: &str = "bpmp.data_access";
const DEFAULT_RESOURCE_TYPE: &str = "task_projections";
const DEFAULT_MASK_VALUE: &str = "***REDACTED***";

/// Reserved Rego v1 keywords rejected as bare identifiers.
const REGO_RESERVED_KEYWORDS: &[&str] = &[
    "as", "contains", "data", "default", "else", "every", "false", "if", "import", "in", "input",
    "not", "null", "package", "some", "true", "with",
];

/// Allowlisted fields accessible on `USER_CTX` (`input.user.<field>`).
const USER_CTX_ALLOWLIST: &[&str] = &[
    "branch_id",
    "capabilities",
    "clearance_level",
    "department_id",
    "email",
    "groups",
    "id",
    "managed_org_unit_ids",
    "org_unit_ids",
    "process_read_task_scopes",
    "restrictions",
    "roles",
    "sub",
    "tenant_id",
    "username",
];

/// Errors produced during JSON Policy AST validation and Rego compilation.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PolicyCompileError {
    #[error("policy condition nesting depth {actual_depth} exceeds maximum allowed depth {max_depth}")]
    MaxDepthExceeded {
        max_depth: usize,
        actual_depth: usize,
    },

    #[error("policy condition exceeds maximum allowed node count ({max_nodes})")]
    MaxNodesExceeded { max_nodes: usize },

    #[error("invalid identifier '{value}' for {context}: {reason}")]
    InvalidIdentifier {
        context: &'static str,
        value: String,
        reason: &'static str,
    },

    #[error("invalid operand for {source_name}: {reason}")]
    InvalidOperand {
        source_name: &'static str,
        reason: String,
    },

    #[error("invalid condition structure: {reason}")]
    InvalidCondition { reason: String },

    #[error("conflicting policy compilation target: {reason}")]
    ConflictingTarget { reason: String },
}

impl From<PolicyCompileError> for AuthzError {
    fn from(err: PolicyCompileError) -> Self {
        AuthzError::InvalidConditionExpr {
            reason: err.to_string(),
        }
    }
}

/// Effect of a data access policy. Explicit `DENY` always wins over `ALLOW`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PolicyEffect {
    Allow,
    Deny,
}

impl PolicyEffect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "ALLOW",
            Self::Deny => "DENY",
        }
    }
}

/// Scope describing which resources/processes/actions/roles a policy applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyScope {
    /// Target projection table / unknown root (defaults to `"task_projections"`).
    #[serde(default = "default_resource_type")]
    pub resource_type: String,
    /// Optional Rego package override (defaults to `"bpmp.data_access"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_name: Option<String>,
    /// Optional process definition keys this policy applies to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process_keys: Vec<String>,
    /// Optional BPMN task definition keys this policy applies to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_definition_keys: Vec<String>,
    /// Optional action names (e.g. `"USER_TASK:READ"`, `"USER_TASK:COMPLETE"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// Optional role codes required for this policy branch to match.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
}

impl Default for PolicyScope {
    fn default() -> Self {
        Self {
            resource_type: default_resource_type(),
            package_name: None,
            process_keys: Vec::new(),
            task_definition_keys: Vec::new(),
            actions: Vec::new(),
            roles: Vec::new(),
        }
    }
}

/// Boolean combinator for compound condition nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogicalOp {
    And,
    Or,
}

/// Supported leaf predicate operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConditionOp {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    In,
    Contains,
    InSubtreeOf,
    IsDirectChildOf,
}

/// Supported operand data sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OperandSource {
    TaskCore,
    KeyProfile,
    UserAttr,
    UserCtx,
    Literal,
}

impl OperandSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::TaskCore => "TASK_CORE",
            Self::KeyProfile => "KEY_PROFILE",
            Self::UserAttr => "USER_ATTR",
            Self::UserCtx => "USER_CTX",
            Self::Literal => "LITERAL",
        }
    }
}

/// A typed operand in a leaf predicate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operand {
    pub source: OperandSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
}

impl Operand {
    pub fn task_core(field: impl Into<String>) -> Self {
        Self {
            source: OperandSource::TaskCore,
            field: Some(field.into()),
            value: None,
        }
    }

    pub fn key_profile(field: impl Into<String>) -> Self {
        Self {
            source: OperandSource::KeyProfile,
            field: Some(field.into()),
            value: None,
        }
    }

    pub fn user_attr(field: impl Into<String>) -> Self {
        Self {
            source: OperandSource::UserAttr,
            field: Some(field.into()),
            value: None,
        }
    }

    pub fn user_ctx(field: impl Into<String>) -> Self {
        Self {
            source: OperandSource::UserCtx,
            field: Some(field.into()),
            value: None,
        }
    }

    pub fn literal(value: serde_json::Value) -> Self {
        Self {
            source: OperandSource::Literal,
            field: None,
            value: Some(value),
        }
    }
}

/// Leaf comparison predicate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredicateNode {
    #[serde(alias = "operator")]
    pub op: ConditionOp,
    #[serde(alias = "lhs")]
    pub left: Operand,
    #[serde(alias = "rhs")]
    pub right: Operand,
}

/// Recursive boolean condition AST (bounded to `MAX_NESTING_DEPTH`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConditionNode {
    Group {
        #[serde(alias = "operator")]
        op: LogicalOp,
        #[serde(alias = "conditions")]
        children: Vec<ConditionNode>,
    },
    Predicate(PredicateNode),
}

/// Default-deny field masking configuration for a single projection column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldVisibilityOverride {
    /// Replacement mask value emitted in `default masks.<resource>.<field> := {"replace": {"value": ...}}`.
    #[serde(default = "default_mask_value")]
    pub mask_value: String,
    /// Optional capability required to unmask the column (`{}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmask_capability: Option<String>,
    /// Optional role codes permitted to unmask the column (`{}`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmask_roles: Vec<String>,
    /// When `true` on an `ALLOW` policy, unmask the column whenever the policy matches (and is not denied).
    #[serde(default)]
    pub unmask_on_allow: bool,
}

impl Default for FieldVisibilityOverride {
    fn default() -> Self {
        Self {
            mask_value: default_mask_value(),
            unmask_capability: None,
            unmask_roles: Vec::new(),
            unmask_on_allow: false,
        }
    }
}

/// Canonical JSON Policy AST document compiled into Rego v1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataAccessPolicyDoc {
    pub policy_id: String,
    #[serde(default = "default_version")]
    pub version: u32,
    pub effect: PolicyEffect,
    #[serde(default)]
    pub applies_to: PolicyScope,
    pub condition_ast: ConditionNode,
    #[serde(default)]
    pub field_visibility_overrides: BTreeMap<String, FieldVisibilityOverride>,
}

fn default_version() -> u32 {
    1
}

fn default_resource_type() -> String {
    DEFAULT_RESOURCE_TYPE.to_owned()
}

fn default_mask_value() -> String {
    DEFAULT_MASK_VALUE.to_owned()
}

/// Validates a single policy document without emitting Rego.
pub fn validate_policy_doc(doc: &DataAccessPolicyDoc) -> Result<(), PolicyCompileError> {
    validate_policy_id(&doc.policy_id)?;
    if doc.version == 0 {
        return Err(PolicyCompileError::InvalidCondition {
            reason: "policy version must be >= 1".to_owned(),
        });
    }
    validate_scope(&doc.applies_to)?;
    let mut total_nodes = 0usize;
    validate_condition_node(&doc.condition_ast, 0, &mut total_nodes)?;
    for (field, rule) in &doc.field_visibility_overrides {
        validate_rego_ident("field_visibility_overrides", field)?;
        if rule.mask_value.len() > 128 {
            return Err(PolicyCompileError::InvalidCondition {
                reason: format!("mask_value for field '{field}' exceeds 128 bytes"),
            });
        }
        if let Some(cap) = &rule.unmask_capability {
            validate_scope_string("unmask_capability", cap)?;
        }
        for role in &rule.unmask_roles {
            validate_scope_string("unmask_roles", role)?;
        }
    }
    Ok(())
}

/// Compiles a single `DataAccessPolicyDoc` into a complete, deterministic Rego v1 module.
pub fn compile_policy_to_rego(doc: &DataAccessPolicyDoc) -> Result<String, PolicyCompileError> {
    compile_policies_to_rego(std::slice::from_ref(doc))
}

/// Compiles one or more `DataAccessPolicyDoc`s sharing a package/resource into a single
/// deterministic Rego v1 module enforcing:
/// - `default include := false`
/// - `default denied := false`
/// - Explicit `DENY` wins over all `ALLOW` policies (`not denied`)
/// - Multiple `ALLOW` policies OR-ed
/// - Default-deny `masks` with `replace` vs `{}`
pub fn compile_policies_to_rego(
    docs: &[DataAccessPolicyDoc],
) -> Result<String, PolicyCompileError> {
    if docs.is_empty() {
        return Err(PolicyCompileError::InvalidCondition {
            reason: "at least one policy document is required to compile Rego".to_owned(),
        });
    }

    for doc in docs {
        validate_policy_doc(doc)?;
    }

    // Sort deterministically by (policy_id, version) so compilation is order-independent.
    let mut ordered: Vec<&DataAccessPolicyDoc> = docs.iter().collect();
    ordered.sort_by(|a, b| {
        a.policy_id
            .cmp(&b.policy_id)
            .then_with(|| a.version.cmp(&b.version))
    });

    // Reject duplicate policy_ids in the same bundle.
    for pair in ordered.windows(2) {
        if pair[0].policy_id == pair[1].policy_id {
            return Err(PolicyCompileError::ConflictingTarget {
                reason: format!("duplicate policy_id '{}' in bundle", pair[0].policy_id),
            });
        }
    }

    let package_name = ordered[0]
        .applies_to
        .package_name
        .as_deref()
        .unwrap_or(DEFAULT_PACKAGE_NAME);
    let resource_type = ordered[0].applies_to.resource_type.as_str();

    for doc in ordered.iter().skip(1) {
        let doc_pkg = doc
            .applies_to
            .package_name
            .as_deref()
            .unwrap_or(DEFAULT_PACKAGE_NAME);
        if doc_pkg != package_name {
            return Err(PolicyCompileError::ConflictingTarget {
                reason: format!(
                    "policy '{}' targets package '{doc_pkg}' but bundle targets '{package_name}'",
                    doc.policy_id
                ),
            });
        }
        if doc.applies_to.resource_type != resource_type {
            return Err(PolicyCompileError::ConflictingTarget {
                reason: format!(
                    "policy '{}' targets resource_type '{}' but bundle targets '{resource_type}'",
                    doc.policy_id, doc.applies_to.resource_type
                ),
            });
        }
    }

    let mut uses_subtree = false;
    let mut uses_direct_child = false;
    for doc in &ordered {
        scan_semantic_ops(&doc.condition_ast, &mut uses_subtree, &mut uses_direct_child);
    }

    let mut out = String::new();
    writeln!(out, "package {package_name}").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "import rego.v1").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "# METADATA").unwrap();
    writeln!(out, "# scope: document").unwrap();
    writeln!(out, "# compile:").unwrap();
    writeln!(out, "#   unknowns: [\"input.{resource_type}\"]").unwrap();
    writeln!(out, "#   mask_rule: data.{package_name}.masks").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "default include := false").unwrap();
    writeln!(out, "default denied := false").unwrap();

    if uses_subtree {
        writeln!(out).unwrap();
        writeln!(
            out,
            "# Semantic org subtree predicate (kept unexpanded during Partial Evaluation)"
        )
        .unwrap();
        writeln!(out, "org_subtree_match(descendant_id, ancestor_id) if {{").unwrap();
        writeln!(out, "\tis_string(ancestor_id)").unwrap();
        writeln!(out, "\tdescendant_id == ancestor_id").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "org_subtree_match(descendant_id, ancestor_ids) if {{").unwrap();
        writeln!(out, "\tis_array(ancestor_ids)").unwrap();
        writeln!(out, "\tdescendant_id in ancestor_ids").unwrap();
        writeln!(out, "}}").unwrap();
    }

    if uses_direct_child {
        writeln!(out).unwrap();
        writeln!(
            out,
            "# Semantic direct-child org predicate (kept unexpanded during Partial Evaluation)"
        )
        .unwrap();
        writeln!(out, "org_direct_child_match(child_id, parent_id) if {{").unwrap();
        writeln!(out, "\tis_string(parent_id)").unwrap();
        writeln!(out, "\tchild_id == parent_id").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "org_direct_child_match(child_id, parent_ids) if {{").unwrap();
        writeln!(out, "\tis_array(parent_ids)").unwrap();
        writeln!(out, "\tchild_id in parent_ids").unwrap();
        writeln!(out, "}}").unwrap();
    }

    let mut helper_blocks = Vec::new();
    let mut deny_blocks = Vec::new();
    let mut allow_blocks = Vec::new();
    // field_name -> Vec<(policy_match_rule_name, PolicyEffect, &FieldVisibilityOverride)>
    let mut mask_entries: BTreeMap<&str, Vec<(String, PolicyEffect, &FieldVisibilityOverride)>> =
        BTreeMap::new();

    for doc in &ordered {
        let slug = sanitize_policy_slug(&doc.policy_id);
        let mut compiler = PolicyNodeCompiler {
            resource_type,
            slug: &slug,
            next_helper_id: 0,
            helpers: Vec::new(),
        };

        let mut scope_lines = compile_scope_predicates(&doc.applies_to, resource_type)?;
        let cond_lines = compiler.compile_conjunction(&doc.condition_ast)?;
        scope_lines.extend(cond_lines);

        let needs_match_rule = doc
            .field_visibility_overrides
            .values()
            .any(|v| v.unmask_on_allow && doc.effect == PolicyEffect::Allow);

        let match_rule_name = format!("policy_{slug}_matched");

        if needs_match_rule {
            let mut rule_buf = String::new();
            writeln!(
                rule_buf,
                "# Policy {} v{} ({})",
                doc.policy_id,
                doc.version,
                doc.effect.as_str()
            )
            .unwrap();
            writeln!(rule_buf, "{match_rule_name} if {{").unwrap();
            for line in &scope_lines {
                writeln!(rule_buf, "\t{line}").unwrap();
            }
            writeln!(rule_buf, "}}").unwrap();
            helper_blocks.push(rule_buf);
        }

        helper_blocks.extend(compiler.helpers);

        let mut head_buf = String::new();
        writeln!(
            head_buf,
            "# Policy {} v{} ({})",
            doc.policy_id,
            doc.version,
            doc.effect.as_str()
        )
        .unwrap();

        match doc.effect {
            PolicyEffect::Deny => {
                writeln!(head_buf, "denied if {{").unwrap();
                for line in &scope_lines {
                    writeln!(head_buf, "\t{line}").unwrap();
                }
                writeln!(head_buf, "}}").unwrap();
                deny_blocks.push(head_buf);
            }
            PolicyEffect::Allow => {
                writeln!(head_buf, "include if {{").unwrap();
                writeln!(head_buf, "\tnot denied").unwrap();
                if needs_match_rule {
                    writeln!(head_buf, "\t{match_rule_name}").unwrap();
                } else {
                    for line in &scope_lines {
                        writeln!(head_buf, "\t{line}").unwrap();
                    }
                }
                writeln!(head_buf, "}}").unwrap();
                allow_blocks.push(head_buf);
            }
        }

        for (field, override_rule) in &doc.field_visibility_overrides {
            mask_entries.entry(field.as_str()).or_default().push((
                match_rule_name.clone(),
                doc.effect,
                override_rule,
            ));
        }
    }

    // Emit DENY rules first so precedence is immediately clear in generated Rego.
    for block in &deny_blocks {
        writeln!(out).unwrap();
        out.push_str(block);
    }

    // Emit ALLOW rules (OR-ed by Rego semantics; every ALLOW checks `not denied`).
    for block in &allow_blocks {
        writeln!(out).unwrap();
        out.push_str(block);
    }

    // Emit compound condition helper rules.
    for block in &helper_blocks {
        writeln!(out).unwrap();
        out.push_str(block);
    }

    // Emit default-deny field visibility masks (`replace` default vs `{}` unmask).
    if !mask_entries.is_empty() {
        writeln!(out).unwrap();
        writeln!(out, "# Default-Deny Field Visibility Masks").unwrap();
        for (field, rules) in &mask_entries {
            // Deterministic default mask value from the first policy declaring this field.
            let mask_literal = encode_json_string(&rules[0].2.mask_value);
            writeln!(
                out,
                "default masks.{resource_type}.{field} := {{\"replace\": {{\"value\": {mask_literal}}}}}"
            )
            .unwrap();
        }
        for (field, rules) in &mask_entries {
            for (match_rule_name, effect, rule) in rules {
                if let Some(cap) = &rule.unmask_capability {
                    let cap_lit = encode_json_string(cap);
                    writeln!(out).unwrap();
                    writeln!(out, "masks.{resource_type}.{field} := {{}} if {{").unwrap();
                    writeln!(out, "\tnot denied").unwrap();
                    writeln!(out, "\t{cap_lit} in input.user.capabilities").unwrap();
                    writeln!(out, "}}").unwrap();
                }
                if !rule.unmask_roles.is_empty() {
                    let mut sorted_roles = rule.unmask_roles.clone();
                    sorted_roles.sort();
                    sorted_roles.dedup();
                    for role in &sorted_roles {
                        let role_lit = encode_json_string(role);
                        writeln!(out).unwrap();
                        writeln!(out, "masks.{resource_type}.{field} := {{}} if {{").unwrap();
                        writeln!(out, "\tnot denied").unwrap();
                        writeln!(out, "\t{role_lit} in input.user.roles").unwrap();
                        writeln!(out, "}}").unwrap();
                    }
                }
                if rule.unmask_on_allow && *effect == PolicyEffect::Allow {
                    writeln!(out).unwrap();
                    writeln!(out, "masks.{resource_type}.{field} := {{}} if {{").unwrap();
                    writeln!(out, "\tnot denied").unwrap();
                    writeln!(out, "\t{match_rule_name}").unwrap();
                    writeln!(out, "}}").unwrap();
                }
            }
        }
    }

    Ok(out)
}

struct PolicyNodeCompiler<'a> {
    resource_type: &'a str,
    slug: &'a str,
    next_helper_id: usize,
    helpers: Vec<String>,
}

impl<'a> PolicyNodeCompiler<'a> {
    fn alloc_helper_name(&mut self) -> String {
        self.next_helper_id += 1;
        format!("cond_{}_n{}", self.slug, self.next_helper_id)
    }

    /// Compiles a node into lines suitable for a single Rego rule body (implicit AND).
    fn compile_conjunction(
        &mut self,
        node: &ConditionNode,
    ) -> Result<Vec<String>, PolicyCompileError> {
        match node {
            ConditionNode::Predicate(pred) => {
                Ok(vec![compile_predicate(pred, self.resource_type)?])
            }
            ConditionNode::Group {
                op: LogicalOp::And,
                children,
            } => {
                let mut lines = Vec::new();
                for child in children {
                    lines.extend(self.compile_conjunction(child)?);
                }
                Ok(lines)
            }
            ConditionNode::Group {
                op: LogicalOp::Or,
                children,
            } => {
                let helper_name = self.alloc_helper_name();
                for child in children {
                    let branch_lines = self.compile_conjunction(child)?;
                    let mut buf = String::new();
                    writeln!(buf, "{helper_name} if {{").unwrap();
                    for line in branch_lines {
                        writeln!(buf, "\t{line}").unwrap();
                    }
                    writeln!(buf, "}}").unwrap();
                    self.helpers.push(buf);
                }
                Ok(vec![helper_name])
            }
        }
    }
}

fn compile_scope_predicates(
    scope: &PolicyScope,
    resource_type: &str,
) -> Result<Vec<String>, PolicyCompileError> {
    let mut lines = Vec::new();
    if !scope.actions.is_empty() {
        let mut actions = scope.actions.clone();
        actions.sort();
        actions.dedup();
        if actions.len() == 1 {
            lines.push(format!("input.action == {}", encode_json_string(&actions[0])));
        } else {
            let set_lit = encode_string_array(&actions);
            lines.push(format!("input.action in {set_lit}"));
        }
    }
    if !scope.process_keys.is_empty() {
        let mut keys = scope.process_keys.clone();
        keys.sort();
        keys.dedup();
        if keys.len() == 1 {
            lines.push(format!(
                "input.{resource_type}.process_key == {}",
                encode_json_string(&keys[0])
            ));
        } else {
            let arr_lit = encode_string_array(&keys);
            lines.push(format!("input.{resource_type}.process_key in {arr_lit}"));
        }
    }
    if !scope.task_definition_keys.is_empty() {
        let mut keys = scope.task_definition_keys.clone();
        keys.sort();
        keys.dedup();
        if keys.len() == 1 {
            lines.push(format!(
                "input.{resource_type}.task_definition_key == {}",
                encode_json_string(&keys[0])
            ));
        } else {
            let arr_lit = encode_string_array(&keys);
            lines.push(format!(
                "input.{resource_type}.task_definition_key in {arr_lit}"
            ));
        }
    }
    if !scope.roles.is_empty() {
        let mut roles = scope.roles.clone();
        roles.sort();
        roles.dedup();
        if roles.len() == 1 {
            lines.push(format!(
                "{} in input.user.roles",
                encode_json_string(&roles[0])
            ));
        } else {
            let arr_lit = encode_string_array(&roles);
            lines.push(format!("some _role in input.user.roles; _role in {arr_lit}"));
        }
    }
    Ok(lines)
}

fn compile_predicate(
    pred: &PredicateNode,
    resource_type: &str,
) -> Result<String, PolicyCompileError> {
    let lhs = compile_operand(&pred.left, resource_type)?;
    let rhs = compile_operand(&pred.right, resource_type)?;
    let expr = match pred.op {
        ConditionOp::Eq => format!("{lhs} == {rhs}"),
        ConditionOp::Neq => format!("{lhs} != {rhs}"),
        ConditionOp::Gt => format!("{lhs} > {rhs}"),
        ConditionOp::Gte => format!("{lhs} >= {rhs}"),
        ConditionOp::Lt => format!("{lhs} < {rhs}"),
        ConditionOp::Lte => format!("{lhs} <= {rhs}"),
        ConditionOp::In => format!("{lhs} in {rhs}"),
        ConditionOp::Contains => format!("{rhs} in {lhs}"),
        ConditionOp::InSubtreeOf => format!("org_subtree_match({lhs}, {rhs})"),
        ConditionOp::IsDirectChildOf => format!("org_direct_child_match({lhs}, {rhs})"),
    };
    Ok(expr)
}

fn compile_operand(operand: &Operand, resource_type: &str) -> Result<String, PolicyCompileError> {
    match operand.source {
        OperandSource::TaskCore => {
            let field = require_field(operand)?;
            Ok(format!("input.{resource_type}.{field}"))
        }
        OperandSource::KeyProfile => {
            let field = require_field(operand)?;
            Ok(format!("input.{resource_type}.{field}"))
        }
        OperandSource::UserAttr => {
            let field = require_field(operand)?;
            Ok(format!("input.user.attributes.{field}"))
        }
        OperandSource::UserCtx => {
            let field = require_field(operand)?;
            Ok(format!("input.user.{field}"))
        }
        OperandSource::Literal => {
            let value = operand
                .value
                .as_ref()
                .ok_or_else(|| PolicyCompileError::InvalidOperand {
                    source_name: "LITERAL",
                    reason: "LITERAL operand requires 'value'".to_owned(),
                })?;
            compile_literal(value)
        }
    }
}

fn compile_literal(value: &serde_json::Value) -> Result<String, PolicyCompileError> {
    match value {
        serde_json::Value::String(s) => Ok(encode_json_string(s)),
        serde_json::Value::Bool(b) => Ok(b.to_string()),
        serde_json::Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(PolicyCompileError::InvalidOperand {
                        source_name: "LITERAL",
                        reason: "non-finite number literal is not allowed".to_owned(),
                    });
                }
            }
            Ok(n.to_string())
        }
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                return Err(PolicyCompileError::InvalidOperand {
                    source_name: "LITERAL",
                    reason: "literal array must not be empty".to_owned(),
                });
            }
            if items.len() > MAX_LITERAL_ARRAY_LEN {
                return Err(PolicyCompileError::InvalidOperand {
                    source_name: "LITERAL",
                    reason: format!(
                        "literal array length {} exceeds maximum {MAX_LITERAL_ARRAY_LEN}",
                        items.len()
                    ),
                });
            }
            let mut rendered = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    serde_json::Value::String(_)
                    | serde_json::Value::Bool(_)
                    | serde_json::Value::Number(_) => {
                        rendered.push(compile_literal(item)?);
                    }
                    _ => {
                        return Err(PolicyCompileError::InvalidOperand {
                            source_name: "LITERAL",
                            reason: "literal arrays may only contain scalar primitives".to_owned(),
                        });
                    }
                }
            }
            Ok(format!("[{}]", rendered.join(", ")))
        }
        serde_json::Value::Null => Err(PolicyCompileError::InvalidOperand {
            source_name: "LITERAL",
            reason: "null literal is not allowed in policy conditions".to_owned(),
        }),
        serde_json::Value::Object(_) => Err(PolicyCompileError::InvalidOperand {
            source_name: "LITERAL",
            reason: "object literals are not allowed in policy conditions".to_owned(),
        }),
    }
}

fn scan_semantic_ops(node: &ConditionNode, uses_subtree: &mut bool, uses_direct_child: &mut bool) {
    match node {
        ConditionNode::Group { children, .. } => {
            for child in children {
                scan_semantic_ops(child, uses_subtree, uses_direct_child);
            }
        }
        ConditionNode::Predicate(pred) => match pred.op {
            ConditionOp::InSubtreeOf => *uses_subtree = true,
            ConditionOp::IsDirectChildOf => *uses_direct_child = true,
            _ => {}
        },
    }
}

fn validate_condition_node(
    node: &ConditionNode,
    group_depth: usize,
    total_nodes: &mut usize,
) -> Result<(), PolicyCompileError> {
    *total_nodes += 1;
    if *total_nodes > MAX_CONDITION_NODES {
        return Err(PolicyCompileError::MaxNodesExceeded {
            max_nodes: MAX_CONDITION_NODES,
        });
    }

    match node {
        ConditionNode::Group { children, .. } => {
            let next_depth = group_depth + 1;
            if next_depth > MAX_NESTING_DEPTH {
                return Err(PolicyCompileError::MaxDepthExceeded {
                    max_depth: MAX_NESTING_DEPTH,
                    actual_depth: next_depth,
                });
            }
            if children.is_empty() {
                return Err(PolicyCompileError::InvalidCondition {
                    reason: "logical group (AND/OR) must contain at least one child".to_owned(),
                });
            }
            for child in children {
                validate_condition_node(child, next_depth, total_nodes)?;
            }
            Ok(())
        }
        ConditionNode::Predicate(pred) => {
            validate_operand(&pred.left)?;
            validate_operand(&pred.right)?;
            if pred.left.source == OperandSource::Literal
                && pred.right.source == OperandSource::Literal
            {
                return Err(PolicyCompileError::InvalidCondition {
                    reason: "predicate cannot compare two LITERAL operands".to_owned(),
                });
            }
            Ok(())
        }
    }
}

fn validate_operand(operand: &Operand) -> Result<(), PolicyCompileError> {
    match operand.source {
        OperandSource::Literal => {
            if operand.field.is_some() {
                return Err(PolicyCompileError::InvalidOperand {
                    source_name: "LITERAL",
                    reason: "LITERAL operand must not specify 'field'".to_owned(),
                });
            }
            let value = operand
                .value
                .as_ref()
                .ok_or_else(|| PolicyCompileError::InvalidOperand {
                    source_name: "LITERAL",
                    reason: "LITERAL operand requires 'value'".to_owned(),
                })?;
            let _ = compile_literal(value)?;
            Ok(())
        }
        OperandSource::TaskCore | OperandSource::KeyProfile | OperandSource::UserAttr => {
            if operand.value.is_some() {
                return Err(PolicyCompileError::InvalidOperand {
                    source_name: operand.source.as_str(),
                    reason: "field operand must not specify 'value'".to_owned(),
                });
            }
            let field = require_field(operand)?;
            validate_rego_ident(operand.source.as_str(), field)
        }
        OperandSource::UserCtx => {
            if operand.value.is_some() {
                return Err(PolicyCompileError::InvalidOperand {
                    source_name: "USER_CTX",
                    reason: "USER_CTX operand must not specify 'value'".to_owned(),
                });
            }
            let field = require_field(operand)?;
            validate_rego_ident("USER_CTX", field)?;
            if !USER_CTX_ALLOWLIST.contains(&field) {
                return Err(PolicyCompileError::InvalidIdentifier {
                    context: "USER_CTX",
                    value: field.to_owned(),
                    reason: "field is not in the USER_CTX allowlist",
                });
            }
            Ok(())
        }
    }
}

fn require_field(operand: &Operand) -> Result<&str, PolicyCompileError> {
    operand
        .field
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PolicyCompileError::InvalidOperand {
            source_name: operand.source.as_str(),
            reason: "operand requires a non-empty 'field'".to_owned(),
        })
}

fn validate_scope(scope: &PolicyScope) -> Result<(), PolicyCompileError> {
    validate_rego_ident("applies_to.resource_type", &scope.resource_type)?;
    if let Some(pkg) = &scope.package_name {
        validate_rego_package_name(pkg)?;
    }
    for key in &scope.process_keys {
        validate_scope_string("applies_to.process_keys", key)?;
    }
    for key in &scope.task_definition_keys {
        validate_scope_string("applies_to.task_definition_keys", key)?;
    }
    for action in &scope.actions {
        validate_scope_string("applies_to.actions", action)?;
    }
    for role in &scope.roles {
        validate_scope_string("applies_to.roles", role)?;
    }
    Ok(())
}

fn validate_policy_id(id: &str) -> Result<(), PolicyCompileError> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return Err(PolicyCompileError::InvalidIdentifier {
            context: "policy_id",
            value: id.to_owned(),
            reason: "must be 1..=128 ASCII characters",
        });
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(PolicyCompileError::InvalidIdentifier {
            context: "policy_id",
            value: id.to_owned(),
            reason: "must start with an ASCII letter or digit",
        });
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(PolicyCompileError::InvalidIdentifier {
            context: "policy_id",
            value: id.to_owned(),
            reason: "may only contain ASCII letters, digits, '_', or '-'",
        });
    }
    Ok(())
}

fn validate_rego_package_name(pkg: &str) -> Result<(), PolicyCompileError> {
    if pkg.is_empty() || pkg.len() > 128 {
        return Err(PolicyCompileError::InvalidIdentifier {
            context: "applies_to.package_name",
            value: pkg.to_owned(),
            reason: "must be 1..=128 characters",
        });
    }
    for segment in pkg.split('.') {
        validate_rego_ident("applies_to.package_name", segment)?;
    }
    Ok(())
}

fn validate_rego_ident(context: &'static str, value: &str) -> Result<(), PolicyCompileError> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err(PolicyCompileError::InvalidIdentifier {
            context,
            value: value.to_owned(),
            reason: "must be 1..=64 ASCII characters",
        });
    }
    if !bytes[0].is_ascii_lowercase() {
        return Err(PolicyCompileError::InvalidIdentifier {
            context,
            value: value.to_owned(),
            reason: "must start with a lowercase ASCII letter",
        });
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
    {
        return Err(PolicyCompileError::InvalidIdentifier {
            context,
            value: value.to_owned(),
            reason: "may only contain lowercase ASCII letters, digits, or '_'",
        });
    }
    if REGO_RESERVED_KEYWORDS.contains(&value) {
        return Err(PolicyCompileError::InvalidIdentifier {
            context,
            value: value.to_owned(),
            reason: "Rego reserved keyword is not permitted as an identifier",
        });
    }
    Ok(())
}

fn validate_scope_string(context: &'static str, value: &str) -> Result<(), PolicyCompileError> {
    if value.is_empty() || value.len() > 128 {
        return Err(PolicyCompileError::InvalidIdentifier {
            context,
            value: value.to_owned(),
            reason: "must be 1..=128 characters",
        });
    }
    if !value.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.' | b'/')
    }) {
        return Err(PolicyCompileError::InvalidIdentifier {
            context,
            value: value.to_owned(),
            reason: "contains disallowed characters",
        });
    }
    Ok(())
}

fn sanitize_policy_slug(policy_id: &str) -> String {
    policy_id
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn encode_json_string(value: &str) -> String {
    serde_json::to_string(value).expect("string serialization to JSON cannot fail")
}

fn encode_string_array(values: &[String]) -> String {
    let parts: Vec<String> = values.iter().map(|s| encode_json_string(s)).collect();
    format!("[{}]", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_subtree_allow_policy() -> DataAccessPolicyDoc {
        let mut overrides = BTreeMap::new();
        overrides.insert(
            "kp_customer_national_id".to_owned(),
            FieldVisibilityOverride {
                mask_value: "XXXX-XXXX".to_owned(),
                unmask_capability: Some("KEY_PROFILE:VIEW_PII".to_owned()),
                unmask_roles: vec![],
                unmask_on_allow: false,
            },
        );
        overrides.insert(
            "slot_num_1".to_owned(),
            FieldVisibilityOverride {
                mask_value: "***".to_owned(),
                unmask_capability: Some("KEY_PROFILE:VIEW_FINANCIAL".to_owned()),
                unmask_roles: vec!["credit_auditor".to_owned()],
                unmask_on_allow: false,
            },
        );

        DataAccessPolicyDoc {
            policy_id: "pol-branch-subtree-01".to_owned(),
            version: 1,
            effect: PolicyEffect::Allow,
            applies_to: PolicyScope {
                resource_type: "task_projections".to_owned(),
                package_name: Some("tasklist.dynamic".to_owned()),
                process_keys: vec!["loan_approval".to_owned()],
                task_definition_keys: vec![],
                actions: vec!["USER_TASK:READ".to_owned()],
                roles: vec![],
            },
            condition_ast: ConditionNode::Group {
                op: LogicalOp::And,
                children: vec![
                    ConditionNode::Predicate(PredicateNode {
                        op: ConditionOp::InSubtreeOf,
                        left: Operand::task_core("org_unit_id"),
                        right: Operand::user_attr("managed_org_unit_ids"),
                    }),
                    ConditionNode::Predicate(PredicateNode {
                        op: ConditionOp::Lte,
                        left: Operand::key_profile("slot_num_1"),
                        right: Operand::user_attr("approval_limit_vnd"),
                    }),
                ],
            },
            field_visibility_overrides: overrides,
        }
    }

    #[test]
    fn compiles_allow_policy_with_semantic_subtree_and_default_deny_masks() {
        let doc = sample_subtree_allow_policy();
        let rego = compile_policy_to_rego(&doc).expect("should compile valid AST");

        assert!(rego.contains("package tasklist.dynamic"));
        assert!(rego.contains("import rego.v1"));
        assert!(rego.contains("default include := false"));
        assert!(rego.contains("default denied := false"));
        assert!(rego.contains("not denied"));
        assert!(
            rego.contains(
                "org_subtree_match(input.task_projections.org_unit_id, input.user.attributes.managed_org_unit_ids)"
            ),
            "expected semantic org_subtree_match call, got:\n{rego}"
        );
        assert!(rego.contains(
            "input.task_projections.slot_num_1 <= input.user.attributes.approval_limit_vnd"
        ));
        assert!(rego.contains(
            r#"default masks.task_projections.kp_customer_national_id := {"replace": {"value": "XXXX-XXXX"}}"#
        ));
        assert!(rego.contains(
            r#"default masks.task_projections.slot_num_1 := {"replace": {"value": "***"}}"#
        ));
        assert!(rego.contains("masks.task_projections.kp_customer_national_id := {} if {"));
        assert!(rego.contains(r#""KEY_PROFILE:VIEW_PII" in input.user.capabilities"#));
        assert!(rego.contains(r#""credit_auditor" in input.user.roles"#));
    }

    #[test]
    fn compiles_explicit_deny_precedence_and_or_ed_allow_policies() {
        let allow_a = DataAccessPolicyDoc {
            policy_id: "allow-assignee".to_owned(),
            version: 1,
            effect: PolicyEffect::Allow,
            applies_to: PolicyScope::default(),
            condition_ast: ConditionNode::Predicate(PredicateNode {
                op: ConditionOp::Eq,
                left: Operand::task_core("assignee_id"),
                right: Operand::user_ctx("id"),
            }),
            field_visibility_overrides: BTreeMap::new(),
        };

        let allow_b = DataAccessPolicyDoc {
            policy_id: "allow-candidate-group".to_owned(),
            version: 1,
            effect: PolicyEffect::Allow,
            applies_to: PolicyScope::default(),
            condition_ast: ConditionNode::Predicate(PredicateNode {
                op: ConditionOp::Contains,
                left: Operand::task_core("candidate_groups"),
                right: Operand::user_ctx("department_id"),
            }),
            field_visibility_overrides: BTreeMap::new(),
        };

        let deny_dsod = DataAccessPolicyDoc {
            policy_id: "deny-self-approval".to_owned(),
            version: 2,
            effect: PolicyEffect::Deny,
            applies_to: PolicyScope {
                actions: vec!["USER_TASK:COMPLETE".to_owned()],
                ..PolicyScope::default()
            },
            condition_ast: ConditionNode::Predicate(PredicateNode {
                op: ConditionOp::Eq,
                left: Operand::task_core("case_created_by"),
                right: Operand::user_ctx("id"),
            }),
            field_visibility_overrides: BTreeMap::new(),
        };

        let rego_1 = compile_policies_to_rego(&[allow_a.clone(), deny_dsod.clone(), allow_b.clone()])
            .expect("bundle 1 should compile");
        let rego_2 = compile_policies_to_rego(&[allow_b, allow_a, deny_dsod])
            .expect("bundle 2 should compile");

        // Compilation must be 100% deterministic regardless of input slice ordering.
        assert_eq!(rego_1, rego_2);

        // DENY rule precedes ALLOW rules and every ALLOW rule checks `not denied`.
        let deny_pos = rego_1.find("denied if {").expect("must contain denied rule");
        let first_include = rego_1
            .find("include if {")
            .expect("must contain first include rule");
        assert!(deny_pos < first_include);
        assert_eq!(rego_1.matches("include if {\n\tnot denied").count(), 2);
        assert!(rego_1.contains("input.user.department_id in input.task_projections.candidate_groups"));
    }

    #[test]
    fn enforces_max_nesting_depth_of_three() {
        let leaf = ConditionNode::Predicate(PredicateNode {
            op: ConditionOp::Eq,
            left: Operand::task_core("status"),
            right: Operand::literal(json!("OPEN")),
        });

        // Depth 3: AND -> OR -> AND -> leaf (allowed)
        let depth_3 = ConditionNode::Group {
            op: LogicalOp::And,
            children: vec![ConditionNode::Group {
                op: LogicalOp::Or,
                children: vec![ConditionNode::Group {
                    op: LogicalOp::And,
                    children: vec![leaf.clone()],
                }],
            }],
        };

        let doc_ok = DataAccessPolicyDoc {
            policy_id: "depth-3-ok".to_owned(),
            version: 1,
            effect: PolicyEffect::Allow,
            applies_to: PolicyScope::default(),
            condition_ast: depth_3.clone(),
            field_visibility_overrides: BTreeMap::new(),
        };
        let rego = compile_policy_to_rego(&doc_ok).expect("depth 3 must be allowed");
        assert!(rego.contains("cond_depth_3_ok_n1 if {"));

        // Depth 4: OR -> AND -> OR -> AND -> leaf (rejected)
        let depth_4 = ConditionNode::Group {
            op: LogicalOp::Or,
            children: vec![depth_3],
        };
        let doc_too_deep = DataAccessPolicyDoc {
            policy_id: "depth-4-fail".to_owned(),
            version: 1,
            effect: PolicyEffect::Allow,
            applies_to: PolicyScope::default(),
            condition_ast: depth_4,
            field_visibility_overrides: BTreeMap::new(),
        };
        let err = compile_policy_to_rego(&doc_too_deep).expect_err("depth 4 must fail");
        assert_eq!(
            err,
            PolicyCompileError::MaxDepthExceeded {
                max_depth: 3,
                actual_depth: 4,
            }
        );
    }

    #[test]
    fn rejects_rego_injection_attempts_in_identifiers() {
        let injection_cases = [
            "org_unit_id; include := true #",
            "org_unit_id\ninclude := true",
            "foo.bar",
            "default",
            "import",
            "UPPERCASE",
            "123abc",
            "",
        ];

        for bad in injection_cases {
            let doc = DataAccessPolicyDoc {
                policy_id: "inject-test".to_owned(),
                version: 1,
                effect: PolicyEffect::Allow,
                applies_to: PolicyScope::default(),
                condition_ast: ConditionNode::Predicate(PredicateNode {
                    op: ConditionOp::Eq,
                    left: Operand::task_core(bad),
                    right: Operand::literal(json!("x")),
                }),
                field_visibility_overrides: BTreeMap::new(),
            };
            assert!(
                compile_policy_to_rego(&doc).is_err(),
                "expected injection payload '{bad}' to be rejected"
            );
        }

        // Disallowed USER_CTX field
        let bad_ctx = DataAccessPolicyDoc {
            policy_id: "bad-ctx".to_owned(),
            version: 1,
            effect: PolicyEffect::Allow,
            applies_to: PolicyScope::default(),
            condition_ast: ConditionNode::Predicate(PredicateNode {
                op: ConditionOp::Eq,
                left: Operand::task_core("status"),
                right: Operand::user_ctx("secret_token"),
            }),
            field_visibility_overrides: BTreeMap::new(),
        };
        assert!(matches!(
            compile_policy_to_rego(&bad_ctx),
            Err(PolicyCompileError::InvalidIdentifier {
                context: "USER_CTX",
                ..
            })
        ));
    }

    #[test]
    fn supports_all_operators_and_json_roundtrip() {
        let json_doc = json!({
            "policy_id": "all_ops_01",
            "version": 3,
            "effect": "ALLOW",
            "applies_to": {
                "resource_type": "task_projections",
                "actions": ["USER_TASK:READ"]
            },
            "condition_ast": {
                "op": "AND",
                "children": [
                    {
                        "op": "IS_DIRECT_CHILD_OF",
                        "left": { "source": "TASK_CORE", "field": "org_unit_id" },
                        "right": { "source": "USER_ATTR", "field": "branch_root" }
                    },
                    {
                        "op": "IN",
                        "left": { "source": "TASK_CORE", "field": "status" },
                        "right": { "source": "LITERAL", "value": ["OPEN", "CLAIMED"] }
                    },
                    {
                        "op": "NEQ",
                        "left": { "source": "TASK_CORE", "field": "classification" },
                        "right": { "source": "LITERAL", "value": "RESTRICTED" }
                    },
                    {
                        "op": "GTE",
                        "left": { "source": "KEY_PROFILE", "field": "slot_num_1" },
                        "right": { "source": "LITERAL", "value": 1000 }
                    },
                    {
                        "op": "LT",
                        "left": { "source": "KEY_PROFILE", "field": "slot_num_1" },
                        "right": { "source": "LITERAL", "value": 500000 }
                    },
                    {
                        "op": "GT",
                        "left": { "source": "TASK_CORE", "field": "priority" },
                        "right": { "source": "LITERAL", "value": 0 }
                    }
                ]
            },
            "field_visibility_overrides": {
                "slot_num_1": {
                    "mask_value": "***",
                    "unmask_on_allow": true
                }
            }
        });

        let doc: DataAccessPolicyDoc =
            serde_json::from_value(json_doc).expect("JSON AST should deserialize");
        let rego = compile_policy_to_rego(&doc).expect("all operators should compile");

        assert!(rego.contains(
            "org_direct_child_match(input.task_projections.org_unit_id, input.user.attributes.branch_root)"
        ));
        assert!(rego.contains(r#"input.task_projections.status in ["OPEN", "CLAIMED"]"#));
        assert!(rego.contains(r#"input.task_projections.classification != "RESTRICTED""#));
        assert!(rego.contains("input.task_projections.slot_num_1 >= 1000"));
        assert!(rego.contains("input.task_projections.slot_num_1 < 500000"));
        assert!(rego.contains("input.task_projections.priority > 0"));
        assert!(rego.contains("policy_all_ops_01_matched if {"));
        assert!(rego.contains("masks.task_projections.slot_num_1 := {} if {\n\tnot denied\n\tpolicy_all_ops_01_matched\n}"));
    }
}
