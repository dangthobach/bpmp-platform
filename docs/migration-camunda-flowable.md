# Migration Guide: Camunda 8 (Zeebe), Camunda 7, and Flowable to BPMP Canonical

BPMP compiles BPMN 2.0, DMN 1.3, and CMMN 1.1 models into a single canonical representation (`urn:bpmp:bpmn:v1`, contract at `contracts/bpmn/bpmp-moddle.json`).

## 1. Dialect Detection (BE & FE Parity)

Both `apps/rust/bpmn-compiler/src/dialect.rs` and `apps/web/studio-mfe/src/modeler/dialectDetector.ts` detect source dialects by XML namespace URI and `modeler:executionPlatform`:

| Source Dialect | Namespace URI | Compiler Support |
|---|---|---|
| **BPMP Canonical** | `urn:bpmp:bpmn:v1` (legacy `urn:bpmp:wir:extension:v1`) | Native |
| **Camunda 8 (Zeebe)** | `http://camunda.org/schema/zeebe/1.0` | `taskDefinition`, `assignmentDefinition`, `formDefinition`, `calledElement`, `calledDecision`, `subscription`, `ioMapping` |
| **Camunda 7** | `http://camunda.org/schema/1.0/bpmn` | `assignee`, `candidateGroups`, `formKey`, `topic` (external worker), JUEL `${...}` → FEEL |
| **Flowable / Activiti** | `http://flowable.org/bpmn`, `http://activiti.org/bpmn` | Shared Camunda 7 family mapping + JUEL → FEEL |

### Fail-Closed Diagnostic Codes
- **`BPMP-C001`**: Conflicting vendor dialects mixed in the same BPMN file (e.g., `zeebe:` + `camunda:`/`flowable:`). Split or normalize the XML to one dialect before saving.
- **`BPMP-C201`**: Java `class` or `delegateExpression` is not supported in BPMP runtime. Replace with an external worker (`bpmp:taskDefinition@type` or `camunda:type="external" camunda:topic="..."`).
- **`BPMP-C301`**: Unsupported JUEL bean/method invocation (e.g., `${execution.getVariable('x')}`). Rewrite using variable references and canonical FEEL operators/functions.

## 2. Studio Modeling (`bpmn-js` & `cmmn-js`)
- **BPMN 2.0**: Authored via `bpmn-js` with `bpmp-moddle.json`, preserving full BPMN DI layout/waypoints and serializing canonical `bpmp:*` extensions.
- **CMMN 1.1**: Authored via `cmmn-js` using OMG CMMN 1.1 (`http://www.omg.org/spec/CMMN/20151109/MODEL`).
- **Compiler Profile**: `authoring-service` defaults to `COMPILER_PROFILE_STANDARD` (enabling single-pool collaborations, implicit merges, and implicit forks) while supporting explicit `strict` compilation when requested.
