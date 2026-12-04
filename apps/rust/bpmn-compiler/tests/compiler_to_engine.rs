use bpmn_compiler::{BpmnCompiler, CompilationProfile, CompilerLimits, SourceDocument};
use bpmp_contracts::{Ed25519Signer, Ed25519Verifier, WirCodec};
use bpmp_domain_core::{
    BoundaryRuntimePolicy, CaseModelId, Command, ConfigId, ConfigVersion, ConfigurationScope,
    DEFAULT_HISTORY_LEVEL, DEFAULT_MAX_EXPRESSION_EVAL_STEPS, DEFAULT_MAX_LOOP_ITERATIONS,
    DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS, DecisionContext, DomainEvent, EnginePolicy,
    EngineWorkerPolicy, InstanceState, KeyScope, Lifecycle, ListenerEvent, LocalWasmPolicy,
    NodeId, PolicyVersion, RemoteWorkerPolicy, ResolvedConfigSnapshot, RetryPolicy, ScopeKind,
    TenantId, WorkflowValue, decide, rehydrate,
};
use bpmp_engine::WirLoader;
use proptest::prelude::*;
use std::collections::BTreeMap;

const TENANT_ID: &str = "tenant-a";

const BPMN: &str = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="shipment">
    <bpmn:startEvent id="start" />
    <bpmn:serviceTask id="dispatch" name="dispatch-shipment" />
    <bpmn:endEvent id="end" />
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="dispatch" />
    <bpmn:sequenceFlow id="f2" sourceRef="dispatch" targetRef="end" />
  </bpmn:process>
</bpmn:definitions>"#;

const CMMN: &str = r#"<cmmn:definitions xmlns:cmmn="https://www.omg.org/spec/CMMN/20151109/MODEL">
  <cmmn:case id="claim">
    <cmmn:stage id="assessment" entrySentryRefs="documents-ready" />
    <cmmn:milestone id="accepted" entrySentryRefs="documents-ready" />
    <cmmn:sentry id="documents-ready" condition="documents == true and score >= 80" />
  </cmmn:case>
</cmmn:definitions>"#;

const GATEWAY_BPMN: &str = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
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

const EXHAUSTIVE_GATEWAY_BPMN: &str = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="exhaustive-routing">
    <bpmn:startEvent id="start" />
    <bpmn:exclusiveGateway id="route" />
    <bpmn:endEvent id="approved" />
    <bpmn:endEvent id="rejected" />
    <bpmn:sequenceFlow id="to-route" sourceRef="start" targetRef="route" />
    <bpmn:sequenceFlow id="yes" sourceRef="route" targetRef="approved" condition="approved == true" />
    <bpmn:sequenceFlow id="no" sourceRef="route" targetRef="rejected" condition="approved == false" />
  </bpmn:process>
</bpmn:definitions>"#;

#[test]
fn compiler_artifact_loads_into_the_authoritative_engine_domain() {
    let compiler = BpmnCompiler::new(CompilerLimits::new(64 * 1024, 32).unwrap());
    let wir = compiler
        .compile(
            SourceDocument {
                name: "shipment.bpmn",
                bytes: BPMN.as_bytes(),
            },
            TENANT_ID,
            "2026-07-18.1",
        )
        .unwrap();
    let signer = Ed25519Signer::from_bytes(&[11; 32]);
    let verifier = Ed25519Verifier::from_bytes(&signer.verifying_key_bytes()).unwrap();
    let artifact = WirCodec::seal(wir, &signer).unwrap();

    let definition = WirLoader::load(&artifact, &verifier).unwrap();

    assert_eq!(definition.workflow_type.as_str(), "shipment");
    assert_eq!(definition.workflow_version.as_str(), "2026-07-18.1");
    assert_eq!(definition.tenant_id.as_str(), TENANT_ID);
}

