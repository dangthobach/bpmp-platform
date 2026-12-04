//! Deterministic in-memory execution agenda inspired by Flowable's `FlowableEngineAgenda`.
//!
//! Replaces recursive or ad-hoc stack traversal with a flat, bounded FIFO operation
//! queue plus deferred end-of-command sweeps (`EvaluateInactiveJoins` and
//! `EvaluateVariableListeners`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::feel::VariableLookup;
use crate::{
    ActiveExecutionScope, DomainError, Node, NodeId, ScopeInstanceId, WorkflowDefinition,
    WorkflowValue,
};

/// Atomic execution step scheduled on the deterministic in-memory agenda.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum AgendaOperation {
    ContinueNode {
        node_id: NodeId,
        scope_id: Option<ScopeInstanceId>,
    },
    TakeOutgoingFlows {
        node_id: NodeId,
        scope_id: Option<ScopeInstanceId>,
    },
    EndExecution {
        node_id: NodeId,
        scope_id: Option<ScopeInstanceId>,
    },
    DestroyScope {
        scope_instance_id: ScopeInstanceId,
        reason: String,
    },
    PropagateError {
        from_scope_id: Option<ScopeInstanceId>,
        origin_node: NodeId,
        error_code: String,
    },
    PropagateEscalation {
        from_scope_id: Option<ScopeInstanceId>,
        origin_node: NodeId,
        escalation_code: String,
    },
    EvaluateInactiveJoins,
    EvaluateVariableListeners {
        changed_variables: BTreeSet<String>,
    },
}

/// Deterministic FIFO agenda queue with deferred post-loop operations.
#[derive(Debug, Default)]
pub struct ExecutionAgenda {
    operations: VecDeque<AgendaOperation>,
    changed_variables: BTreeSet<String>,
}

impl ExecutionAgenda {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn plan(&mut self, operation: AgendaOperation) {
        self.operations.push_back(operation);
    }

    pub fn plan_front(&mut self, operation: AgendaOperation) {
        self.operations.push_front(operation);
    }

    pub fn pop_next(&mut self) -> Option<AgendaOperation> {
        self.operations.pop_front()
    }

    pub fn record_changed_variable(&mut self, name: String) {
        self.changed_variables.insert(name);
    }

    pub fn take_changed_variables(&mut self) -> BTreeSet<String> {
        std::mem::take(&mut self.changed_variables)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }
}

/// Read-only scoped variable view walking `scope -> parent_scope -> ... -> root`.
pub struct ScopedVariableView<'a> {
    root: &'a BTreeMap<String, WorkflowValue>,
    scopes: &'a BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
    current_scope: Option<&'a ScopeInstanceId>,
}

impl<'a> ScopedVariableView<'a> {
    #[must_use]
    pub const fn new(
        root: &'a BTreeMap<String, WorkflowValue>,
        scopes: &'a BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
        current_scope: Option<&'a ScopeInstanceId>,
    ) -> Self {
        Self {
            root,
            scopes,
            current_scope,
        }
    }

    /// Materializes the flattened effective variable map for the current scope.
    #[must_use]
    pub fn flatten(&self) -> BTreeMap<String, WorkflowValue> {
        let mut chain = Vec::new();
        let mut cursor = self.current_scope;
        let mut guard = 0_usize;
        while let Some(scope_id) = cursor {
            if guard > self.scopes.len() {
                break;
            }
            guard += 1;
            let Some(scope) = self.scopes.get(scope_id) else {
                break;
            };
            chain.push(&scope.local_variables);
            cursor = scope.parent_scope_instance_id.as_ref();
        }
        let mut merged = self.root.clone();
        for local in chain.into_iter().rev() {
            merged.extend(local.clone());
        }
        merged
    }
}

impl VariableLookup for ScopedVariableView<'_> {
    fn get_variable(&self, name: &str) -> Option<&WorkflowValue> {
        let mut cursor = self.current_scope;
        let mut guard = 0_usize;
        while let Some(scope_id) = cursor {
            if guard > self.scopes.len() {
                break;
            }
            guard += 1;
            let scope = self.scopes.get(scope_id)?;
            if let Some(value) = scope.local_variables.get(name) {
                return Some(value);
            }
            cursor = scope.parent_scope_instance_id.as_ref();
        }
        self.root.get(name)
    }
}

/// Zero-allocation read-only overlay combining a higher-precedence map over a base [`VariableLookup`].
pub struct OverlayVariableView<'a, V: VariableLookup + ?Sized> {
    overlay: &'a BTreeMap<String, WorkflowValue>,
    base: &'a V,
}

impl<'a, V: VariableLookup + ?Sized> OverlayVariableView<'a, V> {
    #[must_use]
    pub const fn new(overlay: &'a BTreeMap<String, WorkflowValue>, base: &'a V) -> Self {
        Self { overlay, base }
    }
}

impl<V: VariableLookup + ?Sized> VariableLookup for OverlayVariableView<'_, V> {
    fn get_variable(&self, name: &str) -> Option<&WorkflowValue> {
        self.overlay
            .get(name)
            .or_else(|| self.base.get_variable(name))
    }
}

/// Zero-allocation read-only view overlaying standard BPMN multi-instance counters on a base lookup.
pub struct MultiInstanceCountersView<'a, V: VariableLookup + ?Sized> {
    nr_of_instances: WorkflowValue,
    nr_of_active_instances: WorkflowValue,
    nr_of_completed_instances: WorkflowValue,
    nr_of_terminated_instances: WorkflowValue,
    base: &'a V,
}

