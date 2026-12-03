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
    AgendaOperation, ExecutionAgenda, ScopedVariableView, has_reachable_active_work_for_join,
    write_scoped_variable,
};
pub use configuration::{
    BoundaryRuntimePolicy, ConfigError, ConfigurationScope, DEFAULT_MAX_EXPRESSION_EVAL_STEPS,
    DEFAULT_MAX_LOOP_ITERATIONS, EnginePolicy, EngineWorkerPolicy, LocalWasmPolicy,
    RemoteWorkerPolicy, ResolvedConfigSnapshot, RetryPolicy, ScopeKind,
};
pub use feel::{
    FeelBinaryOperator, FeelExpr, FeelUnaryOperator, VariableLookup, VariableMapping,
    compare_values, eval_feel, eval_feel_bool, parse_decimal,
};
pub use identifiers::{
    ActorId, CaseId, CaseModelId, CommandId, ConfigId, ConfigVersion, CorrelationId,
    IdempotencyKey, IdentifierError, InstanceId, KeyScope, NodeId, PlanItemId, PolicyVersion,
    ScopeInstanceId, SentryId, TaskType, TenantId, WorkflowType, WorkflowVersion,
};
pub use workflow::{
    ActiveBoundarySubscription, ActiveCase, ActiveChildWorkflow, ActiveExecutionScope,
    ActiveMultiInstance, BooleanExpression, BoundaryEventDefinition, BoundaryTimerKind,
    BoundaryTrigger, CaseDefinition, CaseLifecycle, CaseMilestoneDefinition, CasePlanItemKind,
    CasePlanItemState, CasePlanItemStatus, CaseSentryDefinition, CaseStageDefinition, Command,
    ComparisonOperator, CompilationProfile, DecisionContext, DecisionInput, DecisionOutput,
    DecisionRule, DecisionTable, DomainError, DomainEvent, ExtensionProperty,
    ExtensionPropertyValue, GatewayCoverage, GatewayCoverageDomain, GuardExpression,
    GuardedTransition, HitPolicy, InstanceState, IntegerInterval, Lifecycle,
    MultiInstanceDefinition, MultiInstanceMode, Node, NodeExecutionMetadata, OrderedFloat,
    PendingGatewayJoin, UnaryTest, WorkflowDefinition, WorkflowExecutionContracts, WorkflowValue,
    WorkflowValueType, decide, evolve, rehydrate,
};