#[test]
fn compiled_cmmn_sentry_loads_as_executable_typed_expression() {
    let compiler = BpmnCompiler::new(CompilerLimits::new(64 * 1024, 32).unwrap());
    let wir = compiler
        .compile_with_models(
            SourceDocument {
                name: "shipment.bpmn",
                bytes: BPMN.as_bytes(),
            },
            &[],
            &[SourceDocument {
                name: "claim.cmmn",
                bytes: CMMN.as_bytes(),
            }],
            TENANT_ID,
            "1",
        )
        .unwrap();
    let signer = Ed25519Signer::from_bytes(&[19; 32]);
    let verifier = Ed25519Verifier::from_bytes(&signer.verifying_key_bytes()).unwrap();
    let definition = WirLoader::load(&WirCodec::seal(wir, &signer).unwrap(), &verifier).unwrap();
    let model = definition
        .case_model(&CaseModelId::new("claim").unwrap())
        .unwrap();
    let facts = BTreeMap::from([
        ("documents".into(), WorkflowValue::Boolean(true)),
        ("score".into(), WorkflowValue::Integer(90)),
    ]);

    assert!(model.sentries[0].condition.evaluate(&facts).unwrap());
}

#[test]
fn typed_gateway_artifact_loads_into_the_authoritative_engine_domain() {
    let compiler = BpmnCompiler::new(CompilerLimits::new(64 * 1024, 32).unwrap());
    let wir = compiler
        .compile(
            SourceDocument {
                name: "routing.bpmn",
                bytes: GATEWAY_BPMN.as_bytes(),
            },
            TENANT_ID,
            "1",
        )
        .unwrap();
    let signer = Ed25519Signer::from_bytes(&[12; 32]);
    let verifier = Ed25519Verifier::from_bytes(&signer.verifying_key_bytes()).unwrap();
    let artifact = WirCodec::seal(wir, &signer).unwrap();

    let definition = WirLoader::load(&artifact, &verifier).unwrap();

    assert_eq!(definition.workflow_type.as_str(), "routing");
}

#[test]
fn statically_exhaustive_gateway_artifact_loads_into_the_authoritative_engine_domain() {
    let compiler = BpmnCompiler::new(CompilerLimits::new(64 * 1024, 32).unwrap());
    let wir = compiler
        .compile(
            SourceDocument {
                name: "exhaustive-routing.bpmn",
                bytes: EXHAUSTIVE_GATEWAY_BPMN.as_bytes(),
            },
            TENANT_ID,
            "1",
        )
        .unwrap();
    let signer = Ed25519Signer::from_bytes(&[13; 32]);
    let verifier = Ed25519Verifier::from_bytes(&signer.verifying_key_bytes()).unwrap();
    let artifact = WirCodec::seal(wir, &signer).unwrap();

    let definition = WirLoader::load(&artifact, &verifier).unwrap();

    assert_eq!(definition.workflow_type.as_str(), "exhaustive-routing");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(100))]

    #[test]
    fn compile_print_compile_round_trip_is_equivalent_at_public_api_boundary(
        process_suffix in "[a-z][a-z0-9]{0,10}",
        task_suffix in "[a-z][a-z0-9]{0,10}",
    ) {
        let source = BPMN
            .replace("id=\"shipment\"", &format!("id=\"shipment-{process_suffix}\""))
            .replace("name=\"dispatch-shipment\"", &format!("name=\"dispatch-{task_suffix}\""));
        let compiler = BpmnCompiler::new(CompilerLimits::new(64 * 1024, 32).unwrap());
        let first = compiler
            .compile(
                SourceDocument {
                    name: "generated.bpmn",
                    bytes: source.as_bytes(),
                },
                TENANT_ID,
                "property-v1",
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
                "property-v1",
            )
            .unwrap();
        prop_assert_eq!(first, second);
    }
}