impl<'a, V: VariableLookup + ?Sized> MultiInstanceCountersView<'a, V> {
    #[must_use]
    pub const fn new(
        nr_of_instances: i64,
        nr_of_active_instances: i64,
        nr_of_completed_instances: i64,
        nr_of_terminated_instances: i64,
        base: &'a V,
    ) -> Self {
        Self {
            nr_of_instances: WorkflowValue::Integer(nr_of_instances),
            nr_of_active_instances: WorkflowValue::Integer(nr_of_active_instances),
            nr_of_completed_instances: WorkflowValue::Integer(nr_of_completed_instances),
            nr_of_terminated_instances: WorkflowValue::Integer(nr_of_terminated_instances),
            base,
        }
    }
}

impl<V: VariableLookup + ?Sized> VariableLookup for MultiInstanceCountersView<'_, V> {
    fn get_variable(&self, name: &str) -> Option<&WorkflowValue> {
        match name {
            "nrOfInstances" => Some(&self.nr_of_instances),
            "nrOfActiveInstances" => Some(&self.nr_of_active_instances),
            "nrOfCompletedInstances" => Some(&self.nr_of_completed_instances),
            "nrOfTerminatedInstances" => Some(&self.nr_of_terminated_instances),
            _ => self.base.get_variable(name),
        }
    }
}

/// Writes a variable following Flowable's `VariableScopeImpl` semantics:
/// - When `local == true` and `scope_id` is `Some`, writes directly into that scope.
/// - When `local == false`, updates the nearest enclosing scope that already defines
///   `name`, or writes to root variables if no enclosing scope defines it.
///
/// # Errors
///
/// Returns [`DomainError::ScopeInstanceNotActive`] if an explicit `scope_id` is not active.
pub fn write_scoped_variable(
    root: &mut BTreeMap<String, WorkflowValue>,
    scopes: &mut BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
    scope_id: Option<&ScopeInstanceId>,
    name: String,
    value: WorkflowValue,
    local: bool,
) -> Result<(), DomainError> {
    if let Some(target_scope_id) = scope_id {
        if !scopes.contains_key(target_scope_id) {
            return Err(DomainError::ScopeInstanceNotActive(target_scope_id.clone()));
        }
        if local {
            if let Some(scope) = scopes.get_mut(target_scope_id) {
                scope.local_variables.insert(name, value);
            }
            return Ok(());
        }
        // Walk upward to see if any active enclosing scope shadows this variable.
        let mut cursor = Some(target_scope_id.clone());
        let mut guard = 0_usize;
        let mut owning_scope = None;
        while let Some(id) = cursor.clone() {
            if guard > scopes.len() {
                break;
            }
            guard += 1;
            let Some(scope) = scopes.get(&id) else {
                break;
            };
            if scope.local_variables.contains_key(&name) {
                owning_scope = Some(id);
                break;
            }
            cursor.clone_from(&scope.parent_scope_instance_id);
        }
        if let Some(owner_id) = owning_scope
            && let Some(scope) = scopes.get_mut(&owner_id)
        {
            scope.local_variables.insert(name, value);
            return Ok(());
        }
    }
    root.insert(name, value);
    Ok(())
}

/// Computes whether any active wait-state node can still reach `join_node_id`
/// on the workflow graph without already passing through `join_node_id`.
///
/// Direct Rust adaptation of Flowable's `ExecutionGraphUtil.isReachable` used by
/// `InclusiveGatewayActivityBehavior::executeInactive`.
#[must_use]
pub fn has_reachable_active_work_for_join(
    definition: &WorkflowDefinition,
    active_nodes: &BTreeSet<NodeId>,
    join_node_id: &NodeId,
) -> bool {
    if active_nodes.is_empty() {
        return false;
    }
    let reverse_edges = build_reverse_adjacency(definition);
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    if let Some(preds) = reverse_edges.get(join_node_id) {
        for pred in preds {
            if pred != join_node_id && visited.insert(pred.clone()) {
                queue.push_back(pred.clone());
            }
        }
    }
    while let Some(current) = queue.pop_front() {
        if active_nodes.contains(&current) {
            return true;
        }
        if let Some(preds) = reverse_edges.get(&current) {
            for pred in preds {
                if pred != join_node_id && visited.insert(pred.clone()) {
                    queue.push_back(pred.clone());
                }
            }
        }
    }
    false
}

fn build_reverse_adjacency(definition: &WorkflowDefinition) -> BTreeMap<NodeId, Vec<NodeId>> {
    let mut reverse = BTreeMap::<NodeId, Vec<NodeId>>::new();
    for (node_id, node) in definition.nodes_iter() {
        for target in node.targets_vec() {
            reverse.entry(target).or_default().push(node_id.clone());
        }
        for boundary in definition.boundary_events(node_id) {
            reverse
                .entry(boundary.target.clone())
                .or_default()
                .push(node_id.clone());
        }
        if let Node::SubProcess { end, next, .. } | Node::Transaction { end, next, .. } = node {
            reverse
                .entry(next.clone())
                .or_default()
                .push(end.clone());
        }
        if let Node::AdHocSubProcess { activities, next, .. } = node {
            for activity in activities {
                reverse
                    .entry(next.clone())
                    .or_default()
                    .push(activity.clone());
            }
        }
    }
    reverse
}
