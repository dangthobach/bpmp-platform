//! Pure deterministic workflow domain.
//!
//! This crate intentionally has no I/O, async runtime, clock, randomness, or
//! environment access. Adapters must validate and inject every external value.

mod agenda;
mod configuration;
mod feel;
mod identifiers;
mod workflow;

pub use agenda::{
    AgendaOperation, ExecutionAgenda, MultiInstanceCountersView, OverlayVariableView,
    ScopedVariableView, has_reachable_active_work_for_join, write_scoped_variable,
};
pub use configuration::{
    BoundaryRuntimePolicy, ConfigError, ConfigurationScope, DEFAULT_HISTORY_LEVEL,
    DEFAULT_MAX_EXPRESSION_EVAL_STEPS, DEFAULT_MAX_LOOP_ITERATIONS,
    DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS, EnginePolicy, EngineWorkerPolicy, HistoryLevel,
    LocalWasmPolicy, RemoteWorkerPolicy, ResolvedConfigSnapshot, RetryPolicy, ScopeKind,
};
pub use feel::{
    FeelBinaryOperator, FeelExpr, FeelUnaryOperator, VariableLookup, VariableMapping,
    compare_values, eval_feel, eval_feel_bool, parse_decimal,
};
pub use identifiers::{
    ActorId, CaseId, CaseModelId, CommandId, ConfigId, ConfigVersion, CorrelationId,
    IdempotencyKey, IdentifierError, InstanceId, KeyScope, NodeId, PlanItemId, PolicyVersion,
    ProjectId, ScopeInstanceId, SentryId, TaskType, TenantId, WorkflowType, WorkflowVersion,
};
pub use workflow::{
    ActiveAdHocSubProcess, ActiveBoundarySubscription, ActiveCase, ActiveChildWorkflow,
    ActiveExecutionScope, ActiveMultiInstance, AdHocOrdering, BooleanExpression,
    BoundaryEventDefinition, BoundaryTimerKind, BoundaryTrigger, BufferedCorrelationMessage,
    CaseDefinition, CaseLifecycle, CaseMilestoneDefinition, CasePlanItemKind, CasePlanItemState,
    CasePlanItemStatus, CaseSentryDefinition, CaseStageDefinition, CollectOperator, Command,
    ComparisonOperator, CompilationProfile, CorrelateMessageInput, CorrelationOutcome,
    DecisionContext, DecisionInput,
    DecisionOutput, DecisionRule, DecisionTable, DomainError, DomainEvent, EndEventKind,
    EventBasedGatewayBranch, ExtensionProperty, ExtensionPropertyValue, GatewayCoverage,
    GatewayCoverageDomain, GuardExpression, GuardedTransition, HitPolicy, IncidentKind,
    IncidentRecord, IncidentStatus, InstanceState, IntegerInterval, Lifecycle, LifecycleListener,
    ListenerEvent, MessageCorrelationRouter, MessageCorrelationSubscription,
    MigratedBoundarySubscription, MigrationValidationIssue,
    MigrationValidationReport, MultiInstanceDefinition, MultiInstanceMode, Node,
    NodeExecutionMetadata, OrderedFloat, PendingGatewayJoin, ProcessMigrationPlan,
    StandardLoopDefinition, ThrowEventTrigger, UnaryTest, VariableAggregation, WorkflowDefinition,
    WorkflowExecutionContracts, WorkflowValue, WorkflowValueType, decide, decide_migration, evolve,
    rehydrate, validate_migration_plan,
};