fn test_config() -> ResolvedConfigSnapshot {
    ResolvedConfigSnapshot::new(
        ConfigId::new("cfg-1").unwrap(),
        ConfigVersion::new("cfg-v1").unwrap(),
        PolicyVersion::new("pol-v1").unwrap(),
        1,
        vec![ConfigurationScope::new(ScopeKind::Platform, "default").unwrap()],
        [3; 32],
        EnginePolicy {
            snapshot_interval_events: 100,
            max_events_per_decision: 64,
            max_multi_instance_cardinality: 100,
            default_multi_instance_parallelism: 4,
            boundary_runtime: BoundaryRuntimePolicy {
                projection_batch_size: 32,
                dispatch_batch_size: 32,
                max_dispatch_attempts: 3,
                retry_delay_ms: 1_000,
                lease_duration_ms: 30_000,
                max_timer_horizon_ms: 86_400_000,
                max_expression_bytes: 1_024,
                worker_id: "w-1".into(),
                max_signal_id_bytes: 128,
                max_reference_bytes: 256,
                max_subscriptions_per_instance: 64,
                max_signal_broadcast_targets: DEFAULT_MAX_SIGNAL_BROADCAST_TARGETS,
            },
            command_timeout_ms: 1_000,
            optimistic_conflict_retry: RetryPolicy {
                max_attempts: 3,
                initial_backoff_ms: 10,
                max_backoff_ms: 100,
                multiplier_millis: 2_000,
            },
            local_wasm: LocalWasmPolicy {
                max_module_bytes: 64 * 1024,
                max_input_bytes: 32 * 1024,
                max_output_bytes: 32 * 1024,
                max_memory_bytes: 128 * 1024,
                max_wasm_stack_bytes: 512 * 1024,
                max_table_elements: 1024,
                max_instances: 1,
                max_tables: 1,
                max_memories: 1,
                fuel: 100_000,
            },
            event_payload_key_scope: KeyScope::new("tenant-a/op").unwrap(),
            authorization_audit_key_scope: KeyScope::new("tenant-a/audit").unwrap(),
            workers: EngineWorkerPolicy {
                poll_interval_ms: 100,
                outbox_batch_size: 64,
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
                    dispatch_batch_size: 16,
                    max_workers: 10,
                    max_credit_per_worker: 16,
                    max_capabilities_per_worker: 16,
                    lease_duration_ms: 30_000,
                    heartbeat_timeout_ms: 10_000,
                    max_identifier_bytes: 256,
                    max_protocol_version_bytes: 32,
                    stream_channel_capacity: 64,
                    max_input_bytes: 65_536,
                    max_output_bytes: 65_536,
                    max_attempts: 3,
                    retry_delay_ms: 1_000,
                },
            },
            max_loop_iterations: DEFAULT_MAX_LOOP_ITERATIONS,
            max_expression_eval_steps: DEFAULT_MAX_EXPRESSION_EVAL_STEPS,
            history_level: DEFAULT_HISTORY_LEVEL,
        },
    )
    .unwrap()
}

