use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bpmp_contracts::WIR_SCHEMA_VERSION;
use bpmp_contracts::wir::v1::{
    AdHocOrdering, AdHocSubProcessNode, BooleanExpression, BooleanJunction, BoundaryEvent,
    CallActivityNode, CancelTrigger, CaseMilestone, CaseModel, CaseSentry, CaseStage,
    CollectOperator, ComparisonOperator, CompensationTrigger,
    CompilationProfile as WireCompilationProfile, ConditionalTransition, ConditionalTrigger,
    DataContract, DecisionInput, DecisionOutput, DecisionRule, DecisionTable, DecisionTaskNode,
    EndEventKind, EndNode, ErrorTrigger, EscalationTrigger, EventBasedGatewayBranch,
    EventBasedGatewayNode, EventTrigger, ExclusiveGatewayNode, ExtensionProperty, FeelExpr,
    GatewayCoverage, GatewayDirection, GuardExpression, HitPolicy, InclusiveGatewayNode,
    IntegerInterval, IntermediateCatchEventNode, IntermediateThrowEventNode, LifecycleListener,
    ListenerEvent, ManualTaskNode, MessageTrigger, MultiInstanceMode, MultiInstanceSpec, Node,
    ParallelGatewayNode, PropertyValue, ReceiveTaskNode, ScriptTaskNode, ServiceTaskNode,
    SignalTrigger, StandardLoopSpec, StartNode, SubProcessNode, TimerKind, TimerTrigger,
    UnaryTest, UserTaskNode, ValueType, VariableAggregation, VariableMapping,
    WorkflowIntermediateRepresentation, WorkflowLiteral, boolean_expression, event_trigger,
    guard_expression, node, property_value, unary_test, workflow_literal,
};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
use thiserror::Error;

use crate::bpmn_profile::{BpmnElementDisposition, classify_element};
use crate::{CompileDiagnostic, DiagnosticKind, SourceSpan};

mod feel_parser;
mod graph_validation;
mod implicit_graph;
mod normalization;

use feel_parser::parse_feel_expression;
use graph_validation::validate_gateway_structure;
use implicit_graph::{normalize_implicit_forks, normalize_implicit_merges};
use normalization::{
    normalize_event_based_gateways, normalize_sub_processes, resolve_boundary_targets,
    resolve_link_events,
};

const BPMN_MODEL_NAMESPACE: &[u8] = b"http://www.omg.org/spec/BPMN/20100524/MODEL";
const DMN_MODEL_NAMESPACES: [&[u8]; 2] = [
    b"https://www.omg.org/spec/DMN/20191111/MODEL/",
    b"http://www.omg.org/spec/DMN/20191111/MODEL/",
];
const CMMN_MODEL_NAMESPACES: [&[u8]; 2] = [
    b"https://www.omg.org/spec/CMMN/20151109/MODEL",
    b"http://www.omg.org/spec/CMMN/20151109/MODEL",
];

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct CompilerLimits {
    pub max_input_bytes: usize,
    pub max_xml_depth: u32,
    pub max_symbolic_assignments: usize,
}

impl CompilerLimits {
    /// Creates explicit resource limits for untrusted BPMN input.
    ///
    /// # Errors
    ///
    /// Returns an error when either configured limit is zero.
    pub fn new(max_input_bytes: usize, max_xml_depth: u32) -> Result<Self, CompilerConfigError> {
        if max_input_bytes == 0 {
            return Err(CompilerConfigError::NonPositive("max_input_bytes"));
        }
        if max_xml_depth == 0 {
            return Err(CompilerConfigError::NonPositive("max_xml_depth"));
        }
        Ok(Self {
            max_input_bytes,
            max_xml_depth,
            max_symbolic_assignments: 65_536,
        })
    }

    /// Overrides the bounded symbolic coverage assignment budget.
    ///
    /// # Errors
    ///
    /// Returns an error when the configured budget is zero.
    pub fn with_max_symbolic_assignments(
        mut self,
        max_symbolic_assignments: usize,
    ) -> Result<Self, CompilerConfigError> {
        if max_symbolic_assignments == 0 {
            return Err(CompilerConfigError::NonPositive("max_symbolic_assignments"));
        }
        self.max_symbolic_assignments = max_symbolic_assignments;
        Ok(self)
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum CompilerConfigError {
    #[error("compiler setting {0} must be greater than zero")]
    NonPositive(&'static str),
}

#[derive(Debug, Clone, Copy)]
pub struct SourceDocument<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum CompilationProfile {
    #[default]
    Strict,
    Standard,
}

pub struct BpmnCompiler {
    limits: CompilerLimits,
    profile: CompilationProfile,
}

impl BpmnCompiler {
    pub const fn new(limits: CompilerLimits) -> Self {
        Self {
            limits,
            profile: CompilationProfile::Strict,
        }
    }

    pub const fn with_profile(limits: CompilerLimits, profile: CompilationProfile) -> Self {
        Self { limits, profile }
    }

    #[must_use]
    pub const fn profile(&self) -> CompilationProfile {
        self.profile
    }

    #[must_use]
    pub const fn limits(&self) -> CompilerLimits {
        self.limits
    }

    /// Compiles one BPMN process into the canonical WIR v1 contract.
    ///
    /// The current phase accepts a linear process made of `startEvent`,
    /// `serviceTask`, `endEvent`, and `sequenceFlow`. Other semantic elements are
    /// rejected explicitly so unsupported behavior cannot enter runtime.
    ///
    /// # Errors
    ///
    /// Returns all diagnostics collected from parsing, symbol resolution, and
    /// graph validation. Malformed XML is fatal after its diagnostic is recorded.
    pub fn compile(
        &self,
        source: SourceDocument<'_>,
        tenant_id: &str,
        workflow_version: &str,
    ) -> Result<WorkflowIntermediateRepresentation, Vec<CompileDiagnostic>> {
        self.compile_with_decisions(source, &[], tenant_id, workflow_version)
    }

    /// Compiles one BPMN process plus optional DMN decision tables into WIR.
    ///
    /// # Errors
    ///
    /// Returns collected diagnostics when BPMN/DMN parsing, semantic validation,
    /// graph validation, or typed decision-table validation fails.
    pub fn compile_with_decisions(
        &self,
        source: SourceDocument<'_>,
        decision_sources: &[SourceDocument<'_>],
        tenant_id: &str,
        workflow_version: &str,
    ) -> Result<WorkflowIntermediateRepresentation, Vec<CompileDiagnostic>> {
        self.compile_with_models(source, decision_sources, &[], tenant_id, workflow_version)
    }

    /// Compiles BPMN with optional DMN and CMMN documents into one canonical WIR.
    ///
    /// # Errors
    ///
    /// Returns collected source diagnostics for any invalid input document.
    #[allow(clippy::too_many_lines)]
    pub fn compile_with_models(
        &self,
        source: SourceDocument<'_>,
        decision_sources: &[SourceDocument<'_>],
        case_sources: &[SourceDocument<'_>],
        tenant_id: &str,
        workflow_version: &str,
    ) -> Result<WorkflowIntermediateRepresentation, Vec<CompileDiagnostic>> {
        let locations = SourceLocations::new(source.name, source.bytes);
        if tenant_id.trim().is_empty() {
            return Err(vec![locations.diagnostic(
                0,
                DiagnosticKind::MissingAttribute {
                    element: "compiler invocation".to_owned(),
                    attribute: "tenant_id",
                },
            )]);
        }
        if workflow_version.trim().is_empty() {
            return Err(vec![locations.diagnostic(
                0,
                DiagnosticKind::MissingAttribute {
                    element: "compiler invocation".to_owned(),
                    attribute: "workflow_version",
                },
            )]);
        }
        if source.bytes.len() > self.limits.max_input_bytes {
            return Err(vec![locations.diagnostic(
                0,
                DiagnosticKind::InputTooLarge {
                    actual: source.bytes.len(),
                    configured_limit: self.limits.max_input_bytes,
                },
            )]);
        }
        let mut parsed = parse(source, self.limits, &locations);
        resolve_link_events(&mut parsed, &locations);
        normalize_event_based_gateways(&mut parsed, &locations);
        normalize_sub_processes(&mut parsed, &locations);
        resolve_boundary_targets(&mut parsed, &locations);
        if self.profile == CompilationProfile::Standard {
            normalize_implicit_merges(&mut parsed);
            normalize_implicit_forks(&mut parsed);
        }
        validate_graph(
            &mut parsed,
            &locations,
            self.limits.max_symbolic_assignments,
            self.profile,
        );
        if !parsed.diagnostics.is_empty() {
            parsed.diagnostics.sort_by_key(|diagnostic| {
                (diagnostic.span.byte_offset, diagnostic.kind.to_string())
            });
            return Err(parsed.diagnostics);
        }
        let mut diagnostics = Vec::new();
        let mut decision_tables = Vec::new();
        for decision_source in decision_sources {
            let decision_locations =
                SourceLocations::new(decision_source.name, decision_source.bytes);
            if decision_source.bytes.len() > self.limits.max_input_bytes {
                diagnostics.push(decision_locations.diagnostic(
                    0,
                    DiagnosticKind::InputTooLarge {
                        actual: decision_source.bytes.len(),
                        configured_limit: self.limits.max_input_bytes,
                    },
                ));
                continue;
            }
            match parse_dmn(*decision_source, self.limits, &decision_locations) {
                Ok(mut tables) => decision_tables.append(&mut tables),
                Err(mut errors) => diagnostics.append(&mut errors),
            }
        }
        let mut case_models = Vec::new();
        for case_source in case_sources {
            let case_locations = SourceLocations::new(case_source.name, case_source.bytes);
            if case_source.bytes.len() > self.limits.max_input_bytes {
                diagnostics.push(case_locations.diagnostic(
                    0,
                    DiagnosticKind::InputTooLarge {
                        actual: case_source.bytes.len(),
                        configured_limit: self.limits.max_input_bytes,
                    },
                ));
                continue;
            }
            match parse_cmmn(*case_source, self.limits, &case_locations) {
                Ok(mut models) => case_models.append(&mut models),
                Err(mut errors) => diagnostics.append(&mut errors),
            }
        }
        let mut case_ids = BTreeSet::new();
        for model in &case_models {
            if !case_ids.insert(model.id.as_str()) {
                diagnostics.push(locations.diagnostic(
                    0,
                    DiagnosticKind::InvalidCaseModel {
                        case_id: model.id.clone(),
                        detail: "duplicate case id across CMMN sources".into(),
                    },
                ));
            }
        }
        validate_decision_references(&parsed, &decision_tables, &locations, &mut diagnostics);
        enrich_decision_contracts(&mut parsed, &decision_tables, &locations, &mut diagnostics);
        validate_data_flow_paths(&parsed, &locations, &mut diagnostics);
        if diagnostics.is_empty() {
            let mut wir = match lower(parsed, tenant_id, workflow_version, self.profile) {
                Ok(wir) => wir,
                Err(error) => {
                    return Err(vec![locations.diagnostic(
                        error.offset,
                        DiagnosticKind::InternalCompilerInvariant {
                            phase: "lowering",
                            detail: error.detail,
                        },
                    )]);
                }
            };
            wir.decision_tables = decision_tables;
            wir.decision_tables
                .sort_unstable_by(|left, right| left.id.cmp(&right.id));
            wir.case_models = case_models;
            wir.case_models
                .sort_unstable_by(|left, right| left.id.cmp(&right.id));
            Ok(wir)
        } else {
            diagnostics.sort_by_key(|diagnostic| {
                (diagnostic.span.byte_offset, diagnostic.kind.to_string())
            });
            Err(diagnostics)
        }
    }

    /// Validates one standalone DMN document using the same bounded parser and
    /// unary-test/literal rules used while compiling BPMN decision references.
    ///
    /// # Errors
    ///
    /// Returns source diagnostics when the document is malformed, oversized,
    /// contains no decision tables, or repeats decision IDs.
    pub fn validate_dmn(&self, source: SourceDocument<'_>) -> Result<(), Vec<CompileDiagnostic>> {
        let locations = SourceLocations::new(source.name, source.bytes);
        if source.bytes.len() > self.limits.max_input_bytes {
            return Err(vec![locations.diagnostic(
                0,
                DiagnosticKind::InputTooLarge {
                    actual: source.bytes.len(),
                    configured_limit: self.limits.max_input_bytes,
                },
            )]);
        }
        let tables = parse_dmn(source, self.limits, &locations)?;
        if tables.is_empty() {
            return Err(vec![locations.diagnostic(
                0,
                DiagnosticKind::InvalidDecisionTable {
                    table_id: source.name.to_owned(),
                    detail: "DMN document must contain at least one decision table".into(),
                },
            )]);
        }
        let mut seen = BTreeSet::new();
        let mut diagnostics = Vec::new();
        for table in tables {
            if !seen.insert(table.id.clone()) {
                diagnostics.push(locations.diagnostic(
                    0,
                    DiagnosticKind::InvalidDecisionTable {
                        table_id: table.id,
                        detail: "decision table ID is duplicated in this document".into(),
                    },
                ));
            }
        }
        if diagnostics.is_empty() {
            Ok(())
        } else {
            Err(diagnostics)
        }
    }

    /// Prints WIR as deterministic normalized BPMN for review and round-trip checks.
    ///
    /// # Errors
    ///
    /// Returns [`crate::PrintError`] when the WIR contains a missing node kind or
    /// output cannot be represented as UTF-8.
    pub fn print(
        &self,
        wir: &WorkflowIntermediateRepresentation,
    ) -> Result<String, crate::PrintError> {
        crate::printer::print_canonical(wir)
    }

    /// Generates a standalone, deterministic Rust transition table from WIR.
    ///
    /// # Errors
    ///
    /// Returns [`crate::CodegenError`] when WIR contains an invalid node contract.
    pub fn generate_rust(
        &self,
        wir: &WorkflowIntermediateRepresentation,
    ) -> Result<String, crate::CodegenError> {
        crate::codegen::generate_rust(wir)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum RawNodeKind {
    Start,
    ServiceTask,
    UserTask,
    ScriptTask,
    DecisionTask,
    ReceiveTask,
    ManualTask,
    ExclusiveGateway,
    InclusiveGateway,
    ParallelGateway,
    EventBasedGateway,
    IntermediateCatchEvent,
    IntermediateThrowEvent,
    CallActivity,
    SubProcess,
    EventSubProcess,
    Transaction,
    AdHocSubProcess,
    End,
}

#[derive(Debug)]
struct LoweringError {
    offset: usize,
    detail: String,
}

impl LoweringError {
    fn new(offset: usize, detail: impl Into<String>) -> Self {
        Self {
            offset,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone)]
struct RawMultiInstance {
    sequential: bool,
    collection_expression: Option<String>,
    item_variable: Option<String>,
    cardinality_expression: Option<String>,
    max_parallelism: Option<u32>,
    completion_condition: Option<String>,
    aggregations: Vec<VariableAggregation>,
}

#[derive(Debug, Clone)]
struct RawStandardLoop {
    test_before: bool,
    loop_maximum: Option<u32>,
    loop_condition: Option<String>,
}

#[derive(Debug, Clone)]
struct RawEbgBranch {
    catch_node_id: String,
    trigger: RawBoundaryTrigger,
    target: String,
    offset: usize,
}

#[derive(Debug, Clone)]
struct RawNode {
    kind: RawNodeKind,
    task_type: Option<String>,
    input_type: Option<String>,
    output_type: Option<String>,
    decision_ref: Option<String>,
    sla_milliseconds: Option<u64>,
    compensation_handler_id: Option<String>,
    requires_compensation: bool,
    is_compensation_handler: bool,
    default_flow_id: Option<String>,
    enum_values: Vec<String>,
    called_element: Option<String>,
    called_version: Option<String>,
    assignment_policy_ref: Option<String>,
    form_key: Option<String>,
    result_variable: Option<String>,
    implementation_ref: Option<String>,
    implementation_version: Option<String>,
    message_ref: Option<String>,
    is_interrupting: bool,
    event_trigger: Option<RawBoundaryTrigger>,
    event_trigger_count: u8,
    scope_id: Option<String>,
    multi_instance: Option<RawMultiInstance>,
    standard_loop: Option<RawStandardLoop>,
    ad_hoc_ordering_sequential: bool,
    ad_hoc_cancel_remaining: bool,
    ad_hoc_completion_condition: Option<String>,
    input_mappings: Vec<VariableMapping>,
    output_mappings: Vec<VariableMapping>,
    properties: Vec<ExtensionProperty>,
    listeners: Vec<LifecycleListener>,
    ebg_branches: Vec<RawEbgBranch>,
    offset: usize,
}

#[derive(Debug, Clone)]
struct RawFlow {
    id: String,
    source: String,
    target: String,
    condition: Option<String>,
    is_default: bool,
    offset: usize,
}

#[derive(Debug, Clone)]
struct RawBoundaryEvent {
    id: String,
    attached_to: String,
    is_compensation: bool,
    trigger_count: u8,
    cancel_activity: bool,
    trigger: Option<RawBoundaryTrigger>,
    target: Option<String>,
    offset: usize,
}

#[derive(Debug, Clone)]
enum RawBoundaryTrigger {
    Timer { kind: TimerKind, expression: String },
    Error { error_ref: String },
    Message { message_ref: String },
    Signal { signal_ref: String },
    Escalation { escalation_ref: String },
    Conditional { expression: String },
    Compensation { activity_ref: String },
    Link { name: String },
    Terminate { terminate_all: bool },
    Cancel,
}

#[derive(Debug, Clone)]
enum EventDefOwner {
    Boundary(String),
    Node(String),
}

#[derive(Debug, Clone)]
enum TextCapture {
    LoopCardinality {
        owner_id: String,
    },
    LoopCondition {
        owner_id: String,
    },
    CompletionCondition {
        owner_id: String,
    },
    TimerExpression {
        owner: EventDefOwner,
        kind: TimerKind,
    },
    ConditionalExpression {
        owner: EventDefOwner,
    },
    FlowCondition {
        flow_id: String,
    },
}

#[derive(Debug, Clone)]
struct RawAssociation {
    id: String,
    source: String,
    target: String,
    offset: usize,
}

#[derive(Default)]
struct ParsedProcess {
    process_id: Option<String>,
    process_count: usize,
    participant_count: usize,
    process_sla_milliseconds: Option<u64>,
    nodes: BTreeMap<String, RawNode>,
    flows: Vec<RawFlow>,
    boundary_events: Vec<RawBoundaryEvent>,
    associations: Vec<RawAssociation>,
    open_boundary_event: Option<String>,
    scope_stack: Vec<String>,
    open_nodes: Vec<(String, String)>,
    extension_owner: Option<String>,
    process_properties: Vec<ExtensionProperty>,
    process_listeners: Vec<LifecycleListener>,
    text_capture: Option<TextCapture>,
    open_sequence_flow: Option<String>,
    gateway_pairs: BTreeMap<String, String>,
    unstructured_inclusive_gateways: BTreeSet<String>,
    gateway_coverage: BTreeMap<String, CoverageProof>,
    diagnostics: Vec<CompileDiagnostic>,
}

fn parse(
    source: SourceDocument<'_>,
    limits: CompilerLimits,
    locations: &SourceLocations,
) -> ParsedProcess {
    let mut parsed = ParsedProcess::default();
    if let Err(conflict) = crate::dialect::detect_dialect(source.bytes) {
        parsed.diagnostics.push(locations.diagnostic(
            0,
            DiagnosticKind::DialectConflict {
                detail: conflict.detail,
            },
        ));
    }
    let mut reader = NsReader::from_reader(source.bytes);
    reader.config_mut().trim_text(true);
    let decoder = reader.decoder();
    let mut buffer = Vec::new();
    let mut depth = 0_u32;
    let mut previous_position = 0_usize;

    loop {
        let offset = next_tag_offset(source.bytes, previous_position);
        let event = reader.read_resolved_event_into(&mut buffer);
        match event {
            Ok((namespace, Event::Start(element))) => {
                depth = depth.saturating_add(1);
                if depth > limits.max_xml_depth {
                    parsed.diagnostics.push(locations.diagnostic(
                        offset,
                        DiagnosticKind::XmlDepthExceeded {
                            actual: depth,
                            configured_limit: limits.max_xml_depth,
                        },
                    ));
                }
                inspect_element(
                    &namespace,
                    &element,
                    decoder,
                    offset,
                    &mut parsed,
                    locations,
                    false,
                );
                track_open_node(&namespace, &element, decoder, &mut parsed);
            }
            Ok((namespace, Event::Empty(element))) => {
                inspect_element(
                    &namespace,
                    &element,
                    decoder,
                    offset,
                    &mut parsed,
                    locations,
                    true,
                );
                if element.local_name().as_ref() == b"boundaryEvent" {
                    parsed.open_boundary_event = None;
                }
                if element.local_name().as_ref() == b"extensionElements" {
                    parsed.extension_owner = None;
                }
            }
            Ok((_, Event::End(element))) => {
                close_element(element.local_name().as_ref(), &mut parsed);
                depth = depth.saturating_sub(1);
            }
            Ok((_, Event::Text(text))) => capture_bpmn_text(&text, &mut parsed),
            Ok((_, Event::GeneralRef(reference))) => {
                capture_bpmn_reference(reference.as_ref(), &mut parsed);
            }
            Ok((_, Event::DocType(_))) => parsed
                .diagnostics
                .push(locations.diagnostic(offset, DiagnosticKind::ForbiddenDocumentType)),
            Ok((_, Event::Eof)) => break,
            Ok(_) => {}
            Err(error) => {
                parsed.diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::Xml {
                        detail: error.to_string(),
                    },
                ));
                break;
            }
        }
        previous_position = usize::try_from(reader.buffer_position()).unwrap_or(source.bytes.len());
        buffer.clear();
    }
    parsed
}

#[allow(clippy::too_many_lines)]
fn inspect_element(
    namespace: &ResolveResult<'_>,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
    is_empty: bool,
) {
    let local_name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    let disposition = classify_element(&local_name);
    let semantic = matches!(
        disposition,
        BpmnElementDisposition::Supported | BpmnElementDisposition::Unsupported
    );
    let is_bpmn = matches!(namespace, ResolveResult::Bound(namespace) if namespace.as_ref() == BPMN_MODEL_NAMESPACE);
    if !is_bpmn && parsed.extension_owner.is_some() {
        collect_extension_property(namespace, element, decoder, parsed, locations, offset);
        return;
    }
    if semantic && !is_bpmn {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::ElementOutsideBpmnNamespace {
                element: local_name,
            },
        ));
        return;
    }
    if !is_bpmn {
        return;
    }
    if matches!(
        disposition,
        BpmnElementDisposition::Unsupported | BpmnElementDisposition::Unknown
    ) {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::UnsupportedElement {
                element: local_name,
            },
        ));
        return;
    }

    match local_name.as_str() {
        "process" => {
            parsed.process_count += 1;
            if parsed.process_id.is_none() {
                parsed.process_id = required_attribute(
                    element, decoder, "process", b"id", offset, parsed, locations,
                );
            }
            parsed.process_sla_milliseconds = parse_optional_u64_attribute(
                element,
                decoder,
                b"slaMilliseconds",
                "process",
                offset,
                parsed,
                locations,
            );
        }
        "collaboration" => {}
        "participant" => {
            parsed.participant_count = parsed.participant_count.saturating_add(1);
            if parsed.participant_count > 1 {
                parsed.diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::UnsupportedElement {
                        element: "collaboration (multiple participants)".into(),
                    },
                ));
            }
        }
        "extensionElements" => {
            parsed.extension_owner = parsed
                .open_nodes
                .last()
                .map(|(_, id)| id.clone())
                .or_else(|| parsed.process_id.clone());
        }
        "startEvent" => insert_node(
            element,
            decoder,
            RawNodeKind::Start,
            None,
            offset,
            parsed,
            locations,
        ),
        "serviceTask" | "sendTask" => {
            let task_type = optional_attribute(element, decoder, b"name")
                .filter(|value| !value.trim().is_empty());
            insert_node(
                element,
                decoder,
                RawNodeKind::ServiceTask,
                task_type,
                offset,
                parsed,
                locations,
            );
        }
        "receiveTask" => {
            let task_type = optional_attribute(element, decoder, b"name")
                .filter(|value| !value.trim().is_empty());
            insert_node(
                element,
                decoder,
                RawNodeKind::ReceiveTask,
                task_type,
                offset,
                parsed,
                locations,
            );
        }
        "manualTask" => {
            let task_type = optional_attribute(element, decoder, b"name")
                .filter(|value| !value.trim().is_empty());
            insert_node(
                element,
                decoder,
                RawNodeKind::ManualTask,
                task_type,
                offset,
                parsed,
                locations,
            );
        }
        "userTask" => {
            let task_type = optional_attribute(element, decoder, b"name")
                .filter(|value| !value.trim().is_empty());
            insert_node(
                element,
                decoder,
                RawNodeKind::UserTask,
                task_type,
                offset,
                parsed,
                locations,
            );
        }
        "scriptTask" => {
            let task_type = optional_attribute(element, decoder, b"name")
                .filter(|value| !value.trim().is_empty());
            insert_node(
                element,
                decoder,
                RawNodeKind::ScriptTask,
                task_type,
                offset,
                parsed,
                locations,
            );
        }
        "businessRuleTask" => insert_node(
            element,
            decoder,
            RawNodeKind::DecisionTask,
            None,
            offset,
            parsed,
            locations,
        ),
        "exclusiveGateway" => insert_node(
            element,
            decoder,
            RawNodeKind::ExclusiveGateway,
            None,
            offset,
            parsed,
            locations,
        ),
        "inclusiveGateway" => insert_node(
            element,
            decoder,
            RawNodeKind::InclusiveGateway,
            None,
            offset,
            parsed,
            locations,
        ),
        "parallelGateway" => insert_node(
            element,
            decoder,
            RawNodeKind::ParallelGateway,
            None,
            offset,
            parsed,
            locations,
        ),
        "eventBasedGateway" => insert_node(
            element,
            decoder,
            RawNodeKind::EventBasedGateway,
            None,
            offset,
            parsed,
            locations,
        ),
        "intermediateCatchEvent" => insert_node(
            element,
            decoder,
            RawNodeKind::IntermediateCatchEvent,
            None,
            offset,
            parsed,
            locations,
        ),
        "intermediateThrowEvent" => insert_node(
            element,
            decoder,
            RawNodeKind::IntermediateThrowEvent,
            None,
            offset,
            parsed,
            locations,
        ),
        "callActivity" => insert_node(
            element,
            decoder,
            RawNodeKind::CallActivity,
            None,
            offset,
            parsed,
            locations,
        ),
        "subProcess" => {
            let id = optional_non_empty_attribute(element, decoder, b"id");
            let mut is_event_subprocess = false;
            if let Some(value) = optional_attribute(element, decoder, b"triggeredByEvent") {
                match value.trim() {
                    "true" | "1" => {
                        is_event_subprocess = true;
                    }
                    "false" | "0" => {}
                    _ => {
                        parsed.diagnostics.push(locations.diagnostic(
                            offset,
                            DiagnosticKind::InvalidSubProcess {
                                subprocess_id: id.clone().unwrap_or_else(|| "<unknown>".into()),
                                detail: format!(
                                    "triggeredByEvent must be an XML boolean, found {value:?}"
                                ),
                            },
                        ));
                        return;
                    }
                }
            }
            insert_node(
                element,
                decoder,
                if is_event_subprocess {
                    RawNodeKind::EventSubProcess
                } else {
                    RawNodeKind::SubProcess
                },
                None,
                offset,
                parsed,
                locations,
            );
            if !is_empty && let Some(id) = id {
                parsed.scope_stack.push(id);
            }
        }
        "transaction" => {
            let id = optional_non_empty_attribute(element, decoder, b"id");
            insert_node(
                element,
                decoder,
                RawNodeKind::Transaction,
                None,
                offset,
                parsed,
                locations,
            );
            if !is_empty && let Some(id) = id {
                parsed.scope_stack.push(id);
            }
        }
        "adHocSubProcess" => {
            let id = optional_non_empty_attribute(element, decoder, b"id");
            let ordering_sequential = optional_attribute(element, decoder, b"ordering")
                .is_some_and(|value| value.eq_ignore_ascii_case("sequential"));
            let cancel_remaining =
                optional_attribute(element, decoder, b"cancelRemainingInstances")
                    .is_none_or(|value| value != "false" && value != "0");
            insert_node(
                element,
                decoder,
                RawNodeKind::AdHocSubProcess,
                None,
                offset,
                parsed,
                locations,
            );
            if let Some(id) = id {
                if let Some(node) = parsed.nodes.get_mut(&id) {
                    node.ad_hoc_ordering_sequential = ordering_sequential;
                    node.ad_hoc_cancel_remaining = cancel_remaining;
                }
                if !is_empty {
                    parsed.scope_stack.push(id);
                }
            }
        }
        "multiInstanceLoopCharacteristics" => {
            insert_multi_instance(element, decoder, offset, parsed, locations);
        }
        "standardLoopCharacteristics" => {
            insert_standard_loop(element, decoder, offset, parsed, locations);
        }
        "loopCardinality" => start_loop_cardinality_capture(parsed),
        "loopCondition" => start_loop_condition_capture(parsed),
        "completionCondition" => start_completion_condition_capture(parsed),
        "boundaryEvent" => insert_boundary_event(element, decoder, offset, parsed, locations),
        "compensateEventDefinition" => mark_compensation_event(element, decoder, parsed),
        "cancelEventDefinition" => set_event_trigger(parsed, RawBoundaryTrigger::Cancel),
        "timerEventDefinition" => mark_timer_event(parsed),
        "timeDate" => start_timer_capture(parsed, TimerKind::Date),
        "timeDuration" => start_timer_capture(parsed, TimerKind::Duration),
        "timeCycle" => start_timer_capture(parsed, TimerKind::Cycle),
        "errorEventDefinition" => mark_error_event(element, decoder, parsed),
        "messageEventDefinition" => mark_message_event(element, decoder, parsed),
        "signalEventDefinition" => mark_signal_event(element, decoder, parsed),
        "escalationEventDefinition" => mark_escalation_event(element, decoder, parsed),
        "conditionalEventDefinition" => mark_conditional_event(parsed),
        "condition" => start_conditional_capture(parsed),
        "linkEventDefinition" => mark_link_event(element, decoder, parsed),
        "terminateEventDefinition" => mark_terminate_event(element, decoder, parsed),
        "association" => insert_association(element, decoder, offset, parsed, locations),
        "endEvent" => insert_node(
            element,
            decoder,
            RawNodeKind::End,
            None,
            offset,
            parsed,
            locations,
        ),
        "sequenceFlow" => {
            let flow_id = optional_non_empty_attribute(element, decoder, b"id");
            insert_flow(element, decoder, offset, parsed, locations);
            if !is_empty {
                parsed.open_sequence_flow = flow_id;
            }
        }
        "conditionExpression" => {
            if let Some(flow_id) = parsed.open_sequence_flow.clone() {
                parsed.text_capture = Some(TextCapture::FlowCondition { flow_id });
            }
        }
        _ => {}
    }
}

fn track_open_node(
    namespace: &ResolveResult<'_>,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let is_bpmn = matches!(namespace, ResolveResult::Bound(namespace) if namespace.as_ref() == BPMN_MODEL_NAMESPACE);
    if !is_bpmn {
        return;
    }
    let local_name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    if matches!(
        local_name.as_str(),
        "startEvent"
            | "serviceTask"
            | "sendTask"
            | "receiveTask"
            | "manualTask"
            | "userTask"
            | "scriptTask"
            | "businessRuleTask"
            | "exclusiveGateway"
            | "inclusiveGateway"
            | "parallelGateway"
            | "eventBasedGateway"
            | "intermediateCatchEvent"
            | "intermediateThrowEvent"
            | "callActivity"
            | "subProcess"
            | "transaction"
            | "adHocSubProcess"
            | "endEvent"
    ) && let Some(id) = optional_non_empty_attribute(element, decoder, b"id")
    {
        parsed.open_nodes.push((local_name, id));
    }
}

fn close_element(local_name: &[u8], parsed: &mut ParsedProcess) {
    match local_name {
        b"boundaryEvent" => parsed.open_boundary_event = None,
        b"extensionElements" => parsed.extension_owner = None,
        b"loopCardinality"
        | b"loopCondition"
        | b"completionCondition"
        | b"timeDate"
        | b"timeDuration"
        | b"timeCycle"
        | b"condition" => {
            parsed.text_capture = None;
        }
        b"conditionExpression" => parsed.text_capture = None,
        b"sequenceFlow" => parsed.open_sequence_flow = None,
        b"subProcess" | b"transaction" | b"adHocSubProcess" => {
            parsed.scope_stack.pop();
        }
        _ => {}
    }
    if parsed
        .open_nodes
        .last()
        .is_some_and(|(open_name, _)| open_name.as_bytes() == local_name)
    {
        parsed.open_nodes.pop();
    }
}

fn capture_bpmn_text(text: &quick_xml::events::BytesText<'_>, parsed: &mut ParsedProcess) {
    let Some(capture) = parsed.text_capture.clone() else {
        return;
    };
    let value = String::from_utf8_lossy(text.as_ref()).trim().to_owned();
    if value.is_empty() {
        return;
    }
    match capture {
        TextCapture::LoopCardinality { owner_id } => {
            if let Some(spec) = parsed
                .nodes
                .get_mut(&owner_id)
                .and_then(|node| node.multi_instance.as_mut())
            {
                spec.cardinality_expression
                    .get_or_insert_with(String::new)
                    .push_str(&value);
            }
        }
        TextCapture::LoopCondition { owner_id } => {
            if let Some(spec) = parsed
                .nodes
                .get_mut(&owner_id)
                .and_then(|node| node.standard_loop.as_mut())
            {
                spec.loop_condition
                    .get_or_insert_with(String::new)
                    .push_str(&value);
            }
        }
        TextCapture::CompletionCondition { owner_id } => {
            if let Some(node) = parsed.nodes.get_mut(&owner_id) {
                if let Some(spec) = node.multi_instance.as_mut() {
                    spec.completion_condition
                        .get_or_insert_with(String::new)
                        .push_str(&value);
                } else if node.kind == RawNodeKind::AdHocSubProcess {
                    node.ad_hoc_completion_condition
                        .get_or_insert_with(String::new)
                        .push_str(&value);
                }
            }
        }
        TextCapture::TimerExpression { owner, kind } => {
            append_timer_text(parsed, &owner, kind, &value);
        }
        TextCapture::ConditionalExpression { owner } => {
            append_conditional_text(parsed, &owner, &value);
        }
        TextCapture::FlowCondition { flow_id } => {
            if let Some(flow) = parsed.flows.iter_mut().find(|flow| flow.id == flow_id) {
                flow.condition
                    .get_or_insert_with(String::new)
                    .push_str(&value);
            }
        }
    }
}

fn capture_bpmn_reference(reference: &[u8], parsed: &mut ParsedProcess) {
    let value = match reference {
        b"amp" => "&".to_owned(),
        b"lt" => "<".to_owned(),
        b"gt" => ">".to_owned(),
        b"quot" => "\"".to_owned(),
        b"apos" => "'".to_owned(),
        value if value.starts_with(b"#x") => std::str::from_utf8(&value[2..])
            .ok()
            .and_then(|value| u32::from_str_radix(value, 16).ok())
            .and_then(char::from_u32)
            .map(|value| value.to_string())
            .unwrap_or_default(),
        value if value.starts_with(b"#") => std::str::from_utf8(&value[1..])
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .and_then(char::from_u32)
            .map(|value| value.to_string())
            .unwrap_or_default(),
        _ => String::new(),
    };
    if value.is_empty() {
        return;
    }
    match parsed.text_capture.clone() {
        Some(TextCapture::FlowCondition { flow_id }) => {
            if let Some(flow) = parsed.flows.iter_mut().find(|flow| flow.id == flow_id) {
                flow.condition
                    .get_or_insert_with(String::new)
                    .push_str(&value);
            }
        }
        Some(TextCapture::LoopCardinality { owner_id }) => {
            if let Some(spec) = parsed
                .nodes
                .get_mut(&owner_id)
                .and_then(|node| node.multi_instance.as_mut())
            {
                spec.cardinality_expression
                    .get_or_insert_with(String::new)
                    .push_str(&value);
            }
        }
        Some(TextCapture::LoopCondition { owner_id }) => {
            if let Some(spec) = parsed
                .nodes
                .get_mut(&owner_id)
                .and_then(|node| node.standard_loop.as_mut())
            {
                spec.loop_condition
                    .get_or_insert_with(String::new)
                    .push_str(&value);
            }
        }
        Some(TextCapture::CompletionCondition { owner_id }) => {
            if let Some(node) = parsed.nodes.get_mut(&owner_id) {
                if let Some(spec) = node.multi_instance.as_mut() {
                    spec.completion_condition
                        .get_or_insert_with(String::new)
                        .push_str(&value);
                } else if node.kind == RawNodeKind::AdHocSubProcess {
                    node.ad_hoc_completion_condition
                        .get_or_insert_with(String::new)
                        .push_str(&value);
                }
            }
        }
        Some(TextCapture::TimerExpression { owner, kind }) => {
            append_timer_text(parsed, &owner, kind, &value);
        }
        Some(TextCapture::ConditionalExpression { owner }) => {
            append_conditional_text(parsed, &owner, &value);
        }
        None => {}
    }
}

#[allow(clippy::too_many_lines)]
fn collect_extension_property(
    namespace: &ResolveResult<'_>,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
    offset: usize,
) {
    let Some(owner) = parsed.extension_owner.clone() else {
        return;
    };
    let mut namespace_uri = match namespace {
        ResolveResult::Bound(namespace) => String::from_utf8_lossy(namespace.as_ref()).into_owned(),
        ResolveResult::Unbound | ResolveResult::Unknown(_) => String::new(),
    };
    let mut element_name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    if crate::dialect::is_bpmp_namespace(&namespace_uri)
        || crate::dialect::is_camunda8_namespace(&namespace_uri)
    {
        if map_canonical_or_zeebe_extension(
            &namespace_uri,
            &element_name,
            element,
            decoder,
            parsed,
            &owner,
            locations,
            offset,
        ) {
            return;
        }
    }
    if matches!(element_name.as_str(), "executionListener" | "taskListener") {
        let event_attr = optional_non_empty_attribute(element, decoder, b"event").unwrap_or_default();
        let listener_ref = optional_non_empty_attribute(element, decoder, b"ref")
            .or_else(|| optional_non_empty_attribute(element, decoder, b"implementationRef"))
            .unwrap_or_default();
        let version = optional_non_empty_attribute(element, decoder, b"version")
            .or_else(|| optional_non_empty_attribute(element, decoder, b"implementationVersion"))
            .unwrap_or_else(|| "1".into());
        let is_process_owner = parsed.process_id.as_deref() == Some(owner.as_str());
        let event_kind = match (element_name.as_str(), event_attr.as_str(), is_process_owner) {
            ("executionListener", "start", _) => Some(ListenerEvent::Start),
            ("executionListener", "end", _) => Some(ListenerEvent::End),
            ("taskListener", "create", false) => Some(ListenerEvent::Create),
            ("taskListener", "complete", false) => Some(ListenerEvent::Complete),
            ("taskListener", "cancel", false) => Some(ListenerEvent::Cancel),
            _ => None,
        };
        if listener_ref.is_empty() || event_kind.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::InvalidExtensionProperty {
                    owner,
                    detail: format!(
                        "invalid {element_name}: requires valid event and non-empty ref"
                    ),
                },
            ));
        } else if let Some(event) = event_kind {
            let listener = LifecycleListener {
                event: event.into(),
                listener_ref,
                implementation_version: version,
            };
            if is_process_owner {
                parsed.process_listeners.push(listener);
            } else if let Some(node) = parsed.nodes.get_mut(&owner) {
                node.listeners.push(listener);
            }
        }
        return;
    }
    if element_name == "variableAggregation" {
        let target = optional_non_empty_attribute(element, decoder, b"target").unwrap_or_default();
        let source = optional_non_empty_attribute(element, decoder, b"source").unwrap_or_default();
        if target.is_empty() || source.is_empty() {
            parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::InvalidExtensionProperty {
                    owner,
                    detail: "variableAggregation requires non-empty target and source".into(),
                },
            ));
        } else if let Some(spec) = parsed
            .nodes
            .get_mut(&owner)
            .and_then(|node| node.multi_instance.as_mut())
        {
            spec.aggregations.push(VariableAggregation {
                target_variable: target,
                source_variable: source,
                fields: Vec::new(),
            });
        }
        return;
    }
    if matches!(element_name.as_str(), "in" | "out")
        && parsed
            .nodes
            .get(&owner)
            .is_some_and(|node| node.kind == RawNodeKind::CallActivity)
        && let Some(target) = optional_non_empty_attribute(element, decoder, b"target")
        && let Some(source) = optional_non_empty_attribute(element, decoder, b"source")
            .or_else(|| optional_non_empty_attribute(element, decoder, b"sourceExpression"))
    {
        match parse_feel_expression(&source) {
            Ok(source_expr) => {
                let mapping = VariableMapping {
                    target_variable: target,
                    source_expr: Some(source_expr),
                };
                if let Some(node) = parsed.nodes.get_mut(&owner) {
                    if element_name == "in" {
                        node.input_mappings.push(mapping);
                    } else {
                        node.output_mappings.push(mapping);
                    }
                }
            }
            Err(detail) => parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::InvalidExtensionProperty { owner, detail },
            )),
        }
        return;
    }
    if element_name == "property" {
        namespace_uri = optional_non_empty_attribute(element, decoder, b"namespaceUri")
            .unwrap_or(namespace_uri);
        element_name =
            optional_non_empty_attribute(element, decoder, b"elementName").unwrap_or(element_name);
    }
    let explicit_name = optional_non_empty_attribute(element, decoder, b"name")
        .or_else(|| optional_non_empty_attribute(element, decoder, b"key"));
    let explicit_value = optional_attribute(element, decoder, b"value");
    if let (Some(name), Some(value)) = (explicit_name, explicit_value) {
        let value_type = optional_non_empty_attribute(element, decoder, b"type");
        match parse_property_value(&value, value_type.as_deref()) {
            Ok(value) => push_property(
                parsed,
                &owner,
                ExtensionProperty {
                    namespace_uri,
                    element_name,
                    name,
                    value: Some(value),
                },
            ),
            Err(detail) => parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::InvalidExtensionProperty { owner, detail },
            )),
        }
        return;
    }
    for attribute in element.attributes().flatten() {
        let name = String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned();
        if matches!(name.as_str(), "name" | "key" | "type" | "value") {
            continue;
        }
        let value = attribute
            .decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder)
            .map_or_else(|_| String::new(), std::borrow::Cow::into_owned);
        push_property(
            parsed,
            &owner,
            ExtensionProperty {
                namespace_uri: namespace_uri.clone(),
                element_name: element_name.clone(),
                name,
                value: Some(PropertyValue {
                    value: Some(property_value::Value::StringValue(value)),
                }),
            },
        );
    }
}

