use std::collections::{BTreeMap, BTreeSet, VecDeque};

use thiserror::Error;

use crate::agenda::{
    AgendaOperation, ExecutionAgenda, ScopedVariableView, has_reachable_active_work_for_join,
    write_scoped_variable,
};
use crate::feel::{FeelExpr, VariableMapping, eval_feel, eval_feel_bool};
use crate::{
    CaseId, CaseModelId, InstanceId, NodeId, PlanItemId, ResolvedConfigSnapshot, ScopeInstanceId,
    SentryId, TaskType, TenantId, WorkflowType, WorkflowVersion,
};

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum CompilationProfile {
    #[default]
    Strict,
    Standard,
}

/// Finite, canonical IEEE-754 f64 wrapper implementing `Eq` and `Ord` for deterministic state.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct OrderedFloat(u64);

impl OrderedFloat {
    /// Creates a canonical finite float wrapper, normalizing `-0.0` to `+0.0`.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::NonFiniteFloat`] for `NaN` or infinite values.
    pub fn new(value: f64) -> Result<Self, DomainError> {
        if !value.is_finite() {
            return Err(DomainError::NonFiniteFloat);
        }
        let normalized = if value == 0.0 { 0.0 } else { value };
        Ok(Self(normalized.to_bits()))
    }

    #[must_use]
    pub const fn value(self) -> f64 {
        f64::from_bits(self.0)
    }
}

impl Ord for OrderedFloat {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.value().total_cmp(&other.value())
    }
}

