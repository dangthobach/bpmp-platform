# Repository Gap Remediation

Source reviewed: 2026-11-25. This document records code evidence separately
from qualification and release evidence; an implemented adapter is not, by
itself, production qualification.

## Corrected Findings

| Finding | Verified status | Evidence |
|---|---|---|
| P1-P53 property catalog is incomplete | Stale finding. The release gate reports 53/53 with exactly one canonical owner per property. | `tools/check-property-catalog.ps1 -RequireComplete`, `docs/property-catalog-status.md` |
| `tests/README.md` contradicts the property catalog | Fixed. The README now delegates current ownership and evidence to the canonical status document and release gate. | `tests/README.md` |
| Authz control-plane and evaluator ownership is ambiguous | Already decided. The PostgreSQL control-plane publishes policy artifacts; `bpmp-authz-engine` is the pure authoritative evaluator embedded in the engine. | `docs/adr/ADR-008-embedded-authoritative-authorization.md` |
| Revoked runtime payloads collapse into a generic crypto outage | Fixed for authoritative event/snapshot load. `KeyRevoked` becomes `DataUnavailableForCompliance`, and the application exits before `rehydrate`, `decide`, or commit. Transient KMS/key failures remain `CryptoUnavailable`. | `crates/bpmp-adapter-rocksdb/src/rocks.rs`, `apps/rust/bpmp-engine/src/application.rs` |

The RocksDB revoked-key reopen test is Linux-only because the production
adapter is compiled only on Linux. The engine application stop-path test runs
on every supported development platform.

## Remote Worker Requirement 6

The authoritative remote-worker path is now implemented:

- The bounded tonic bidirectional stream requires mTLS and validates the leaf
  certificate SHA-256 against configured workload/tenant identities.
- Registration also requires a canonical signed workload proof bound to the
  tenant, worker, stream session, protocol version, and proof lifetime.
- Ready, leased, completed, retry, and dead-letter records plus ordered indexes
  are persisted in RocksDB. Every mutation is prepared as a compare-and-set
  batch and committed through `Raft::client_write`.
- Assignment tokens are canonical signed protobuf documents. Their digest is
  stored with the lease; late or substituted ACKs fail closed.
- Only committed, unbound service-task activations enter remote dispatch.
  Local WASM bindings keep local ownership and the local event checkpoint
  advances only after the remote enqueue has committed.
- Worker completion is re-authorized and committed through the idempotent
  `CompleteServiceTask` engine command before the durable lease is completed.
  Output variables are part of the event and deterministic replay state.
- Disconnect and heartbeat/lease expiry schedule bounded retry or dead-letter
  through Raft. Dynamic worker policy is sampled at stream, frame, command, or
  batch safe points.
- `bpmp-engine-server` exposes the dispatch service with reflection and runs
  leader-only lease reaping/dispatch loops.

Linux CI owns the production RocksDB restart and revoked-key tests. Remaining
Requirement 6 release evidence is a broker-backed multi-process worker E2E,
encrypted service-task input projection, and the P99 activation-to-send
benchmark under configured credit and payload bounds.

## P0 assessment

