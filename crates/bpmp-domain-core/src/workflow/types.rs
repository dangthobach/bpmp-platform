use std::collections::{BTreeMap, BTreeSet};

use crate::agenda::ScopedVariableView;
use crate::feel::{FeelExpr, VariableMapping};
use crate::{
    CaseId, CaseModelId, InstanceId, NodeId, PlanItemId, ProjectId, ResolvedConfigSnapshot,
    ScopeInstanceId, SentryId, TaskType, TenantId, WorkflowType, WorkflowVersion,
};

use super::errors::DomainError;
use super::incident::IncidentKind;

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
    Transaction {
        start: NodeId,
        end: NodeId,
        next: NodeId,
    },
    AdHocSubProcess {
        activities: Vec<NodeId>,
        next: NodeId,
        ordering: AdHocOrdering,
        cancel_remaining_instances: bool,
        completion_condition: Option<FeelExpr>,
        completion_condition_text: Option<String>,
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
pub enum AdHocOrdering {
    #[default]
    Parallel,
    Sequential,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct StandardLoopDefinition {
    pub loop_condition: Option<FeelExpr>,
    pub loop_condition_text: Option<String>,
    pub test_before: bool,
    pub loop_maximum: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum EndEventKind {
    #[default]
    None,
    Terminate,
    Error,
    Escalation,
    Compensation,
    Cancel,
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
    pub project_id: Option<ProjectId>,
    pub workflow_type: WorkflowType,
    pub workflow_version: WorkflowVersion,
    pub start_node: NodeId,
    pub(super) compilation_profile: CompilationProfile,
    pub(super) nodes: BTreeMap<NodeId, Node>,
    pub(super) decision_tables: BTreeMap<String, DecisionTable>,
    pub(super) boundary_events: BTreeMap<NodeId, Vec<BoundaryEventDefinition>>,
    pub(super) node_metadata: BTreeMap<NodeId, NodeExecutionMetadata>,
    pub(super) properties: Vec<ExtensionProperty>,
    pub(super) case_models: BTreeMap<CaseModelId, CaseDefinition>,
    pub(super) process_listeners: Vec<LifecycleListener>,
    pub(super) conditional_triggers: BTreeMap<NodeId, FeelExpr>,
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
    Any,
    Priority,
    RuleOrder,
    OutputOrder,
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
    Cancel,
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
    pub standard_loop: Option<StandardLoopDefinition>,
    pub compensation_handler_id: Option<NodeId>,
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
    pub iteration_scopes: BTreeMap<u32, ScopeInstanceId>,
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
    pub iteration: Option<u32>,
    pub retained_for_compensation: bool,
    pub completed_activities: Vec<NodeId>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActiveAdHocSubProcess {
    pub scope_instance_id: ScopeInstanceId,
    pub active_activities: BTreeSet<NodeId>,
    pub completed_activities: BTreeSet<NodeId>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ProcessMigrationPlan {
    pub target_workflow_version: WorkflowVersion,
    pub activity_mappings: BTreeMap<NodeId, NodeId>,
    pub additional_variables: BTreeMap<String, WorkflowValue>,
    pub update_boundary_subscriptions: bool,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MigrationValidationIssue {
    pub code: String,
    pub node_id: Option<NodeId>,
    pub detail: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MigrationValidationReport {
    pub valid: bool,
    pub issues: Vec<MigrationValidationIssue>,
    pub resolved_mappings: BTreeMap<NodeId, NodeId>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MigratedBoundarySubscription {
    pub boundary_event_id: NodeId,
    pub attached_node_id: NodeId,
    pub target_node_id: NodeId,
    pub cancel_activity: bool,
    pub trigger: BoundaryTrigger,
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
    ActivateAdHocActivity {
        ad_hoc_node_id: NodeId,
        activity_node_id: NodeId,
        input_variables: BTreeMap<String, WorkflowValue>,
        occurred_at_epoch_ms: u64,
    },
    CompleteAdHocSubProcess {
        ad_hoc_node_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    MigrateProcessInstance {
        plan: ProcessMigrationPlan,
        occurred_at_epoch_ms: u64,
    },
    ModifyWorkflowInstance {
        cancel_node_ids: Vec<NodeId>,
        activate_node_ids: Vec<NodeId>,
        variables: BTreeMap<String, WorkflowValue>,
        reason: String,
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
    ProcessInstanceMigrated {
        from_workflow_version: WorkflowVersion,
        to_workflow_version: WorkflowVersion,
        applied_mappings: BTreeMap<NodeId, NodeId>,
        additional_variables: BTreeMap<String, WorkflowValue>,
        disarmed_boundary_event_ids: Vec<NodeId>,
        armed_boundary_events: Vec<MigratedBoundarySubscription>,
        occurred_at_epoch_ms: u64,
    },
    TransactionCancelled {
        transaction_node_id: NodeId,
        scope_instance_id: ScopeInstanceId,
        compensated_activity_ids: Vec<NodeId>,
        handled_by_boundary_event_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    AdHocSubProcessEntered {
        node_id: NodeId,
        scope_instance_id: ScopeInstanceId,
        occurred_at_epoch_ms: u64,
    },
    AdHocActivityActivated {
        ad_hoc_node_id: NodeId,
        scope_instance_id: ScopeInstanceId,
        activity_node_id: NodeId,
        occurred_at_epoch_ms: u64,
    },
    AdHocSubProcessCompleted {
        ad_hoc_node_id: NodeId,
        scope_instance_id: ScopeInstanceId,
        cancelled_activity_ids: Vec<NodeId>,
        occurred_at_epoch_ms: u64,
    },
    WorkflowInstanceModified {
        cancelled_node_ids: Vec<NodeId>,
        activated_node_ids: Vec<NodeId>,
        variables: BTreeMap<String, WorkflowValue>,
        reason: String,
        occurred_at_epoch_ms: u64,
    },
    IncidentRaised {
        incident_id: String,
        node_id: NodeId,
        kind: IncidentKind,
        message: String,
        occurred_at_epoch_ms: u64,
    },
    IncidentResolved {
        incident_id: String,
        resolved_by: String,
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
    pub project_id: Option<ProjectId>,
    pub current_workflow_version: Option<WorkflowVersion>,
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
    pub active_ad_hoc_subprocesses: BTreeMap<NodeId, ActiveAdHocSubProcess>,
}

impl InstanceState {
    /// Returns a zero-allocation scoped variable view for a given execution scope.
    #[must_use]
    pub const fn scoped_variable_view<'a>(
        &'a self,
        scope_id: Option<&'a ScopeInstanceId>,
    ) -> ScopedVariableView<'a> {
        ScopedVariableView::new(&self.variables, &self.active_scopes, scope_id)
    }

    /// Materializes effective variables for a given execution scope (shadowing root).
    #[must_use]
    pub fn resolve_scoped_variables(
        &self,
        scope_id: Option<&ScopeInstanceId>,
    ) -> BTreeMap<String, WorkflowValue> {
        self.scoped_variable_view(scope_id).flatten()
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
            project_id: None,
            current_workflow_version: None,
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
            active_ad_hoc_subprocesses: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DecisionContext<'a> {
    pub configuration: &'a ResolvedConfigSnapshot,
    pub variables: &'a BTreeMap<String, WorkflowValue>,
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
    pub(super) const fn matches(self, value: &WorkflowValue) -> bool {
        matches!(
            (self, value),
            (Self::Boolean, WorkflowValue::Boolean(_))
                | (Self::Integer, WorkflowValue::Integer(_))
                | (Self::String, WorkflowValue::String(_))
        )
    }

    pub(super) const fn type_name(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::String => "string",
        }
    }
}