impl PartialOrd for OrderedFloat {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Node {
    Start {
        next: NodeId,
    },
    ServiceTask {
        task_type: TaskType,
        next: NodeId,
    },
    UserTask {
        task_type: TaskType,
        assignment_policy_ref: String,
        form_key: Option<String>,
        result_variable: String,
        next: NodeId,
    },
    ScriptTask {
        task_type: TaskType,
        implementation_ref: String,
        implementation_version: String,
        next: NodeId,
    },
    DecisionTask {
        decision_table_id: String,
        next: NodeId,
    },
    CallActivity {
        called_workflow: WorkflowType,
        called_version: Option<WorkflowVersion>,
        input_mappings: Vec<VariableMapping>,
        output_mappings: Vec<VariableMapping>,
        next: NodeId,
    },
    SubProcess {
        start: NodeId,
        end: NodeId,
        next: NodeId,
    },
    ExclusiveGateway {
        transitions: Vec<GuardedTransition>,
        coverage: Option<GatewayCoverage>,
    },
    ParallelSplit {
        targets: Vec<NodeId>,
        join: NodeId,
    },
    ParallelJoin {
        split: NodeId,
        next: NodeId,
    },
    InclusiveSplit {
        transitions: Vec<GuardedTransition>,
        coverage: Option<GatewayCoverage>,
        join: Option<NodeId>,
    },
    InclusiveJoin {
        split: Option<NodeId>,
        next: NodeId,
    },
    End,
    TypedEnd {
        kind: EndEventKind,
        code: Option<String>,
        terminate_all: bool,
    },
    EventSubProcess {
        start: NodeId,
        end: NodeId,
        interrupt_parent_scope: bool,
        trigger: BoundaryTrigger,
    },
    IntermediateCatchEvent {
        trigger: BoundaryTrigger,
        next: NodeId,
    },
    IntermediateThrowEvent {
        trigger: ThrowEventTrigger,
        next: NodeId,
    },
    EventBasedGateway {
        branches: Vec<EventBasedGatewayBranch>,
    },
    ReceiveTask {
        message_ref: String,
        next: NodeId,
    },
    ManualTask {
        next: NodeId,
    },
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum EndEventKind {
    #[default]
    None,
    Terminate,
    Error,
    Escalation,
    Compensation,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ThrowEventTrigger {
    None,
    Signal { signal_ref: String },
    Escalation { escalation_ref: String },
    Compensation { activity_id: Option<NodeId> },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct EventBasedGatewayBranch {
    pub catch_node_id: NodeId,
    pub trigger: BoundaryTrigger,
    pub target: NodeId,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CollectOperator {
    List,
    Sum,
    Min,
    Max,
    Count,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VariableAggregation {
    pub target_variable: String,
    pub source_variable: Option<String>,
    pub fields: Vec<VariableMapping>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub enum ListenerEvent {
    ProcessStart,
    ProcessEnd,
    NodeStart,
    NodeEnd,
    TaskCreate,
    TaskComplete,
    TaskCancel,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct LifecycleListener {
    pub event: ListenerEvent,
    pub implementation_ref: String,
    pub implementation_version: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GuardedTransition {
    pub target: NodeId,
    pub guard: Option<GuardExpression>,
    pub expression: Option<BooleanExpression>,
    pub feel_expression: Option<FeelExpr>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum BooleanExpression {
    Comparison(GuardExpression),
    Conjunction(Vec<Self>),
    Disjunction(Vec<Self>),
    Negation(Box<Self>),
    Constant(bool),
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GuardExpression {
    pub variable: String,
    pub operator: ComparisonOperator,
    pub literal: WorkflowValue,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ComparisonOperator {
    Equal,
    NotEqual,
    LessThan,
    LessThanOrEqual,
    GreaterThan,
    GreaterThanOrEqual,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum WorkflowValue {
    Null,
    Boolean(bool),
    Integer(i64),
    Float(OrderedFloat),
    Decimal(String),
    String(String),
    Timestamp(i64),
    List(Vec<Self>),
    Map(BTreeMap<String, Self>),
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GatewayCoverage {
    pub variable: String,
    pub domain: GatewayCoverageDomain,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum GatewayCoverageDomain {
    Boolean,
    Enum { values: Vec<String> },
    Integer { intervals: Vec<IntegerInterval> },
    Symbolic,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct IntegerInterval {
    pub lower: Option<i64>,
    pub upper: Option<i64>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct WorkflowDefinition {
    pub tenant_id: TenantId,
    pub workflow_type: WorkflowType,
    pub workflow_version: WorkflowVersion,
    pub start_node: NodeId,
    compilation_profile: CompilationProfile,
    nodes: BTreeMap<NodeId, Node>,
    decision_tables: BTreeMap<String, DecisionTable>,
    boundary_events: BTreeMap<NodeId, Vec<BoundaryEventDefinition>>,
    node_metadata: BTreeMap<NodeId, NodeExecutionMetadata>,
    properties: Vec<ExtensionProperty>,
    case_models: BTreeMap<CaseModelId, CaseDefinition>,
    process_listeners: Vec<LifecycleListener>,
    conditional_triggers: BTreeMap<NodeId, FeelExpr>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DecisionTable {
    pub id: String,
    pub hit_policy: HitPolicy,
    pub inputs: Vec<DecisionInput>,
    pub outputs: Vec<DecisionOutput>,
    pub rules: Vec<DecisionRule>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum HitPolicy {
    Unique,
    First,
    Collect(CollectOperator),
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DecisionInput {
    pub name: String,
    pub value_type: WorkflowValueType,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DecisionOutput {
    pub name: String,
    pub value_type: WorkflowValueType,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DecisionRule {
    pub id: String,
    pub input_tests: Vec<UnaryTest>,
    pub output_values: Vec<WorkflowValue>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum UnaryTest {
    Any,
    Equal(WorkflowValue),
    IntegerInterval(IntegerInterval),
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum WorkflowValueType {
    Boolean,
    Integer,
    String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BoundaryEventDefinition {
    pub id: NodeId,
    pub cancel_activity: bool,
    pub target: NodeId,
    pub trigger: BoundaryTrigger,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum BoundaryTrigger {
    Timer {
        kind: BoundaryTimerKind,
        expression: String,
    },
    Error {
        error_ref: Option<String>,
    },
    Message {
        message_ref: String,
    },
    Signal {
        signal_ref: String,
    },
    Escalation {
        escalation_ref: Option<String>,
    },
    Conditional {
        expression: String,
    },
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum BoundaryTimerKind {
    Date,
    Duration,
    Cycle,
}

#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct WorkflowExecutionContracts {
    pub boundary_events: Vec<(NodeId, BoundaryEventDefinition)>,
    pub node_metadata: Vec<(NodeId, NodeExecutionMetadata)>,
    pub properties: Vec<ExtensionProperty>,
    pub case_models: Vec<CaseDefinition>,
    pub compilation_profile: CompilationProfile,
    pub process_listeners: Vec<LifecycleListener>,
    pub conditional_triggers: BTreeMap<NodeId, FeelExpr>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CaseDefinition {
    pub id: CaseModelId,
    pub name: String,
    pub stages: Vec<CaseStageDefinition>,
    pub milestones: Vec<CaseMilestoneDefinition>,
    pub sentries: Vec<CaseSentryDefinition>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CaseStageDefinition {
    pub id: PlanItemId,
    pub name: String,
    pub entry_sentry_ids: Vec<SentryId>,
    pub exit_sentry_ids: Vec<SentryId>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CaseMilestoneDefinition {
    pub id: PlanItemId,
    pub name: String,
    pub entry_sentry_ids: Vec<SentryId>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CaseSentryDefinition {
    pub id: SentryId,
    pub condition: BooleanExpression,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CaseLifecycle {
    Active,
    Completed,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CasePlanItemKind {
    Stage,
    Milestone,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CasePlanItemStatus {
    Available,
    Active,
    Completed,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CasePlanItemState {
    pub kind: CasePlanItemKind,
    pub status: CasePlanItemStatus,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActiveCase {
    pub model_id: CaseModelId,
    pub lifecycle: CaseLifecycle,
    pub satisfied_sentries: BTreeSet<SentryId>,
    pub plan_items: BTreeMap<PlanItemId, CasePlanItemState>,
}

#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct NodeExecutionMetadata {
    pub multi_instance: Option<MultiInstanceDefinition>,
    pub properties: Vec<ExtensionProperty>,
    pub owner_scope_id: Option<NodeId>,
    pub listeners: Vec<LifecycleListener>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MultiInstanceDefinition {
    pub mode: MultiInstanceMode,
    pub collection_expression: Option<String>,
    pub item_variable: Option<String>,
    pub cardinality_expression: Option<String>,
    pub max_parallelism: Option<u32>,
    pub completion_condition: Option<BooleanExpression>,
    pub completion_feel_expression: Option<FeelExpr>,
    pub aggregations: Vec<VariableAggregation>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum MultiInstanceMode {
    Sequential,
    Parallel,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActiveMultiInstance {
    pub task_type: TaskType,
    pub mode: MultiInstanceMode,
    pub total_instances: u32,
    pub next_iteration: u32,
    pub max_parallelism: u32,
    pub item_variable: Option<String>,
    pub items: Vec<WorkflowValue>,
    pub active_iterations: BTreeSet<u32>,
    pub completed_iterations: BTreeSet<u32>,
    pub iteration_outputs: BTreeMap<u32, BTreeMap<String, WorkflowValue>>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActiveBoundarySubscription {
    pub attached_node_id: NodeId,
    pub target_node_id: NodeId,
    pub cancel_activity: bool,
    pub trigger: BoundaryTrigger,
    pub armed_at_epoch_ms: u64,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActiveExecutionScope {
    pub scope_node_id: NodeId,
    pub start_node_id: NodeId,
    pub parent_scope_instance_id: Option<ScopeInstanceId>,
    pub invocation: u64,
    pub local_variables: BTreeMap<String, WorkflowValue>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActiveChildWorkflow {
    pub child_instance_id: InstanceId,
    pub called_workflow: WorkflowType,
    pub called_version: Option<WorkflowVersion>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ExtensionProperty {
    pub namespace_uri: String,
    pub element_name: String,
    pub name: String,
    pub value: ExtensionPropertyValue,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ExtensionPropertyValue {
    String(String),
    Integer(i64),
    Boolean(bool),
    DurationMilliseconds(u64),
}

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
                    Node::SubProcess { start, .. } | Node::EventSubProcess { start, .. } if start == next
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
                    )
                )
            {
                return Err(DomainError::InvalidMultiInstance {
                    node: owner,
                    detail: "runtime multi-instance is supported only for service, user, script, and call activities".into(),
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

    fn event_subprocesses_for_scope(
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
                if matches!(node, Node::SubProcess { .. } | Node::EventSubProcess { .. }) {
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

    fn node(&self, node_id: &NodeId) -> Result<&Node, DomainError> {
        self.nodes
            .get(node_id)
            .ok_or_else(|| DomainError::UnknownNode(node_id.clone()))
    }

    pub fn node_execution_metadata(&self, node_id: &NodeId) -> Option<&NodeExecutionMetadata> {
        self.node_metadata.get(node_id)
    }

    fn owner_scope_id(&self, node_id: &NodeId) -> Option<&NodeId> {
        self.node_metadata
            .get(node_id)
            .and_then(|metadata| metadata.owner_scope_id.as_ref())
    }

    fn sub_process_exit(&self, scope_node_id: &NodeId) -> Result<&NodeId, DomainError> {
        match self.node(scope_node_id)? {
            Node::SubProcess { next, .. } => Ok(next),
            _ => Err(DomainError::InvalidScopeOwner(scope_node_id.clone())),
        }
    }

    fn active_scope_for_node(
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

    fn boundary_event(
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
                Some(Node::SubProcess { .. } | Node::EventSubProcess { .. })
            )
        {
            return Err(DomainError::InvalidScopeOwner(owner.clone()));
        }
        if node_metadata.owner_scope_id.as_ref() == Some(node_id) {
            return Err(DomainError::RecursiveScopeOwnership(node_id.clone()));
        }
    }
    for (scope_node_id, node) in nodes {
        let (Node::SubProcess { start, end, .. } | Node::EventSubProcess { start, end, .. }) = node
        else {
            continue;
        };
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
        | Node::EventSubProcess { .. }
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
            Self::SubProcess { start, next, .. } => Box::new([start, next].into_iter()),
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

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Command {
    ActivateCase {
        case_id: CaseId,
        case_model_id: CaseModelId,
        occurred_at_epoch_ms: u64,
    },
    EvaluateCaseSentries {
        case_id: CaseId,
        occurred_at_epoch_ms: u64,
    },
    StartWorkflow {
        tenant_id: TenantId,
        occurred_at_epoch_ms: u64,
    },
    StartChildWorkflow {
        tenant_id: TenantId,
        parent_instance_id: InstanceId,
        parent_node_id: NodeId,
        root_instance_id: InstanceId,
        occurred_at_epoch_ms: u64,
    },
    CompleteServiceTask {
        node_id: NodeId,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    CompleteUserTask {
        node_id: NodeId,
        decision: String,
        form_version_id: String,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    CompleteScriptTask {
        node_id: NodeId,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    CompleteMultiInstanceIteration {
        node_id: NodeId,
        iteration: u32,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    TriggerBoundaryEvent {
        boundary_event_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    SuspendWorkflow {
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    ResumeWorkflow {
        occurred_at_epoch_ms: u64,
    },
    CancelWorkflow {
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    SetVariables {
        scope_instance_id: Option<ScopeInstanceId>,
        variables: BTreeMap<String, WorkflowValue>,
        local: bool,
        occurred_at_epoch_ms: u64,
    },
    CompleteCallActivity {
        node_id: NodeId,
        child_instance_id: InstanceId,
        outputs: BTreeMap<String, WorkflowValue>,
        error_code: Option<String>,
        occurred_at_epoch_ms: u64,
    },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum DomainEvent {
    CaseActivated {
        case_id: CaseId,
        case_model_id: CaseModelId,
        stage_ids: Vec<PlanItemId>,
        milestone_ids: Vec<PlanItemId>,
        occurred_at_epoch_ms: u64,
    },
    CaseSentrySatisfied {
        case_id: CaseId,
        sentry_id: SentryId,
        occurred_at_epoch_ms: u64,
    },
    CasePlanItemTransitioned {
        case_id: CaseId,
        plan_item_id: PlanItemId,
        kind: CasePlanItemKind,
        status: CasePlanItemStatus,
        satisfied_sentry_ids: Vec<SentryId>,
        occurred_at_epoch_ms: u64,
    },
    CaseCompleted {
        case_id: CaseId,
        occurred_at_epoch_ms: u64,
    },
    WorkflowStarted {
        tenant_id: TenantId,
        workflow_type: WorkflowType,
        workflow_version: WorkflowVersion,
        start_node_id: NodeId,
        initial_variables: BTreeMap<String, WorkflowValue>,
        resource_branch_id: Option<String>,
        resource_branch_ancestry: Vec<String>,
        organization_version: u64,
        parent_instance_id: Option<InstanceId>,
        parent_node_id: Option<NodeId>,
        root_instance_id: Option<InstanceId>,
        occurred_at_epoch_ms: u64,
    },
    ServiceTaskActivated {
        node_id: NodeId,
        task_type: TaskType,
        occurred_at_epoch_ms: u64,
    },
    ServiceTaskCompleted {
        node_id: NodeId,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    UserTaskActivated {
        node_id: NodeId,
        task_type: TaskType,
        assignment_policy_ref: String,
        form_key: Option<String>,
        occurred_at_epoch_ms: u64,
    },
    UserTaskCompleted {
        node_id: NodeId,
        decision: String,
        form_version_id: String,
        result_variable: String,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    UserTaskCancelled {
        node_id: NodeId,
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    ScriptTaskActivated {
        node_id: NodeId,
        task_type: TaskType,
        implementation_ref: String,
        implementation_version: String,
        occurred_at_epoch_ms: u64,
    },
    ScriptTaskCompleted {
        node_id: NodeId,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    DecisionTaskEvaluated {
        node_id: NodeId,
        decision_table_id: String,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    GatewaySplitActivated {
        gateway_id: NodeId,
        join_gateway_id: Option<NodeId>,
        selected_targets: Vec<NodeId>,
        occurred_at_epoch_ms: u64,
    },
    GatewayTokenArrived {
        gateway_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    GatewayJoined {
        gateway_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    BoundaryEventArmed {
        boundary_event_id: NodeId,
        attached_node_id: NodeId,
        target_node_id: NodeId,
        cancel_activity: bool,
        trigger: BoundaryTrigger,
        occurred_at_epoch_ms: u64,
    },
    BoundaryEventsDisarmed {
        attached_node_id: NodeId,
        boundary_event_ids: Vec<NodeId>,
        occurred_at_epoch_ms: u64,
    },
    MultiInstanceStarted {
        node_id: NodeId,
        task_type: TaskType,
        mode: MultiInstanceMode,
        total_instances: u32,
        max_parallelism: u32,
        item_variable: Option<String>,
        items: Vec<WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    MultiInstanceIterationActivated {
        node_id: NodeId,
        task_type: TaskType,
        iteration: u32,
        item: Option<WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    MultiInstanceIterationCompleted {
        node_id: NodeId,
        iteration: u32,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    MultiInstanceCompleted {
        node_id: NodeId,
        completion_condition_satisfied: bool,
        cancelled_iterations: Vec<u32>,
        occurred_at_epoch_ms: u64,
    },
    BoundaryEventTriggered {
        boundary_event_id: NodeId,
        attached_node_id: NodeId,
        target_node_id: NodeId,
        cancel_activity: bool,
        cancelled_iterations: Vec<u32>,
        cancelled_task_tokens: u32,
        occurred_at_epoch_ms: u64,
    },
    ScopeEntered {
        scope_instance_id: ScopeInstanceId,
        scope_node_id: NodeId,
        start_node_id: NodeId,
        parent_scope_instance_id: Option<ScopeInstanceId>,
        invocation: u64,
        occurred_at_epoch_ms: u64,
    },
    ScopeCompleted {
        scope_instance_id: ScopeInstanceId,
        scope_node_id: NodeId,
        end_node_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    WorkflowBranchCompleted {
        end_node_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    WorkflowCompleted {
        occurred_at_epoch_ms: u64,
    },
    WorkflowTerminatedForCompliance {
        policy_id: String,
        request_digest: [u8; 32],
        reason_code: String,
        reconciliation_count: u32,
        occurred_at_epoch_ms: u64,
    },
    WorkflowSuspended {
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    WorkflowResumed {
        occurred_at_epoch_ms: u64,
    },
    WorkflowCancelled {
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    VariablesUpdated {
        scope_instance_id: Option<ScopeInstanceId>,
        variables: BTreeMap<String, WorkflowValue>,
        local: bool,
        occurred_at_epoch_ms: u64,
    },
    ScopeCancelled {
        scope_instance_id: ScopeInstanceId,
        scope_node_id: NodeId,
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    ChildWorkflowRequested {
        node_id: NodeId,
        called_workflow: WorkflowType,
        called_version: Option<WorkflowVersion>,
        child_instance_id: InstanceId,
        root_instance_id: Option<InstanceId>,
        input_variables: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    ChildWorkflowCompleted {
        node_id: NodeId,
        child_instance_id: InstanceId,
        outputs: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    ChildWorkflowCancelRequested {
        node_id: NodeId,
        child_instance_id: InstanceId,
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    ErrorPropagated {
        origin_node_id: NodeId,
        error_code: String,
        handled_by_boundary_event_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    SignalBroadcasted {
        origin_node_id: NodeId,
        signal_ref: String,
        variables: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    EscalationPropagated {
        origin_node_id: NodeId,
        escalation_code: String,
        handled_by_node_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    CompensationTriggered {
        origin_node_id: NodeId,
        activity_id: Option<NodeId>,
        occurred_at_epoch_ms: u64,
    },
    LifecycleListenerTriggered {
        node_id: Option<NodeId>,
        event_kind: ListenerEvent,
        listener_ref: String,
        implementation_version: String,
        occurred_at_epoch_ms: u64,
    },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum Lifecycle {
    Initial,
    Active { active_node: NodeId },
    Suspended { active_node: NodeId },
    Completed,
    Cancelled,
    TerminatedForCompliance,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct InstanceState {
    pub lifecycle: Lifecycle,
    pub sequence: u64,
    /// Immutable branch captured when the workflow instance starts.
    pub resource_branch_id: Option<String>,
    /// Root-to-leaf ancestry verified by the organization owner at start.
    pub resource_branch_ancestry: Vec<String>,
    /// Organization aggregate revision used to resolve this workflow scope.
    pub organization_version: u64,
    pub parent_instance_id: Option<InstanceId>,
    pub parent_node_id: Option<NodeId>,
    pub root_instance_id: Option<InstanceId>,
    pub variables: BTreeMap<String, WorkflowValue>,
    pub active_tokens: BTreeMap<NodeId, u32>,
    pub pending_gateway_joins: BTreeMap<NodeId, PendingGatewayJoin>,
    pub active_multi_instances: BTreeMap<NodeId, ActiveMultiInstance>,
    pub active_boundary_subscriptions: BTreeMap<NodeId, ActiveBoundarySubscription>,
    pub active_scopes: BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
    pub scope_invocation_counts: BTreeMap<NodeId, u64>,
    pub active_child_workflows: BTreeMap<NodeId, ActiveChildWorkflow>,
    pub node_loop_counts: BTreeMap<NodeId, u32>,
    pub active_cases: BTreeMap<CaseId, ActiveCase>,
}

impl InstanceState {
    /// Materializes effective variables for a given execution scope (shadowing root).
    #[must_use]
    pub fn resolve_scoped_variables(
        &self,
        scope_id: Option<&ScopeInstanceId>,
    ) -> BTreeMap<String, WorkflowValue> {
        ScopedVariableView::new(&self.variables, &self.active_scopes, scope_id).flatten()
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct PendingGatewayJoin {
    pub expected_tokens: u32,
    pub arrived_tokens: u32,
}

impl Default for InstanceState {
    fn default() -> Self {
        Self {
            lifecycle: Lifecycle::Initial,
            sequence: 0,
            resource_branch_id: None,
            resource_branch_ancestry: Vec::new(),
            organization_version: 0,
            parent_instance_id: None,
            parent_node_id: None,
            root_instance_id: None,
            variables: BTreeMap::new(),
            active_tokens: BTreeMap::new(),
            pending_gateway_joins: BTreeMap::new(),
            active_multi_instances: BTreeMap::new(),
            active_boundary_subscriptions: BTreeMap::new(),
            active_scopes: BTreeMap::new(),
            scope_invocation_counts: BTreeMap::new(),
            active_child_workflows: BTreeMap::new(),
            node_loop_counts: BTreeMap::new(),
            active_cases: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DecisionContext<'a> {
    pub configuration: &'a ResolvedConfigSnapshot,
    pub variables: &'a BTreeMap<String, WorkflowValue>,
}

/// Produces domain events for a command without performing I/O.
///
/// # Errors
///
/// Returns a [`DomainError`] when the command is invalid for the current lifecycle,
/// the workflow is inconsistent, or the configured event limit would be exceeded.
#[allow(clippy::too_many_lines)]
pub fn decide(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    command: &Command,
    context: DecisionContext<'_>,
) -> Result<Vec<DomainEvent>, DomainError> {
    let events = match (command, &state.lifecycle) {
        (
            Command::ActivateCase {
                case_id,
                case_model_id,
                occurred_at_epoch_ms,
            },
            _,
        ) => activate_case(
            definition,
            state,
            case_id,
            case_model_id,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::EvaluateCaseSentries {
                case_id,
                occurred_at_epoch_ms,
            },
            _,
        ) => evaluate_case_sentries(
            definition,
            state,
            case_id,
            context.variables,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::StartWorkflow {
                tenant_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Initial,
        ) => start_workflow_decision(
            definition,
            state,
            tenant_id,
            None,
            None,
            None,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::StartChildWorkflow {
                tenant_id,
                parent_instance_id,
                parent_node_id,
                root_instance_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Initial,
        ) => start_workflow_decision(
            definition,
            state,
            tenant_id,
            Some(parent_instance_id.clone()),
            Some(parent_node_id.clone()),
            Some(root_instance_id),
            context,
            *occurred_at_epoch_ms,
        )?,
        (Command::StartWorkflow { .. } | Command::StartChildWorkflow { .. }, _) => {
            return Err(DomainError::AlreadyStarted);
        }
        (
            Command::SuspendWorkflow {
                reason,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => vec![DomainEvent::WorkflowSuspended {
            reason: reason.clone(),
            occurred_at_epoch_ms: *occurred_at_epoch_ms,
        }],
        (
            Command::ResumeWorkflow {
                occurred_at_epoch_ms,
            },
            Lifecycle::Suspended { .. },
        ) => vec![DomainEvent::WorkflowResumed {
            occurred_at_epoch_ms: *occurred_at_epoch_ms,
        }],
        (Command::ResumeWorkflow { .. }, Lifecycle::Active { .. }) => {
            return Err(DomainError::WorkflowNotSuspended);
        }
        (
            Command::CancelWorkflow {
                reason,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. } | Lifecycle::Suspended { .. },
        ) => cancel_workflow_decision(definition, state, reason, *occurred_at_epoch_ms),
        (
            Command::SetVariables {
                scope_instance_id,
                variables,
                local,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. } | Lifecycle::Suspended { .. },
        ) => {
            if let Some(scope_id) = scope_instance_id
                && !state.active_scopes.contains_key(scope_id)
            {
                return Err(DomainError::ScopeInstanceNotActive(scope_id.clone()));
            }
            let mut events = vec![DomainEvent::VariablesUpdated {
                scope_instance_id: scope_instance_id.clone(),
                variables: variables.clone(),
                local: *local,
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let has_conditional = matches!(state.lifecycle, Lifecycle::Active { .. })
                && state
                    .active_boundary_subscriptions
                    .values()
                    .any(|sub| matches!(sub.trigger, BoundaryTrigger::Conditional { .. }));
            if has_conditional {
                let mut vars = state_variables_with_context(state, context.variables);
                let mut routing = RoutingState::from(state);
                let mut agenda = ExecutionAgenda::new();
                for (name, value) in variables {
                    write_scoped_variable(
                        &mut vars,
                        &mut routing.active_scopes,
                        scope_instance_id.as_ref(),
                        name.clone(),
                        value.clone(),
                        *local,
                    )?;
                    agenda.record_changed_variable(name.clone());
                }
                events.extend(run_agenda(
                    definition,
                    &mut agenda,
                    &mut vars,
                    &mut routing,
                    context.configuration,
                    state.root_instance_id.as_ref(),
                    state.sequence,
                    *occurred_at_epoch_ms,
                )?);
            }
            events
        }
        (
            Command::CompleteServiceTask {
                node_id,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) if state
            .active_tokens
            .get(node_id)
            .copied()
            .unwrap_or_default()
            > 0 =>
        {
            let Node::ServiceTask { next, .. } = definition.node(node_id)? else {
                return Err(DomainError::NodeIsNotServiceTask(node_id.clone()));
            };
            let scope_id = definition.active_scope_for_node(state, node_id)?;
            let mut events = vec![DomainEvent::ServiceTaskCompleted {
                node_id: node_id.clone(),
                outputs: outputs.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let mut variables = state_variables_with_context(state, context.variables);
            let mut routing = RoutingState::from(state);
            for (name, value) in outputs {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
            }
            routing.complete_task(node_id)?;
            disarm_boundary_events(node_id, &mut routing, *occurred_at_epoch_ms, &mut events);
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::NodeEnd,
                *occurred_at_epoch_ms,
                &mut events,
            );
            let mut agenda = ExecutionAgenda::new();
            for name in outputs.keys() {
                agenda.record_changed_variable(name.clone());
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: next.clone(),
                scope_id,
            });
            events.extend(run_agenda(
                definition,
                &mut agenda,
                &mut variables,
                &mut routing,
                context.configuration,
                state.root_instance_id.as_ref(),
                state.sequence,
                *occurred_at_epoch_ms,
            )?);
            events
        }
        (
            Command::CompleteUserTask {
                node_id,
                decision,
                form_version_id,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) if state
            .active_tokens
            .get(node_id)
            .copied()
            .unwrap_or_default()
            > 0 =>
        {
            let Node::UserTask {
                next,
                result_variable,
                ..
            } = definition.node(node_id)?
            else {
                return Err(DomainError::NodeIsNotUserTask(node_id.clone()));
            };
            if decision.trim().is_empty() {
                return Err(DomainError::InvalidUserTaskDecision(node_id.clone()));
            }
            if outputs.contains_key(result_variable) {
                return Err(DomainError::UserTaskOutputConflictsWithDecision(
                    result_variable.clone(),
                ));
            }
            let scope_id = definition.active_scope_for_node(state, node_id)?;
            let mut events = vec![DomainEvent::UserTaskCompleted {
                node_id: node_id.clone(),
                decision: decision.clone(),
                form_version_id: form_version_id.clone(),
                result_variable: result_variable.clone(),
                outputs: outputs.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let mut variables = state_variables_with_context(state, context.variables);
            let mut routing = RoutingState::from(state);
            write_scoped_variable(
                &mut variables,
                &mut routing.active_scopes,
                scope_id.as_ref(),
                result_variable.clone(),
                WorkflowValue::String(decision.clone()),
                false,
            )?;
            for (name, value) in outputs {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
            }
            routing.complete_task(node_id)?;
            disarm_boundary_events(node_id, &mut routing, *occurred_at_epoch_ms, &mut events);
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::TaskComplete,
                *occurred_at_epoch_ms,
                &mut events,
            );
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::NodeEnd,
                *occurred_at_epoch_ms,
                &mut events,
            );
            let mut agenda = ExecutionAgenda::new();
            agenda.record_changed_variable(result_variable.clone());
            for name in outputs.keys() {
                agenda.record_changed_variable(name.clone());
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: next.clone(),
                scope_id,
            });
            events.extend(run_agenda(
                definition,
                &mut agenda,
                &mut variables,
                &mut routing,
                context.configuration,
                state.root_instance_id.as_ref(),
                state.sequence,
                *occurred_at_epoch_ms,
            )?);
            events
        }
        (
            Command::CompleteScriptTask {
                node_id,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) if state
            .active_tokens
            .get(node_id)
            .copied()
            .unwrap_or_default()
            > 0 =>
        {
            let Node::ScriptTask { next, .. } = definition.node(node_id)? else {
                return Err(DomainError::NodeIsNotScriptTask(node_id.clone()));
            };
            let scope_id = definition.active_scope_for_node(state, node_id)?;
            let mut events = vec![DomainEvent::ScriptTaskCompleted {
                node_id: node_id.clone(),
                outputs: outputs.clone(),
                occurred_at_epoch_ms: *occurred_at_epoch_ms,
            }];
            let mut variables = state_variables_with_context(state, context.variables);
            let mut routing = RoutingState::from(state);
            for (name, value) in outputs {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
            }
            routing.complete_task(node_id)?;
            disarm_boundary_events(node_id, &mut routing, *occurred_at_epoch_ms, &mut events);
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::NodeEnd,
                *occurred_at_epoch_ms,
                &mut events,
            );
            let mut agenda = ExecutionAgenda::new();
            for name in outputs.keys() {
                agenda.record_changed_variable(name.clone());
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: next.clone(),
                scope_id,
            });
            events.extend(run_agenda(
                definition,
                &mut agenda,
                &mut variables,
                &mut routing,
                context.configuration,
                state.root_instance_id.as_ref(),
                state.sequence,
                *occurred_at_epoch_ms,
            )?);
            events
        }
        (
            Command::CompleteCallActivity {
                node_id,
                child_instance_id,
                outputs,
                error_code,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => complete_call_activity_decision(
            definition,
            state,
            node_id,
            child_instance_id,
            outputs,
            error_code.as_deref(),
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::CompleteServiceTask { node_id, .. }
            | Command::CompleteUserTask { node_id, .. }
            | Command::CompleteScriptTask { node_id, .. },
            Lifecycle::Active { .. },
        ) => {
            return Err(DomainError::TaskNotActive(node_id.clone()));
        }
        (
            Command::CompleteMultiInstanceIteration {
                node_id,
                iteration,
                outputs,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => complete_multi_instance_iteration(
            definition,
            state,
            node_id,
            *iteration,
            outputs,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::TriggerBoundaryEvent {
                boundary_event_id,
                occurred_at_epoch_ms,
            },
            Lifecycle::Active { .. },
        ) => trigger_boundary_event(
            definition,
            state,
            boundary_event_id,
            context,
            *occurred_at_epoch_ms,
        )?,
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. },
            Lifecycle::Initial,
        ) => {
            return Err(DomainError::NotStarted);
        }
        (
            Command::SuspendWorkflow { .. }
            | Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. },
            Lifecycle::Suspended { .. },
        ) => {
            return Err(DomainError::WorkflowSuspended);
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. },
            Lifecycle::Completed,
        ) => {
            return Err(DomainError::AlreadyCompleted);
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. },
            Lifecycle::Cancelled,
        ) => {
            return Err(DomainError::AlreadyCancelled);
        }
        (
            Command::CompleteServiceTask { .. }
            | Command::CompleteUserTask { .. }
            | Command::CompleteScriptTask { .. }
            | Command::CompleteMultiInstanceIteration { .. }
            | Command::TriggerBoundaryEvent { .. }
            | Command::CompleteCallActivity { .. }
            | Command::SuspendWorkflow { .. }
            | Command::ResumeWorkflow { .. }
            | Command::CancelWorkflow { .. }
            | Command::SetVariables { .. },
            Lifecycle::TerminatedForCompliance,
        ) => {
            return Err(DomainError::TerminatedForCompliance);
        }
    };

    let event_count =
        u32::try_from(events.len()).map_err(|_| DomainError::DecisionLimitExceeded {
            produced: u32::MAX,
            configured_limit: context.configuration.engine.max_events_per_decision,
        })?;
    if event_count > context.configuration.engine.max_events_per_decision {
        return Err(DomainError::DecisionLimitExceeded {
            produced: event_count,
            configured_limit: context.configuration.engine.max_events_per_decision,
        });
    }
    Ok(events)
}

#[allow(clippy::too_many_arguments)]
fn start_workflow_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    tenant_id: &TenantId,
    parent_instance_id: Option<InstanceId>,
    parent_node_id: Option<NodeId>,
    root_instance_id: Option<&InstanceId>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    if tenant_id != &definition.tenant_id {
        return Err(DomainError::TenantMismatch {
            expected: definition.tenant_id.clone(),
            actual: tenant_id.clone(),
        });
    }
    let Node::Start { next } = definition.node(&definition.start_node)? else {
        return Err(DomainError::InvalidStartNode(definition.start_node.clone()));
    };
    let mut events = vec![DomainEvent::WorkflowStarted {
        tenant_id: tenant_id.clone(),
        workflow_type: definition.workflow_type.clone(),
        workflow_version: definition.workflow_version.clone(),
        start_node_id: definition.start_node.clone(),
        initial_variables: context.variables.clone(),
        resource_branch_id: None,
        resource_branch_ancestry: Vec::new(),
        organization_version: 0,
        parent_instance_id,
        parent_node_id,
        root_instance_id: root_instance_id.cloned(),
        occurred_at_epoch_ms,
    }];
    let mut variables = state_variables_with_context(state, context.variables);
    let mut routing = RoutingState::from(state);
    emit_process_listeners(
        definition,
        ListenerEvent::ProcessStart,
        occurred_at_epoch_ms,
        &mut events,
    );
    arm_event_subprocesses(
        definition,
        None,
        &definition.start_node,
        &mut routing,
        occurred_at_epoch_ms,
        &mut events,
    )?;
    let mut agenda = ExecutionAgenda::new();
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: next.clone(),
        scope_id: None,
    });
    if routing
        .active_boundary_subscriptions
        .values()
        .any(|sub| matches!(sub.trigger, BoundaryTrigger::Conditional { .. }))
    {
        for name in context.variables.keys() {
            agenda.record_changed_variable(name.clone());
        }
    }
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        root_instance_id,
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

fn emit_process_listeners(
    definition: &WorkflowDefinition,
    event_kind: ListenerEvent,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    for listener in definition.process_listeners() {
        if listener.event == event_kind {
            events.push(DomainEvent::LifecycleListenerTriggered {
                node_id: None,
                event_kind,
                listener_ref: listener.implementation_ref.clone(),
                implementation_version: listener.implementation_version.clone(),
                occurred_at_epoch_ms,
            });
        }
    }
}

fn emit_node_listeners(
    definition: &WorkflowDefinition,
    node_id: &NodeId,
    event_kind: ListenerEvent,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    let Some(metadata) = definition.node_execution_metadata(node_id) else {
        return;
    };
    for listener in &metadata.listeners {
        if listener.event == event_kind {
            events.push(DomainEvent::LifecycleListenerTriggered {
                node_id: Some(node_id.clone()),
                event_kind,
                listener_ref: listener.implementation_ref.clone(),
                implementation_version: listener.implementation_version.clone(),
                occurred_at_epoch_ms,
            });
        }
    }
}

fn arm_event_subprocesses(
    definition: &WorkflowDefinition,
    parent_scope_node: Option<&NodeId>,
    attached_node_id: &NodeId,
    routing: &mut RoutingState,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    for (event_sub_id, interrupt_parent_scope, trigger) in
        definition.event_subprocesses_for_scope(parent_scope_node)
    {
        routing.arm_boundary(
            event_sub_id.clone(),
            ActiveBoundarySubscription {
                attached_node_id: attached_node_id.clone(),
                target_node_id: event_sub_id.clone(),
                cancel_activity: interrupt_parent_scope,
                trigger: trigger.clone(),
                armed_at_epoch_ms: occurred_at_epoch_ms,
            },
        )?;
        events.push(DomainEvent::BoundaryEventArmed {
            boundary_event_id: event_sub_id.clone(),
            attached_node_id: attached_node_id.clone(),
            target_node_id: event_sub_id.clone(),
            cancel_activity: interrupt_parent_scope,
            trigger: trigger.clone(),
            occurred_at_epoch_ms,
        });
    }
    Ok(())
}

fn cancel_workflow_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    reason: &str,
    occurred_at_epoch_ms: u64,
) -> Vec<DomainEvent> {
    let mut events = Vec::new();
    // Cancel active user tasks.
    for node_id in state.active_tokens.keys() {
        if matches!(definition.nodes.get(node_id), Some(Node::UserTask { .. })) {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: format!("workflow_cancelled:{reason}"),
                occurred_at_epoch_ms,
            });
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::TaskCancel,
                occurred_at_epoch_ms,
                &mut events,
            );
        }
    }
    // Cancel active child workflows.
    for (node_id, child) in &state.active_child_workflows {
        events.push(DomainEvent::ChildWorkflowCancelRequested {
            node_id: node_id.clone(),
            child_instance_id: child.child_instance_id.clone(),
            reason: format!("workflow_cancelled:{reason}"),
            occurred_at_epoch_ms,
        });
    }
    // Disarm all boundary subscriptions grouped by owner.
    let mut by_owner = BTreeMap::<NodeId, Vec<NodeId>>::new();
    for (boundary_id, sub) in &state.active_boundary_subscriptions {
        by_owner
            .entry(sub.attached_node_id.clone())
            .or_default()
            .push(boundary_id.clone());
    }
    for (owner, boundary_event_ids) in by_owner {
        events.push(DomainEvent::BoundaryEventsDisarmed {
            attached_node_id: owner,
            boundary_event_ids,
            occurred_at_epoch_ms,
        });
    }
    // Cancel scopes deepest-first (longest scope_instance_id first, then lexicographical).
    let mut scopes: Vec<_> = state.active_scopes.iter().collect();
    scopes.sort_by(|(a, _), (b, _)| {
        b.as_str()
            .len()
            .cmp(&a.as_str().len())
            .then_with(|| a.cmp(b))
    });
    for (scope_instance_id, scope) in scopes {
        events.push(DomainEvent::ScopeCancelled {
            scope_instance_id: scope_instance_id.clone(),
            scope_node_id: scope.scope_node_id.clone(),
            reason: reason.to_owned(),
            occurred_at_epoch_ms,
        });
    }
    events.push(DomainEvent::WorkflowCancelled {
        reason: reason.to_owned(),
        occurred_at_epoch_ms,
    });
    events
}

#[allow(clippy::too_many_arguments)]
fn complete_call_activity_decision(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    node_id: &NodeId,
    child_instance_id: &InstanceId,
    outputs: &BTreeMap<String, WorkflowValue>,
    error_code: Option<&str>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let Node::CallActivity {
        output_mappings,
        next,
        ..
    } = definition.node(node_id)?
    else {
        return Err(DomainError::NodeIsNotCallActivity(node_id.clone()));
    };
    let active_child = state
        .active_child_workflows
        .get(node_id)
        .ok_or_else(|| DomainError::TaskNotActive(node_id.clone()))?;
    if &active_child.child_instance_id != child_instance_id {
        return Err(DomainError::ChildWorkflowMismatch {
            node: node_id.clone(),
            expected: active_child.child_instance_id.clone(),
            actual: child_instance_id.clone(),
        });
    }
    let scope_id = definition.active_scope_for_node(state, node_id)?;
    let mut variables = state_variables_with_context(state, context.variables);
    let mut routing = RoutingState::from(state);
    let mut events = Vec::new();
    let mut agenda = ExecutionAgenda::new();

    if let Some(code) = error_code {
        routing.active_child_workflows.remove(node_id);
        agenda.plan(AgendaOperation::PropagateError {
            from_scope_id: scope_id,
            origin_node: node_id.clone(),
            error_code: code.to_owned(),
        });
        events.extend(run_agenda(
            definition,
            &mut agenda,
            &mut variables,
            &mut routing,
            context.configuration,
            state.root_instance_id.as_ref(),
            state.sequence,
            occurred_at_epoch_ms,
        )?);
        return Ok(events);
    }

    let mapped_outputs = if output_mappings.is_empty() {
        outputs.clone()
    } else {
        let mut mapped = BTreeMap::new();
        for mapping in output_mappings {
            let value = eval_feel(
                &mapping.source_expr,
                outputs,
                context.configuration.engine.max_expression_eval_steps,
            )?;
            mapped.insert(mapping.target_variable.clone(), value);
        }
        mapped
    };
    for (name, value) in &mapped_outputs {
        write_scoped_variable(
            &mut variables,
            &mut routing.active_scopes,
            scope_id.as_ref(),
            name.clone(),
            value.clone(),
            false,
        )?;
        agenda.record_changed_variable(name.clone());
    }
    routing.active_child_workflows.remove(node_id);
    routing.complete_task(node_id)?;
    events.push(DomainEvent::ChildWorkflowCompleted {
        node_id: node_id.clone(),
        child_instance_id: child_instance_id.clone(),
        outputs: mapped_outputs,
        occurred_at_epoch_ms,
    });
    disarm_boundary_events(node_id, &mut routing, occurred_at_epoch_ms, &mut events);
    emit_node_listeners(
        definition,
        node_id,
        ListenerEvent::NodeEnd,
        occurred_at_epoch_ms,
        &mut events,
    );
    agenda.plan(AgendaOperation::ContinueNode {
        node_id: next.clone(),
        scope_id,
    });
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        state.root_instance_id.as_ref(),
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

fn activate_case(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    case_id: &CaseId,
    case_model_id: &CaseModelId,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    if state.active_cases.contains_key(case_id) {
        return Err(DomainError::CaseAlreadyActivated(case_id.clone()));
    }
    let model = definition.case_model(case_model_id)?;
    let mut events = vec![DomainEvent::CaseActivated {
        case_id: case_id.clone(),
        case_model_id: case_model_id.clone(),
        stage_ids: model.stages.iter().map(|stage| stage.id.clone()).collect(),
        milestone_ids: model
            .milestones
            .iter()
            .map(|milestone| milestone.id.clone())
            .collect(),
        occurred_at_epoch_ms,
    }];
    for stage in &model.stages {
        if stage.entry_sentry_ids.is_empty() {
            events.push(DomainEvent::CasePlanItemTransitioned {
                case_id: case_id.clone(),
                plan_item_id: stage.id.clone(),
                kind: CasePlanItemKind::Stage,
                status: CasePlanItemStatus::Active,
                satisfied_sentry_ids: Vec::new(),
                occurred_at_epoch_ms,
            });
        }
    }
    Ok(events)
}

fn evaluate_case_sentries(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    case_id: &CaseId,
    facts: &BTreeMap<String, WorkflowValue>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let active = state
        .active_cases
        .get(case_id)
        .ok_or_else(|| DomainError::CaseNotActive(case_id.clone()))?;
    if active.lifecycle == CaseLifecycle::Completed {
        return Err(DomainError::CaseAlreadyCompleted(case_id.clone()));
    }
    let model = definition.case_model(&active.model_id)?;
    let variables = state_variables_with_context(state, facts);
    let mut satisfied = active.satisfied_sentries.clone();
    let mut events = Vec::new();
    for sentry in &model.sentries {
        if !satisfied.contains(&sentry.id) && sentry.condition.evaluate(&variables)? {
            satisfied.insert(sentry.id.clone());
            events.push(DomainEvent::CaseSentrySatisfied {
                case_id: case_id.clone(),
                sentry_id: sentry.id.clone(),
                occurred_at_epoch_ms,
            });
        }
    }
    if events.is_empty() {
        return Err(DomainError::NoCaseSentrySatisfied(case_id.clone()));
    }

    let mut projected = active.plan_items.clone();
    for stage in &model.stages {
        let current = projected
            .get(&stage.id)
            .map(|item| item.status)
            .ok_or_else(|| DomainError::UnknownCasePlanItem(stage.id.clone()))?;
        if current == CasePlanItemStatus::Available
            && any_sentry_satisfied(&stage.entry_sentry_ids, &satisfied)
        {
            push_case_transition(
                &mut events,
                &mut projected,
                case_id,
                &stage.id,
                CasePlanItemKind::Stage,
                CasePlanItemStatus::Active,
                &stage.entry_sentry_ids,
                &satisfied,
                occurred_at_epoch_ms,
            );
        }
        if projected.get(&stage.id).map(|item| item.status) == Some(CasePlanItemStatus::Active)
            && !stage.exit_sentry_ids.is_empty()
            && any_sentry_satisfied(&stage.exit_sentry_ids, &satisfied)
        {
            push_case_transition(
                &mut events,
                &mut projected,
                case_id,
                &stage.id,
                CasePlanItemKind::Stage,
                CasePlanItemStatus::Completed,
                &stage.exit_sentry_ids,
                &satisfied,
                occurred_at_epoch_ms,
            );
        }
    }
    for milestone in &model.milestones {
        let current = projected
            .get(&milestone.id)
            .map(|item| item.status)
            .ok_or_else(|| DomainError::UnknownCasePlanItem(milestone.id.clone()))?;
        if current == CasePlanItemStatus::Available
            && !milestone.entry_sentry_ids.is_empty()
            && any_sentry_satisfied(&milestone.entry_sentry_ids, &satisfied)
        {
            push_case_transition(
                &mut events,
                &mut projected,
                case_id,
                &milestone.id,
                CasePlanItemKind::Milestone,
                CasePlanItemStatus::Completed,
                &milestone.entry_sentry_ids,
                &satisfied,
                occurred_at_epoch_ms,
            );
        }
    }
    if !projected.is_empty()
        && projected
            .values()
            .all(|item| item.status == CasePlanItemStatus::Completed)
    {
        events.push(DomainEvent::CaseCompleted {
            case_id: case_id.clone(),
            occurred_at_epoch_ms,
        });
    }
    Ok(events)
}

fn any_sentry_satisfied(ids: &[SentryId], satisfied: &BTreeSet<SentryId>) -> bool {
    ids.iter().any(|id| satisfied.contains(id))
}

#[allow(clippy::too_many_arguments)]
fn push_case_transition(
    events: &mut Vec<DomainEvent>,
    projected: &mut BTreeMap<PlanItemId, CasePlanItemState>,
    case_id: &CaseId,
    plan_item_id: &PlanItemId,
    kind: CasePlanItemKind,
    status: CasePlanItemStatus,
    governing_sentries: &[SentryId],
    satisfied: &BTreeSet<SentryId>,
    occurred_at_epoch_ms: u64,
) {
    projected.insert(plan_item_id.clone(), CasePlanItemState { kind, status });
    events.push(DomainEvent::CasePlanItemTransitioned {
        case_id: case_id.clone(),
        plan_item_id: plan_item_id.clone(),
        kind,
        status,
        satisfied_sentry_ids: governing_sentries
            .iter()
            .filter(|id| satisfied.contains(*id))
            .cloned()
            .collect(),
        occurred_at_epoch_ms,
    });
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn complete_multi_instance_iteration(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    node_id: &NodeId,
    iteration: u32,
    outputs: &BTreeMap<String, WorkflowValue>,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let (Node::ServiceTask { next, .. }
    | Node::UserTask { next, .. }
    | Node::ScriptTask { next, .. }
    | Node::CallActivity { next, .. }) = definition.node(node_id)?
    else {
        return Err(DomainError::NodeIsNotMultiInstanceActivity(node_id.clone()));
    };
    let active = state
        .active_multi_instances
        .get(node_id)
        .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
    if !active.active_iterations.contains(&iteration) {
        return Err(DomainError::MultiInstanceIterationNotActive {
            node: node_id.clone(),
            iteration,
        });
    }

    let mut events = vec![DomainEvent::MultiInstanceIterationCompleted {
        node_id: node_id.clone(),
        iteration,
        outputs: outputs.clone(),
        occurred_at_epoch_ms,
    }];
    let mut routing = RoutingState::from(state);
    let progress = routing.complete_multi_instance_iteration(node_id, iteration, outputs)?;
    let spec = definition
        .node_execution_metadata(node_id)
        .and_then(|metadata| metadata.multi_instance.as_ref())
        .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
    let completion_condition_satisfied = !progress.completed
        && evaluate_multi_instance_completion(
            node_id,
            spec,
            &routing,
            state,
            context.variables,
            context.configuration.engine.max_expression_eval_steps,
        )?;
    if progress.completed || completion_condition_satisfied {
        let (cancelled_iterations, collected_outputs) = routing
            .active_multi_instances
            .get(node_id)
            .map(|active| {
                let cancelled = if completion_condition_satisfied {
                    active.active_iterations.iter().copied().collect()
                } else {
                    Vec::new()
                };
                (cancelled, active.iteration_outputs.clone())
            })
            .unwrap_or_default();
        routing.finish_multi_instance(node_id);
        events.push(DomainEvent::MultiInstanceCompleted {
            node_id: node_id.clone(),
            completion_condition_satisfied,
            cancelled_iterations,
            occurred_at_epoch_ms,
        });
        let scope_id = definition.active_scope_for_node(state, node_id)?;
        let mut variables = state_variables_with_context(state, context.variables);
        let mut agenda = ExecutionAgenda::new();
        if !spec.aggregations.is_empty() {
            let scoped_vars =
                ScopedVariableView::new(&variables, &routing.active_scopes, scope_id.as_ref())
                    .flatten();
            let aggregated = materialize_variable_aggregations(
                &spec.aggregations,
                &collected_outputs,
                &scoped_vars,
                context.configuration.engine.max_expression_eval_steps,
            )?;
            for (name, value) in &aggregated {
                write_scoped_variable(
                    &mut variables,
                    &mut routing.active_scopes,
                    scope_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    false,
                )?;
                agenda.record_changed_variable(name.clone());
            }
            events.push(DomainEvent::VariablesUpdated {
                scope_instance_id: scope_id.clone(),
                variables: aggregated,
                local: false,
                occurred_at_epoch_ms,
            });
        }
        disarm_boundary_events(node_id, &mut routing, occurred_at_epoch_ms, &mut events);
        emit_node_listeners(
            definition,
            node_id,
            ListenerEvent::NodeEnd,
            occurred_at_epoch_ms,
            &mut events,
        );
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: next.clone(),
            scope_id,
        });
        events.extend(run_agenda(
            definition,
            &mut agenda,
            &mut variables,
            &mut routing,
            context.configuration,
            state.root_instance_id.as_ref(),
            state.sequence,
            occurred_at_epoch_ms,
        )?);
    } else {
        let active = routing
            .active_multi_instances
            .get(node_id)
            .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
        if active.next_iteration < active.total_instances {
            let (next_iteration, task_type, item) =
                routing.activate_next_multi_instance(node_id)?;
            events.push(DomainEvent::MultiInstanceIterationActivated {
                node_id: node_id.clone(),
                task_type,
                iteration: next_iteration,
                item,
                occurred_at_epoch_ms,
            });
        }
    }
    Ok(events)
}

fn materialize_variable_aggregations(
    aggregations: &[VariableAggregation],
    iteration_outputs: &BTreeMap<u32, BTreeMap<String, WorkflowValue>>,
    base_vars: &BTreeMap<String, WorkflowValue>,
    max_expr_steps: u32,
) -> Result<BTreeMap<String, WorkflowValue>, DomainError> {
    let mut result = BTreeMap::new();
    for agg in aggregations {
        let mut collected = Vec::with_capacity(iteration_outputs.len());
        for outputs in iteration_outputs.values() {
            if agg.fields.is_empty() {
                let value = agg
                    .source_variable
                    .as_deref()
                    .and_then(|src| outputs.get(src))
                    .cloned()
                    .unwrap_or(WorkflowValue::Null);
                collected.push(value);
            } else {
                let mut eval_vars = base_vars.clone();
                eval_vars.extend(outputs.clone());
                let mut map = BTreeMap::new();
                for field in &agg.fields {
                    let val = eval_feel(&field.source_expr, &eval_vars, max_expr_steps)?;
                    map.insert(field.target_variable.clone(), val);
                }
                collected.push(WorkflowValue::Map(map));
            }
        }
        result.insert(agg.target_variable.clone(), WorkflowValue::List(collected));
    }
    Ok(result)
}

fn evaluate_multi_instance_completion(
    node_id: &NodeId,
    spec: &MultiInstanceDefinition,
    routing: &RoutingState,
    state: &InstanceState,
    context_variables: &BTreeMap<String, WorkflowValue>,
    max_expr_steps: u32,
) -> Result<bool, DomainError> {
    if spec.completion_condition.is_none() && spec.completion_feel_expression.is_none() {
        return Ok(false);
    }
    let active = routing
        .active_multi_instances
        .get(node_id)
        .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
    let mut variables = state_variables_with_context(state, context_variables);
    variables.insert(
        "nrOfInstances".into(),
        WorkflowValue::Integer(i64::from(active.total_instances)),
    );
    variables.insert(
        "nrOfActiveInstances".into(),
        WorkflowValue::Integer(
            i64::try_from(active.active_iterations.len())
                .map_err(|_| DomainError::TokenCountOverflow(node_id.clone()))?,
        ),
    );
    variables.insert(
        "nrOfCompletedInstances".into(),
        WorkflowValue::Integer(
            i64::try_from(active.completed_iterations.len())
                .map_err(|_| DomainError::TokenCountOverflow(node_id.clone()))?,
        ),
    );
    variables.insert("nrOfTerminatedInstances".into(), WorkflowValue::Integer(0));
    if let Some(feel) = spec.completion_feel_expression.as_ref() {
        eval_feel_bool(feel, &variables, max_expr_steps)
    } else if let Some(condition) = spec.completion_condition.as_ref() {
        condition.evaluate(&variables)
    } else {
        Ok(false)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum SubscriptionKind {
    AttachedBoundary,
    WaitStateCatch,
    EventSubProcess,
}

fn validate_subscription_against_definition(
    definition: &WorkflowDefinition,
    subscription_id: &NodeId,
    subscription: &ActiveBoundarySubscription,
) -> Result<SubscriptionKind, DomainError> {
    if let Some((owner, boundary)) = definition.boundary_event(subscription_id) {
        if owner != &subscription.attached_node_id
            || boundary.target != subscription.target_node_id
            || boundary.cancel_activity != subscription.cancel_activity
            || boundary.trigger != subscription.trigger
        {
            return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                subscription_id.clone(),
            ));
        }
        return Ok(SubscriptionKind::AttachedBoundary);
    }
    if let Ok(node) = definition.node(subscription_id) {
        match node {
            Node::IntermediateCatchEvent { trigger, next } => {
                if &subscription.attached_node_id != subscription_id
                    || &subscription.target_node_id != next
                    || !subscription.cancel_activity
                    || &subscription.trigger != trigger
                {
                    return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                        subscription_id.clone(),
                    ));
                }
                return Ok(SubscriptionKind::WaitStateCatch);
            }
            Node::ReceiveTask { message_ref, next } => {
                let expected_trigger = BoundaryTrigger::Message {
                    message_ref: message_ref.clone(),
                };
                if &subscription.attached_node_id != subscription_id
                    || &subscription.target_node_id != next
                    || !subscription.cancel_activity
                    || subscription.trigger != expected_trigger
                {
                    return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                        subscription_id.clone(),
                    ));
                }
                return Ok(SubscriptionKind::WaitStateCatch);
            }
            Node::EventSubProcess {
                interrupt_parent_scope,
                trigger,
                ..
            } => {
                let expected_owner = definition
                    .owner_scope_id(subscription_id)
                    .unwrap_or(&definition.start_node);
                if &subscription.attached_node_id != expected_owner
                    || &subscription.target_node_id != subscription_id
                    || subscription.cancel_activity != *interrupt_parent_scope
                    || &subscription.trigger != trigger
                {
                    return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                        subscription_id.clone(),
                    ));
                }
                return Ok(SubscriptionKind::EventSubProcess);
            }
            _ => {}
        }
    }
    if let Ok(Node::EventBasedGateway { branches }) = definition.node(&subscription.attached_node_id)
        && let Some(branch) = branches
            .iter()
            .find(|branch| &branch.catch_node_id == subscription_id)
    {
        if branch.target != subscription.target_node_id
            || !subscription.cancel_activity
            || branch.trigger != subscription.trigger
        {
            return Err(DomainError::BoundarySubscriptionDefinitionMismatch(
                subscription_id.clone(),
            ));
        }
        return Ok(SubscriptionKind::WaitStateCatch);
    }
    Err(DomainError::UnknownBoundaryEvent(subscription_id.clone()))
}

#[allow(clippy::too_many_lines)]
fn trigger_boundary_event(
    definition: &WorkflowDefinition,
    state: &InstanceState,
    boundary_event_id: &NodeId,
    context: DecisionContext<'_>,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let subscription = state
        .active_boundary_subscriptions
        .get(boundary_event_id)
        .ok_or_else(|| DomainError::BoundaryEventNotArmed(boundary_event_id.clone()))?;
    let mut routing = RoutingState::from(state);
    let mut agenda = ExecutionAgenda::new();
    let mut events = Vec::new();
    let mut variables = state_variables_with_context(state, context.variables);
    fire_subscription(
        definition,
        &mut routing,
        &mut agenda,
        boundary_event_id,
        subscription,
        occurred_at_epoch_ms,
        &mut events,
    )?;
    events.extend(run_agenda(
        definition,
        &mut agenda,
        &mut variables,
        &mut routing,
        context.configuration,
        state.root_instance_id.as_ref(),
        state.sequence,
        occurred_at_epoch_ms,
    )?);
    Ok(events)
}

#[allow(clippy::too_many_lines)]
fn fire_subscription(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    subscription_id: &NodeId,
    subscription: &ActiveBoundarySubscription,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let kind = validate_subscription_against_definition(definition, subscription_id, subscription)?;
    let owner = &subscription.attached_node_id;
    let target = &subscription.target_node_id;
    let cancel_activity = subscription.cancel_activity;

    match kind {
        SubscriptionKind::WaitStateCatch => {
            if !routing.active_boundary_subscriptions.contains_key(subscription_id) {
                return Err(DomainError::BoundaryOwnerNotActive(owner.clone()));
            }
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: subscription_id.clone(),
                attached_node_id: owner.clone(),
                target_node_id: target.clone(),
                cancel_activity: true,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            let scope_id = active_scope_in_routing(definition, routing, owner)?;
            routing.disarm_boundaries(owner);
            emit_node_listeners(
                definition,
                owner,
                ListenerEvent::NodeEnd,
                occurred_at_epoch_ms,
                events,
            );
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: target.clone(),
                scope_id,
            });
            Ok(())
        }
        SubscriptionKind::EventSubProcess => {
            let parent_scope_node = definition.owner_scope_id(subscription_id);
            let parent_scope_instance = if let Some(parent_node) = parent_scope_node {
                let found = routing
                    .active_scopes
                    .iter()
                    .find(|(_, scope)| &scope.scope_node_id == parent_node)
                    .map(|(id, _)| id.clone())
                    .ok_or_else(|| DomainError::BoundaryOwnerNotActive(parent_node.clone()))?;
                Some(found)
            } else {
                None
            };
            if cancel_activity {
                if let Some(ref parent_id) = parent_scope_instance {
                    cancel_scope_children(
                        definition,
                        routing,
                        parent_id,
                        &format!("event_subprocess:{subscription_id}"),
                        occurred_at_epoch_ms,
                        events,
                    )?;
                } else {
                    cancel_root_work_for_event_subprocess(
                        definition,
                        routing,
                        &format!("event_subprocess:{subscription_id}"),
                        occurred_at_epoch_ms,
                        events,
                    );
                }
            }
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: subscription_id.clone(),
                attached_node_id: owner.clone(),
                target_node_id: target.clone(),
                cancel_activity,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            if cancel_activity {
                routing.disarm_boundaries(owner);
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: subscription_id.clone(),
                scope_id: parent_scope_instance,
            });
            Ok(())
        }
        SubscriptionKind::AttachedBoundary => {
            let normal_tokens = routing.active_tokens.get(owner).copied().unwrap_or_default();
            let multi_instance = routing.active_multi_instances.get(owner).cloned();
            let active_scope = routing
                .active_scopes
                .iter()
                .find(|(_, scope)| &scope.scope_node_id == owner)
                .map(|(id, scope)| (id.clone(), scope.parent_scope_instance_id.clone()));
            let has_wait_catch = routing.active_boundary_subscriptions.contains_key(owner);
            if normal_tokens == 0
                && multi_instance.is_none()
                && active_scope.is_none()
                && !has_wait_catch
            {
                return Err(DomainError::BoundaryOwnerNotActive(owner.clone()));
            }
            let cancelled_iterations = if cancel_activity {
                multi_instance
                    .map(|active| active.active_iterations.iter().copied().collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let cancelled_task_tokens = u32::from(cancel_activity && normal_tokens > 0);
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: subscription_id.clone(),
                attached_node_id: owner.clone(),
                target_node_id: target.clone(),
                cancel_activity,
                cancelled_iterations,
                cancelled_task_tokens,
                occurred_at_epoch_ms,
            });
            if cancel_activity {
                if let Some((scope_instance_id, parent_scope_id)) = active_scope {
                    agenda.plan(AgendaOperation::DestroyScope {
                        scope_instance_id,
                        reason: format!("boundary:{subscription_id}"),
                    });
                    agenda.plan(AgendaOperation::ContinueNode {
                        node_id: target.clone(),
                        scope_id: parent_scope_id,
                    });
                } else {
                    if matches!(definition.node(owner)?, Node::UserTask { .. }) {
                        events.push(DomainEvent::UserTaskCancelled {
                            node_id: owner.clone(),
                            reason: format!("boundary:{subscription_id}"),
                            occurred_at_epoch_ms,
                        });
                        emit_node_listeners(
                            definition,
                            owner,
                            ListenerEvent::TaskCancel,
                            occurred_at_epoch_ms,
                            events,
                        );
                    }
                    if let Some(child) = routing.active_child_workflows.remove(owner) {
                        events.push(DomainEvent::ChildWorkflowCancelRequested {
                            node_id: owner.clone(),
                            child_instance_id: child.child_instance_id,
                            reason: format!("boundary:{subscription_id}"),
                            occurred_at_epoch_ms,
                        });
                    }
                    let scope_id = active_scope_in_routing(definition, routing, owner)?;
                    routing.cancel_activity(owner, cancelled_task_tokens)?;
                    agenda.plan(AgendaOperation::ContinueNode {
                        node_id: target.clone(),
                        scope_id,
                    });
                }
            } else {
                let target_scope = if let Some((_, parent_scope_id)) = active_scope {
                    parent_scope_id
                } else {
                    active_scope_in_routing(definition, routing, owner)?
                };
                agenda.plan(AgendaOperation::ContinueNode {
                    node_id: target.clone(),
                    scope_id: target_scope,
                });
            }
            Ok(())
        }
    }
}

fn active_scope_in_routing(
    definition: &WorkflowDefinition,
    routing: &RoutingState,
    node_id: &NodeId,
) -> Result<Option<ScopeInstanceId>, DomainError> {
    let Some(owner_scope_id) = definition.owner_scope_id(node_id) else {
        return Ok(None);
    };
    let mut matches = routing
        .active_scopes
        .iter()
        .filter(|(_, scope)| &scope.scope_node_id == owner_scope_id)
        .map(|(id, _)| id.clone());
    let found = matches.next();
    if found.is_some() && matches.next().is_some() {
        return Err(DomainError::AmbiguousActiveScope(owner_scope_id.clone()));
    }
    found
        .map(Some)
        .ok_or_else(|| DomainError::ScopeNotActive(owner_scope_id.clone()))
}

fn cancel_root_work_for_event_subprocess(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    reason: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    let token_nodes: Vec<NodeId> = routing.active_tokens.keys().cloned().collect();
    for node_id in token_nodes {
        if matches!(definition.nodes.get(&node_id), Some(Node::UserTask { .. })) {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
            emit_node_listeners(
                definition,
                &node_id,
                ListenerEvent::TaskCancel,
                occurred_at_epoch_ms,
                events,
            );
        }
    }
    let children: Vec<_> = routing.active_child_workflows.iter().map(|(n, c)| (n.clone(), c.clone())).collect();
    for (node_id, child) in children {
        events.push(DomainEvent::ChildWorkflowCancelRequested {
            node_id,
            child_instance_id: child.child_instance_id,
            reason: reason.to_owned(),
            occurred_at_epoch_ms,
        });
    }
    let mut scopes: Vec<_> = routing
        .active_scopes
        .iter()
        .map(|(id, s)| (id.clone(), s.scope_node_id.clone()))
        .collect();
    scopes.sort_by(|(a, _), (b, _)| {
        b.as_str()
            .len()
            .cmp(&a.as_str().len())
            .then_with(|| a.cmp(b))
    });
    for (scope_instance_id, scope_node_id) in scopes {
        events.push(DomainEvent::ScopeCancelled {
            scope_instance_id,
            scope_node_id,
            reason: reason.to_owned(),
            occurred_at_epoch_ms,
        });
    }
    routing.active_tokens.clear();
    routing.pending_joins.clear();
    routing.active_multi_instances.clear();
    routing.active_boundary_subscriptions.clear();
    routing.active_scopes.clear();
    routing.active_child_workflows.clear();
}

fn cancel_scope_children(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    parent_scope_instance_id: &ScopeInstanceId,
    reason: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let parent_scope_node = routing
        .active_scopes
        .get(parent_scope_instance_id)
        .ok_or_else(|| DomainError::ScopeInstanceNotActive(parent_scope_instance_id.clone()))?
        .scope_node_id
        .clone();
    // Destroy any descendant scopes first.
    let child_scopes: Vec<ScopeInstanceId> = routing
        .active_scopes
        .iter()
        .filter(|(_, s)| s.parent_scope_instance_id.as_ref() == Some(parent_scope_instance_id))
        .map(|(id, _)| id.clone())
        .collect();
    for child_id in child_scopes {
        destroy_scope_recursive(
            definition,
            routing,
            &child_id,
            reason,
            occurred_at_epoch_ms,
            events,
        )?;
    }
    // Cancel all nodes directly owned by parent_scope_node.
    let owned_nodes: Vec<NodeId> = definition
        .nodes
        .keys()
        .filter(|node_id| definition.owner_scope_id(node_id) == Some(&parent_scope_node))
        .cloned()
        .collect();
    for node_id in &owned_nodes {
        let had_token = routing.active_tokens.remove(node_id).unwrap_or_default() > 0;
        let had_mi = routing.active_multi_instances.remove(node_id).is_some();
        if (had_token || had_mi)
            && matches!(definition.nodes.get(node_id), Some(Node::UserTask { .. }))
        {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
            emit_node_listeners(
                definition,
                node_id,
                ListenerEvent::TaskCancel,
                occurred_at_epoch_ms,
                events,
            );
        }
        if let Some(child) = routing.active_child_workflows.remove(node_id) {
            events.push(DomainEvent::ChildWorkflowCancelRequested {
                node_id: node_id.clone(),
                child_instance_id: child.child_instance_id,
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
        }
        routing.pending_joins.remove(node_id);
        disarm_boundary_events(node_id, routing, occurred_at_epoch_ms, events);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn start_multi_instance(
    node_id: &NodeId,
    task_type: &TaskType,
    spec: &MultiInstanceDefinition,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    configuration: &ResolvedConfigSnapshot,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let (total_instances, items) = materialize_multi_instance(node_id, spec, variables)?;
    if total_instances > configuration.engine.max_multi_instance_cardinality {
        return Err(DomainError::MultiInstanceCardinalityExceeded {
            node: node_id.clone(),
            actual: total_instances,
            configured_limit: configuration.engine.max_multi_instance_cardinality,
        });
    }
    let max_parallelism = match spec.mode {
        MultiInstanceMode::Sequential => 1,
        MultiInstanceMode::Parallel => spec
            .max_parallelism
            .unwrap_or(configuration.engine.default_multi_instance_parallelism),
    }
    .min(total_instances.max(1));
    let active = ActiveMultiInstance {
        task_type: task_type.clone(),
        mode: spec.mode,
        total_instances,
        next_iteration: 0,
        max_parallelism,
        item_variable: spec.item_variable.clone(),
        items: items.clone(),
        active_iterations: BTreeSet::new(),
        completed_iterations: BTreeSet::new(),
        iteration_outputs: BTreeMap::new(),
    };
    routing.start_multi_instance(node_id, active)?;
    events.push(DomainEvent::MultiInstanceStarted {
        node_id: node_id.clone(),
        task_type: task_type.clone(),
        mode: spec.mode,
        total_instances,
        max_parallelism,
        item_variable: spec.item_variable.clone(),
        items,
        occurred_at_epoch_ms,
    });

    if total_instances == 0 {
        routing.finish_multi_instance(node_id);
        events.push(DomainEvent::MultiInstanceCompleted {
            node_id: node_id.clone(),
            completion_condition_satisfied: false,
            cancelled_iterations: Vec::new(),
            occurred_at_epoch_ms,
        });
        return Ok(true);
    }
    for _ in 0..max_parallelism {
        let (iteration, task_type, item) = routing.activate_next_multi_instance(node_id)?;
        events.push(DomainEvent::MultiInstanceIterationActivated {
            node_id: node_id.clone(),
            task_type,
            iteration,
            item,
            occurred_at_epoch_ms,
        });
    }
    Ok(false)
}

fn materialize_multi_instance(
    node_id: &NodeId,
    spec: &MultiInstanceDefinition,
    variables: &BTreeMap<String, WorkflowValue>,
) -> Result<(u32, Vec<WorkflowValue>), DomainError> {
    let items = if let Some(expression) = &spec.collection_expression {
        let variable = expression_variable(expression);
        match variables.get(variable) {
            Some(WorkflowValue::List(items)) if items.iter().all(WorkflowValue::is_scalar) => {
                items.clone()
            }
            Some(value) => {
                return Err(DomainError::MultiInstanceCollectionTypeMismatch {
                    node: node_id.clone(),
                    actual: value.type_name(),
                });
            }
            None => {
                return Err(DomainError::MultiInstanceInputMissing {
                    node: node_id.clone(),
                    expression: expression.clone(),
                });
            }
        }
    } else {
        Vec::new()
    };
    let collection_count =
        u32::try_from(items.len()).map_err(|_| DomainError::TokenCountOverflow(node_id.clone()))?;
    let cardinality = spec
        .cardinality_expression
        .as_deref()
        .map(|expression| resolve_cardinality(node_id, expression, variables))
        .transpose()?;
    if spec.collection_expression.is_some()
        && let Some(cardinality) = cardinality
        && cardinality != collection_count
    {
        return Err(DomainError::MultiInstanceCardinalityMismatch {
            node: node_id.clone(),
            collection_count,
            cardinality,
        });
    }
    Ok((cardinality.unwrap_or(collection_count), items))
}

fn resolve_cardinality(
    node_id: &NodeId,
    expression: &str,
    variables: &BTreeMap<String, WorkflowValue>,
) -> Result<u32, DomainError> {
    let value = expression
        .trim()
        .parse::<i64>()
        .ok()
        .or_else(|| match variables.get(expression_variable(expression)) {
            Some(WorkflowValue::Integer(value)) => Some(*value),
            _ => None,
        })
        .ok_or_else(|| DomainError::InvalidMultiInstanceCardinality {
            node: node_id.clone(),
            expression: expression.to_owned(),
        })?;
    u32::try_from(value).map_err(|_| DomainError::InvalidMultiInstanceCardinality {
        node: node_id.clone(),
        expression: expression.to_owned(),
    })
}

fn expression_variable(expression: &str) -> &str {
    let trimmed = expression.trim();
    trimmed
        .strip_prefix("${")
        .and_then(|value| value.strip_suffix('}'))
        .unwrap_or(trimmed)
        .trim()
}

fn arm_boundary_events(
    definition: &WorkflowDefinition,
    node_id: &NodeId,
    routing: &mut RoutingState,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    for boundary in definition.boundary_events(node_id) {
        routing.arm_boundary(
            boundary.id.clone(),
            ActiveBoundarySubscription {
                attached_node_id: node_id.clone(),
                target_node_id: boundary.target.clone(),
                cancel_activity: boundary.cancel_activity,
                trigger: boundary.trigger.clone(),
                armed_at_epoch_ms: occurred_at_epoch_ms,
            },
        )?;
        events.push(DomainEvent::BoundaryEventArmed {
            boundary_event_id: boundary.id.clone(),
            attached_node_id: node_id.clone(),
            target_node_id: boundary.target.clone(),
            cancel_activity: boundary.cancel_activity,
            trigger: boundary.trigger.clone(),
            occurred_at_epoch_ms,
        });
    }
    Ok(())
}

fn disarm_boundary_events(
    node_id: &NodeId,
    routing: &mut RoutingState,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) {
    let boundary_event_ids = routing.disarm_boundaries(node_id);
    if !boundary_event_ids.is_empty() {
        events.push(DomainEvent::BoundaryEventsDisarmed {
            attached_node_id: node_id.clone(),
            boundary_event_ids,
            occurred_at_epoch_ms,
        });
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn run_agenda(
    definition: &WorkflowDefinition,
    agenda: &mut ExecutionAgenda,
    variables: &mut BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    configuration: &ResolvedConfigSnapshot,
    root_instance_id: Option<&InstanceId>,
    base_sequence: u64,
    occurred_at_epoch_ms: u64,
) -> Result<Vec<DomainEvent>, DomainError> {
    let mut events = Vec::new();
    let max_steps = definition
        .nodes
        .len()
        .saturating_mul(4)
        .max(16)
        .saturating_add(configuration.engine.max_loop_iterations as usize);
    let mut steps = 0_usize;
    let max_expr_steps = configuration.engine.max_expression_eval_steps;

    loop {
        while let Some(operation) = agenda.pop_next() {
            steps = steps.saturating_add(1);
            if steps > max_steps {
                return Err(DomainError::AutomaticTransitionLimitExceeded(
                    definition.start_node.clone(),
                ));
            }
            match operation {
                AgendaOperation::ContinueNode {
                    node_id: current,
                    scope_id: current_scope_instance_id,
                } => {
                    let visits = routing.record_node_visit(&current);
                    if visits > configuration.engine.max_loop_iterations {
                        return Err(DomainError::LoopIterationLimitExceeded {
                            node: current,
                            configured_limit: configuration.engine.max_loop_iterations,
                        });
                    }
                    let scoped_vars = ScopedVariableView::new(
                        variables,
                        &routing.active_scopes,
                        current_scope_instance_id.as_ref(),
                    )
                    .flatten();
                    match definition.node(&current)? {
                        Node::ServiceTask { task_type, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    task_type,
                                    spec,
                                    &scoped_vars,
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                routing.activate_task(&current)?;
                                events.push(DomainEvent::ServiceTaskActivated {
                                    node_id: current.clone(),
                                    task_type: task_type.clone(),
                                    occurred_at_epoch_ms,
                                });
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::UserTask {
                            task_type,
                            assignment_policy_ref,
                            form_key,
                            result_variable: _,
                            next,
                        } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    task_type,
                                    spec,
                                    &scoped_vars,
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                routing.activate_task(&current)?;
                                events.push(DomainEvent::UserTaskActivated {
                                    node_id: current.clone(),
                                    task_type: task_type.clone(),
                                    assignment_policy_ref: assignment_policy_ref.clone(),
                                    form_key: form_key.clone(),
                                    occurred_at_epoch_ms,
                                });
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::TaskCreate,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::ScriptTask {
                            task_type,
                            implementation_ref,
                            implementation_version,
                            next,
                        } => {
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    task_type,
                                    spec,
                                    &scoped_vars,
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                routing.activate_task(&current)?;
                                events.push(DomainEvent::ScriptTaskActivated {
                                    node_id: current.clone(),
                                    task_type: task_type.clone(),
                                    implementation_ref: implementation_ref.clone(),
                                    implementation_version: implementation_version.clone(),
                                    occurred_at_epoch_ms,
                                });
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::CallActivity {
                            called_workflow,
                            called_version,
                            input_mappings,
                            next,
                            ..
                        } => {
                            let task_type = TaskType::new(match called_version {
                                Some(version) => format!("call:{called_workflow}@{version}"),
                                None => format!("call:{called_workflow}"),
                            })
                            .expect("validated call activity produces a non-empty task type");
                            if let Some(spec) = definition
                                .node_execution_metadata(&current)
                                .and_then(|metadata| metadata.multi_instance.as_ref())
                            {
                                let completed = start_multi_instance(
                                    &current,
                                    &task_type,
                                    spec,
                                    &scoped_vars,
                                    routing,
                                    configuration,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                                if completed {
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                } else {
                                    arm_boundary_events(
                                        definition,
                                        &current,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                }
                            } else {
                                let input_variables = if input_mappings.is_empty() {
                                    scoped_vars.clone()
                                } else {
                                    let mut mapped = BTreeMap::new();
                                    for mapping in input_mappings {
                                        let val = eval_feel(
                                            &mapping.source_expr,
                                            &scoped_vars,
                                            max_expr_steps,
                                        )?;
                                        mapped.insert(mapping.target_variable.clone(), val);
                                    }
                                    mapped
                                };
                                let child_seq = base_sequence
                                    .saturating_add(events.len() as u64)
                                    .saturating_add(1);
                                let child_instance_id = InstanceId::new(format!(
                                    "call-{current}-seq-{child_seq}"
                                ))
                                .map_err(|_| {
                                    DomainError::InvalidScopeInstanceIdentity(current.clone())
                                })?;
                                routing.activate_task(&current)?;
                                routing.active_child_workflows.insert(
                                    current.clone(),
                                    ActiveChildWorkflow {
                                        child_instance_id: child_instance_id.clone(),
                                        called_workflow: called_workflow.clone(),
                                        called_version: called_version.clone(),
                                    },
                                );
                                events.push(DomainEvent::ChildWorkflowRequested {
                                    node_id: current.clone(),
                                    called_workflow: called_workflow.clone(),
                                    called_version: called_version.clone(),
                                    child_instance_id,
                                    root_instance_id: root_instance_id.cloned(),
                                    input_variables,
                                    occurred_at_epoch_ms,
                                });
                                arm_boundary_events(
                                    definition,
                                    &current,
                                    routing,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                )?;
                            }
                        }
                        Node::DecisionTask {
                            decision_table_id,
                            next,
                        } => {
                            let outputs = evaluate_decision_table(
                                definition
                                    .decision_tables
                                    .get(decision_table_id)
                                    .ok_or_else(|| {
                                        DomainError::MissingDecisionTable(
                                            decision_table_id.clone(),
                                        )
                                    })?,
                                &scoped_vars,
                            )?;
                            for (name, value) in &outputs {
                                write_scoped_variable(
                                    variables,
                                    &mut routing.active_scopes,
                                    current_scope_instance_id.as_ref(),
                                    name.clone(),
                                    value.clone(),
                                    false,
                                )?;
                                agenda.record_changed_variable(name.clone());
                            }
                            events.push(DomainEvent::DecisionTaskEvaluated {
                                node_id: current,
                                decision_table_id: decision_table_id.clone(),
                                outputs,
                                occurred_at_epoch_ms,
                            });
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: next.clone(),
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::End => {
                            agenda.plan_front(AgendaOperation::EndExecution {
                                node_id: current,
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::Start { next } => {
                            if definition.owner_scope_id(&current).is_none()
                                || current_scope_instance_id.is_none()
                            {
                                return Err(DomainError::TransitionToStartNode(current));
                            }
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: next.clone(),
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::ExclusiveGateway { transitions, .. } => {
                            let target = select_transition(
                                &current,
                                transitions,
                                &scoped_vars,
                                max_expr_steps,
                            )?
                            .clone();
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: target,
                                scope_id: current_scope_instance_id,
                            });
                        }
                        Node::ParallelSplit { targets, join } => {
                            routing.open_join(join, targets.len())?;
                            events.push(DomainEvent::GatewaySplitActivated {
                                gateway_id: current,
                                join_gateway_id: Some(join.clone()),
                                selected_targets: targets.clone(),
                                occurred_at_epoch_ms,
                            });
                            for target in targets {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: target.clone(),
                                    scope_id: current_scope_instance_id.clone(),
                                });
                            }
                        }
                        Node::InclusiveSplit {
                            transitions, join, ..
                        } => {
                            let selected = select_transitions(
                                &current,
                                transitions,
                                &scoped_vars,
                                max_expr_steps,
                            )?;
                            if let Some(join_id) = join {
                                routing.open_join(join_id, selected.len())?;
                            }
                            events.push(DomainEvent::GatewaySplitActivated {
                                gateway_id: current,
                                join_gateway_id: join.clone(),
                                selected_targets: selected.clone(),
                                occurred_at_epoch_ms,
                            });
                            for target in selected {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: target,
                                    scope_id: current_scope_instance_id.clone(),
                                });
                            }
                        }
                        Node::ParallelJoin { next, .. } => {
                            let complete = routing.arrive(&current)?;
                            events.push(DomainEvent::GatewayTokenArrived {
                                gateway_id: current.clone(),
                                occurred_at_epoch_ms,
                            });
                            if complete {
                                routing.close_join(&current);
                                events.push(DomainEvent::GatewayJoined {
                                    gateway_id: current,
                                    occurred_at_epoch_ms,
                                });
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next.clone(),
                                    scope_id: current_scope_instance_id,
                                });
                            }
                        }
                        Node::InclusiveJoin { split, next } => {
                            if split.is_some() {
                                let complete = routing.arrive(&current)?;
                                events.push(DomainEvent::GatewayTokenArrived {
                                    gateway_id: current.clone(),
                                    occurred_at_epoch_ms,
                                });
                                if complete {
                                    routing.close_join(&current);
                                    events.push(DomainEvent::GatewayJoined {
                                        gateway_id: current,
                                        occurred_at_epoch_ms,
                                    });
                                    agenda.plan(AgendaOperation::ContinueNode {
                                        node_id: next.clone(),
                                        scope_id: current_scope_instance_id,
                                    });
                                }
                            } else {
                                routing.arrive_unstructured(&current)?;
                                events.push(DomainEvent::GatewayTokenArrived {
                                    gateway_id: current,
                                    occurred_at_epoch_ms,
                                });
                            }
                        }
                        Node::SubProcess { start, .. } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let (scope_instance_id, invocation) = routing.enter_scope(
                                &current,
                                start,
                                current_scope_instance_id.clone(),
                            )?;
                            events.push(DomainEvent::ScopeEntered {
                                scope_instance_id: scope_instance_id.clone(),
                                scope_node_id: current.clone(),
                                start_node_id: start.clone(),
                                parent_scope_instance_id: current_scope_instance_id,
                                invocation,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            arm_event_subprocesses(
                                definition,
                                Some(&current),
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: start.clone(),
                                scope_id: Some(scope_instance_id),
                            });
                        }
                        Node::EventSubProcess { start, .. } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let (scope_instance_id, invocation) = routing.enter_scope(
                                &current,
                                start,
                                current_scope_instance_id.clone(),
                            )?;
                            events.push(DomainEvent::ScopeEntered {
                                scope_instance_id: scope_instance_id.clone(),
                                scope_node_id: current.clone(),
                                start_node_id: start.clone(),
                                parent_scope_instance_id: current_scope_instance_id,
                                invocation,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: start.clone(),
                                scope_id: Some(scope_instance_id),
                            });
                        }
                        Node::TypedEnd {
                            kind,
                            code,
                            terminate_all,
                        } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            match kind {
                                EndEventKind::None => {
                                    agenda.plan_front(AgendaOperation::EndExecution {
                                        node_id: current,
                                        scope_id: current_scope_instance_id,
                                    });
                                }
                                EndEventKind::Terminate => {
                                    if !*terminate_all
                                        && let Some(owner_scope_id) =
                                            definition.owner_scope_id(&current)
                                    {
                                        let scope_instance_id = current_scope_instance_id
                                            .ok_or_else(|| {
                                                DomainError::ScopeContextMissing(current.clone())
                                            })?;
                                        cancel_scope_children(
                                            definition,
                                            routing,
                                            &scope_instance_id,
                                            &format!("terminate:{current}"),
                                            occurred_at_epoch_ms,
                                            &mut events,
                                        )?;
                                        agenda.plan_front(AgendaOperation::EndExecution {
                                            node_id: current,
                                            scope_id: Some(scope_instance_id),
                                        });
                                        let _ = owner_scope_id;
                                    } else {
                                        cancel_root_work_for_event_subprocess(
                                            definition,
                                            routing,
                                            &format!("terminate:{current}"),
                                            occurred_at_epoch_ms,
                                            &mut events,
                                        );
                                        emit_process_listeners(
                                            definition,
                                            ListenerEvent::ProcessEnd,
                                            occurred_at_epoch_ms,
                                            &mut events,
                                        );
                                        events.push(DomainEvent::WorkflowCompleted {
                                            occurred_at_epoch_ms,
                                        });
                                        return Ok(events);
                                    }
                                }
                                EndEventKind::Error => {
                                    agenda.plan_front(AgendaOperation::PropagateError {
                                        from_scope_id: current_scope_instance_id,
                                        origin_node: current,
                                        error_code: code.clone().unwrap_or_default(),
                                    });
                                }
                                EndEventKind::Escalation => {
                                    let escalation_code = code.clone().unwrap_or_default();
                                    let interrupted = propagate_escalation(
                                        definition,
                                        routing,
                                        agenda,
                                        current_scope_instance_id.as_ref(),
                                        &current,
                                        &escalation_code,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                    if !interrupted {
                                        agenda.plan_front(AgendaOperation::EndExecution {
                                            node_id: current,
                                            scope_id: current_scope_instance_id,
                                        });
                                    }
                                }
                                EndEventKind::Compensation => {
                                    let activity_id = code
                                        .as_deref()
                                        .filter(|c| !c.trim().is_empty())
                                        .map(|c| NodeId::new(c.to_owned()))
                                        .transpose()
                                        .map_err(|_| {
                                            DomainError::UnknownNode(current.clone())
                                        })?;
                                    events.push(DomainEvent::CompensationTriggered {
                                        origin_node_id: current.clone(),
                                        activity_id,
                                        occurred_at_epoch_ms,
                                    });
                                    agenda.plan_front(AgendaOperation::EndExecution {
                                        node_id: current,
                                        scope_id: current_scope_instance_id,
                                    });
                                }
                            }
                        }
                        Node::IntermediateCatchEvent { trigger, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let immediate_fire = match trigger {
                                BoundaryTrigger::Conditional { .. } => definition
                                    .conditional_expr(&current)
                                    .map(|condition| {
                                        eval_feel_bool(condition, &scoped_vars, max_expr_steps)
                                    })
                                    .transpose()?
                                    .unwrap_or(false),
                                _ => false,
                            };
                            if immediate_fire {
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::NodeEnd,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next.clone(),
                                    scope_id: current_scope_instance_id,
                                });
                            } else {
                                routing.arm_boundary(
                                    current.clone(),
                                    ActiveBoundarySubscription {
                                        attached_node_id: current.clone(),
                                        target_node_id: next.clone(),
                                        cancel_activity: true,
                                        trigger: trigger.clone(),
                                        armed_at_epoch_ms: occurred_at_epoch_ms,
                                    },
                                )?;
                                events.push(DomainEvent::BoundaryEventArmed {
                                    boundary_event_id: current.clone(),
                                    attached_node_id: current.clone(),
                                    target_node_id: next.clone(),
                                    cancel_activity: true,
                                    trigger: trigger.clone(),
                                    occurred_at_epoch_ms,
                                });
                            }
                        }
                        Node::ReceiveTask { message_ref, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let trigger = BoundaryTrigger::Message {
                                message_ref: message_ref.clone(),
                            };
                            routing.arm_boundary(
                                current.clone(),
                                ActiveBoundarySubscription {
                                    attached_node_id: current.clone(),
                                    target_node_id: next.clone(),
                                    cancel_activity: true,
                                    trigger: trigger.clone(),
                                    armed_at_epoch_ms: occurred_at_epoch_ms,
                                },
                            )?;
                            events.push(DomainEvent::BoundaryEventArmed {
                                boundary_event_id: current.clone(),
                                attached_node_id: current.clone(),
                                target_node_id: next.clone(),
                                cancel_activity: true,
                                trigger,
                                occurred_at_epoch_ms,
                            });
                            arm_boundary_events(
                                definition,
                                &current,
                                routing,
                                occurred_at_epoch_ms,
                                &mut events,
                            )?;
                        }
                        Node::IntermediateThrowEvent { trigger, next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let mut continue_normal = true;
                            match trigger {
                                ThrowEventTrigger::None => {}
                                ThrowEventTrigger::Signal { signal_ref } => {
                                    events.push(DomainEvent::SignalBroadcasted {
                                        origin_node_id: current.clone(),
                                        signal_ref: signal_ref.clone(),
                                        variables: scoped_vars,
                                        occurred_at_epoch_ms,
                                    });
                                    let interrupted = deliver_local_signal(
                                        definition,
                                        routing,
                                        agenda,
                                        signal_ref,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                    if interrupted {
                                        continue_normal = false;
                                    }
                                }
                                ThrowEventTrigger::Escalation { escalation_ref } => {
                                    let interrupted = propagate_escalation(
                                        definition,
                                        routing,
                                        agenda,
                                        current_scope_instance_id.as_ref(),
                                        &current,
                                        escalation_ref,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    )?;
                                    if interrupted {
                                        continue_normal = false;
                                    }
                                }
                                ThrowEventTrigger::Compensation { activity_id } => {
                                    events.push(DomainEvent::CompensationTriggered {
                                        origin_node_id: current.clone(),
                                        activity_id: activity_id.clone(),
                                        occurred_at_epoch_ms,
                                    });
                                }
                            }
                            if continue_normal {
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::NodeEnd,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: next.clone(),
                                    scope_id: current_scope_instance_id,
                                });
                            }
                        }
                        Node::EventBasedGateway { branches } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            let mut immediate_target = None;
                            for branch in branches {
                                if matches!(branch.trigger, BoundaryTrigger::Conditional { .. })
                                    && let Some(condition) =
                                        definition.conditional_expr(&branch.catch_node_id)
                                    && eval_feel_bool(condition, &scoped_vars, max_expr_steps)?
                                {
                                    immediate_target = Some(branch.target.clone());
                                    break;
                                }
                            }
                            if let Some(target) = immediate_target {
                                emit_node_listeners(
                                    definition,
                                    &current,
                                    ListenerEvent::NodeEnd,
                                    occurred_at_epoch_ms,
                                    &mut events,
                                );
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: target,
                                    scope_id: current_scope_instance_id,
                                });
                            } else {
                                for branch in branches {
                                    routing.arm_boundary(
                                        branch.catch_node_id.clone(),
                                        ActiveBoundarySubscription {
                                            attached_node_id: current.clone(),
                                            target_node_id: branch.target.clone(),
                                            cancel_activity: true,
                                            trigger: branch.trigger.clone(),
                                            armed_at_epoch_ms: occurred_at_epoch_ms,
                                        },
                                    )?;
                                    events.push(DomainEvent::BoundaryEventArmed {
                                        boundary_event_id: branch.catch_node_id.clone(),
                                        attached_node_id: current.clone(),
                                        target_node_id: branch.target.clone(),
                                        cancel_activity: true,
                                        trigger: branch.trigger.clone(),
                                        occurred_at_epoch_ms,
                                    });
                                }
                            }
                        }
                        Node::ManualTask { next } => {
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeStart,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            emit_node_listeners(
                                definition,
                                &current,
                                ListenerEvent::NodeEnd,
                                occurred_at_epoch_ms,
                                &mut events,
                            );
                            agenda.plan(AgendaOperation::ContinueNode {
                                node_id: next.clone(),
                                scope_id: current_scope_instance_id,
                            });
                        }
                    }
                }
                AgendaOperation::TakeOutgoingFlows { node_id, scope_id } => {
                    for target in definition.node(&node_id)?.targets_vec() {
                        agenda.plan(AgendaOperation::ContinueNode {
                            node_id: target,
                            scope_id: scope_id.clone(),
                        });
                    }
                }
                AgendaOperation::EndExecution { node_id, scope_id } => {
                    if let Some(owner_scope_id) = definition.owner_scope_id(&node_id) {
                        let scope_instance_id = scope_id
                            .ok_or_else(|| DomainError::ScopeContextMissing(node_id.clone()))?;
                        let completed_scope =
                            routing.complete_scope(&scope_instance_id, owner_scope_id)?;
                        events.push(DomainEvent::ScopeCompleted {
                            scope_instance_id,
                            scope_node_id: owner_scope_id.clone(),
                            end_node_id: node_id.clone(),
                            occurred_at_epoch_ms,
                        });
                        disarm_boundary_events(
                            owner_scope_id,
                            routing,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        emit_node_listeners(
                            definition,
                            owner_scope_id,
                            ListenerEvent::NodeEnd,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        match definition.node(owner_scope_id)? {
                            Node::SubProcess { .. } => {
                                agenda.plan(AgendaOperation::ContinueNode {
                                    node_id: definition.sub_process_exit(owner_scope_id)?.clone(),
                                    scope_id: completed_scope.parent_scope_instance_id,
                                });
                            }
                            Node::EventSubProcess {
                                interrupt_parent_scope,
                                ..
                            } => {
                                if *interrupt_parent_scope
                                    && let Some(parent_scope_id) =
                                        completed_scope.parent_scope_instance_id
                                    && let Some(parent_scope) =
                                        routing.active_scopes.get(&parent_scope_id).cloned()
                                {
                                    let _ = routing.complete_scope(
                                        &parent_scope_id,
                                        &parent_scope.scope_node_id,
                                    )?;
                                    events.push(DomainEvent::ScopeCompleted {
                                        scope_instance_id: parent_scope_id,
                                        scope_node_id: parent_scope.scope_node_id.clone(),
                                        end_node_id: node_id,
                                        occurred_at_epoch_ms,
                                    });
                                    disarm_boundary_events(
                                        &parent_scope.scope_node_id,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    );
                                    if matches!(
                                        definition.node(&parent_scope.scope_node_id)?,
                                        Node::SubProcess { .. }
                                    ) {
                                        agenda.plan(AgendaOperation::ContinueNode {
                                            node_id: definition
                                                .sub_process_exit(&parent_scope.scope_node_id)?
                                                .clone(),
                                            scope_id: parent_scope.parent_scope_instance_id,
                                        });
                                    }
                                } else if routing.has_outstanding_work(&definition.start_node)
                                    || !agenda.is_empty()
                                {
                                    events.push(DomainEvent::WorkflowBranchCompleted {
                                        end_node_id: node_id,
                                        occurred_at_epoch_ms,
                                    });
                                } else {
                                    disarm_boundary_events(
                                        &definition.start_node,
                                        routing,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    );
                                    emit_process_listeners(
                                        definition,
                                        ListenerEvent::ProcessEnd,
                                        occurred_at_epoch_ms,
                                        &mut events,
                                    );
                                    events.push(DomainEvent::WorkflowCompleted {
                                        occurred_at_epoch_ms,
                                    });
                                }
                            }
                            _ => {
                                return Err(DomainError::InvalidScopeOwner(owner_scope_id.clone()));
                            }
                        }
                    } else if routing.has_outstanding_work(&definition.start_node)
                        || !agenda.is_empty()
                    {
                        events.push(DomainEvent::WorkflowBranchCompleted {
                            end_node_id: node_id,
                            occurred_at_epoch_ms,
                        });
                    } else {
                        disarm_boundary_events(
                            &definition.start_node,
                            routing,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        emit_process_listeners(
                            definition,
                            ListenerEvent::ProcessEnd,
                            occurred_at_epoch_ms,
                            &mut events,
                        );
                        events.push(DomainEvent::WorkflowCompleted {
                            occurred_at_epoch_ms,
                        });
                    }
                }
                AgendaOperation::DestroyScope {
                    scope_instance_id,
                    reason,
                } => {
                    destroy_scope_recursive(
                        definition,
                        routing,
                        &scope_instance_id,
                        &reason,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::PropagateError {
                    from_scope_id,
                    origin_node,
                    error_code,
                } => {
                    propagate_bpmn_error(
                        definition,
                        routing,
                        agenda,
                        from_scope_id.as_ref(),
                        &origin_node,
                        &error_code,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::PropagateEscalation {
                    from_scope_id,
                    origin_node,
                    escalation_code,
                } => {
                    let _ = propagate_escalation(
                        definition,
                        routing,
                        agenda,
                        from_scope_id.as_ref(),
                        &origin_node,
                        &escalation_code,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::EvaluateInactiveJoins => {
                    evaluate_inactive_joins(
                        definition,
                        routing,
                        agenda,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
                AgendaOperation::EvaluateVariableListeners { .. } => {
                    evaluate_variable_listeners(
                        definition,
                        variables,
                        routing,
                        agenda,
                        max_expr_steps,
                        occurred_at_epoch_ms,
                        &mut events,
                    )?;
                }
            }
        }

        // Deferred Phase 1: check unstructured Inclusive Joins once main agenda settles.
        if routing.has_unstructured_pending_joins() {
            let before = events.len();
            evaluate_inactive_joins(
                definition,
                routing,
                agenda,
                occurred_at_epoch_ms,
                &mut events,
            )?;
            if !agenda.is_empty() || events.len() != before {
                continue;
            }
        }

        // Deferred Phase 2: notify variable listeners if any variables changed.
        let changed = agenda.take_changed_variables();
        if !changed.is_empty() {
            agenda.plan(AgendaOperation::EvaluateVariableListeners {
                changed_variables: changed,
            });
            continue;
        }

        break;
    }

    Ok(events)
}

#[allow(clippy::too_many_lines)]
fn destroy_scope_recursive(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    root_scope_instance_id: &ScopeInstanceId,
    reason: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    if !routing.active_scopes.contains_key(root_scope_instance_id) {
        return Err(DomainError::ScopeInstanceNotActive(
            root_scope_instance_id.clone(),
        ));
    }
    // Collect target scope and all active descendant scopes.
    let mut to_destroy = vec![root_scope_instance_id.clone()];
    let mut idx = 0_usize;
    while idx < to_destroy.len() {
        let parent_id = to_destroy[idx].clone();
        idx += 1;
        for (candidate_id, scope) in &routing.active_scopes {
            if scope.parent_scope_instance_id.as_ref() == Some(&parent_id)
                && !to_destroy.contains(candidate_id)
            {
                to_destroy.push(candidate_id.clone());
            }
        }
    }
    // Destroy deepest scopes first.
    to_destroy.reverse();

    let destroyed_scope_nodes: BTreeSet<NodeId> = to_destroy
        .iter()
        .filter_map(|id| routing.active_scopes.get(id).map(|s| s.scope_node_id.clone()))
        .collect();

    // Identify all nodes owned by any destroyed scope.
    let owned_nodes: BTreeSet<NodeId> = definition
        .nodes
        .keys()
        .filter(|node_id| {
            definition
                .owner_scope_id(node_id)
                .is_some_and(|owner| destroyed_scope_nodes.contains(owner))
        })
        .cloned()
        .collect();

    // Cancel tokens, user tasks, multi-instances, child workflows, joins, and boundaries inside destroyed scopes.
    for node_id in &owned_nodes {
        let had_token = routing.active_tokens.remove(node_id).unwrap_or_default() > 0;
        let had_mi = routing.active_multi_instances.remove(node_id).is_some();
        if (had_token || had_mi)
            && matches!(definition.nodes.get(node_id), Some(Node::UserTask { .. }))
        {
            events.push(DomainEvent::UserTaskCancelled {
                node_id: node_id.clone(),
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
        }
        if let Some(child) = routing.active_child_workflows.remove(node_id) {
            events.push(DomainEvent::ChildWorkflowCancelRequested {
                node_id: node_id.clone(),
                child_instance_id: child.child_instance_id,
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
        }
        routing.pending_joins.remove(node_id);
        disarm_boundary_events(node_id, routing, occurred_at_epoch_ms, events);
    }

    for scope_instance_id in to_destroy {
        if let Some(scope) = routing.active_scopes.remove(&scope_instance_id) {
            disarm_boundary_events(&scope.scope_node_id, routing, occurred_at_epoch_ms, events);
            events.push(DomainEvent::ScopeCancelled {
                scope_instance_id,
                scope_node_id: scope.scope_node_id,
                reason: reason.to_owned(),
                occurred_at_epoch_ms,
            });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn propagate_bpmn_error(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    from_scope_id: Option<&ScopeInstanceId>,
    origin_node: &NodeId,
    error_code: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    // 1. Check armed Error boundary on the origin node itself.
    if let Some(boundary) = find_matching_error_boundary(definition, routing, origin_node, error_code)
    {
        let boundary_id = boundary.id.clone();
        let target = boundary.target.clone();
        let cancel = boundary.cancel_activity;
        events.push(DomainEvent::ErrorPropagated {
            origin_node_id: origin_node.clone(),
            error_code: error_code.to_owned(),
            handled_by_boundary_event_id: boundary_id.clone(),
            occurred_at_epoch_ms,
        });
        let tokens = routing.active_tokens.get(origin_node).copied().unwrap_or_default();
        let cancelled_tokens = u32::from(cancel && tokens > 0);
        events.push(DomainEvent::BoundaryEventTriggered {
            boundary_event_id: boundary_id,
            attached_node_id: origin_node.clone(),
            target_node_id: target.clone(),
            cancel_activity: cancel,
            cancelled_iterations: Vec::new(),
            cancelled_task_tokens: cancelled_tokens,
            occurred_at_epoch_ms,
        });
        if cancel {
            routing.cancel_activity(origin_node, cancelled_tokens)?;
        }
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: target,
            scope_id: from_scope_id.cloned(),
        });
        return Ok(());
    }

    // 2. Walk up enclosing scopes for a matching Error EventSubProcess or Error boundary on a SubProcess.
    let mut cursor = from_scope_id.cloned();
    while let Some(scope_instance_id) = cursor {
        let Some(scope) = routing.active_scopes.get(&scope_instance_id).cloned() else {
            break;
        };
        if let Some((event_sub_id, subscription)) = find_matching_error_event_subprocess(
            definition,
            routing,
            Some(&scope.scope_node_id),
            error_code,
        ) {
            events.push(DomainEvent::ErrorPropagated {
                origin_node_id: origin_node.clone(),
                error_code: error_code.to_owned(),
                handled_by_boundary_event_id: event_sub_id.clone(),
                occurred_at_epoch_ms,
            });
            fire_subscription(
                definition,
                routing,
                agenda,
                &event_sub_id,
                &subscription,
                occurred_at_epoch_ms,
                events,
            )?;
            return Ok(());
        }
        if let Some(boundary) =
            find_matching_error_boundary(definition, routing, &scope.scope_node_id, error_code)
        {
            let boundary_id = boundary.id.clone();
            let target = boundary.target.clone();
            events.push(DomainEvent::ErrorPropagated {
                origin_node_id: origin_node.clone(),
                error_code: error_code.to_owned(),
                handled_by_boundary_event_id: boundary_id.clone(),
                occurred_at_epoch_ms,
            });
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: boundary_id.clone(),
                attached_node_id: scope.scope_node_id.clone(),
                target_node_id: target.clone(),
                cancel_activity: true,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            agenda.plan(AgendaOperation::DestroyScope {
                scope_instance_id,
                reason: format!("error:{error_code}"),
            });
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: target,
                scope_id: scope.parent_scope_instance_id,
            });
            return Ok(());
        }
        cursor = scope.parent_scope_instance_id;
    }

    // 3. Check root-level Error EventSubProcess.
    if let Some((event_sub_id, subscription)) =
        find_matching_error_event_subprocess(definition, routing, None, error_code)
    {
        events.push(DomainEvent::ErrorPropagated {
            origin_node_id: origin_node.clone(),
            error_code: error_code.to_owned(),
            handled_by_boundary_event_id: event_sub_id.clone(),
            occurred_at_epoch_ms,
        });
        fire_subscription(
            definition,
            routing,
            agenda,
            &event_sub_id,
            &subscription,
            occurred_at_epoch_ms,
            events,
        )?;
        return Ok(());
    }

    Err(DomainError::UnhandledBpmnError {
        node: origin_node.clone(),
        error_code: error_code.to_owned(),
    })
}

fn find_matching_error_event_subprocess(
    definition: &WorkflowDefinition,
    routing: &RoutingState,
    parent_scope_node: Option<&NodeId>,
    error_code: &str,
) -> Option<(NodeId, ActiveBoundarySubscription)> {
    let mut catch_all = None;
    for (event_sub_id, _, trigger) in definition.event_subprocesses_for_scope(parent_scope_node) {
        let Some(sub) = routing.active_boundary_subscriptions.get(event_sub_id) else {
            continue;
        };
        if let BoundaryTrigger::Error { error_ref } = trigger {
            match error_ref.as_deref() {
                Some(expected) if expected == error_code => {
                    return Some((event_sub_id.clone(), sub.clone()));
                }
                None if catch_all.is_none() => {
                    catch_all = Some((event_sub_id.clone(), sub.clone()));
                }
                _ => {}
            }
        }
    }
    catch_all
}

/// Propagates a BPMN escalation up enclosing scopes to a matching Escalation `EventSubProcess`
/// or Escalation `BoundaryEvent`. Returns `Ok(true)` if an interrupting handler took over the
/// current execution scope, or `Ok(false)` if a non-interrupting handler fired (or no handler
/// matched in standard BPMN non-fatal escalation semantics).
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn propagate_escalation(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    from_scope_id: Option<&ScopeInstanceId>,
    origin_node: &NodeId,
    escalation_code: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let mut cursor = from_scope_id.cloned();
    while let Some(scope_instance_id) = cursor {
        let Some(scope) = routing.active_scopes.get(&scope_instance_id).cloned() else {
            break;
        };
        if let Some((event_sub_id, subscription)) = find_matching_escalation_event_subprocess(
            definition,
            routing,
            Some(&scope.scope_node_id),
            escalation_code,
        ) {
            let interrupting = subscription.cancel_activity;
            events.push(DomainEvent::EscalationPropagated {
                origin_node_id: origin_node.clone(),
                escalation_code: escalation_code.to_owned(),
                handled_by_node_id: event_sub_id.clone(),
                occurred_at_epoch_ms,
            });
            fire_subscription(
                definition,
                routing,
                agenda,
                &event_sub_id,
                &subscription,
                occurred_at_epoch_ms,
                events,
            )?;
            return Ok(interrupting);
        }
        if let Some(boundary) = find_matching_escalation_boundary(
            definition,
            routing,
            &scope.scope_node_id,
            escalation_code,
        ) {
            let boundary_id = boundary.id.clone();
            let target = boundary.target.clone();
            let cancel = boundary.cancel_activity;
            events.push(DomainEvent::EscalationPropagated {
                origin_node_id: origin_node.clone(),
                escalation_code: escalation_code.to_owned(),
                handled_by_node_id: boundary_id.clone(),
                occurred_at_epoch_ms,
            });
            events.push(DomainEvent::BoundaryEventTriggered {
                boundary_event_id: boundary_id,
                attached_node_id: scope.scope_node_id.clone(),
                target_node_id: target.clone(),
                cancel_activity: cancel,
                cancelled_iterations: Vec::new(),
                cancelled_task_tokens: 0,
                occurred_at_epoch_ms,
            });
            if cancel {
                agenda.plan(AgendaOperation::DestroyScope {
                    scope_instance_id,
                    reason: format!("escalation:{escalation_code}"),
                });
            }
            agenda.plan(AgendaOperation::ContinueNode {
                node_id: target,
                scope_id: scope.parent_scope_instance_id,
            });
            return Ok(cancel);
        }
        cursor = scope.parent_scope_instance_id;
    }

    if let Some((event_sub_id, subscription)) =
        find_matching_escalation_event_subprocess(definition, routing, None, escalation_code)
    {
        let interrupting = subscription.cancel_activity;
        events.push(DomainEvent::EscalationPropagated {
            origin_node_id: origin_node.clone(),
            escalation_code: escalation_code.to_owned(),
            handled_by_node_id: event_sub_id.clone(),
            occurred_at_epoch_ms,
        });
        fire_subscription(
            definition,
            routing,
            agenda,
            &event_sub_id,
            &subscription,
            occurred_at_epoch_ms,
            events,
        )?;
        return Ok(interrupting);
    }

    Err(DomainError::UnhandledBpmnEscalation {
        node: origin_node.clone(),
        escalation_code: escalation_code.to_owned(),
    })
}

fn find_matching_escalation_boundary<'a>(
    definition: &'a WorkflowDefinition,
    routing: &RoutingState,
    owner: &NodeId,
    escalation_code: &str,
) -> Option<&'a BoundaryEventDefinition> {
    let mut catch_all = None;
    for boundary in definition.boundary_events(owner) {
        if !routing.active_boundary_subscriptions.contains_key(&boundary.id) {
            continue;
        }
        if let BoundaryTrigger::Escalation { escalation_ref } = &boundary.trigger {
            match escalation_ref.as_deref() {
                Some(expected) if expected == escalation_code => return Some(boundary),
                None if catch_all.is_none() => catch_all = Some(boundary),
                _ => {}
            }
        }
    }
    catch_all
}

fn find_matching_escalation_event_subprocess(
    definition: &WorkflowDefinition,
    routing: &RoutingState,
    parent_scope_node: Option<&NodeId>,
    escalation_code: &str,
) -> Option<(NodeId, ActiveBoundarySubscription)> {
    let mut catch_all = None;
    for (event_sub_id, _, trigger) in definition.event_subprocesses_for_scope(parent_scope_node) {
        let Some(sub) = routing.active_boundary_subscriptions.get(event_sub_id) else {
            continue;
        };
        if let BoundaryTrigger::Escalation { escalation_ref } = trigger {
            match escalation_ref.as_deref() {
                Some(expected) if expected == escalation_code => {
                    return Some((event_sub_id.clone(), sub.clone()));
                }
                None if catch_all.is_none() => {
                    catch_all = Some((event_sub_id.clone(), sub.clone()));
                }
                _ => {}
            }
        }
    }
    catch_all
}

/// Delivers a thrown signal to any matching armed `BoundaryTrigger::Signal` subscriptions
/// within the same workflow instance. Returns `Ok(true)` if an interrupting `EventSubProcess`
/// terminated the current execution flow.
fn deliver_local_signal(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    signal_ref: &str,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<bool, DomainError> {
    let matching: Vec<(NodeId, ActiveBoundarySubscription)> = routing
        .active_boundary_subscriptions
        .iter()
        .filter(|(_, sub)| matches!(&sub.trigger, BoundaryTrigger::Signal { signal_ref: r } if r == signal_ref))
        .map(|(id, sub)| (id.clone(), sub.clone()))
        .collect();
    let mut interrupted_root = false;
    for (sub_id, sub) in matching {
        if !routing.active_boundary_subscriptions.contains_key(&sub_id) {
            continue;
        }
        let is_interrupting_event_sub = sub.cancel_activity
            && sub_id == sub.target_node_id
            && matches!(definition.node(&sub_id), Ok(Node::EventSubProcess { .. }));
        fire_subscription(
            definition,
            routing,
            agenda,
            &sub_id,
            &sub,
            occurred_at_epoch_ms,
            events,
        )?;
        if is_interrupting_event_sub {
            interrupted_root = true;
            break;
        }
    }
    Ok(interrupted_root)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_variable_listeners(
    definition: &WorkflowDefinition,
    variables: &BTreeMap<String, WorkflowValue>,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    max_expr_steps: u32,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let conditional_subs: Vec<(NodeId, ActiveBoundarySubscription)> = routing
        .active_boundary_subscriptions
        .iter()
        .filter(|(_, sub)| matches!(sub.trigger, BoundaryTrigger::Conditional { .. }))
        .map(|(id, sub)| (id.clone(), sub.clone()))
        .collect();
    for (sub_id, sub) in conditional_subs {
        if !routing.active_boundary_subscriptions.contains_key(&sub_id) {
            continue;
        }
        let BoundaryTrigger::Conditional { .. } = sub.trigger else {
            continue;
        };
        let Some(condition) = definition.conditional_expr(&sub_id) else {
            continue;
        };
        let scope_id = active_scope_in_routing(definition, routing, &sub.attached_node_id)
            .ok()
            .flatten();
        let scoped_vars =
            ScopedVariableView::new(variables, &routing.active_scopes, scope_id.as_ref()).flatten();
        if matches!(eval_feel_bool(condition, &scoped_vars, max_expr_steps), Ok(true)) {
            fire_subscription(
                definition,
                routing,
                agenda,
                &sub_id,
                &sub,
                occurred_at_epoch_ms,
                events,
            )?;
        }
    }
    Ok(())
}

fn find_matching_error_boundary<'a>(
    definition: &'a WorkflowDefinition,
    routing: &RoutingState,
    owner: &NodeId,
    error_code: &str,
) -> Option<&'a BoundaryEventDefinition> {
    let mut catch_all = None;
    for boundary in definition.boundary_events(owner) {
        if !routing.active_boundary_subscriptions.contains_key(&boundary.id) {
            continue;
        }
        if let BoundaryTrigger::Error { error_ref } = &boundary.trigger {
            match error_ref.as_deref() {
                Some(expected) if expected == error_code => return Some(boundary),
                None if catch_all.is_none() => catch_all = Some(boundary),
                _ => {}
            }
        }
    }
    catch_all
}

fn evaluate_inactive_joins(
    definition: &WorkflowDefinition,
    routing: &mut RoutingState,
    agenda: &mut ExecutionAgenda,
    occurred_at_epoch_ms: u64,
    events: &mut Vec<DomainEvent>,
) -> Result<(), DomainError> {
    let candidates: Vec<NodeId> = routing
        .pending_joins
        .iter()
        .filter(|(_, join)| join.expected_tokens == 0 && join.arrived_tokens > 0)
        .map(|(node_id, _)| node_id.clone())
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let active_nodes = routing.all_active_wait_nodes();
    for join_id in candidates {
        if has_reachable_active_work_for_join(definition, &active_nodes, &join_id) {
            continue;
        }
        let Node::InclusiveJoin { next, .. } = definition.node(&join_id)? else {
            continue;
        };
        let scope_id = definition
            .owner_scope_id(&join_id)
            .and_then(|owner_scope| {
                routing
                    .active_scopes
                    .iter()
                    .find(|(_, scope)| &scope.scope_node_id == owner_scope)
                    .map(|(id, _)| id.clone())
            });
        routing.close_join(&join_id);
        events.push(DomainEvent::GatewayJoined {
            gateway_id: join_id,
            occurred_at_epoch_ms,
        });
        agenda.plan(AgendaOperation::ContinueNode {
            node_id: next.clone(),
            scope_id,
        });
    }
    Ok(())
}

#[derive(Clone)]
struct RoutingState {
    active_tokens: BTreeMap<NodeId, u32>,
    pending_joins: BTreeMap<NodeId, PendingGatewayJoin>,
    active_multi_instances: BTreeMap<NodeId, ActiveMultiInstance>,
    active_boundary_subscriptions: BTreeMap<NodeId, ActiveBoundarySubscription>,
    active_scopes: BTreeMap<ScopeInstanceId, ActiveExecutionScope>,
    scope_invocation_counts: BTreeMap<NodeId, u64>,
    active_child_workflows: BTreeMap<NodeId, ActiveChildWorkflow>,
    node_loop_counts: BTreeMap<NodeId, u32>,
}

impl From<&InstanceState> for RoutingState {
    fn from(state: &InstanceState) -> Self {
        Self {
            active_tokens: state.active_tokens.clone(),
            pending_joins: state.pending_gateway_joins.clone(),
            active_multi_instances: state.active_multi_instances.clone(),
            active_boundary_subscriptions: state.active_boundary_subscriptions.clone(),
            active_scopes: state.active_scopes.clone(),
            scope_invocation_counts: state.scope_invocation_counts.clone(),
            active_child_workflows: state.active_child_workflows.clone(),
            node_loop_counts: state.node_loop_counts.clone(),
        }
    }
}

struct MultiInstanceProgress {
    completed: bool,
}

impl RoutingState {
    fn has_outstanding_work(&self, start_node: &NodeId) -> bool {
        let has_non_root_subscriptions = self
            .active_boundary_subscriptions
            .values()
            .any(|sub| &sub.attached_node_id != start_node);
        !self.active_tokens.is_empty()
            || !self.pending_joins.is_empty()
            || !self.active_multi_instances.is_empty()
            || has_non_root_subscriptions
            || !self.active_scopes.is_empty()
            || !self.active_child_workflows.is_empty()
    }

    fn record_node_visit(&mut self, node_id: &NodeId) -> u32 {
        let count = self.node_loop_counts.entry(node_id.clone()).or_default();
        *count = count.saturating_add(1);
        *count
    }

    fn has_unstructured_pending_joins(&self) -> bool {
        self.pending_joins
            .values()
            .any(|join| join.expected_tokens == 0 && join.arrived_tokens > 0)
    }

    fn all_active_wait_nodes(&self) -> BTreeSet<NodeId> {
        let mut nodes = BTreeSet::new();
        nodes.extend(self.active_tokens.keys().cloned());
        nodes.extend(self.active_multi_instances.keys().cloned());
        nodes.extend(self.active_child_workflows.keys().cloned());
        for sub in self.active_boundary_subscriptions.values() {
            nodes.insert(sub.attached_node_id.clone());
        }
        nodes
    }

    fn enter_scope(
        &mut self,
        scope_node_id: &NodeId,
        start_node_id: &NodeId,
        parent_scope_instance_id: Option<ScopeInstanceId>,
    ) -> Result<(ScopeInstanceId, u64), DomainError> {
        if self
            .active_scopes
            .values()
            .any(|scope| &scope.scope_node_id == scope_node_id)
        {
            return Err(DomainError::ScopeAlreadyActive(scope_node_id.clone()));
        }
        let invocation = self
            .scope_invocation_counts
            .get(scope_node_id)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| DomainError::ScopeInvocationOverflow(scope_node_id.clone()))?;
        let identity = parent_scope_instance_id.as_ref().map_or_else(
            || format!("{scope_node_id}#{invocation}"),
            |parent| format!("{parent}/{scope_node_id}#{invocation}"),
        );
        let scope_instance_id = ScopeInstanceId::new(identity)
            .map_err(|_| DomainError::InvalidScopeInstanceIdentity(scope_node_id.clone()))?;
        self.scope_invocation_counts
            .insert(scope_node_id.clone(), invocation);
        self.active_scopes.insert(
            scope_instance_id.clone(),
            ActiveExecutionScope {
                scope_node_id: scope_node_id.clone(),
                start_node_id: start_node_id.clone(),
                parent_scope_instance_id,
                invocation,
                local_variables: BTreeMap::new(),
            },
        );
        Ok((scope_instance_id, invocation))
    }

    fn complete_scope(
        &mut self,
        scope_instance_id: &ScopeInstanceId,
        expected_scope_node_id: &NodeId,
    ) -> Result<ActiveExecutionScope, DomainError> {
        let scope = self
            .active_scopes
            .remove(scope_instance_id)
            .ok_or_else(|| DomainError::ScopeInstanceNotActive(scope_instance_id.clone()))?;
        if &scope.scope_node_id != expected_scope_node_id {
            return Err(DomainError::ScopeInstanceOwnerMismatch {
                scope_instance_id: scope_instance_id.clone(),
                expected: expected_scope_node_id.clone(),
                actual: scope.scope_node_id,
            });
        }
        Ok(scope)
    }

    fn activate_task(&mut self, node_id: &NodeId) -> Result<(), DomainError> {
        let count = self.active_tokens.entry(node_id.clone()).or_default();
        *count = count
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(node_id.clone()))?;
        Ok(())
    }

    fn complete_task(&mut self, node_id: &NodeId) -> Result<(), DomainError> {
        let Some(count) = self.active_tokens.get_mut(node_id) else {
            return Err(DomainError::TaskNotActive(node_id.clone()));
        };
        *count -= 1;
        if *count == 0 {
            self.active_tokens.remove(node_id);
        }
        Ok(())
    }

    fn start_multi_instance(
        &mut self,
        node_id: &NodeId,
        state: ActiveMultiInstance,
    ) -> Result<(), DomainError> {
        if self
            .active_multi_instances
            .insert(node_id.clone(), state)
            .is_some()
        {
            return Err(DomainError::MultiInstanceAlreadyActive(node_id.clone()));
        }
        Ok(())
    }

    fn activate_next_multi_instance(
        &mut self,
        node_id: &NodeId,
    ) -> Result<(u32, TaskType, Option<WorkflowValue>), DomainError> {
        let active = self
            .active_multi_instances
            .get_mut(node_id)
            .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
        if active.next_iteration >= active.total_instances
            || active.active_iterations.len() >= active.max_parallelism as usize
        {
            return Err(DomainError::MultiInstanceActivationLimit(node_id.clone()));
        }
        let iteration = active.next_iteration;
        active.next_iteration = active
            .next_iteration
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(node_id.clone()))?;
        active.active_iterations.insert(iteration);
        let item = active.items.get(iteration as usize).cloned();
        Ok((iteration, active.task_type.clone(), item))
    }

    fn complete_multi_instance_iteration(
        &mut self,
        node_id: &NodeId,
        iteration: u32,
        outputs: &BTreeMap<String, WorkflowValue>,
    ) -> Result<MultiInstanceProgress, DomainError> {
        let active = self
            .active_multi_instances
            .get_mut(node_id)
            .ok_or_else(|| DomainError::MultiInstanceNotActive(node_id.clone()))?;
        if !active.active_iterations.remove(&iteration) {
            return Err(DomainError::MultiInstanceIterationNotActive {
                node: node_id.clone(),
                iteration,
            });
        }
        active.completed_iterations.insert(iteration);
        if !outputs.is_empty() {
            active.iteration_outputs.insert(iteration, outputs.clone());
        }
        let completed = active.completed_iterations.len() == active.total_instances as usize;
        if completed {
            return Ok(MultiInstanceProgress { completed: true });
        }
        Ok(MultiInstanceProgress { completed: false })
    }

    fn finish_multi_instance(&mut self, node_id: &NodeId) {
        self.active_multi_instances.remove(node_id);
    }

    fn cancel_activity(
        &mut self,
        node_id: &NodeId,
        cancelled_task_tokens: u32,
    ) -> Result<(), DomainError> {
        self.active_multi_instances.remove(node_id);
        self.disarm_boundaries(node_id);
        for _ in 0..cancelled_task_tokens {
            self.complete_task(node_id)?;
        }
        Ok(())
    }

    fn arm_boundary(
        &mut self,
        boundary_event_id: NodeId,
        subscription: ActiveBoundarySubscription,
    ) -> Result<(), DomainError> {
        if self
            .active_boundary_subscriptions
            .insert(boundary_event_id.clone(), subscription)
            .is_some()
        {
            return Err(DomainError::BoundaryEventAlreadyArmed(boundary_event_id));
        }
        Ok(())
    }

    fn disarm_boundaries(&mut self, node_id: &NodeId) -> Vec<NodeId> {
        let boundary_event_ids = self
            .active_boundary_subscriptions
            .iter()
            .filter(|(_, subscription)| &subscription.attached_node_id == node_id)
            .map(|(boundary_event_id, _)| boundary_event_id.clone())
            .collect::<Vec<_>>();
        for boundary_event_id in &boundary_event_ids {
            self.active_boundary_subscriptions.remove(boundary_event_id);
        }
        boundary_event_ids
    }

    fn open_join(&mut self, join: &NodeId, target_count: usize) -> Result<(), DomainError> {
        let expected_tokens = u32::try_from(target_count)
            .map_err(|_| DomainError::TokenCountOverflow(join.clone()))?;
        if self
            .pending_joins
            .insert(
                join.clone(),
                PendingGatewayJoin {
                    expected_tokens,
                    arrived_tokens: 0,
                },
            )
            .is_some()
        {
            return Err(DomainError::JoinAlreadyPending(join.clone()));
        }
        Ok(())
    }

    fn arrive(&mut self, join: &NodeId) -> Result<bool, DomainError> {
        let state = self
            .pending_joins
            .get_mut(join)
            .ok_or_else(|| DomainError::UnexpectedGatewayJoin(join.clone()))?;
        state.arrived_tokens = state
            .arrived_tokens
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(join.clone()))?;
        if state.arrived_tokens > state.expected_tokens {
            return Err(DomainError::UnexpectedGatewayJoin(join.clone()));
        }
        Ok(state.arrived_tokens == state.expected_tokens)
    }

    fn arrive_unstructured(&mut self, join: &NodeId) -> Result<(), DomainError> {
        let entry = self
            .pending_joins
            .entry(join.clone())
            .or_insert(PendingGatewayJoin {
                expected_tokens: 0,
                arrived_tokens: 0,
            });
        entry.arrived_tokens = entry
            .arrived_tokens
            .checked_add(1)
            .ok_or_else(|| DomainError::TokenCountOverflow(join.clone()))?;
        Ok(())
    }

    fn close_join(&mut self, join: &NodeId) {
        self.pending_joins.remove(join);
    }
}

fn state_variables_with_context(
    state: &InstanceState,
    context_variables: &BTreeMap<String, WorkflowValue>,
) -> BTreeMap<String, WorkflowValue> {
    let mut variables = state.variables.clone();
    variables.extend(context_variables.clone());
    variables
}

fn select_transition<'a>(
    gateway_id: &NodeId,
    transitions: &'a [GuardedTransition],
    variables: &BTreeMap<String, WorkflowValue>,
    max_expr_steps: u32,
) -> Result<&'a NodeId, DomainError> {
    let mut selected = None;
    for transition in transitions {
        if transition.is_default() {
            continue;
        }
        if transition.evaluate(variables, max_expr_steps)? {
            if selected.is_some() {
                return Err(DomainError::AmbiguousGateway(gateway_id.clone()));
            }
            selected = Some(&transition.target);
        }
    }
    selected
        .or_else(|| {
            transitions
                .iter()
                .find(|transition| transition.is_default())
                .map(|transition| &transition.target)
        })
        .ok_or_else(|| DomainError::NoGatewayBranch(gateway_id.clone()))
}

fn select_transitions(
    gateway_id: &NodeId,
    transitions: &[GuardedTransition],
    variables: &BTreeMap<String, WorkflowValue>,
    max_expr_steps: u32,
) -> Result<Vec<NodeId>, DomainError> {
    let mut selected = Vec::new();
    for transition in transitions {
        if !transition.is_default() && transition.evaluate(variables, max_expr_steps)? {
            selected.push(transition.target.clone());
        }
    }
    if selected.is_empty()
        && let Some(default) = transitions
            .iter()
            .find(|transition| transition.is_default())
    {
        selected.push(default.target.clone());
    }
    if selected.is_empty() {
        Err(DomainError::NoGatewayBranch(gateway_id.clone()))
    } else {
        Ok(selected)
    }
}

#[allow(clippy::too_many_lines)]
fn evaluate_decision_table(
    table: &DecisionTable,
    variables: &BTreeMap<String, WorkflowValue>,
) -> Result<BTreeMap<String, WorkflowValue>, DomainError> {
    if let HitPolicy::Collect(operator) = table.hit_policy {
        let mut matched = Vec::new();
        for rule in &table.rules {
            if decision_rule_matches(table, rule, variables)? {
                matched.push(rule);
            }
        }
        return match operator {
            CollectOperator::List => Ok(table
                .outputs
                .iter()
                .enumerate()
                .map(|(index, output)| {
                    let list = matched
                        .iter()
                        .map(|rule| rule.output_values[index].clone())
                        .collect();
                    (output.name.clone(), WorkflowValue::List(list))
                })
                .collect()),
            CollectOperator::Count => {
                let count = i64::try_from(matched.len()).map_err(|_| {
                    DomainError::InvalidDecisionTable {
                        table_id: table.id.clone(),
                        detail: "matched rule count overflowed i64".into(),
                    }
                })?;
                Ok(table
                    .outputs
                    .iter()
                    .map(|output| (output.name.clone(), WorkflowValue::Integer(count)))
                    .collect())
            }
            CollectOperator::Sum => {
                if matched.is_empty() {
                    return Err(DomainError::NoDecisionRuleMatched(table.id.clone()));
                }
                let mut sum = 0_i64;
                for rule in matched {
                    let WorkflowValue::Integer(value) = rule.output_values[0] else {
                        return Err(DomainError::InvalidDecisionTable {
                            table_id: table.id.clone(),
                            detail: "COLLECT SUM requires integer output".into(),
                        });
                    };
                    sum = sum.checked_add(value).ok_or_else(|| {
                        DomainError::InvalidDecisionTable {
                            table_id: table.id.clone(),
                            detail: "COLLECT SUM overflowed i64".into(),
                        }
                    })?;
                }
                Ok(BTreeMap::from([(
                    table.outputs[0].name.clone(),
                    WorkflowValue::Integer(sum),
                )]))
            }
            CollectOperator::Min | CollectOperator::Max => {
                if matched.is_empty() {
                    return Err(DomainError::NoDecisionRuleMatched(table.id.clone()));
                }
                let mut extreme: Option<i64> = None;
                for rule in matched {
                    let WorkflowValue::Integer(value) = rule.output_values[0] else {
                        return Err(DomainError::InvalidDecisionTable {
                            table_id: table.id.clone(),
                            detail: "COLLECT MIN/MAX requires integer output".into(),
                        });
                    };
                    extreme = Some(match (extreme, operator) {
                        (None, _) => value,
                        (Some(current), CollectOperator::Min) => current.min(value),
                        (Some(current), CollectOperator::Max) => current.max(value),
                        _ => unreachable!(),
                    });
                }
                Ok(BTreeMap::from([(
                    table.outputs[0].name.clone(),
                    WorkflowValue::Integer(extreme.expect("matched is non-empty")),
                )]))
            }
        };
    }

    let mut selected = None;
    for rule in &table.rules {
        if decision_rule_matches(table, rule, variables)? {
            match table.hit_policy {
                HitPolicy::First => {
                    selected = Some(rule);
                    break;
                }
                HitPolicy::Unique if selected.is_none() => selected = Some(rule),
                HitPolicy::Unique => {
                    return Err(DomainError::AmbiguousDecisionTable(table.id.clone()));
                }
                HitPolicy::Collect(_) => unreachable!("handled above"),
            }
        }
    }
    let rule = selected.ok_or_else(|| DomainError::NoDecisionRuleMatched(table.id.clone()))?;
    Ok(table
        .outputs
        .iter()
        .zip(&rule.output_values)
        .map(|(output, value)| (output.name.clone(), value.clone()))
        .collect())
}

fn decision_rule_matches(
    table: &DecisionTable,
    rule: &DecisionRule,
    variables: &BTreeMap<String, WorkflowValue>,
) -> Result<bool, DomainError> {
    for (input, test) in table.inputs.iter().zip(&rule.input_tests) {
        let value =
            variables
                .get(&input.name)
                .ok_or_else(|| DomainError::DecisionInputMissing {
                    table_id: table.id.clone(),
                    input: input.name.clone(),
                })?;
        if !input.value_type.matches(value) {
            return Err(DomainError::DecisionInputTypeMismatch {
                table_id: table.id.clone(),
                input: input.name.clone(),
                actual: value.type_name(),
                expected: input.value_type.type_name(),
            });
        }
        if !test.matches(value) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl UnaryTest {
    fn matches(&self, value: &WorkflowValue) -> bool {
        match self {
            Self::Any => true,
            Self::Equal(expected) => value == expected,
            Self::IntegerInterval(interval) => {
                let WorkflowValue::Integer(value) = value else {
                    return false;
                };
                interval.lower.is_none_or(|lower| *value >= lower)
                    && interval.upper.is_none_or(|upper| *value <= upper)
            }
        }
    }
}

impl GuardExpression {
    fn evaluate(&self, variables: &BTreeMap<String, WorkflowValue>) -> Result<bool, DomainError> {
        let actual = variables
            .get(&self.variable)
            .ok_or_else(|| DomainError::GuardVariableMissing(self.variable.clone()))?;
        let ordering =
            actual
                .same_type_cmp(&self.literal)
                .ok_or_else(|| DomainError::GuardTypeMismatch {
                    variable: self.variable.clone(),
                    actual: actual.type_name(),
                    expected: self.literal.type_name(),
                })?;
        Ok(match self.operator {
            ComparisonOperator::Equal => ordering.is_eq(),
            ComparisonOperator::NotEqual => !ordering.is_eq(),
            ComparisonOperator::LessThan => ordering.is_lt(),
            ComparisonOperator::LessThanOrEqual => ordering.is_le(),
            ComparisonOperator::GreaterThan => ordering.is_gt(),
            ComparisonOperator::GreaterThanOrEqual => ordering.is_ge(),
        })
    }
}

impl GuardedTransition {
    fn is_default(&self) -> bool {
        self.guard.is_none() && self.expression.is_none() && self.feel_expression.is_none()
    }

    fn evaluate(
        &self,
        variables: &BTreeMap<String, WorkflowValue>,
        max_expr_steps: u32,
    ) -> Result<bool, DomainError> {
        let count = usize::from(self.guard.is_some())
            + usize::from(self.expression.is_some())
            + usize::from(self.feel_expression.is_some());
        if count > 1 {
            return Err(DomainError::ConflictingGuardRepresentations);
        }
        if let Some(guard) = &self.guard {
            guard.evaluate(variables)
        } else if let Some(expression) = &self.expression {
            expression.evaluate(variables)
        } else if let Some(feel) = &self.feel_expression {
            eval_feel_bool(feel, variables, max_expr_steps)
        } else {
            Ok(true)
        }
    }
}

impl BooleanExpression {
    /// Evaluates a typed expression against explicitly supplied values.
    ///
    /// # Errors
    ///
    /// Returns a [`DomainError`] when a required value is missing or has a
    /// different type from the compiled expression.
    pub fn evaluate(
        &self,
        variables: &BTreeMap<String, WorkflowValue>,
    ) -> Result<bool, DomainError> {
        match self {
            Self::Comparison(guard) => guard.evaluate(variables),
            Self::Conjunction(operands) => {
                for operand in operands {
                    if !operand.evaluate(variables)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Disjunction(operands) => {
                for operand in operands {
                    if operand.evaluate(variables)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::Negation(operand) => Ok(!operand.evaluate(variables)?),
            Self::Constant(value) => Ok(*value),
        }
    }
}

impl WorkflowValue {
    /// Creates a finite canonical floating-point workflow value.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::NonFiniteFloat`] for `NaN` or infinity.
    pub fn float(value: f64) -> Result<Self, DomainError> {
        OrderedFloat::new(value).map(Self::Float)
    }

    /// Creates a validated base-10 decimal workflow value.
    ///
    /// # Errors
    ///
    /// Returns [`DomainError::ExpressionEvaluationFailed`] for invalid decimal syntax.
    pub fn decimal(value: String) -> Result<Self, DomainError> {
        crate::feel::parse_decimal(&value)?;
        Ok(Self::Decimal(value))
    }

    #[must_use]
    pub const fn is_scalar(&self) -> bool {
        !matches!(self, Self::List(_) | Self::Map(_))
    }

    #[must_use]
    pub const fn is_numeric(&self) -> bool {
        matches!(self, Self::Integer(_) | Self::Float(_) | Self::Decimal(_))
    }

    pub(crate) fn same_type_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Self::Integer(left), Self::Integer(right))
            | (Self::Timestamp(left), Self::Timestamp(right)) => Some(left.cmp(right)),
            (Self::Float(left), Self::Float(right)) => Some(left.cmp(right)),
            (Self::String(left), Self::String(right)) => Some(left.cmp(right)),
            (Self::Boolean(left), Self::Boolean(right)) => Some(left.cmp(right)),
            _ => None,
        }
    }

    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Boolean(_) => "boolean",
            Self::Integer(_) => "integer",
            Self::Float(_) => "float",
            Self::Decimal(_) => "decimal",
            Self::String(_) => "string",
            Self::Timestamp(_) => "timestamp",
            Self::List(_) => "list",
            Self::Map(_) => "map",
        }
    }
}

impl WorkflowValueType {
    const fn matches(self, value: &WorkflowValue) -> bool {
        matches!(
            (self, value),
            (Self::Boolean, WorkflowValue::Boolean(_))
                | (Self::Integer, WorkflowValue::Integer(_))
                | (Self::String, WorkflowValue::String(_))
        )
    }

    const fn type_name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::String => "string",
        }
    }
}

fn complete_active_token(active_tokens: &mut BTreeMap<NodeId, u32>, node_id: &NodeId) -> Lifecycle {
    if let Some(count) = active_tokens.get_mut(node_id) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            active_tokens.remove(node_id);
        }
    }
    Lifecycle::Active {
        active_node: active_tokens
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| node_id.clone()),
    }
}

#[allow(clippy::too_many_lines, clippy::missing_panics_doc)]
pub fn evolve(mut state: InstanceState, event: &DomainEvent) -> InstanceState {
    state.sequence = state.sequence.saturating_add(1);
    state.lifecycle = match event {
        DomainEvent::CaseActivated {
            case_id,
            case_model_id,
            stage_ids,
            milestone_ids,
            ..
        } => {
            let mut plan_items = BTreeMap::new();
            plan_items.extend(stage_ids.iter().cloned().map(|id| {
                (
                    id,
                    CasePlanItemState {
                        kind: CasePlanItemKind::Stage,
                        status: CasePlanItemStatus::Available,
                    },
                )
            }));
            plan_items.extend(milestone_ids.iter().cloned().map(|id| {
                (
                    id,
                    CasePlanItemState {
                        kind: CasePlanItemKind::Milestone,
                        status: CasePlanItemStatus::Available,
                    },
                )
            }));
            state.active_cases.insert(
                case_id.clone(),
                ActiveCase {
                    model_id: case_model_id.clone(),
                    lifecycle: CaseLifecycle::Active,
                    satisfied_sentries: BTreeSet::new(),
                    plan_items,
                },
            );
            state.lifecycle.clone()
        }
        DomainEvent::CaseSentrySatisfied {
            case_id, sentry_id, ..
        } => {
            if let Some(active) = state.active_cases.get_mut(case_id) {
                active.satisfied_sentries.insert(sentry_id.clone());
            }
            state.lifecycle.clone()
        }
        DomainEvent::CasePlanItemTransitioned {
            case_id,
            plan_item_id,
            kind,
            status,
            ..
        } => {
            if let Some(active) = state.active_cases.get_mut(case_id) {
                active.plan_items.insert(
                    plan_item_id.clone(),
                    CasePlanItemState {
                        kind: *kind,
                        status: *status,
                    },
                );
            }
            state.lifecycle.clone()
        }
        DomainEvent::CaseCompleted { case_id, .. } => {
            if let Some(active) = state.active_cases.get_mut(case_id) {
                active.lifecycle = CaseLifecycle::Completed;
            }
            state.lifecycle.clone()
        }
        DomainEvent::WorkflowStarted {
            start_node_id,
            initial_variables,
            resource_branch_id,
            resource_branch_ancestry,
            organization_version,
            parent_instance_id,
            parent_node_id,
            root_instance_id,
            ..
        } => {
            state.variables.extend(initial_variables.clone());
            state.resource_branch_id.clone_from(resource_branch_id);
            state
                .resource_branch_ancestry
                .clone_from(resource_branch_ancestry);
            state.organization_version = *organization_version;
            state.parent_instance_id.clone_from(parent_instance_id);
            state.parent_node_id.clone_from(parent_node_id);
            state.root_instance_id.clone_from(root_instance_id);
            Lifecycle::Active {
                active_node: start_node_id.clone(),
            }
        }
        DomainEvent::ServiceTaskActivated { node_id, .. }
        | DomainEvent::UserTaskActivated { node_id, .. }
        | DomainEvent::ScriptTaskActivated { node_id, .. } => {
            let count = state.active_tokens.entry(node_id.clone()).or_default();
            *count = count.saturating_add(1);
            Lifecycle::Active {
                active_node: state
                    .active_tokens
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| node_id.clone()),
            }
        }
        DomainEvent::ServiceTaskCompleted {
            node_id, outputs, ..
        }
        | DomainEvent::ScriptTaskCompleted {
            node_id, outputs, ..
        } => {
            state.variables.extend(outputs.clone());
            complete_active_token(&mut state.active_tokens, node_id)
        }
        DomainEvent::UserTaskCompleted {
            node_id,
            decision,
            result_variable,
            outputs,
            ..
        } => {
            state.variables.insert(
                result_variable.clone(),
                WorkflowValue::String(decision.clone()),
            );
            state.variables.extend(outputs.clone());
            complete_active_token(&mut state.active_tokens, node_id)
        }
        DomainEvent::UserTaskCancelled { node_id, .. } => {
            if let Some(count) = state.active_tokens.get_mut(node_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.active_tokens.remove(node_id);
                }
            }
            state.lifecycle.clone()
        }
        DomainEvent::DecisionTaskEvaluated { outputs, .. } => {
            state.variables.extend(outputs.clone());
            state.lifecycle.clone()
        }
        DomainEvent::GatewaySplitActivated {
            join_gateway_id,
            selected_targets,
            ..
        } => {
            if let Some(join_id) = join_gateway_id {
                state.pending_gateway_joins.insert(
                    join_id.clone(),
                    PendingGatewayJoin {
                        expected_tokens: u32::try_from(selected_targets.len()).unwrap_or(u32::MAX),
                        arrived_tokens: 0,
                    },
                );
            }
            state.lifecycle.clone()
        }
        DomainEvent::GatewayTokenArrived { gateway_id, .. } => {
            let join = state
                .pending_gateway_joins
                .entry(gateway_id.clone())
                .or_insert(PendingGatewayJoin {
                    expected_tokens: 0,
                    arrived_tokens: 0,
                });
            join.arrived_tokens = join.arrived_tokens.saturating_add(1);
            Lifecycle::Active {
                active_node: gateway_id.clone(),
            }
        }
        DomainEvent::GatewayJoined { gateway_id, .. } => {
            state.pending_gateway_joins.remove(gateway_id);
            Lifecycle::Active {
                active_node: gateway_id.clone(),
            }
        }
        DomainEvent::BoundaryEventArmed {
            boundary_event_id,
            attached_node_id,
            target_node_id,
            cancel_activity,
            trigger,
            occurred_at_epoch_ms,
        } => {
            state.active_boundary_subscriptions.insert(
                boundary_event_id.clone(),
                ActiveBoundarySubscription {
                    attached_node_id: attached_node_id.clone(),
                    target_node_id: target_node_id.clone(),
                    cancel_activity: *cancel_activity,
                    trigger: trigger.clone(),
                    armed_at_epoch_ms: *occurred_at_epoch_ms,
                },
            );
            state.lifecycle.clone()
        }
        DomainEvent::BoundaryEventsDisarmed {
            boundary_event_ids, ..
        } => {
            for boundary_event_id in boundary_event_ids {
                state
                    .active_boundary_subscriptions
                    .remove(boundary_event_id);
            }
            state.lifecycle.clone()
        }
        DomainEvent::MultiInstanceStarted {
            node_id,
            task_type,
            mode,
            total_instances,
            max_parallelism,
            item_variable,
            items,
            ..
        } => {
            state.active_multi_instances.insert(
                node_id.clone(),
                ActiveMultiInstance {
                    task_type: task_type.clone(),
                    mode: *mode,
                    total_instances: *total_instances,
                    next_iteration: 0,
                    max_parallelism: *max_parallelism,
                    item_variable: item_variable.clone(),
                    items: items.clone(),
                    active_iterations: BTreeSet::new(),
                    completed_iterations: BTreeSet::new(),
                    iteration_outputs: BTreeMap::new(),
                },
            );
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::MultiInstanceIterationActivated {
            node_id, iteration, ..
        } => {
            if let Some(active) = state.active_multi_instances.get_mut(node_id) {
                active.active_iterations.insert(*iteration);
                active.next_iteration = active.next_iteration.max(iteration.saturating_add(1));
            }
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::MultiInstanceIterationCompleted {
            node_id,
            iteration,
            outputs,
            ..
        } => {
            if let Some(active) = state.active_multi_instances.get_mut(node_id) {
                active.active_iterations.remove(iteration);
                active.completed_iterations.insert(*iteration);
                if !outputs.is_empty() {
                    active
                        .iteration_outputs
                        .insert(*iteration, outputs.clone());
                }
            }
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::MultiInstanceCompleted { node_id, .. } => {
            state.active_multi_instances.remove(node_id);
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::BoundaryEventTriggered {
            boundary_event_id,
            attached_node_id,
            target_node_id,
            cancel_activity,
            cancelled_task_tokens,
            ..
        } => {
            if *cancel_activity {
                let is_root_event_sub = boundary_event_id == target_node_id
                    && state
                        .active_scopes
                        .values()
                        .all(|scope| &scope.scope_node_id != attached_node_id);
                if is_root_event_sub {
                    state.active_tokens.clear();
                    state.pending_gateway_joins.clear();
                    state.active_multi_instances.clear();
                    state.active_boundary_subscriptions.clear();
                    state.active_child_workflows.clear();
                } else {
                    state.active_multi_instances.remove(attached_node_id);
                    state
                        .active_boundary_subscriptions
                        .retain(|_, subscription| &subscription.attached_node_id != attached_node_id);
                    if let Some(count) = state.active_tokens.get_mut(attached_node_id) {
                        *count = count.saturating_sub(*cancelled_task_tokens);
                        if *count == 0 {
                            state.active_tokens.remove(attached_node_id);
                        }
                    }
                }
            }
            Lifecycle::Active {
                active_node: target_node_id.clone(),
            }
        }
        DomainEvent::ScopeEntered {
            scope_instance_id,
            scope_node_id,
            start_node_id,
            parent_scope_instance_id,
            invocation,
            ..
        } => {
            state.scope_invocation_counts.insert(
                scope_node_id.clone(),
                state
                    .scope_invocation_counts
                    .get(scope_node_id)
                    .copied()
                    .unwrap_or_default()
                    .max(*invocation),
            );
            state.active_scopes.insert(
                scope_instance_id.clone(),
                ActiveExecutionScope {
                    scope_node_id: scope_node_id.clone(),
                    start_node_id: start_node_id.clone(),
                    parent_scope_instance_id: parent_scope_instance_id.clone(),
                    invocation: *invocation,
                    local_variables: BTreeMap::new(),
                },
            );
            Lifecycle::Active {
                active_node: start_node_id.clone(),
            }
        }
        DomainEvent::ScopeCompleted {
            scope_instance_id,
            scope_node_id,
            ..
        }
        | DomainEvent::ScopeCancelled {
            scope_instance_id,
            scope_node_id,
            ..
        } => {
            state.active_scopes.remove(scope_instance_id);
            Lifecycle::Active {
                active_node: scope_node_id.clone(),
            }
        }
        DomainEvent::WorkflowSuspended { .. } => {
            let active_node = match &state.lifecycle {
                Lifecycle::Active { active_node } | Lifecycle::Suspended { active_node } => {
                    active_node.clone()
                }
                _ => state
                    .active_tokens
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| NodeId::new("suspended").expect("valid fallback node id")),
            };
            Lifecycle::Suspended { active_node }
        }
        DomainEvent::WorkflowResumed { .. } => {
            let active_node = match &state.lifecycle {
                Lifecycle::Suspended { active_node } | Lifecycle::Active { active_node } => {
                    active_node.clone()
                }
                _ => state
                    .active_tokens
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| NodeId::new("resumed").expect("valid fallback node id")),
            };
            Lifecycle::Active { active_node }
        }
        DomainEvent::WorkflowCancelled { .. } => {
            state.active_tokens.clear();
            state.pending_gateway_joins.clear();
            state.active_multi_instances.clear();
            state.active_boundary_subscriptions.clear();
            state.active_scopes.clear();
            state.active_child_workflows.clear();
            Lifecycle::Cancelled
        }
        DomainEvent::VariablesUpdated {
            scope_instance_id,
            variables,
            local,
            ..
        } => {
            for (name, value) in variables {
                let _ = write_scoped_variable(
                    &mut state.variables,
                    &mut state.active_scopes,
                    scope_instance_id.as_ref(),
                    name.clone(),
                    value.clone(),
                    *local,
                );
            }
            state.lifecycle.clone()
        }
        DomainEvent::ChildWorkflowRequested {
            node_id,
            called_workflow,
            called_version,
            child_instance_id,
            ..
        } => {
            let count = state.active_tokens.entry(node_id.clone()).or_default();
            *count = count.saturating_add(1);
            state.active_child_workflows.insert(
                node_id.clone(),
                ActiveChildWorkflow {
                    child_instance_id: child_instance_id.clone(),
                    called_workflow: called_workflow.clone(),
                    called_version: called_version.clone(),
                },
            );
            Lifecycle::Active {
                active_node: node_id.clone(),
            }
        }
        DomainEvent::ChildWorkflowCompleted {
            node_id, outputs, ..
        } => {
            state.active_child_workflows.remove(node_id);
            state.variables.extend(outputs.clone());
            complete_active_token(&mut state.active_tokens, node_id)
        }
        DomainEvent::ChildWorkflowCancelRequested { node_id, .. } => {
            state.active_child_workflows.remove(node_id);
            if let Some(count) = state.active_tokens.get_mut(node_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    state.active_tokens.remove(node_id);
                }
            }
            state.lifecycle.clone()
        }
        DomainEvent::ErrorPropagated { .. }
        | DomainEvent::SignalBroadcasted { .. }
        | DomainEvent::EscalationPropagated { .. }
        | DomainEvent::CompensationTriggered { .. }
        | DomainEvent::LifecycleListenerTriggered { .. } => state.lifecycle.clone(),
        DomainEvent::WorkflowBranchCompleted { end_node_id, .. } => Lifecycle::Active {
            active_node: end_node_id.clone(),
        },
        DomainEvent::WorkflowCompleted { .. } => {
            state.active_tokens.clear();
            state.pending_gateway_joins.clear();
            state.active_multi_instances.clear();
            state.active_boundary_subscriptions.clear();
            state.active_scopes.clear();
            state.active_child_workflows.clear();
            Lifecycle::Completed
        }
        DomainEvent::WorkflowTerminatedForCompliance { .. } => {
            state.active_tokens.clear();
            state.pending_gateway_joins.clear();
            state.active_multi_instances.clear();
            state.active_boundary_subscriptions.clear();
            state.active_scopes.clear();
            state.active_child_workflows.clear();
            state.active_cases.clear();
            Lifecycle::TerminatedForCompliance
        }
    };
    state
}

pub fn rehydrate(snapshot: Option<InstanceState>, events: &[DomainEvent]) -> InstanceState {
    events.iter().fold(snapshot.unwrap_or_default(), evolve)
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum DomainError {
    #[error("workflow contains duplicate CMMN case model")]
    DuplicateCaseModel,
    #[error("CMMN case model {0} does not exist")]
    UnknownCaseModel(CaseModelId),
    #[error("CMMN case model {0} contains duplicate sentry identifiers")]
    DuplicateCaseSentry(CaseModelId),
    #[error("CMMN case model {model} references missing sentry {sentry}")]
    UnknownCaseSentry {
        model: CaseModelId,
        sentry: SentryId,
    },
    #[error("CMMN plan item {0} is duplicated")]
    DuplicateCasePlanItem(PlanItemId),
    #[error("CMMN plan item {0} does not exist in active case state")]
    UnknownCasePlanItem(PlanItemId),
    #[error("CMMN case instance {0} has already been activated")]
    CaseAlreadyActivated(CaseId),
    #[error("CMMN case instance {0} is not active")]
    CaseNotActive(CaseId),
    #[error("CMMN case instance {0} has already completed")]
    CaseAlreadyCompleted(CaseId),
    #[error("no new CMMN sentry was satisfied for case instance {0}")]
    NoCaseSentrySatisfied(CaseId),
    #[error("workflow contains duplicate node {0}")]
    DuplicateNode(NodeId),
    #[error("workflow start node {0} is missing or is not a start node")]
    InvalidStartNode(NodeId),
    #[error("node {source_node} points to missing node {target}")]
    MissingTransitionTarget { source_node: NodeId, target: NodeId },
    #[error("transition to start node {0} is not allowed")]
    TransitionToStartNode(NodeId),
    #[error("workflow node {0} is unreachable")]
    UnreachableNode(NodeId),
    #[error("boundary event owner {0} does not exist")]
    UnknownBoundaryOwner(NodeId),
    #[error("workflow contains duplicate boundary event {0}")]
    DuplicateBoundaryEvent(NodeId),
    #[error("node metadata owner {0} does not exist")]
    UnknownNodeMetadataOwner(NodeId),
    #[error("scope owner {0} does not exist or is not a retained sub-process")]
    InvalidScopeOwner(NodeId),
    #[error("node {0} cannot own itself as an execution scope")]
    RecursiveScopeOwnership(NodeId),
    #[error("scope {scope} start/end node {child} is not owned by that scope")]
    ScopeBoundaryOwnershipMismatch { scope: NodeId, child: NodeId },
    #[error("workflow contains duplicate metadata for node {0}")]
    DuplicateNodeMetadata(NodeId),
    #[error("multi-instance definition on {node} is invalid: {detail}")]
    InvalidMultiInstance { node: NodeId, detail: String },
    #[error("extension property namespace, element, and name must not be empty")]
    InvalidExtensionProperty,
    #[error("extension property keys must be unique within their owner")]
    DuplicateExtensionProperty,
    #[error("workflow node {0} does not exist")]
    UnknownNode(NodeId),
    #[error("workflow instance has already started")]
    AlreadyStarted,
    #[error("workflow instance has not started")]
    NotStarted,
    #[error("workflow instance has already completed")]
    AlreadyCompleted,
    #[error("workflow instance was terminated for compliance and is permanently fenced")]
    TerminatedForCompliance,
    #[error("command tenant {actual} does not match workflow definition tenant {expected}")]
    TenantMismatch {
        expected: TenantId,
        actual: TenantId,
    },
    #[error("node {0} is not a service task")]
    NodeIsNotServiceTask(NodeId),
    #[error("node {0} is not a user task")]
    NodeIsNotUserTask(NodeId),
    #[error("user task {0} requires a non-empty approval decision")]
    InvalidUserTaskDecision(NodeId),
    #[error("user task output {0} conflicts with its configured decision variable")]
    UserTaskOutputConflictsWithDecision(String),
    #[error("node {0} is not a script task")]
    NodeIsNotScriptTask(NodeId),
    #[error("node {0} is not a supported multi-instance activity")]
    NodeIsNotMultiInstanceActivity(NodeId),
    #[error("requested task {0} is not active")]
    TaskNotActive(NodeId),
    #[error("multi-instance activity {0} is already active")]
    MultiInstanceAlreadyActive(NodeId),
    #[error("multi-instance activity {0} is not active")]
    MultiInstanceNotActive(NodeId),
    #[error("multi-instance iteration {iteration} on {node} is not active")]
    MultiInstanceIterationNotActive { node: NodeId, iteration: u32 },
    #[error("multi-instance activity {0} cannot activate another iteration")]
    MultiInstanceActivationLimit(NodeId),
    #[error("multi-instance input {expression} on {node} is missing")]
    MultiInstanceInputMissing { node: NodeId, expression: String },
    #[error(
        "multi-instance collection on {node} has type {actual}, expected list of scalar values"
    )]
    MultiInstanceCollectionTypeMismatch { node: NodeId, actual: &'static str },
    #[error(
        "multi-instance cardinality expression {expression} on {node} is not a non-negative integer"
    )]
    InvalidMultiInstanceCardinality { node: NodeId, expression: String },
    #[error(
        "multi-instance collection count {collection_count} on {node} differs from cardinality {cardinality}"
    )]
    MultiInstanceCardinalityMismatch {
        node: NodeId,
        collection_count: u32,
        cardinality: u32,
    },
    #[error(
        "multi-instance cardinality {actual} on {node} exceeds configured limit {configured_limit}"
    )]
    MultiInstanceCardinalityExceeded {
        node: NodeId,
        actual: u32,
        configured_limit: u32,
    },
    #[error("boundary event {0} does not exist")]
    UnknownBoundaryEvent(NodeId),
    #[error("boundary event {0} is not armed")]
    BoundaryEventNotArmed(NodeId),
    #[error("boundary event {0} is already armed")]
    BoundaryEventAlreadyArmed(NodeId),
    #[error("boundary event {0} subscription does not match the pinned workflow definition")]
    BoundarySubscriptionDefinitionMismatch(NodeId),
    #[error("boundary event owner {0} is not active")]
    BoundaryOwnerNotActive(NodeId),
    #[error("interrupting boundary cancellation for retained scope {0} is not enabled yet")]
    InterruptingScopeBoundaryUnsupported(NodeId),
    #[error("retained scope {0} is already active")]
    ScopeAlreadyActive(NodeId),
    #[error("retained scope {0} is not active")]
    ScopeNotActive(NodeId),
    #[error("more than one active invocation exists for retained scope {0}")]
    AmbiguousActiveScope(NodeId),
    #[error("scope context is missing while executing node {0}")]
    ScopeContextMissing(NodeId),
    #[error("scope invocation counter overflowed for {0}")]
    ScopeInvocationOverflow(NodeId),
    #[error("could not build a deterministic scope instance identity for {0}")]
    InvalidScopeInstanceIdentity(NodeId),
    #[error("scope instance {0} is not active")]
    ScopeInstanceNotActive(ScopeInstanceId),
    #[error("scope instance {scope_instance_id} belongs to {actual}, expected {expected}")]
    ScopeInstanceOwnerMismatch {
        scope_instance_id: ScopeInstanceId,
        expected: NodeId,
        actual: NodeId,
    },
    #[error("exclusive gateway {0} matched more than one branch")]
    AmbiguousGateway(NodeId),
    #[error("exclusive gateway {0} has no matching branch and no default")]
    NoGatewayBranch(NodeId),
    #[error("gateway transition contains both legacy and complex guard representations")]
    ConflictingGuardRepresentations,
    #[error("decision table {0} is missing from workflow definition")]
    MissingDecisionTable(String),
    #[error("workflow contains duplicate decision table")]
    DuplicateDecisionTable,
    #[error("decision table {table_id} is invalid: {detail}")]
    InvalidDecisionTable { table_id: String, detail: String },
    #[error("decision table {0} matched more than one rule")]
    AmbiguousDecisionTable(String),
    #[error("decision table {0} matched no rule")]
    NoDecisionRuleMatched(String),
    #[error("decision table {table_id} input {input} is missing")]
    DecisionInputMissing { table_id: String, input: String },
    #[error("decision table {table_id} input {input} has type {actual}, expected {expected}")]
    DecisionInputTypeMismatch {
        table_id: String,
        input: String,
        actual: &'static str,
        expected: &'static str,
    },
    #[error("automatic transition chain from {0} exceeds workflow node count")]
    AutomaticTransitionLimitExceeded(NodeId),
    #[error("exclusive gateway {0} must have at least two branches")]
    GatewayRequiresBranches(NodeId),
    #[error("exclusive gateway {0} must have either one default branch or valid static coverage")]
    GatewayRequiresDefaultOrCoverage(NodeId),
    #[error("exclusive gateway {0} must not declare static coverage when a default branch exists")]
    GatewayCoverageWithDefault(NodeId),
    #[error("exclusive gateway {gateway} must have exactly one default branch, found {actual}")]
    GatewayRequiresOneDefault { gateway: NodeId, actual: usize },
    #[error("exclusive gateway {gateway} has invalid coverage proof: {detail}")]
    InvalidGatewayCoverage { gateway: NodeId, detail: String },
    #[error("exclusive gateway {gateway} has duplicate target {target}")]
    DuplicateGatewayTarget { gateway: NodeId, target: NodeId },
    #[error("gateway {gateway} does not form a reciprocal pair with {paired}")]
    InvalidGatewayPair { gateway: NodeId, paired: NodeId },
    #[error("gateway join {0} is already pending")]
    JoinAlreadyPending(NodeId),
    #[error("token reached gateway join {0} without a matching split obligation")]
    UnexpectedGatewayJoin(NodeId),
    #[error("token count overflow at node {0}")]
    TokenCountOverflow(NodeId),
    #[error("end node {0} was reached while tokens or joins remain active")]
    EndReachedWithOutstandingTokens(NodeId),
    #[error("gateway guard variable {0} is missing")]
    GuardVariableMissing(String),
    #[error("gateway guard variable {variable} has type {actual}, expected {expected}")]
    GuardTypeMismatch {
        variable: String,
        actual: &'static str,
        expected: &'static str,
    },
    #[error("decision produced {produced} events, above configured limit {configured_limit}")]
    DecisionLimitExceeded {
        produced: u32,
        configured_limit: u32,
    },
    #[error("workflow instance is suspended")]
    WorkflowSuspended,
    #[error("workflow instance is not suspended")]
    WorkflowNotSuspended,
    #[error("workflow instance has already been cancelled")]
    AlreadyCancelled,
    #[error("node {0} is not a call activity")]
    NodeIsNotCallActivity(NodeId),
    #[error("call activity {node} expected child instance {expected}, got {actual}")]
    ChildWorkflowMismatch {
        node: NodeId,
        expected: InstanceId,
        actual: InstanceId,
    },
    #[error("BPMN error {error_code} from node {node} was not caught by any boundary handler")]
    UnhandledBpmnError { node: NodeId, error_code: String },
    #[error("node {node} exceeded configured loop iteration limit {configured_limit}")]
    LoopIterationLimitExceeded {
        node: NodeId,
        configured_limit: u32,
    },
    #[error("floating-point workflow values must be finite")]
    NonFiniteFloat,
    #[error("FEEL expression evaluation failed: {0}")]
    ExpressionEvaluationFailed(String),
    #[error("FEEL expression exceeded configured evaluation step limit")]
    ExpressionStepLimitExceeded,
    #[error("lifecycle listener implementation reference must not be empty")]
    InvalidLifecycleListener,
    #[error("BPMN escalation {escalation_code} from node {node} was not caught by any handler")]
    UnhandledBpmnEscalation {
        node: NodeId,
        escalation_code: String,
    },
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{
        BoundaryRuntimePolicy, ConfigId, ConfigVersion, ConfigurationScope, EnginePolicy,
        EngineWorkerPolicy, KeyScope, LocalWasmPolicy, PolicyVersion, RemoteWorkerPolicy,
        RetryPolicy, ScopeKind,
    };

    fn id<T>(
        constructor: impl FnOnce(String) -> Result<T, crate::identifiers::IdentifierError>,
        value: &str,
    ) -> T {
        constructor(value.to_owned()).expect("test identifier must be valid")
    }

    fn definition() -> WorkflowDefinition {
        let start = id(NodeId::new, "start");
        let task = id(NodeId::new, "task");
        let end = id(NodeId::new, "end");
        WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "order"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: task.clone() }),
                (
                    task,
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "charge"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        )
        .expect("test workflow must be valid")
    }

    fn gateway_definition() -> WorkflowDefinition {
        let start = id(NodeId::new, "start");
        let gateway = id(NodeId::new, "route");
        let approved = id(NodeId::new, "approved");
        let rejected = id(NodeId::new, "rejected");
        WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "routing"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: gateway.clone(),
                    },
                ),
                (
                    gateway,
                    Node::ExclusiveGateway {
                        transitions: vec![
                            GuardedTransition {
                                target: approved.clone(),
                                guard: Some(GuardExpression {
                                    variable: "approved".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: rejected.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                    },
                ),
                (
                    approved.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "approve"),
                        next: rejected.clone(),
                    },
                ),
                (rejected, Node::End),
            ],
        )
        .unwrap()
    }

    #[test]
    fn gateway_evaluation_is_typed_and_deterministic() {
        let definition = gateway_definition();
        let configuration = configuration(2);
        let variables = BTreeMap::from([("approved".into(), WorkflowValue::Boolean(true))]);
        let events = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 7,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        assert!(matches!(
            &events[1],
            DomainEvent::ServiceTaskActivated { node_id, .. } if node_id.as_str() == "approved"
        ));
        assert_eq!(
            events,
            decide(
                &definition,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: id(TenantId::new, "tenant-a"),
                    occurred_at_epoch_ms: 7
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &variables
                },
            )
            .unwrap()
        );
    }

    #[test]
    fn gateway_guard_fails_closed_for_missing_or_wrong_type_variable() {
        let definition = gateway_definition();
        let configuration = configuration(2);
        let command = Command::StartWorkflow {
            tenant_id: id(TenantId::new, "tenant-a"),
            occurred_at_epoch_ms: 7,
        };
        let missing = BTreeMap::new();
        assert_eq!(
            decide(
                &definition,
                &InstanceState::default(),
                &command,
                DecisionContext {
                    configuration: &configuration,
                    variables: &missing,
                },
            ),
            Err(DomainError::GuardVariableMissing("approved".into()))
        );

        let wrong_type = BTreeMap::from([("approved".into(), WorkflowValue::Integer(1))]);
        assert!(matches!(
            decide(
                &definition,
                &InstanceState::default(),
                &command,
                DecisionContext {
                    configuration: &configuration,
                    variables: &wrong_type,
                },
            ),
            Err(DomainError::GuardTypeMismatch { .. })
        ));
    }

    #[test]
    fn exhaustive_gateway_without_default_uses_valid_coverage_proof() {
        let start = id(NodeId::new, "start");
        let gateway = id(NodeId::new, "route");
        let approved = id(NodeId::new, "approved");
        let rejected = id(NodeId::new, "rejected");
        let definition = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "routing"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: gateway.clone(),
                    },
                ),
                (
                    gateway,
                    Node::ExclusiveGateway {
                        transitions: vec![
                            GuardedTransition {
                                target: approved.clone(),
                                guard: Some(GuardExpression {
                                    variable: "approved".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: rejected.clone(),
                                guard: Some(GuardExpression {
                                    variable: "approved".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(false),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: Some(GatewayCoverage {
                            variable: "approved".into(),
                            domain: GatewayCoverageDomain::Boolean,
                        }),
                    },
                ),
                (
                    approved.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "approve"),
                        next: rejected.clone(),
                    },
                ),
                (rejected, Node::End),
            ],
        )
        .unwrap();
        let configuration = configuration(2);
        let variables = BTreeMap::from([("approved".into(), WorkflowValue::Boolean(true))]);
        let events = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 7,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        assert!(matches!(
            &events[1],
            DomainEvent::ServiceTaskActivated { node_id, .. } if node_id == &approved
        ));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn decision_task_evaluates_table_and_persists_outputs_for_replay() {
        let start = id(NodeId::new, "start");
        let decision = id(NodeId::new, "risk");
        let gateway = id(NodeId::new, "route");
        let approved = id(NodeId::new, "approved");
        let rejected = id(NodeId::new, "rejected");
        let definition = WorkflowDefinition::new_with_decisions(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "routing"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: decision.clone(),
                    },
                ),
                (
                    decision,
                    Node::DecisionTask {
                        decision_table_id: "risk-table".into(),
                        next: gateway.clone(),
                    },
                ),
                (
                    gateway,
                    Node::ExclusiveGateway {
                        transitions: vec![
                            GuardedTransition {
                                target: approved.clone(),
                                guard: Some(GuardExpression {
                                    variable: "approved".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: rejected.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                    },
                ),
                (
                    approved.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "manual-review"),
                        next: rejected.clone(),
                    },
                ),
                (rejected, Node::End),
            ],
            [DecisionTable {
                id: "risk-table".into(),
                hit_policy: HitPolicy::First,
                inputs: vec![DecisionInput {
                    name: "amount".into(),
                    value_type: WorkflowValueType::Integer,
                }],
                outputs: vec![DecisionOutput {
                    name: "approved".into(),
                    value_type: WorkflowValueType::Boolean,
                }],
                rules: vec![
                    DecisionRule {
                        id: "low".into(),
                        input_tests: vec![UnaryTest::IntegerInterval(IntegerInterval {
                            lower: None,
                            upper: Some(99),
                        })],
                        output_values: vec![WorkflowValue::Boolean(false)],
                    },
                    DecisionRule {
                        id: "high".into(),
                        input_tests: vec![UnaryTest::IntegerInterval(IntegerInterval {
                            lower: Some(100),
                            upper: None,
                        })],
                        output_values: vec![WorkflowValue::Boolean(true)],
                    },
                ],
            }],
        )
        .unwrap();
        let configuration = configuration(3);
        let variables = BTreeMap::from([("amount".into(), WorkflowValue::Integer(150))]);
        let events = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 7,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        assert!(matches!(
            &events[1],
            DomainEvent::DecisionTaskEvaluated { outputs, .. }
                if outputs.get("approved") == Some(&WorkflowValue::Boolean(true))
        ));
        assert!(matches!(
            &events[2],
            DomainEvent::ServiceTaskActivated { node_id, .. } if node_id == &approved
        ));
        let replayed = rehydrate(None, &events);
        assert_eq!(
            replayed.variables.get("approved"),
            Some(&WorkflowValue::Boolean(true))
        );
    }

    #[test]
    fn parallel_tokens_wait_for_every_branch_and_replay_deterministically() {
        let start = id(NodeId::new, "start");
        let split = id(NodeId::new, "fork");
        let left = id(NodeId::new, "left");
        let right = id(NodeId::new, "right");
        let join = id(NodeId::new, "join");
        let end = id(NodeId::new, "end");
        let definition = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "parallel"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: split.clone(),
                    },
                ),
                (
                    split.clone(),
                    Node::ParallelSplit {
                        targets: vec![left.clone(), right.clone()],
                        join: join.clone(),
                    },
                ),
                (
                    left.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "left-task"),
                        next: join.clone(),
                    },
                ),
                (
                    right.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "right-task"),
                        next: join.clone(),
                    },
                ),
                (
                    join.clone(),
                    Node::ParallelJoin {
                        split,
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        )
        .unwrap();
        let configuration = configuration(6);
        let variables = BTreeMap::new();
        let context = DecisionContext {
            configuration: &configuration,
            variables: &variables,
        };
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            context,
        )
        .unwrap();
        let after_start = rehydrate(None, &started);
        assert_eq!(after_start.active_tokens.len(), 2);
        assert_eq!(after_start.pending_gateway_joins[&join].expected_tokens, 2);

        let left_completed = decide(
            &definition,
            &after_start,
            &Command::CompleteServiceTask {
                node_id: left,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            context,
        )
        .unwrap();
        let after_left = rehydrate(Some(after_start), &left_completed);
        assert_eq!(after_left.pending_gateway_joins[&join].arrived_tokens, 1);
        assert!(!matches!(after_left.lifecycle, Lifecycle::Completed));

        let right_completed = decide(
            &definition,
            &after_left,
            &Command::CompleteServiceTask {
                node_id: right,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 3,
            },
            context,
        )
        .unwrap();
        let history = [started, left_completed, right_completed].concat();
        let replayed = rehydrate(None, &history);
        assert_eq!(replayed.lifecycle, Lifecycle::Completed);
        assert_eq!(replayed, rehydrate(None, &history));
    }

    #[test]
    fn inclusive_split_persists_only_selected_branch_obligations() {
        let start = id(NodeId::new, "start");
        let split = id(NodeId::new, "inclusive-fork");
        let left = id(NodeId::new, "left");
        let right = id(NodeId::new, "right");
        let fallback = id(NodeId::new, "fallback");
        let join = id(NodeId::new, "inclusive-join");
        let end = id(NodeId::new, "end");
        let task = |task_type: &str| Node::ServiceTask {
            task_type: id(TaskType::new, task_type),
            next: join.clone(),
        };
        let definition = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "inclusive"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: split.clone(),
                    },
                ),
                (
                    split.clone(),
                    Node::InclusiveSplit {
                        transitions: vec![
                            GuardedTransition {
                                target: left.clone(),
                                guard: Some(GuardExpression {
                                    variable: "left".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: right.clone(),
                                guard: Some(GuardExpression {
                                    variable: "right".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: fallback.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                        join: Some(join.clone()),
                    },
                ),
                (left.clone(), task("left-task")),
                (right.clone(), task("right-task")),
                (fallback.clone(), task("fallback-task")),
                (
                    join.clone(),
                    Node::InclusiveJoin {
                        split: Some(split),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        )
        .unwrap();
        let configuration = configuration(6);
        let variables = BTreeMap::from([
            ("left".into(), WorkflowValue::Boolean(true)),
            ("right".into(), WorkflowValue::Boolean(true)),
        ]);
        let events = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        assert!(matches!(
            &events[1],
            DomainEvent::GatewaySplitActivated { selected_targets, .. }
                if selected_targets == &vec![left.clone(), right.clone()]
        ));
        let state = rehydrate(None, &events);
        assert_eq!(state.pending_gateway_joins[&join].expected_tokens, 2);
        assert!(!state.active_tokens.contains_key(&fallback));
    }

    fn multi_instance_definition(mode: MultiInstanceMode) -> WorkflowDefinition {
        let start = id(NodeId::new, "start");
        let task = id(NodeId::new, "notify");
        let end = id(NodeId::new, "end");
        WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "notifications"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: task.clone() }),
                (
                    task.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "notify-recipient"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                node_metadata: vec![(
                    task,
                    NodeExecutionMetadata {
                        multi_instance: Some(MultiInstanceDefinition {
                            mode,
                            collection_expression: Some("${recipients}".into()),
                            item_variable: Some("recipient".into()),
                            cardinality_expression: None,
                            max_parallelism: (mode == MultiInstanceMode::Parallel).then_some(2),
                            completion_condition: None,
                            completion_feel_expression: None,
                            aggregations: Vec::new(),
                        }),
                        properties: Vec::new(),
                        owner_scope_id: None,
                        listeners: Vec::new(),
                    },
                )],
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap()
    }

    fn cardinality_multi_instance_definition(
        cardinality: u32,
        max_parallelism: u32,
        completion_after: Option<u32>,
    ) -> WorkflowDefinition {
        let start = id(NodeId::new, "start");
        let task = id(NodeId::new, "batch-item");
        let end = id(NodeId::new, "end");
        WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "batch"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: task.clone() }),
                (
                    task.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "batch-item"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                node_metadata: vec![(
                    task,
                    NodeExecutionMetadata {
                        multi_instance: Some(MultiInstanceDefinition {
                            mode: MultiInstanceMode::Parallel,
                            collection_expression: None,
                            item_variable: None,
                            cardinality_expression: Some(cardinality.to_string()),
                            max_parallelism: Some(max_parallelism),
                            completion_condition: completion_after.map(|count| {
                                BooleanExpression::Comparison(GuardExpression {
                                    variable: "nrOfCompletedInstances".into(),
                                    operator: ComparisonOperator::GreaterThanOrEqual,
                                    literal: WorkflowValue::Integer(i64::from(count)),
                                })
                            }),
                            completion_feel_expression: None,
                            aggregations: Vec::new(),
                        }),
                        properties: Vec::new(),
                        owner_scope_id: None,
                        listeners: Vec::new(),
                    },
                )],
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap()
    }

    fn boundary_definition(multi_instance: bool, cancel_activity: bool) -> WorkflowDefinition {
        let start = id(NodeId::new, "start");
        let task = id(NodeId::new, "work");
        let normal_end = id(NodeId::new, "normal-end");
        let recovery = id(NodeId::new, "recovery");
        let recovery_end = id(NodeId::new, "recovery-end");
        let boundary = id(NodeId::new, "timeout");
        WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "boundary"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: task.clone() }),
                (
                    task.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "work"),
                        next: normal_end.clone(),
                    },
                ),
                (normal_end, Node::End),
                (
                    recovery.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "recover"),
                        next: recovery_end.clone(),
                    },
                ),
                (recovery_end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                boundary_events: vec![(
                    task.clone(),
                    BoundaryEventDefinition {
                        id: boundary,
                        cancel_activity,
                        target: recovery,
                        trigger: BoundaryTrigger::Timer {
                            kind: BoundaryTimerKind::Duration,
                            expression: "PT5M".into(),
                        },
                    },
                )],
                node_metadata: multi_instance
                    .then(|| {
                        (
                            task,
                            NodeExecutionMetadata {
                                multi_instance: Some(MultiInstanceDefinition {
                                    mode: MultiInstanceMode::Parallel,
                                    collection_expression: None,
                                    item_variable: None,
                                    cardinality_expression: Some("3".into()),
                                    max_parallelism: Some(2),
                                    completion_condition: None,
                                    completion_feel_expression: None,
                                    aggregations: Vec::new(),
                                }),
                                properties: Vec::new(),
                                owner_scope_id: None,
                                listeners: Vec::new(),
                            },
                        )
                    })
                    .into_iter()
                    .collect(),
                properties: Vec::new(),
                case_models: Vec::new(),
                compilation_profile: CompilationProfile::Strict,
                process_listeners: Vec::new(),
                conditional_triggers: BTreeMap::new(),
            },
        )
        .unwrap()
    }

    fn apply(state: &InstanceState, events: &[DomainEvent]) -> InstanceState {
        rehydrate(Some(state.clone()), events)
    }

    #[test]
    fn parallel_multi_instance_replenishes_bounded_slots_and_fans_in_durably() {
        let definition = multi_instance_definition(MultiInstanceMode::Parallel);
        let configuration = configuration(16);
        let variables = BTreeMap::from([(
            "recipients".into(),
            WorkflowValue::List(vec![
                WorkflowValue::String("a".into()),
                WorkflowValue::String("b".into()),
                WorkflowValue::String("c".into()),
            ]),
        )]);
        let start = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 10,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        assert_eq!(start.len(), 4);
        assert!(matches!(
            &start[1],
            DomainEvent::MultiInstanceStarted {
                total_instances: 3,
                max_parallelism: 2,
                items,
                ..
            } if items.len() == 3
        ));
        let mut state = rehydrate(None, &start);
        let active = &state.active_multi_instances[&id(NodeId::new, "notify")];
        assert_eq!(active.active_iterations, BTreeSet::from([0, 1]));
        assert_eq!(active.next_iteration, 2);

        let complete = |state: &InstanceState, iteration| {
            decide(
                &definition,
                state,
                &Command::CompleteMultiInstanceIteration {
                    node_id: id(NodeId::new, "notify"),
                    iteration,
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 20 + u64::from(iteration),
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &BTreeMap::new(),
                },
            )
            .unwrap()
        };
        let completed_zero = complete(&state, 0);
        assert!(matches!(
            &completed_zero[1],
            DomainEvent::MultiInstanceIterationActivated {
                iteration: 2,
                item: Some(WorkflowValue::String(value)),
                ..
            } if value == "c"
        ));
        state = apply(&state, &completed_zero);
        state = apply(&state, &complete(&state, 1));
        let final_events = complete(&state, 2);
        assert!(matches!(
            final_events.as_slice(),
            [
                DomainEvent::MultiInstanceIterationCompleted { .. },
                DomainEvent::MultiInstanceCompleted { .. },
                DomainEvent::WorkflowCompleted { .. }
            ]
        ));
        state = apply(&state, &final_events);
        assert_eq!(state.lifecycle, Lifecycle::Completed);
        assert!(state.active_multi_instances.is_empty());
        assert_eq!(state.sequence, 10);
    }

    #[test]
    fn sequential_multi_instance_activates_exactly_one_materialized_item() {
        let definition = multi_instance_definition(MultiInstanceMode::Sequential);
        let configuration = configuration(16);
        let variables = BTreeMap::from([(
            "recipients".into(),
            WorkflowValue::List(vec![
                WorkflowValue::String("first".into()),
                WorkflowValue::String("second".into()),
            ]),
        )]);
        let events = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        assert_eq!(events.len(), 3);
        assert!(matches!(
            &events[2],
            DomainEvent::MultiInstanceIterationActivated {
                iteration: 0,
                item: Some(WorkflowValue::String(value)),
                ..
            } if value == "first"
        ));
    }

    proptest! {
        #[test]
        fn multi_instance_incremental_evolution_equals_full_replay(
            cardinality in 1_u32..24,
            requested_parallelism in 1_u32..8,
        ) {
            let max_parallelism = requested_parallelism.min(cardinality);
            let definition = cardinality_multi_instance_definition(cardinality, max_parallelism, None);
            let configuration = configuration(64);
            let empty = BTreeMap::new();
            let mut all_events = decide(
                &definition,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: id(TenantId::new, "tenant-a"),
                    occurred_at_epoch_ms: 1,
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &empty,
                },
            ).unwrap();
            let mut state = rehydrate(None, &all_events);
            while state.lifecycle != Lifecycle::Completed {
                let iteration = *state.active_multi_instances
                    [&id(NodeId::new, "batch-item")]
                    .active_iterations
                    .iter()
                    .next()
                    .expect("an incomplete bounded fan-out has an active iteration");
                let events = decide(
                    &definition,
                    &state,
                    &Command::CompleteMultiInstanceIteration {
                        node_id: id(NodeId::new, "batch-item"),
                        iteration,
                        outputs: BTreeMap::new(),
                        occurred_at_epoch_ms: u64::from(iteration) + 2,
                    },
                    DecisionContext {
                        configuration: &configuration,
                        variables: &empty,
                    },
                ).unwrap();
                state = apply(&state, &events);
                all_events.extend(events);
            }
            prop_assert_eq!(state, rehydrate(None, &all_events));
            prop_assert_eq!(
                all_events.iter().filter(|event| matches!(
                    event,
                    DomainEvent::MultiInstanceIterationCompleted { .. }
                )).count(),
                cardinality as usize,
            );
        }
    }

    #[test]
    fn completion_condition_finishes_parallel_multi_instance_and_records_cancellation() {
        let definition = cardinality_multi_instance_definition(5, 2, Some(2));
        let configuration = configuration(16);
        let empty = BTreeMap::new();
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        let mut state = rehydrate(None, &started);
        for iteration in [0, 1] {
            let events = decide(
                &definition,
                &state,
                &Command::CompleteMultiInstanceIteration {
                    node_id: id(NodeId::new, "batch-item"),
                    iteration,
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: u64::from(iteration) + 2,
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &empty,
                },
            )
            .unwrap();
            if iteration == 1 {
                assert!(events.iter().any(|event| matches!(
                    event,
                    DomainEvent::MultiInstanceCompleted {
                        completion_condition_satisfied: true,
                        cancelled_iterations,
                        ..
                    } if cancelled_iterations == &[2]
                )));
                assert!(!events.iter().any(|event| matches!(
                    event,
                    DomainEvent::MultiInstanceIterationActivated { iteration: 3, .. }
                )));
            }
            state = apply(&state, &events);
        }
        assert_eq!(state.lifecycle, Lifecycle::Completed);
        assert!(state.active_multi_instances.is_empty());
    }

    #[test]
    fn interrupting_user_task_boundary_emits_authoritative_cancellation() {
        let start = id(NodeId::new, "start");
        let review = id(NodeId::new, "review");
        let normal_end = id(NodeId::new, "normal-end");
        let recovery = id(NodeId::new, "recovery");
        let recovery_end = id(NodeId::new, "recovery-end");
        let definition = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "approval"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: review.clone(),
                    },
                ),
                (
                    review.clone(),
                    Node::UserTask {
                        task_type: id(TaskType::new, "review"),
                        assignment_policy_ref: "reviewers".into(),
                        form_key: None,
                        result_variable: "decision".into(),
                        next: normal_end.clone(),
                    },
                ),
                (normal_end, Node::End),
                (
                    recovery.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "recover"),
                        next: recovery_end.clone(),
                    },
                ),
                (recovery_end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                boundary_events: vec![(
                    review.clone(),
                    BoundaryEventDefinition {
                        id: id(NodeId::new, "review-timeout"),
                        cancel_activity: true,
                        target: recovery,
                        trigger: BoundaryTrigger::Timer {
                            kind: BoundaryTimerKind::Duration,
                            expression: "PT5M".into(),
                        },
                    },
                )],
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let configuration = configuration(16);
        let empty = BTreeMap::new();
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        let active = rehydrate(None, &started);
        let triggered = decide(
            &definition,
            &active,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: id(NodeId::new, "review-timeout"),
                occurred_at_epoch_ms: 2,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();

        assert!(triggered.iter().any(|event| matches!(
            event,
            DomainEvent::UserTaskCancelled { node_id, reason, .. }
                if node_id == &review && reason == "boundary:review-timeout"
        )));
        let replayed = rehydrate(Some(active), &triggered);
        assert!(!replayed.active_tokens.contains_key(&review));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn retained_subprocess_scope_lifecycle_is_durable_and_replay_deterministic() {
        let start = id(NodeId::new, "start");
        let scope = id(NodeId::new, "review");
        let inner_start = id(NodeId::new, "review-start");
        let task = id(NodeId::new, "review-task");
        let inner_end = id(NodeId::new, "review-end");
        let end = id(NodeId::new, "end");
        let child_metadata = |owner_scope_id: NodeId| NodeExecutionMetadata {
            multi_instance: None,
            properties: Vec::new(),
            owner_scope_id: Some(owner_scope_id),
            listeners: Vec::new(),
        };
        let definition = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "retained-scope"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: scope.clone(),
                    },
                ),
                (
                    scope.clone(),
                    Node::SubProcess {
                        start: inner_start.clone(),
                        end: inner_end.clone(),
                        next: end.clone(),
                    },
                ),
                (inner_start.clone(), Node::Start { next: task.clone() }),
                (
                    task.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "review"),
                        next: inner_end.clone(),
                    },
                ),
                (inner_end.clone(), Node::End),
                (end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                boundary_events: Vec::new(),
                node_metadata: vec![
                    (inner_start, child_metadata(scope.clone())),
                    (task.clone(), child_metadata(scope.clone())),
                    (inner_end, child_metadata(scope.clone())),
                ],
                properties: Vec::new(),
                case_models: Vec::new(),
                compilation_profile: CompilationProfile::Strict,
                process_listeners: Vec::new(),
                conditional_triggers: BTreeMap::new(),
            },
        )
        .unwrap();
        let configuration = configuration(16);
        let empty = BTreeMap::new();
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        assert!(matches!(
            &started[1],
            DomainEvent::ScopeEntered {
                scope_instance_id,
                scope_node_id,
                invocation: 1,
                ..
            } if scope_instance_id.as_str() == "review#1" && scope_node_id == &scope
        ));
        let active = rehydrate(None, &started);
        assert_eq!(active.active_scopes.len(), 1);
        assert_eq!(active.scope_invocation_counts.get(&scope), Some(&1));

        let completed = decide(
            &definition,
            &active,
            &Command::CompleteServiceTask {
                node_id: task,
                outputs: BTreeMap::from([(
                    "service_result".into(),
                    WorkflowValue::String("accepted".into()),
                )]),
                occurred_at_epoch_ms: 2,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        assert!(completed.iter().any(|event| matches!(
            event,
            DomainEvent::ScopeCompleted {
                scope_instance_id,
                scope_node_id,
                ..
            } if scope_instance_id.as_str() == "review#1" && scope_node_id == &scope
        )));
        let all_events = [started, completed].concat();
        let final_state = rehydrate(None, &all_events);
        assert_eq!(final_state.lifecycle, Lifecycle::Completed);
        assert_eq!(
            final_state.variables.get("service_result"),
            Some(&WorkflowValue::String("accepted".into()))
        );
        assert!(final_state.active_scopes.is_empty());
        assert_eq!(final_state.scope_invocation_counts.get(&scope), Some(&1));
        assert_eq!(final_state, rehydrate(None, &all_events));
    }

    #[test]
    fn interrupting_boundary_cancels_all_active_multi_instance_iterations() {
        let definition = boundary_definition(true, true);
        let configuration = configuration(16);
        let empty = BTreeMap::new();
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        let state = rehydrate(None, &started);
        let triggered = decide(
            &definition,
            &state,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: id(NodeId::new, "timeout"),
                occurred_at_epoch_ms: 2,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        assert!(matches!(
            &triggered[0],
            DomainEvent::BoundaryEventTriggered {
                cancel_activity: true,
                cancelled_iterations,
                ..
            } if cancelled_iterations == &vec![0, 1]
        ));
        let recovered = apply(&state, &triggered);
        assert!(recovered.active_multi_instances.is_empty());
        assert!(recovered.active_boundary_subscriptions.is_empty());
        assert_eq!(
            recovered.active_tokens,
            BTreeMap::from([(id(NodeId::new, "recovery"), 1)])
        );
        assert_eq!(recovered, rehydrate(None, &[started, triggered].concat()));
    }

    #[test]
    fn non_interrupting_boundary_branch_completes_without_cancelling_owner() {
        let definition = boundary_definition(false, false);
        let configuration = configuration(16);
        let empty = BTreeMap::new();
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        let mut state = rehydrate(None, &started);
        let triggered = decide(
            &definition,
            &state,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: id(NodeId::new, "timeout"),
                occurred_at_epoch_ms: 2,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        state = apply(&state, &triggered);
        assert_eq!(state.active_tokens.len(), 2);
        assert!(
            state
                .active_boundary_subscriptions
                .contains_key(&id(NodeId::new, "timeout"))
        );
        let recovery_completed = decide(
            &definition,
            &state,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "recovery"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 3,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        assert!(matches!(
            recovery_completed.last(),
            Some(DomainEvent::WorkflowBranchCompleted { .. })
        ));
        state = apply(&state, &recovery_completed);
        assert_eq!(state.active_tokens.len(), 1);
        let owner_completed = decide(
            &definition,
            &state,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "work"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 4,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        assert!(matches!(
            owner_completed.last(),
            Some(DomainEvent::WorkflowCompleted { .. })
        ));
        state = apply(&state, &owner_completed);
        assert!(state.active_boundary_subscriptions.is_empty());
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn user_and_script_tasks_have_typed_durable_lifecycle_and_replay() {
        let start = id(NodeId::new, "start");
        let review = id(NodeId::new, "review");
        let calculate = id(NodeId::new, "calculate");
        let end = id(NodeId::new, "end");
        let definition = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "approval"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: review.clone(),
                    },
                ),
                (
                    review.clone(),
                    Node::UserTask {
                        task_type: id(TaskType::new, "review-request"),
                        assignment_policy_ref: "approval-reviewers".into(),
                        form_key: Some("approval-form-v2".into()),
                        result_variable: "review_result".into(),
                        next: calculate.clone(),
                    },
                ),
                (
                    calculate.clone(),
                    Node::ScriptTask {
                        task_type: id(TaskType::new, "calculate-risk"),
                        implementation_ref: "wasm://risk/calculate".into(),
                        implementation_version: "sha256:abc123".into(),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        )
        .unwrap();
        let configuration = configuration(8);
        let variables = BTreeMap::new();
        let context = DecisionContext {
            configuration: &configuration,
            variables: &variables,
        };

        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 10,
            },
            context,
        )
        .unwrap();
        assert!(matches!(
            &started[1],
            DomainEvent::UserTaskActivated {
                assignment_policy_ref,
                form_key: Some(form_key),
                ..
            } if assignment_policy_ref == "approval-reviewers" && form_key == "approval-form-v2"
        ));
        let user_state = rehydrate(None, &started);

        let user_completed = decide(
            &definition,
            &user_state,
            &Command::CompleteUserTask {
                node_id: review,
                decision: "approved".into(),
                form_version_id: String::new(),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 20,
            },
            context,
        )
        .unwrap();
        assert!(matches!(
            &user_completed[1],
            DomainEvent::ScriptTaskActivated {
                implementation_ref,
                implementation_version,
                ..
            } if implementation_ref == "wasm://risk/calculate"
                && implementation_version == "sha256:abc123"
        ));
        let script_state = rehydrate(Some(user_state), &user_completed);
        assert_eq!(
            script_state.variables.get("review_result"),
            Some(&WorkflowValue::String("approved".into()))
        );

        let script_completed = decide(
            &definition,
            &script_state,
            &Command::CompleteScriptTask {
                node_id: calculate,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 30,
            },
            context,
        )
        .unwrap();
        assert!(matches!(
            script_completed.last(),
            Some(DomainEvent::WorkflowCompleted { .. })
        ));

        let once = rehydrate(Some(script_state.clone()), &script_completed);
        let twice = script_completed.iter().fold(script_state, evolve);
        assert_eq!(once, twice);
        assert_eq!(once.lifecycle, Lifecycle::Completed);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn service_and_user_task_illegal_transitions_fail_closed() {
        let configuration = configuration(8);
        let variables = BTreeMap::new();
        let context = DecisionContext {
            configuration: &configuration,
            variables: &variables,
        };
        let service = definition();
        assert!(matches!(
            decide(
                &service,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: id(TenantId::new, "tenant-b"),
                    occurred_at_epoch_ms: 1,
                },
                context,
            ),
            Err(DomainError::TenantMismatch { .. })
        ));
        assert_eq!(
            decide(
                &service,
                &InstanceState::default(),
                &Command::CompleteServiceTask {
                    node_id: id(NodeId::new, "task"),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 1,
                },
                context,
            ),
            Err(DomainError::NotStarted)
        );
        let started = decide(
            &service,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            context,
        )
        .unwrap();
        let active = rehydrate(None, &started);
        let completed = decide(
            &service,
            &active,
            &Command::CompleteServiceTask {
                node_id: id(NodeId::new, "task"),
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            context,
        )
        .unwrap();
        let terminal = rehydrate(Some(active), &completed);
        assert_eq!(
            decide(
                &service,
                &terminal,
                &Command::CompleteServiceTask {
                    node_id: id(NodeId::new, "task"),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 3,
                },
                context,
            ),
            Err(DomainError::AlreadyCompleted)
        );

        let start = id(NodeId::new, "start");
        let review = id(NodeId::new, "review");
        let end = id(NodeId::new, "end");
        let user = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "approval"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: review.clone(),
                    },
                ),
                (
                    review.clone(),
                    Node::UserTask {
                        task_type: id(TaskType::new, "review"),
                        assignment_policy_ref: "reviewers".into(),
                        form_key: None,
                        result_variable: "decision".into(),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        )
        .unwrap();
        let user_started = decide(
            &user,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            context,
        )
        .unwrap();
        let user_active = rehydrate(None, &user_started);
        assert_eq!(
            decide(
                &user,
                &user_active,
                &Command::CompleteUserTask {
                    node_id: review,
                    decision: "   ".into(),
                    form_version_id: String::new(),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 2,
                },
                context,
            ),
            Err(DomainError::InvalidUserTaskDecision(id(
                NodeId::new,
                "review"
            )))
        );
    }

    fn configuration(max_events_per_decision: u32) -> ResolvedConfigSnapshot {
        ResolvedConfigSnapshot::new(
            id(ConfigId::new, "engine"),
            id(ConfigVersion::new, "cfg-1"),
            id(PolicyVersion::new, "policy-1"),
            1,
            vec![
                ConfigurationScope::new(ScopeKind::Platform, "default")
                    .expect("test scope must be valid"),
            ],
            [7; 32],
            EnginePolicy {
                snapshot_interval_events: 100,
                max_events_per_decision,
                max_multi_instance_cardinality: 10_000,
                default_multi_instance_parallelism: 32,
                boundary_runtime: BoundaryRuntimePolicy {
                    projection_batch_size: 128,
                    dispatch_batch_size: 32,
                    max_dispatch_attempts: 5,
                    retry_delay_ms: 1_000,
                    lease_duration_ms: 30_000,
                    max_timer_horizon_ms: 365 * 24 * 60 * 60 * 1_000,
                    max_expression_bytes: 1_024,
                    worker_id: "test-boundary-worker".into(),
                    max_signal_id_bytes: 256,
                    max_reference_bytes: 1_024,
                    max_subscriptions_per_instance: 256,
                    max_signal_broadcast_targets: crate::DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS,
                },
                command_timeout_ms: 1_000,
                optimistic_conflict_retry: RetryPolicy {
                    max_attempts: 3,
                    initial_backoff_ms: 1,
                    max_backoff_ms: 5,
                    multiplier_millis: 2_000,
                },
                local_wasm: LocalWasmPolicy {
                    max_module_bytes: 64 * 1024,
                    max_input_bytes: 32 * 1024,
                    max_output_bytes: 32 * 1024,
                    max_memory_bytes: 2 * 64 * 1024,
                    max_wasm_stack_bytes: 512 * 1024,
                    max_table_elements: 1024,
                    max_instances: 1,
                    max_tables: 1,
                    max_memories: 1,
                    fuel: 100_000,
                },
                event_payload_key_scope: id(KeyScope::new, "tenant-a/operational"),
                authorization_audit_key_scope: id(KeyScope::new, "tenant-a/compliance-audit"),
                workers: EngineWorkerPolicy {
                    poll_interval_ms: 100,
                    outbox_batch_size: 128,
                    outbox_retry: RetryPolicy {
                        max_attempts: 3,
                        initial_backoff_ms: 10,
                        max_backoff_ms: 100,
                        multiplier_millis: 2_000,
                    },
                    local_task_batch_size: 64,
                    local_task_retry: RetryPolicy {
                        max_attempts: 3,
                        initial_backoff_ms: 10,
                        max_backoff_ms: 100,
                        multiplier_millis: 2_000,
                    },
                    remote: RemoteWorkerPolicy {
                        dispatch_batch_size: 32,
                        max_workers: 1_000,
                        max_credit_per_worker: 64,
                        max_capabilities_per_worker: 32,
                        lease_duration_ms: 30_000,
                        heartbeat_timeout_ms: 10_000,
                        max_identifier_bytes: 256,
                        max_protocol_version_bytes: 32,
                        stream_channel_capacity: 128,
                        max_input_bytes: 65_536,
                        max_output_bytes: 65_536,
                        max_attempts: 5,
                        retry_delay_ms: 1_000,
                    },
                },
                max_loop_iterations: crate::DEFAULT_MAX_LOOP_ITERATIONS,
                max_expression_eval_steps: crate::DEFAULT_MAX_EXPRESSION_EVAL_STEPS,
                history_level: crate::DEFAULT_HISTORY_LEVEL,
            },
        )
        .expect("test configuration must be valid")
    }

    #[test]
    fn rejects_unreachable_nodes() {
        let start = id(NodeId::new, "start");
        let end = id(NodeId::new, "end");
        let unreachable = id(NodeId::new, "orphan");
        let result = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "order"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: end.clone() }),
                (end, Node::End),
                (unreachable.clone(), Node::End),
            ],
        );
        assert_eq!(result, Err(DomainError::UnreachableNode(unreachable)));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn compiled_cmmn_sentries_drive_durable_case_lifecycle() {
        let start = id(NodeId::new, "start");
        let end = id(NodeId::new, "end");
        let model_id = id(CaseModelId::new, "claim");
        let stage_id = id(PlanItemId::new, "assessment");
        let milestone_id = id(PlanItemId::new, "approved");
        let documents_ready = id(SentryId::new, "documents-ready");
        let approved = id(SentryId::new, "approved-sentry");
        let definition = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "claim-workflow"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [(start, Node::Start { next: end.clone() }), (end, Node::End)],
            std::iter::empty(),
            WorkflowExecutionContracts {
                case_models: vec![CaseDefinition {
                    id: model_id.clone(),
                    name: "Claim".into(),
                    stages: vec![CaseStageDefinition {
                        id: stage_id.clone(),
                        name: "Assessment".into(),
                        entry_sentry_ids: vec![documents_ready.clone()],
                        exit_sentry_ids: vec![approved.clone()],
                    }],
                    milestones: vec![CaseMilestoneDefinition {
                        id: milestone_id.clone(),
                        name: "Approved".into(),
                        entry_sentry_ids: vec![approved.clone()],
                    }],
                    sentries: vec![
                        CaseSentryDefinition {
                            id: documents_ready,
                            condition: BooleanExpression::Comparison(GuardExpression {
                                variable: "documents".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                        },
                        CaseSentryDefinition {
                            id: approved,
                            condition: BooleanExpression::Comparison(GuardExpression {
                                variable: "approved".into(),
                                operator: ComparisonOperator::Equal,
                                literal: WorkflowValue::Boolean(true),
                            }),
                        },
                    ],
                }],
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let configuration = configuration(16);
        let empty = BTreeMap::new();
        let case_id = id(CaseId::new, "case-1");
        let activated = decide(
            &definition,
            &InstanceState::default(),
            &Command::ActivateCase {
                case_id: case_id.clone(),
                case_model_id: model_id,
                occurred_at_epoch_ms: 10,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &empty,
            },
        )
        .unwrap();
        let active = rehydrate(None, &activated);
        let facts = BTreeMap::from([
            ("approved".into(), WorkflowValue::Boolean(true)),
            ("documents".into(), WorkflowValue::Boolean(true)),
        ]);
        let completed = decide(
            &definition,
            &active,
            &Command::EvaluateCaseSentries {
                case_id: case_id.clone(),
                occurred_at_epoch_ms: 20,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &facts,
            },
        )
        .unwrap();
        assert!(matches!(
            completed.last(),
            Some(DomainEvent::CaseCompleted { .. })
        ));
        let history = [activated, completed].concat();
        let replayed = rehydrate(None, &history);
        assert_eq!(
            replayed,
            history.iter().fold(InstanceState::default(), evolve)
        );
        assert_eq!(
            replayed.active_cases[&case_id].lifecycle,
            CaseLifecycle::Completed
        );
    }

    #[test]
    fn compliance_termination_clears_executable_state_and_is_terminal() {
        let definition = definition();
        let configuration = configuration(8);
        let variables = BTreeMap::new();
        let started = decide(
            &definition,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &configuration,
                variables: &variables,
            },
        )
        .unwrap();
        let active = rehydrate(None, &started);
        let terminated = evolve(
            active,
            &DomainEvent::WorkflowTerminatedForCompliance {
                policy_id: "policy-1".into(),
                request_digest: [7; 32],
                reason_code: "legal-deadline".into(),
                reconciliation_count: 1,
                occurred_at_epoch_ms: 2,
            },
        );

        assert_eq!(terminated.lifecycle, Lifecycle::TerminatedForCompliance);
        assert!(terminated.active_tokens.is_empty());
        assert_eq!(
            decide(
                &definition,
                &terminated,
                &Command::CompleteServiceTask {
                    node_id: id(NodeId::new, "task"),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 3,
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &variables,
                },
            ),
            Err(DomainError::TerminatedForCompliance)
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        // Feature: rust-bpm-platform, Property 4: approval decision follows the WIR branch
        #[test]
        fn approval_completion_activates_the_declared_decision_branch(approved in any::<bool>()) {
            let start = id(NodeId::new, "start");
            let review = id(NodeId::new, "review");
            let route = id(NodeId::new, "route");
            let accepted = id(NodeId::new, "accepted");
            let rejected = id(NodeId::new, "rejected");
            let end = id(NodeId::new, "end");
            let definition = WorkflowDefinition::new(
                id(TenantId::new, "tenant-a"),
                id(WorkflowType::new, "approval"),
                id(WorkflowVersion::new, "1"),
                start.clone(),
                [
                    (start, Node::Start { next: review.clone() }),
                    (
                        review.clone(),
                        Node::UserTask {
                            task_type: id(TaskType::new, "review"),
                            assignment_policy_ref: "reviewers".into(),
                            form_key: None,
                            result_variable: "decision".into(),
                            next: route.clone(),
                        },
                    ),
                    (
                        route,
                        Node::ExclusiveGateway {
                            transitions: vec![
                                GuardedTransition {
                                    target: accepted.clone(),
                                    guard: Some(GuardExpression {
                                        variable: "decision".into(),
                                        operator: ComparisonOperator::Equal,
                                        literal: WorkflowValue::String("approved".into()),
                                    }),
                                    expression: None,
                                    feel_expression: None,
                                },
                                GuardedTransition {
                                    target: rejected.clone(),
                                    guard: None,
                                    expression: None,
                                    feel_expression: None,
                                },
                            ],
                            coverage: None,
                        },
                    ),
                    (
                        accepted.clone(),
                        Node::ServiceTask {
                            task_type: id(TaskType::new, "accept"),
                            next: end.clone(),
                        },
                    ),
                    (
                        rejected.clone(),
                        Node::ServiceTask {
                            task_type: id(TaskType::new, "reject"),
                            next: end.clone(),
                        },
                    ),
                    (end, Node::End),
                ],
            ).unwrap();
            let configuration = configuration(8);
            let variables = BTreeMap::new();
            let context = DecisionContext {
                configuration: &configuration,
                variables: &variables,
            };
            let started = decide(
                &definition,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: id(TenantId::new, "tenant-a"),
                    occurred_at_epoch_ms: 1,
                },
                context,
            ).unwrap();
            let active = rehydrate(None, &started);
            let decision = if approved { "approved" } else { "rejected" };
            let completed = decide(
                &definition,
                &active,
                &Command::CompleteUserTask {
                    node_id: review,
                    decision: decision.into(),
                    form_version_id: String::new(),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 2,
                },
                context,
            ).unwrap();
            let expected = if approved { accepted } else { rejected };
            let expected_was_activated = completed.iter().any(|event| {
                matches!(
                    event,
                    DomainEvent::ServiceTaskActivated { node_id, .. } if node_id == &expected
                )
            });
            prop_assert!(expected_was_activated);
        }

        // Feature: rust-bpm-platform, Property 11: deterministic replay
        #[test]
        fn replay_is_deterministic(started_at in any::<u64>(), completed_at in any::<u64>()) {
            let definition = definition();
            let configuration = configuration(2);
            let variables = BTreeMap::new();
            let context = DecisionContext {
                configuration: &configuration,
                variables: &variables,
            };
            let initial = InstanceState::default();
            let start_events = decide(
                &definition,
                &initial,
                &Command::StartWorkflow {
                    tenant_id: id(TenantId::new, "tenant-a"),
                    occurred_at_epoch_ms: started_at,
                },
                context,
            ).expect("start must succeed");
            let active = rehydrate(None, &start_events);
            let completion_events = decide(
                &definition,
                &active,
                &Command::CompleteServiceTask {
                    node_id: id(NodeId::new, "task"),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: completed_at,
                },
                context,
            ).expect("completion must succeed");
            let history = [start_events, completion_events].concat();

            prop_assert_eq!(rehydrate(None, &history), rehydrate(None, &history));
            prop_assert_eq!(rehydrate(None, &history).lifecycle, Lifecycle::Completed);
        }

        // Feature: rust-bpm-platform, Property 53: versioned configuration controls behavior
        #[test]
        fn configured_decision_limit_is_enforced(limit in 1_u32..=2) {
            let definition = definition();
            let configuration = configuration(limit);
            let variables = BTreeMap::new();
            let result = decide(
                &definition,
                &InstanceState::default(),
                &Command::StartWorkflow {
                    tenant_id: id(TenantId::new, "tenant-a"),
                    occurred_at_epoch_ms: 1,
                },
                DecisionContext {
                    configuration: &configuration,
                    variables: &variables,
                },
            );

            prop_assert_eq!(result.is_ok(), limit >= 2);
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn service_and_script_outputs_are_immediately_visible_at_next_gateway() {
        let start = id(NodeId::new, "start");
        let svc = id(NodeId::new, "svc");
        let script = id(NodeId::new, "script");
        let gw = id(NodeId::new, "gw");
        let ok_end = id(NodeId::new, "ok-end");
        let fail_end = id(NodeId::new, "fail-end");
        let def = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "io-flow"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: svc.clone() }),
                (
                    svc.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "fetch"),
                        next: script.clone(),
                    },
                ),
                (
                    script.clone(),
                    Node::ScriptTask {
                        task_type: id(TaskType::new, "score"),
                        implementation_ref: "wasm://score".into(),
                        implementation_version: "1".into(),
                        next: gw.clone(),
                    },
                ),
                (
                    gw,
                    Node::ExclusiveGateway {
                        transitions: vec![
                            GuardedTransition {
                                target: ok_end.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: Some(FeelExpr::Binary {
                                    operator: crate::FeelBinaryOperator::Gte,
                                    left: Box::new(FeelExpr::PathRef(vec!["score".into()])),
                                    right: Box::new(FeelExpr::Literal(WorkflowValue::Integer(80))),
                                }),
                            },
                            GuardedTransition {
                                target: fail_end.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                    },
                ),
                (ok_end, Node::End),
                (fail_end, Node::End),
            ],
        )
        .unwrap();
        let cfg = configuration(16);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let e1 = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            ctx,
        )
        .unwrap();
        let s1 = rehydrate(None, &e1);
        let e2 = decide(
            &def,
            &s1,
            &Command::CompleteServiceTask {
                node_id: svc,
                outputs: BTreeMap::from([("base".into(), WorkflowValue::Integer(50))]),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let s2 = rehydrate(Some(s1), &e2);
        let e3 = decide(
            &def,
            &s2,
            &Command::CompleteScriptTask {
                node_id: script,
                outputs: BTreeMap::from([("score".into(), WorkflowValue::Integer(95))]),
                occurred_at_epoch_ms: 3,
            },
            ctx,
        )
        .unwrap();
        let s3 = rehydrate(Some(s2), &e3);
        assert_eq!(s3.lifecycle, Lifecycle::Completed);
        assert_eq!(s3.variables.get("score"), Some(&WorkflowValue::Integer(95)));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn interrupting_boundary_on_nested_subprocess_destroys_scopes_and_tasks() {
        let start = id(NodeId::new, "start");
        let outer = id(NodeId::new, "outer");
        let outer_start = id(NodeId::new, "outer-start");
        let inner = id(NodeId::new, "inner");
        let inner_start = id(NodeId::new, "inner-start");
        let review = id(NodeId::new, "review");
        let inner_end = id(NodeId::new, "inner-end");
        let outer_end = id(NodeId::new, "outer-end");
        let escalated = id(NodeId::new, "escalated");
        let end = id(NodeId::new, "end");
        let timeout = id(NodeId::new, "outer-timeout");

        let child_meta = |owner: NodeId| NodeExecutionMetadata {
            multi_instance: None,
            properties: Vec::new(),
            owner_scope_id: Some(owner),
            listeners: Vec::new(),
        };
        let def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "nested-scope"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: outer.clone() }),
                (
                    outer.clone(),
                    Node::SubProcess {
                        start: outer_start.clone(),
                        end: outer_end.clone(),
                        next: end.clone(),
                    },
                ),
                (
                    outer_start.clone(),
                    Node::Start {
                        next: inner.clone(),
                    },
                ),
                (
                    inner.clone(),
                    Node::SubProcess {
                        start: inner_start.clone(),
                        end: inner_end.clone(),
                        next: outer_end.clone(),
                    },
                ),
                (
                    inner_start.clone(),
                    Node::Start {
                        next: review.clone(),
                    },
                ),
                (
                    review.clone(),
                    Node::UserTask {
                        task_type: id(TaskType::new, "manual-review"),
                        assignment_policy_ref: "reviewers".into(),
                        form_key: None,
                        result_variable: "decision".into(),
                        next: inner_end.clone(),
                    },
                ),
                (inner_end.clone(), Node::End),
                (outer_end.clone(), Node::End),
                (
                    escalated.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "escalate"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                boundary_events: vec![(
                    outer.clone(),
                    BoundaryEventDefinition {
                        id: timeout.clone(),
                        cancel_activity: true,
                        target: escalated.clone(),
                        trigger: BoundaryTrigger::Timer {
                            kind: BoundaryTimerKind::Duration,
                            expression: "PT1H".into(),
                        },
                    },
                )],
                node_metadata: vec![
                    (outer_start, child_meta(outer.clone())),
                    (inner.clone(), child_meta(outer.clone())),
                    (outer_end, child_meta(outer)),
                    (inner_start, child_meta(inner.clone())),
                    (review.clone(), child_meta(inner.clone())),
                    (inner_end, child_meta(inner)),
                ],
                properties: Vec::new(),
                case_models: Vec::new(),
                compilation_profile: CompilationProfile::Standard,
                process_listeners: Vec::new(),
                conditional_triggers: BTreeMap::new(),
            },
        )
        .unwrap();
        let cfg = configuration(32);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            ctx,
        )
        .unwrap();
        let active = rehydrate(None, &started);
        assert_eq!(active.active_scopes.len(), 2);

        // Set a local variable on the inner scope to verify scoped shadowing.
        let inner_scope_id = active
            .active_scopes
            .iter()
            .find(|(_, s)| s.scope_node_id.as_str() == "inner")
            .map(|(id, _)| id.clone())
            .unwrap();
        let set_var = decide(
            &def,
            &active,
            &Command::SetVariables {
                scope_instance_id: Some(inner_scope_id.clone()),
                variables: BTreeMap::from([("local_flag".into(), WorkflowValue::Boolean(true))]),
                local: true,
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let with_local = rehydrate(Some(active), &set_var);
        assert!(!with_local.variables.contains_key("local_flag"));
        assert_eq!(
            with_local
                .resolve_scoped_variables(Some(&inner_scope_id))
                .get("local_flag"),
            Some(&WorkflowValue::Boolean(true))
        );

        let triggered = decide(
            &def,
            &with_local,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: timeout,
                occurred_at_epoch_ms: 3,
            },
            ctx,
        )
        .unwrap();
        assert!(triggered
            .iter()
            .any(|e| matches!(e, DomainEvent::UserTaskCancelled { node_id, .. } if node_id == &review)));
        let cancelled_scopes: Vec<_> = triggered
            .iter()
            .filter_map(|e| match e {
                DomainEvent::ScopeCancelled { scope_node_id, .. } => Some(scope_node_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(cancelled_scopes, vec!["inner", "outer"]);

        let after = rehydrate(Some(with_local), &triggered);
        assert!(after.active_scopes.is_empty());
        assert_eq!(after.active_tokens, BTreeMap::from([(escalated, 1)]));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn call_activity_spawns_child_maps_io_and_propagates_error() {
        let start = id(NodeId::new, "start");
        let call = id(NodeId::new, "call-payment");
        let fallback = id(NodeId::new, "fallback");
        let end = id(NodeId::new, "end");
        let err_boundary = id(NodeId::new, "payment-error");

        let def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "parent"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: call.clone() }),
                (
                    call.clone(),
                    Node::CallActivity {
                        called_workflow: id(WorkflowType::new, "payment"),
                        called_version: Some(id(WorkflowVersion::new, "2")),
                        input_mappings: vec![VariableMapping {
                            target_variable: "charge".into(),
                            source_expr: FeelExpr::PathRef(vec!["amount".into()]),
                        }],
                        output_mappings: vec![VariableMapping {
                            target_variable: "receipt_id".into(),
                            source_expr: FeelExpr::PathRef(vec!["tx_id".into()]),
                        }],
                        next: end.clone(),
                    },
                ),
                (
                    fallback.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "manual-fallback"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                boundary_events: vec![(
                    call.clone(),
                    BoundaryEventDefinition {
                        id: err_boundary,
                        cancel_activity: true,
                        target: fallback.clone(),
                        trigger: BoundaryTrigger::Error {
                            error_ref: Some("DECLINED".into()),
                        },
                    },
                )],
                compilation_profile: CompilationProfile::Standard,
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let cfg = configuration(16);
        let init_vars = BTreeMap::from([("amount".into(), WorkflowValue::Integer(250))]);
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &init_vars,
            },
        )
        .unwrap();
        let child_id = started
            .iter()
            .find_map(|e| match e {
                DomainEvent::ChildWorkflowRequested {
                    child_instance_id,
                    input_variables,
                    ..
                } => {
                    assert_eq!(input_variables.get("charge"), Some(&WorkflowValue::Integer(250)));
                    Some(child_instance_id.clone())
                }
                _ => None,
            })
            .expect("call activity must request child workflow");
        let active = rehydrate(None, &started);
        assert!(active.active_child_workflows.contains_key(&call));

        // Happy path completion with output mapping
        let empty = BTreeMap::new();
        let ok_events = decide(
            &def,
            &active,
            &Command::CompleteCallActivity {
                node_id: call.clone(),
                child_instance_id: child_id.clone(),
                outputs: BTreeMap::from([("tx_id".into(), WorkflowValue::String("TX-99".into()))]),
                error_code: None,
                occurred_at_epoch_ms: 2,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &empty,
            },
        )
        .unwrap();
        let completed = rehydrate(Some(active.clone()), &ok_events);
        assert_eq!(completed.lifecycle, Lifecycle::Completed);
        assert_eq!(
            completed.variables.get("receipt_id"),
            Some(&WorkflowValue::String("TX-99".into()))
        );

        // Error propagation path into error boundary
        let err_events = decide(
            &def,
            &active,
            &Command::CompleteCallActivity {
                node_id: call,
                child_instance_id: child_id,
                outputs: BTreeMap::new(),
                error_code: Some("DECLINED".into()),
                occurred_at_epoch_ms: 3,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &empty,
            },
        )
        .unwrap();
        let errored = rehydrate(Some(active), &err_events);
        assert_eq!(errored.active_tokens, BTreeMap::from([(fallback, 1)]));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn standard_profile_supports_bounded_loops_and_unstructured_inclusive_join() {
        // 1. Bounded loop with XOR merge + back-edge
        let start = id(NodeId::new, "start");
        let merge = id(NodeId::new, "merge");
        let step = id(NodeId::new, "step");
        let check = id(NodeId::new, "check");
        let end = id(NodeId::new, "end");
        let loop_def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "loop-flow"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: merge.clone() }),
                (
                    merge.clone(),
                    Node::ExclusiveGateway {
                        transitions: vec![GuardedTransition {
                            target: step.clone(),
                            guard: None,
                            expression: None,
                            feel_expression: None,
                        }],
                        coverage: None,
                    },
                ),
                (
                    step.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "retryable"),
                        next: check.clone(),
                    },
                ),
                (
                    check,
                    Node::ExclusiveGateway {
                        transitions: vec![
                            GuardedTransition {
                                target: merge,
                                guard: Some(GuardExpression {
                                    variable: "done".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(false),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: end.clone(),
                                guard: None,
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                    },
                ),
                (end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                compilation_profile: CompilationProfile::Standard,
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let cfg = configuration(16);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let e1 = decide(
            &loop_def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            ctx,
        )
        .unwrap();
        let mut s = rehydrate(None, &e1);
        let e2 = decide(
            &loop_def,
            &s,
            &Command::CompleteServiceTask {
                node_id: step.clone(),
                outputs: BTreeMap::from([("done".into(), WorkflowValue::Boolean(false))]),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        s = rehydrate(Some(s), &e2);
        assert_eq!(s.active_tokens.get(&step), Some(&1));
        let e3 = decide(
            &loop_def,
            &s,
            &Command::CompleteServiceTask {
                node_id: step,
                outputs: BTreeMap::from([("done".into(), WorkflowValue::Boolean(true))]),
                occurred_at_epoch_ms: 3,
            },
            ctx,
        )
        .unwrap();
        s = rehydrate(Some(s), &e3);
        assert_eq!(s.lifecycle, Lifecycle::Completed);

        // 2. Unstructured Inclusive Join activated by deferred EvaluateInactiveJoins
        let s2_start = id(NodeId::new, "start");
        let split = id(NodeId::new, "or-split");
        let a = id(NodeId::new, "branch-a");
        let b = id(NodeId::new, "branch-b");
        let join = id(NodeId::new, "or-join");
        let s2_end = id(NodeId::new, "end");
        let or_def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "or-unstructured"),
            id(WorkflowVersion::new, "1"),
            s2_start.clone(),
            [
                (s2_start, Node::Start { next: split.clone() }),
                (
                    split,
                    Node::InclusiveSplit {
                        transitions: vec![
                            GuardedTransition {
                                target: a.clone(),
                                guard: Some(GuardExpression {
                                    variable: "a".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                            GuardedTransition {
                                target: b.clone(),
                                guard: Some(GuardExpression {
                                    variable: "b".into(),
                                    operator: ComparisonOperator::Equal,
                                    literal: WorkflowValue::Boolean(true),
                                }),
                                expression: None,
                                feel_expression: None,
                            },
                        ],
                        coverage: None,
                        join: None,
                    },
                ),
                (
                    a.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "ta"),
                        next: join.clone(),
                    },
                ),
                (
                    b.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "tb"),
                        next: join.clone(),
                    },
                ),
                (
                    join,
                    Node::InclusiveJoin {
                        split: None,
                        next: s2_end.clone(),
                    },
                ),
                (s2_end, Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                compilation_profile: CompilationProfile::Standard,
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let vars = BTreeMap::from([
            ("a".into(), WorkflowValue::Boolean(true)),
            ("b".into(), WorkflowValue::Boolean(true)),
        ]);
        let ev1 = decide(
            &or_def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &vars,
            },
        )
        .unwrap();
        let st1 = rehydrate(None, &ev1);
        // Complete branch A: branch B can still reach or-join, so join must NOT fire yet.
        let ev2 = decide(
            &or_def,
            &st1,
            &Command::CompleteServiceTask {
                node_id: a,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let st2 = rehydrate(Some(st1), &ev2);
        assert!(!matches!(st2.lifecycle, Lifecycle::Completed));
        // Complete branch B: no remaining active node can reach or-join -> deferred join fires!
        let ev3 = decide(
            &or_def,
            &st2,
            &Command::CompleteServiceTask {
                node_id: b,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 3,
            },
            ctx,
        )
        .unwrap();
        let st3 = rehydrate(Some(st2), &ev3);
        assert_eq!(st3.lifecycle, Lifecycle::Completed);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn lifecycle_suspend_resume_cancel_and_feel_evaluator() {
        let def = definition();
        let cfg = configuration(16);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            ctx,
        )
        .unwrap();
        let active = rehydrate(None, &started);
        let susp_ev = decide(
            &def,
            &active,
            &Command::SuspendWorkflow {
                reason: "maintenance".into(),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let suspended = rehydrate(Some(active), &susp_ev);
        assert_eq!(
            decide(
                &def,
                &suspended,
                &Command::CompleteServiceTask {
                    node_id: id(NodeId::new, "task"),
                    outputs: BTreeMap::new(),
                    occurred_at_epoch_ms: 3,
                },
                ctx,
            ),
            Err(DomainError::WorkflowSuspended)
        );
        let resume_ev = decide(
            &def,
            &suspended,
            &Command::ResumeWorkflow {
                occurred_at_epoch_ms: 4,
            },
            ctx,
        )
        .unwrap();
        let resumed = rehydrate(Some(suspended), &resume_ev);
        let cancel_ev = decide(
            &def,
            &resumed,
            &Command::CancelWorkflow {
                reason: "user-aborted".into(),
                occurred_at_epoch_ms: 5,
            },
            ctx,
        )
        .unwrap();
        let cancelled = rehydrate(Some(resumed), &cancel_ev);
        assert_eq!(cancelled.lifecycle, Lifecycle::Cancelled);
        assert_eq!(
            decide(
                &def,
                &cancelled,
                &Command::ResumeWorkflow {
                    occurred_at_epoch_ms: 6,
                },
                ctx,
            ),
            Err(DomainError::AlreadyCancelled)
        );

        // FEEL subset evaluation: nested map path, decimal arithmetic, `in`, and step limit.
        let vars = BTreeMap::from([(
            "order".into(),
            WorkflowValue::Map(BTreeMap::from([
                ("total".into(), WorkflowValue::decimal("1050.50".into()).unwrap()),
                ("tier".into(), WorkflowValue::String("VIP".into())),
            ])),
        )]);
        let expr = FeelExpr::Binary {
            operator: crate::FeelBinaryOperator::And,
            left: Box::new(FeelExpr::Binary {
                operator: crate::FeelBinaryOperator::Gt,
                left: Box::new(FeelExpr::PathRef(vec!["order".into(), "total".into()])),
                right: Box::new(FeelExpr::Literal(WorkflowValue::decimal("1000.00".into()).unwrap())),
            }),
            right: Box::new(FeelExpr::Binary {
                operator: crate::FeelBinaryOperator::In,
                left: Box::new(FeelExpr::PathRef(vec!["order".into(), "tier".into()])),
                right: Box::new(FeelExpr::List(vec![
                    FeelExpr::Literal(WorkflowValue::String("GOLD".into())),
                    FeelExpr::Literal(WorkflowValue::String("VIP".into())),
                ])),
            }),
        };
        assert_eq!(eval_feel_bool(&expr, &vars, 64), Ok(true));
        assert_eq!(
            eval_feel_bool(&expr, &vars, 2),
            Err(DomainError::ExpressionStepLimitExceeded)
        );
        assert_eq!(WorkflowValue::float(f64::NAN), Err(DomainError::NonFiniteFloat));
    }

    #[test]
    fn terminate_end_event_cancels_sibling_parallel_branches_and_completes() {
        let start = id(NodeId::new, "start");
        let split = id(NodeId::new, "split");
        let join = id(NodeId::new, "join");
        let fast = id(NodeId::new, "fast");
        let slow = id(NodeId::new, "slow");
        let term_end = id(NodeId::new, "term-end");
        let end = id(NodeId::new, "end");
        let def = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "terminate-test"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: split.clone() }),
                (
                    split.clone(),
                    Node::ParallelSplit {
                        targets: vec![fast.clone(), slow.clone()],
                        join: join.clone(),
                    },
                ),
                (
                    fast.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "fast"),
                        next: term_end.clone(),
                    },
                ),
                (
                    slow.clone(),
                    Node::UserTask {
                        task_type: id(TaskType::new, "slow"),
                        assignment_policy_ref: "ops".into(),
                        form_key: None,
                        result_variable: "slow_dec".into(),
                        next: join.clone(),
                    },
                ),
                (
                    term_end,
                    Node::TypedEnd {
                        kind: EndEventKind::Terminate,
                        code: None,
                        terminate_all: true,
                    },
                ),
                (join, Node::ParallelJoin { split, next: end.clone() }),
                (end, Node::End),
            ],
        )
        .unwrap();
        let cfg = configuration(32);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            ctx,
        )
        .unwrap();
        let state = rehydrate(None, &started);
        assert!(state.active_tokens.contains_key(&fast));
        assert!(state.active_tokens.contains_key(&slow));

        let completed = decide(
            &def,
            &state,
            &Command::CompleteServiceTask {
                node_id: fast,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        assert!(completed.iter().any(|e| matches!(
            e,
            DomainEvent::UserTaskCancelled { node_id, .. } if node_id == &slow
        )));
        assert!(matches!(
            completed.last(),
            Some(DomainEvent::WorkflowCompleted { .. })
        ));
        let final_state = rehydrate(Some(state), &completed);
        assert_eq!(final_state.lifecycle, Lifecycle::Completed);
        assert!(final_state.active_tokens.is_empty());
        assert!(final_state.pending_gateway_joins.is_empty());
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn event_based_gateway_disarms_losing_branch_and_advances_winner() {
        let start = id(NodeId::new, "start");
        let ebg = id(NodeId::new, "wait-choice");
        let msg_catch = id(NodeId::new, "catch-paid");
        let timer_catch = id(NodeId::new, "catch-timeout");
        let fulfill = id(NodeId::new, "fulfill");
        let expire = id(NodeId::new, "expire");
        let end = id(NodeId::new, "end");
        let def = WorkflowDefinition::new(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "ebg-test"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: ebg.clone() }),
                (
                    ebg,
                    Node::EventBasedGateway {
                        branches: vec![
                            EventBasedGatewayBranch {
                                catch_node_id: msg_catch.clone(),
                                trigger: BoundaryTrigger::Message {
                                    message_ref: "payment_received".into(),
                                },
                                target: fulfill.clone(),
                            },
                            EventBasedGatewayBranch {
                                catch_node_id: timer_catch.clone(),
                                trigger: BoundaryTrigger::Timer {
                                    kind: BoundaryTimerKind::Duration,
                                    expression: "PT1H".into(),
                                },
                                target: expire.clone(),
                            },
                        ],
                    },
                ),
                (
                    fulfill.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "fulfill"),
                        next: end.clone(),
                    },
                ),
                (
                    expire,
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "expire"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
        )
        .unwrap();
        let cfg = configuration(32);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 10,
            },
            ctx,
        )
        .unwrap();
        let state = rehydrate(None, &started);
        assert!(state.active_boundary_subscriptions.contains_key(&msg_catch));
        assert!(
            state
                .active_boundary_subscriptions
                .contains_key(&timer_catch)
        );

        let triggered = decide(
            &def,
            &state,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: msg_catch,
                occurred_at_epoch_ms: 20,
            },
            ctx,
        )
        .unwrap();
        let after = rehydrate(Some(state), &triggered);
        assert!(after.active_boundary_subscriptions.is_empty());
        assert!(after.active_tokens.contains_key(&fulfill));
        assert_eq!(
            decide(
                &def,
                &after,
                &Command::TriggerBoundaryEvent {
                    boundary_event_id: timer_catch,
                    occurred_at_epoch_ms: 30,
                },
                ctx,
            ),
            Err(DomainError::BoundaryEventNotArmed(id(
                NodeId::new,
                "catch-timeout"
            )))
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn event_subprocess_and_conditional_catch_react_deterministically() {
        let start = id(NodeId::new, "start");
        let wait_cond = id(NodeId::new, "wait-cond");
        let manual = id(NodeId::new, "manual-step");
        let work = id(NodeId::new, "work");
        let end = id(NodeId::new, "end");
        let ev_sub = id(NodeId::new, "cancel-handler");
        let ev_start = id(NodeId::new, "ev-start");
        let ev_task = id(NodeId::new, "ev-cleanup");
        let ev_end = id(NodeId::new, "ev-end");
        let child_meta = |owner: NodeId| NodeExecutionMetadata {
            owner_scope_id: Some(owner),
            ..NodeExecutionMetadata::default()
        };
        let cond_expr = FeelExpr::Binary {
            operator: crate::FeelBinaryOperator::Eq,
            left: Box::new(FeelExpr::PathRef(vec!["ready".into()])),
            right: Box::new(FeelExpr::Literal(WorkflowValue::Boolean(true))),
        };
        let def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "event-sub-cond"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: wait_cond.clone(),
                    },
                ),
                (
                    wait_cond.clone(),
                    Node::IntermediateCatchEvent {
                        trigger: BoundaryTrigger::Conditional {
                            expression: "ready = true".into(),
                        },
                        next: manual.clone(),
                    },
                ),
                (manual, Node::ManualTask { next: work.clone() }),
                (
                    work.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "work"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
                (
                    ev_sub.clone(),
                    Node::EventSubProcess {
                        start: ev_start.clone(),
                        end: ev_end.clone(),
                        interrupt_parent_scope: true,
                        trigger: BoundaryTrigger::Signal {
                            signal_ref: "emergency_stop".into(),
                        },
                    },
                ),
                (
                    ev_start.clone(),
                    Node::Start {
                        next: ev_task.clone(),
                    },
                ),
                (
                    ev_task.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "cleanup"),
                        next: ev_end.clone(),
                    },
                ),
                (ev_end.clone(), Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                node_metadata: vec![
                    (ev_start, child_meta(ev_sub.clone())),
                    (ev_task.clone(), child_meta(ev_sub.clone())),
                    (ev_end, child_meta(ev_sub.clone())),
                ],
                conditional_triggers: BTreeMap::from([(wait_cond.clone(), cond_expr)]),
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let cfg = configuration(32);
        let init = BTreeMap::from([("ready".into(), WorkflowValue::Boolean(false))]);
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &init,
            },
        )
        .unwrap();
        let state = rehydrate(None, &started);
        assert!(state.active_boundary_subscriptions.contains_key(&wait_cond));
        assert!(state.active_boundary_subscriptions.contains_key(&ev_sub));

        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let var_ev = decide(
            &def,
            &state,
            &Command::SetVariables {
                scope_instance_id: None,
                variables: BTreeMap::from([("ready".into(), WorkflowValue::Boolean(true))]),
                local: false,
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let state = rehydrate(Some(state), &var_ev);
        assert!(!state.active_boundary_subscriptions.contains_key(&wait_cond));
        assert!(state.active_tokens.contains_key(&work));

        let trig_ev = decide(
            &def,
            &state,
            &Command::TriggerBoundaryEvent {
                boundary_event_id: ev_sub,
                occurred_at_epoch_ms: 3,
            },
            ctx,
        )
        .unwrap();
        let state = rehydrate(Some(state), &trig_ev);
        assert!(!state.active_tokens.contains_key(&work));
        assert!(state.active_tokens.contains_key(&ev_task));

        let done_ev = decide(
            &def,
            &state,
            &Command::CompleteServiceTask {
                node_id: ev_task,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 4,
            },
            ctx,
        )
        .unwrap();
        let final_state = rehydrate(Some(state), &done_ev);
        assert_eq!(final_state.lifecycle, Lifecycle::Completed);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn dmn_collect_multi_instance_aggregation_and_lifecycle_listeners_work() {
        let start = id(NodeId::new, "start");
        let decide_node = id(NodeId::new, "score-table");
        let mi_node = id(NodeId::new, "review-items");
        let end = id(NodeId::new, "end");
        let table = DecisionTable {
            id: "risk-points".into(),
            hit_policy: HitPolicy::Collect(CollectOperator::Sum),
            inputs: vec![DecisionInput {
                name: "tier".into(),
                value_type: WorkflowValueType::String,
            }],
            outputs: vec![DecisionOutput {
                name: "score".into(),
                value_type: WorkflowValueType::Integer,
            }],
            rules: vec![
                DecisionRule {
                    id: "r1".into(),
                    input_tests: vec![UnaryTest::Any],
                    output_values: vec![WorkflowValue::Integer(10)],
                },
                DecisionRule {
                    id: "r2".into(),
                    input_tests: vec![UnaryTest::Equal(WorkflowValue::String("GOLD".into()))],
                    output_values: vec![WorkflowValue::Integer(25)],
                },
            ],
        };
        let def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "collect-agg-listener"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (
                    start,
                    Node::Start {
                        next: decide_node.clone(),
                    },
                ),
                (
                    decide_node,
                    Node::DecisionTask {
                        decision_table_id: "risk-points".into(),
                        next: mi_node.clone(),
                    },
                ),
                (
                    mi_node.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "review-item"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
            ],
            [table],
            WorkflowExecutionContracts {
                node_metadata: vec![(
                    mi_node.clone(),
                    NodeExecutionMetadata {
                        multi_instance: Some(MultiInstanceDefinition {
                            mode: MultiInstanceMode::Parallel,
                            collection_expression: None,
                            item_variable: None,
                            cardinality_expression: Some("2".into()),
                            max_parallelism: Some(2),
                            completion_condition: None,
                            completion_feel_expression: None,
                            aggregations: vec![VariableAggregation {
                                target_variable: "approvals".into(),
                                source_variable: Some("verdict".into()),
                                fields: Vec::new(),
                            }],
                        }),
                        listeners: vec![
                            LifecycleListener {
                                event: ListenerEvent::NodeStart,
                                implementation_ref: "audit-start".into(),
                                implementation_version: "1".into(),
                            },
                            LifecycleListener {
                                event: ListenerEvent::NodeEnd,
                                implementation_ref: "audit-end".into(),
                                implementation_version: "1".into(),
                            },
                        ],
                        ..NodeExecutionMetadata::default()
                    },
                )],
                process_listeners: vec![
                    LifecycleListener {
                        event: ListenerEvent::ProcessStart,
                        implementation_ref: "proc-start".into(),
                        implementation_version: "1".into(),
                    },
                    LifecycleListener {
                        event: ListenerEvent::ProcessEnd,
                        implementation_ref: "proc-end".into(),
                        implementation_version: "1".into(),
                    },
                ],
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let cfg = configuration(32);
        let init = BTreeMap::from([("tier".into(), WorkflowValue::String("GOLD".into()))]);
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            DecisionContext {
                configuration: &cfg,
                variables: &init,
            },
        )
        .unwrap();
        assert!(started.iter().any(|e| matches!(
            e,
            DomainEvent::LifecycleListenerTriggered {
                node_id: None,
                event_kind: ListenerEvent::ProcessStart,
                listener_ref,
                ..
            } if listener_ref == "proc-start"
        )));
        assert!(started.iter().any(|e| matches!(
            e,
            DomainEvent::LifecycleListenerTriggered {
                node_id: Some(n),
                event_kind: ListenerEvent::NodeStart,
                listener_ref,
                ..
            } if n == &mi_node && listener_ref == "audit-start"
        )));
        let state = rehydrate(None, &started);
        assert_eq!(state.variables.get("score"), Some(&WorkflowValue::Integer(35)));

        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let ev0 = decide(
            &def,
            &state,
            &Command::CompleteMultiInstanceIteration {
                node_id: mi_node.clone(),
                iteration: 0,
                outputs: BTreeMap::from([(
                    "verdict".into(),
                    WorkflowValue::String("approved".into()),
                )]),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let state = rehydrate(Some(state), &ev0);
        let ev1 = decide(
            &def,
            &state,
            &Command::CompleteMultiInstanceIteration {
                node_id: mi_node.clone(),
                iteration: 1,
                outputs: BTreeMap::from([(
                    "verdict".into(),
                    WorkflowValue::String("approved-with-note".into()),
                )]),
                occurred_at_epoch_ms: 3,
            },
            ctx,
        )
        .unwrap();
        assert!(ev1.iter().any(|e| matches!(
            e,
            DomainEvent::LifecycleListenerTriggered {
                node_id: Some(n),
                event_kind: ListenerEvent::NodeEnd,
                listener_ref,
                ..
            } if n == &mi_node && listener_ref == "audit-end"
        )));
        assert!(ev1.iter().any(|e| matches!(
            e,
            DomainEvent::LifecycleListenerTriggered {
                node_id: None,
                event_kind: ListenerEvent::ProcessEnd,
                listener_ref,
                ..
            } if listener_ref == "proc-end"
        )));
        let final_state = rehydrate(Some(state), &ev1);
        assert_eq!(final_state.lifecycle, Lifecycle::Completed);
        assert_eq!(
            final_state.variables.get("approvals"),
            Some(&WorkflowValue::List(vec![
                WorkflowValue::String("approved".into()),
                WorkflowValue::String("approved-with-note".into()),
            ]))
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn intermediate_throw_signal_delivers_locally_and_escalation_propagates() {
        let start = id(NodeId::new, "start");
        let sub = id(NodeId::new, "sub");
        let sub_start = id(NodeId::new, "sub-start");
        let throw_esc = id(NodeId::new, "throw-esc");
        let throw_sig = id(NodeId::new, "throw-sig");
        let sub_end = id(NodeId::new, "sub-end");
        let esc_boundary = id(NodeId::new, "esc-bound");
        let esc_task = id(NodeId::new, "esc-task");
        let end = id(NodeId::new, "end");
        let sig_sub = id(NodeId::new, "sig-handler");
        let sig_start = id(NodeId::new, "sig-start");
        let sig_end = id(NodeId::new, "sig-end");
        let child_meta = |owner: NodeId| NodeExecutionMetadata {
            owner_scope_id: Some(owner),
            ..NodeExecutionMetadata::default()
        };
        let def = WorkflowDefinition::new_with_execution_contracts(
            id(TenantId::new, "tenant-a"),
            id(WorkflowType::new, "throw-esc-sig"),
            id(WorkflowVersion::new, "1"),
            start.clone(),
            [
                (start, Node::Start { next: sub.clone() }),
                (
                    sub.clone(),
                    Node::SubProcess {
                        start: sub_start.clone(),
                        end: sub_end.clone(),
                        next: end.clone(),
                    },
                ),
                (
                    sub_start.clone(),
                    Node::Start {
                        next: throw_esc.clone(),
                    },
                ),
                (
                    throw_esc.clone(),
                    Node::IntermediateThrowEvent {
                        trigger: ThrowEventTrigger::Escalation {
                            escalation_ref: "SLA_WARN".into(),
                        },
                        next: throw_sig.clone(),
                    },
                ),
                (
                    throw_sig.clone(),
                    Node::IntermediateThrowEvent {
                        trigger: ThrowEventTrigger::Signal {
                            signal_ref: "NOTIFY_AUDIT".into(),
                        },
                        next: sub_end.clone(),
                    },
                ),
                (sub_end.clone(), Node::End),
                (
                    esc_task.clone(),
                    Node::ServiceTask {
                        task_type: id(TaskType::new, "notify-manager"),
                        next: end.clone(),
                    },
                ),
                (end, Node::End),
                (
                    sig_sub.clone(),
                    Node::EventSubProcess {
                        start: sig_start.clone(),
                        end: sig_end.clone(),
                        interrupt_parent_scope: false,
                        trigger: BoundaryTrigger::Signal {
                            signal_ref: "NOTIFY_AUDIT".into(),
                        },
                    },
                ),
                (
                    sig_start.clone(),
                    Node::Start {
                        next: sig_end.clone(),
                    },
                ),
                (sig_end.clone(), Node::End),
            ],
            std::iter::empty(),
            WorkflowExecutionContracts {
                boundary_events: vec![(
                    sub.clone(),
                    BoundaryEventDefinition {
                        id: esc_boundary,
                        cancel_activity: false,
                        target: esc_task.clone(),
                        trigger: BoundaryTrigger::Escalation {
                            escalation_ref: Some("SLA_WARN".into()),
                        },
                    },
                )],
                node_metadata: vec![
                    (sub_start, child_meta(sub.clone())),
                    (throw_esc, child_meta(sub.clone())),
                    (throw_sig, child_meta(sub.clone())),
                    (sub_end, child_meta(sub)),
                    (sig_start, child_meta(sig_sub.clone())),
                    (sig_end, child_meta(sig_sub)),
                ],
                ..WorkflowExecutionContracts::default()
            },
        )
        .unwrap();
        let cfg = configuration(64);
        let empty = BTreeMap::new();
        let ctx = DecisionContext {
            configuration: &cfg,
            variables: &empty,
        };
        let started = decide(
            &def,
            &InstanceState::default(),
            &Command::StartWorkflow {
                tenant_id: id(TenantId::new, "tenant-a"),
                occurred_at_epoch_ms: 1,
            },
            ctx,
        )
        .unwrap();
        assert!(started.iter().any(|e| matches!(
            e,
            DomainEvent::EscalationPropagated { escalation_code, .. } if escalation_code == "SLA_WARN"
        )));
        assert!(started.iter().any(|e| matches!(
            e,
            DomainEvent::SignalBroadcasted { signal_ref, .. } if signal_ref == "NOTIFY_AUDIT"
        )));
        let state = rehydrate(None, &started);
        // Non-interrupting escalation spawned `esc_task` while main flow & non-interrupting signal event-sub completed.
        assert!(state.active_tokens.contains_key(&esc_task));
        let done = decide(
            &def,
            &state,
            &Command::CompleteServiceTask {
                node_id: esc_task,
                outputs: BTreeMap::new(),
                occurred_at_epoch_ms: 2,
            },
            ctx,
        )
        .unwrap();
        let final_state = rehydrate(Some(state), &done);
        assert_eq!(final_state.lifecycle, Lifecycle::Completed);
    }
}