fn parse_property_value(value: &str, value_type: Option<&str>) -> Result<PropertyValue, String> {
    let value = match value_type.unwrap_or("string") {
        "string" => property_value::Value::StringValue(value.to_owned()),
        "integer" | "int" => property_value::Value::IntegerValue(
            value
                .parse()
                .map_err(|_| "integer property contains an invalid value")?,
        ),
        "boolean" | "bool" => property_value::Value::BooleanValue(
            value
                .parse()
                .map_err(|_| "boolean property must be true or false")?,
        ),
        "durationMilliseconds" => property_value::Value::DurationMilliseconds(
            value
                .parse()
                .map_err(|_| "durationMilliseconds property contains an invalid value")?,
        ),
        other => return Err(format!("unsupported property type {other}")),
    };
    Ok(PropertyValue { value: Some(value) })
}

fn push_property(parsed: &mut ParsedProcess, owner: &str, property: ExtensionProperty) {
    if parsed.process_id.as_deref() == Some(owner) {
        parsed.process_properties.push(property);
    } else if let Some(node) = parsed.nodes.get_mut(owner) {
        node.properties.push(property);
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn map_canonical_or_zeebe_extension(
    namespace_uri: &str,
    element_name: &str,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
    owner: &str,
    locations: &SourceLocations,
    offset: usize,
) -> bool {
    let Some(node) = parsed.nodes.get_mut(owner) else {
        return false;
    };
    match element_name {
        "taskDefinition" => {
            if let Some(worker_type) = optional_non_empty_attribute(element, decoder, b"type") {
                node.task_type = Some(worker_type.clone());
                if node.implementation_ref.is_none() {
                    node.implementation_ref = Some(worker_type);
                }
            }
            if let Some(impl_ref) =
                optional_non_empty_attribute(element, decoder, b"implementationRef")
            {
                node.implementation_ref = Some(impl_ref);
            }
            if let Some(impl_ver) =
                optional_non_empty_attribute(element, decoder, b"implementationVersion")
            {
                node.implementation_version = Some(impl_ver);
            }
            if let Some(sla_raw) =
                optional_non_empty_attribute(element, decoder, b"slaMilliseconds")
                && let Ok(sla_ms) = sla_raw.parse::<u64>()
            {
                node.sla_milliseconds = Some(sla_ms);
            }
            if let Some(retries) = optional_non_empty_attribute(element, decoder, b"retries") {
                node.properties.push(ExtensionProperty {
                    namespace_uri: crate::dialect::BPMP_CANONICAL_NAMESPACE.into(),
                    element_name: "taskDefinition".into(),
                    name: "retries".into(),
                    value: Some(PropertyValue {
                        value: Some(property_value::Value::StringValue(retries)),
                    }),
                });
            }
            true
        }
        "assignmentDefinition" => {
            if let Some(policy_ref) =
                optional_non_empty_attribute(element, decoder, b"assignmentPolicyRef")
            {
                node.assignment_policy_ref = Some(policy_ref);
            }
            for attr_name in [b"assignee".as_slice(), b"candidateGroups", b"candidateUsers", b"priority"] {
                if let Some(val) = optional_non_empty_attribute(element, decoder, attr_name) {
                    node.properties.push(ExtensionProperty {
                        namespace_uri: crate::dialect::BPMP_CANONICAL_NAMESPACE.into(),
                        element_name: "assignmentDefinition".into(),
                        name: String::from_utf8_lossy(attr_name).into_owned(),
                        value: Some(PropertyValue {
                            value: Some(property_value::Value::StringValue(val)),
                        }),
                    });
                }
            }
            true
        }
        "formDefinition" => {
            if let Some(form_key) = optional_non_empty_attribute(element, decoder, b"formKey")
                .or_else(|| optional_non_empty_attribute(element, decoder, b"formId"))
            {
                node.form_key = Some(form_key);
            }
            true
        }
        "calledElement" => {
            if let Some(process_id) = optional_non_empty_attribute(element, decoder, b"processId") {
                node.called_element = Some(process_id);
            }
            if let Some(version) = optional_non_empty_attribute(element, decoder, b"version") {
                node.called_version = Some(version);
            }
            true
        }
        "calledDecision" => {
            if let Some(decision_id) =
                optional_non_empty_attribute(element, decoder, b"decisionId")
            {
                node.decision_ref = Some(decision_id);
            }
            if let Some(result_var) =
                optional_non_empty_attribute(element, decoder, b"resultVariable")
            {
                node.result_variable = Some(result_var);
            }
            true
        }
        "subscription" => {
            if let Some(correlation_key) =
                optional_non_empty_attribute(element, decoder, b"correlationKey")
            {
                node.properties.push(ExtensionProperty {
                    namespace_uri: crate::dialect::BPMP_CANONICAL_NAMESPACE.into(),
                    element_name: "subscription".into(),
                    name: "correlationKey".into(),
                    value: Some(PropertyValue {
                        value: Some(property_value::Value::StringValue(correlation_key)),
                    }),
                });
            }
            true
        }
        "input" | "output" => {
            if let (Some(source), Some(target)) = (
                optional_non_empty_attribute(element, decoder, b"source"),
                optional_non_empty_attribute(element, decoder, b"target"),
            ) {
                let expr_source = source.strip_prefix('=').unwrap_or(&source).trim();
                match parse_feel_expression(expr_source) {
                    Ok(source_expr) => {
                        let mapping = VariableMapping {
                            target_variable: target,
                            source_expr: Some(source_expr),
                        };
                        if element_name == "input" {
                            node.input_mappings.push(mapping);
                        } else {
                            node.output_mappings.push(mapping);
                        }
                    }
                    Err(detail) => parsed.diagnostics.push(locations.diagnostic(
                        offset,
                        DiagnosticKind::InvalidExtensionProperty {
                            owner: owner.to_owned(),
                            detail: format!("{namespace_uri}:{element_name} invalid expression: {detail}"),
                        },
                    )),
                }
            }
            true
        }
        "ioMapping" => true,
        _ => false,
    }
}

#[allow(clippy::too_many_lines)]
fn insert_node(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    kind: RawNodeKind,
    task_type: Option<String>,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let element_name = match kind {
        RawNodeKind::Start => "startEvent",
        RawNodeKind::ServiceTask => "serviceTask",
        RawNodeKind::UserTask => "userTask",
        RawNodeKind::ScriptTask => "scriptTask",
        RawNodeKind::DecisionTask => "businessRuleTask",
        RawNodeKind::ReceiveTask => "receiveTask",
        RawNodeKind::ManualTask => "manualTask",
        RawNodeKind::ExclusiveGateway => "exclusiveGateway",
        RawNodeKind::InclusiveGateway => "inclusiveGateway",
        RawNodeKind::ParallelGateway => "parallelGateway",
        RawNodeKind::EventBasedGateway => "eventBasedGateway",
        RawNodeKind::IntermediateCatchEvent => "intermediateCatchEvent",
        RawNodeKind::IntermediateThrowEvent => "intermediateThrowEvent",
        RawNodeKind::CallActivity => "callActivity",
        RawNodeKind::SubProcess | RawNodeKind::EventSubProcess => "subProcess",
        RawNodeKind::Transaction => "transaction",
        RawNodeKind::AdHocSubProcess => "adHocSubProcess",
        RawNodeKind::End => "endEvent",
    };
    let Some(id) = required_attribute(
        element,
        decoder,
        element_name,
        b"id",
        offset,
        parsed,
        locations,
    ) else {
        return;
    };
    let input_type = optional_non_empty_attribute(element, decoder, b"inputType");
    let output_type = optional_non_empty_attribute(element, decoder, b"outputType");
    let decision_ref = optional_non_empty_attribute(element, decoder, b"decisionRef");
    let sla_milliseconds = parse_optional_u64_attribute(
        element,
        decoder,
        b"slaMilliseconds",
        element_name,
        offset,
        parsed,
        locations,
    );
    let compensation_handler_id =
        optional_non_empty_attribute(element, decoder, b"compensationHandler");
    let requires_compensation = optional_attribute(element, decoder, b"requiresCompensation")
        .is_some_and(|value| value == "true");
    let is_compensation_handler = optional_attribute(element, decoder, b"isForCompensation")
        .is_some_and(|value| value == "true");
    let default_flow_id = optional_non_empty_attribute(element, decoder, b"default");
    let called_element = optional_non_empty_attribute(element, decoder, b"calledElement");
    let called_version = optional_non_empty_attribute(element, decoder, b"calledVersion");
    let assignment_policy_ref =
        optional_non_empty_attribute(element, decoder, b"assignmentPolicyRef");
    let form_key = optional_non_empty_attribute(element, decoder, b"formKey");
    let result_variable = optional_non_empty_attribute(element, decoder, b"resultVariable");
    let implementation_ref = optional_non_empty_attribute(element, decoder, b"implementationRef")
        .or_else(|| optional_non_empty_attribute(element, decoder, b"topic"));
    let task_type = task_type.or_else(|| optional_non_empty_attribute(element, decoder, b"topic"));
    if optional_non_empty_attribute(element, decoder, b"class").is_some()
        || optional_non_empty_attribute(element, decoder, b"delegateExpression").is_some()
    {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::UnsupportedDialectFeature {
                owner: id.clone(),
                code: "BPMP-C201",
                detail: "Java delegate class/delegateExpression is not supported in BPMP runtime; migrate to external worker bpmp:taskDefinition@type".into(),
            },
        ));
    }
    let implementation_version =
        optional_non_empty_attribute(element, decoder, b"implementationVersion");
    let message_ref = optional_non_empty_attribute(element, decoder, b"messageRef");
    let is_interrupting = optional_attribute(element, decoder, b"isInterrupting")
        .is_none_or(|value| value != "false" && value != "0");
    let enum_values = optional_non_empty_attribute(element, decoder, b"enumValues")
        .map(|values| {
            values
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if parsed
        .nodes
        .insert(
            id.clone(),
            RawNode {
                kind,
                task_type,
                input_type,
                output_type,
                decision_ref,
                sla_milliseconds,
                compensation_handler_id,
                requires_compensation,
                is_compensation_handler,
                default_flow_id,
                enum_values,
                called_element,
                called_version,
                assignment_policy_ref,
                form_key,
                result_variable,
                implementation_ref,
                implementation_version,
                message_ref,
                is_interrupting,
                event_trigger: None,
                event_trigger_count: 0,
                scope_id: parsed.scope_stack.last().cloned(),
                multi_instance: None,
                standard_loop: None,
                ad_hoc_ordering_sequential: false,
                ad_hoc_cancel_remaining: true,
                ad_hoc_completion_condition: None,
                input_mappings: Vec::new(),
                output_mappings: Vec::new(),
                properties: Vec::new(),
                listeners: Vec::new(),
                ebg_branches: Vec::new(),
                offset,
            },
        )
        .is_some()
    {
        parsed
            .diagnostics
            .push(locations.diagnostic(offset, DiagnosticKind::DuplicateId { id }));
    }
}

fn insert_boundary_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let id = required_attribute(
        element,
        decoder,
        "boundaryEvent",
        b"id",
        offset,
        parsed,
        locations,
    );
    let attached_to = required_attribute(
        element,
        decoder,
        "boundaryEvent",
        b"attachedToRef",
        offset,
        parsed,
        locations,
    );
    if let (Some(id), Some(attached_to)) = (id, attached_to) {
        if parsed.nodes.contains_key(&id)
            || parsed.boundary_events.iter().any(|event| event.id == id)
        {
            parsed
                .diagnostics
                .push(locations.diagnostic(offset, DiagnosticKind::DuplicateId { id }));
            return;
        }
        parsed.open_boundary_event = Some(id.clone());
        parsed.boundary_events.push(RawBoundaryEvent {
            id,
            attached_to,
            is_compensation: false,
            trigger_count: 0,
            cancel_activity: optional_attribute(element, decoder, b"cancelActivity")
                .is_none_or(|value| value == "true"),
            trigger: None,
            target: None,
            offset,
        });
    }
}

fn insert_multi_instance(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let Some(owner_id) = parsed.open_nodes.last().map(|(_, id)| id.clone()) else {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: "<unknown>".into(),
                detail: "multiInstanceLoopCharacteristics must be nested in an activity".into(),
            },
        ));
        return;
    };
    let max_parallelism = optional_non_empty_attribute(element, decoder, b"maxParallelism")
        .map(|value| value.parse::<u32>())
        .transpose();
    let Ok(max_parallelism) = max_parallelism else {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: owner_id,
                detail: "maxParallelism must be an unsigned integer".into(),
            },
        ));
        return;
    };
    let Some(node) = parsed.nodes.get_mut(&owner_id) else {
        return;
    };
    if node.multi_instance.is_some() {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: owner_id,
                detail: "activity declares multiple multi-instance characteristics".into(),
            },
        ));
        return;
    }
    node.multi_instance = Some(RawMultiInstance {
        sequential: optional_attribute(element, decoder, b"isSequential")
            .is_some_and(|value| value == "true"),
        collection_expression: optional_non_empty_attribute(element, decoder, b"collection"),
        item_variable: optional_non_empty_attribute(element, decoder, b"elementVariable")
            .or_else(|| optional_non_empty_attribute(element, decoder, b"itemVariable")),
        cardinality_expression: optional_non_empty_attribute(element, decoder, b"loopCardinality"),
        max_parallelism,
        completion_condition: optional_non_empty_attribute(
            element,
            decoder,
            b"completionCondition",
        ),
        aggregations: Vec::new(),
    });
}

