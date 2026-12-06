use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::feel::FeelExpr;
use crate::{
    CaseModelId, NodeId, ProjectId, ScopeInstanceId, TenantId, WorkflowType, WorkflowVersion,
};

use super::errors::DomainError;
use super::types::{
    BoundaryEventDefinition, BoundaryTrigger, CaseDefinition, CollectOperator, ComparisonOperator,
    CompilationProfile, DecisionTable, ExtensionProperty, GatewayCoverage, GatewayCoverageDomain,
    GuardExpression, GuardedTransition, HitPolicy, InstanceState, IntegerInterval,
    LifecycleListener, Node, NodeExecutionMetadata, WorkflowDefinition, WorkflowExecutionContracts,
    WorkflowValue, WorkflowValueType,
};

impl WorkflowDefinition {
    /// Builds a workflow definition after structural and reachability validation.
    ///
    /// # Errors
    ///
    /// Returns a [`DomainError`] for duplicate, missing, invalid, or unreachable nodes.
    pub fn new(
        tenant_id: TenantId,
        workflow_type: WorkflowType,
        workflow_version: WorkflowVersion,
        start_node: NodeId,
        nodes: impl IntoIterator<Item = (NodeId, Node)>,
    ) -> Result<Self, DomainError> {
        Self::new_with_decisions(
            tenant_id,
            workflow_type,
            workflow_version,
            start_node,
            nodes,
            std::iter::empty(),
        )
    }

    /// Builds a workflow definition with embedded pure decision tables.
    ///
    /// # Errors
    ///
    /// Returns a [`DomainError`] for invalid graph or decision-table shape.
    pub fn new_with_decisions(
        tenant_id: TenantId,
        workflow_type: WorkflowType,
        workflow_version: WorkflowVersion,
        start_node: NodeId,
        nodes: impl IntoIterator<Item = (NodeId, Node)>,
        decision_tables: impl IntoIterator<Item = DecisionTable>,
    ) -> Result<Self, DomainError> {
        Self::new_with_execution_contracts(
            tenant_id,
            workflow_type,
            workflow_version,
            start_node,
            nodes,
            decision_tables,
            WorkflowExecutionContracts::default(),
        )
    }

