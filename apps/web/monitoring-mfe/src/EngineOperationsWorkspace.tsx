import { useEffect, useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Chip,
  FormControl,
  InputLabel,
  MenuItem,
  Paper,
  SectionCard,
  Select,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
} from "@ods/shared-ui";

interface ProjectOption {
  id: string;
  project_key?: string;
  name: string;
}

interface BatchItem {
  batch_id: string;
  project_id: string;
  kind: string;
  status: string;
  total_items: number;
  succeeded_items: number;
  failed_items: number;
}

interface TimerItem {
  instance_id: string;
  boundary_event_id: string;
  fire_at_epoch_ms: number;
  status?: string;
}

function splitCsv(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export interface OperationPrefill {
  projectId?: string;
  instanceIds?: string[];
  instanceId?: string;
  workflowType?: string;
  workflowVersion?: string;
}

export function EngineOperationsWorkspace({ platform, prefill }: { platform: PlatformServices; prefill?: OperationPrefill | undefined }): ReactNode {
  const [projectId, setProjectId] = useState(prefill?.projectId ?? platform.activeProjectId ?? "");
  useEffect(() => {
    if (platform.activeProjectId !== undefined) setProjectId(platform.activeProjectId);
  }, [platform.activeProjectId]);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  // Batch Operation state
  const [batchKind, setBatchKind] = useState("BATCH_OPERATION_KIND_CANCEL");
  const [batchInstances, setBatchInstances] = useState("");
  const [batchWorkflowType, setBatchWorkflowType] = useState("");
  const [batchTargetVersion, setBatchTargetVersion] = useState("");
  const [batchSignalRef, setBatchSignalRef] = useState("");
  const [batchReason, setBatchReason] = useState("");

  // Instance Modify / Migrate state
  const [instanceId, setInstanceId] = useState("");
  const [wfType, setWfType] = useState("");
  const [wfVersion, setWfVersion] = useState("1");
  const [cancelNodes, setCancelNodes] = useState("");
  const [activateNodes, setActivateNodes] = useState("");
  const [migrateTargetVersion, setMigrateTargetVersion] = useState("");
  const [opReason, setOpReason] = useState("");

  // Signal Broadcast & Timer state
  const [signalRef, setSignalRef] = useState("");
  const [timerInstanceFilter, setTimerInstanceFilter] = useState("");

  useEffect(() => {
    if (!prefill) return;
    if (prefill.projectId) setProjectId(prefill.projectId);
    if (prefill.instanceIds && prefill.instanceIds.length > 0) setBatchInstances(prefill.instanceIds.join("\n"));
    if (prefill.instanceId) setInstanceId(prefill.instanceId);
    if (prefill.workflowType) setWfType(prefill.workflowType);
    if (prefill.workflowVersion) setWfVersion(prefill.workflowVersion);
  }, [prefill]);

  const projects = useSWR(["monitoring-ops-projects"], async () => {
    const res = await platform.callApi<{ projects?: ProjectOption[]; items?: ProjectOption[] }>({
      method: "GET",
      path: "/v1/authoring/projects?limit=100",
    });
    if (!res.ok) return [];
    return res.data.projects ?? res.data.items ?? [];
  });

  const batches = useSWR(projectId ? ["monitoring-ops-batches", projectId] : null, async () => {
    const res = await platform.callApi<{ batches?: BatchItem[] }>({
      method: "GET",
      path: `/v1/engine/batches?project_id=${encodeURIComponent(projectId)}&limit=50`,
    });
    if (!res.ok) return [];
    return res.data.batches ?? [];
  });

  const timers = useSWR(["monitoring-ops-timers", timerInstanceFilter], async () => {
    const query = timerInstanceFilter.trim()
      ? `?instance_id=${encodeURIComponent(timerInstanceFilter.trim())}&limit=50`
      : "?limit=50";
    const res = await platform.callApi<{ timers?: TimerItem[] }>({
      method: "GET",
      path: `/v1/engine/timers${query}`,
    });
    if (!res.ok) return [];
    return res.data.timers ?? [];
  });

  async function submitBatch(): Promise<void> {
    setError("");
    setNotice("");
    const ids = splitCsv(batchInstances);
    if (!projectId || ids.length === 0) {
      setError("Select a Project and provide at least one instance ID.");
      return;
    }
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/engine/batches",
      idempotencyKey: crypto.randomUUID(),
      body: {
        project_id: projectId,
        kind: batchKind,
        instance_ids: ids,
        workflow_type: batchWorkflowType.trim(),
        target_workflow_version: batchTargetVersion.trim(),
        signal_ref: batchSignalRef.trim(),
        reason: batchReason.trim() || "operator_batch",
      },
    });
    if (!res.ok) {
      setError(`Batch creation failed: ${res.problem.title} (${res.problem.code})`);
      return;
    }
    setNotice(`Batch operation queued for ${ids.length} instance(s).`);
    setBatchInstances("");
    await batches.mutate();
  }

  async function cancelBatch(batchId: string): Promise<void> {
    setError("");
    setNotice("");
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/engine/batches/${encodeURIComponent(batchId)}/cancel`,
      idempotencyKey: crypto.randomUUID(),
      body: { project_id: projectId },
    });
    if (!res.ok) {
      setError(`Cancel batch failed: ${res.problem.title}`);
      return;
    }
    setNotice(`Cancelled batch ${batchId}.`);
    await batches.mutate();
  }

  async function submitModify(): Promise<void> {
    setError("");
    setNotice("");
    if (!instanceId.trim() || !wfType.trim() || !wfVersion.trim()) {
      setError("Instance ID, Workflow Type, and Workflow Version are required.");
      return;
    }
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/engine/instances/${encodeURIComponent(instanceId.trim())}/modify`,
      idempotencyKey: crypto.randomUUID(),
      body: {
        project_id: projectId,
        workflow_type: wfType.trim(),
        workflow_version: wfVersion.trim(),
        cancel_node_ids: splitCsv(cancelNodes),
        activate_node_ids: splitCsv(activateNodes),
        reason: opReason.trim() || "operator_modify",
      },
    });
    if (!res.ok) {
      setError(`Modify failed: ${res.problem.title} (${res.problem.code})`);
      return;
    }
    setNotice(`Instance ${instanceId} modified.`);
  }

  async function submitMigrate(): Promise<void> {
    setError("");
    setNotice("");
    if (!instanceId.trim() || !wfType.trim() || !wfVersion.trim() || !migrateTargetVersion.trim()) {
      setError("Instance ID, Workflow Type, Source Version, and Target Version are required.");
      return;
    }
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/engine/instances/${encodeURIComponent(instanceId.trim())}/migrate`,
      idempotencyKey: crypto.randomUUID(),
      body: {
        project_id: projectId,
        workflow_type: wfType.trim(),
        source_workflow_version: wfVersion.trim(),
        target_workflow_version: migrateTargetVersion.trim(),
        update_boundary_subscriptions: true,
      },
    });
    if (!res.ok) {
      setError(`Migration failed: ${res.problem.title} (${res.problem.code})`);
      return;
    }
    setNotice(`Instance ${instanceId} migrated to v${migrateTargetVersion}.`);
  }

  async function submitBroadcast(): Promise<void> {
    setError("");
    setNotice("");
    if (!signalRef.trim()) {
      setError("Signal Ref is required.");
      return;
    }
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/engine/signals/broadcast",
      idempotencyKey: crypto.randomUUID(),
      body: {
        project_id: projectId,
        signal_ref: signalRef.trim(),
      },
    });
    if (!res.ok) {
      setError(`Broadcast signal failed: ${res.problem.title}`);
      return;
    }
    setNotice(`Signal "${signalRef.trim()}" broadcasted.`);
  }

  async function delayTimer(timer: TimerItem, deltaMs: number): Promise<void> {
    setError("");
    setNotice("");
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/engine/timers/reschedule",
      idempotencyKey: crypto.randomUUID(),
      body: {
        instance_id: timer.instance_id,
        boundary_event_id: timer.boundary_event_id,
        new_fire_at_epoch_ms: Number(timer.fire_at_epoch_ms) + deltaMs,
      },
    });
    if (!res.ok) {
      setError(`Reschedule timer failed: ${res.problem.title}`);
      return;
    }
    setNotice(`Rescheduled timer ${timer.boundary_event_id} by +${Math.round(deltaMs / 60000)}m.`);
    await timers.mutate();
  }

  const projectList = projects.data ?? [];
  const batchList = batches.data ?? [];
  const timerList = timers.data ?? [];

  return (
    <Stack spacing={2.5}>
      {error ? <Alert severity="error" onClose={() => setError("")}>{error}</Alert> : null}
      {notice ? <Alert severity="success" onClose={() => setNotice("")}>{notice}</Alert> : null}

      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2 }}>
        <Stack direction={{ xs: "column", sm: "row" }} spacing={2} alignItems="center">
          <FormControl size="small" sx={{ minWidth: 280 }}>
            <InputLabel id="ops-project-select">Project (Service Scope)</InputLabel>
            <Select
              labelId="ops-project-select"
              label="Project (Service Scope)"
              value={projectId}
              onChange={(e) => setProjectId(String(e.target.value))}
            >
              <MenuItem value="">Select Project...</MenuItem>
              {projectList.map((p) => (
                <MenuItem key={p.id} value={p.id}>{p.name} ({p.project_key ?? p.id.slice(0, 8)})</MenuItem>
              ))}
            </Select>
          </FormControl>
          <Typography variant="caption" color="text.secondary">
            All Batch Operations, Migrations, Modifications, and Signals are isolated to the selected (tenant_id, project_id) boundary.
          </Typography>
        </Stack>
      </Paper>

      <SectionCard
        title="Batch Operations (Tenant + Project Scoped)"
        subtitle="Execute chunked, idempotent bulk actions across workflow instances in the selected project"
      >
        <Stack spacing={2}>
          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "repeat(3, 1fr)" }, gap: 1.5 }}>
            <FormControl size="small">
              <InputLabel id="batch-kind-select">Operation Kind</InputLabel>
              <Select
                labelId="batch-kind-select"
                label="Operation Kind"
                value={batchKind}
                onChange={(e) => setBatchKind(String(e.target.value))}
              >
                <MenuItem value="BATCH_OPERATION_KIND_CANCEL">Bulk Cancel</MenuItem>
                <MenuItem value="BATCH_OPERATION_KIND_SUSPEND">Bulk Suspend</MenuItem>
                <MenuItem value="BATCH_OPERATION_KIND_RESUME">Bulk Resume</MenuItem>
                <MenuItem value="BATCH_OPERATION_KIND_MIGRATE">Bulk Migrate</MenuItem>
                <MenuItem value="BATCH_OPERATION_KIND_SIGNAL">Bulk Signal</MenuItem>
              </Select>
            </FormControl>
            <TextField
              size="small"
              label="Instance IDs (comma or newline separated)"
              value={batchInstances}
              onChange={(e) => setBatchInstances(e.target.value)}
            />
            <TextField
              size="small"
              label="Reason"
              value={batchReason}
              onChange={(e) => setBatchReason(e.target.value)}
            />
            {batchKind === "BATCH_OPERATION_KIND_MIGRATE" ? (
              <>
                <TextField size="small" label="Workflow Type" value={batchWorkflowType} onChange={(e) => setBatchWorkflowType(e.target.value)} />
                <TextField size="small" label="Target Version" value={batchTargetVersion} onChange={(e) => setBatchTargetVersion(e.target.value)} />
              </>
            ) : null}
            {batchKind === "BATCH_OPERATION_KIND_SIGNAL" ? (
              <TextField size="small" label="Signal Ref" value={batchSignalRef} onChange={(e) => setBatchSignalRef(e.target.value)} />
            ) : null}
          </Box>
          <Box>
            <Button variant="contained" size="small" disabled={!projectId} onClick={() => void submitBatch()}>
              Launch Batch Operation
            </Button>
          </Box>

          {batchList.length > 0 ? (
            <TableContainer component={Paper} variant="outlined">
              <Table size="small">
                <TableHead>
                  <TableRow>
                    <TableCell>Batch ID</TableCell>
                    <TableCell>Kind</TableCell>
                    <TableCell>Status</TableCell>
                    <TableCell>Progress</TableCell>
                    <TableCell align="right">Action</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {batchList.map((b) => (
                    <TableRow key={b.batch_id}>
                      <TableCell sx={{ fontFamily: "monospace", fontSize: "0.8rem" }}>{b.batch_id}</TableCell>
                      <TableCell>{b.kind}</TableCell>
                      <TableCell><Chip size="small" label={b.status} /></TableCell>
                      <TableCell>{b.succeeded_items}/{b.total_items} (failed: {b.failed_items})</TableCell>
                      <TableCell align="right">
                        <Button size="small" color="warning" onClick={() => void cancelBatch(b.batch_id)}>Cancel</Button>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          ) : null}
        </Stack>
      </SectionCard>

      <SectionCard
        title="Instance Modification & Process Migration"
        subtitle="Move active tokens deterministically or migrate an instance to a new version within the same project"
      >
        <Stack spacing={1.5}>
          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "repeat(3, 1fr)" }, gap: 1.5 }}>
            <TextField size="small" label="Instance ID" value={instanceId} onChange={(e) => setInstanceId(e.target.value)} />
            <TextField size="small" label="Workflow Type" value={wfType} onChange={(e) => setWfType(e.target.value)} />
            <TextField size="small" label="Current Version" value={wfVersion} onChange={(e) => setWfVersion(e.target.value)} />
            <TextField size="small" label="Cancel Node IDs (CSV)" value={cancelNodes} onChange={(e) => setCancelNodes(e.target.value)} />
            <TextField size="small" label="Activate Node IDs (CSV)" value={activateNodes} onChange={(e) => setActivateNodes(e.target.value)} />
            <TextField size="small" label="Target Version (for Migrate)" value={migrateTargetVersion} onChange={(e) => setMigrateTargetVersion(e.target.value)} />
          </Box>
          <TextField size="small" label="Operator Reason" value={opReason} onChange={(e) => setOpReason(e.target.value)} />
          <Stack direction="row" spacing={1}>
            <Button variant="contained" size="small" onClick={() => void submitModify()}>Modify Active Tokens</Button>
            <Button variant="outlined" size="small" onClick={() => void submitMigrate()}>Migrate Instance</Button>
          </Stack>
        </Stack>
      </SectionCard>

      <SectionCard
        title="Signal Broadcast & Active Timers"
        subtitle="Fan-out signals to waiting catch events and inspect or reschedule armed timers"
      >
        <Stack spacing={2}>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5}>
            <TextField size="small" label="Signal Reference" value={signalRef} onChange={(e) => setSignalRef(e.target.value)} />
            <Button variant="contained" size="small" onClick={() => void submitBroadcast()}>Broadcast Signal</Button>
            <TextField size="small" label="Filter Timers by Instance ID" value={timerInstanceFilter} onChange={(e) => setTimerInstanceFilter(e.target.value)} />
          </Stack>
          {timerList.length > 0 ? (
            <TableContainer component={Paper} variant="outlined">
              <Table size="small">
                <TableHead>
                  <TableRow>
                    <TableCell>Instance ID</TableCell>
                    <TableCell>Boundary Event</TableCell>
                    <TableCell>Fire At</TableCell>
                    <TableCell align="right">Reschedule</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {timerList.map((t, i) => (
                    <TableRow key={`${t.instance_id}-${t.boundary_event_id}-${i}`}>
                      <TableCell sx={{ fontFamily: "monospace", fontSize: "0.8rem" }}>{t.instance_id}</TableCell>
                      <TableCell>{t.boundary_event_id}</TableCell>
                      <TableCell>{new Date(Number(t.fire_at_epoch_ms)).toLocaleString()}</TableCell>
                      <TableCell align="right">
                        <Button size="small" variant="outlined" onClick={() => void delayTimer(t, 15 * 60 * 1000)}>+15m</Button>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          ) : null}
        </Stack>
      </SectionCard>
    </Stack>
  );
}