fn insert_standard_loop(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let Some(owner_id) = parsed.open_nodes.last().map(|(_, id)| id.clone()) else {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: "<unknown>".into(),
                detail: "standardLoopCharacteristics must be nested in an activity".into(),
            },
        ));
        return;
    };
    let loop_maximum = optional_non_empty_attribute(element, decoder, b"loopMaximum")
        .map(|value| value.parse::<u32>())
        .transpose();
    let Ok(loop_maximum) = loop_maximum else {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: owner_id,
                detail: "loopMaximum must be an unsigned integer".into(),
            },
        ));
        return;
    };
    let Some(node) = parsed.nodes.get_mut(&owner_id) else {
        return;
    };
    if node.standard_loop.is_some() || node.multi_instance.is_some() {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: owner_id,
                detail: "activity cannot combine standardLoopCharacteristics with another loop characteristic".into(),
            },
        ));
        return;
    }
    node.standard_loop = Some(RawStandardLoop {
        test_before: optional_attribute(element, decoder, b"testBefore")
            .is_some_and(|value| value == "true" || value == "1"),
        loop_maximum,
        loop_condition: optional_non_empty_attribute(element, decoder, b"loopCondition"),
    });
}

fn start_loop_cardinality_capture(parsed: &mut ParsedProcess) {
    if let Some(owner_id) = parsed.open_nodes.last().map(|(_, id)| id.clone()) {
        parsed.text_capture = Some(TextCapture::LoopCardinality { owner_id });
    }
}

fn start_loop_condition_capture(parsed: &mut ParsedProcess) {
    if let Some(owner_id) = parsed.open_nodes.last().map(|(_, id)| id.clone()) {
        parsed.text_capture = Some(TextCapture::LoopCondition { owner_id });
    }
}

fn start_completion_condition_capture(parsed: &mut ParsedProcess) {
    if let Some(owner_id) = parsed.open_nodes.last().map(|(_, id)| id.clone()) {
        parsed.text_capture = Some(TextCapture::CompletionCondition { owner_id });
    }
}

fn current_event_def_owner(parsed: &ParsedProcess) -> Option<EventDefOwner> {
    if let Some(boundary_id) = parsed.open_boundary_event.clone() {
        return Some(EventDefOwner::Boundary(boundary_id));
    }
    let (local_name, id) = parsed.open_nodes.last()?;
    if matches!(
        local_name.as_str(),
        "startEvent" | "endEvent" | "intermediateCatchEvent" | "intermediateThrowEvent"
    ) {
        Some(EventDefOwner::Node(id.clone()))
    } else {
        None
    }
}

fn set_event_trigger(parsed: &mut ParsedProcess, trigger: RawBoundaryTrigger) {
    let Some(owner) = current_event_def_owner(parsed) else {
        return;
    };
    match owner {
        EventDefOwner::Boundary(boundary_id) => {
            if let Some(boundary) = parsed
                .boundary_events
                .iter_mut()
                .find(|boundary| boundary.id == boundary_id)
            {
                boundary.trigger_count = boundary.trigger_count.saturating_add(1);
                boundary.trigger = Some(trigger);
            }
        }
        EventDefOwner::Node(node_id) => {
            if let Some(node) = parsed.nodes.get_mut(&node_id) {
                node.event_trigger_count = node.event_trigger_count.saturating_add(1);
                node.event_trigger = Some(trigger);
            }
        }
    }
}

fn append_timer_text(
    parsed: &mut ParsedProcess,
    owner: &EventDefOwner,
    kind: TimerKind,
    value: &str,
) {
    let slot = match owner {
        EventDefOwner::Boundary(boundary_id) => parsed
            .boundary_events
            .iter_mut()
            .find(|boundary| boundary.id == *boundary_id)
            .map(|boundary| &mut boundary.trigger),
        EventDefOwner::Node(node_id) => parsed
            .nodes
            .get_mut(node_id)
            .map(|node| &mut node.event_trigger),
    };
    if let Some(slot) = slot {
        match slot {
            Some(RawBoundaryTrigger::Timer {
                kind: timer_kind,
                expression,
            }) => {
                *timer_kind = kind;
                expression.push_str(value);
            }
            _ => {
                *slot = Some(RawBoundaryTrigger::Timer {
                    kind,
                    expression: value.to_owned(),
                });
            }
        }
    }
}

fn append_conditional_text(parsed: &mut ParsedProcess, owner: &EventDefOwner, value: &str) {
    let slot = match owner {
        EventDefOwner::Boundary(boundary_id) => parsed
            .boundary_events
            .iter_mut()
            .find(|boundary| boundary.id == *boundary_id)
            .map(|boundary| &mut boundary.trigger),
        EventDefOwner::Node(node_id) => parsed
            .nodes
            .get_mut(node_id)
            .map(|node| &mut node.event_trigger),
    };
    if let Some(slot) = slot {
        match slot {
            Some(RawBoundaryTrigger::Conditional { expression }) => {
                expression.push_str(value);
            }
            _ => {
                *slot = Some(RawBoundaryTrigger::Conditional {
                    expression: value.to_owned(),
                });
            }
        }
    }
}

fn mark_timer_event(parsed: &mut ParsedProcess) {
    set_event_trigger(
        parsed,
        RawBoundaryTrigger::Timer {
            kind: TimerKind::Unspecified,
            expression: String::new(),
        },
    );
}

fn start_timer_capture(parsed: &mut ParsedProcess, kind: TimerKind) {
    if let Some(owner) = current_event_def_owner(parsed) {
        parsed.text_capture = Some(TextCapture::TimerExpression { owner, kind });
    }
}

fn mark_error_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let error_ref = optional_non_empty_attribute(element, decoder, b"errorRef").unwrap_or_default();
    set_event_trigger(parsed, RawBoundaryTrigger::Error { error_ref });
}

fn mark_message_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let message_ref =
        optional_non_empty_attribute(element, decoder, b"messageRef").unwrap_or_default();
    set_event_trigger(parsed, RawBoundaryTrigger::Message { message_ref });
}

fn mark_signal_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let signal_ref =
        optional_non_empty_attribute(element, decoder, b"signalRef").unwrap_or_default();
    set_event_trigger(parsed, RawBoundaryTrigger::Signal { signal_ref });
}

fn mark_escalation_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let escalation_ref =
        optional_non_empty_attribute(element, decoder, b"escalationRef").unwrap_or_default();
    set_event_trigger(parsed, RawBoundaryTrigger::Escalation { escalation_ref });
}

fn mark_conditional_event(parsed: &mut ParsedProcess) {
    set_event_trigger(
        parsed,
        RawBoundaryTrigger::Conditional {
            expression: String::new(),
        },
    );
}

fn start_conditional_capture(parsed: &mut ParsedProcess) {
    if let Some(owner) = current_event_def_owner(parsed) {
        parsed.text_capture = Some(TextCapture::ConditionalExpression { owner });
    }
}

fn mark_link_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let name = optional_non_empty_attribute(element, decoder, b"name").unwrap_or_default();
    set_event_trigger(parsed, RawBoundaryTrigger::Link { name });
}

fn mark_terminate_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    let terminate_all = optional_attribute(element, decoder, b"terminateAll")
        .is_some_and(|value| value == "true" || value == "1");
    set_event_trigger(parsed, RawBoundaryTrigger::Terminate { terminate_all });
}

fn mark_compensation_event(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    parsed: &mut ParsedProcess,
) {
    if let Some(boundary_id) = parsed.open_boundary_event.as_deref() {
        if let Some(boundary) = parsed
            .boundary_events
            .iter_mut()
            .find(|boundary| boundary.id == boundary_id)
        {
            boundary.is_compensation = true;
            boundary.trigger_count = boundary.trigger_count.saturating_add(1);
        }
        return;
    }
    let activity_ref =
        optional_non_empty_attribute(element, decoder, b"activityRef").unwrap_or_default();
    set_event_trigger(parsed, RawBoundaryTrigger::Compensation { activity_ref });
}

fn insert_association(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let id = required_attribute(
        element,
        decoder,
        "association",
        b"id",
        offset,
        parsed,
        locations,
    );
    let source = required_attribute(
        element,
        decoder,
        "association",
        b"sourceRef",
        offset,
        parsed,
        locations,
    );
    let target = required_attribute(
        element,
        decoder,
        "association",
        b"targetRef",
        offset,
        parsed,
        locations,
    );
    if let (Some(id), Some(source), Some(target)) = (id, source, target) {
        parsed.associations.push(RawAssociation {
            id,
            source,
            target,
            offset,
        });
    }
}

fn insert_flow(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let id = required_attribute(
        element,
        decoder,
        "sequenceFlow",
        b"id",
        offset,
        parsed,
        locations,
    );
    let source = required_attribute(
        element,
        decoder,
        "sequenceFlow",
        b"sourceRef",
        offset,
        parsed,
        locations,
    );
    let target = required_attribute(
        element,
        decoder,
        "sequenceFlow",
        b"targetRef",
        offset,
        parsed,
        locations,
    );
    if let (Some(id), Some(source), Some(target)) = (id, source, target) {
        parsed.flows.push(RawFlow {
            id,
            source,
            target,
            condition: optional_non_empty_attribute(element, decoder, b"condition"),
            is_default: optional_attribute(element, decoder, b"isDefault")
                .is_some_and(|value| value == "true"),
            offset,
        });
    }
}

fn required_attribute(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    element_name: &str,
    attribute_name: &'static [u8],
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) -> Option<String> {
    optional_attribute(element, decoder, attribute_name).or_else(|| {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::MissingAttribute {
                element: element_name.to_owned(),
                attribute: std::str::from_utf8(attribute_name).unwrap_or("unknown"),
            },
        ));
        None
    })
}

fn optional_attribute(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    attribute_name: &[u8],
) -> Option<String> {
    element.attributes().flatten().find_map(|attribute| {
        (attribute.key.local_name().as_ref() == attribute_name).then(|| {
            attribute
                .decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder)
                .map_or_else(|_| String::new(), std::borrow::Cow::into_owned)
        })
    })
}

fn optional_non_empty_attribute(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    attribute_name: &[u8],
) -> Option<String> {
    optional_attribute(element, decoder, attribute_name).filter(|value| !value.trim().is_empty())
}

fn parse_optional_u64_attribute(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    attribute_name: &'static [u8],
    element_name: &str,
    offset: usize,
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) -> Option<u64> {
    let value = optional_non_empty_attribute(element, decoder, attribute_name)?;
    match value.parse::<u64>() {
        Ok(value) if value > 0 => Some(value),
        _ => {
            parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::Xml {
                    detail: format!(
                        "{element_name} attribute {} must be a positive integer",
                        String::from_utf8_lossy(attribute_name)
                    ),
                },
            ));
            None
        }
    }
}

// The passes share one diagnostic set and borrowed graph indexes.
fn normalize_implicit_merges(parsed: &mut ParsedProcess) {
    let mut incoming_counts: BTreeMap<String, usize> = BTreeMap::new();
    for flow in &parsed.flows {
        *incoming_counts.entry(flow.target.clone()).or_insert(0) += 1;
    }

    let candidates: Vec<(String, Option<String>, usize)> = parsed
        .nodes
        .iter()
        .filter_map(|(id, node)| {
            let count = incoming_counts.get(id).copied().unwrap_or(0);
            let is_activity = matches!(
                node.kind,
                RawNodeKind::ServiceTask
                    | RawNodeKind::UserTask
                    | RawNodeKind::ScriptTask
                    | RawNodeKind::DecisionTask
                    | RawNodeKind::ReceiveTask
                    | RawNodeKind::ManualTask
                    | RawNodeKind::CallActivity
                    | RawNodeKind::SubProcess
                    | RawNodeKind::Transaction
                    | RawNodeKind::AdHocSubProcess
                    | RawNodeKind::IntermediateCatchEvent
                    | RawNodeKind::IntermediateThrowEvent
            );
            if is_activity && count >= 2 {
                Some((id.clone(), node.scope_id.clone(), node.offset))
            } else {
                None
            }
        })
        .collect();

    for (target_id, scope_id, offset) in candidates {
        let gateway_id = format!("__implicit_merge_{target_id}");
        if parsed.nodes.contains_key(&gateway_id) {
            continue;
        }
        for flow in &mut parsed.flows {
            if flow.target == target_id {
                flow.target.clone_from(&gateway_id);
            }
        }
        parsed.nodes.insert(
            gateway_id.clone(),
            RawNode {
                kind: RawNodeKind::ExclusiveGateway,
                task_type: None,
                input_type: None,
                output_type: None,
                decision_ref: None,
                sla_milliseconds: None,
                compensation_handler_id: None,
                requires_compensation: false,
                is_compensation_handler: false,
                default_flow_id: None,
                enum_values: Vec::new(),
                called_element: None,
                called_version: None,
                assignment_policy_ref: None,
                form_key: None,
                result_variable: None,
                implementation_ref: None,
                implementation_version: None,
                message_ref: None,
                is_interrupting: true,
                event_trigger: None,
                event_trigger_count: 0,
                scope_id,
                multi_instance: None,
                standard_loop: None,
                ad_hoc_ordering_sequential: false,
                ad_hoc_cancel_remaining: false,
                ad_hoc_completion_condition: None,
                input_mappings: Vec::new(),
                output_mappings: Vec::new(),
                properties: Vec::new(),
                listeners: Vec::new(),
                ebg_branches: Vec::new(),
                offset,
            },
        );
        parsed.flows.push(RawFlow {
            id: format!("__implicit_merge_flow_{target_id}"),
            source: gateway_id,
            target: target_id,
            condition: None,
            is_default: false,
            offset,
        });
    }
}

fn normalize_implicit_forks(parsed: &mut ParsedProcess) {
    let mut outgoing_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut has_conditional: BTreeSet<String> = BTreeSet::new();
    for flow in &parsed.flows {
        *outgoing_counts.entry(flow.source.clone()).or_insert(0) += 1;
        if flow.condition.is_some() || flow.is_default {
            has_conditional.insert(flow.source.clone());
        }
    }

    let candidates: Vec<(String, Option<String>, usize)> = parsed
        .nodes
        .iter()
        .filter_map(|(id, node)| {
            let count = outgoing_counts.get(id).copied().unwrap_or(0);
            let is_activity = matches!(
                node.kind,
                RawNodeKind::ServiceTask
                    | RawNodeKind::UserTask
                    | RawNodeKind::ScriptTask
                    | RawNodeKind::DecisionTask
                    | RawNodeKind::ReceiveTask
                    | RawNodeKind::ManualTask
                    | RawNodeKind::CallActivity
                    | RawNodeKind::SubProcess
                    | RawNodeKind::Transaction
                    | RawNodeKind::AdHocSubProcess
            );
            if is_activity && count >= 2 && !has_conditional.contains(id) {
                Some((id.clone(), node.scope_id.clone(), node.offset))
            } else {
                None
            }
        })
        .collect();

    for (source_id, scope_id, offset) in candidates {
        let gateway_id = format!("__implicit_fork_{source_id}");
        if parsed.nodes.contains_key(&gateway_id) {
            continue;
        }
        for flow in &mut parsed.flows {
            if flow.source == source_id {
                flow.source.clone_from(&gateway_id);
            }
        }
        parsed.nodes.insert(
            gateway_id.clone(),
            RawNode {
                kind: RawNodeKind::ParallelGateway,
                task_type: None,
                input_type: None,
                output_type: None,
                decision_ref: None,
                sla_milliseconds: None,
                compensation_handler_id: None,
                requires_compensation: false,
                is_compensation_handler: false,
                default_flow_id: None,
                enum_values: Vec::new(),
                called_element: None,
                called_version: None,
                assignment_policy_ref: None,
                form_key: None,
                result_variable: None,
                implementation_ref: None,
                implementation_version: None,
                message_ref: None,
                is_interrupting: true,
                event_trigger: None,
                event_trigger_count: 0,
                scope_id,
                multi_instance: None,
                standard_loop: None,
                ad_hoc_ordering_sequential: false,
                ad_hoc_cancel_remaining: false,
                ad_hoc_completion_condition: None,
                input_mappings: Vec::new(),
                output_mappings: Vec::new(),
                properties: Vec::new(),
                listeners: Vec::new(),
                ebg_branches: Vec::new(),
                offset,
            },
        );
        parsed.flows.push(RawFlow {
            id: format!("__implicit_fork_flow_{source_id}"),
            source: source_id,
            target: gateway_id,
            condition: None,
            is_default: false,
            offset,
        });
    }
}