    /// Builds a workflow definition with embedded decisions and boundary events.
    ///
    /// # Errors
    ///
    /// Returns a [`DomainError`] for invalid graph, decision, owner, or target data.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn new_with_execution_contracts(
        tenant_id: TenantId,
        workflow_type: WorkflowType,
        workflow_version: WorkflowVersion,
        start_node: NodeId,
        nodes: impl IntoIterator<Item = (NodeId, Node)>,
        decision_tables: impl IntoIterator<Item = DecisionTable>,
        contracts: WorkflowExecutionContracts,
    ) -> Result<Self, DomainError> {
        let WorkflowExecutionContracts {
            boundary_events,
            node_metadata,
            properties,
            case_models,
            compilation_profile,
            process_listeners,
            conditional_triggers,
        } = contracts;
        validate_lifecycle_listeners(&process_listeners)?;
        let mut indexed = BTreeMap::new();
        for (node_id, node) in nodes {
            if indexed.insert(node_id.clone(), node).is_some() {
                return Err(DomainError::DuplicateNode(node_id));
            }
        }
        let mut indexed_tables = BTreeMap::new();
        for table in decision_tables {
            validate_decision_table(&table)?;
            if indexed_tables.insert(table.id.clone(), table).is_some() {
                return Err(DomainError::DuplicateDecisionTable);
            }
        }

        if !matches!(indexed.get(&start_node), Some(Node::Start { .. })) {
            return Err(DomainError::InvalidStartNode(start_node));
        }

        for (node_id, node) in &indexed {
            validate_gateway_node(node_id, node, &indexed, compilation_profile)?;
            if let Node::DecisionTask {
                decision_table_id, ..
            } = node
                && !indexed_tables.contains_key(decision_table_id)
            {
                return Err(DomainError::MissingDecisionTable(decision_table_id.clone()));
            }
            for next in node.targets() {
                if !indexed.contains_key(next) {
                    return Err(DomainError::MissingTransitionTarget {
                        source_node: node_id.clone(),
                        target: next.clone(),
                    });
                }
                let enters_owned_start = matches!(
                    node,
                    Node::SubProcess { start, .. }
                        | Node::Transaction { start, .. }
                        | Node::EventSubProcess { start, .. }
                        if start == next
                );
                if matches!(indexed.get(next), Some(Node::Start { .. })) && !enters_owned_start {
                    return Err(DomainError::TransitionToStartNode(next.clone()));
                }
            }
        }

        let mut indexed_boundaries = BTreeMap::<NodeId, Vec<BoundaryEventDefinition>>::new();
        let mut boundary_ids = BTreeSet::new();
        for (owner, boundary) in boundary_events {
            if !indexed.contains_key(&owner) {
                return Err(DomainError::UnknownBoundaryOwner(owner));
            }
            if !indexed.contains_key(&boundary.target) {
                return Err(DomainError::MissingTransitionTarget {
                    source_node: owner,
                    target: boundary.target,
                });
            }
            if !boundary_ids.insert(boundary.id.clone()) {
                return Err(DomainError::DuplicateBoundaryEvent(boundary.id));
            }
            indexed_boundaries.entry(owner).or_default().push(boundary);
        }
        let mut indexed_metadata = BTreeMap::new();
        for (owner, metadata) in node_metadata {
            if !indexed.contains_key(&owner) {
                return Err(DomainError::UnknownNodeMetadataOwner(owner));
            }
            if metadata.multi_instance.is_some()
                && !matches!(
                    indexed.get(&owner),
                    Some(
                        Node::ServiceTask { .. }
                            | Node::UserTask { .. }
                            | Node::ScriptTask { .. }
                            | Node::CallActivity { .. }
                            | Node::SubProcess { .. }
                            | Node::Transaction { .. }
                    )
                )
            {
                return Err(DomainError::InvalidMultiInstance {
                    node: owner,
                    detail: "runtime multi-instance is supported only for service, user, script, call, subprocess, and transaction activities".into(),
                });
            }
            validate_node_metadata(&owner, &metadata)?;
            if indexed_metadata.insert(owner.clone(), metadata).is_some() {
                return Err(DomainError::DuplicateNodeMetadata(owner));
            }
        }
        validate_scope_ownership(&indexed, &indexed_metadata)?;
        validate_extension_properties(&properties)?;
        let mut indexed_case_models = BTreeMap::new();
        for model in case_models {
            validate_case_definition(&model)?;
            if indexed_case_models
                .insert(model.id.clone(), model)
                .is_some()
            {
                return Err(DomainError::DuplicateCaseModel);
            }
        }
        let definition = Self {
            tenant_id,
            project_id: None,
            workflow_type,
            workflow_version,
            start_node,
            compilation_profile,
            nodes: indexed,
            decision_tables: indexed_tables,
            boundary_events: indexed_boundaries,
            node_metadata: indexed_metadata,
            properties,
            case_models: indexed_case_models,
            process_listeners,
            conditional_triggers,
        };
        definition.validate_reachability()?;
        Ok(definition)
    }

    #[must_use]
    pub const fn project_id(&self) -> Option<&ProjectId> {
        self.project_id.as_ref()
    }

    #[must_use]
    pub fn with_project_id(mut self, project_id: ProjectId) -> Self {
        self.project_id = Some(project_id);
        self
    }

    #[must_use]
    pub const fn compilation_profile(&self) -> CompilationProfile {
        self.compilation_profile
    }

    #[must_use]
    pub fn process_listeners(&self) -> &[LifecycleListener] {
        &self.process_listeners
    }

    #[must_use]
    pub fn conditional_expr(&self, subscription_id: &NodeId) -> Option<&FeelExpr> {
        self.conditional_triggers.get(subscription_id)
    }

    pub(crate) fn nodes_iter(&self) -> impl Iterator<Item = (&NodeId, &Node)> {
        self.nodes.iter()
    }

    pub(super) fn event_subprocesses_for_scope(
        &self,
        parent_scope_node: Option<&NodeId>,
    ) -> Vec<(&NodeId, bool, &BoundaryTrigger)> {
        self.nodes
            .iter()
            .filter_map(|(id, node)| {
                let Node::EventSubProcess {
                    interrupt_parent_scope,
                    trigger,
                    ..
                } = node
                else {
                    return None;
                };
                if self.owner_scope_id(id) == parent_scope_node {
                    Some((id, *interrupt_parent_scope, trigger))
                } else {
                    None
                }
            })
            .collect()
    }

    fn validate_reachability(&self) -> Result<(), DomainError> {
        let mut visited = BTreeSet::new();
        let mut pending = VecDeque::from([self.start_node.clone()]);
        // Root-level event sub-processes are triggered asynchronously while the process is active.
        for (event_sub_id, _, _) in self.event_subprocesses_for_scope(None) {
            pending.push_back(event_sub_id.clone());
        }
        while let Some(node_id) = pending.pop_front() {
            if !visited.insert(node_id.clone()) {
                continue;
            }
            if let Some(node) = self.nodes.get(&node_id) {
                pending.extend(node.targets().cloned());
                if matches!(
                    node,
                    Node::SubProcess { .. }
                        | Node::Transaction { .. }
                        | Node::EventSubProcess { .. }
                        | Node::AdHocSubProcess { .. }
                ) {
                    for (event_sub_id, _, _) in self.event_subprocesses_for_scope(Some(&node_id)) {
                        pending.push_back(event_sub_id.clone());
                    }
                }
            }
            if let Some(boundaries) = self.boundary_events.get(&node_id) {
                pending.extend(boundaries.iter().map(|boundary| boundary.target.clone()));
            }
        }
        if let Some(unreachable) = self.nodes.keys().find(|id| !visited.contains(*id)) {
            return Err(DomainError::UnreachableNode(unreachable.clone()));
        }
        Ok(())
    }

    pub(super) fn node(&self, node_id: &NodeId) -> Result<&Node, DomainError> {
        self.nodes
            .get(node_id)
            .ok_or_else(|| DomainError::UnknownNode(node_id.clone()))
    }

    pub fn node_execution_metadata(&self, node_id: &NodeId) -> Option<&NodeExecutionMetadata> {
        self.node_metadata.get(node_id)
    }

    pub(super) fn owner_scope_id(&self, node_id: &NodeId) -> Option<&NodeId> {
        self.node_metadata
            .get(node_id)
            .and_then(|metadata| metadata.owner_scope_id.as_ref())
    }

    pub(super) fn sub_process_exit(&self, scope_node_id: &NodeId) -> Result<&NodeId, DomainError> {
        match self.node(scope_node_id)? {
            Node::SubProcess { next, .. }
            | Node::Transaction { next, .. }
            | Node::AdHocSubProcess { next, .. } => Ok(next),
            _ => Err(DomainError::InvalidScopeOwner(scope_node_id.clone())),
        }
    }

    pub(super) fn active_scope_for_node(
        &self,
        state: &InstanceState,
        node_id: &NodeId,
    ) -> Result<Option<ScopeInstanceId>, DomainError> {
        let Some(owner_scope_id) = self.owner_scope_id(node_id) else {
            return Ok(None);
        };
        let mut matches = state
            .active_scopes
            .iter()
            .filter(|(_, scope)| &scope.scope_node_id == owner_scope_id)
            .map(|(scope_instance_id, _)| scope_instance_id.clone());
        let found = matches.next();
        if found.is_some() && matches.next().is_some() {
            return Err(DomainError::AmbiguousActiveScope(owner_scope_id.clone()));
        }
        found
            .map(Some)
            .ok_or_else(|| DomainError::ScopeNotActive(owner_scope_id.clone()))
    }

    pub fn properties(&self) -> &[ExtensionProperty] {
        &self.properties
    }

    /// Resolves a validated compiled CMMN model.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::UnknownCaseModel`] when the model is absent.
    pub fn case_model(&self, id: &CaseModelId) -> Result<&CaseDefinition, DomainError> {
        self.case_models
            .get(id)
            .ok_or_else(|| DomainError::UnknownCaseModel(id.clone()))
    }

    pub fn boundary_events(&self, node_id: &NodeId) -> &[BoundaryEventDefinition] {
        self.boundary_events.get(node_id).map_or(&[], Vec::as_slice)
    }

    pub(super) fn boundary_event(
        &self,
        boundary_event_id: &NodeId,
    ) -> Option<(&NodeId, &BoundaryEventDefinition)> {
        self.boundary_events.iter().find_map(|(owner, boundaries)| {
            boundaries
                .iter()
                .find(|boundary| &boundary.id == boundary_event_id)
                .map(|boundary| (owner, boundary))
        })
    }
}

