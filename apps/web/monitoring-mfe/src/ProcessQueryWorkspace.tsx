import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { BpmnTokenViewer, type NodeTokenSummary } from "./BpmnTokenViewer";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Box,
  Button,
  Chip,
  ErrorPanel,
  FormControl,
  InputLabel,
  MenuItem,
  Paper,
  Select,
  Stack,
  StatusPanel,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
} from "@ods/shared-ui";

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
  active_node_id?: string;
  status?: string;
  initiator_actor_id?: string;
  started_at?: string;
  started_at_epoch_ms?: number;
  updated_at_epoch_ms?: number;
  custom_attributes_json?: string;
  instance?: ProcessInstanceItem;
}

interface ProcessEventItem {
  event_id?: string;
  sequence?: number;
  event_type?: string;
  node_id?: string;
  actor_id?: string;
  occurred_at?: string;
  occurred_at_epoch_ms?: number;
}

interface ProjectOption {
  id: string;
  project_key: string;
  name: string;
  status?: string;
}

interface ProcessModelOption {
  id: string;
  project_id?: string;
  model_key: string;
  name: string;
  status?: string;
}

interface KeywordColumn {
  keyword: string;
  label: string;
  format: string;
  width_px: number;
  align: string;
  order: number;
  visible: boolean;
  sortable: boolean;
  searchable: boolean;
}

interface ResolvedProfile {
  name: string;
  matchedScopeType: string;
  contentMaxLine: number;
  items: KeywordColumn[];
}

const FALLBACK_COLUMNS: KeywordColumn[] = [
  { keyword: "recordCode", label: "Mã hồ sơ", format: "TEXT", width_px: 140, align: "LEFT", order: 0, visible: true, sortable: true, searchable: true },
  { keyword: "processInstanceKey", label: "Instance ID", format: "TEXT", width_px: 180, align: "LEFT", order: 1, visible: true, sortable: false, searchable: true },
  { keyword: "workflowType", label: "App Model", format: "TEXT", width_px: 150, align: "LEFT", order: 2, visible: true, sortable: true, searchable: true },
  { keyword: "currentStep", label: "Bước hiện tại", format: "TEXT", width_px: 160, align: "LEFT", order: 3, visible: true, sortable: true, searchable: true },
  { keyword: "status", label: "Trạng thái", format: "BADGE", width_px: 120, align: "CENTER", order: 4, visible: true, sortable: true, searchable: false },
  { keyword: "startedBy", label: "Người khởi tạo", format: "TEXT", width_px: 140, align: "LEFT", order: 5, visible: true, sortable: true, searchable: true },
  { keyword: "createdAt", label: "Thời gian tạo", format: "DATETIME", width_px: 160, align: "LEFT", order: 6, visible: true, sortable: true, searchable: false },
];

function unwrapInstance(raw: ProcessInstanceItem): ProcessInstanceItem {
  return raw.instance ? { ...raw.instance, ...raw } : raw;
}