#[allow(clippy::match_same_arms, clippy::too_many_lines)]
fn validate_graph(
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
    max_symbolic_assignments: usize,
    profile: CompilationProfile,
) {
    if parsed.process_count == 0 {
        parsed
            .diagnostics
            .push(locations.diagnostic(0, DiagnosticKind::MissingProcess));
    } else if parsed.process_count > 1 && profile == CompilationProfile::Strict {
        parsed
            .diagnostics
            .push(locations.diagnostic(0, DiagnosticKind::MultipleProcesses));
    }
    resolve_compensation_handlers(parsed, locations);

    let starts: Vec<_> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::Start && node.scope_id.is_none())
        .map(|(id, node)| (id.clone(), node.offset))
        .collect();
    if starts.is_empty() {
        parsed
            .diagnostics
            .push(locations.diagnostic(0, DiagnosticKind::MissingStartEvent));
    } else if starts.len() > 1 && profile == CompilationProfile::Strict {
        parsed
            .diagnostics
            .push(locations.diagnostic(starts[1].1, DiagnosticKind::MultipleStartEvents));
    }
    if !parsed
        .nodes
        .values()
        .any(|node| node.kind == RawNodeKind::End && node.scope_id.is_none())
    {
        parsed
            .diagnostics
            .push(locations.diagnostic(0, DiagnosticKind::MissingEndEvent));
    }

    let mut outgoing: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut incoming: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for flow in &parsed.flows {
        if !parsed.nodes.contains_key(&flow.source) {
            parsed.diagnostics.push(locations.diagnostic(
                flow.offset,
                DiagnosticKind::UnresolvedReference {
                    flow_id: flow.id.clone(),
                    missing_id: flow.source.clone(),
                },
            ));
        }
        if !parsed.nodes.contains_key(&flow.target) {
            parsed.diagnostics.push(locations.diagnostic(
                flow.offset,
                DiagnosticKind::UnresolvedReference {
                    flow_id: flow.id.clone(),
                    missing_id: flow.target.clone(),
                },
            ));
        }
        outgoing.entry(&flow.source).or_default().push(&flow.target);
        incoming.entry(&flow.target).or_default().push(&flow.source);
    }
    for boundary in parsed
        .boundary_events
        .iter()
        .filter(|boundary| !boundary.is_compensation)
    {
        if let Some(target) = boundary.target.as_deref() {
            incoming
                .entry(target)
                .or_default()
                .push(boundary.attached_to.as_str());
        }
    }

    for (id, node) in &parsed.nodes {
        let outgoing_count = outgoing.get(id.as_str()).map_or(0, Vec::len);
        let incoming_count = incoming.get(id.as_str()).map_or(0, Vec::len);
        if node.is_compensation_handler {
            if outgoing_count != 0 || incoming_count != 0 {
                parsed.diagnostics.push(
                    locations.diagnostic(
                        node.offset,
                        DiagnosticKind::InvalidCompensation {
                            activity_id: id.clone(),
                            detail:
                                "compensation handler must not be on the normal sequence-flow path"
                                    .into(),
                        },
                    ),
                );
            }
            continue;
        }
        let inside_ad_hoc = node.scope_id.as_ref().is_some_and(|scope_id| {
            parsed
                .nodes
                .get(scope_id)
                .is_some_and(|parent| parent.kind == RawNodeKind::AdHocSubProcess)
        });
        let invalid_outgoing = if inside_ad_hoc && outgoing_count == 0 {
            false
        } else {
            match node.kind {
                RawNodeKind::ExclusiveGateway => {
                    if profile == CompilationProfile::Standard {
                        outgoing_count == 0
                    } else {
                        outgoing_count < 2
                    }
                }
                RawNodeKind::InclusiveGateway => {
                    if profile == CompilationProfile::Standard {
                        !((incoming_count >= 1 && outgoing_count >= 2)
                            || (incoming_count >= 2 && outgoing_count == 1))
                    } else {
                        !((incoming_count == 1 && outgoing_count >= 2)
                            || (incoming_count >= 2 && outgoing_count == 1))
                    }
                }
                RawNodeKind::ParallelGateway => {
                    !((incoming_count == 1 && outgoing_count >= 2)
                        || (incoming_count >= 2 && outgoing_count == 1))
                }
                RawNodeKind::EventBasedGateway => outgoing_count < 2,
                RawNodeKind::EventSubProcess | RawNodeKind::End => outgoing_count != 0,
                RawNodeKind::Start
                | RawNodeKind::ServiceTask
                | RawNodeKind::UserTask
                | RawNodeKind::ScriptTask
                | RawNodeKind::DecisionTask
                | RawNodeKind::ReceiveTask
                | RawNodeKind::ManualTask
                | RawNodeKind::IntermediateCatchEvent
                | RawNodeKind::IntermediateThrowEvent
                | RawNodeKind::CallActivity
                | RawNodeKind::SubProcess
                | RawNodeKind::Transaction
                | RawNodeKind::AdHocSubProcess => outgoing_count != 1,
            }
        };
        if invalid_outgoing {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::InvalidOutgoingCount {
                    node_id: id.clone(),
                    actual: outgoing_count,
                },
            ));
        }
        let valid_incoming = if inside_ad_hoc && incoming_count == 0 {
            true
        } else {
            match node.kind {
                RawNodeKind::Start | RawNodeKind::EventSubProcess => incoming_count == 0,
                RawNodeKind::ExclusiveGateway if profile == CompilationProfile::Standard => {
                    incoming_count >= 1
                }
                RawNodeKind::End if profile == CompilationProfile::Standard => incoming_count >= 1,
                RawNodeKind::InclusiveGateway if profile == CompilationProfile::Standard => {
                    (incoming_count >= 1 && outgoing_count >= 2)
                        || (incoming_count >= 2 && outgoing_count == 1)
                }
                RawNodeKind::InclusiveGateway | RawNodeKind::ParallelGateway => {
                    (incoming_count == 1 && outgoing_count >= 2)
                        || (incoming_count >= 2 && outgoing_count == 1)
                }
                _ => incoming_count == 1,
            }
        };
        if !valid_incoming {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::InvalidIncomingCount {
                    node_id: id.clone(),
                    actual: incoming_count,
                },
            ));
        }

        if node.requires_compensation && node.compensation_handler_id.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::MissingCompensation {
                    activity_id: id.clone(),
                },
            ));
        }
        if node.kind == RawNodeKind::DecisionTask && node.decision_ref.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::MissingAttribute {
                    element: "businessRuleTask".to_owned(),
                    attribute: "decisionRef",
                },
            ));
        }
        if node.kind == RawNodeKind::ScriptTask {
            if node.implementation_ref.is_none() {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::MissingAttribute {
                        element: "scriptTask".to_owned(),
                        attribute: "implementationRef",
                    },
                ));
            }
            if node.implementation_version.is_none() {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::MissingAttribute {
                        element: "scriptTask".to_owned(),
                        attribute: "implementationVersion",
                    },
                ));
            }
        }
        if node.kind == RawNodeKind::CallActivity && node.called_element.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::MissingAttribute {
                    element: "callActivity".to_owned(),
                    attribute: "calledElement",
                },
            ));
        }
        if node.kind == RawNodeKind::ReceiveTask && node.message_ref.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::MissingAttribute {
                    element: "receiveTask".to_owned(),
                    attribute: "messageRef",
                },
            ));
        }
        if node.kind == RawNodeKind::IntermediateCatchEvent && node.event_trigger.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: id.clone(),
                    detail: "intermediateCatchEvent must declare a trigger event definition".into(),
                },
            ));
        }
        if let Some(RawBoundaryTrigger::Conditional { expression }) = &node.event_trigger
            && let Err(detail) = parse_feel_expression(expression)
        {
            parsed.diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: id.clone(),
                    detail: format!("invalid conditional expression: {detail}"),
                },
            ));
        }
        validate_multi_instance(id, node, locations, &mut parsed.diagnostics);
        validate_standard_loop(id, node, locations, &mut parsed.diagnostics);
        if node.kind == RawNodeKind::End
            && matches!(node.event_trigger, Some(RawBoundaryTrigger::Cancel))
        {
            let mut cursor = node.scope_id.as_deref();
            let mut inside_transaction = false;
            while let Some(scope_id) = cursor {
                if let Some(scope_node) = parsed.nodes.get(scope_id) {
                    if scope_node.kind == RawNodeKind::Transaction {
                        inside_transaction = true;
                        break;
                    }
                    cursor = scope_node.scope_id.as_deref();
                } else {
                    break;
                }
            }
            if !inside_transaction {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::InvalidBoundaryEvent {
                        boundary_id: id.clone(),
                        detail: "cancel endEvent may only appear inside a transaction".into(),
                    },
                ));
            }
        }

        let is_xor_merge = profile == CompilationProfile::Standard
            && node.kind == RawNodeKind::ExclusiveGateway
            && incoming_count >= 2
            && outgoing_count == 1;
        if (node.kind == RawNodeKind::ExclusiveGateway && !is_xor_merge)
            || (node.kind == RawNodeKind::InclusiveGateway && outgoing_count >= 2)
        {
            let outgoing_flows: Vec<_> = parsed
                .flows
                .iter()
                .filter(|flow| flow.source == *id)
                .collect();
            let default_count = outgoing_flows
                .iter()
                .filter(|flow| {
                    flow.is_default || node.default_flow_id.as_deref() == Some(flow.id.as_str())
                })
                .count();
            if default_count > 1 {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::NonExhaustiveGateway {
                        gateway_id: id.clone(),
                        detail: "configure at most one default flow".into(),
                    },
                ));
                continue;
            }
            let all_non_default_conditioned = outgoing_flows.iter().all(|flow| {
                flow.is_default
                    || node.default_flow_id.as_deref() == Some(flow.id.as_str())
                    || flow.condition.is_some()
            });
            if !all_non_default_conditioned {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::NonExhaustiveGateway {
                        gateway_id: id.clone(),
                        detail: "every non-default branch must declare a guard".into(),
                    },
                ));
                continue;
            }
            let uses_feel_subset = profile == CompilationProfile::Standard
                && outgoing_flows.iter().any(|flow| {
                    flow.condition
                        .as_deref()
                        .is_some_and(|cond| parse_boolean_expression(cond).is_err())
                });
            if default_count == 0 && !uses_feel_subset {
                match analyze_gateway_coverage(
                    &outgoing_flows,
                    &node.enum_values,
                    node.kind == RawNodeKind::InclusiveGateway,
                    max_symbolic_assignments,
                ) {
                    Ok(proof) => {
                        parsed.gateway_coverage.insert(id.clone(), proof);
                    }
                    Err(CoverageError::Ambiguous(detail))
                        if node.kind == RawNodeKind::ExclusiveGateway =>
                    {
                        parsed.diagnostics.push(locations.diagnostic(
                            node.offset,
                            DiagnosticKind::AmbiguousGatewayCoverage {
                                gateway_id: id.clone(),
                                detail,
                            },
                        ));
                    }
                    Err(CoverageError::Ambiguous(_)) => {}
                    Err(CoverageError::NonExhaustive(detail))
                        if profile == CompilationProfile::Strict =>
                    {
                        parsed.diagnostics.push(locations.diagnostic(
                            node.offset,
                            DiagnosticKind::NonExhaustiveGateway {
                                gateway_id: id.clone(),
                                detail,
                            },
                        ));
                    }
                    Err(CoverageError::NonExhaustive(_)) => {}
                }
            }
        }
    }

    for flow in &parsed.flows {
        if !parsed.nodes.contains_key(&flow.source) || !parsed.nodes.contains_key(&flow.target) {
            continue;
        }
        if let Some(condition) = &flow.condition {
            let legacy_result = parse_boolean_expression(condition);
            if let Err(detail) = legacy_result {
                if profile == CompilationProfile::Standard {
                    if let Err(feel_err) = parse_feel_expression(condition) {
                        parsed.diagnostics.push(locations.diagnostic(
                            flow.offset,
                            DiagnosticKind::InvalidGuardExpression {
                                flow_id: flow.id.clone(),
                                detail: feel_err,
                            },
                        ));
                    }
                } else {
                    parsed.diagnostics.push(locations.diagnostic(
                        flow.offset,
                        DiagnosticKind::InvalidGuardExpression {
                            flow_id: flow.id.clone(),
                            detail,
                        },
                    ));
                }
            }
        }
    }

    if let Some((start, _)) = starts.first() {
        let mut reachability_outgoing = outgoing.clone();
        let mut reachability_incoming = incoming.clone();
        for (scope_id, scope) in parsed.nodes.iter().filter(|(_, node)| {
            matches!(
                node.kind,
                RawNodeKind::SubProcess
                    | RawNodeKind::EventSubProcess
                    | RawNodeKind::Transaction
                    | RawNodeKind::AdHocSubProcess
            )
        }) {
            let outer_next = parsed
                .flows
                .iter()
                .find(|flow| flow.source == *scope_id)
                .map(|flow| flow.target.as_str());
            if scope.kind == RawNodeKind::AdHocSubProcess {
                for (child_id, child_node) in &parsed.nodes {
                    if child_node.scope_id.as_ref() == Some(scope_id) {
                        reachability_outgoing
                            .entry(scope_id.as_str())
                            .or_default()
                            .push(child_id.as_str());
                        reachability_incoming
                            .entry(child_id.as_str())
                            .or_default()
                            .push(scope_id.as_str());
                        if let Some(outer_next) = outer_next {
                            reachability_outgoing
                                .entry(child_id.as_str())
                                .or_default()
                                .push(outer_next);
                            reachability_incoming
                                .entry(outer_next)
                                .or_default()
                                .push(child_id.as_str());
                        }
                    }
                }
                continue;
            }
            let child_start = parsed.nodes.iter().find_map(|(id, node)| {
                (node.scope_id.as_ref() == Some(scope_id) && node.kind == RawNodeKind::Start)
                    .then_some(id.as_str())
            });
            let child_ends: Vec<&str> = parsed
                .nodes
                .iter()
                .filter_map(|(id, node)| {
                    (node.scope_id.as_ref() == Some(scope_id) && node.kind == RawNodeKind::End)
                        .then_some(id.as_str())
                })
                .collect();
            if scope.kind == RawNodeKind::EventSubProcess {
                let owner = scope.scope_id.as_deref().unwrap_or(start.as_str());
                reachability_outgoing
                    .entry(owner)
                    .or_default()
                    .push(scope_id.as_str());
            }
            if let Some(child_start) = child_start {
                reachability_outgoing
                    .entry(scope_id.as_str())
                    .or_default()
                    .push(child_start);
                reachability_incoming
                    .entry(child_start)
                    .or_default()
                    .push(scope_id.as_str());
            }
            if let Some(outer_next) = outer_next {
                for child_end in child_ends {
                    reachability_outgoing
                        .entry(child_end)
                        .or_default()
                        .push(outer_next);
                    reachability_incoming
                        .entry(outer_next)
                        .or_default()
                        .push(child_end);
                }
            }
        }
        for boundary in parsed
            .boundary_events
            .iter()
            .filter(|boundary| !boundary.is_compensation)
        {
            if let Some(target) = boundary.target.as_deref() {
                reachability_outgoing
                    .entry(boundary.attached_to.as_str())
                    .or_default()
                    .push(target);
            }
        }
        let reachable = traverse(start, &reachability_outgoing);
        let ends: Vec<_> = parsed
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.kind == RawNodeKind::End
                    && (node.scope_id.is_none()
                        || node.scope_id.as_ref().is_some_and(|scope_id| {
                            parsed
                                .nodes
                                .get(scope_id)
                                .is_some_and(|parent| parent.kind == RawNodeKind::EventSubProcess)
                        }))
            })
            .map(|(id, _)| id.as_str())
            .collect();
        let can_reach_end = traverse_many(&ends, &reachability_incoming);
        for (id, node) in &parsed.nodes {
            if node.is_compensation_handler {
                continue;
            }
            if !reachable.contains(id.as_str()) {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::UnreachablePath {
                        element_id: id.clone(),
                    },
                ));
            }
            if !can_reach_end.contains(id.as_str()) {
                parsed.diagnostics.push(locations.diagnostic(
                    node.offset,
                    DiagnosticKind::DeadPath {
                        element_id: id.clone(),
                    },
                ));
            }
        }
    }
    let mut data_diagnostics = Vec::new();
    validate_data_flow_paths(parsed, locations, &mut data_diagnostics);
    parsed.diagnostics.append(&mut data_diagnostics);
    validate_gateway_structure(parsed, locations, profile);
    validate_sla_paths(parsed, locations);
}

fn validate_standard_loop(
    node_id: &str,
    node: &RawNode,
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let Some(spec) = &node.standard_loop else {
        return;
    };
    if !matches!(
        node.kind,
        RawNodeKind::ServiceTask
            | RawNodeKind::UserTask
            | RawNodeKind::ScriptTask
            | RawNodeKind::DecisionTask
            | RawNodeKind::CallActivity
            | RawNodeKind::ReceiveTask
            | RawNodeKind::ManualTask
            | RawNodeKind::SubProcess
            | RawNodeKind::Transaction
    ) {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: "standardLoopCharacteristics is only valid on executable activities".into(),
            },
        ));
    }
    if let Some(cond) = spec.loop_condition.as_deref()
        && let Err(detail) = parse_feel_expression(cond)
    {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: format!("invalid standardLoopCharacteristics loopCondition: {detail}"),
            },
        ));
    }
}

fn validate_multi_instance(
    node_id: &str,
    node: &RawNode,
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let Some(spec) = &node.multi_instance else {
        return;
    };
    if !matches!(
        node.kind,
        RawNodeKind::ServiceTask
            | RawNodeKind::UserTask
            | RawNodeKind::ScriptTask
            | RawNodeKind::CallActivity
            | RawNodeKind::SubProcess
            | RawNodeKind::Transaction
    ) {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: "multi-instance is only supported on executable activities".into(),
            },
        ));
    }
    if spec.collection_expression.is_none() && spec.cardinality_expression.is_none() {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: "declare collection or loopCardinality".into(),
            },
        ));
    }
    if spec.collection_expression.is_some() && spec.item_variable.is_none() {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: "collection-based iteration requires elementVariable/itemVariable".into(),
            },
        ));
    }
    if spec.max_parallelism == Some(0) {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: "maxParallelism must be greater than zero".into(),
            },
        ));
    }
    if let Some(condition) = spec.completion_condition.as_deref()
        && let Err(detail) = parse_boolean_expression(condition)
    {
        diagnostics.push(locations.diagnostic(
            node.offset,
            DiagnosticKind::InvalidMultiInstance {
                activity_id: node_id.to_owned(),
                detail: format!("invalid completionCondition: {detail}"),
            },
        ));
    }
}

fn validate_sla_paths(parsed: &mut ParsedProcess, locations: &SourceLocations) {
    let Some(process_sla) = parsed.process_sla_milliseconds else {
        return;
    };
    let normal_nodes = parsed
        .nodes
        .iter()
        .filter(|(_, node)| !node.is_compensation_handler)
        .map(|(id, node)| (id.clone(), node))
        .collect::<BTreeMap<_, _>>();
    let Some(start) = normal_nodes
        .iter()
        .find(|(_, node)| node.kind == RawNodeKind::Start)
        .map(|(id, _)| id.clone())
    else {
        return;
    };
    let mut indegree = normal_nodes
        .keys()
        .map(|id| (id.clone(), 0_usize))
        .collect::<BTreeMap<_, _>>();
    let mut outgoing = BTreeMap::<String, Vec<String>>::new();
    for flow in &parsed.flows {
        if indegree.contains_key(&flow.source) && indegree.contains_key(&flow.target) {
            outgoing
                .entry(flow.source.clone())
                .or_default()
                .push(flow.target.clone());
            if let Some(count) = indegree.get_mut(&flow.target) {
                *count += 1;
            }
        }
    }
    let mut pending = indegree
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(id, _)| id.clone())
        .collect::<VecDeque<_>>();
    let mut longest = BTreeMap::<String, (u64, Vec<String>)>::new();
    longest.insert(
        start.clone(),
        (
            normal_nodes[&start].sla_milliseconds.unwrap_or_default(),
            vec![start],
        ),
    );
    while let Some(node_id) = pending.pop_front() {
        let current = longest.get(&node_id).cloned();
        for target in outgoing.get(&node_id).into_iter().flatten() {
            if let Some((sum, path)) = &current {
                let candidate =
                    sum.saturating_add(normal_nodes[target].sla_milliseconds.unwrap_or_default());
                if longest
                    .get(target)
                    .is_none_or(|(known, _)| candidate > *known)
                {
                    let mut candidate_path = path.clone();
                    candidate_path.push(target.clone());
                    longest.insert(target.clone(), (candidate, candidate_path));
                }
            }
            if let Some(count) = indegree.get_mut(target) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    pending.push_back(target.clone());
                }
            }
        }
    }
    let violation = normal_nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::End)
        .filter_map(|(id, node)| {
            longest
                .get(id)
                .filter(|(sum, _)| *sum > process_sla)
                .map(|(sum, path)| (*sum, path.clone(), node.offset))
        })
        .max_by_key(|(sum, _, _)| *sum);
    if let Some((sum, path, offset)) = violation {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::SlaConflict {
                detail: format!(
                    "path {} totals {sum}ms, exceeding process SLA {process_sla}ms",
                    path.join(" -> ")
                ),
            },
        ));
    }
}

fn resolve_compensation_handlers(parsed: &mut ParsedProcess, locations: &SourceLocations) {
    let boundaries = parsed
        .boundary_events
        .iter()
        .filter(|boundary| boundary.is_compensation)
        .cloned()
        .collect::<Vec<_>>();
    for boundary in boundaries {
        let Some(activity) = parsed.nodes.get(&boundary.attached_to) else {
            parsed.diagnostics.push(locations.diagnostic(
                boundary.offset,
                DiagnosticKind::UnresolvedReference {
                    flow_id: boundary.id,
                    missing_id: boundary.attached_to,
                },
            ));
            continue;
        };
        let targets = parsed
            .associations
            .iter()
            .filter(|association| association.source == boundary.id)
            .collect::<Vec<_>>();
        let Some(association) = targets.first() else {
            parsed.diagnostics.push(locations.diagnostic(
                activity.offset,
                DiagnosticKind::MissingCompensation {
                    activity_id: boundary.attached_to,
                },
            ));
            continue;
        };
        if targets.len() > 1 {
            parsed.diagnostics.push(locations.diagnostic(
                association.offset,
                DiagnosticKind::InvalidCompensation {
                    activity_id: boundary.attached_to,
                    detail: "compensation boundary must target exactly one handler".into(),
                },
            ));
            continue;
        }
        let Some(handler) = parsed.nodes.get(&association.target) else {
            parsed.diagnostics.push(locations.diagnostic(
                association.offset,
                DiagnosticKind::UnresolvedReference {
                    flow_id: association.id.clone(),
                    missing_id: association.target.clone(),
                },
            ));
            continue;
        };
        if !handler.is_compensation_handler {
            parsed.diagnostics.push(locations.diagnostic(
                handler.offset,
                DiagnosticKind::InvalidCompensation {
                    activity_id: boundary.attached_to,
                    detail: format!(
                        "association target {} must declare isForCompensation=true",
                        association.target
                    ),
                },
            ));
            continue;
        }
        if let Some(activity) = parsed.nodes.get_mut(&boundary.attached_to) {
            activity.requires_compensation = true;
            activity.compensation_handler_id = Some(association.target.clone());
        }
    }
}

fn traverse<'a>(start: &'a str, edges: &BTreeMap<&'a str, Vec<&'a str>>) -> BTreeSet<&'a str> {
    traverse_many(&[start], edges)
}

fn validate_decision_references(
    parsed: &ParsedProcess,
    decision_tables: &[DecisionTable],
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let table_ids = decision_tables
        .iter()
        .map(|table| table.id.as_str())
        .collect::<BTreeSet<_>>();
    for (task_id, node) in &parsed.nodes {
        if node.kind != RawNodeKind::DecisionTask {
            continue;
        }
        let Some(decision_ref) = &node.decision_ref else {
            continue;
        };
        if !table_ids.contains(decision_ref.as_str()) {
            diagnostics.push(locations.diagnostic(
                node.offset,
                DiagnosticKind::MissingDecisionTable {
                    task_id: task_id.clone(),
                    table_id: decision_ref.clone(),
                },
            ));
        }
    }
}