| P0 item | Current code evidence | Remaining release gate | Closure evidence |
|---|---|---|---|
| Payload encryption KMS | `bpmp-adapter-kms` implements Vault Transit wrapping/unwrapping, KV v2 wrapped-DEK persistence, bounded zeroizing cache and revocation fencing. Engine config requires exactly one key source and only permits file keys with explicit development opt-in. See `docs/vault-kms-operations.md`. | Production Vault policies, identity, TLS, backup/restore, rotation and shred procedure have not been qualified against the target environment. | Run the Vault lifecycle and failure/recovery acceptance against the provisioned production-equivalent Vault; capture restore, rotation, barrier, shred, cache-expiry and fail-closed evidence. Do not classify this as “adapter missing.” |
| WIR artifact signing | Compiler server currently loads a raw 32-byte Ed25519 signing key from a mounted file. The signed artifact contract does not provide the production KMS/HSM key lifecycle described by the authoring design. | KMS/HSM signing, signer key ID/rotation and verifier trust rollout are not implemented. | Add a versioned signer contract and provider adapter with overlap/rotation and fail-closed verification; qualify key custody and rotation before production deployment. |
| Remote worker production acceptance | mTLS, signed workload proof, credit/lease, Raft-persisted task state and authorized completion path are implemented. | Encrypted service-task input projection, broker-backed multi-process crash/late-ACK recovery, and P99 ready-to-send benchmark remain unproven. | Run the E2E against the Linux production adapter and broker; verify restart/retry/late ACK and encrypted payload behavior, then publish workload bounds and P99 results. |
| Authoring deploy/rollback acceptance | Authoring durable deployment job, lease recovery and Engine activation/rollback reconciliation are implemented; Engine activation waits for configured Raft-member ACKs. | Real Authoring-to-Engine worker restart, Engine restart/leader change, partial/offline ACK recovery and rollback after restart remain release gates. The browser Modeler still has prototype process identities. | Run the documented provisioned integration flow and bind the UI to real Authoring model/version IDs before exposing deployment as live. |

Call Activity child orchestration remains a high-priority product gap, but it is
not grouped with production release blockers while the profile clearly marks it
runtime-partial and process deployments can avoid it. Do not market or deploy it
as reusable child-process execution until the parent-child lifecycle is complete.

## Remaining Production Blockers

| Priority | Blocker | Required outcome |
|---|---|---|
| P0 | Payload KMS qualification | The Vault adapter is implemented. Qualify production identity/policies, backup/restore, rotation, revocation barrier, shred and failure recovery against the target Vault. |
| P0 | WIR signing key lifecycle | Replace mounted-file-only compiler signing with a KMS/HSM-backed, key-ID-aware signer and verifier rotation contract. |
| P0 | Remote worker release evidence | Add encrypted input projection, broker/process E2E with worker crash and late ACK, and the P99 ready-to-send benchmark. The authoritative transport and lease path are implemented. |
| P0 | Authoring deploy/rollback integration evidence | Exercise the durable worker and Raft activation/rollback under restarts, leader change and partial/offline node ACKs using provisioned dependencies. |
| P1 | Call Activity lifecycle | Implement durable parent-child start/completion correlation, mappings, failure/cancellation propagation and crash recovery; current behavior uses service-task completion. |
| P1 | Dead-letter audit | Persist actor, timestamp, reason, original failure reference, replay identity, and result atomically with replay state; expose tenant-scoped query. |
| P1 | Go metrics pipeline | Install an OpenTelemetry meter provider/exporter and service-level latency, error, saturation, retry, queue-lag, and pool metrics. Connect configured alert rules to measured series. |
| P1 | 300k CCU bottlenecks | Remove global proposal/commit/fanout serialization based on measured profiles, then run staged load and soak gates. Horizontal scaling does not compensate for these critical sections. |
| P2 | Product breadth | Process Copilot and progressive BPMN/time-travel UI remain later roadmap phases after production correctness. |

## Verification

Run the bounded gates before merging:

```powershell
buf lint
cargo test -p bpmp-contracts
cargo test -p bpmp-engine
cargo clippy -p bpmp-engine -p bpmp-engine-server -p bpmp-adapter-rocksdb --all-targets -- -D warnings
.\tools\check-property-catalog.ps1 -RequireComplete
```

Run the RocksDB reopen/compliance tests in the Linux CI image. Do not interpret
zero RocksDB tests on Windows as execution evidence; the crate intentionally
gates the production adapter with `cfg(target_os = "linux")`. The canonical
gate is `.github/workflows/rust-linux-authoritative.yml`.

## 2026-12-08 Audit & Remediation Status