function parseCustomAttributes(raw?: string): Record<string, unknown> {
  if (!raw) return {};
  try {
    const parsed = JSON.parse(raw);
    return typeof parsed === "object" && parsed !== null ? (parsed as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function extractProcessCellValue(inst: ProcessInstanceItem, keyword: string): unknown {
  const k = keyword.trim();
  switch (k.toLowerCase()) {
    case "processinstancekey":
    case "instance_id":
    case "instanceid":
      return inst.instance_id ?? inst.workflow_instance_id ?? "";
    case "recordcode":
    case "record_code":
      return inst.record_code ?? "";
    case "workflowtype":
    case "workflow_type":
      return inst.workflow_type ?? "";
    case "workflowversion":
    case "workflow_version":
      return inst.workflow_version ?? "";
    case "currentstep":
    case "active_node_id":
    case "node_id":
      return inst.active_node_id ?? inst.current_step ?? "";
    case "status":
      return inst.status ?? "";
    case "startedby":
    case "createdby":
    case "initiator_actor_id":
      return inst.initiator_actor_id ?? "";
    case "createdat":
    case "started_at":
      return inst.started_at_epoch_ms ?? inst.started_at ?? "";
    case "updatedat":
    case "updated_at":
      return inst.updated_at_epoch_ms ?? "";
    default: {
      const attrs = parseCustomAttributes(inst.custom_attributes_json);
      return attrs[k] ?? "";
    }
  }
}

function formatCellValue(value: unknown, format: string): string {
  if (value === null || value === undefined || value === "") return "—";
  switch (format.toUpperCase()) {
    case "NUMBER":
    case "CURRENCY": {
      const n = Number(value);
      return Number.isFinite(n) ? n.toLocaleString("vi-VN") : String(value);
    }
    case "DATETIME": {
      const d = typeof value === "number" ? new Date(value) : new Date(String(value));
      return Number.isNaN(d.getTime()) ? String(value) : d.toLocaleString("vi-VN");
    }
    case "DATE": {
      const d = typeof value === "number" ? new Date(value) : new Date(String(value));
      return Number.isNaN(d.getTime()) ? String(value) : d.toLocaleDateString("vi-VN");
    }
    case "BOOLEAN":
      return value === true || String(value).toLowerCase() === "true" ? "Có" : "Không";
    default:
      return String(value);
  }
}

import type { OperationPrefill } from "./EngineOperationsWorkspace";

export function ProcessQueryWorkspace({
  platform,
  onOpenOperations,
}: {
  platform: PlatformServices;
  onOpenOperations?: ((prefill: OperationPrefill) => void) | undefined;
}): ReactNode {
  const [projects, setProjects] = useState<ProjectOption[]>([]);
  const [models, setModels] = useState<ProcessModelOption[]>([]);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [selectedProjectId, setSelectedProjectId] = useState(platform.activeProjectId ?? "");
  useEffect(() => {
    if (platform.activeProjectId !== undefined) setSelectedProjectId(platform.activeProjectId);
  }, [platform.activeProjectId]);
  const [selectedModelId, setSelectedModelId] = useState("");
  const [workflowFilter, setWorkflowFilter] = useState("");
  const [versionFilter, setVersionFilter] = useState("");
  const [instanceIdFilter, setInstanceIdFilter] = useState("");
  const [recordCodeFilter, setRecordCodeFilter] = useState("");
  const [mode, setMode] = useState<"active" | "completed">("active");
  const [statusFilter, setStatusFilter] = useState<"ALL" | "ACTIVE" | "COMPLETED" | "CANCELED">("ALL");
  const [sortField, setSortField] = useState<string>("updated_at");
  const [sortDir, setSortDir] = useState<"ASC" | "DESC">("DESC");
  const [pageToken, setPageToken] = useState("");
  const [prevTokens, setPrevTokens] = useState<string[]>([]);
  const [nextPageToken, setNextPageToken] = useState("");

  const [resolvedProfile, setResolvedProfile] = useState<ResolvedProfile>({
    name: "Default System Profile",
    matchedScopeType: "SYSTEM_DEFAULT",
    contentMaxLine: 8,
    items: FALLBACK_COLUMNS,
  });

  const [capabilities, setCapabilities] = useState<string[]>([]);
  const [buckets, setBuckets] = useState<AggregateBucket[]>([]);
  const [asOf, setAsOf] = useState("");
  const [instances, setInstances] = useState<ProcessInstanceItem[]>([]);
  const [selectedInstanceId, setSelectedInstanceId] = useState("");
  const [selectedBpmnXml, setSelectedBpmnXml] = useState("");
  const [events, setEvents] = useState<ProcessEventItem[]>([]);
  const [queryPlan, setQueryPlan] = useState("");
  const [error, setError] = useState("");

  // Load Projects & App Models catalog from authoring-service
  useEffect(() => {
    let active = true;
    void Promise.all([
      platform.callApi<{ projects?: ProjectOption[] }>({ method: "GET", path: "/v1/authoring/projects?page_size=100" }),
      platform.callApi<{ models?: ProcessModelOption[] }>({ method: "GET", path: "/v1/authoring/process-models?page_size=100" }),
    ]).then(([projRes, modRes]) => {
      if (!active) return;
      if (projRes.ok && Array.isArray(projRes.data.projects)) setProjects(projRes.data.projects);
      if (modRes.ok && Array.isArray(modRes.data.models)) setModels(modRes.data.models);
    });
    return () => { active = false; };
  }, [platform]);

  const filteredModels = useMemo(
    () => (selectedProjectId ? models.filter((m) => m.project_id === selectedProjectId) : models),
    [models, selectedProjectId],
  );

  // Resolve effective Keyword Profile for selected Project / App Model
  useEffect(() => {
    let active = true;
    const params = new URLSearchParams();
    if (selectedProjectId) params.set("project_id", selectedProjectId);
    if (selectedModelId) params.set("process_model_id", selectedModelId);
    if (workflowFilter.trim()) params.set("workflow_type", workflowFilter.trim());
    void platform
      .callApi<{ profile?: { name?: string; content_max_line?: number; items?: KeywordColumn[] }; matched_scope_type?: string }>({
        method: "GET",
        path: `/v1/authoring/keyword-profiles/resolve?${params.toString()}`,
      })
      .then((res) => {
        if (!active || !res.ok || !res.data.profile) return;
        const items = Array.isArray(res.data.profile.items) && res.data.profile.items.length > 0
          ? [...res.data.profile.items].sort((a, b) => (a.order ?? 0) - (b.order ?? 0))
          : FALLBACK_COLUMNS;
        setResolvedProfile({
          name: res.data.profile.name || "Default System Profile",
          matchedScopeType: res.data.matched_scope_type || "SYSTEM_DEFAULT",
          contentMaxLine: res.data.profile.content_max_line || 8,
          items,
        });
      });
    return () => { active = false; };
  }, [platform, selectedProjectId, selectedModelId, workflowFilter]);

  useEffect(() => {
    if (!selectedInstanceId) {
      setSelectedBpmnXml("");
      return;
    }
    const inst = instances.find((item) => item.instance_id === selectedInstanceId);
    const matchedModel = models.find(
      (m) => (inst?.workflow_type && (m.model_key === inst.workflow_type || m.name === inst.workflow_type))
        || (selectedModelId && m.id === selectedModelId),
    );
    if (!matchedModel?.id) {
      setSelectedBpmnXml("");
      return;
    }
    let active = true;
    void platform
      .callApi<{ draft?: { bpmn_xml?: string }; model?: { bpmn_xml?: string }; bpmn_xml?: string }>({
        method: "GET",
        path: `/v1/authoring/process-models/${encodeURIComponent(matchedModel.id)}/draft`,
      })
      .then((res) => {
        if (!active || !res.ok) return;
        const xmlText = res.data.draft?.bpmn_xml ?? res.data.model?.bpmn_xml ?? res.data.bpmn_xml ?? "";
        setSelectedBpmnXml(xmlText);
      });
    return () => { active = false; };
  }, [platform, selectedInstanceId, instances, models, selectedModelId]);

  const visibleColumns = useMemo(
    () => resolvedProfile.items.filter((c) => c.visible),
    [resolvedProfile],
  );

  const buildFilters = useCallback(() => {
    const filters: Array<{ field: string; op: string; value: string }> = [];
    if (selectedProjectId.trim()) filters.push({ field: "project_id", op: "EQ", value: selectedProjectId.trim() });
    if (workflowFilter.trim()) filters.push({ field: "workflow_type", op: "EQ", value: workflowFilter.trim() });
    if (versionFilter.trim()) filters.push({ field: "workflow_version", op: "EQ", value: versionFilter.trim() });
    if (instanceIdFilter.trim()) filters.push({ field: "instance_id", op: "EQ", value: instanceIdFilter.trim() });
    if (recordCodeFilter.trim()) filters.push({ field: "record_code", op: "EQ", value: recordCodeFilter.trim() });
    if (statusFilter !== "ALL") filters.push({ field: "status", op: "EQ", value: statusFilter });
    return filters;
  }, [workflowFilter, versionFilter, instanceIdFilter, recordCodeFilter, statusFilter]);

  const runSearch = useCallback(async (searchMode: "active" | "completed", cursorToken = "") => {
    const filters = buildFilters();
    const queryBody: Record<string, unknown> = {
      page_size: 25,
      ...(filters.length > 0 ? { filters } : {}),
      ...(cursorToken ? { page_token: cursorToken } : {}),
      sort: [{ field: sortField, direction: sortDir }],
    };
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
        body: {
          group_by: "status",
          scope: searchMode === "completed" ? "COMPLETED" : "ALL",
          ...(filters.length > 0 ? { filters } : {}),
        },
      }),
      platform.callApi<{ items?: ProcessInstanceItem[]; instances?: ProcessInstanceItem[]; processes?: ProcessInstanceItem[]; next_page_token?: string; as_of?: string }>({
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
    const rawList = listRes.data.items ?? listRes.data.instances ?? listRes.data.processes ?? [];
    setInstances(rawList.map(unwrapInstance));
    setNextPageToken(listRes.data.next_page_token ?? "");
    setError("");
  }, [platform, buildFilters, sortField, sortDir]);

  useEffect(() => {
    setPageToken("");
    setPrevTokens([]);
    void runSearch(mode, "");
  }, [mode, statusFilter, workflowFilter, sortField, sortDir]); // eslint-disable-line react-hooks/exhaustive-deps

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
        query: {
          page_size: 25,
          scope: mode === "completed" ? "COMPLETED" : "ACTIVE",
          ...(filters.length > 0 ? { filters } : {}),
        },
        analyze: false,
      },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setQueryPlan(res.data.plan ?? (res.data.plan_lines ?? []).join("\n") ?? "Plan generated");
  };

  const handleResetFilters = () => {
    setSelectedProjectId("");
    setSelectedModelId("");
    setWorkflowFilter("");
    setVersionFilter("");
    setInstanceIdFilter("");
    setRecordCodeFilter("");
    setStatusFilter("ALL");
    setPageToken("");
    setPrevTokens([]);
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Projection query error" detail={error} onRetry={() => void runSearch(mode, pageToken)} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Stack direction="row" justifyContent="space-between" alignItems="center" sx={{ mb: 1.5 }} flexWrap="wrap" gap={1}>
          <Typography variant="h6">Process Operations &amp; Optimize Summary</Typography>
          <Stack direction="row" spacing={1} alignItems="center">
            <Chip
              size="small"
              color="primary"
              variant="outlined"
              label={`Key Profile: ${resolvedProfile.name} (${resolvedProfile.matchedScopeType})`}
            />
            {asOf ? <Typography variant="caption" color="text.secondary">Projection as of {asOf}</Typography> : null}
          </Stack>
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
        <Typography variant="h6" sx={{ mb: 1.5 }}>Process Instances Explorer (Model-Driven)</Typography>
        <Stack
          direction={{ xs: "column", md: "row" }}
          spacing={1.5}
          flexWrap="wrap"
          sx={{ mb: 1.5 }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              setPageToken("");
              setPrevTokens([]);
              void runSearch(mode, "");
            }
          }}
        >
          <FormControl size="small" sx={{ minWidth: 180 }}>
            <InputLabel>Project</InputLabel>
            <Select
              label="Project"
              value={selectedProjectId}
              onChange={(e) => {
                setSelectedProjectId(String(e.target.value));
                setSelectedModelId("");
                setWorkflowFilter("");
              }}
            >
              <MenuItem value="">Tất cả Projects</MenuItem>
              {projects.map((p) => (
                <MenuItem key={p.id} value={p.id}>{p.name} ({p.project_key})</MenuItem>
              ))}
            </Select>
          </FormControl>

          <FormControl size="small" sx={{ minWidth: 210 }}>
            <InputLabel>App Model</InputLabel>
            <Select
              label="App Model"
              value={selectedModelId}
              onChange={(e) => {
                const id = String(e.target.value);
                setSelectedModelId(id);
                const match = models.find((m) => m.id === id);
                setWorkflowFilter(match ? match.model_key : "");
              }}
            >
              <MenuItem value="">Tất cả App Models</MenuItem>
              {filteredModels.map((m) => (
                <MenuItem key={m.id} value={m.id}>
                  {m.name} ({m.model_key}){m.status === "ARCHIVED" ? " [Archived]" : ""}
                </MenuItem>
              ))}
            </Select>
          </FormControl>

          <TextField
            size="small"
            label="Workflow Type (hoặc lịch sử)"
            value={workflowFilter}
            onChange={(e) => {
              setWorkflowFilter(e.target.value);
              if (selectedModelId) setSelectedModelId("");
            }}
            placeholder="model_key"
          />
          <TextField size="small" label="Version" value={versionFilter} onChange={(e) => setVersionFilter(e.target.value)} sx={{ width: 120 }} />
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
          <Button size="small" variant="contained" onClick={() => { setPageToken(""); setPrevTokens([]); void runSearch(mode, ""); }}>Search</Button>
          <Button size="small" variant="outlined" onClick={handleResetFilters}>Reset</Button>
          <Button size="small" variant="outlined" onClick={() => void explainPlan()}>Explain Query Plan</Button>
        </Stack>

        {queryPlan ? <StatusPanel title="Ops Query Plan" detail={queryPlan} /> : null}

        {onOpenOperations && selectedIds.length > 0 ? (
          <Stack direction="row" spacing={1} alignItems="center" sx={{ mt: 1.5 }}>
            <Chip size="small" color="primary" label={`${selectedIds.length} instance(s) selected`} />
            <Button
              size="small"
              variant="contained"
              onClick={() => onOpenOperations({ projectId: selectedProjectId, instanceIds: selectedIds })}
            >
              Run Batch Operation
            </Button>
            <Button size="small" variant="text" onClick={() => setSelectedIds([])}>Clear</Button>
          </Stack>
        ) : null}

        <TableContainer sx={{ mt: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5 }}>
          <Table size="small">
            <TableHead>
              <TableRow>
                {onOpenOperations ? <TableCell sx={{ width: 40, fontWeight: 700 }}>Sel</TableCell> : null}
                {visibleColumns.map((col) => (
                  <TableCell
                    key={col.keyword}
                    align={col.align === "CENTER" ? "center" : col.align === "RIGHT" ? "right" : "left"}
                    sx={{ minWidth: col.width_px, fontWeight: 700, cursor: col.sortable ? "pointer" : "default" }}
                    onClick={() => {
                      if (!col.sortable) return;
                      if (sortField === col.keyword) {
                        setSortDir((d) => (d === "ASC" ? "DESC" : "ASC"));
                      } else {
                        setSortField(col.keyword);
                        setSortDir("DESC");
                      }
                    }}
                  >
                    {col.label}{col.sortable && sortField === col.keyword ? (sortDir === "ASC" ? " ▲" : " ▼") : ""}
                  </TableCell>
                ))}
                <TableCell align="right" sx={{ fontWeight: 700 }}>Thao tác</TableCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {instances.length === 0 ? (
                <TableRow>
                  <TableCell colSpan={visibleColumns.length + (onOpenOperations ? 2 : 1)} align="center" sx={{ py: 4 }}>
                    <Typography color="text.secondary">No process instances matched.</Typography>
                  </TableCell>
                </TableRow>
              ) : (
                instances.map((inst, idx) => {
                  const id = inst.instance_id ?? inst.workflow_instance_id ?? `inst-${idx}`;
                  const checked = selectedIds.includes(id);
                  return (
                    <TableRow key={id} hover>
                      {onOpenOperations ? (
                        <TableCell>
                          <input
                            type="checkbox"
                            aria-label={`Select instance ${id}`}
                            checked={checked}
                            onChange={(e) => setSelectedIds((prev) => (e.target.checked ? [...prev, id] : prev.filter((x) => x !== id)))}
                          />
                        </TableCell>
                      ) : null}
                      {visibleColumns.map((col) => {
                        const val = extractProcessCellValue(inst, col.keyword);
                        const formatted = formatCellValue(val, col.format);
                        return (
                          <TableCell
                            key={col.keyword}
                            align={col.align === "CENTER" ? "center" : col.align === "RIGHT" ? "right" : "left"}
                            sx={{
                              maxWidth: col.width_px * 1.5,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              display: "table-cell",
                            }}
                          >
                            {col.format.toUpperCase() === "BADGE" ? (
                              <Chip size="small" label={formatted} color={formatted === "COMPLETED" ? "success" : formatted === "ACTIVE" ? "primary" : "default"} variant="outlined" />
                            ) : (
                              <Box
                                sx={{
                                  display: "-webkit-box",
                                  WebkitLineClamp: resolvedProfile.contentMaxLine,
                                  WebkitBoxOrient: "vertical",
                                  overflow: "hidden",
                                }}
                              >
                                {formatted}
                              </Box>
                            )}
                          </TableCell>
                        );
                      })}
                      <TableCell align="right">
                        <Stack direction="row" spacing={0.75} justifyContent="flex-end">
                          <Button size="small" variant="outlined" onClick={() => void loadEvents(id)}>View Events</Button>
                          {onOpenOperations && String(inst.status ?? "").toUpperCase() === "ACTIVE" ? (
                            <Button
                              size="small"
                              variant="text"
                              onClick={() => onOpenOperations({
                                projectId: selectedProjectId,
                                instanceId: id,
                                workflowType: inst.workflow_type ?? "",
                                workflowVersion: inst.workflow_version ?? "1",
                              })}
                            >
                              Modify / Migrate
                            </Button>
                          ) : null}
                        </Stack>
                      </TableCell>
                    </TableRow>
                  );
                })
              )}
            </TableBody>
          </Table>
        </TableContainer>

        <Stack direction="row" spacing={1} justifyContent="flex-end" sx={{ mt: 1.5 }}>
          <Button
            size="small"
            variant="outlined"
            disabled={prevTokens.length === 0}
            onClick={() => {
              const prev = prevTokens[prevTokens.length - 1] ?? "";
              setPrevTokens((list) => list.slice(0, -1));
              setPageToken(prev);
              void runSearch(mode, prev);
            }}
          >
            Previous
          </Button>
          <Button
            size="small"
            variant="outlined"
            disabled={!nextPageToken}
            onClick={() => {
              setPrevTokens((list) => [...list, pageToken]);
              setPageToken(nextPageToken);
              void runSearch(mode, nextPageToken);
            }}
          >
            Next
          </Button>
        </Stack>
      </Paper>

      {selectedInstanceId ? (
        <Stack spacing={2}>
          <Paper variant="outlined" sx={{ p: 2.5 }}>
            <Typography variant="h6" sx={{ mb: 1 }}>Process Events for {selectedInstanceId}</Typography>
            <Stack spacing={0.75}>
              {events.length === 0 ? (
                <Typography color="text.secondary">No events recorded.</Typography>
              ) : events.map((ev, idx) => (
                <Typography key={ev.event_id ?? idx} variant="body2">
                  #{ev.sequence ?? idx} · {ev.event_type ?? "EVENT"}{ev.node_id ? ` · ${ev.node_id}` : ""} · {ev.occurred_at ?? (ev.occurred_at_epoch_ms ? new Date(ev.occurred_at_epoch_ms).toLocaleString("vi-VN") : "")}
                </Typography>
              ))}
            </Stack>
          </Paper>
          {events.some((ev) => Boolean(ev.node_id)) ? (
            <BpmnTokenViewer
              title={`Token Overlay · ${selectedInstanceId}`}
              xml={selectedBpmnXml}
              tokens={Array.from(
                events.reduce((acc, ev) => {
                  if (!ev.node_id) return acc;
                  const cur = acc.get(ev.node_id) ?? { nodeId: ev.node_id, activeCount: 0, completedCount: 0, incidentCount: 0 };
                  const kind = String(ev.event_type ?? "").toUpperCase();
                  if (kind.includes("INCIDENT") || kind.includes("FAIL")) cur.incidentCount = (cur.incidentCount ?? 0) + 1;
                  else if (kind.includes("COMPLETED") || kind.includes("ENDED")) cur.completedCount = (cur.completedCount ?? 0) + 1;
                  else cur.activeCount = (cur.activeCount ?? 0) + 1;
                  acc.set(ev.node_id, cur);
                  return acc;
                }, new Map<string, NodeTokenSummary>()).values(),
              )}
            />
          ) : null}
        </Stack>
      ) : null}
    </Stack>
  );
}