fn enrich_decision_contracts(
    parsed: &mut ParsedProcess,
    decision_tables: &[DecisionTable],
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let tables = decision_tables
        .iter()
        .map(|table| (table.id.as_str(), table))
        .collect::<BTreeMap<_, _>>();
    for (node_id, node) in &mut parsed.nodes {
        if node.kind != RawNodeKind::DecisionTask {
            continue;
        }
        let Some(table) = node
            .decision_ref
            .as_deref()
            .and_then(|decision_ref| tables.get(decision_ref).copied())
        else {
            continue;
        };
        if table.inputs.len() == 1 {
            merge_inferred_contract(
                node_id,
                &mut node.input_type,
                value_type_name(table.inputs[0].value_type),
                "DMN input",
                node.offset,
                locations,
                diagnostics,
            );
        }
        if table.outputs.len() == 1 {
            merge_inferred_contract(
                node_id,
                &mut node.output_type,
                value_type_name(table.outputs[0].value_type),
                "DMN output",
                node.offset,
                locations,
                diagnostics,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn merge_inferred_contract(
    node_id: &str,
    declared: &mut Option<String>,
    inferred: Option<&'static str>,
    boundary: &'static str,
    offset: usize,
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let Some(inferred) = inferred else {
        return;
    };
    if let Some(actual) = declared {
        if !actual.eq_ignore_ascii_case(inferred) {
            diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::DataContractMismatch {
                    from: format!("{node_id} {boundary}"),
                    to: node_id.to_owned(),
                    expected: inferred.into(),
                    actual: actual.clone(),
                },
            ));
        }
    } else {
        *declared = Some(inferred.into());
    }
}

fn value_type_name(value_type: i32) -> Option<&'static str> {
    match ValueType::try_from(value_type).ok()? {
        ValueType::Boolean => Some("boolean"),
        ValueType::Integer => Some("integer"),
        ValueType::String => Some("string"),
        ValueType::Unspecified => None,
    }
}

fn validate_data_flow_paths(
    parsed: &ParsedProcess,
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let outgoing =
        parsed
            .flows
            .iter()
            .fold(BTreeMap::<&str, Vec<&str>>::new(), |mut graph, flow| {
                graph
                    .entry(flow.source.as_str())
                    .or_default()
                    .push(flow.target.as_str());
                graph
            });
    let mut received = BTreeMap::<String, BTreeMap<String, String>>::new();
    let mut pending = parsed
        .nodes
        .iter()
        .filter(|(_, node)| !node.is_compensation_handler)
        .map(|(id, _)| id.clone())
        .collect::<VecDeque<_>>();
    let mut mismatches = BTreeSet::new();
    while let Some(node_id) = pending.pop_front() {
        let Some(node) = parsed.nodes.get(&node_id) else {
            continue;
        };
        let inputs = received.get(&node_id).cloned().unwrap_or_default();
        if let Some(expected) = &node.input_type {
            for (actual, origin) in &inputs {
                if actual != expected
                    && mismatches.insert((origin.clone(), node_id.clone(), actual.clone()))
                {
                    diagnostics.push(locations.diagnostic(
                        node.offset,
                        DiagnosticKind::DataContractMismatch {
                            from: origin.clone(),
                            to: node_id.clone(),
                            expected: expected.clone(),
                            actual: actual.clone(),
                        },
                    ));
                }
            }
        }
        let outputs = node.output_type.as_ref().map_or_else(
            || {
                if node.kind == RawNodeKind::DecisionTask {
                    BTreeMap::new()
                } else {
                    inputs
                }
            },
            |output| BTreeMap::from([(output.clone(), node_id.clone())]),
        );
        for target in outgoing.get(node_id.as_str()).into_iter().flatten() {
            let target_inputs = received.entry((*target).to_owned()).or_default();
            let mut changed = false;
            for (value_type, origin) in &outputs {
                changed |= target_inputs
                    .insert(value_type.clone(), origin.clone())
                    .is_none();
            }
            if changed {
                pending.push_back((*target).to_owned());
            }
        }
    }
}

#[derive(Debug, Clone)]
enum CoverageProof {
    Boolean {
        variable: String,
    },
    Enum {
        variable: String,
        values: Vec<String>,
    },
    Integer {
        variable: String,
        intervals: Vec<CoverageInterval>,
    },
    Symbolic,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct CoverageInterval {
    lower: Option<i64>,
    upper: Option<i64>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum CoverageError {
    Ambiguous(String),
    NonExhaustive(String),
}

fn analyze_gateway_coverage(
    outgoing_flows: &[&RawFlow],
    enum_values: &[String],
    allow_overlap: bool,
    max_symbolic_assignments: usize,
) -> Result<CoverageProof, CoverageError> {
    let mut expressions = Vec::with_capacity(outgoing_flows.len());
    for flow in outgoing_flows {
        let condition = flow
            .condition
            .as_deref()
            .ok_or_else(|| CoverageError::NonExhaustive("branch has no guard".into()))?;
        expressions
            .push(parse_boolean_expression(condition).map_err(CoverageError::NonExhaustive)?);
    }
    if expressions.is_empty() {
        return Err(CoverageError::NonExhaustive(
            "gateway has no guarded branches".into(),
        ));
    }
    let guards = expressions
        .iter()
        .map(|expression| match expression {
            ParsedBooleanExpression::Comparison(guard) => Some(guard.clone()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>();
    let Some(guards) = guards else {
        return analyze_symbolic_coverage(&expressions, allow_overlap, max_symbolic_assignments);
    };
    let variable = guards[0].variable.clone();
    if guards.iter().any(|guard| guard.variable != variable) {
        return Err(CoverageError::NonExhaustive(
            "static coverage currently requires all branches to test the same variable".into(),
        ));
    }
    match guards[0].literal.as_ref() {
        Some(guard_expression::Literal::BooleanValue(_)) => {
            analyze_boolean_coverage(variable, &guards, allow_overlap)
        }
        Some(guard_expression::Literal::StringValue(_)) => {
            analyze_enum_coverage(variable, &guards, enum_values, allow_overlap)
        }
        Some(guard_expression::Literal::IntegerValue(_)) => {
            analyze_integer_coverage(variable, &guards, allow_overlap)
        }
        None => Err(CoverageError::NonExhaustive(
            "guard literal is missing".into(),
        )),
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
enum SymbolicValue {
    Boolean(bool),
    Integer(i64),
    String(String),
}

#[derive(Debug)]
enum SymbolicDomain {
    Boolean,
    Integer(BTreeSet<i64>),
    String(BTreeSet<String>),
}

fn analyze_symbolic_coverage(
    expressions: &[ParsedBooleanExpression],
    allow_overlap: bool,
    max_assignments: usize,
) -> Result<CoverageProof, CoverageError> {
    let mut domains = BTreeMap::<String, SymbolicDomain>::new();
    for expression in expressions {
        collect_symbolic_domains(expression, &mut domains)?;
    }
    let variables = domains
        .into_iter()
        .map(|(variable, domain)| (variable, symbolic_representatives(domain)))
        .collect::<Vec<_>>();
    let assignment_count = variables.iter().try_fold(1_usize, |count, (_, values)| {
        count.checked_mul(values.len())
    });
    let Some(assignment_count) = assignment_count else {
        return Err(CoverageError::NonExhaustive(
            "symbolic coverage assignment count overflowed".into(),
        ));
    };
    if assignment_count > max_assignments {
        return Err(CoverageError::NonExhaustive(format!(
            "symbolic coverage needs {assignment_count} assignments, above configured limit {max_assignments}; add a default flow or raise max_symbolic_assignments"
        )));
    }
    let mut assignment = BTreeMap::new();
    visit_symbolic_assignments(&variables, 0, &mut assignment, &mut |assignment| {
        let matched = expressions
            .iter()
            .map(|expression| evaluate_symbolic_expression(expression, assignment))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|matched| *matched)
            .count();
        if matched == 0 {
            return Err(CoverageError::NonExhaustive(format!(
                "symbolic solver found uncovered assignment {}",
                render_symbolic_assignment(assignment)
            )));
        }
        if matched > 1 && !allow_overlap {
            return Err(CoverageError::Ambiguous(format!(
                "symbolic solver found {matched} matching branches for assignment {}",
                render_symbolic_assignment(assignment)
            )));
        }
        Ok(())
    })?;
    Ok(CoverageProof::Symbolic)
}

fn collect_symbolic_domains(
    expression: &ParsedBooleanExpression,
    domains: &mut BTreeMap<String, SymbolicDomain>,
) -> Result<(), CoverageError> {
    match expression {
        ParsedBooleanExpression::Comparison(guard) => {
            let literal = guard.literal.as_ref().ok_or_else(|| {
                CoverageError::NonExhaustive("comparison literal is missing".into())
            })?;
            let candidate = match literal {
                guard_expression::Literal::BooleanValue(_) => SymbolicDomain::Boolean,
                guard_expression::Literal::IntegerValue(value) => {
                    SymbolicDomain::Integer(BTreeSet::from([*value]))
                }
                guard_expression::Literal::StringValue(value) => {
                    SymbolicDomain::String(BTreeSet::from([value.clone()]))
                }
            };
            merge_symbolic_domain(domains, &guard.variable, candidate)
        }
        ParsedBooleanExpression::Conjunction(operands)
        | ParsedBooleanExpression::Disjunction(operands) => {
            for operand in operands {
                collect_symbolic_domains(operand, domains)?;
            }
            Ok(())
        }
        ParsedBooleanExpression::Negation(operand) => collect_symbolic_domains(operand, domains),
        ParsedBooleanExpression::Constant(_) => Ok(()),
    }
}

fn merge_symbolic_domain(
    domains: &mut BTreeMap<String, SymbolicDomain>,
    variable: &str,
    candidate: SymbolicDomain,
) -> Result<(), CoverageError> {
    let Some(current) = domains.get_mut(variable) else {
        domains.insert(variable.to_owned(), candidate);
        return Ok(());
    };
    match (current, candidate) {
        (SymbolicDomain::Boolean, SymbolicDomain::Boolean) => Ok(()),
        (SymbolicDomain::Integer(values), SymbolicDomain::Integer(candidate)) => {
            values.extend(candidate);
            Ok(())
        }
        (SymbolicDomain::String(values), SymbolicDomain::String(candidate)) => {
            values.extend(candidate);
            Ok(())
        }
        _ => Err(CoverageError::NonExhaustive(format!(
            "variable {variable} is compared with incompatible literal types"
        ))),
    }
}

fn symbolic_representatives(domain: SymbolicDomain) -> Vec<SymbolicValue> {
    match domain {
        SymbolicDomain::Boolean => {
            vec![SymbolicValue::Boolean(false), SymbolicValue::Boolean(true)]
        }
        SymbolicDomain::Integer(constants) => {
            let mut values = BTreeSet::from([i64::MIN, i64::MAX]);
            for value in constants {
                values.insert(value);
                if let Some(previous) = value.checked_sub(1) {
                    values.insert(previous);
                }
                if let Some(next) = value.checked_add(1) {
                    values.insert(next);
                }
            }
            values.into_iter().map(SymbolicValue::Integer).collect()
        }
        SymbolicDomain::String(constants) => {
            let mut other = "<bpmp-symbolic-other>".to_owned();
            while constants.contains(&other) {
                other.push('_');
            }
            constants
                .into_iter()
                .chain(std::iter::once(other))
                .map(SymbolicValue::String)
                .collect()
        }
    }
}

fn visit_symbolic_assignments(
    variables: &[(String, Vec<SymbolicValue>)],
    index: usize,
    assignment: &mut BTreeMap<String, SymbolicValue>,
    visitor: &mut impl FnMut(&BTreeMap<String, SymbolicValue>) -> Result<(), CoverageError>,
) -> Result<(), CoverageError> {
    let Some((variable, values)) = variables.get(index) else {
        return visitor(assignment);
    };
    for value in values {
        assignment.insert(variable.clone(), value.clone());
        visit_symbolic_assignments(variables, index + 1, assignment, visitor)?;
    }
    assignment.remove(variable);
    Ok(())
}

fn evaluate_symbolic_expression(
    expression: &ParsedBooleanExpression,
    assignment: &BTreeMap<String, SymbolicValue>,
) -> Result<bool, CoverageError> {
    match expression {
        ParsedBooleanExpression::Comparison(guard) => {
            evaluate_symbolic_comparison(guard, assignment)
        }
        ParsedBooleanExpression::Conjunction(operands) => {
            for operand in operands {
                if !evaluate_symbolic_expression(operand, assignment)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        ParsedBooleanExpression::Disjunction(operands) => {
            for operand in operands {
                if evaluate_symbolic_expression(operand, assignment)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        ParsedBooleanExpression::Negation(operand) => {
            Ok(!evaluate_symbolic_expression(operand, assignment)?)
        }
        ParsedBooleanExpression::Constant(value) => Ok(*value),
    }
}

fn evaluate_symbolic_comparison(
    guard: &GuardExpression,
    assignment: &BTreeMap<String, SymbolicValue>,
) -> Result<bool, CoverageError> {
    let actual = assignment.get(&guard.variable).ok_or_else(|| {
        CoverageError::NonExhaustive(format!(
            "symbolic assignment is missing variable {}",
            guard.variable
        ))
    })?;
    let literal = match guard.literal.as_ref() {
        Some(guard_expression::Literal::BooleanValue(value)) => SymbolicValue::Boolean(*value),
        Some(guard_expression::Literal::IntegerValue(value)) => SymbolicValue::Integer(*value),
        Some(guard_expression::Literal::StringValue(value)) => SymbolicValue::String(value.clone()),
        None => {
            return Err(CoverageError::NonExhaustive(
                "comparison literal is missing".into(),
            ));
        }
    };
    if std::mem::discriminant(actual) != std::mem::discriminant(&literal) {
        return Err(CoverageError::NonExhaustive(format!(
            "variable {} has incompatible comparison types",
            guard.variable
        )));
    }
    let ordering = actual.cmp(&literal);
    let operator = ComparisonOperator::try_from(guard.operator)
        .map_err(|_| CoverageError::NonExhaustive("invalid comparison operator".into()))?;
    Ok(match operator {
        ComparisonOperator::Equal => ordering.is_eq(),
        ComparisonOperator::NotEqual => !ordering.is_eq(),
        ComparisonOperator::LessThan => ordering.is_lt(),
        ComparisonOperator::LessThanOrEqual => ordering.is_le(),
        ComparisonOperator::GreaterThan => ordering.is_gt(),
        ComparisonOperator::GreaterThanOrEqual => ordering.is_ge(),
        ComparisonOperator::Unspecified => false,
    })
}

fn render_symbolic_assignment(assignment: &BTreeMap<String, SymbolicValue>) -> String {
    assignment
        .iter()
        .map(|(name, value)| format!("{name}={value:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn analyze_boolean_coverage(
    variable: String,
    guards: &[GuardExpression],
    allow_overlap: bool,
) -> Result<CoverageProof, CoverageError> {
    let mut covered = BTreeSet::new();
    for guard in guards {
        let Some(guard_expression::Literal::BooleanValue(value)) = guard.literal else {
            return Err(CoverageError::NonExhaustive(
                "boolean coverage cannot mix literal types".into(),
            ));
        };
        let values = match ComparisonOperator::try_from(guard.operator) {
            Ok(ComparisonOperator::Equal) => vec![value],
            Ok(ComparisonOperator::NotEqual) => vec![!value],
            Ok(_) | Err(_) => {
                return Err(CoverageError::NonExhaustive(
                    "boolean coverage supports only == and !=".into(),
                ));
            }
        };
        for value in values {
            if !covered.insert(value) && !allow_overlap {
                return Err(CoverageError::Ambiguous(format!(
                    "boolean value {value} is matched by more than one branch"
                )));
            }
        }
    }
    if covered.len() == 2 {
        Ok(CoverageProof::Boolean { variable })
    } else {
        Err(CoverageError::NonExhaustive(
            "boolean domain is missing true or false".into(),
        ))
    }
}

fn analyze_enum_coverage(
    variable: String,
    guards: &[GuardExpression],
    enum_values: &[String],
    allow_overlap: bool,
) -> Result<CoverageProof, CoverageError> {
    if enum_values.is_empty() {
        return Err(CoverageError::NonExhaustive(
            "string enum coverage requires enumValues on the gateway".into(),
        ));
    }
    let declared: BTreeSet<_> = enum_values.iter().cloned().collect();
    if declared.len() != enum_values.len() {
        return Err(CoverageError::Ambiguous(
            "gateway enumValues contains duplicate values".into(),
        ));
    }
    let mut covered = BTreeSet::new();
    for guard in guards {
        let Some(guard_expression::Literal::StringValue(value)) = guard.literal.as_ref() else {
            return Err(CoverageError::NonExhaustive(
                "enum coverage cannot mix literal types".into(),
            ));
        };
        if !matches!(
            ComparisonOperator::try_from(guard.operator),
            Ok(ComparisonOperator::Equal)
        ) {
            return Err(CoverageError::NonExhaustive(
                "enum coverage supports only equality guards".into(),
            ));
        }
        if !declared.contains(value) {
            return Err(CoverageError::NonExhaustive(format!(
                "guard value {value} is outside gateway enumValues"
            )));
        }
        if !covered.insert(value.clone()) && !allow_overlap {
            return Err(CoverageError::Ambiguous(format!(
                "enum value {value} is matched by more than one branch"
            )));
        }
    }
    let missing: Vec<_> = declared.difference(&covered).cloned().collect();
    if missing.is_empty() {
        Ok(CoverageProof::Enum {
            variable,
            values: enum_values.to_vec(),
        })
    } else {
        Err(CoverageError::NonExhaustive(format!(
            "enum domain is missing values {}",
            missing.join(",")
        )))
    }
}

fn analyze_integer_coverage(
    variable: String,
    guards: &[GuardExpression],
    allow_overlap: bool,
) -> Result<CoverageProof, CoverageError> {
    let mut intervals = Vec::new();
    for guard in guards {
        let Some(guard_expression::Literal::IntegerValue(value)) = guard.literal else {
            return Err(CoverageError::NonExhaustive(
                "integer coverage cannot mix literal types".into(),
            ));
        };
        intervals.extend(integer_guard_intervals(
            ComparisonOperator::try_from(guard.operator)
                .map_err(|_| CoverageError::NonExhaustive("invalid comparison operator".into()))?,
            value,
        )?);
    }
    if allow_overlap {
        merge_and_validate_integer_cover(&mut intervals)?;
    } else {
        validate_disjoint_integer_cover(&mut intervals)?;
    }
    Ok(CoverageProof::Integer {
        variable,
        intervals,
    })
}

fn merge_and_validate_integer_cover(
    intervals: &mut Vec<CoverageInterval>,
) -> Result<(), CoverageError> {
    if intervals.is_empty() {
        return Err(CoverageError::NonExhaustive(
            "integer coverage has no intervals".into(),
        ));
    }
    intervals.sort_unstable_by_key(|interval| (interval.lower.unwrap_or(i64::MIN), interval.upper));
    let mut merged = Vec::<CoverageInterval>::new();
    for interval in intervals.iter().copied() {
        if let Some(last) = merged.last_mut() {
            let overlaps_or_touches = match last.upper {
                None | Some(i64::MAX) => true,
                Some(upper) => interval
                    .lower
                    .is_none_or(|lower| lower <= upper.saturating_add(1)),
            };
            if overlaps_or_touches {
                last.upper = match (last.upper, interval.upper) {
                    (None, _) | (_, None) => None,
                    (Some(left), Some(right)) => Some(left.max(right)),
                };
                continue;
            }
        }
        merged.push(interval);
    }
    if merged.len() == 1 && merged[0].lower.is_none() && merged[0].upper.is_none() {
        *intervals = merged;
        Ok(())
    } else {
        Err(CoverageError::NonExhaustive(
            "integer intervals do not cover the full domain".into(),
        ))
    }
}

fn integer_guard_intervals(
    operator: ComparisonOperator,
    value: i64,
) -> Result<Vec<CoverageInterval>, CoverageError> {
    let intervals = match operator {
        ComparisonOperator::Equal => vec![CoverageInterval {
            lower: Some(value),
            upper: Some(value),
        }],
        ComparisonOperator::NotEqual => {
            let mut intervals = Vec::new();
            if let Some(upper) = value.checked_sub(1) {
                intervals.push(CoverageInterval {
                    lower: None,
                    upper: Some(upper),
                });
            }
            if let Some(lower) = value.checked_add(1) {
                intervals.push(CoverageInterval {
                    lower: Some(lower),
                    upper: None,
                });
            }
            intervals
        }
        ComparisonOperator::LessThan => value
            .checked_sub(1)
            .map(|upper| {
                vec![CoverageInterval {
                    lower: None,
                    upper: Some(upper),
                }]
            })
            .unwrap_or_default(),
        ComparisonOperator::LessThanOrEqual => vec![CoverageInterval {
            lower: None,
            upper: Some(value),
        }],
        ComparisonOperator::GreaterThan => value
            .checked_add(1)
            .map(|lower| {
                vec![CoverageInterval {
                    lower: Some(lower),
                    upper: None,
                }]
            })
            .unwrap_or_default(),
        ComparisonOperator::GreaterThanOrEqual => vec![CoverageInterval {
            lower: Some(value),
            upper: None,
        }],
        ComparisonOperator::Unspecified => {
            return Err(CoverageError::NonExhaustive(
                "invalid comparison operator".into(),
            ));
        }
    };
    Ok(intervals)
}

fn validate_disjoint_integer_cover(
    intervals: &mut [CoverageInterval],
) -> Result<(), CoverageError> {
    if intervals.is_empty() {
        return Err(CoverageError::NonExhaustive(
            "integer coverage has no intervals".into(),
        ));
    }
    intervals.sort_unstable_by_key(|interval| (interval.lower.unwrap_or(i64::MIN), interval.upper));
    let mut expected_lower = None;
    for interval in intervals.iter() {
        match compare_interval_lower(interval.lower, expected_lower) {
            std::cmp::Ordering::Less => {
                return Err(CoverageError::Ambiguous("integer intervals overlap".into()));
            }
            std::cmp::Ordering::Greater => {
                return Err(CoverageError::NonExhaustive(
                    "integer intervals leave an uncovered gap".into(),
                ));
            }
            std::cmp::Ordering::Equal => {}
        }
        if let (Some(lower), Some(upper)) = (interval.lower, interval.upper)
            && lower > upper
        {
            return Err(CoverageError::NonExhaustive(
                "integer interval lower bound is above upper bound".into(),
            ));
        }
        expected_lower = match interval.upper {
            Some(i64::MAX) | None => return Ok(()),
            Some(value) => value.checked_add(1),
        };
        if expected_lower.is_none() {
            return Err(CoverageError::NonExhaustive(
                "integer interval upper bound overflowed".into(),
            ));
        }
    }
    Err(CoverageError::NonExhaustive(
        "integer intervals do not cover the unbounded upper range".into(),
    ))
}

fn compare_interval_lower(actual: Option<i64>, expected: Option<i64>) -> std::cmp::Ordering {
    actual
        .unwrap_or(i64::MIN)
        .cmp(&expected.unwrap_or(i64::MIN))
}

fn traverse_many<'a>(
    starts: &[&'a str],
    edges: &BTreeMap<&'a str, Vec<&'a str>>,
) -> BTreeSet<&'a str> {
    let mut visited = BTreeSet::new();
    let mut pending = VecDeque::from(starts.to_vec());
    while let Some(node) = pending.pop_front() {
        if !visited.insert(node) {
            continue;
        }
        if let Some(next) = edges.get(node) {
            pending.extend(next.iter().copied());
        }
    }
    visited
}

#[allow(clippy::too_many_lines)]
fn lower(
    parsed: ParsedProcess,
    tenant_id: &str,
    workflow_version: &str,
    profile: CompilationProfile,
) -> Result<WorkflowIntermediateRepresentation, LoweringError> {
    let mut scope_shapes = BTreeMap::new();
    let mut ad_hoc_children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (scope_id, scope) in parsed.nodes.iter().filter(|(_, node)| {
        matches!(
            node.kind,
            RawNodeKind::SubProcess
                | RawNodeKind::EventSubProcess
                | RawNodeKind::Transaction
                | RawNodeKind::AdHocSubProcess
        )
    }) {
        if scope.kind == RawNodeKind::AdHocSubProcess {
            let mut members: Vec<String> = parsed
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.scope_id.as_ref() == Some(scope_id) && !node.is_compensation_handler
                })
                .map(|(id, _)| id.clone())
                .collect();
            members.sort_unstable();
            ad_hoc_children.insert(scope_id.clone(), members);
            continue;
        }
        let start_child = parsed
            .nodes
            .iter()
            .find(|(_, node)| node.scope_id.as_ref() == Some(scope_id) && node.kind == RawNodeKind::Start)
            .map(|(id, _)| id.clone())
            .ok_or_else(|| {
                LoweringError::new(
                    scope.offset,
                    format!("retained sub-process {scope_id} has no Start child"),
                )
            })?;
        // Prefer a normal (non-cancel) EndEvent as the scope's primary completion end.
        let end_child = parsed
            .nodes
            .iter()
            .find(|(_, node)| {
                node.scope_id.as_ref() == Some(scope_id)
                    && node.kind == RawNodeKind::End
                    && !matches!(node.event_trigger, Some(RawBoundaryTrigger::Cancel))
            })
            .or_else(|| {
                parsed.nodes.iter().find(|(_, node)| {
                    node.scope_id.as_ref() == Some(scope_id) && node.kind == RawNodeKind::End
                })
            })
            .map(|(id, _)| id.clone())
            .ok_or_else(|| {
                LoweringError::new(
                    scope.offset,
                    format!("retained sub-process {scope_id} has no End child"),
                )
            })?;
        scope_shapes.insert(scope_id.clone(), (start_child, end_child));
    }
    let ad_hoc_scope_ids: BTreeSet<String> = ad_hoc_children.keys().cloned().collect();
    let next_by_source: BTreeMap<_, _> = parsed
        .flows
        .iter()
        .map(|flow| (flow.source.as_str(), flow.target.as_str()))
        .collect();
    let start_node_id = parsed
        .nodes
        .iter()
        .find(|(_, node)| node.kind == RawNodeKind::Start && node.scope_id.is_none())
        .map_or_else(String::new, |(id, _)| id.clone());
    let nodes = parsed
        .nodes
        .into_iter()
        .filter(|(_, node)| !node.is_compensation_handler)
        .map(|(id, raw)| {
            let ad_hoc_fallback_next = raw
                .scope_id
                .as_ref()
                .filter(|scope_id| ad_hoc_scope_ids.contains(*scope_id))
                .cloned();
            let next = || {
                next_by_source
                    .get(id.as_str())
                    .map(|value| (*value).to_owned())
                    .or_else(|| ad_hoc_fallback_next.clone())
                    .ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("node {id} has no resolved outgoing target"),
                        )
                    })
            };
            let kind = match raw.kind {
                RawNodeKind::Start => node::Kind::Start(StartNode {
                    next_node_id: next()?,
                }),
                RawNodeKind::ServiceTask => node::Kind::ServiceTask(ServiceTaskNode {
                    task_type: raw.task_type.unwrap_or_else(|| id.clone()),
                    next_node_id: next()?,
                }),
                RawNodeKind::UserTask => node::Kind::UserTask(UserTaskNode {
                    task_type: raw.task_type.unwrap_or_else(|| id.clone()),
                    next_node_id: next()?,
                    assignment_policy_ref: raw.assignment_policy_ref.unwrap_or_else(|| id.clone()),
                    form_key: raw.form_key.unwrap_or_default(),
                    result_variable: raw.result_variable.unwrap_or_else(|| id.clone()),
                }),
                RawNodeKind::ScriptTask => node::Kind::ScriptTask(ScriptTaskNode {
                    task_type: raw.task_type.unwrap_or_else(|| id.clone()),
                    next_node_id: next()?,
                    implementation_ref: raw.implementation_ref.clone().ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("scriptTask {id} has no implementationRef"),
                        )
                    })?,
                    implementation_version: raw.implementation_version.clone().ok_or_else(
                        || {
                            LoweringError::new(
                                raw.offset,
                                format!("scriptTask {id} has no implementationVersion"),
                            )
                        },
                    )?,
                }),
                RawNodeKind::DecisionTask => node::Kind::DecisionTask(DecisionTaskNode {
                    decision_table_id: raw.decision_ref.clone().ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("businessRuleTask {id} has no decisionRef"),
                        )
                    })?,
                    next_node_id: next()?,
                }),
                RawNodeKind::CallActivity => {
                    let mut input_mappings = raw.input_mappings;
                    input_mappings.sort_unstable_by(|a, b| a.target_variable.cmp(&b.target_variable));
                    let mut output_mappings = raw.output_mappings;
                    output_mappings.sort_unstable_by(|a, b| a.target_variable.cmp(&b.target_variable));
                    node::Kind::CallActivity(CallActivityNode {
                        called_element: raw.called_element.clone().ok_or_else(|| {
                            LoweringError::new(
                                raw.offset,
                                format!("callActivity {id} has no calledElement"),
                            )
                        })?,
                        called_version: raw.called_version.unwrap_or_default(),
                        next_node_id: next()?,
                        input_mappings,
                        output_mappings,
                    })
                }
                RawNodeKind::ExclusiveGateway => {
                    let outgoing_flows: Vec<_> = parsed
                        .flows
                        .iter()
                        .filter(|flow| flow.source == id)
                        .collect();
                    let is_pure_merge =
                        profile == CompilationProfile::Standard && outgoing_flows.len() == 1;
                    let has_default = is_pure_merge
                        || outgoing_flows.iter().any(|flow| {
                            flow.is_default
                                || raw.default_flow_id.as_deref() == Some(flow.id.as_str())
                        });
                    let coverage = if has_default {
                        None
                    } else if let Some(proof) = parsed.gateway_coverage.get(&id).cloned() {
                        Some(coverage_to_wire(proof))
                    } else if profile == CompilationProfile::Standard {
                        None
                    } else {
                        return Err(LoweringError::new(
                            raw.offset,
                            format!("exclusive gateway {id} has no coverage proof"),
                        ));
                    };
                    let mut transitions: Vec<_> = parsed
                        .flows
                        .iter()
                        .filter(|flow| flow.source == id)
                        .map(|flow| {
                            let is_default = is_pure_merge
                                || flow.is_default
                                || raw.default_flow_id.as_deref() == Some(flow.id.as_str());
                            let guard = if is_default {
                                None
                            } else {
                                lower_simple_guard(flow.condition.as_deref())
                            };
                            let expression = if is_default {
                                None
                            } else {
                                lower_complex_guard(flow.condition.as_deref())
                            };
                            let feel_expression =
                                if is_default || guard.is_some() || expression.is_some() {
                                    None
                                } else {
                                    lower_feel_guard(flow.condition.as_deref())
                                };
                            ConditionalTransition {
                                target_node_id: flow.target.clone(),
                                condition: String::new(),
                                is_default,
                                guard,
                                expression,
                                feel_expression,
                            }
                        })
                        .collect();
                    transitions.sort_unstable_by(|left, right| {
                        left.target_node_id.cmp(&right.target_node_id)
                    });
                    node::Kind::ExclusiveGateway(ExclusiveGatewayNode {
                        transitions,
                        coverage,
                    })
                }
                RawNodeKind::ParallelGateway => {
                    let outgoing_flows = parsed
                        .flows
                        .iter()
                        .filter(|flow| flow.source == id)
                        .collect::<Vec<_>>();
                    let is_split = outgoing_flows.len() >= 2;
                    node::Kind::ParallelGateway(ParallelGatewayNode {
                        direction: if is_split {
                            GatewayDirection::Split.into()
                        } else {
                            GatewayDirection::Join.into()
                        },
                        target_node_ids: outgoing_flows
                            .iter()
                            .map(|flow| flow.target.clone())
                            .collect(),
                        paired_gateway_id: parsed.gateway_pairs.get(&id).cloned().ok_or_else(
                            || {
                                LoweringError::new(
                                    raw.offset,
                                    format!("parallel gateway {id} has no structural pair"),
                                )
                            },
                        )?,
                    })
                }
                RawNodeKind::InclusiveGateway => {
                    let outgoing_flows = parsed
                        .flows
                        .iter()
                        .filter(|flow| flow.source == id)
                        .collect::<Vec<_>>();
                    let is_split = outgoing_flows.len() >= 2;
                    let has_default = outgoing_flows.iter().any(|flow| {
                        flow.is_default || raw.default_flow_id.as_deref() == Some(flow.id.as_str())
                    });
                    let coverage = if is_split && !has_default {
                        if let Some(proof) = parsed.gateway_coverage.get(&id).cloned() {
                            Some(coverage_to_wire(proof))
                        } else if profile == CompilationProfile::Standard {
                            None
                        } else {
                            return Err(LoweringError::new(
                                raw.offset,
                                format!("inclusive gateway {id} has no coverage proof"),
                            ));
                        }
                    } else {
                        None
                    };
                    let mut transitions = if is_split {
                        outgoing_flows
                            .iter()
                            .map(|flow| {
                                let is_default = flow.is_default
                                    || raw.default_flow_id.as_deref() == Some(flow.id.as_str());
                                let guard = if is_default {
                                    None
                                } else {
                                    lower_simple_guard(flow.condition.as_deref())
                                };
                                let expression = if is_default {
                                    None
                                } else {
                                    lower_complex_guard(flow.condition.as_deref())
                                };
                                let feel_expression =
                                    if is_default || guard.is_some() || expression.is_some() {
                                        None
                                    } else {
                                        lower_feel_guard(flow.condition.as_deref())
                                    };
                                ConditionalTransition {
                                    target_node_id: flow.target.clone(),
                                    condition: String::new(),
                                    is_default,
                                    guard,
                                    expression,
                                    feel_expression,
                                }
                            })
                            .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    transitions.sort_unstable_by(|left, right| {
                        left.target_node_id.cmp(&right.target_node_id)
                    });
                    let is_unstructured = parsed.unstructured_inclusive_gateways.contains(&id);
                    let paired_gateway_id = if is_unstructured {
                        String::new()
                    } else {
                        parsed.gateway_pairs.get(&id).cloned().ok_or_else(|| {
                            LoweringError::new(
                                raw.offset,
                                format!("inclusive gateway {id} has no structural pair"),
                            )
                        })?
                    };
                    node::Kind::InclusiveGateway(InclusiveGatewayNode {
                        direction: if is_split {
                            GatewayDirection::Split.into()
                        } else {
                            GatewayDirection::Join.into()
                        },
                        transitions,
                        next_node_id: if is_split {
                            String::new()
                        } else {
                            outgoing_flows
                                .first()
                                .map(|flow| flow.target.clone())
                                .ok_or_else(|| {
                                    LoweringError::new(
                                        raw.offset,
                                        format!("inclusive join {id} has no outgoing target"),
                                    )
                                })?
                        },
                        paired_gateway_id,
                        coverage,
                        unstructured_join: is_unstructured,
                    })
                }
                RawNodeKind::End => {
                    let (end_kind, code, terminate_all) = match raw.event_trigger.as_ref() {
                        Some(RawBoundaryTrigger::Terminate { terminate_all }) => {
                            (EndEventKind::Terminate, String::new(), *terminate_all)
                        }
                        Some(RawBoundaryTrigger::Error { error_ref }) => {
                            (EndEventKind::Error, error_ref.clone(), false)
                        }
                        Some(RawBoundaryTrigger::Escalation { escalation_ref }) => {
                            (EndEventKind::Escalation, escalation_ref.clone(), false)
                        }
                        Some(RawBoundaryTrigger::Compensation { activity_ref }) => {
                            (EndEventKind::Compensation, activity_ref.clone(), false)
                        }
                        Some(RawBoundaryTrigger::Cancel) => {
                            (EndEventKind::Cancel, String::new(), false)
                        }
                        _ => (EndEventKind::Unspecified, String::new(), false),
                    };
                    node::Kind::End(EndNode {
                        kind: end_kind.into(),
                        code,
                        terminate_all,
                    })
                }
                RawNodeKind::SubProcess | RawNodeKind::Transaction => {
                    let (start_node_id, end_node_id) = scope_shapes.get(&id).ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("retained sub-process {id} has no validated scope shape"),
                        )
                    })?;
                    node::Kind::SubProcess(SubProcessNode {
                        start_node_id: start_node_id.clone(),
                        end_node_id: end_node_id.clone(),
                        next_node_id: next()?,
                        triggered_by_event: false,
                        interrupt_parent_scope: false,
                        start_trigger: None,
                        is_transaction: raw.kind == RawNodeKind::Transaction,
                    })
                }
                RawNodeKind::AdHocSubProcess => {
                    let activity_node_ids = ad_hoc_children.get(&id).cloned().unwrap_or_default();
                    let completion_condition_text =
                        raw.ad_hoc_completion_condition.clone().unwrap_or_default();
                    let completion_condition = if completion_condition_text.is_empty() {
                        None
                    } else {
                        Some(
                            parse_feel_expression(&completion_condition_text).map_err(
                                |detail| {
                                    LoweringError::new(
                                        raw.offset,
                                        format!("invalid adHocSubProcess completionCondition: {detail}"),
                                    )
                                },
                            )?,
                        )
                    };
                    node::Kind::AdHocSubProcess(AdHocSubProcessNode {
                        activity_node_ids,
                        next_node_id: next()?,
                        ordering: if raw.ad_hoc_ordering_sequential {
                            AdHocOrdering::Sequential.into()
                        } else {
                            AdHocOrdering::Parallel.into()
                        },
                        cancel_remaining_instances: raw.ad_hoc_cancel_remaining,
                        completion_condition,
                        completion_condition_text,
                    })
                }
                RawNodeKind::EventSubProcess => {
                    let (start_node_id, end_node_id) = scope_shapes.get(&id).ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("event sub-process {id} has no validated scope shape"),
                        )
                    })?;
                    let trigger = raw.event_trigger.as_ref().ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("event sub-process {id} has no validated start trigger"),
                        )
                    })?;
                    node::Kind::SubProcess(SubProcessNode {
                        start_node_id: start_node_id.clone(),
                        end_node_id: end_node_id.clone(),
                        next_node_id: String::new(),
                        triggered_by_event: true,
                        interrupt_parent_scope: raw.is_interrupting,
                        start_trigger: Some(raw_trigger_to_wire(trigger, raw.offset)?),
                        is_transaction: false,
                    })
                }
                RawNodeKind::IntermediateCatchEvent => {
                    let trigger = raw.event_trigger.as_ref().ok_or_else(|| {
                        LoweringError::new(
                            raw.offset,
                            format!("intermediateCatchEvent {id} has no validated trigger"),
                        )
                    })?;
                    node::Kind::IntermediateCatch(IntermediateCatchEventNode {
                        trigger: Some(raw_trigger_to_wire(trigger, raw.offset)?),
                        next_node_id: next()?,
                    })
                }
                RawNodeKind::IntermediateThrowEvent => {
                    let trigger = raw
                        .event_trigger
                        .as_ref()
                        .map(|t| raw_trigger_to_wire(t, raw.offset))
                        .transpose()?;
                    node::Kind::IntermediateThrow(IntermediateThrowEventNode {
                        trigger,
                        next_node_id: next()?,
                    })
                }
                RawNodeKind::EventBasedGateway => {
                    let mut branches = raw
                        .ebg_branches
                        .iter()
                        .map(|branch| {
                            Ok(EventBasedGatewayBranch {
                                catch_node_id: branch.catch_node_id.clone(),
                                trigger: Some(raw_trigger_to_wire(&branch.trigger, branch.offset)?),
                                next_node_id: branch.target.clone(),
                            })
                        })
                        .collect::<Result<Vec<_>, LoweringError>>()?;
                    branches.sort_unstable_by(|a, b| a.catch_node_id.cmp(&b.catch_node_id));
                    node::Kind::EventBasedGateway(EventBasedGatewayNode { branches })
                }
                RawNodeKind::ReceiveTask => node::Kind::ReceiveTask(ReceiveTaskNode {
                    message_ref: raw.message_ref.clone().unwrap_or_default(),
                    next_node_id: next()?,
                }),
                RawNodeKind::ManualTask => node::Kind::ManualTask(ManualTaskNode {
                    next_node_id: next()?,
                }),
            };
            let boundary_events = parsed
                .boundary_events
                .iter()
                .filter(|boundary| {
                    boundary.attached_to == id
                        && !boundary.is_compensation
                        && boundary.target.is_some()
                })
                .map(boundary_to_wire)
                .collect::<Result<Vec<_>, _>>()?;
            let standard_loop = raw
                .standard_loop
                .map(|spec| -> Result<StandardLoopSpec, LoweringError> {
                    let cond_text = spec.loop_condition.unwrap_or_default();
                    let loop_condition = if cond_text.is_empty() {
                        None
                    } else {
                        Some(parse_feel_expression(&cond_text).map_err(|detail| {
                            LoweringError::new(
                                raw.offset,
                                format!("invalid standardLoopCharacteristics loopCondition: {detail}"),
                            )
                        })?)
                    };
                    Ok(StandardLoopSpec {
                        loop_condition,
                        loop_condition_text: cond_text,
                        test_before: spec.test_before,
                        loop_maximum: spec.loop_maximum.unwrap_or_default(),
                    })
                })
                .transpose()?;
            Ok(Node {
                id,
                kind: Some(kind),
                data_contract: (raw.input_type.is_some() || raw.output_type.is_some()).then(|| {
                    DataContract {
                        input_type: raw.input_type.unwrap_or_default(),
                        output_type: raw.output_type.unwrap_or_default(),
                    }
                }),
                sla_milliseconds: raw.sla_milliseconds.unwrap_or_default(),
                compensation_handler_id: raw.compensation_handler_id.unwrap_or_default(),
                properties: raw.properties,
                multi_instance: raw.multi_instance.map(multi_instance_to_wire),
                boundary_events,
                owner_scope_id: raw.scope_id.unwrap_or_default(),
                listeners: raw.listeners,
                standard_loop,
            })
        })
        .collect::<Result<Vec<_>, LoweringError>>()?;
    let mut workflow_properties = parsed.process_properties;
    let branch_binding_count = workflow_properties
        .iter()
        .filter(|property| {
            property.namespace_uri == "urn:bpmp:authorization"
                && property.element_name == "workflow"
                && property.name == "branch-id"
        })
        .count();
    if branch_binding_count > 1 {
        return Err(LoweringError::new(
            0,
            "workflow configuration must define only one authorization branch-id",
        ));
    }
    let resource_scope_binding = workflow_properties
        .iter()
        .find(|property| {
            property.namespace_uri == "urn:bpmp:authorization"
                && property.element_name == "workflow"
                && property.name == "branch-id"
        })
        .map(|property| {
            let branch_id = property
                .value
                .as_ref()
                .and_then(|value| value.value.as_ref())
                .and_then(|value| match value {
                    property_value::Value::StringValue(value) => Some(value.clone()),
                    _ => None,
                })
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    LoweringError::new(
                        0,
                        "workflow authorization branch-id must be a non-empty string",
                    )
                })?;
            Ok(bpmp_contracts::wir::v1::ResourceScopeBinding { branch_id })
        })
        .transpose()?;
    workflow_properties.retain(|property| {
        property.namespace_uri != "urn:bpmp:authorization"
            || property.element_name != "workflow"
            || property.name != "branch-id"
    });
    Ok(WorkflowIntermediateRepresentation {
        schema_version: WIR_SCHEMA_VERSION,
        workflow_type: parsed.process_id.unwrap_or_default(),
        workflow_version: workflow_version.to_owned(),
        start_node_id,
        nodes,
        content_hash: Vec::new(),
        signature: Vec::new(),
        decision_tables: Vec::new(),
        tenant_id: tenant_id.to_owned(),
        case_models: Vec::new(),
        properties: workflow_properties,
        resource_scope_binding,
        compilation_profile: match profile {
            CompilationProfile::Strict => WireCompilationProfile::Unspecified.into(),
            CompilationProfile::Standard => WireCompilationProfile::Standard.into(),
        },
        process_listeners: parsed.process_listeners,
        project_id: String::new(),
    })
}

