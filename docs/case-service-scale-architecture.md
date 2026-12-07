# Case-Service Scale, Bottleneck & Edge-Case Architecture

## 1. End-to-End Service Coupling Map

```
ServiceIntakeCatalog (case-mfe)
  ├── GET /v1/service-offerings?status=ACTIVE  ──▶ api-gateway ──▶ case-service
  ├── BuiltinIntakeWorkspace / Federated MFE
  │     ├── GET /v1/authoring/forms            ──▶ authoring-service
  │     ├── POST /v1/documents/uploads         ──▶ document-adapter
  │     └── POST /v1/customer-cases            ──▶ case-service (atomic: customer_cases + workflow_start_jobs + case_outbox)
  ▼
case-start (RunPool, N=8 concurrent workers + per-workflow bulkhead)
  └── ClaimStart (FOR UPDATE OF j SKIP LOCKED) ──▶ EngineCommandService.HandleCommand(StartWorkflow, InstanceId=CaseID)
  ▼
bpmp-engine ──▶ human-runtime ──▶ task-mfe (Tasklist)
  ├── GET/POST /v1/work-items/*                ──▶ human-runtime + bpmp-engine
  ├── GET /v1/customer-cases/{instance_id}     ──▶ case-service (Case context in Task detail)
  ├── GET /v1/documents?case_id={instance_id}  ──▶ document-adapter (Attached documents)
  └── Open Case / View Process Map             ──▶ case-mfe / monitoring-mfe (BpmnTokenViewer)
```

## 2. Bottlenecks Eliminated & Scaling Controls

| Bottleneck | Root Cause Before | Mitigation Implemented |
|---|---|---|
| **Single-threaded Start & Outbox Workers** | `cmd/case-start` & `cmd/case-outbox` ran 1 goroutine serially (capped at ~20–50 cases/sec per pod). | Added `StartRunner.RunPool` & `OutboxRunner.RunPool` with configurable `worker_concurrency` (default 8) backed by Postgres `FOR UPDATE SKIP LOCKED` + partial indexes (`workflow_start_jobs_ready_idx`, `case_outbox_delivery_idx`). |
| **Head-of-Line Blocking Across Services** | One slow/failing workflow (20s Engine timeout) could starve all other business services sharing `case-start`. | Added `StartRunner.WithWorkflowBulkhead(maxPerWorkflow)` (default `concurrency/2`) so no single `workflow_type` can monopolize all worker slots. |
| **Retry Thundering Herd** | Deterministic `1s << (attempts-1)` caused synchronized retry storms after brief Engine leader elections or Kafka blips. | Added full-jitter exponential backoff (`jitteredBackoff`) in both `StartRunner` and `OutboxRunner`. |
| **Tasklist Context Disconnect** | Approvers in `task-mfe` could not see linked Case status/documents or jump to `case-mfe`/`monitoring-mfe`. | Wired `GET /v1/customer-cases/{instance_id}`, `GET /v1/documents?case_id={instance_id}`, and 1-click navigation to Case & Monitoring directly in `task-mfe`. |

## 3. Edge Cases & Guarantees

1. **Duplicate Submit (`POST /v1/customer-cases`)**: Protected by mandatory `Idempotency-Key` + `X-Command-ID` headers in `case_proxy.go` and unique constraint in Postgres.
2. **Ambiguous Engine Timeout**: `StartRunner` reuses the exact `InstanceId = CaseID`, `CommandId = CaseID`, and `IdempotencyKey = CaseID` on every retry (`RECONCILING` state), so `bpmp-engine` deduplicates and returns the prior receipt without starting duplicate workflows.
3. **Worker Crash Mid-Flight**: 30-second lease (`lease_until`) with fenced `lease_token` comparison in `CompleteStart`/`RetryStart` guarantees a crashed worker's job is safely reclaimed and stale writes fail with `ErrLeaseLost`.
4. **Poison Job Protection**: After 8 failed attempts, `RetryStart` transitions the job to `FAILED_MANUAL` and updates the case to `START_FAILED` + emits `CaseWorkflowStartFailed` outbox event so ops can intervene without infinite loops.
5. **Multi-Pod Horizontal Scaling**: `case-start` and `case-outbox` scale horizontally across pods with zero lock contention thanks to `SKIP LOCKED`. Recommend pairing with PgBouncer (transaction pooling) and sizing `pgxpool` max connections >= `worker_concurrency + 4`.