fn validate_case_definition(model: &CaseDefinition) -> Result<(), DomainError> {
    let sentry_ids = model
        .sentries
        .iter()
        .map(|sentry| sentry.id.clone())
        .collect::<BTreeSet<_>>();
    if sentry_ids.len() != model.sentries.len() {
        return Err(DomainError::DuplicateCaseSentry(model.id.clone()));
    }
    let mut plan_item_ids = BTreeSet::new();
    for stage in &model.stages {
        if !plan_item_ids.insert(stage.id.clone()) {
            return Err(DomainError::DuplicateCasePlanItem(stage.id.clone()));
        }
        for sentry_id in stage.entry_sentry_ids.iter().chain(&stage.exit_sentry_ids) {
            if !sentry_ids.contains(sentry_id) {
                return Err(DomainError::UnknownCaseSentry {
                    model: model.id.clone(),
                    sentry: sentry_id.clone(),
                });
            }
        }
    }
    for milestone in &model.milestones {
        if !plan_item_ids.insert(milestone.id.clone()) {
            return Err(DomainError::DuplicateCasePlanItem(milestone.id.clone()));
        }
        for sentry_id in &milestone.entry_sentry_ids {
            if !sentry_ids.contains(sentry_id) {
                return Err(DomainError::UnknownCaseSentry {
                    model: model.id.clone(),
                    sentry: sentry_id.clone(),
                });
            }
        }
    }
    Ok(())
}

