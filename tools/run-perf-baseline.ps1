#!/usr/bin/env pwsh
$ErrorActionPreference = "Stop"

Write-Host "==> Running Criterion engine_hot_path benchmark..."
cargo bench --locked -p bpmp-engine --bench engine_hot_path

Write-Host "==> Running Criterion rocksdb_indices benchmark..."
cargo bench --locked -p bpmp-adapter-rocksdb --bench rocksdb_indices

Write-Host "==> Baseline capture complete. Record P50/P99 results in docs/perf/baseline.md."
