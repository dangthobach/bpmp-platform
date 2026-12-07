# BPMP Performance Baseline (`P-04`)

> Principle #5: **Measure first, optimize second.** Run `tools/run-perf-baseline.ps1` on the target Linux benchmark host and record numbers below before and after Multi-Raft (`P-01`) and Group Commit (`P-02`).

## Benchmark Suites
1. **Engine Hot Path (Criterion)**: `cargo bench -p bpmp-engine --bench engine_hot_path`
2. **RocksDB Indices (Criterion)**: `cargo bench -p bpmp-adapter-rocksdb --bench rocksdb_indices`
3. **3-Node Raft E2E**: `./platform/e2e/run.ps1`
4. **300k CCU Load Test (k6)**: `k6 run tests/load/bpmp-300k-ccu.js`

## Baseline Capture Table

| Benchmark | Topology | Throughput (cmd/s) | P50 (ms) | P99 (ms) | Notes |
|---|---|---|---|---|---|
| `engine_hot_path` | Local single-thread | _pending Linux run_ | _pending_ | _pending_ | Criterion microbenchmark |
| `rocksdb_indices` | Local NVMe | _pending Linux run_ | _pending_ | _pending_ | WriteBatch + CF scan |
| 1-node authoritative | Single Raft group | _pending Linux run_ | _pending_ | _pending_ | Pre-group-commit |
| 3-node Raft cluster | 1 group + group commit | _pending Linux run_ | _pending_ | _pending_ | Target ≥3x single-group |
| 3-node Multi-Raft | 16 groups + group commit | _pending Linux run_ | _pending_ | _pending_ | Linear scale target |
