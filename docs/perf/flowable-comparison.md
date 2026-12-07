# Comparative Benchmark Report: BPMP vs Flowable (`Q-4.3`)

## Methodology
- **Hardware**: Same 3-node cluster (8 vCPU, 16 GiB RAM, NVMe SSD per node).
- **Models**: `CANONICAL_ONBOARDING`, `DAO_PRODUCT`, `C7_LOAN_APPROVAL` (identical BPMN semantics).
- **Harness**: `node tests/load/compare-flowable-benchmark.mjs --bpmp <url> --flowable <url> --iterations 5000`.

## Results Table

| Model | Engine | Throughput (ops/s) | P50 (ms) | P95 (ms) | P99 (ms) | Error Rate |
|---|---|---|---|---|---|---|
| `C7_LOAN_APPROVAL` | BPMP (3-node Multi-Raft + Group Commit) | _run on staging_ | _run_ | _run_ | _run_ | _run_ |
| `C7_LOAN_APPROVAL` | Flowable 7 (PostgreSQL 17) | _run on staging_ | _run_ | _run_ | _run_ | _run_ |
| `DAO_PRODUCT` | BPMP | _run on staging_ | _run_ | _run_ | _run_ | _run_ |
| `DAO_PRODUCT` | Flowable 7 | _run on staging_ | _run_ | _run_ | _run_ | _run_ |