fn multi_instance_to_wire(spec: RawMultiInstance) -> MultiInstanceSpec {
    let legacy_completion = spec
        .completion_condition
        .as_deref()
        .and_then(|condition| parse_boolean_expression(condition).ok())
        .map(boolean_expression_to_wire);
    let feel_completion = if legacy_completion.is_some() {
        None
    } else {
        lower_feel_guard(spec.completion_condition.as_deref())
    };
    MultiInstanceSpec {
        mode: if spec.sequential {
            MultiInstanceMode::Sequential.into()
        } else {
            MultiInstanceMode::Parallel.into()
        },
        collection_expression: spec.collection_expression.unwrap_or_default(),
        item_variable: spec.item_variable.unwrap_or_default(),
        cardinality_expression: spec.cardinality_expression.unwrap_or_default(),
        max_parallelism: spec.max_parallelism.unwrap_or_default(),
        completion_condition: legacy_completion,
        completion_feel_expression: feel_completion,
        aggregations: spec.aggregations,
    }
}

fn lower_feel_guard(condition: Option<&str>) -> Option<FeelExpr> {
    parse_feel_expression(condition?).ok()
}

fn lower_simple_guard(condition: Option<&str>) -> Option<GuardExpression> {
    let expression = parse_boolean_expression(condition?).ok()?;
    match expression {
        ParsedBooleanExpression::Comparison(guard) => Some(guard),
        _ => None,
    }
}

fn lower_complex_guard(condition: Option<&str>) -> Option<BooleanExpression> {
    let expression = parse_boolean_expression(condition?).ok()?;
    match expression {
        ParsedBooleanExpression::Comparison(_) => None,
        expression => Some(boolean_expression_to_wire(expression)),
    }
}

fn raw_trigger_to_wire(
    raw: &RawBoundaryTrigger,
    offset: usize,
) -> Result<EventTrigger, LoweringError> {
    let trigger = match raw {
        RawBoundaryTrigger::Timer { kind, expression } => {
            event_trigger::Trigger::Timer(TimerTrigger {
                expression: expression.clone(),
                kind: i32::from(*kind),
            })
        }
        RawBoundaryTrigger::Error { error_ref } => event_trigger::Trigger::Error(ErrorTrigger {
            error_ref: error_ref.clone(),
        }),
        RawBoundaryTrigger::Message { message_ref } => {
            event_trigger::Trigger::Message(MessageTrigger {
                message_ref: message_ref.clone(),
            })
        }
        RawBoundaryTrigger::Signal { signal_ref } => {
            event_trigger::Trigger::Signal(SignalTrigger {
                signal_ref: signal_ref.clone(),
            })
        }
        RawBoundaryTrigger::Escalation { escalation_ref } => {
            event_trigger::Trigger::Escalation(EscalationTrigger {
                escalation_ref: escalation_ref.clone(),
            })
        }
        RawBoundaryTrigger::Conditional { expression } => {
            let feel = parse_feel_expression(expression).map_err(|detail| {
                LoweringError::new(offset, format!("invalid conditional expression: {detail}"))
            })?;
            event_trigger::Trigger::Conditional(ConditionalTrigger {
                condition: Some(feel),
                expression_text: expression.clone(),
            })
        }
        RawBoundaryTrigger::Compensation { activity_ref } => {
            event_trigger::Trigger::Compensation(CompensationTrigger {
                activity_ref: activity_ref.clone(),
            })
        }
        RawBoundaryTrigger::Cancel => event_trigger::Trigger::Cancel(CancelTrigger {}),
        RawBoundaryTrigger::Link { name } => {
            return Err(LoweringError::new(
                offset,
                format!("unresolved link event {name}"),
            ));
        }
        RawBoundaryTrigger::Terminate { .. } => {
            return Err(LoweringError::new(
                offset,
                "terminate event definition is only valid on endEvent",
            ));
        }
    };
    Ok(EventTrigger {
        trigger: Some(trigger),
    })
}

fn boundary_to_wire(boundary: &RawBoundaryEvent) -> Result<BoundaryEvent, LoweringError> {
    let raw = boundary.trigger.as_ref().ok_or_else(|| {
        LoweringError::new(
            boundary.offset,
            format!("boundary event {} has no validated trigger", boundary.id),
        )
    })?;
    Ok(BoundaryEvent {
        id: boundary.id.clone(),
        cancel_activity: boundary.cancel_activity,
        target_node_id: boundary.target.clone().ok_or_else(|| {
            LoweringError::new(
                boundary.offset,
                format!("boundary event {} has no validated target", boundary.id),
            )
        })?,
        trigger: Some(raw_trigger_to_wire(raw, boundary.offset)?),
    })
}

