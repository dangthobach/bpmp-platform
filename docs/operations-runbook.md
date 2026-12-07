# BPMP Engine Operations Runbook

## 1. 3-Node Raft Cluster Deployment
- Chart location: `platform/engine/helm/bpmp-engine/`
- Required topology: `replicaCount: 3`, `PodDisruptionBudget` (`minAvailable: 2`), `podAntiAffinity` across nodes, RocksDB PVC (`ReadWriteOnce`), and `NetworkPolicy` isolating Raft (`50052`) and gRPC (`50051`).
- Health endpoints: `/healthz` (liveness) and `/readyz` (readiness) on port `9090`, with Prometheus `/metrics` scraped automatically.

## 2. Incident Resolution Workflow
1. Query open incidents via `GET /v1/management/incidents?status=OPEN` (or `RuntimeOperationsService.ListIncidents`).
2. Inspect the failing node on the `monitoring-mfe` `BpmnTokenViewer` heatmap (highlighted in red with `! N` badge).
3. Patch missing/invalid variables and grant retries via `POST /v1/management/incidents/{incidentId}/resolve` (`RuntimeOperationsService.ResolveIncident`).

## 3. RocksDB Backup & Restore Drill
- Automated backup runs every 6 hours via `templates/cronjob-backup.yaml` (`bpmp-engine-server --checkpoint-to <objectStorageUri>`).
- Monthly restore drill:
  1. Restore the latest checkpoint tarball into a staging PVC.
  2. Boot a 3-node staging StatefulSet and verify `/readyz` returns `200 OK`.
  3. Confirm latest committed Raft index and run a smoke instance start + message correlation.
  4. Record measured RPO and RTO in the operations log.
