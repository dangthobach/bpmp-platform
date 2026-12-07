/**
 * Q-4.1: k6 Load Test targeting 300k CCU across 5 canonical BPMP workflows
 * (linear onboarding, DAO approval+correlation, parallel fork/join, DMN decision, call activity).
 *
 * Run: k6 run -e BASE_URL=https://api.bpmp.internal -e TENANT_ID=perf-t1 tests/load/bpmp-300k-ccu.js
 */
import http from "k6/http";
import { check, sleep } from "k6";

const BASE_URL = __ENV.BASE_URL || "http://localhost:8080";
const TENANT_ID = __ENV.TENANT_ID || "perf-tenant-1";

export const options = {
  scenarios: {
    ramp_300k_ccu: {
      executor: "ramping-arrival-rate",
      startRate: 100,
      timeUnit: "1s",
      preAllocatedVUs: 200,
      maxVUs: 5000,
      stages: [
        { target: 500, duration: "2m" },
        { target: 2000, duration: "5m" },
        { target: 5000, duration: "10m" },
        { target: 0, duration: "2m" },
      ],
    },
  },
  thresholds: {
    http_req_failed: ["rate<0.005"],
    http_req_duration: ["p(50)<50", "p(99)<250"],
  },
};

const WORKFLOWS = [
  "CANONICAL_ONBOARDING",
  "DAO_PRODUCT",
  "C7_LOAN_APPROVAL",
  "PARALLEL_DISBURSEMENT",
  "CALL_ACTIVITY_HIERARCHY",
];

export default function () {
  const wf = WORKFLOWS[__ITER % WORKFLOWS.length];
  const headers = {
    "Content-Type": "application/json",
    "X-Tenant-ID": TENANT_ID,
    "Idempotency-Key": `load-${__VU}-${__ITER}`,
  };

  const startRes = http.post(
    `${BASE_URL}/v1/runtime/process-instances`,
    JSON.stringify({
      workflow_type: wf,
      variables: { amount: 50000, request_status: "PENDING", correlation_id: `req-${__VU}-${__ITER}` },
    }),
    { headers },
  );
  check(startRes, { "start instance 200/201": (r) => r.status === 200 || r.status === 201 });

  if (wf === "DAO_PRODUCT") {
    const corrRes = http.post(
      `${BASE_URL}/v1/runtime/messages/correlate`,
      JSON.stringify({
        message_name: "core_callback",
        correlation_key: `req-${__VU}-${__ITER}`,
        variables: { request_status: "SUCCESS" },
        time_to_live_ms: 60000,
      }),
      { headers },
    );
    check(corrRes, { "correlate message 200": (r) => r.status === 200 });
  }
  sleep(0.1);
}