#[test]
#[allow(clippy::too_many_lines)]
fn phase2_bpmn_dmn_features_compile_load_and_execute_end_to_end() {
    let bpmn = r#"<bpmn:definitions
        xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
        xmlns:bpmp="urn:bpmp:wir:extension:v1">
      <bpmn:process id="phase2-e2e">
        <bpmn:extensionElements>
          <bpmp:executionListener event="start" ref="audit-proc-start" version="1"/>
          <bpmp:executionListener event="end" ref="audit-proc-end" version="1"/>
        </bpmn:extensionElements>
        <bpmn:startEvent id="start"/>
        <bpmn:businessRuleTask id="score" decisionRef="bonus-sum"/>
        <bpmn:manualTask id="paper-check"/>
        <bpmn:intermediateThrowEvent id="jump-out">
          <bpmn:linkEventDefinition name="to-gateway"/>
        </bpmn:intermediateThrowEvent>
        <bpmn:intermediateCatchEvent id="jump-in">
          <bpmn:linkEventDefinition name="to-gateway"/>
        </bpmn:intermediateCatchEvent>
        <bpmn:eventBasedGateway id="wait-either"/>
        <bpmn:receiveTask id="wait-msg" messageRef="order_paid"/>
        <bpmn:intermediateCatchEvent id="wait-timer">
          <bpmn:timerEventDefinition><bpmn:timeDuration>PT1H</bpmn:timeDuration></bpmn:timerEventDefinition>
        </bpmn:intermediateCatchEvent>
        <bpmn:sendTask id="notify" name="send-confirmation"/>
        <bpmn:endEvent id="done"/>
        <bpmn:endEvent id="expired">
          <bpmn:terminateEventDefinition terminateAll="true"/>
        </bpmn:endEvent>
        <bpmn:subProcess id="abort-sub" triggeredByEvent="true">
          <bpmn:startEvent id="abort-start" isInterrupting="true">
            <bpmn:signalEventDefinition signalRef="global_abort"/>
          </bpmn:startEvent>
          <bpmn:endEvent id="abort-end"/>
          <bpmn:sequenceFlow id="af1" sourceRef="abort-start" targetRef="abort-end"/>
        </bpmn:subProcess>
        <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="score"/>
        <bpmn:sequenceFlow id="f2" sourceRef="score" targetRef="paper-check"/>
        <bpmn:sequenceFlow id="f3" sourceRef="paper-check" targetRef="jump-out"/>
        <bpmn:sequenceFlow id="f4" sourceRef="jump-in" targetRef="wait-either"/>
        <bpmn:sequenceFlow id="f5" sourceRef="wait-either" targetRef="wait-msg"/>
        <bpmn:sequenceFlow id="f6" sourceRef="wait-either" targetRef="wait-timer"/>
        <bpmn:sequenceFlow id="f7" sourceRef="wait-msg" targetRef="notify"/>
        <bpmn:sequenceFlow id="f8" sourceRef="wait-timer" targetRef="expired"/>
        <bpmn:sequenceFlow id="f9" sourceRef="notify" targetRef="done"/>
      </bpmn:process>
    </bpmn:definitions>"#;
    let dmn = r#"<dmn:definitions xmlns:dmn="https://www.omg.org/spec/DMN/20191111/MODEL/">
      <dmn:decision id="d1">
        <dmn:decisionTable id="bonus-sum" hitPolicy="COLLECT" aggregation="SUM">
          <dmn:input name="vip" typeRef="boolean"/>
          <dmn:output name="points" typeRef="integer"/>
          <dmn:rule id="r1">
            <dmn:inputEntry text="-"/>
            <dmn:outputEntry text="10"/>
          </dmn:rule>
          <dmn:rule id="r2">
            <dmn:inputEntry text="true"/>
            <dmn:outputEntry text="40"/>
          </dmn:rule>
        </dmn:decisionTable>
      </dmn:decision>
    </dmn:definitions>"#;

    let compiler = BpmnCompiler::with_profile(
        CompilerLimits::new(128 * 1024, 32).unwrap(),
        CompilationProfile::Standard,
    );
    let wir = compiler
        .compile_with_decisions(
            SourceDocument {
                name: "phase2.bpmn",
                bytes: bpmn.as_bytes(),
            },
            &[SourceDocument {
                name: "bonus.dmn",
                bytes: dmn.as_bytes(),
            }],
            TENANT_ID,
            "1",
        )
        .unwrap();
    // Compile-time Link events are completely eliminated from WIR.
    assert!(!wir.nodes.iter().any(|n| n.id == "jump-out" || n.id == "jump-in"));

    let signer = Ed25519Signer::from_bytes(&[42; 32]);
    let verifier = Ed25519Verifier::from_bytes(&signer.verifying_key_bytes()).unwrap();
    let artifact = WirCodec::seal(wir, &signer).unwrap();
    let definition = WirLoader::load(&artifact, &verifier).unwrap();

    let cfg = test_config();
    let init_vars = BTreeMap::from([("vip".into(), WorkflowValue::Boolean(true))]);
    let started = decide(
        &definition,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: TenantId::new(TENANT_ID).unwrap(),
            occurred_at_epoch_ms: 100,
        },
        DecisionContext {
            configuration: &cfg,
            variables: &init_vars,
        },
    )
    .unwrap();
    assert!(started.iter().any(|e| matches!(
        e,
        DomainEvent::LifecycleListenerTriggered {
            event_kind: ListenerEvent::ProcessStart,
            listener_ref,
            ..
        } if listener_ref == "audit-proc-start"
    )));
    let state = rehydrate(None, &started);
    // DMN COLLECT SUM produced 10 + 40 = 50.
    assert_eq!(state.variables.get("points"), Some(&WorkflowValue::Integer(50)));
    // Event-based gateway armed both branches AND root EventSubProcess is armed.
    assert!(
        state
            .active_boundary_subscriptions
            .contains_key(&NodeId::new("wait-msg").unwrap())
    );
    assert!(
        state
            .active_boundary_subscriptions
            .contains_key(&NodeId::new("wait-timer").unwrap())
    );
    assert!(
        state
            .active_boundary_subscriptions
            .contains_key(&NodeId::new("abort-sub").unwrap())
    );

    // Winning message branch disarms timer branch and activates sendTask (`notify`).
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };
    let msg_ev = decide(
        &definition,
        &state,
        &Command::TriggerBoundaryEvent {
            boundary_event_id: NodeId::new("wait-msg").unwrap(),
            occurred_at_epoch_ms: 200,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &msg_ev);
    assert!(
        !state
            .active_boundary_subscriptions
            .contains_key(&NodeId::new("wait-timer").unwrap())
    );
    assert!(state.active_tokens.contains_key(&NodeId::new("notify").unwrap()));

    // Completing sendTask finishes workflow and triggers ProcessEnd listener.
    let done_ev = decide(
        &definition,
        &state,
        &Command::CompleteServiceTask {
            node_id: NodeId::new("notify").unwrap(),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 300,
        },
        ctx,
    )
    .unwrap();
    assert!(done_ev.iter().any(|e| matches!(
        e,
        DomainEvent::LifecycleListenerTriggered {
            event_kind: ListenerEvent::ProcessEnd,
            listener_ref,
            ..
        } if listener_ref == "audit-proc-end"
    )));
    let final_state = rehydrate(Some(state), &done_ev);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
}