fn validate_lifecycle_listeners(listeners: &[LifecycleListener]) -> Result<(), DomainError> {
    for listener in listeners {
        if listener.implementation_ref.trim().is_empty() {
            return Err(DomainError::InvalidLifecycleListener);
        }
    }
    Ok(())
}

fn validate_node_metadata(
    owner: &NodeId,
    metadata: &NodeExecutionMetadata,
) -> Result<(), DomainError> {
    validate_extension_properties(&metadata.properties)?;
    validate_lifecycle_listeners(&metadata.listeners)?;
    if metadata.multi_instance.is_some() && metadata.standard_loop.is_some() {
        return Err(DomainError::ConflictingLoopCharacteristics(owner.clone()));
    }
    let Some(spec) = &metadata.multi_instance else {
        return Ok(());
    };
    if spec.collection_expression.is_none() && spec.cardinality_expression.is_none() {
        return Err(DomainError::InvalidMultiInstance {
            node: owner.clone(),
            detail: "collection or cardinality expression is required".into(),
        });
    }
    if spec.collection_expression.is_some() && spec.item_variable.is_none() {
        return Err(DomainError::InvalidMultiInstance {
            node: owner.clone(),
            detail: "collection iteration requires an item variable".into(),
        });
    }
    if spec.max_parallelism == Some(0) {
        return Err(DomainError::InvalidMultiInstance {
            node: owner.clone(),
            detail: "max parallelism must be greater than zero".into(),
        });
    }
    for agg in &spec.aggregations {
        if agg.target_variable.trim().is_empty() {
            return Err(DomainError::InvalidMultiInstance {
                node: owner.clone(),
                detail: "variable aggregation requires a non-empty target variable".into(),
            });
        }
        if agg
            .source_variable
            .as_deref()
            .is_none_or(|src| src.trim().is_empty())
            && agg.fields.is_empty()
        {
            return Err(DomainError::InvalidMultiInstance {
                node: owner.clone(),
                detail: "variable aggregation requires either source_variable or field mappings"
                    .into(),
            });
        }
    }
    Ok(())
}

