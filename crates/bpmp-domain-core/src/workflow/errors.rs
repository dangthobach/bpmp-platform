use thiserror::Error;

use crate::{CaseId, CaseModelId, InstanceId, NodeId, PlanItemId, ScopeInstanceId, SentryId, TenantId};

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
    #[error("cancel end event {origin} is only valid inside a BPMN transaction subprocess")]
    CancelEventOutsideTransaction { origin: NodeId },
    #[error("transaction {transaction} has no attached cancel boundary event")]
    UnhandledTransactionCancel { transaction: NodeId },
    #[error("ad-hoc subprocess {0} is not active")]
    AdHocSubProcessNotActive(NodeId),
    #[error("activity {activity} does not belong to ad-hoc subprocess {ad_hoc}")]
    AdHocActivityNotInSubProcess { ad_hoc: NodeId, activity: NodeId },
    #[error("sequential ad-hoc subprocess {0} already has an active activity")]
    AdHocSequentialActivityInProgress(NodeId),
    #[error("ad-hoc subprocess {0} cannot complete while activities remain active")]
    AdHocActivitiesStillActive(NodeId),
    #[error("node {0} cannot declare both multi-instance and standard loop characteristics")]
    ConflictingLoopCharacteristics(NodeId),
    #[error("process instance migration failed validation: {0}")]
    MigrationValidationFailed(String),
}