| Area | Current Verified Status | Remaining Work |
|---|---|---|
| Rust blocking build & clippy | **Verified green offline (`cargo check` & `cargo test --lib`: 140/140 tests passed, 0 warnings)**: removed duplicate `workflow.rs` (E0761), fixed E0063 in `bpmn-compiler-server.rs`, updated `unsupported_bpmn.rs`, fixed clippy pedantic in `group_commit.rs`, `incident.rs`, `juel_to_feel.rs`, `compiler.rs`, fixed `CorrelateMessageInput` & `CompilationProfile` re-exports. | Run Linux-only `bpmp-adapter-rocksdb` & `rdkafka` crates + full workspace clippy on Linux CI. |
| Compiler & Compatibility | **Verified (`bpmn-compiler --lib`: 36/36 passed)**: `printer.rs` emits `urn:bpmp:bpmn:v1`, listener supports `event`/`eventType` & `ref`/`type`, `optional_attribute` validates namespace prefixes (C-01), JUEL keyword grouping fixed & `Strict` profile rejects JUEL (`parse_feel_expression_for_profile`), `flowable_c7_adapter` wired into `compiler.rs::insert_node` (normalizing safe Flowable/C7 attrs & emitting `BPMP-C201` on Java delegates), `HitPolicy` expanded, `build.rs` reads `bpmp-moddle.json`, `golden_suite.rs` added, `run-flowable-corpus.mjs` invokes real `bpmn-compiler`. | Split `compiler.rs` into smaller modules; add trigger start events & WIR v2; run `DAO_PRODUCT` on 3-node cluster. |
| Engine Runtime & Observability | **Verified (`bpmp-domain-core`: 41/41, `bpmp-engine`: 60/60, `bpmp-payload-crypto`: 3/3 passed)**: `DomainEvent::IncidentRaised` & `IncidentResolved` wired end-to-end (`types.rs`, `evolve.rs`, `application.rs`, `event_codec.rs`, `engine.proto`), `observability.rs` HTTP server wired into `linux_runtime.rs`, `GrpcRuntimeOperationsService` mounted in `linux_runtime.rs`, `cron_schedule` wired into `boundary_runtime.rs::parse_cycle`, `wir_signing` wired into `deployment_runtime.rs`, `RemoteWorkerPayloadCipher` (`worker_payload`) wired into `remote_worker_runtime.rs`, `CallActivityRegistry` wired into `call_activity_runtime.rs`. | Persist `MessageCorrelationRouter` & incidents in RocksDB column families; wire `group_commit` & `multi_raft` into `raft_runtime.rs`; run 3-node cluster & chaos/perf baseline (`docs/perf/baseline.md`). |
| Go API Gateway | **Verified (`go test ./apps/go/api-gateway/...`: PASS)**: `WithRuntimeV1Backend` and `WithMetricsRegistry` mounted in `apps/go/api-gateway/cmd/api-gateway/main.go`. | Regenerate Go protobuf stubs (`buf generate`) for `runtime_ops.proto` & new `engine.proto` incident events; back `RuntimeV1Backend` with live gRPC client; add `/v1/authoring/case-models` gateway route for CMMN saves. |
| Helm & Ops | Fixed: `BPMP_METRICS_ADDR` injected into StatefulSet, CronJob backup updated to `bpmp-engine --config ... --storage-checkpoint`. | Add object-storage upload sidecar/step and qualify 3-node StatefulSet rollout on Kubernetes. |
| Frontend (Shell, Case, Studio, Monitoring, Admin, Task) | **Verified (6/6 MFEs `vite build` PASS + 59/59 `vitest` tests PASS)**: OPS Portal sidebar & Case Intake (`Tạo hồ sơ`); `?tab=`/`?view=` synced across `studio-mfe`, `monitoring-mfe`, `admin-mfe`, `task-mfe`, `case-mfe` (`Kiểm soát chế tài`); API-backed **Runtime Incidents & Message Correlation** UI in `monitoring-mfe`; `CmmnJsModeler` wired to `POST /v1/authoring/case-models`; `BuiltinIntakeWorkspace` fail-closed upload in non-local envs; 15 dead legacy modeler files deleted; `OdsErrorBoundary`, `ConfirmDialog`, `translate`, `React.lazy`, `ConversionReport` UI wired. | Add `case-mfe` unit tests; wire live `/v1/authoring/case-models` backend; optional Storybook & `bpmnlint`. |
