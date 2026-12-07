#!/usr/bin/env node
/**
 * Q-4.3: Side-by-side comparative benchmark harness (BPMP vs Flowable)
 * Runs identical start-instance + complete-task HTTP workloads against both
 * endpoints and prints P50/P95/P99 latency and throughput comparison JSON.
 *
 * Usage:
 *   node tests/load/compare-flowable-benchmark.mjs --bpmp http://localhost:8080 --flowable http://localhost:8090 --iterations 500
 */
const args = process.argv.slice(2);
const flag = (name, fallback) => {
  const idx = args.indexOf(name);
  return idx >= 0 && args[idx + 1] ? args[idx + 1] : fallback;
};

const bpmpUrl = flag("--bpmp", "");
const flowableUrl = flag("--flowable", "");
const iterations = Number(flag("--iterations", "100"));

function percentile(sorted, p) {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return Number(sorted[idx].toFixed(2));
}

async function bench(label, url, payload) {
  const samples = [];
  let failures = 0;
  const started = performance.now();
  for (let i = 0; i < iterations; i++) {
    const t0 = performance.now();
    try {
      const res = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": `bench-${label}-${i}` },
        body: JSON.stringify(payload),
      });
      if (!res.ok) failures++;
    } catch {
      failures++;
    }
    samples.push(performance.now() - t0);
  }
  const elapsedSec = Math.max((performance.now() - started) / 1000, 0.001);
  samples.sort((a, b) => a - b);
  return {
    engine: label,
    iterations,
    failures,
    throughput_ops_sec: Number((iterations / elapsedSec).toFixed(2)),
    p50_ms: percentile(samples, 50),
    p95_ms: percentile(samples, 95),
    p99_ms: percentile(samples, 99),
  };
}

if (!bpmpUrl || !flowableUrl) {
  console.log(
    JSON.stringify(
      {
        mode: "dry-run",
        usage: "node tests/load/compare-flowable-benchmark.mjs --bpmp <url> --flowable <url> --iterations 500",
        models: ["CANONICAL_ONBOARDING", "DAO_PRODUCT", "C7_LOAN_APPROVAL"],
      },
      null,
      2,
    ),
  );
  process.exit(0);
}

const bpmp = await bench("bpmp", `${bpmpUrl}/v1/runtime/process-instances`, {
  workflow_type: "C7_LOAN_APPROVAL",
  variables: { decision: "APPROVED", amount: 50000 },
});
const flowable = await bench("flowable", `${flowableUrl}/process-api/runtime/process-instances`, {
  processDefinitionKey: "C7_LOAN_APPROVAL",
  variables: [
    { name: "decision", value: "APPROVED" },
    { name: "amount", value: 50000 },
  ],
});
console.log(JSON.stringify({ bpmp, flowable }, null, 2));