fn compile_and_load_standard(bpmn: &str) -> bpmp_domain_core::WorkflowDefinition {
    let compiler = BpmnCompiler::with_profile(
        CompilerLimits::new(64 * 1024, 32).unwrap(),
        CompilationProfile::Standard,
    );
    let wir = compiler
        .compile(
            SourceDocument {
                name: "advanced.bpmn",
                bytes: bpmn.as_bytes(),
            },
            TENANT_ID,
            "1",
        )
        .unwrap_or_else(|diags| panic!("compile failed: {diags:#?}"));
    let signer = Ed25519Signer::from_bytes(&[31; 32]);
    let verifier = Ed25519Verifier::from_bytes(&signer.verifying_key_bytes()).unwrap();
    let artifact = WirCodec::seal(wir, &signer).unwrap();
    WirLoader::load(&artifact, &verifier).unwrap()
}

#[test]
fn transaction_with_cancel_end_and_cancel_boundary_compiles_and_compensates_in_reverse_order() {
    let bpmn = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="booking-tx">
    <bpmn:startEvent id="start"/>
    <bpmn:transaction id="tx">
      <bpmn:startEvent id="tx_start"/>
      <bpmn:serviceTask id="book_hotel" name="book-hotel" compensationHandler="undo_hotel" requiresCompensation="true"/>
      <bpmn:serviceTask id="book_flight" name="book-flight" compensationHandler="undo_flight" requiresCompensation="true"/>
      <bpmn:exclusiveGateway id="check_ok" default="to_cancel"/>
      <bpmn:endEvent id="tx_end"/>
      <bpmn:endEvent id="tx_cancel"><bpmn:cancelEventDefinition/></bpmn:endEvent>
      <bpmn:sequenceFlow id="tf1" sourceRef="tx_start" targetRef="book_hotel"/>
      <bpmn:sequenceFlow id="tf2" sourceRef="book_hotel" targetRef="book_flight"/>
      <bpmn:sequenceFlow id="tf3" sourceRef="book_flight" targetRef="check_ok"/>
      <bpmn:sequenceFlow id="to_ok" sourceRef="check_ok" targetRef="tx_end">
        <bpmn:conditionExpression>ok == true</bpmn:conditionExpression>
      </bpmn:sequenceFlow>
      <bpmn:sequenceFlow id="to_cancel" sourceRef="check_ok" targetRef="tx_cancel"/>
    </bpmn:transaction>
    <bpmn:boundaryEvent id="on_cancel" attachedToRef="tx" cancelActivity="true">
      <bpmn:cancelEventDefinition/>
    </bpmn:boundaryEvent>
    <bpmn:serviceTask id="notify_cancelled" name="notify-cancelled"/>
    <bpmn:endEvent id="end_ok"/>
    <bpmn:endEvent id="end_cancelled"/>
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="tx"/>
    <bpmn:sequenceFlow id="f2" sourceRef="tx" targetRef="end_ok"/>
    <bpmn:sequenceFlow id="f3" sourceRef="on_cancel" targetRef="notify_cancelled"/>
    <bpmn:sequenceFlow id="f4" sourceRef="notify_cancelled" targetRef="end_cancelled"/>
  </bpmn:process>
</bpmn:definitions>"#;

    let def = compile_and_load_standard(bpmn);
    let cfg = test_config();
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };

    let ev1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: TenantId::new(TENANT_ID).unwrap(),
            occurred_at_epoch_ms: 100,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(None, &ev1);
    assert!(state.active_tokens.contains_key(&NodeId::new("book_hotel").unwrap()));

    let ev2 = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: NodeId::new("book_hotel").unwrap(),
            outputs: BTreeMap::new(),
            occurred_at_epoch_ms: 200,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev2);

    let ev3 = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: NodeId::new("book_flight").unwrap(),
            outputs: BTreeMap::from([("ok".into(), WorkflowValue::Boolean(false))]),
            occurred_at_epoch_ms: 300,
        },
        ctx,
    )
    .unwrap();
    let cancelled = ev3.iter().find_map(|e| match e {
        DomainEvent::TransactionCancelled {
            compensated_activity_ids,
            handled_by_boundary_event_id,
            ..
        } => Some((compensated_activity_ids.clone(), handled_by_boundary_event_id.clone())),
        _ => None,
    });
    let (compensated, handler_boundary) = cancelled.expect("TransactionCancelled must be emitted");
    assert_eq!(handler_boundary.as_str(), "on_cancel");
    assert_eq!(
        compensated.iter().map(NodeId::as_str).collect::<Vec<_>>(),
        vec!["book_flight", "book_hotel"]
    );
    let state = rehydrate(Some(state), &ev3);
    assert!(state.active_tokens.contains_key(&NodeId::new("notify_cancelled").unwrap()));
}

