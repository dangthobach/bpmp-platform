# Test Organization

Executable Rust tests live beside the bounded context they verify:

- `apps/rust/*/tests/` contains deployable integration and CLI tests.
- `crates/*/src/` test modules contain pure domain and adapter tests.
- This directory is reserved for cross-service contract, property catalog,
  formal-model, chaos, and end-to-end suites that cannot belong to one crate:
  - `tests/compat/` — Cross-dialect BPMN/DMN compatibility corpus suites.
  - `tests/golden/` — Deterministic compiler canonical/WIR/ConversionReport snapshots.
  - `tests/e2e/` — Multi-service and 3-node Raft cluster end-to-end scenarios.
  - `tests/load/` — Performance benchmarks and load-test harnesses.
  - `tests/chaos/` — Fault-injection and resilience suites.

Every universal requirement property must have one canonical property-based
test with at least 100 generated cases and this tag:

```rust
// Feature: rust-bpm-platform, Property N: property text
```

The canonical P1-P53 catalog is complete. Each property has exactly one tagged
property-based test in its owning bounded context; ordinary example tests do
not count as canonical property coverage. The current ownership and evidence
map is maintained in `docs/property-catalog-status.md`.

Run `tools/check-property-catalog.ps1` to report coverage and reject duplicate
canonical tags. Release automation must use `-RequireComplete` so missing,
duplicate, or malformed catalog entries fail the release gate.

Requirement 1 has a dedicated AC1-AC12 acceptance suite and compliance matrix:

- `apps/rust/bpmn-compiler/tests/requirement_1_acceptance.rs`
- `docs/requirement-1-compliance.md`
- `apps/rust/bpmn-compiler/tests/enterprise_models.rs` covers sub-process,
  call activity, multi-instance, boundary events, extension properties, and
  symbolic complex-guard compilation/execution.
- `crates/bpmp-domain-core/src/workflow.rs` covers bounded sequential/parallel
  multi-instance execution, fan-in replay, interrupting/non-interrupting
  boundary semantics, durable subscription state, and branch completion.
- `apps/rust/bpmp-engine/src/event_codec.rs` and `snapshot_codec.rs` cover wire
  round trips and crash-recovery state for those runtime constructs.
- `apps/rust/bpmp-engine/src/boundary_runtime.rs` covers bounded projection,
  due-time and cycle scheduling, exact correlation, retry/dead-letter behavior,
  actor-context propagation, and malformed timer fail-closed behavior.
- `crates/bpmp-adapter-rocksdb/src/rocks.rs` verifies projection checkpoints,
  timer lease reclamation, persisted signals, deduplication, and correlation
  survive database reopen. `apps/rust/bpmp-engine/tests/engine_flow.rs` verifies
  boundary dispatch reauthorization, audit commit, and idempotent retries.

Run all currently implemented workspace tests with:

```powershell
.\tools\check.ps1
```