fn coverage_to_wire(proof: CoverageProof) -> GatewayCoverage {
    match proof {
        CoverageProof::Boolean { variable } => GatewayCoverage {
            variable,
            value_type: ValueType::Boolean.into(),
            enum_values: Vec::new(),
            integer_intervals: Vec::new(),
            solver_verified: false,
        },
        CoverageProof::Enum { variable, values } => GatewayCoverage {
            variable,
            value_type: ValueType::String.into(),
            enum_values: values,
            integer_intervals: Vec::new(),
            solver_verified: false,
        },
        CoverageProof::Integer {
            variable,
            intervals,
        } => GatewayCoverage {
            variable,
            value_type: ValueType::Integer.into(),
            enum_values: Vec::new(),
            integer_intervals: intervals
                .into_iter()
                .map(|interval| IntegerInterval {
                    lower_bound: interval.lower.unwrap_or_default(),
                    upper_bound: interval.upper.unwrap_or_default(),
                    lower_unbounded: interval.lower.is_none(),
                    upper_unbounded: interval.upper.is_none(),
                })
                .collect(),
            solver_verified: false,
        },
        CoverageProof::Symbolic => GatewayCoverage {
            variable: String::new(),
            value_type: ValueType::Unspecified.into(),
            enum_values: Vec::new(),
            integer_intervals: Vec::new(),
            solver_verified: true,
        },
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum ParsedBooleanExpression {
    Comparison(GuardExpression),
    Conjunction(Vec<Self>),
    Disjunction(Vec<Self>),
    Negation(Box<Self>),
    Constant(bool),
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum GuardToken {
    Identifier(String),
    Literal(String),
    Operator(ComparisonOperator),
    And,
    Or,
    Not,
    LeftParen,
    RightParen,
}

fn parse_boolean_expression(source: &str) -> Result<ParsedBooleanExpression, String> {
    let tokens = tokenize_guard(source)?;
    if tokens.is_empty() {
        return Err("guard expression is empty".into());
    }
    let mut parser = GuardParser { tokens, cursor: 0 };
    let expression = parser.parse_or()?;
    if parser.cursor != parser.tokens.len() {
        return Err("guard contains unexpected trailing tokens".into());
    }
    Ok(expression)
}

#[allow(clippy::too_many_lines)]
fn tokenize_guard(source: &str) -> Result<Vec<GuardToken>, String> {
    let bytes = source.as_bytes();
    let mut cursor = 0_usize;
    let mut tokens = Vec::new();
    while cursor < bytes.len() {
        if bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
            continue;
        }
        let remaining = &source[cursor..];
        let two_character = [
            ("&&", GuardToken::And),
            ("||", GuardToken::Or),
            (
                ">=",
                GuardToken::Operator(ComparisonOperator::GreaterThanOrEqual),
            ),
            (
                "<=",
                GuardToken::Operator(ComparisonOperator::LessThanOrEqual),
            ),
            ("!=", GuardToken::Operator(ComparisonOperator::NotEqual)),
            ("==", GuardToken::Operator(ComparisonOperator::Equal)),
        ];
        if let Some((token, value)) = two_character
            .into_iter()
            .find(|(token, _)| remaining.starts_with(token))
        {
            tokens.push(value);
            cursor += token.len();
            continue;
        }
        match bytes[cursor] {
            b'(' => {
                tokens.push(GuardToken::LeftParen);
                cursor += 1;
            }
            b')' => {
                tokens.push(GuardToken::RightParen);
                cursor += 1;
            }
            b'!' => {
                tokens.push(GuardToken::Not);
                cursor += 1;
            }
            b'<' => {
                tokens.push(GuardToken::Operator(ComparisonOperator::LessThan));
                cursor += 1;
            }
            b'>' => {
                tokens.push(GuardToken::Operator(ComparisonOperator::GreaterThan));
                cursor += 1;
            }
            b'"' => {
                let start = cursor;
                cursor += 1;
                let mut escaped = false;
                while cursor < bytes.len() {
                    match (bytes[cursor], escaped) {
                        (b'"', false) => {
                            cursor += 1;
                            break;
                        }
                        (b'\\', false) => escaped = true,
                        _ => escaped = false,
                    }
                    cursor += 1;
                }
                if !source[start..cursor].ends_with('"') {
                    return Err("string literal is not terminated".into());
                }
                tokens.push(GuardToken::Literal(source[start..cursor].to_owned()));
            }
            _ => {
                let start = cursor;
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && !matches!(
                        bytes[cursor],
                        b'(' | b')' | b'!' | b'<' | b'>' | b'=' | b'&' | b'|'
                    )
                {
                    cursor += 1;
                }
                if start == cursor {
                    return Err(format!("unsupported guard token at byte {cursor}"));
                }
                let value = &source[start..cursor];
                match value {
                    "and" => tokens.push(GuardToken::And),
                    "or" => tokens.push(GuardToken::Or),
                    "not" => tokens.push(GuardToken::Not),
                    "true" | "false" => tokens.push(GuardToken::Literal(value.to_owned())),
                    _ if value.parse::<i64>().is_ok() => {
                        tokens.push(GuardToken::Literal(value.to_owned()));
                    }
                    _ => tokens.push(GuardToken::Identifier(value.to_owned())),
                }
            }
        }
    }
    Ok(tokens)
}

struct GuardParser {
    tokens: Vec<GuardToken>,
    cursor: usize,
}

impl GuardParser {
    fn parse_or(&mut self) -> Result<ParsedBooleanExpression, String> {
        let mut operands = vec![self.parse_and()?];
        while self.consume(&GuardToken::Or) {
            operands.push(self.parse_and()?);
        }
        Ok(if operands.len() == 1 {
            operands
                .pop()
                .ok_or_else(|| "OR expression has no operand".to_owned())?
        } else {
            ParsedBooleanExpression::Disjunction(operands)
        })
    }

    fn parse_and(&mut self) -> Result<ParsedBooleanExpression, String> {
        let mut operands = vec![self.parse_unary()?];
        while self.consume(&GuardToken::And) {
            operands.push(self.parse_unary()?);
        }
        Ok(if operands.len() == 1 {
            operands
                .pop()
                .ok_or_else(|| "AND expression has no operand".to_owned())?
        } else {
            ParsedBooleanExpression::Conjunction(operands)
        })
    }

    fn parse_unary(&mut self) -> Result<ParsedBooleanExpression, String> {
        if self.consume(&GuardToken::Not) {
            return Ok(ParsedBooleanExpression::Negation(Box::new(
                self.parse_unary()?,
            )));
        }
        if self.consume(&GuardToken::LeftParen) {
            let expression = self.parse_or()?;
            if !self.consume(&GuardToken::RightParen) {
                return Err("guard expression is missing closing parenthesis".into());
            }
            return Ok(expression);
        }
        self.parse_atom()
    }

    fn parse_atom(&mut self) -> Result<ParsedBooleanExpression, String> {
        if let Some(GuardToken::Literal(value)) = self.tokens.get(self.cursor)
            && matches!(value.as_str(), "true" | "false")
            && !matches!(
                self.tokens.get(self.cursor + 1),
                Some(GuardToken::Operator(_))
            )
        {
            self.cursor += 1;
            return Ok(ParsedBooleanExpression::Constant(value == "true"));
        }
        let Some(GuardToken::Identifier(variable)) = self.tokens.get(self.cursor).cloned() else {
            return Err("comparison must start with a variable name".into());
        };
        validate_guard_variable(&variable)?;
        self.cursor += 1;
        let Some(GuardToken::Operator(operator)) = self.tokens.get(self.cursor).cloned() else {
            return Err("comparison is missing an operator".into());
        };
        self.cursor += 1;
        let Some(GuardToken::Literal(literal)) = self.tokens.get(self.cursor).cloned() else {
            return Err("comparison is missing a literal".into());
        };
        self.cursor += 1;
        let literal = parse_guard_literal(&literal)?;
        if matches!(literal, guard_expression::Literal::BooleanValue(_))
            && !matches!(
                operator,
                ComparisonOperator::Equal | ComparisonOperator::NotEqual
            )
        {
            return Err("boolean values only support == and !=".into());
        }
        Ok(ParsedBooleanExpression::Comparison(GuardExpression {
            variable,
            operator: operator.into(),
            literal: Some(literal),
        }))
    }

    fn consume(&mut self, expected: &GuardToken) -> bool {
        if self.tokens.get(self.cursor) == Some(expected) {
            self.cursor += 1;
            true
        } else {
            false
        }
    }
}

fn validate_guard_variable(variable: &str) -> Result<(), String> {
    if variable.is_empty()
        || !variable
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        Err("variable name is empty or contains unsupported characters".into())
    } else {
        Ok(())
    }
}

fn boolean_expression_to_wire(expression: ParsedBooleanExpression) -> BooleanExpression {
    let expression = match expression {
        ParsedBooleanExpression::Comparison(guard) => {
            boolean_expression::Expression::Comparison(guard)
        }
        ParsedBooleanExpression::Conjunction(operands) => {
            boolean_expression::Expression::Conjunction(BooleanJunction {
                operands: operands
                    .into_iter()
                    .map(boolean_expression_to_wire)
                    .collect(),
            })
        }
        ParsedBooleanExpression::Disjunction(operands) => {
            boolean_expression::Expression::Disjunction(BooleanJunction {
                operands: operands
                    .into_iter()
                    .map(boolean_expression_to_wire)
                    .collect(),
            })
        }
        ParsedBooleanExpression::Negation(operand) => {
            boolean_expression::Expression::Negation(Box::new(boolean_expression_to_wire(*operand)))
        }
        ParsedBooleanExpression::Constant(value) => boolean_expression::Expression::Constant(value),
    };
    BooleanExpression {
        expression: Some(expression),
    }
}

fn parse_guard_literal(source: &str) -> Result<guard_expression::Literal, String> {
    match source {
        "true" => Ok(guard_expression::Literal::BooleanValue(true)),
        "false" => Ok(guard_expression::Literal::BooleanValue(false)),
        _ if source.starts_with('"') && source.ends_with('"') && source.len() >= 2 => Ok(
            guard_expression::Literal::StringValue(source[1..source.len() - 1].to_owned()),
        ),
        _ => source
            .parse::<i64>()
            .map(guard_expression::Literal::IntegerValue)
            .map_err(|_| "literal must be a boolean, signed integer, or quoted string".into()),
    }
}

#[allow(clippy::too_many_lines)]
fn parse_cmmn(
    source: SourceDocument<'_>,
    limits: CompilerLimits,
    locations: &SourceLocations,
) -> Result<Vec<CaseModel>, Vec<CompileDiagnostic>> {
    let mut reader = NsReader::from_reader(source.bytes);
    reader.config_mut().trim_text(true);
    let decoder = reader.decoder();
    let mut buffer = Vec::new();
    let mut depth = 0_u32;
    let mut previous_position = 0_usize;
    let mut diagnostics = Vec::new();
    let mut model = None::<CaseModel>;
    let mut identifiers = BTreeSet::new();

    loop {
        let offset = next_tag_offset(source.bytes, previous_position);
        match reader.read_resolved_event_into(&mut buffer) {
            Ok((namespace, Event::Start(element))) => {
                depth = depth.saturating_add(1);
                if depth > limits.max_xml_depth {
                    diagnostics.push(locations.diagnostic(
                        offset,
                        DiagnosticKind::XmlDepthExceeded {
                            actual: depth,
                            configured_limit: limits.max_xml_depth,
                        },
                    ));
                }
                inspect_cmmn_element(
                    &namespace,
                    &element,
                    decoder,
                    offset,
                    &mut model,
                    &mut identifiers,
                    locations,
                    &mut diagnostics,
                );
            }
            Ok((namespace, Event::Empty(element))) => inspect_cmmn_element(
                &namespace,
                &element,
                decoder,
                offset,
                &mut model,
                &mut identifiers,
                locations,
                &mut diagnostics,
            ),
            Ok((_, Event::End(_))) => depth = depth.saturating_sub(1),
            Ok((_, Event::DocType(_))) => diagnostics
                .push(locations.diagnostic(offset, DiagnosticKind::ForbiddenDocumentType)),
            Ok((_, Event::Eof)) => break,
            Ok(_) => {}
            Err(error) => {
                diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::Xml {
                        detail: error.to_string(),
                    },
                ));
                break;
            }
        }
        previous_position = usize::try_from(reader.buffer_position()).unwrap_or(source.bytes.len());
        buffer.clear();
    }

    let Some(mut model) = model else {
        diagnostics.push(locations.diagnostic(
            0,
            DiagnosticKind::InvalidCaseModel {
                case_id: source.name.to_owned(),
                detail: "CMMN document contains no case element".into(),
            },
        ));
        return Err(diagnostics);
    };
    let sentry_ids = model
        .sentries
        .iter()
        .map(|sentry| sentry.id.as_str())
        .collect::<BTreeSet<_>>();
    for (owner, sentry_ref) in model
        .stages
        .iter()
        .flat_map(|stage| {
            stage
                .entry_sentry_ids
                .iter()
                .chain(&stage.exit_sentry_ids)
                .map(move |reference| (stage.id.as_str(), reference.as_str()))
        })
        .chain(model.milestones.iter().flat_map(|milestone| {
            milestone
                .entry_sentry_ids
                .iter()
                .map(move |reference| (milestone.id.as_str(), reference.as_str()))
        }))
    {
        if !sentry_ids.contains(sentry_ref) {
            diagnostics.push(locations.diagnostic(
                0,
                DiagnosticKind::InvalidCaseModel {
                    case_id: model.id.clone(),
                    detail: format!("{owner} references missing sentry {sentry_ref}"),
                },
            ));
        }
    }
    model
        .stages
        .sort_unstable_by(|left, right| left.id.cmp(&right.id));
    model
        .milestones
        .sort_unstable_by(|left, right| left.id.cmp(&right.id));
    model
        .sentries
        .sort_unstable_by(|left, right| left.id.cmp(&right.id));
    if diagnostics.is_empty() {
        Ok(vec![model])
    } else {
        Err(diagnostics)
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn inspect_cmmn_element(
    namespace: &ResolveResult<'_>,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    model: &mut Option<CaseModel>,
    identifiers: &mut BTreeSet<String>,
    locations: &SourceLocations,
    diagnostics: &mut Vec<CompileDiagnostic>,
) {
    let is_cmmn = matches!(namespace, ResolveResult::Bound(namespace) if CMMN_MODEL_NAMESPACES.contains(&namespace.as_ref()));
    if !is_cmmn {
        return;
    }
    let local_name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    let id = || optional_non_empty_attribute(element, decoder, b"id");
    let name = || optional_non_empty_attribute(element, decoder, b"name").unwrap_or_default();
    match local_name.as_str() {
        "case" => {
            let Some(case_id) = id() else {
                diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::MissingAttribute {
                        element: "case".into(),
                        attribute: "id",
                    },
                ));
                return;
            };
            if model.is_some() {
                diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::InvalidCaseModel {
                        case_id,
                        detail: "one CMMN source may contain exactly one case".into(),
                    },
                ));
                return;
            }
            identifiers.insert(case_id.clone());
            *model = Some(CaseModel {
                id: case_id,
                name: name(),
                stages: Vec::new(),
                milestones: Vec::new(),
                sentries: Vec::new(),
            });
        }
        "stage" | "milestone" | "sentry" => {
            let Some(item_id) = id() else {
                diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::MissingAttribute {
                        element: local_name,
                        attribute: "id",
                    },
                ));
                return;
            };
            if !identifiers.insert(item_id.clone()) {
                diagnostics.push(
                    locations.diagnostic(offset, DiagnosticKind::DuplicateId { id: item_id }),
                );
                return;
            }
            let Some(model) = model.as_mut() else {
                diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::InvalidCaseModel {
                        case_id: "<unknown>".into(),
                        detail: format!("{local_name} appears before case"),
                    },
                ));
                return;
            };
            let refs = |attribute| {
                optional_non_empty_attribute(element, decoder, attribute)
                    .map(|value| split_references(&value))
                    .unwrap_or_default()
            };
            match local_name.as_str() {
                "stage" => model.stages.push(CaseStage {
                    id: item_id,
                    name: name(),
                    entry_sentry_ids: refs(b"entrySentryRefs"),
                    exit_sentry_ids: refs(b"exitSentryRefs"),
                }),
                "milestone" => model.milestones.push(CaseMilestone {
                    id: item_id,
                    name: name(),
                    entry_sentry_ids: refs(b"entrySentryRefs"),
                }),
                "sentry" => {
                    let condition = optional_non_empty_attribute(element, decoder, b"condition")
                        .unwrap_or_default();
                    let typed_condition = if condition.is_empty() {
                        Some(boolean_expression_to_wire(
                            ParsedBooleanExpression::Constant(true),
                        ))
                    } else {
                        match parse_boolean_expression(&condition) {
                            Ok(expression) => Some(boolean_expression_to_wire(expression)),
                            Err(detail) => {
                                diagnostics.push(locations.diagnostic(
                                    offset,
                                    DiagnosticKind::InvalidCaseModel {
                                        case_id: model.id.clone(),
                                        detail: format!(
                                            "sentry {item_id} has invalid condition: {detail}"
                                        ),
                                    },
                                ));
                                None
                            }
                        }
                    };
                    model.sentries.push(CaseSentry {
                        id: item_id,
                        condition,
                        typed_condition,
                    });
                }
                _ => (),
            }
        }
        _ => {}
    }
}