#[test]
fn ad_hoc_subprocess_compiles_activates_dynamically_and_completes_on_feel_condition() {
    let bpmn = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="case-triage">
    <bpmn:startEvent id="start"/>
    <bpmn:adHocSubProcess id="triage" ordering="Parallel" cancelRemainingInstances="true">
      <bpmn:completionCondition>resolved == true</bpmn:completionCondition>
      <bpmn:serviceTask id="check_docs" name="check-docs"/>
      <bpmn:serviceTask id="call_customer" name="call-customer"/>
    </bpmn:adHocSubProcess>
    <bpmn:endEvent id="end"/>
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="triage"/>
    <bpmn:sequenceFlow id="f2" sourceRef="triage" targetRef="end"/>
  </bpmn:process>
</bpmn:definitions>"#;

    let def = compile_and_load_standard(bpmn);
    let cfg = test_config();
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };

    let ev1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: TenantId::new(TENANT_ID).unwrap(),
            occurred_at_epoch_ms: 100,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(None, &ev1);
    assert!(state.active_ad_hoc_subprocesses.contains_key(&NodeId::new("triage").unwrap()));

    // Dynamically activate check_docs and call_customer in parallel.
    let ev2 = decide(
        &def,
        &state,
        &Command::ActivateAdHocActivity {
            ad_hoc_node_id: NodeId::new("triage").unwrap(),
            activity_node_id: NodeId::new("check_docs").unwrap(),
            input_variables: BTreeMap::new(),
            occurred_at_epoch_ms: 200,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev2);
    let ev3 = decide(
        &def,
        &state,
        &Command::ActivateAdHocActivity {
            ad_hoc_node_id: NodeId::new("triage").unwrap(),
            activity_node_id: NodeId::new("call_customer").unwrap(),
            input_variables: BTreeMap::new(),
            occurred_at_epoch_ms: 250,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev3);

    // Completing check_docs with resolved=true triggers completionCondition and cancels call_customer!
    let ev4 = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: NodeId::new("check_docs").unwrap(),
            outputs: BTreeMap::from([("resolved".into(), WorkflowValue::Boolean(true))]),
            occurred_at_epoch_ms: 300,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev4);
    assert_eq!(state.lifecycle, Lifecycle::Completed);
}