fn validate_scope_ownership(
    nodes: &BTreeMap<NodeId, Node>,
    metadata: &BTreeMap<NodeId, NodeExecutionMetadata>,
) -> Result<(), DomainError> {
    for (node_id, node_metadata) in metadata {
        if let Some(owner) = &node_metadata.owner_scope_id
            && !matches!(
                nodes.get(owner),
                Some(
                    Node::SubProcess { .. }
                        | Node::Transaction { .. }
                        | Node::EventSubProcess { .. }
                        | Node::AdHocSubProcess { .. }
                )
            )
        {
            return Err(DomainError::InvalidScopeOwner(owner.clone()));
        }
        if node_metadata.owner_scope_id.as_ref() == Some(node_id) {
            return Err(DomainError::RecursiveScopeOwnership(node_id.clone()));
        }
    }
    for (scope_node_id, node) in nodes {
        match node {
            Node::SubProcess { start, end, .. }
            | Node::Transaction { start, end, .. }
            | Node::EventSubProcess { start, end, .. } => {
                for child in [start, end] {
                    if metadata
                        .get(child)
                        .and_then(|item| item.owner_scope_id.as_ref())
                        != Some(scope_node_id)
                    {
                        return Err(DomainError::ScopeBoundaryOwnershipMismatch {
                            scope: scope_node_id.clone(),
                            child: child.clone(),
                        });
                    }
                }
            }
            Node::AdHocSubProcess { activities, .. } => {
                for child in activities {
                    if metadata
                        .get(child)
                        .and_then(|item| item.owner_scope_id.as_ref())
                        != Some(scope_node_id)
                    {
                        return Err(DomainError::ScopeBoundaryOwnershipMismatch {
                            scope: scope_node_id.clone(),
                            child: child.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_extension_properties(properties: &[ExtensionProperty]) -> Result<(), DomainError> {
    let mut keys = BTreeSet::new();
    for property in properties {
        if property.namespace_uri.trim().is_empty()
            || property.element_name.trim().is_empty()
            || property.name.trim().is_empty()
        {
            return Err(DomainError::InvalidExtensionProperty);
        }
        if !keys.insert((
            property.namespace_uri.as_str(),
            property.element_name.as_str(),
            property.name.as_str(),
        )) {
            return Err(DomainError::DuplicateExtensionProperty);
        }
    }
    Ok(())
}

fn validate_gateway_node(
    node_id: &NodeId,
    node: &Node,
    indexed: &BTreeMap<NodeId, Node>,
    profile: CompilationProfile,
) -> Result<(), DomainError> {
    match node {
        Node::ExclusiveGateway {
            transitions,
            coverage,
        } => validate_gateway(node_id, transitions, coverage.as_ref(), profile),
        Node::ParallelSplit { targets, join } => {
            validate_parallel_split(node_id, targets)?;
            reciprocal_pair(
                indexed.get(join),
                |paired| matches!(paired, Node::ParallelJoin { split, .. } if split == node_id),
                node_id,
                join,
            )
        }
        Node::ParallelJoin { split, .. } => reciprocal_pair(
            indexed.get(split),
            |paired| matches!(paired, Node::ParallelSplit { join, .. } if join == node_id),
            node_id,
            split,
        ),
        Node::InclusiveSplit {
            transitions,
            coverage,
            join,
        } => {
            validate_inclusive_gateway(node_id, transitions, coverage.as_ref(), profile)?;
            if let Some(join_id) = join {
                reciprocal_pair(
                    indexed.get(join_id),
                    |paired| {
                        matches!(paired, Node::InclusiveJoin { split: Some(split), .. } if split == node_id)
                    },
                    node_id,
                    join_id,
                )
            } else if profile == CompilationProfile::Standard {
                Ok(())
            } else {
                Err(DomainError::InvalidGatewayPair {
                    gateway: node_id.clone(),
                    paired: node_id.clone(),
                })
            }
        }
        Node::InclusiveJoin { split, .. } => {
            if let Some(split_id) = split {
                reciprocal_pair(
                    indexed.get(split_id),
                    |paired| {
                        matches!(paired, Node::InclusiveSplit { join: Some(join), .. } if join == node_id)
                    },
                    node_id,
                    split_id,
                )
            } else if profile == CompilationProfile::Standard {
                Ok(())
            } else {
                Err(DomainError::InvalidGatewayPair {
                    gateway: node_id.clone(),
                    paired: node_id.clone(),
                })
            }
        }
        Node::EventBasedGateway { branches } => {
            if branches.len() < 2 {
                return Err(DomainError::GatewayRequiresBranches(node_id.clone()));
            }
            let mut catch_ids = BTreeSet::new();
            for branch in branches {
                if !catch_ids.insert(branch.catch_node_id.clone()) {
                    return Err(DomainError::DuplicateBoundaryEvent(
                        branch.catch_node_id.clone(),
                    ));
                }
            }
            Ok(())
        }
        Node::Start { .. }
        | Node::ServiceTask { .. }
        | Node::UserTask { .. }
        | Node::ScriptTask { .. }
        | Node::DecisionTask { .. }
        | Node::CallActivity { .. }
        | Node::SubProcess { .. }
        | Node::Transaction { .. }
        | Node::EventSubProcess { .. }
        | Node::AdHocSubProcess { .. }
        | Node::IntermediateCatchEvent { .. }
        | Node::IntermediateThrowEvent { .. }
        | Node::ReceiveTask { .. }
        | Node::ManualTask { .. }
        | Node::End
        | Node::TypedEnd { .. } => Ok(()),
    }
}

fn reciprocal_pair(
    paired_node: Option<&Node>,
    predicate: impl FnOnce(&Node) -> bool,
    gateway: &NodeId,
    paired: &NodeId,
) -> Result<(), DomainError> {
    if paired_node.is_some_and(predicate) {
        Ok(())
    } else {
        Err(DomainError::InvalidGatewayPair {
            gateway: gateway.clone(),
            paired: paired.clone(),
        })
    }
}

fn validate_gateway(
    node_id: &NodeId,
    transitions: &[GuardedTransition],
    coverage: Option<&GatewayCoverage>,
    profile: CompilationProfile,
) -> Result<(), DomainError> {
    if transitions.len() == 1 && profile == CompilationProfile::Standard && transitions[0].is_default()
    {
        return Ok(());
    }
    if transitions.len() < 2 {
        return Err(DomainError::GatewayRequiresBranches(node_id.clone()));
    }
    let defaults = transitions
        .iter()
        .filter(|transition| transition.is_default())
        .count();
    match defaults {
        0 => {
            if let Some(coverage) = coverage {
                validate_gateway_coverage(node_id, transitions, coverage)?;
            } else if profile != CompilationProfile::Standard {
                return Err(DomainError::GatewayRequiresDefaultOrCoverage(
                    node_id.clone(),
                ));
            }
        }
        1 => {
            if coverage.is_some() {
                return Err(DomainError::GatewayCoverageWithDefault(node_id.clone()));
            }
        }
        actual => {
            return Err(DomainError::GatewayRequiresOneDefault {
                gateway: node_id.clone(),
                actual,
            });
        }
    }
    let mut targets = BTreeSet::new();
    if let Some(duplicate) = transitions
        .iter()
        .map(|transition| &transition.target)
        .find(|target| !targets.insert((*target).clone()))
    {
        return Err(DomainError::DuplicateGatewayTarget {
            gateway: node_id.clone(),
            target: duplicate.clone(),
        });
    }
    Ok(())
}

fn validate_decision_table(table: &DecisionTable) -> Result<(), DomainError> {
    if table.id.trim().is_empty() {
        return Err(DomainError::InvalidDecisionTable {
            table_id: table.id.clone(),
            detail: "decision table id is empty".into(),
        });
    }
    if table.inputs.is_empty() || table.outputs.is_empty() {
        return Err(DomainError::InvalidDecisionTable {
            table_id: table.id.clone(),
            detail: "decision table must declare inputs and outputs".into(),
        });
    }
    if let HitPolicy::Collect(
        CollectOperator::Sum | CollectOperator::Min | CollectOperator::Max,
    ) = table.hit_policy
        && (table.outputs.len() != 1 || table.outputs[0].value_type != WorkflowValueType::Integer)
    {
        return Err(DomainError::InvalidDecisionTable {
            table_id: table.id.clone(),
            detail: "numeric COLLECT operators (SUM/MIN/MAX) require a single integer output"
                .into(),
        });
    }
    for rule in &table.rules {
        if rule.input_tests.len() != table.inputs.len() {
            return Err(DomainError::InvalidDecisionTable {
                table_id: table.id.clone(),
                detail: format!("rule {} input count does not match table inputs", rule.id),
            });
        }
        if rule.output_values.len() != table.outputs.len() {
            return Err(DomainError::InvalidDecisionTable {
                table_id: table.id.clone(),
                detail: format!("rule {} output count does not match table outputs", rule.id),
            });
        }
        for (value, output) in rule.output_values.iter().zip(&table.outputs) {
            if !output.value_type.matches(value) {
                return Err(DomainError::InvalidDecisionTable {
                    table_id: table.id.clone(),
                    detail: format!("rule {} output {} has wrong type", rule.id, output.name),
                });
            }
        }
    }
    Ok(())
}

fn validate_gateway_coverage(
    node_id: &NodeId,
    transitions: &[GuardedTransition],
    coverage: &GatewayCoverage,
) -> Result<(), DomainError> {
    if matches!(coverage.domain, GatewayCoverageDomain::Symbolic) {
        if transitions.iter().any(GuardedTransition::is_default) {
            return Err(DomainError::InvalidGatewayCoverage {
                gateway: node_id.clone(),
                detail: "symbolic coverage cannot be combined with default branches".into(),
            });
        }
        if transitions
            .iter()
            .any(|transition| transition.guard.is_some() == transition.expression.is_some())
        {
            return Err(DomainError::InvalidGatewayCoverage {
                gateway: node_id.clone(),
                detail: "each symbolic branch must contain exactly one guard representation".into(),
            });
        }
        return Ok(());
    }
    if coverage.variable.trim().is_empty() {
        return Err(DomainError::InvalidGatewayCoverage {
            gateway: node_id.clone(),
            detail: "coverage variable is empty".into(),
        });
    }
    if transitions.iter().any(GuardedTransition::is_default) {
        return Err(DomainError::InvalidGatewayCoverage {
            gateway: node_id.clone(),
            detail: "coverage proof cannot be combined with default branches".into(),
        });
    }
    let guards = transitions
        .iter()
        .map(|transition| transition.guard.as_ref().expect("checked above"))
        .collect::<Vec<_>>();
    if guards
        .iter()
        .any(|guard| guard.variable != coverage.variable)
    {
        return Err(DomainError::InvalidGatewayCoverage {
            gateway: node_id.clone(),
            detail: "all covered guards must use the coverage variable".into(),
        });
    }
    match &coverage.domain {
        GatewayCoverageDomain::Boolean => validate_boolean_coverage(node_id, &guards),
        GatewayCoverageDomain::Enum { values } => validate_enum_coverage(node_id, &guards, values),
        GatewayCoverageDomain::Integer { intervals } => {
            validate_integer_coverage(node_id, &guards, intervals)
        }
        GatewayCoverageDomain::Symbolic => unreachable!("handled above"),
    }
}

fn validate_boolean_coverage(
    node_id: &NodeId,
    guards: &[&GuardExpression],
) -> Result<(), DomainError> {
    let mut covered = BTreeSet::new();
    for guard in guards {
        let WorkflowValue::Boolean(value) = &guard.literal else {
            return invalid_gateway_coverage(node_id, "boolean coverage cannot mix literal types");
        };
        let values = match guard.operator {
            ComparisonOperator::Equal => vec![*value],
            ComparisonOperator::NotEqual => vec![!*value],
            _ => {
                return invalid_gateway_coverage(
                    node_id,
                    "boolean coverage supports only == and !=",
                );
            }
        };
        for value in values {
            if !covered.insert(value) {
                return invalid_gateway_coverage(
                    node_id,
                    "boolean value is matched by more than one branch",
                );
            }
        }
    }
    if covered.len() == 2 {
        Ok(())
    } else {
        invalid_gateway_coverage(node_id, "boolean domain is not fully covered")
    }
}

fn validate_enum_coverage(
    node_id: &NodeId,
    guards: &[&GuardExpression],
    values: &[String],
) -> Result<(), DomainError> {
    if values.is_empty() {
        return invalid_gateway_coverage(node_id, "enum coverage domain is empty");
    }
    let declared = values.iter().cloned().collect::<BTreeSet<_>>();
    if declared.len() != values.len() {
        return invalid_gateway_coverage(node_id, "enum coverage domain contains duplicates");
    }
    let mut covered = BTreeSet::new();
    for guard in guards {
        let WorkflowValue::String(value) = &guard.literal else {
            return invalid_gateway_coverage(node_id, "enum coverage cannot mix literal types");
        };
        if guard.operator != ComparisonOperator::Equal {
            return invalid_gateway_coverage(node_id, "enum coverage supports only equality");
        }
        if !declared.contains(value) {
            return invalid_gateway_coverage(node_id, "enum guard is outside coverage domain");
        }
        if !covered.insert(value.clone()) {
            return invalid_gateway_coverage(
                node_id,
                "enum value is matched by more than one branch",
            );
        }
    }
    if declared == covered {
        Ok(())
    } else {
        invalid_gateway_coverage(node_id, "enum domain is not fully covered")
    }
}

fn validate_integer_coverage(
    node_id: &NodeId,
    guards: &[&GuardExpression],
    proof: &[IntegerInterval],
) -> Result<(), DomainError> {
    let mut intervals = Vec::new();
    for guard in guards {
        let WorkflowValue::Integer(value) = &guard.literal else {
            return invalid_gateway_coverage(node_id, "integer coverage cannot mix literal types");
        };
        intervals.extend(integer_guard_intervals(guard.operator, *value));
    }
    validate_disjoint_integer_cover(node_id, &mut intervals)?;
    let mut normalized_proof = proof.to_vec();
    validate_disjoint_integer_cover(node_id, &mut normalized_proof)?;
    if intervals == normalized_proof {
        Ok(())
    } else {
        invalid_gateway_coverage(node_id, "integer coverage proof does not match guards")
    }
}

fn integer_guard_intervals(operator: ComparisonOperator, value: i64) -> Vec<IntegerInterval> {
    match operator {
        ComparisonOperator::Equal => vec![IntegerInterval {
            lower: Some(value),
            upper: Some(value),
        }],
        ComparisonOperator::NotEqual => {
            let mut intervals = Vec::new();
            if let Some(upper) = value.checked_sub(1) {
                intervals.push(IntegerInterval {
                    lower: None,
                    upper: Some(upper),
                });
            }
            if let Some(lower) = value.checked_add(1) {
                intervals.push(IntegerInterval {
                    lower: Some(lower),
                    upper: None,
                });
            }
            intervals
        }
        ComparisonOperator::LessThan => value
            .checked_sub(1)
            .map(|upper| {
                vec![IntegerInterval {
                    lower: None,
                    upper: Some(upper),
                }]
            })
            .unwrap_or_default(),
        ComparisonOperator::LessThanOrEqual => vec![IntegerInterval {
            lower: None,
            upper: Some(value),
        }],
        ComparisonOperator::GreaterThan => value
            .checked_add(1)
            .map(|lower| {
                vec![IntegerInterval {
                    lower: Some(lower),
                    upper: None,
                }]
            })
            .unwrap_or_default(),
        ComparisonOperator::GreaterThanOrEqual => vec![IntegerInterval {
            lower: Some(value),
            upper: None,
        }],
    }
}

fn validate_disjoint_integer_cover(
    node_id: &NodeId,
    intervals: &mut [IntegerInterval],
) -> Result<(), DomainError> {
    intervals.sort_unstable_by_key(|interval| (interval.lower.unwrap_or(i64::MIN), interval.upper));
    let mut expected_lower = None;
    for interval in intervals {
        match compare_interval_lower(interval.lower, expected_lower) {
            std::cmp::Ordering::Less => {
                return invalid_gateway_coverage(node_id, "integer intervals overlap");
            }
            std::cmp::Ordering::Greater => {
                return invalid_gateway_coverage(node_id, "integer intervals leave a gap");
            }
            std::cmp::Ordering::Equal => {}
        }
        if let (Some(lower), Some(upper)) = (interval.lower, interval.upper)
            && lower > upper
        {
            return invalid_gateway_coverage(
                node_id,
                "integer interval lower bound is above upper bound",
            );
        }
        expected_lower = match interval.upper {
            Some(i64::MAX) | None => return Ok(()),
            Some(value) => value.checked_add(1),
        };
        if expected_lower.is_none() {
            return invalid_gateway_coverage(node_id, "integer interval upper bound overflows");
        }
    }
    invalid_gateway_coverage(node_id, "integer intervals do not cover upper range")
}

fn compare_interval_lower(actual: Option<i64>, expected: Option<i64>) -> std::cmp::Ordering {
    actual
        .unwrap_or(i64::MIN)
        .cmp(&expected.unwrap_or(i64::MIN))
}

fn invalid_gateway_coverage<T>(node_id: &NodeId, detail: &str) -> Result<T, DomainError> {
    Err(DomainError::InvalidGatewayCoverage {
        gateway: node_id.clone(),
        detail: detail.to_owned(),
    })
}

impl Node {
    fn targets(&self) -> Box<dyn Iterator<Item = &NodeId> + '_> {
        match self {
            Self::Start { next }
            | Self::ServiceTask { next, .. }
            | Self::UserTask { next, .. }
            | Self::ScriptTask { next, .. }
            | Self::DecisionTask { next, .. }
            | Self::CallActivity { next, .. }
            | Self::ParallelJoin { next, .. }
            | Self::InclusiveJoin { next, .. }
            | Self::IntermediateCatchEvent { next, .. }
            | Self::IntermediateThrowEvent { next, .. }
            | Self::ReceiveTask { next, .. }
            | Self::ManualTask { next } => Box::new(std::iter::once(next)),
            Self::SubProcess { start, next, .. } | Self::Transaction { start, next, .. } => {
                Box::new([start, next].into_iter())
            }
            Self::AdHocSubProcess {
                activities, next, ..
            } => Box::new(activities.iter().chain(std::iter::once(next))),
            Self::EventSubProcess { start, .. } => Box::new(std::iter::once(start)),
            Self::ExclusiveGateway { transitions, .. }
            | Self::InclusiveSplit { transitions, .. } => {
                Box::new(transitions.iter().map(|transition| &transition.target))
            }
            Self::EventBasedGateway { branches } => {
                Box::new(branches.iter().map(|branch| &branch.target))
            }
            Self::ParallelSplit { targets, .. } => Box::new(targets.iter()),
            Self::End | Self::TypedEnd { .. } => Box::new(std::iter::empty()),
        }
    }

    pub(crate) fn targets_vec(&self) -> Vec<NodeId> {
        self.targets().cloned().collect()
    }
}

fn validate_parallel_split(node_id: &NodeId, targets: &[NodeId]) -> Result<(), DomainError> {
    if targets.len() < 2 {
        return Err(DomainError::GatewayRequiresBranches(node_id.clone()));
    }
    let unique = targets.iter().collect::<BTreeSet<_>>();
    if unique.len() != targets.len() {
        return Err(DomainError::DuplicateGatewayTarget {
            gateway: node_id.clone(),
            target: targets
                .iter()
                .find(|target| targets.iter().filter(|item| *item == *target).count() > 1)
                .cloned()
                .expect("duplicate target exists"),
        });
    }
    Ok(())
}

fn validate_inclusive_gateway(
    node_id: &NodeId,
    transitions: &[GuardedTransition],
    coverage: Option<&GatewayCoverage>,
    profile: CompilationProfile,
) -> Result<(), DomainError> {
    if transitions.len() < 2 {
        return Err(DomainError::GatewayRequiresBranches(node_id.clone()));
    }
    let default_count = transitions.iter().filter(|item| item.is_default()).count();
    if default_count > 1 {
        return Err(DomainError::GatewayRequiresOneDefault {
            gateway: node_id.clone(),
            actual: default_count,
        });
    }
    if default_count == 0 && coverage.is_none() && profile != CompilationProfile::Standard {
        return Err(DomainError::GatewayRequiresDefaultOrCoverage(
            node_id.clone(),
        ));
    }
    let unique = transitions
        .iter()
        .map(|transition| &transition.target)
        .collect::<BTreeSet<_>>();
    if unique.len() != transitions.len() {
        return Err(DomainError::DuplicateGatewayTarget {
            gateway: node_id.clone(),
            target: transitions[0].target.clone(),
        });
    }
    Ok(())
}

