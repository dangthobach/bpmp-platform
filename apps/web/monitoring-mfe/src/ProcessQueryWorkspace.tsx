import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, Paper, Stack, StatusPanel, TextField, Typography } from "@ods/shared-ui";

interface AggregateBucket {
  key?: string;
  group_key?: string;
  count?: number;
}

interface ProcessInstanceItem {
  instance_id?: string;
  workflow_instance_id?: string;
  workflow_type?: string;
  workflow_version?: string;
  record_code?: string;
  current_step?: string;
  status?: string;
  started_at?: string;
}

interface ProcessEventItem {
  event_id?: string;
  sequence?: number;
  event_type?: string;
  occurred_at?: string;
}

export function ProcessQueryWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  // Prototype OperationModule-aligned filters (all backed by real projection-service queries)
  const [workflowFilter, setWorkflowFilter] = useState("");
  const [versionFilter, setVersionFilter] = useState("");
  const [instanceIdFilter, setInstanceIdFilter] = useState("");
  const [recordCodeFilter, setRecordCodeFilter] = useState("");
  const [mode, setMode] = useState<"active" | "completed">("active");
  const [statusFilter, setStatusFilter] = useState<"ALL" | "ACTIVE" | "COMPLETED" | "CANCELED">("ALL");

  const [capabilities, setCapabilities] = useState<string[]>([]);
  const [buckets, setBuckets] = useState<AggregateBucket[]>([]);
  const [asOf, setAsOf] = useState("");
  const [instances, setInstances] = useState<ProcessInstanceItem[]>([]);
  const [selectedInstanceId, setSelectedInstanceId] = useState("");
  const [events, setEvents] = useState<ProcessEventItem[]>([]);
  const [queryPlan, setQueryPlan] = useState("");
  const [error, setError] = useState("");

  const buildFilters = useCallback(() => {
    const filters: Array<{ field: string; op: string; value: string }> = [];
    if (workflowFilter.trim()) filters.push({ field: "workflow_type", op: "EQ", value: workflowFilter.trim() });
    if (versionFilter.trim()) filters.push({ field: "workflow_version", op: "EQ", value: versionFilter.trim() });
    if (instanceIdFilter.trim()) filters.push({ field: "instance_id", op: "EQ", value: instanceIdFilter.trim() });
    if (recordCodeFilter.trim()) filters.push({ field: "record_code", op: "EQ", value: recordCodeFilter.trim() });
    if (statusFilter !== "ALL") filters.push({ field: "status", op: "EQ", value: statusFilter });
    return filters;
  }, [workflowFilter, versionFilter, instanceIdFilter, recordCodeFilter, statusFilter]);

  const runSearch = useCallback(async (searchMode: "active" | "completed") => {
    const filters = buildFilters();
    const queryBody = filters.length > 0 ? { page_size: 25, filters } : { page_size: 25 };
    const queryPath = searchMode === "completed"
      ? "/v1/process-instances/completed/query"
      : "/v1/process-instances/query";

    const [capRes, aggRes, listRes] = await Promise.all([
      platform.callApi<{ supported_operators?: string[]; queryable_fields?: string[] }>({
        method: "GET",
        path: "/v1/process-instances/query-capabilities",
      }),
      platform.callApi<{ buckets?: AggregateBucket[]; as_of?: string }>({
        method: "POST",
        path: "/v1/process-instances/aggregate",
        body: { group_by: "status", ...(workflowFilter.trim() ? { filters: [{ field: "workflow_type", op: "EQ", value: workflowFilter.trim() }] } : {}) },
      }),
      platform.callApi<{ items?: ProcessInstanceItem[]; instances?: ProcessInstanceItem[]; as_of?: string }>({
        method: "POST",
        path: queryPath,
        body: queryBody,
      }),
    ]);

    if (!listRes.ok) {
      setError(listRes.problem.detail || listRes.problem.title);
      return;
    }
    if (capRes.ok) {
      setCapabilities(capRes.data.queryable_fields ?? capRes.data.supported_operators ?? []);
    }
    if (aggRes.ok) {
      setBuckets(aggRes.data.buckets ?? []);
      setAsOf(aggRes.data.as_of ?? listRes.data.as_of ?? "");
    }
    setInstances(listRes.data.items ?? listRes.data.instances ?? []);
    setError("");
  }, [platform, buildFilters, workflowFilter]);

  useEffect(() => {
    void runSearch(mode);
  }, [mode, statusFilter]); // eslint-disable-line react-hooks/exhaustive-deps

  // Executive Summary KPIs aligned with bpmp-prototype OperationModule & OptimizeModule (strictly from live aggregate API)
  const kpi = useMemo(() => {
    let active = 0;
    let completed = 0;
    let canceled = 0;
    for (const b of buckets) {
      const k = (b.key ?? b.group_key ?? "").toUpperCase();
      const c = b.count ?? 0;
      if (k === "ACTIVE" || k === "ACTIVATED") active += c;
      else if (k === "COMPLETED") completed += c;
      else if (k === "CANCELED" || k === "CANCELLED" || k === "SUSPENDED" || k === "TERMINATED") canceled += c;
    }
    const total = active + completed + canceled;
    const completionRate = total > 0 ? Math.round((completed / total) * 100) : 0;
    return { total, active, completed, canceled, completionRate };
  }, [buckets]);

  const loadEvents = async (instanceId: string) => {
    setSelectedInstanceId(instanceId);
    const res = await platform.callApi<{ events?: ProcessEventItem[]; items?: ProcessEventItem[] }>({
      method: "POST",
      path: "/v1/process-events/query",
      body: { workflow_instance_id: instanceId, page_size: 50 },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setEvents(res.data.events ?? res.data.items ?? []);
  };

  const explainPlan = async () => {
    const filters = buildFilters();
    const res = await platform.callApi<{ plan?: string; plan_lines?: string[] }>({
      method: "POST",
      path: "/v1/ops/query-plan",
      body: {
        query: filters.length > 0 ? { page_size: 25, filters } : { page_size: 25 },
        analyze: false,
      },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setQueryPlan(res.data.plan ?? (res.data.plan_lines ?? []).join("\n") ?? "Plan generated");
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Projection query error" detail={error} onRetry={() => void runSearch(mode)} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Stack direction="row" justifyContent="space-between" alignItems="center" sx={{ mb: 1.5 }}>
          <Typography variant="h6">Process Operations &amp; Optimize Summary</Typography>
          {asOf ? <Typography variant="caption" color="text.secondary">Projection as of {asOf}</Typography> : null}
        </Stack>
        <Stack direction="row" spacing={1.5} flexWrap="wrap" sx={{ mb: 1.5 }}>
          <Chip label={`Total: ${kpi.total}`} variant="outlined" />
          <Chip label={`Active: ${kpi.active}`} color="primary" variant="outlined" />
          <Chip label={`Completed: ${kpi.completed}`} color="success" variant="outlined" />
          <Chip label={`Canceled: ${kpi.canceled}`} color="warning" variant="outlined" />
          <Chip label={`Completion Rate: ${kpi.completionRate}%`} color="success" />
        </Stack>
        {capabilities.length > 0 ? (
          <Typography variant="caption" color="text.secondary" sx={{ display: "block" }}>
            Query capabilities: {capabilities.join(", ")}
          </Typography>
        ) : null}
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Process Instances Explorer</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} flexWrap="wrap" sx={{ mb: 1.5 }}>
          <TextField size="small" label="Workflow Type" value={workflowFilter} onChange={(e) => setWorkflowFilter(e.target.value)} placeholder="e.g. NCLOS / loan_approval" />
          <TextField size="small" label="Version" value={versionFilter} onChange={(e) => setVersionFilter(e.target.value)} placeholder="e.g. 1" />
          <TextField size="small" label="Instance ID" value={instanceIdFilter} onChange={(e) => setInstanceIdFilter(e.target.value)} />
          <TextField size="small" label="Record Code" value={recordCodeFilter} onChange={(e) => setRecordCodeFilter(e.target.value)} />
        </Stack>
        <Stack direction="row" spacing={1} flexWrap="wrap" sx={{ mb: 2 }}>
          <Button size="small" variant={mode === "active" ? "contained" : "outlined"} onClick={() => setMode("active")}>Active Feed</Button>
          <Button size="small" variant={mode === "completed" ? "contained" : "outlined"} onClick={() => setMode("completed")}>Completed Archive</Button>
          <Button size="small" variant={statusFilter === "ALL" ? "contained" : "outlined"} onClick={() => setStatusFilter("ALL")}>All Status</Button>
          <Button size="small" variant={statusFilter === "ACTIVE" ? "contained" : "outlined"} onClick={() => setStatusFilter("ACTIVE")}>Active</Button>
          <Button size="small" variant={statusFilter === "COMPLETED" ? "contained" : "outlined"} onClick={() => setStatusFilter("COMPLETED")}>Completed</Button>
          <Button size="small" variant={statusFilter === "CANCELED" ? "contained" : "outlined"} onClick={() => setStatusFilter("CANCELED")}>Canceled</Button>
          <Button size="small" variant="contained" onClick={() => void runSearch(mode)}>Search</Button>
          <Button size="small" variant="outlined" onClick={() => void explainPlan()}>Explain Query Plan</Button>
        </Stack>

        {queryPlan ? <StatusPanel title="Ops Query Plan" detail={queryPlan} /> : null}

        <Stack spacing={1} sx={{ mt: 1.5 }}>
          {instances.length === 0 ? (
            <Typography color="text.secondary">No process instances matched.</Typography>
          ) : instances.map((inst, idx) => {
            const id = inst.instance_id ?? inst.workflow_instance_id ?? `inst-${idx}`;
            return (
              <Box key={id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <Box>
                  <Typography fontWeight={700}>
                    {id} ({inst.workflow_type ?? "unknown"}{inst.workflow_version ? ` v${inst.workflow_version}` : ""})
                  </Typography>
                  <Typography variant="caption" color="text.secondary">
                    Status: {inst.status ?? "UNKNOWN"}{inst.record_code ? ` · Record: ${inst.record_code}` : ""}{inst.current_step ? ` · Step: ${inst.current_step}` : ""}
                  </Typography>
                </Box>
                <Button size="small" variant="outlined" onClick={() => void loadEvents(id)}>View Events</Button>
              </Box>
            );
          })}
        </Stack>
      </Paper>

      {selectedInstanceId ? (
        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1 }}>Process Events for {selectedInstanceId}</Typography>
          <Stack spacing={0.75}>
            {events.length === 0 ? (
              <Typography color="text.secondary">No events recorded.</Typography>
            ) : events.map((ev, idx) => (
              <Typography key={ev.event_id ?? idx} variant="body2">
                #{ev.sequence ?? idx} · {ev.event_type ?? "EVENT"} · {ev.occurred_at ?? ""}
              </Typography>
            ))}
          </Stack>
        </Paper>
      ) : null}
    </Stack>
  );
}