#[test]
fn standard_loop_characteristics_compiles_and_loops_until_feel_condition_is_false() {
    let bpmn = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="retry-poll">
    <bpmn:startEvent id="start"/>
    <bpmn:serviceTask id="poll" name="poll-status">
      <bpmn:standardLoopCharacteristics testBefore="false" loopMaximum="5">
        <bpmn:loopCondition>ready == false</bpmn:loopCondition>
      </bpmn:standardLoopCharacteristics>
    </bpmn:serviceTask>
    <bpmn:endEvent id="end"/>
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="poll"/>
    <bpmn:sequenceFlow id="f2" sourceRef="poll" targetRef="end"/>
  </bpmn:process>
</bpmn:definitions>"#;

    let def = compile_and_load_standard(bpmn);
    let cfg = test_config();
    let empty = BTreeMap::new();
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &empty,
    };

    let ev1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: TenantId::new(TENANT_ID).unwrap(),
            occurred_at_epoch_ms: 100,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(None, &ev1);

    // Iteration 1: ready=false -> re-activates poll!
    let ev2 = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: NodeId::new("poll").unwrap(),
            outputs: BTreeMap::from([("ready".into(), WorkflowValue::Boolean(false))]),
            occurred_at_epoch_ms: 200,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev2);
    assert!(state.active_tokens.contains_key(&NodeId::new("poll").unwrap()));

    // Iteration 2: ready=true -> exits loop and completes workflow!
    let ev3 = decide(
        &def,
        &state,
        &Command::CompleteServiceTask {
            node_id: NodeId::new("poll").unwrap(),
            outputs: BTreeMap::from([("ready".into(), WorkflowValue::Boolean(true))]),
            occurred_at_epoch_ms: 300,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev3);
    assert_eq!(state.lifecycle, Lifecycle::Completed);
}

#[test]
fn concurrent_multi_instance_retained_subprocess_compiles_and_isolates_iteration_scopes() {
    let bpmn = r#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL">
  <bpmn:process id="mi-retained-sub">
    <bpmn:startEvent id="start"/>
    <bpmn:subProcess id="review_batch">
      <bpmn:multiInstanceLoopCharacteristics isSequential="false" collection="items" elementVariable="item" maxParallelism="2"/>
      <bpmn:startEvent id="sub_start"/>
      <bpmn:serviceTask id="sub_work" name="work"/>
      <bpmn:endEvent id="sub_end"/>
      <bpmn:sequenceFlow id="sf1" sourceRef="sub_start" targetRef="sub_work"/>
      <bpmn:sequenceFlow id="sf2" sourceRef="sub_work" targetRef="sub_end"/>
    </bpmn:subProcess>
    <bpmn:endEvent id="end"/>
    <bpmn:sequenceFlow id="f1" sourceRef="start" targetRef="review_batch"/>
    <bpmn:sequenceFlow id="f2" sourceRef="review_batch" targetRef="end"/>
  </bpmn:process>
</bpmn:definitions>"#;

    let def = compile_and_load_standard(bpmn);
    let cfg = test_config();
    let vars = BTreeMap::from([(
        "items".into(),
        WorkflowValue::List(vec![
            WorkflowValue::String("A".into()),
            WorkflowValue::String("B".into()),
        ]),
    )]);
    let ctx = DecisionContext {
        configuration: &cfg,
        variables: &vars,
    };

    let ev1 = decide(
        &def,
        &InstanceState::default(),
        &Command::StartWorkflow {
            tenant_id: TenantId::new(TENANT_ID).unwrap(),
            occurred_at_epoch_ms: 100,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(None, &ev1);
    let mi = state
        .active_multi_instances
        .get(&NodeId::new("review_batch").unwrap())
        .expect("multi-instance subprocess must be active");
    assert_eq!(mi.iteration_scopes.len(), 2);

    let ev2 = decide(
        &def,
        &state,
        &Command::CompleteMultiInstanceIteration {
            node_id: NodeId::new("review_batch").unwrap(),
            iteration: 0,
            outputs: BTreeMap::from([("res".into(), WorkflowValue::String("done-0".into()))]),
            occurred_at_epoch_ms: 200,
        },
        ctx,
    )
    .unwrap();
    let state = rehydrate(Some(state), &ev2);
    let ev3 = decide(
        &def,
        &state,
        &Command::CompleteMultiInstanceIteration {
            node_id: NodeId::new("review_batch").unwrap(),
            iteration: 1,
            outputs: BTreeMap::from([("res".into(), WorkflowValue::String("done-1".into()))]),
            occurred_at_epoch_ms: 300,
        },
        ctx,
    )
    .unwrap();
    let final_state = rehydrate(Some(state), &ev3);
    assert_eq!(final_state.lifecycle, Lifecycle::Completed);
}