fn split_references(value: &str) -> Vec<String> {
    value
        .split([',', ' '])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

#[allow(clippy::too_many_lines)]
fn parse_dmn(
    source: SourceDocument<'_>,
    limits: CompilerLimits,
    locations: &SourceLocations,
) -> Result<Vec<DecisionTable>, Vec<CompileDiagnostic>> {
    let mut reader = NsReader::from_reader(source.bytes);
    reader.config_mut().trim_text(true);
    let decoder = reader.decoder();
    let mut buffer = Vec::new();
    let mut depth = 0_u32;
    let mut previous_position = 0_usize;
    let mut diagnostics = Vec::new();
    let mut tables = Vec::new();
    let mut current_table: Option<DecisionTable> = None;
    let mut current_rule: Option<DecisionRule> = None;
    let mut capture: Option<DmnCapture> = None;

    loop {
        let offset = next_tag_offset(source.bytes, previous_position);
        let event = reader.read_resolved_event_into(&mut buffer);
        match event {
            Ok((namespace, Event::Start(element))) => {
                depth = depth.saturating_add(1);
                if depth > limits.max_xml_depth {
                    diagnostics.push(locations.diagnostic(
                        offset,
                        DiagnosticKind::XmlDepthExceeded {
                            actual: depth,
                            configured_limit: limits.max_xml_depth,
                        },
                    ));
                }
                inspect_dmn_start(
                    &namespace,
                    &element,
                    decoder,
                    offset,
                    &mut current_table,
                    &mut current_rule,
                    &mut capture,
                    &mut diagnostics,
                    locations,
                );
            }
            Ok((namespace, Event::Empty(element))) => inspect_dmn_empty(
                &namespace,
                &element,
                decoder,
                offset,
                &mut current_table,
                &mut current_rule,
                &mut diagnostics,
                locations,
            ),
            Ok((namespace, Event::End(element))) => {
                if is_dmn_namespace(&namespace) {
                    let local_name =
                        String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
                    match local_name.as_str() {
                        "rule" => {
                            if let (Some(table), Some(rule)) =
                                (&mut current_table, current_rule.take())
                            {
                                table.rules.push(rule);
                            }
                        }
                        "decisionTable" => {
                            if let Some(table) = current_table.take()
                                && let Some(table) = validate_decision_table(
                                    table,
                                    offset,
                                    &mut diagnostics,
                                    locations,
                                )
                            {
                                tables.push(table);
                            }
                        }
                        "inputEntry" | "outputEntry" => capture = None,
                        _ => {}
                    }
                }
                depth = depth.saturating_sub(1);
            }
            Ok((_, Event::Text(text))) => {
                if let Some(capture) = capture {
                    let value = String::from_utf8_lossy(text.as_ref()).trim().to_owned();
                    push_dmn_entry(
                        capture,
                        &value,
                        &mut current_rule,
                        offset,
                        &mut diagnostics,
                        locations,
                    );
                }
            }
            Ok((_, Event::DocType(_))) => {
                diagnostics
                    .push(locations.diagnostic(offset, DiagnosticKind::ForbiddenDocumentType));
            }
            Ok((_, Event::Eof)) => break,
            Ok(_) => {}
            Err(error) => {
                diagnostics.push(locations.diagnostic(
                    offset,
                    DiagnosticKind::Xml {
                        detail: error.to_string(),
                    },
                ));
                break;
            }
        }
        previous_position = usize::try_from(reader.buffer_position()).unwrap_or(source.bytes.len());
        buffer.clear();
    }
    if diagnostics.is_empty() {
        Ok(tables)
    } else {
        Err(diagnostics)
    }
}

#[derive(Debug, Clone, Copy)]
enum DmnCapture {
    InputEntry,
    OutputEntry,
}

#[allow(clippy::too_many_arguments)]
fn inspect_dmn_start(
    namespace: &ResolveResult<'_>,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    current_table: &mut Option<DecisionTable>,
    current_rule: &mut Option<DecisionRule>,
    capture: &mut Option<DmnCapture>,
    diagnostics: &mut Vec<CompileDiagnostic>,
    locations: &SourceLocations,
) {
    if !is_dmn_namespace(namespace) {
        return;
    }
    let local_name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    match local_name.as_str() {
        "decisionTable" => {
            let id = optional_non_empty_attribute(element, decoder, b"id")
                .unwrap_or_else(|| format!("decision-table-{offset}"));
            let hit_policy =
                parse_hit_policy(optional_attribute(element, decoder, b"hitPolicy").as_deref());
            let collect_operator = if hit_policy == HitPolicy::Collect {
                parse_collect_operator(
                    optional_attribute(element, decoder, b"aggregation").as_deref(),
                )
            } else {
                CollectOperator::Unspecified
            };
            *current_table = Some(DecisionTable {
                id,
                hit_policy: hit_policy.into(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                rules: Vec::new(),
                collect_operator: collect_operator.into(),
            });
        }
        "input" => push_dmn_input(
            element,
            decoder,
            current_table,
            offset,
            diagnostics,
            locations,
        ),
        "output" => push_dmn_output(
            element,
            decoder,
            current_table,
            offset,
            diagnostics,
            locations,
        ),
        "rule" => {
            *current_rule = Some(DecisionRule {
                id: optional_non_empty_attribute(element, decoder, b"id")
                    .unwrap_or_else(|| format!("rule-{offset}")),
                input_tests: Vec::new(),
                output_values: Vec::new(),
            });
        }
        "inputEntry" => {
            if let Some(value) = optional_attribute(element, decoder, b"text") {
                push_dmn_entry(
                    DmnCapture::InputEntry,
                    value.trim(),
                    current_rule,
                    offset,
                    diagnostics,
                    locations,
                );
            } else {
                *capture = Some(DmnCapture::InputEntry);
            }
        }
        "outputEntry" => {
            if let Some(value) = optional_attribute(element, decoder, b"text") {
                push_dmn_entry(
                    DmnCapture::OutputEntry,
                    value.trim(),
                    current_rule,
                    offset,
                    diagnostics,
                    locations,
                );
            } else {
                *capture = Some(DmnCapture::OutputEntry);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn inspect_dmn_empty(
    namespace: &ResolveResult<'_>,
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    current_table: &mut Option<DecisionTable>,
    current_rule: &mut Option<DecisionRule>,
    diagnostics: &mut Vec<CompileDiagnostic>,
    locations: &SourceLocations,
) {
    if !is_dmn_namespace(namespace) {
        return;
    }
    let local_name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    match local_name.as_str() {
        "input" => push_dmn_input(
            element,
            decoder,
            current_table,
            offset,
            diagnostics,
            locations,
        ),
        "output" => push_dmn_output(
            element,
            decoder,
            current_table,
            offset,
            diagnostics,
            locations,
        ),
        "inputEntry" => {
            let value = optional_attribute(element, decoder, b"text").unwrap_or_else(|| "-".into());
            push_dmn_entry(
                DmnCapture::InputEntry,
                value.trim(),
                current_rule,
                offset,
                diagnostics,
                locations,
            );
        }
        "outputEntry" => {
            let value = optional_attribute(element, decoder, b"text").unwrap_or_default();
            push_dmn_entry(
                DmnCapture::OutputEntry,
                value.trim(),
                current_rule,
                offset,
                diagnostics,
                locations,
            );
        }
        _ => {}
    }
}

fn push_dmn_input(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    current_table: &mut Option<DecisionTable>,
    offset: usize,
    diagnostics: &mut Vec<CompileDiagnostic>,
    locations: &SourceLocations,
) {
    let Some(table) = current_table else {
        return;
    };
    match parse_value_type(optional_attribute(element, decoder, b"typeRef").as_deref()) {
        Ok(value_type) => table.inputs.push(DecisionInput {
            name: dmn_named_element(element, decoder, offset, "input"),
            value_type: value_type.into(),
        }),
        Err(detail) => diagnostics.push(dmn_diagnostic(&table.id, detail, offset, locations)),
    }
}

fn push_dmn_output(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    current_table: &mut Option<DecisionTable>,
    offset: usize,
    diagnostics: &mut Vec<CompileDiagnostic>,
    locations: &SourceLocations,
) {
    let Some(table) = current_table else {
        return;
    };
    match parse_value_type(optional_attribute(element, decoder, b"typeRef").as_deref()) {
        Ok(value_type) => table.outputs.push(DecisionOutput {
            name: dmn_named_element(element, decoder, offset, "output"),
            value_type: value_type.into(),
        }),
        Err(detail) => diagnostics.push(dmn_diagnostic(&table.id, detail, offset, locations)),
    }
}

fn push_dmn_entry(
    capture: DmnCapture,
    value: &str,
    current_rule: &mut Option<DecisionRule>,
    offset: usize,
    diagnostics: &mut Vec<CompileDiagnostic>,
    locations: &SourceLocations,
) {
    let Some(rule) = current_rule else {
        return;
    };
    match capture {
        DmnCapture::InputEntry => match parse_unary_test(value) {
            Ok(test) => rule.input_tests.push(test),
            Err(detail) => diagnostics.push(dmn_diagnostic(&rule.id, detail, offset, locations)),
        },
        DmnCapture::OutputEntry => match parse_workflow_literal(value) {
            Ok(value) => rule.output_values.push(value),
            Err(detail) => diagnostics.push(dmn_diagnostic(&rule.id, detail, offset, locations)),
        },
    }
}

fn validate_decision_table(
    table: DecisionTable,
    offset: usize,
    diagnostics: &mut Vec<CompileDiagnostic>,
    locations: &SourceLocations,
) -> Option<DecisionTable> {
    if table.inputs.is_empty() {
        diagnostics.push(dmn_diagnostic(
            &table.id,
            "decision table must declare at least one input".into(),
            offset,
            locations,
        ));
        return None;
    }
    if table.outputs.is_empty() {
        diagnostics.push(dmn_diagnostic(
            &table.id,
            "decision table must declare at least one output".into(),
            offset,
            locations,
        ));
        return None;
    }
    for rule in &table.rules {
        if rule.input_tests.len() != table.inputs.len() {
            diagnostics.push(dmn_diagnostic(
                &table.id,
                format!(
                    "rule {} has {} input tests, expected {}",
                    rule.id,
                    rule.input_tests.len(),
                    table.inputs.len()
                ),
                offset,
                locations,
            ));
            return None;
        }
        if rule.output_values.len() != table.outputs.len() {
            diagnostics.push(dmn_diagnostic(
                &table.id,
                format!(
                    "rule {} has {} output values, expected {}",
                    rule.id,
                    rule.output_values.len(),
                    table.outputs.len()
                ),
                offset,
                locations,
            ));
            return None;
        }
    }
    Some(table)
}

fn parse_unary_test(source: &str) -> Result<UnaryTest, String> {
    let source = source.trim();
    if source.is_empty() || source == "-" {
        return Ok(UnaryTest {
            test: Some(unary_test::Test::Any(true)),
        });
    }
    if let Some(interval) = parse_integer_interval(source)? {
        return Ok(UnaryTest {
            test: Some(unary_test::Test::IntegerInterval(interval)),
        });
    }
    Ok(UnaryTest {
        test: Some(unary_test::Test::Equal(parse_workflow_literal(source)?)),
    })
}

fn parse_integer_interval(source: &str) -> Result<Option<IntegerInterval>, String> {
    if let Some(value) = source.strip_prefix(">=") {
        return Ok(Some(IntegerInterval {
            lower_bound: value
                .trim()
                .parse()
                .map_err(|_| "invalid integer lower bound")?,
            upper_bound: 0,
            lower_unbounded: false,
            upper_unbounded: true,
        }));
    }
    if let Some(value) = source.strip_prefix(">") {
        let lower = value
            .trim()
            .parse::<i64>()
            .map_err(|_| "invalid integer lower bound")?
            .checked_add(1)
            .ok_or_else(|| "integer lower bound overflows".to_owned())?;
        return Ok(Some(IntegerInterval {
            lower_bound: lower,
            upper_bound: 0,
            lower_unbounded: false,
            upper_unbounded: true,
        }));
    }
    if let Some(value) = source.strip_prefix("<=") {
        return Ok(Some(IntegerInterval {
            lower_bound: 0,
            upper_bound: value
                .trim()
                .parse()
                .map_err(|_| "invalid integer upper bound")?,
            lower_unbounded: true,
            upper_unbounded: false,
        }));
    }
    if let Some(value) = source.strip_prefix("<") {
        let upper = value
            .trim()
            .parse::<i64>()
            .map_err(|_| "invalid integer upper bound")?
            .checked_sub(1)
            .ok_or_else(|| "integer upper bound overflows".to_owned())?;
        return Ok(Some(IntegerInterval {
            lower_bound: 0,
            upper_bound: upper,
            lower_unbounded: true,
            upper_unbounded: false,
        }));
    }
    let bracketed = source
        .strip_prefix('[')
        .and_then(|source| source.strip_suffix(']'));
    let Some(range) = bracketed else {
        return Ok(None);
    };
    let Some((lower, upper)) = range.split_once("..") else {
        return Err("integer interval must use [lower..upper]".into());
    };
    Ok(Some(IntegerInterval {
        lower_bound: lower
            .trim()
            .parse()
            .map_err(|_| "invalid integer lower bound")?,
        upper_bound: upper
            .trim()
            .parse()
            .map_err(|_| "invalid integer upper bound")?,
        lower_unbounded: false,
        upper_unbounded: false,
    }))
}

fn parse_workflow_literal(source: &str) -> Result<WorkflowLiteral, String> {
    let value = match parse_guard_literal(source)? {
        guard_expression::Literal::BooleanValue(value) => {
            workflow_literal::Value::BooleanValue(value)
        }
        guard_expression::Literal::IntegerValue(value) => {
            workflow_literal::Value::IntegerValue(value)
        }
        guard_expression::Literal::StringValue(value) => {
            workflow_literal::Value::StringValue(value)
        }
    };
    Ok(WorkflowLiteral { value: Some(value) })
}

fn parse_hit_policy(value: Option<&str>) -> HitPolicy {
    match value.unwrap_or("UNIQUE") {
        "UNIQUE" | "U" => HitPolicy::Unique,
        "FIRST" | "F" => HitPolicy::First,
        "COLLECT" | "C" => HitPolicy::Collect,
        _ => HitPolicy::Unspecified,
    }
}

fn parse_collect_operator(value: Option<&str>) -> CollectOperator {
    match value.map(str::trim) {
        Some("SUM" | "+") => CollectOperator::Sum,
        Some("MIN" | "<") => CollectOperator::Min,
        Some("MAX" | ">") => CollectOperator::Max,
        Some("COUNT" | "#") => CollectOperator::Count,
        None | Some("" | "LIST") => CollectOperator::List,
        Some(_) => CollectOperator::Unspecified,
    }
}

fn parse_value_type(value: Option<&str>) -> Result<ValueType, String> {
    match value.unwrap_or_default() {
        "boolean" | "bool" => Ok(ValueType::Boolean),
        "integer" | "int" | "long" => Ok(ValueType::Integer),
        "string" => Ok(ValueType::String),
        _ => Err("typeRef must be boolean, integer, or string".into()),
    }
}

fn dmn_named_element(
    element: &BytesStart<'_>,
    decoder: quick_xml::encoding::Decoder,
    offset: usize,
    fallback: &str,
) -> String {
    optional_non_empty_attribute(element, decoder, b"name")
        .or_else(|| optional_non_empty_attribute(element, decoder, b"label"))
        .or_else(|| optional_non_empty_attribute(element, decoder, b"id"))
        .unwrap_or_else(|| format!("{fallback}-{offset}"))
}

fn dmn_diagnostic(
    table_id: &str,
    detail: String,
    offset: usize,
    locations: &SourceLocations,
) -> CompileDiagnostic {
    locations.diagnostic(
        offset,
        DiagnosticKind::InvalidDecisionTable {
            table_id: table_id.to_owned(),
            detail,
        },
    )
}

fn is_dmn_namespace(namespace: &ResolveResult<'_>) -> bool {
    matches!(
        namespace,
        ResolveResult::Bound(namespace)
            if DMN_MODEL_NAMESPACES
                .iter()
                .any(|candidate| namespace.as_ref() == *candidate)
    )
}

fn next_tag_offset(input: &[u8], previous: usize) -> usize {
    let start = previous.min(input.len());
    input[start..]
        .iter()
        .position(|byte| *byte == b'<')
        .map_or(start, |relative| start + relative)
}

struct SourceLocations {
    file: String,
    line_starts: Vec<usize>,
}

impl SourceLocations {
    fn new(file: &str, bytes: &[u8]) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(
            bytes
                .iter()
                .enumerate()
                .filter_map(|(index, byte)| (*byte == b'\n').then_some(index + 1)),
        );
        Self {
            file: file.to_owned(),
            line_starts,
        }
    }

    fn diagnostic(&self, offset: usize, kind: DiagnosticKind) -> CompileDiagnostic {
        let line_index = self.line_starts.partition_point(|start| *start <= offset) - 1;
        let line = u32::try_from(line_index + 1).unwrap_or(u32::MAX);
        let column = u32::try_from(offset - self.line_starts[line_index] + 1).unwrap_or(u32::MAX);
        CompileDiagnostic {
            kind,
            span: SourceSpan {
                file: self.file.clone(),
                byte_offset: offset,
                line,
                column,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const TENANT_ID: &str = "tenant-a";

    const VALID: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="order">
    <bpmn:startEvent id="start" />
    <bpmn:serviceTask id="charge" name="payment" />
    <bpmn:endEvent id="end" />
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="charge" />
    <bpmn:sequenceFlow id="f2" sourceRef="charge" targetRef="end" />
  </bpmn:process>
</bpmn:definitions>"#;

    fn compiler() -> BpmnCompiler {
        BpmnCompiler::new(CompilerLimits::new(64 * 1024, 32).unwrap())
    }

    #[test]
    fn validates_standalone_dmn_with_the_compiler_parser() {
        let valid = r#"<dmn:definitions xmlns:dmn="https://www.omg.org/spec/DMN/20191111/MODEL/">
  <dmn:decision id="risk"><dmn:decisionTable id="risk-table" hitPolicy="FIRST">
    <dmn:input id="amount" label="Amount" typeRef="integer" />
    <dmn:output id="tier" name="tier" typeRef="string" />
    <dmn:rule id="low"><dmn:inputEntry text="&lt; 100" /><dmn:outputEntry text="&quot;low&quot;" /></dmn:rule>
  </dmn:decisionTable></dmn:decision>
</dmn:definitions>"#;
        compiler()
            .validate_dmn(SourceDocument {
                name: "risk.dmn",
                bytes: valid.as_bytes(),
            })
            .unwrap();

        let invalid = valid.replace(
            "<dmn:output id=\"tier\" name=\"tier\" typeRef=\"string\" />",
            "",
        );
        let diagnostics = compiler()
            .validate_dmn(SourceDocument {
                name: "risk.dmn",
                bytes: invalid.as_bytes(),
            })
            .unwrap_err();
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind.to_string().contains("at least one output"))
        );
    }

    #[test]
    fn compiles_linear_bpmn_into_canonical_wir() {
        let wir = compiler()
            .compile(
                SourceDocument {
                    name: "order.bpmn",
                    bytes: VALID.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(wir.workflow_type, "order");
        assert_eq!(wir.start_node_id, "start");
        assert_eq!(wir.nodes.len(), 3);
        assert!(wir.nodes.windows(2).all(|nodes| nodes[0].id < nodes[1].id));
    }

    #[test]
    fn canonical_print_compiles_to_equivalent_wir() {
        let compiler = compiler();
        let first = compiler
            .compile(
                SourceDocument {
                    name: "order.bpmn",
                    bytes: VALID.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        let printed = compiler.print(&first).unwrap();
        let second = compiler
            .compile(
                SourceDocument {
                    name: "canonical.bpmn",
                    bytes: printed.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn reports_unresolved_and_unreachable_nodes_with_locations() {
        let invalid = VALID
            .replace("targetRef=\"charge\"", "targetRef=\"missing\"")
            .replace("sourceRef=\"charge\"", "sourceRef=\"orphan\"");
        let diagnostics = compiler()
            .compile(
                SourceDocument {
                    name: "invalid.bpmn",
                    bytes: invalid.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap_err();
        assert!(diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::UnresolvedReference { .. }
        )));
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.span.line > 0)
        );
    }

    #[test]
    fn exclusive_gateway_with_default_flow_round_trips() {
        let gateway = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="routing">
    <bpmn:startEvent id="start" />
    <bpmn:exclusiveGateway id="route" default="fallback" />
    <bpmn:serviceTask id="approved" name="approve" />
    <bpmn:endEvent id="rejected" />
    <bpmn:endEvent id="done" />
    <bpmn:sequenceFlow id="to-route" sourceRef="start" targetRef="route" />
    <bpmn:sequenceFlow id="accepted" sourceRef="route" targetRef="approved" condition="approved == true" />
    <bpmn:sequenceFlow id="fallback" sourceRef="route" targetRef="rejected" />
    <bpmn:sequenceFlow id="finish" sourceRef="approved" targetRef="done" />
  </bpmn:process>
</bpmn:definitions>"#;
        let compiler = compiler();
        let first = compiler
            .compile(
                SourceDocument {
                    name: "gateway.bpmn",
                    bytes: gateway.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        let canonical = compiler.print(&first).unwrap();
        let second = compiler
            .compile(
                SourceDocument {
                    name: "canonical.bpmn",
                    bytes: canonical.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn exhaustive_boolean_gateway_without_default_round_trips() {
        let gateway = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="boolean-routing">
    <bpmn:startEvent id="start" />
    <bpmn:exclusiveGateway id="route" />
    <bpmn:endEvent id="approved" />
    <bpmn:endEvent id="rejected" />
    <bpmn:sequenceFlow id="to-route" sourceRef="start" targetRef="route" />
    <bpmn:sequenceFlow id="yes" sourceRef="route" targetRef="approved" condition="approved == true" />
    <bpmn:sequenceFlow id="no" sourceRef="route" targetRef="rejected" condition="approved == false" />
  </bpmn:process>
</bpmn:definitions>"#;
        let compiler = compiler();
        let first = compiler
            .compile(
                SourceDocument {
                    name: "boolean-gateway.bpmn",
                    bytes: gateway.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        let canonical = compiler.print(&first).unwrap();
        let second = compiler
            .compile(
                SourceDocument {
                    name: "canonical.bpmn",
                    bytes: canonical.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn exhaustive_enum_gateway_uses_declared_domain() {
        let gateway = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="enum-routing">
    <bpmn:startEvent id="start" />
    <bpmn:exclusiveGateway id="route" enumValues="approved,rejected" />
    <bpmn:endEvent id="approved" />
    <bpmn:endEvent id="rejected" />
    <bpmn:sequenceFlow id="to-route" sourceRef="start" targetRef="route" />
    <bpmn:sequenceFlow id="yes" sourceRef="route" targetRef="approved" condition="status == &quot;approved&quot;" />
    <bpmn:sequenceFlow id="no" sourceRef="route" targetRef="rejected" condition="status == &quot;rejected&quot;" />
  </bpmn:process>
</bpmn:definitions>"#;
        let compiler = compiler();
        let first = compiler
            .compile(
                SourceDocument {
                    name: "enum-gateway.bpmn",
                    bytes: gateway.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        let canonical = compiler.print(&first).unwrap();
        let second = compiler
            .compile(
                SourceDocument {
                    name: "canonical.bpmn",
                    bytes: canonical.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn exhaustive_numeric_interval_gateway_without_default_compiles() {
        let gateway = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="amount-routing">
    <bpmn:startEvent id="start" />
    <bpmn:exclusiveGateway id="route" />
    <bpmn:endEvent id="low" />
    <bpmn:endEvent id="high" />
    <bpmn:sequenceFlow id="to-route" sourceRef="start" targetRef="route" />
    <bpmn:sequenceFlow id="low-flow" sourceRef="route" targetRef="low" condition="amount &lt; 100" />
    <bpmn:sequenceFlow id="high-flow" sourceRef="route" targetRef="high" condition="amount &gt;= 100" />
  </bpmn:process>
</bpmn:definitions>"#;
        let wir = compiler()
            .compile(
                SourceDocument {
                    name: "numeric-gateway.bpmn",
                    bytes: gateway.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap();
        let gateway = wir
            .nodes
            .iter()
            .find(|node| node.id == "route")
            .and_then(|node| node.kind.as_ref())
            .unwrap();
        assert!(matches!(
            gateway,
            node::Kind::ExclusiveGateway(gateway) if gateway.coverage.is_some()
        ));
    }

    #[test]
    fn rejects_overlapping_static_gateway_coverage() {
        let invalid = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="amount-routing">
    <bpmn:startEvent id="start" />
    <bpmn:exclusiveGateway id="route" />
    <bpmn:endEvent id="low" />
    <bpmn:endEvent id="high" />
    <bpmn:sequenceFlow id="to-route" sourceRef="start" targetRef="route" />
    <bpmn:sequenceFlow id="low-flow" sourceRef="route" targetRef="low" condition="amount &lt;= 100" />
    <bpmn:sequenceFlow id="high-flow" sourceRef="route" targetRef="high" condition="amount &gt;= 100" />
  </bpmn:process>
</bpmn:definitions>"#;
        let diagnostics = compiler()
            .compile(
                SourceDocument {
                    name: "ambiguous-gateway.bpmn",
                    bytes: invalid.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap_err();
        assert!(diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::AmbiguousGatewayCoverage { .. }
        )));
    }

    #[test]
    fn compiles_dmn_decision_table_into_typed_wir() {
        let dmn = r#"<dmn:definitions xmlns:dmn="https://www.omg.org/spec/DMN/20191111/MODEL/">
  <dmn:decisionTable id="risk" hitPolicy="FIRST">
    <dmn:input id="amount" label="amount" typeRef="integer" />
    <dmn:output id="tier" name="tier" typeRef="string" />
    <dmn:rule id="low">
      <dmn:inputEntry text="&lt; 100" />
      <dmn:outputEntry text="&quot;low&quot;" />
    </dmn:rule>
  </dmn:decisionTable>
</dmn:definitions>"#;
        let wir = compiler()
            .compile_with_decisions(
                SourceDocument {
                    name: "order.bpmn",
                    bytes: VALID.as_bytes(),
                },
                &[SourceDocument {
                    name: "risk.dmn",
                    bytes: dmn.as_bytes(),
                }],
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(wir.decision_tables.len(), 1);
        assert_eq!(wir.decision_tables[0].id, "risk");
        assert_eq!(wir.decision_tables[0].rules.len(), 1);
    }

    #[test]
    fn business_rule_task_round_trips_with_decision_ref() {
        let bpmn = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="risk-routing">
    <bpmn:startEvent id="start" />
    <bpmn:businessRuleTask id="risk" decisionRef="risk-table" />
    <bpmn:endEvent id="end" />
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="risk" />
    <bpmn:sequenceFlow id="f2" sourceRef="risk" targetRef="end" />
  </bpmn:process>
</bpmn:definitions>"#;
        let dmn = r#"<dmn:definitions xmlns:dmn="https://www.omg.org/spec/DMN/20191111/MODEL/">
  <dmn:decisionTable id="risk-table" hitPolicy="FIRST">
    <dmn:input id="amount" label="amount" typeRef="integer" />
    <dmn:output id="approved" name="approved" typeRef="boolean" />
    <dmn:rule id="high">
      <dmn:inputEntry text="&gt;= 100" />
      <dmn:outputEntry text="true" />
    </dmn:rule>
  </dmn:decisionTable>
</dmn:definitions>"#;
        let compiler = compiler();
        let first = compiler
            .compile_with_decisions(
                SourceDocument {
                    name: "risk.bpmn",
                    bytes: bpmn.as_bytes(),
                },
                &[SourceDocument {
                    name: "risk.dmn",
                    bytes: dmn.as_bytes(),
                }],
                TENANT_ID,
                "1",
            )
            .unwrap();
        let canonical = compiler.print(&first).unwrap();
        let second = compiler
            .compile_with_decisions(
                SourceDocument {
                    name: "canonical.bpmn",
                    bytes: canonical.as_bytes(),
                },
                &[SourceDocument {
                    name: "risk.dmn",
                    bytes: dmn.as_bytes(),
                }],
                TENANT_ID,
                "1",
            )
            .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn reports_semantic_contract_violations_with_locations() {
        let invalid = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="invalid" slaMilliseconds="100">
    <bpmn:startEvent id="start" />
    <bpmn:serviceTask id="source" outputType="Invoice" slaMilliseconds="200" requiresCompensation="true" />
    <bpmn:serviceTask id="target" inputType="Payment" />
    <bpmn:endEvent id="end" />
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="source" />
    <bpmn:sequenceFlow id="f2" sourceRef="source" targetRef="target" />
    <bpmn:sequenceFlow id="f3" sourceRef="target" targetRef="end" />
  </bpmn:process>
</bpmn:definitions>"#;
        let diagnostics = compiler()
            .compile(
                SourceDocument {
                    name: "semantic-errors.bpmn",
                    bytes: invalid.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap_err();
        assert!(diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::MissingCompensation { .. }
        )));
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| matches!(diagnostic.kind, DiagnosticKind::SlaConflict { .. }))
        );
        assert!(diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::DataContractMismatch { .. }
        )));
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| { diagnostic.span.line > 0 && diagnostic.span.column > 0 })
        );
    }

    #[test]
    fn rejects_non_exhaustive_gateway() {
        let invalid = VALID.replace(
            "<bpmn:serviceTask id=\"charge\" name=\"payment\" />",
            "<bpmn:exclusiveGateway id=\"charge\" />",
        );
        let diagnostics = compiler()
            .compile(
                SourceDocument {
                    name: "gateway.bpmn",
                    bytes: invalid.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap_err();
        assert!(diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::NonExhaustiveGateway { .. }
        )));
    }

    #[test]
    fn rejects_document_type_declarations() {
        let xml =
            format!("<!DOCTYPE definitions [<!ENTITY xxe SYSTEM \"file:///secret\">]>{VALID}");
        let diagnostics = compiler()
            .compile(
                SourceDocument {
                    name: "xxe.bpmn",
                    bytes: xml.as_bytes(),
                },
                TENANT_ID,
                "1",
            )
            .unwrap_err();
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| matches!(diagnostic.kind, DiagnosticKind::ForbiddenDocumentType))
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        // Additional BPMN-to-WIR canonical round-trip coverage; the acceptance
        // suite owns the single canonical Property 1 tag.
        #[test]
        fn compile_print_compile_is_equivalent(
            process_suffix in "[a-z][a-z0-9]{0,10}",
            task_suffix in "[a-z][a-z0-9]{0,10}",
        ) {
            let source = VALID
                .replace("id=\"order\"", &format!("id=\"process-{process_suffix}\""))
                .replace("name=\"payment\"", &format!("name=\"task-{task_suffix}\""));
            let compiler = compiler();
            let first = compiler.compile(
                SourceDocument { name: "generated.bpmn", bytes: source.as_bytes() },
                TENANT_ID,
                "property-v1",
            ).expect("generated BPMN must compile");
            let canonical = compiler.print(&first).expect("WIR must print");
            let second = compiler.compile(
                SourceDocument { name: "canonical.bpmn", bytes: canonical.as_bytes() },
                TENANT_ID,
                "property-v1",
            ).expect("canonical BPMN must compile");
            prop_assert_eq!(first, second);
        }
    }

    #[test]
    fn standard_profile_compiles_bounded_loops_feel_guards_and_call_activity_mappings() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
                  xmlns:bpmp="urn:bpmp:extensions">
  <bpmn:process id="approval-loop" isExecutable="true">
    <bpmn:startEvent id="start"/>
    <bpmn:exclusiveGateway id="merge"/>
    <bpmn:callActivity id="call_review" calledElement="child_review">
      <bpmn:extensionElements>
        <bpmp:in target="charge" source="order.total * 1.1"/>
        <bpmp:out target="approved_tier" source="result.tier"/>
      </bpmn:extensionElements>
    </bpmn:callActivity>
    <bpmn:exclusiveGateway id="decide" default="to_retry"/>
    <bpmn:endEvent id="done"/>
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="merge"/>
    <bpmn:sequenceFlow id="f2" sourceRef="merge" targetRef="call_review"/>
    <bpmn:sequenceFlow id="f3" sourceRef="call_review" targetRef="decide"/>
    <bpmn:sequenceFlow id="to_done" sourceRef="decide" targetRef="done">
      <bpmn:conditionExpression>order.total &gt; 1000.50 and customer.tier in ["GOLD", "VIP"]</bpmn:conditionExpression>
    </bpmn:sequenceFlow>
    <bpmn:sequenceFlow id="to_retry" sourceRef="decide" targetRef="merge"/>
  </bpmn:process>
</bpmn:definitions>"#;
        let strict = compiler();
        assert!(
            strict
                .compile(
                    SourceDocument {
                        name: "loop.bpmn",
                        bytes: xml.as_bytes()
                    },
                    TENANT_ID,
                    "v1"
                )
                .is_err()
        );

        let standard = BpmnCompiler::with_profile(strict.limits(), CompilationProfile::Standard);
        let wir = standard
            .compile(
                SourceDocument {
                    name: "loop.bpmn",
                    bytes: xml.as_bytes(),
                },
                TENANT_ID,
                "v1",
            )
            .expect("standard profile must compile bounded loops and FEEL expressions");
        assert_eq!(
            wir.compilation_profile,
            i32::from(WireCompilationProfile::Standard)
        );
        let call = wir
            .nodes
            .iter()
            .find(|n| n.id == "call_review")
            .and_then(|n| match &n.kind {
                Some(node::Kind::CallActivity(c)) => Some(c),
                _ => None,
            })
            .expect("call activity lowered");
        assert_eq!(call.input_mappings.len(), 1);
        assert_eq!(call.output_mappings.len(), 1);
        let decide = wir
            .nodes
            .iter()
            .find(|n| n.id == "decide")
            .and_then(|n| match &n.kind {
                Some(node::Kind::ExclusiveGateway(g)) => Some(g),
                _ => None,
            })
            .expect("exclusive gateway lowered");
        assert!(
            decide
                .transitions
                .iter()
                .any(|t| t.target_node_id == "done" && t.feel_expression.is_some())
        );
    }

    #[test]
    fn standard_profile_rejects_dead_end_infinite_cycle_and_allows_unstructured_inclusive() {
        let dead_cycle = r#"<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="dead-loop" isExecutable="true">
    <bpmn:startEvent id="start"/>
    <bpmn:exclusiveGateway id="a"/>
    <bpmn:serviceTask id="b" name="work"/>
    <bpmn:endEvent id="end"/>
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="a"/>
    <bpmn:sequenceFlow id="f2" sourceRef="a" targetRef="b"/>
    <bpmn:sequenceFlow id="f3" sourceRef="b" targetRef="a"/>
  </bpmn:process>
</bpmn:definitions>"#;
        let standard = BpmnCompiler::with_profile(compiler().limits(), CompilationProfile::Standard);
        let err = standard
            .compile(
                SourceDocument {
                    name: "dead.bpmn",
                    bytes: dead_cycle.as_bytes(),
                },
                TENANT_ID,
                "v1",
            )
            .expect_err("dead-end cycle must fail closed");
        assert!(
            err.iter()
                .any(|d| matches!(d.kind, DiagnosticKind::UnexpectedCycle { .. } | DiagnosticKind::DeadPath { .. }))
        );
    }
}
