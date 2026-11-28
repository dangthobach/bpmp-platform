import { useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, Paper, Stack, StatusPanel, TextField, Typography } from "@ods/shared-ui";

interface ApprovalView {
  request_id: string;
  status: string;
  version?: number;
  committed_command_id?: string;
  committed_sequence?: number;
  shred_attempts?: number;
  last_error?: string;
}

export function GovernanceWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [requestId, setRequestId] = useState("gov-req-001");
  const [instanceId, setInstanceId] = useState("wf-instance-001");
  const [workflowType, setWorkflowType] = useState("loan_approval");
  const [keyScope, setKeyScope] = useState("tenant-loan-pii");
  const [reasonCode, setReasonCode] = useState("GDPR_RIGHT_TO_ERASURE");
  const [lookupId, setLookupId] = useState("gov-req-001");
  const [approval, setApproval] = useState<ApprovalView | null>(null);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  const handleCreate = async () => {
    const res = await platform.callApi<{ approval?: ApprovalView }>({
      method: "POST",
      path: "/v1/governance/approvals",
      idempotencyKey: `gov-create-${requestId}`,
      body: {
        request_id: requestId.trim(),
        spec: {
          instance_id: instanceId.trim(),
          workflow_type: workflowType.trim(),
          workflow_version: "1",
          policy_id: "default-erasure-policy",
          key_scope: keyScope.trim(),
          key_epoch: 1,
          reason_code: reasonCode.trim(),
        },
      },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setApproval(res.data.approval ?? null);
    setLookupId(requestId.trim());
    setNotice(`Governance approval request ${requestId.trim()} created.`);
    setError("");
  };

  const handleGet = async () => {
    if (!lookupId.trim()) return;
    const res = await platform.callApi<{ approval?: ApprovalView }>({
      method: "GET",
      path: `/v1/governance/approvals/${encodeURIComponent(lookupId.trim())}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setApproval(res.data.approval ?? null);
    setError("");
  };

  const handleRecordDecision = async (role: "APPROVAL_ROLE_REQUESTER" | "APPROVAL_ROLE_APPROVER") => {
    if (!lookupId.trim()) return;
    const res = await platform.callApi<{ approval?: ApprovalView }>({
      method: "POST",
      path: `/v1/governance/approvals/${encodeURIComponent(lookupId.trim())}/decisions`,
      idempotencyKey: `gov-decide-${lookupId.trim()}-${role}`,
      body: { role },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setApproval(res.data.approval ?? null);
    setNotice(`Recorded ${role} approval for ${lookupId.trim()}.`);
    setError("");
  };

  const handleSubmit = async () => {
    if (!lookupId.trim()) return;
    const res = await platform.callApi<{ approval?: ApprovalView }>({
      method: "POST",
      path: `/v1/governance/approvals/${encodeURIComponent(lookupId.trim())}/submit`,
      idempotencyKey: `gov-submit-${lookupId.trim()}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setApproval(res.data.approval ?? null);
    setNotice(`Submitted approved erasure request ${lookupId.trim()} to Engine & KMS.`);
    setError("");
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Governance error" detail={error} /> : null}
      {notice ? <StatusPanel title="Governance status" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Create Dual-Control Erasure / Abort Request</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} flexWrap="wrap">
          <TextField size="small" label="Request ID" value={requestId} onChange={(e) => setRequestId(e.target.value)} />
          <TextField size="small" label="Instance ID" value={instanceId} onChange={(e) => setInstanceId(e.target.value)} />
          <TextField size="small" label="Workflow Type" value={workflowType} onChange={(e) => setWorkflowType(e.target.value)} />
          <TextField size="small" label="KMS Key Scope" value={keyScope} onChange={(e) => setKeyScope(e.target.value)} />
          <TextField size="small" label="Reason Code" value={reasonCode} onChange={(e) => setReasonCode(e.target.value)} />
          <Button variant="contained" onClick={() => void handleCreate()}>Create Approval</Button>
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Inspect, Approve (4-Eyes) & Submit</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} sx={{ mb: 2 }}>
          <TextField size="small" label="Lookup Request ID" value={lookupId} onChange={(e) => setLookupId(e.target.value)} />
          <Button variant="outlined" onClick={() => void handleGet()}>Get Approval</Button>
          <Button variant="outlined" onClick={() => void handleRecordDecision("APPROVAL_ROLE_APPROVER")}>Record Approver Decision</Button>
          <Button variant="contained" onClick={() => void handleSubmit()}>Submit to Engine</Button>
        </Stack>

        {approval ? (
          <Box sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <Box>
              <Typography fontWeight={700}>{approval.request_id}</Typography>
              <Typography variant="caption" color="text.secondary">
                Committed Seq: {approval.committed_sequence ?? 0} · Shred Attempts: {approval.shred_attempts ?? 0}
              </Typography>
            </Box>
            <Chip size="small" label={approval.status} color={approval.status.includes("COMPLETED") || approval.status.includes("COMMITTED") ? "success" : "warning"} />
          </Box>
        ) : null}
      </Paper>
    </Stack>
  );
}
