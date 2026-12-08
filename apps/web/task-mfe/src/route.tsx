import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import useSWR, { useSWRConfig } from "swr";
import type { RemoteRouteModule, RemoteRouteProps } from "@ods/mfe-contract";
import {
  Box,
  Button,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Divider,
  ErrorPanel,
  FormControl,
  InputLabel,
  LoadingPanel,
  MenuItem,
  Page,
  Paper,
  Select,
  SimpleList,
  SlaBadge,
  Stack,
  StalenessIndicator,
  StatusPanel,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
  type SimpleListItem,
} from "@ods/shared-ui";

export interface WorkItem {
  tenant_id?: string;
  work_item_id?: string;
  id?: string;
  instance_id?: string;
  workflow_type?: string;
  workflow_version?: string;
  node_id?: string;
  task_type?: string;
  task_name?: string;
  assignee_id?: string;
  candidate_group?: string;
  form_key?: string;
  status?: string;
  decision?: string;
  due_at_epoch_ms?: number;
  sla_deadline_epoch_ms?: number;
  version?: number;
  delegation_depth?: number;
  record_code?: string;
  product_code?: string;
  application_code?: string;
  customer_code?: string;
  customer_name?: string;
  branch_code?: string;
  branch_name?: string;
  created_by?: string;
  created_at_epoch_ms?: number;
  updated_at_epoch_ms?: number;
  custom_attributes_json?: string;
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

interface WorkItemFacetsResponse {
  my_count?: number;
  total_count?: number;
  by_workflow_type?: Array<{ workflow_type: string; count: number }>;
  by_node_id?: Array<{ workflow_type: string; node_id: string; count: number }>;
  by_status?: Array<{ status: string; count: number }>;
}

const DEFAULT_TASK_COLUMNS: KeywordColumn[] = [
  { keyword: "recordCode", label: "Mã hồ sơ", format: "TEXT", width_px: 130, align: "LEFT", order: 0, visible: true, sortable: true, searchable: true },
  { keyword: "currentStep", label: "Bước xử lý", format: "TEXT", width_px: 170, align: "LEFT", order: 1, visible: true, sortable: true, searchable: true },
  { keyword: "workflowType", label: "App Model", format: "TEXT", width_px: 140, align: "LEFT", order: 2, visible: true, sortable: true, searchable: true },
  { keyword: "status", label: "Trạng thái", format: "BADGE", width_px: 120, align: "CENTER", order: 3, visible: true, sortable: true, searchable: false },
  { keyword: "assignee", label: "Người xử lý", format: "TEXT", width_px: 140, align: "LEFT", order: 4, visible: true, sortable: true, searchable: true },
  { keyword: "createdAt", label: "Thời gian tạo", format: "DATETIME", width_px: 160, align: "LEFT", order: 5, visible: true, sortable: true, searchable: false },
];

function extractTaskCellValue(item: WorkItem, keyword: string): unknown {
  const k = keyword.trim();
  switch (k.toLowerCase()) {
    case "recordcode":
    case "record_code":
      return item.record_code ?? "";
    case "processinstancekey":
    case "instance_id":
      return item.instance_id ?? "";
    case "work_item_id":
    case "id":
      return item.work_item_id ?? item.id ?? "";
    case "workflowtype":
    case "workflow_type":
      return item.workflow_type ?? "";
    case "currentstep":
    case "node_id":
    case "task_name":
      return item.task_name || item.node_id || "";
    case "status":
      return item.status ?? "";
    case "assignee":
    case "assignee_id":
      return item.assignee_id || (item.candidate_group ? `Group: ${item.candidate_group}` : "");
    case "startedby":
    case "createdby":
    case "created_by":
      return item.created_by ?? "";
    case "createdat":
    case "created_at":
      return item.created_at_epoch_ms ?? "";
    case "updatedat":
    case "updated_at":
      return item.updated_at_epoch_ms ?? "";
    case "customercode":
    case "customer_code":
      return item.customer_code ?? "";
    case "customername":
    case "customer_name":
      return item.customer_name ?? "";
    case "branchcode":
    case "branch_code":
      return item.branch_code ?? "";
    case "branchname":
    case "branch_name":
      return item.branch_name ?? "";
    default: {
      if (!item.custom_attributes_json) return "";
      try {
        const attrs = JSON.parse(item.custom_attributes_json) as Record<string, unknown>;
        return attrs[k] ?? "";
      } catch {
        return "";
      }
    }
  }
}

function formatTaskCellValue(value: unknown, format: string): string {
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

interface WorkItemResponse { work_item: WorkItem }
interface PublishedFormVersion { id: string; schema_json: string; ui_schema_json?: string }
interface PublishedFormResponse { form: { form_key: string; name: string }; published_version: PublishedFormVersion }
type FormOutputValue = string | number | boolean | FormOutputValue[];
type WorklistSort = "due_soon" | "task_name" | "status";
interface TaskFormField {
  type: "string" | "integer" | "boolean" | "array";
  title?: string;
  description?: string;
  enum?: Array<string | number | boolean>;
  items?: { type?: "string" | "integer" | "boolean" };
  minLength?: number;
  maxLength?: number;
  minimum?: number;
  maximum?: number;
  minItems?: number;
  maxItems?: number;
}
interface TaskFormSchema { type: "object"; properties: Record<string, TaskFormField>; required?: string[]; additionalProperties?: boolean }
interface TaskFormUiSchema { order?: string[]; fields?: Record<string, { widget?: "default" | "textarea"; width?: "full" | "half"; placeholder?: string; help_text?: string }> }

interface WorkItemPage {
  work_items?: WorkItem[];
  next_page_token?: string;
  total_count?: number;
}

interface CommandResponse {
  command_id?: string;
  work_item_version?: number;
}

interface BulkClaimResponse {
  operation_id: string;
  status: string;
  duplicate?: boolean;
  receipts?: Array<{ work_item_id: string; status: string; error_code?: string; retryable?: boolean }>;
}

interface BulkClaimIntent {
  body: { mode: "PARTIAL"; action: "CLAIM"; items: Array<{ work_item_id: string; expected_version: number }> };
  commandId: string;
  idempotencyKey: string;
}

type CommandKind = "claim" | "unclaim" | "complete" | "delegate";

interface CommandIntent {
  kind: CommandKind;
  taskId: string;
  path: string;
  body: Record<string, unknown>;
  commandId: string;
  idempotencyKey: string;
}

interface ActionFailure {
  title: string;
  detail: string;
  retryable: boolean;
}

interface ReconciliationNotice {
  title: string;
  detail: string;
  pending: boolean;
}

interface WorkItemHistoryEntry {
  source: string;
  audit_id: string;
  actor_id: string;
  action: string;
  occurred_at_epoch_ms: number;
  engine_sequence?: number;
}

interface WorkItemHistoryPage {
  entries?: WorkItemHistoryEntry[];
  next_page_token?: string;
  engine_watermark?: number;
}

export function TaskWorklist({ platform }: RemoteRouteProps) {
  const { mutate: mutateCache } = useSWRConfig();
  const [realtimeStatus, setRealtimeStatus] = useState<"connecting" | "connected" | "reconnecting" | "forbidden">("connecting");
  const lastRealtimeEventID = useRef("");
  const [activeTab, setActiveTab] = useState<"personal" | "group">(() => {
    if (typeof window === "undefined") return "personal";
    const tab = new URLSearchParams(window.location.search).get("tab")?.trim().toLowerCase();
    return tab === "management" || tab === "group" ? "group" : "personal";
  });
  const [isManagementMode, setIsManagementMode] = useState<boolean>(() => {
    if (typeof window === "undefined") return false;
    return new URLSearchParams(window.location.search).get("tab")?.trim().toLowerCase() === "management";
  });
  useEffect(() => {
    const syncTab = () => {
      const tab = new URLSearchParams(window.location.search).get("tab")?.trim().toLowerCase();
      if (tab === "management") {
        setActiveTab("group");
        setIsManagementMode(true);
        setPageToken("");
        setPreviousPageTokens([]);
      } else if (tab === "group") {
        setActiveTab("group");
        setIsManagementMode(false);
        setPageToken("");
        setPreviousPageTokens([]);
      } else {
        setActiveTab("personal");
        setIsManagementMode(false);
        setPageToken("");
        setPreviousPageTokens([]);
      }
    };
    window.addEventListener("popstate", syncTab);
    return () => window.removeEventListener("popstate", syncTab);
  }, []);
  const [selectedProjectId, setSelectedProjectId] = useState(platform.activeProjectId ?? "");
  useEffect(() => {
    if (platform.activeProjectId !== undefined) setSelectedProjectId(platform.activeProjectId);
  }, [platform.activeProjectId]);
  const [selectedModelId, setSelectedModelId] = useState("");
  const [selectedWorkflowType, setSelectedWorkflowType] = useState("");
  const [selectedNodeId, setSelectedNodeId] = useState("");
  const [viewMode, setViewMode] = useState<"table" | "list">("table");
  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<string>("ALL");
  const [worklistSort, setWorklistSort] = useState<string>("sla_deadline");
  const [sortDir, setSortDir] = useState<"asc" | "desc">("asc");
  const [pageToken, setPageToken] = useState("");
  const [previousPageTokens, setPreviousPageTokens] = useState<string[]>([]);
  const [selectedTask, setSelectedTask] = useState<WorkItem | null>(null);
  const [bulkSelection, setBulkSelection] = useState<{ scope: string; ids: string[] }>({ scope: "", ids: [] });
  const [bulkIntent, setBulkIntent] = useState<BulkClaimIntent | null>(null);
  const [bulkResult, setBulkResult] = useState<BulkClaimResponse | null>(null);
  const [bulkError, setBulkError] = useState<ActionFailure | null>(null);
  const bulkBusy = useRef(false);
  const [historyPage, setHistoryPage] = useState<{ taskId: string; token: string; previous: string[] } | null>(null);
  const [formOutputs, setFormOutputs] = useState<Record<string, FormOutputValue>>({});

  // Dialog states for Actions
  const [actionType, setActionType] = useState<"complete" | "delegate" | null>(null);
  const [decision, setDecision] = useState("APPROVED");
  const [delegateTarget, setDelegateTarget] = useState("");
  const [delegateType, setDelegateType] = useState<"user" | "group">("user");
  const [delegateUsers, setDelegateUsers] = useState<Array<{ id: string; username?: string }>>([]);
  const [delegateQueues, setDelegateQueues] = useState<Array<{ group_id: string }>>([]);
  useEffect(() => {
    if (actionType !== "delegate") return;
    let active = true;
    void Promise.all([
      platform.callApi<{ users?: Array<{ id?: string; user_id?: string; username?: string }> }>({ method: "GET", path: "/v1/access/users?limit=50" }),
      platform.callApi<{ groups?: Array<{ group_id?: string }> }>({ method: "GET", path: "/v1/access/queues" }),
    ]).then(([uRes, qRes]) => {
      if (!active) return;
      if (uRes.ok && Array.isArray(uRes.data.users)) {
        setDelegateUsers(uRes.data.users.map((u) => ({ id: String(u.id ?? u.user_id ?? ""), ...(u.username ? { username: u.username } : {}) })).filter((u) => u.id));
      }
      if (qRes.ok && Array.isArray(qRes.data.groups)) {
        setDelegateQueues(qRes.data.groups.map((g) => ({ group_id: String(g.group_id ?? "") })).filter((g) => g.group_id));
      }
    });
    return () => { active = false; };
  }, [actionType, platform]);
  const [actionError, setActionError] = useState<ActionFailure | null>(null);
  const [commandIntent, setCommandIntent] = useState<CommandIntent | null>(null);
  const [reconciliation, setReconciliation] = useState<ReconciliationNotice | null>(null);
  const [lastReconciledAt, setLastReconciledAt] = useState<Date>();
  const [isSubmitting, setIsSubmitting] = useState(false);
  const selectedTaskId = selectedTask?.work_item_id || selectedTask?.id;
  const detailTaskId = actionType === null ? selectedTaskId : undefined;
  const currentHistoryPage = historyPage?.taskId === detailTaskId ? historyPage : null;
  const historyPageToken = currentHistoryPage?.token ?? "";
  const workItemScope = activeTab === "personal" ? "mine" : "group";
  const selectionScope = `${workItemScope}:${pageToken}`;
  const selectedBulkIDs = bulkSelection.scope === selectionScope ? bulkSelection.ids : [];

  const projectsQuery = useSWR("task-mfe:projects", async () => {
    const res = await platform.callApi<{ projects?: ProjectOption[] }>({ method: "GET", path: "/v1/authoring/projects?page_size=100" });
    return res.ok && Array.isArray(res.data.projects) ? res.data.projects : [];
  });
  const modelsQuery = useSWR("task-mfe:models", async () => {
    const res = await platform.callApi<{ models?: ProcessModelOption[] }>({ method: "GET", path: "/v1/authoring/process-models?page_size=100" });
    return res.ok && Array.isArray(res.data.models) ? res.data.models : [];
  });
  const facetsQuery = useSWR("task-mfe:facets", async () => {
    const res = await platform.callApi<WorkItemFacetsResponse>({ method: "GET", path: "/v1/work-items/facets" });
    return res.ok ? res.data : {};
  });
  const profileQuery = useSWR(
    `task-mfe:keyword-profile:${selectedProjectId}:${selectedModelId}:${selectedWorkflowType}`,
    async () => {
      const params = new URLSearchParams();
      if (selectedProjectId) params.set("project_id", selectedProjectId);
      if (selectedModelId) params.set("process_model_id", selectedModelId);
      if (selectedWorkflowType) params.set("workflow_type", selectedWorkflowType);
      const res = await platform.callApi<{ profile?: { name?: string; content_max_line?: number; items?: KeywordColumn[] }; matched_scope_type?: string }>({
        method: "GET",
        path: `/v1/authoring/keyword-profiles/resolve?${params.toString()}`,
      });
      if (!res.ok || !res.data.profile) return null;
      return {
        name: res.data.profile.name || "Default System Profile",
        matchedScopeType: res.data.matched_scope_type || "SYSTEM_DEFAULT",
        contentMaxLine: res.data.profile.content_max_line || 8,
        items: Array.isArray(res.data.profile.items) && res.data.profile.items.length > 0
          ? [...res.data.profile.items].sort((a, b) => (a.order ?? 0) - (b.order ?? 0))
          : DEFAULT_TASK_COLUMNS,
      };
    },
  );

  const projects = projectsQuery.data ?? [];
  const allModels = modelsQuery.data ?? [];
  const filteredModels = useMemo(
    () => (selectedProjectId ? allModels.filter((m) => m.project_id === selectedProjectId) : allModels),
    [allModels, selectedProjectId],
  );
  const facets = facetsQuery.data ?? {};
  const availableNodes = useMemo(
    () =>
      (facets.by_node_id ?? []).filter((n) => !selectedWorkflowType || n.workflow_type === selectedWorkflowType),
    [facets.by_node_id, selectedWorkflowType],
  );
  const resolvedProfile = profileQuery.data ?? {
    name: "Default System Profile",
    matchedScopeType: "SYSTEM_DEFAULT",
    contentMaxLine: 8,
    items: DEFAULT_TASK_COLUMNS,
  };
  const visibleColumns = useMemo(
    () => resolvedProfile.items.filter((c) => c.visible),
    [resolvedProfile],
  );
  const searchableKeywords = useMemo(
    () => resolvedProfile.items.filter((c) => c.searchable).map((c) => c.keyword),
    [resolvedProfile],
  );

  const worklistQueryString = useMemo(() => {
    const params = new URLSearchParams({
      page_size: "50",
      scope: workItemScope,
      sort_by: worklistSort,
      sort_dir: sortDir,
    });
    if (pageToken) params.set("page_token", pageToken);
    if (selectedProjectId) params.set("project_id", selectedProjectId);
    if (selectedWorkflowType) params.set("workflow_type", selectedWorkflowType);
    if (selectedNodeId) params.set("node_id", selectedNodeId);
    if (statusFilter !== "ALL") params.set("status", statusFilter);
    if (searchQuery.trim()) {
      params.set("keyword", searchQuery.trim());
      if (searchableKeywords.length > 0) params.set("keyword_fields", searchableKeywords.join(","));
    }
    return params.toString();
  }, [workItemScope, worklistSort, sortDir, pageToken, selectedWorkflowType, selectedNodeId, statusFilter, searchQuery, searchableKeywords]);

  const query = useSWR<WorkItemPage>(`task-mfe:worklist:${worklistQueryString}`, async () => {
    const result = await platform.callApi<WorkItemPage>({
      method: "GET",
      path: `/v1/work-items?${worklistQueryString}`,
    });
    if (!result.ok) throw new TaskApiError(result.problem.title, result.problem.code, result.problem.retryable);
    setLastReconciledAt(new Date());
    return result.data;
  }, { shouldRetryOnError: false, revalidateOnFocus: true });

  useEffect(() => {
    const controller = new AbortController();
    const revalidateTaskViews = () => {
      void mutateCache(
        (key) => typeof key === "string" && (
          key.startsWith("task-mfe:worklist:") || key.startsWith("task-mfe:detail:") || key.startsWith("task-mfe:history:")
        ),
        undefined,
        { revalidate: true },
      );
    };
    const wait = (milliseconds: number) => new Promise<void>((resolve) => {
      let settled = false;
      const finish = () => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timeout);
        controller.signal.removeEventListener("abort", finish);
        resolve();
      };
      const timeout = window.setTimeout(finish, milliseconds);
      controller.signal.addEventListener("abort", finish, { once: true });
    });
    const redirectToLogin = () => {
      const returnTo = encodeURIComponent(window.location.href);
      window.location.assign(`/auth/oidc/login?return_to=${returnTo}`);
    };
    const run = async () => {
      let retryMs = 500;
      while (!controller.signal.aborted) {
        try {
          const sessionResponse = await fetch("/auth/session", {
            credentials: "include", cache: "no-store", headers: { Accept: "application/json" }, signal: controller.signal,
          });
          if (sessionResponse.status === 401) { redirectToLogin(); return; }
          if (!sessionResponse.ok) throw new Error(`Session lookup failed (${sessionResponse.status})`);
          const session = await sessionResponse.json() as { tenant_id?: unknown };
          if (typeof session.tenant_id !== "string" || !session.tenant_id) throw new Error("Session tenant is missing");
          const headers = new Headers({
            Accept: "text/event-stream", "X-BPMP-Tenant-ID": session.tenant_id, "X-Correlation-ID": crypto.randomUUID(),
          });
          if (lastRealtimeEventID.current) headers.set("Last-Event-ID", lastRealtimeEventID.current);
          const response = await fetch("/realtime/v1/events?names=work-item.changed", {
            method: "GET", headers, credentials: "include", cache: "no-store", signal: controller.signal,
          });
          if (response.status === 401) {
            // A rejected realtime proof does not mean the browser session ended.
            // Re-check the cookie session before starting a new OIDC transaction;
            // otherwise a healthy SSO session is sent to active_session_exists.
            const sessionCheck = await fetch("/auth/session", {
              credentials: "include", cache: "no-store", headers: { Accept: "application/json" }, signal: controller.signal,
            });
            if (sessionCheck.status === 401) { redirectToLogin(); return; }
            if (!sessionCheck.ok) throw new Error(`Session revalidation failed (${sessionCheck.status})`);
            throw new Error("Realtime authentication was rejected while the browser session remains active");
          }
          if (response.status === 403) { setRealtimeStatus("forbidden"); return; }
          if (!response.ok || !response.body) throw new Error(`Realtime stream failed (${response.status})`);
          setRealtimeStatus("connected");
          retryMs = 500;
          const reader = response.body.getReader();
          const decoder = new TextDecoder();
          let buffer = "";
          while (!controller.signal.aborted) {
            const chunk = await reader.read();
            if (chunk.done) break;
            buffer += decoder.decode(chunk.value, { stream: true });
            let boundary = buffer.indexOf("\n\n");
            while (boundary >= 0) {
              const frame = buffer.slice(0, boundary);
              buffer = buffer.slice(boundary + 2);
              let eventName = "message";
              for (const line of frame.split(/\r?\n/)) {
                if (line.startsWith("id:")) lastRealtimeEventID.current = line.slice(3).trimStart();
                else if (line.startsWith("event:")) eventName = line.slice(6).trimStart();
              }
              if (eventName === "work-item.changed") revalidateTaskViews();
              else if (eventName === "resync-required") {
                lastRealtimeEventID.current = "";
                revalidateTaskViews();
              }
              boundary = buffer.indexOf("\n\n");
            }
          }
          if (!controller.signal.aborted) setRealtimeStatus("reconnecting");
        } catch (error) {
          if (controller.signal.aborted) return;
          platform.reportError(error, { remote: "task-mfe", phase: "realtime" });
          setRealtimeStatus("reconnecting");
        }
        await wait(retryMs);
        retryMs = Math.min(retryMs * 2, 15_000);
      }
    };
    void run();
    return () => controller.abort();
  }, [mutateCache, platform]);

  const detailQuery = useSWR<WorkItemResponse>(selectedTaskId ? `task-mfe:detail:${selectedTaskId}` : null, async () => {
    if (!selectedTaskId) throw new Error("No work item selected");
    const result = await platform.callApi<WorkItemResponse>({ method: "GET", path: `/v1/work-items/${encodeURIComponent(selectedTaskId)}` });
    if (!result.ok) throw new TaskApiError(result.problem.title, result.problem.code, result.problem.retryable);
    return result.data;
  }, { shouldRetryOnError: false });
  const activeTask = detailQuery.data?.work_item ?? selectedTask;
  const linkedCaseId = detailTaskId ? (activeTask?.instance_id || selectedTask?.instance_id || "") : "";
  const linkedCaseQuery = useSWR<Record<string, unknown> | null>(
    linkedCaseId ? `task-mfe:case:${linkedCaseId}` : null,
    async () => {
      const result = await platform.callApi<Record<string, unknown>>({
        method: "GET",
        path: `/v1/customer-cases/${encodeURIComponent(linkedCaseId)}`,
      });
      return result.ok ? result.data : null;
    },
    { shouldRetryOnError: false },
  );
  const linkedDocsQuery = useSWR<Array<{ id?: string; file_name?: string; name?: string; status?: string }>>(
    linkedCaseId ? `task-mfe:docs:${linkedCaseId}` : null,
    async () => {
      const result = await platform.callApi<{ documents?: Array<{ id?: string; file_name?: string; name?: string; status?: string }>; items?: Array<{ id?: string; file_name?: string; name?: string; status?: string }> }>({
        method: "GET",
        path: `/v1/documents?case_id=${encodeURIComponent(linkedCaseId)}`,
      });
      if (!result.ok) return [];
      return result.data.documents ?? result.data.items ?? [];
    },
    { shouldRetryOnError: false },
  );
  const formKey = actionType === "complete" ? activeTask?.form_key : undefined;
  const formQuery = useSWR<PublishedFormResponse>(formKey ? `task-mfe:published-form:${formKey}` : null, async () => {
    if (!formKey) throw new Error("No published form is linked to this task");
    const result = await platform.callApi<PublishedFormResponse>({ method: "GET", path: `/v1/authoring/published-forms/${encodeURIComponent(formKey)}` });
    if (!result.ok) throw new TaskApiError(result.problem.title, result.problem.code, result.problem.retryable);
    return result.data;
  }, { shouldRetryOnError: false });

  useEffect(() => { setFormOutputs({}); }, [selectedTaskId, formQuery.data?.published_version.id]);

  const historyQuery = useSWR<WorkItemHistoryPage>(
    detailTaskId ? `task-mfe:history:${detailTaskId}:${historyPageToken}` : null,
    async () => {
      if (!detailTaskId) return { entries: [] };
      const pageTokenQuery = historyPageToken ? `&page_token=${encodeURIComponent(historyPageToken)}` : "";
      const result = await platform.callApi<WorkItemHistoryPage>({
        method: "GET",
        path: `/v1/work-items/${encodeURIComponent(detailTaskId)}/history?page_size=50${pageTokenQuery}`,
      });
      if (!result.ok) throw new TaskApiError(result.problem.title, result.problem.code, result.problem.retryable);
      return result.data;
    },
    { shouldRetryOnError: false }
  );

  const executeCommand = async (intent: CommandIntent) => {
    setIsSubmitting(true);
    setActionError(null);
    setReconciliation(null);
    try {
      const res = await platform.callApi<CommandResponse>({
        method: "POST",
        path: intent.path,
        commandId: intent.commandId,
        idempotencyKey: intent.idempotencyKey,
        body: intent.body,
      });
      if (!res.ok) {
        const isConflict = res.problem.status === 409;
        setActionError({
          title: res.problem.title || `${intent.kind} failed`,
          detail: isConflict
            ? "The task changed before this command was committed. The worklist has been reconciled; review the latest version before trying again."
            : `Code: ${res.problem.code}; request: ${res.requestId}`,
          retryable: !isConflict && res.problem.retryable,
        });
        if (isConflict) {
          setCommandIntent(null);
          await query.mutate();
        }
        return;
      }
      const refreshed = await query.mutate();
      const refreshedItem = refreshed?.work_items?.find((item) => (item.work_item_id || item.id) === intent.taskId);
      const committedVersion = res.data.work_item_version;
      const converged = refreshedItem === undefined
        || committedVersion === undefined
        || (refreshedItem.version ?? 0) >= committedVersion;
      setReconciliation({
        title: converged ? "Command accepted and reconciled" : "Command accepted; projection is synchronizing",
        detail: `Command ${res.data.command_id || intent.idempotencyKey} was accepted.${converged ? " The worklist reflects the committed version." : " Reconcile again if the update remains pending."}`,
        pending: !converged,
      });
      setCommandIntent(null);
      setActionType(null);
      setSelectedTask(null);
    } catch (error) {
      platform.reportError(error, { remote: "task-mfe", phase: `${intent.kind}-command` });
      setActionError({
        title: "Command transport failed",
        detail: "No receipt was returned. Retrying is safe because the command identity and payload are preserved.",
        retryable: true,
      });
    } finally {
      setIsSubmitting(false);
    }
  };

  const executeBulkClaim = async (intent: BulkClaimIntent) => {
    if (bulkBusy.current || isSubmitting) return;
    bulkBusy.current = true;
    setIsSubmitting(true);
    setBulkError(null);
    try {
      const response = await platform.callApi<BulkClaimResponse>({
        method: "POST", path: "/v1/work-items/bulk", body: intent.body,
        commandId: intent.commandId, idempotencyKey: intent.idempotencyKey,
      });
      if (!response.ok) {
        const retryable = response.problem.status !== 409 && response.problem.retryable;
        setBulkError({
          title: response.problem.title || "Bulk claim failed",
          detail: `Code: ${response.problem.code}; request: ${response.requestId}`,
          retryable,
        });
        if (!retryable) setBulkIntent(null);
        return;
      }
      setBulkResult(response.data);
      setBulkSelection({ scope: selectionScope, ids: [] });
      if (!response.data.receipts?.some((receipt) => receipt.retryable)) setBulkIntent(null);
      try {
        await query.mutate();
      } catch (error) {
        platform.reportError(error, { remote: "task-mfe", phase: "bulk-claim-reconcile" });
        setBulkError({ title: "Worklist refresh failed", detail: "The bulk receipt was saved. Reconcile the worklist to see the latest projection.", retryable: false });
      }
    } catch (error) {
      platform.reportError(error, { remote: "task-mfe", phase: "bulk-claim" });
      setBulkError({ title: "Bulk claim transport failed", detail: "No receipt was returned. Retry uses the same operation ID and payload.", retryable: true });
    } finally {
      bulkBusy.current = false;
      setIsSubmitting(false);
    }
  };

  const beginBulkClaim = (items: WorkItem[]) => {
    if (bulkBusy.current || isSubmitting || bulkIntent || items.length === 0 || items.length > 20) return;
    const mutations = items.map((item) => ({
      work_item_id: item.work_item_id || item.id || "",
      expected_version: item.version ?? 0,
    }));
    if (mutations.some((item) => !item.work_item_id || !Number.isSafeInteger(item.expected_version) || item.expected_version < 1)) return;
    const intent: BulkClaimIntent = {
      body: { mode: "PARTIAL", action: "CLAIM", items: mutations },
      commandId: `task-bulk-command-${crypto.randomUUID()}`,
      idempotencyKey: `task-bulk-intent-${crypto.randomUUID()}`,
    };
    setBulkIntent(intent);
    setBulkResult(null);
    void executeBulkClaim(intent);
  };

  const beginCommand = (kind: CommandKind, task: WorkItem, body: Record<string, unknown>) => {
    if (isSubmitting) return;
    const taskId = task.work_item_id || task.id;
    if (!taskId) return;
    const intent: CommandIntent = {
      kind,
      taskId,
      path: `/v1/work-items/${taskId}/${kind}`,
      body,
      commandId: `task-command-${crypto.randomUUID()}`,
      idempotencyKey: `task-intent-${crypto.randomUUID()}`,
    };
    setCommandIntent(intent);
    void executeCommand(intent);
  };

  const handleClaim = (task: WorkItem) => {
    beginCommand("claim", task, { expected_version: task.version ?? 1 });
  };

  const openAction = (task: WorkItem, action: "complete" | "delegate") => {
    setSelectedTask(task);
    setActionType(action);
    setCommandIntent(null);
    setActionError(null);
  };

  const handleUnclaim = (task: WorkItem) => {
    if (!task.candidate_group) {
      setActionError({
        title: "Cannot unclaim task",
        detail: "The authoritative work-item projection does not include a candidate group.",
        retryable: false,
      });
      return;
    }
    beginCommand("unclaim", task, {
      expected_version: task.version ?? 1,
      candidate_group: task.candidate_group,
    });
  };

  const handleCompleteSubmit = () => {
    if (!activeTask) return;
    if (detailQuery.isLoading || detailQuery.error) return;
    if (commandIntent?.kind === "complete") {
      void executeCommand(commandIntent);
      return;
    }
    const publishedForm = formQuery.data?.published_version;
    if (activeTask.form_key && (!publishedForm || !isValidTaskForm(publishedForm, formOutputs))) return;
    beginCommand("complete", activeTask, {
      decision,
      expected_version: activeTask.version ?? 1,
      ...(publishedForm ? { form_version_id: publishedForm.id, outputs: formOutputs } : {}),
    });
  };

  const handleDelegateSubmit = () => {
    if (!activeTask || !delegateTarget.trim() || detailQuery.isLoading || detailQuery.error) return;
    if (commandIntent?.kind === "delegate") {
      void executeCommand(commandIntent);
      return;
    }
    const body = delegateType === "user"
      ? { expected_version: activeTask.version ?? 1, assignee_id: delegateTarget.trim() }
      : { expected_version: activeTask.version ?? 1, candidate_group: delegateTarget.trim() };
    beginCommand("delegate", activeTask, body);
  };

  if (query.isLoading) {
    return <Page title="Task Worklist"><LoadingPanel label="Loading work items..." /></Page>;
  }

  if (query.error) {
    const error = query.error instanceof TaskApiError ? query.error : new TaskApiError("Task query failed", "unknown", false);
    const retry = error.retryable ? { onRetry: () => { void query.mutate(); } } : {};
    return (
      <Page title="Task Worklist">
        <ErrorPanel title={error.message} detail={`Code: ${error.code}`} {...retry} />
      </Page>
    );
  }

  const allItems = query.data?.work_items ?? [];
  const totalCount = query.data?.total_count ?? allItems.length;
  const sortedItems = allItems;

  const listItems: SimpleListItem[] = sortedItems.map((item, index) => {
    const id = item.work_item_id || item.id || `unknown-${index}`;
    const deadline = item.sla_deadline_epoch_ms ?? item.due_at_epoch_ms;
    const primary = item.task_name || item.node_id || "Unnamed task";
    const secondary = `${item.workflow_type || "Workflow"} • Status: ${item.status || "UNKNOWN"} • Assignee: ${item.assignee_id || "Unassigned (Group: " + (item.candidate_group || "None") + ")"}`;

    let actionButton: ReactNode = null;
    if (activeTab === "group" && !item.assignee_id) {
      actionButton = (
        <Stack direction="row" spacing={1}>
          <Button size="small" variant="outlined" aria-pressed={selectedBulkIDs.includes(id)} disabled={isSubmitting || !Number.isSafeInteger(item.version) || (item.version ?? 0) < 1 || (!selectedBulkIDs.includes(id) && selectedBulkIDs.length >= 20)} onClick={() => {
            setBulkSelection({
              scope: selectionScope,
              ids: selectedBulkIDs.includes(id) ? selectedBulkIDs.filter((selected) => selected !== id) : [...selectedBulkIDs, id],
            });
          }}>{selectedBulkIDs.includes(id) ? "Selected" : "Select"}</Button>
          <Button size="small" variant="contained" onClick={() => void handleClaim(item)} disabled={isSubmitting}>
            Claim
          </Button>
        </Stack>
      );
    } else if (activeTab === "personal" && item.assignee_id) {
      actionButton = (
        <Stack direction="row" spacing={1}>
          {item.candidate_group && (
            <Button size="small" variant="outlined" onClick={() => void handleUnclaim(item)} disabled={isSubmitting}>
              Unclaim
            </Button>
          )}
          <Button size="small" variant="contained" onClick={() => openAction(item, "complete")}>
            Complete
          </Button>
        </Stack>
      );
    }

    return {
      id,
      primary,
      secondary,
      onClick: () => setSelectedTask(item),
      action: (
        <Stack direction="row" spacing={1} alignItems="center">
          <SlaBadge deadlineEpochMs={deadline} />
          {actionButton}
        </Stack>
      ),
    };
  });

  return (
    <Page title={isManagementMode ? "Task Management · Queue & SLA" : "Task Worklist"}>
      <Stack spacing={2}>
        <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap">
          <Chip size="small" color={realtimeStatus === "connected" ? "success" : realtimeStatus === "forbidden" ? "error" : "default"}
            label={realtimeStatus === "connected" ? "Realtime connected" : realtimeStatus === "forbidden" ? "Realtime unavailable: task.read required" : "Realtime reconnecting"} />
          {isManagementMode ? (
            <Chip size="small" color="primary" label="Task Management · Queue View" />
          ) : null}
        </Stack>
        <StalenessIndicator
          {...(lastReconciledAt ? { lastSyncedAt: lastReconciledAt } : {})}
          onRefresh={() => { void query.mutate(); }}
          isRefreshing={query.isValidating}
        />

        {actionError && actionType === null && (
          <ErrorPanel
            title={actionError.title}
            detail={actionError.detail}
            {...(actionError.retryable && commandIntent
              ? { onRetry: () => { void executeCommand(commandIntent); } }
              : {})}
          />
        )}

        {reconciliation && (
          <StatusPanel
            title={reconciliation.title}
            detail={reconciliation.detail}
            pending={reconciliation.pending}
          />
        )}

        {bulkError && <ErrorPanel title={bulkError.title} detail={bulkError.detail} {...(bulkError.retryable && bulkIntent ? { onRetry: () => { void executeBulkClaim(bulkIntent); } } : {})} />}
        {bulkResult && <Box role="status" aria-live="polite">
          <StatusPanel title={`Bulk claim: ${bulkResult.status}`} detail={`Operation ${bulkResult.operation_id}; each item has its own receipt.`} pending={bulkResult.receipts?.some((receipt) => receipt.retryable) ?? false} />
          {bulkResult.receipts?.map((receipt) => <Typography key={receipt.work_item_id} variant="body2">
            {receipt.work_item_id}: {receipt.status}{receipt.error_code ? ` (${receipt.error_code})` : ""}
          </Typography>)}
          {bulkIntent && bulkResult.receipts?.some((receipt) => receipt.retryable) && <Button onClick={() => { void executeBulkClaim(bulkIntent); }} disabled={isSubmitting}>Retry unresolved items</Button>}
        </Box>}

        <Paper variant="outlined" sx={{ p: { xs: 1.5, md: 2 }, borderColor: "#e2e7e3", borderRadius: 2 }}>
          <Stack spacing={1.5}>
            <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5} alignItems={{ sm: "center" }} justifyContent="space-between" flexWrap="wrap">
              <Stack direction="row" spacing={1} role="tablist" flexWrap="wrap">
                <Button
                  role="tab"
                  aria-selected={activeTab === "personal"}
                  variant={activeTab === "personal" ? "contained" : "outlined"}
                  onClick={() => { setActiveTab("personal"); setPageToken(""); setPreviousPageTokens([]); }}
                >
                  Personal Tasks{typeof facets.my_count === "number" ? ` (${facets.my_count})` : ""}
                </Button>
                <Button
                  role="tab"
                  aria-selected={activeTab === "group"}
                  variant={activeTab === "group" ? "contained" : "outlined"}
                  onClick={() => { setActiveTab("group"); setPageToken(""); setPreviousPageTokens([]); }}
                >
                  Group Tasks
                </Button>
              </Stack>

              <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap">
                <Chip
                  size="small"
                  color="primary"
                  variant="outlined"
                  label={`Key Profile: ${resolvedProfile.name} (${resolvedProfile.matchedScopeType})`}
                />
                <Button size="small" variant={viewMode === "table" ? "contained" : "outlined"} onClick={() => setViewMode("table")}>Table</Button>
                <Button size="small" variant={viewMode === "list" ? "contained" : "outlined"} onClick={() => setViewMode("list")}>List</Button>
              </Stack>
            </Stack>

            {/* Model-Driven Hierarchy Filter: Project -> App Model -> Step -> Status -> Keyword Search */}
            <Stack direction={{ xs: "column", md: "row" }} spacing={1.25} flexWrap="wrap">
              <FormControl size="small" sx={{ minWidth: 165 }}>
                <InputLabel>Project</InputLabel>
                <Select
                  label="Project"
                  value={selectedProjectId}
                  onChange={(e) => {
                    setSelectedProjectId(String(e.target.value));
                    setSelectedModelId("");
                    setSelectedWorkflowType("");
                    setSelectedNodeId("");
                    setPageToken("");
                    setPreviousPageTokens([]);
                  }}
                >
                  <MenuItem value="">Tất cả Projects</MenuItem>
                  {projects.map((p) => (
                    <MenuItem key={p.id} value={p.id}>{p.name} ({p.project_key})</MenuItem>
                  ))}
                </Select>
              </FormControl>

              <FormControl size="small" sx={{ minWidth: 195 }}>
                <InputLabel>App Model</InputLabel>
                <Select
                  label="App Model"
                  value={selectedModelId}
                  onChange={(e) => {
                    const id = String(e.target.value);
                    setSelectedModelId(id);
                    const match = allModels.find((m) => m.id === id);
                    setSelectedWorkflowType(match ? match.model_key : "");
                    setSelectedNodeId("");
                    setPageToken("");
                    setPreviousPageTokens([]);
                  }}
                >
                  <MenuItem value="">Tất cả App Models</MenuItem>
                  {filteredModels.map((m) => {
                    const wfCount = facets.by_workflow_type?.find((f) => f.workflow_type === m.model_key)?.count;
                    return (
                      <MenuItem key={m.id} value={m.id}>
                        {m.name} ({m.model_key}){typeof wfCount === "number" ? ` [${wfCount}]` : ""}
                      </MenuItem>
                    );
                  })}
                </Select>
              </FormControl>

              <FormControl size="small" sx={{ minWidth: 160 }}>
                <InputLabel>Bước (Step)</InputLabel>
                <Select
                  label="Bước (Step)"
                  value={selectedNodeId}
                  onChange={(e) => {
                    setSelectedNodeId(String(e.target.value));
                    setPageToken("");
                    setPreviousPageTokens([]);
                  }}
                >
                  <MenuItem value="">Tất cả bước</MenuItem>
                  {availableNodes.map((n) => (
                    <MenuItem key={`${n.workflow_type}:${n.node_id}`} value={n.node_id}>
                      {n.node_id} ({n.count})
                    </MenuItem>
                  ))}
                </Select>
              </FormControl>

              <TextField
                size="small"
                placeholder="Tìm kiếm server-side theo Keyword Profile..."
                value={searchQuery}
                onChange={(e) => {
                  setSearchQuery(e.target.value);
                  setPageToken("");
                  setPreviousPageTokens([]);
                }}
                sx={{ minWidth: 220, flex: 1 }}
              />

              <FormControl size="small" sx={{ minWidth: 135 }}>
                <InputLabel>Status</InputLabel>
                <Select
                  value={statusFilter}
                  label="Status"
                  onChange={(e) => {
                    setStatusFilter(String(e.target.value));
                    setPageToken("");
                    setPreviousPageTokens([]);
                  }}
                >
                  <MenuItem value="ALL">All</MenuItem>
                  <MenuItem value="ACTIVE">Active</MenuItem>
                  <MenuItem value="COMPLETION_REQUESTED">Completion Requested</MenuItem>
                  <MenuItem value="COMPLETED">Completed</MenuItem>
                </Select>
              </FormControl>

              <FormControl size="small" sx={{ minWidth: 150 }}>
                <InputLabel>Sort by</InputLabel>
                <Select
                  value={worklistSort}
                  label="Sort by"
                  onChange={(e) => {
                    setWorklistSort(String(e.target.value));
                    setPageToken("");
                    setPreviousPageTokens([]);
                  }}
                >
                  <MenuItem value="sla_deadline">Due soon (SLA)</MenuItem>
                  <MenuItem value="updated_at">Updated at</MenuItem>
                  <MenuItem value="created_at">Created at</MenuItem>
                  <MenuItem value="node_id">Task name</MenuItem>
                  <MenuItem value="status">Status</MenuItem>
                  {visibleColumns
                    .filter((c) => c.sortable && !["sla_deadline", "updated_at", "created_at", "node_id", "status"].includes(c.keyword))
                    .map((c) => (
                      <MenuItem key={c.keyword} value={c.keyword}>{c.label}</MenuItem>
                    ))}
                </Select>
              </FormControl>
            </Stack>
          </Stack>
        </Paper>

        <Paper variant="outlined" sx={{ p: { xs: 1.25, md: 1.75 }, borderColor: "#e2e7e3", borderRadius: 2 }}>
          <Stack direction={{ xs: "column", sm: "row" }} justifyContent="space-between" alignItems={{ xs: "flex-start", sm: "center" }} sx={{ px: 0.5, pb: 1.5, gap: 0.5 }}>
            <Box>
              <Typography variant="subtitle2" sx={{ fontWeight: 750 }}>{activeTab === "personal" ? "Assigned to me" : "Available to my groups"}</Typography>
              <Typography variant="caption" color="text.secondary">Showing {sortedItems.length} of {totalCount} work items (server-side query)</Typography>
            </Box>
            <Chip size="small" variant="outlined" label={query.isValidating ? "Synchronizing" : "Projection-backed"} sx={{ color: query.isValidating ? "#8a5b00" : "primary.dark", borderColor: query.isValidating ? "#f1d28a" : "#b9dfca", bgcolor: query.isValidating ? "#fff8e6" : "#eff9f3" }} />
          </Stack>
          {viewMode === "table" ? (
            <TableContainer sx={{ border: "1px solid #e2e7e3", borderRadius: 1.5 }}>
              <Table size="small">
                <TableHead>
                  <TableRow>
                    {visibleColumns.map((col) => (
                      <TableCell
                        key={col.keyword}
                        align={col.align === "CENTER" ? "center" : col.align === "RIGHT" ? "right" : "left"}
                        sx={{ minWidth: col.width_px, fontWeight: 700, cursor: col.sortable ? "pointer" : "default" }}
                        onClick={() => {
                          if (!col.sortable) return;
                          if (worklistSort === col.keyword) {
                            setSortDir((d) => (d === "asc" ? "desc" : "asc"));
                          } else {
                            setWorklistSort(col.keyword);
                            setSortDir("desc");
                          }
                          setPageToken("");
                          setPreviousPageTokens([]);
                        }}
                      >
                        {col.label}{col.sortable && worklistSort === col.keyword ? (sortDir === "asc" ? " ▲" : " ▼") : ""}
                      </TableCell>
                    ))}
                    <TableCell align="center" sx={{ fontWeight: 700 }}>SLA</TableCell>
                    <TableCell align="right" sx={{ fontWeight: 700 }}>Thao tác</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {sortedItems.length === 0 ? (
                    <TableRow>
                      <TableCell colSpan={visibleColumns.length + 2} align="center" sx={{ py: 4 }}>
                        <Typography color="text.secondary">
                          {activeTab === "personal" ? "No assigned personal tasks" : "No pending group tasks"}
                        </Typography>
                      </TableCell>
                    </TableRow>
                  ) : (
                    sortedItems.map((item, idx) => {
                      const id = item.work_item_id || item.id || `task-${idx}`;
                      const deadline = item.sla_deadline_epoch_ms ?? item.due_at_epoch_ms;
                      return (
                        <TableRow key={id} hover onClick={() => setSelectedTask(item)} sx={{ cursor: "pointer" }}>
                          {visibleColumns.map((col) => {
                            const val = extractTaskCellValue(item, col.keyword);
                            const formatted = formatTaskCellValue(val, col.format);
                            return (
                              <TableCell key={col.keyword} align={col.align === "CENTER" ? "center" : col.align === "RIGHT" ? "right" : "left"}>
                                {col.format.toUpperCase() === "BADGE" ? (
                                  <Chip size="small" label={formatted} variant="outlined" color={formatted === "ACTIVE" ? "primary" : formatted === "COMPLETED" ? "success" : "default"} />
                                ) : (
                                  <Box sx={{ display: "-webkit-box", WebkitLineClamp: resolvedProfile.contentMaxLine, WebkitBoxOrient: "vertical", overflow: "hidden" }}>
                                    {formatted}
                                  </Box>
                                )}
                              </TableCell>
                            );
                          })}
                          <TableCell align="center"><SlaBadge deadlineEpochMs={deadline} /></TableCell>
                          <TableCell align="right" onClick={(e) => e.stopPropagation()}>
                            {activeTab === "group" && !item.assignee_id ? (
                              <Stack direction="row" spacing={0.75} justifyContent="flex-end">
                                <Button size="small" variant="outlined" disabled={isSubmitting || !Number.isSafeInteger(item.version) || (item.version ?? 0) < 1 || (!selectedBulkIDs.includes(id) && selectedBulkIDs.length >= 20)} onClick={() => {
                                  setBulkSelection({
                                    scope: selectionScope,
                                    ids: selectedBulkIDs.includes(id) ? selectedBulkIDs.filter((s) => s !== id) : [...selectedBulkIDs, id],
                                  });
                                }}>{selectedBulkIDs.includes(id) ? "Selected" : "Select"}</Button>
                                <Button size="small" variant="contained" onClick={() => void handleClaim(item)} disabled={isSubmitting}>Claim</Button>
                              </Stack>
                            ) : activeTab === "personal" && item.assignee_id ? (
                              <Stack direction="row" spacing={0.75} justifyContent="flex-end">
                                {item.candidate_group ? <Button size="small" variant="outlined" onClick={() => void handleUnclaim(item)} disabled={isSubmitting}>Unclaim</Button> : null}
                                <Button size="small" variant="contained" onClick={() => openAction(item, "complete")}>Complete</Button>
                              </Stack>
                            ) : null}
                          </TableCell>
                        </TableRow>
                      );
                    })
                  )}
                </TableBody>
              </Table>
            </TableContainer>
          ) : (
            <SimpleList
              items={listItems}
              emptyLabel={activeTab === "personal" ? "No assigned personal tasks" : "No pending group tasks"}
            />
          )}
          {activeTab === "group" && selectedBulkIDs.length > 0 && <Stack direction="row" spacing={1} alignItems="center" sx={{ mt: 2 }}>
            <Typography variant="body2">{selectedBulkIDs.length} selected on this page (maximum 20)</Typography>
            <Button variant="contained" disabled={isSubmitting || bulkIntent !== null || query.isValidating} onClick={() => beginBulkClaim(allItems.filter((item) => selectedBulkIDs.includes(item.work_item_id || item.id || "") && !item.assignee_id))}>Claim selected</Button>
            <Button onClick={() => setBulkSelection({ scope: selectionScope, ids: [] })}>Clear selection</Button>
          </Stack>}
          <Stack direction="row" spacing={1} justifyContent="flex-end" sx={{ mt: 2 }}>
            <Button
              size="small"
              variant="outlined"
              disabled={previousPageTokens.length === 0 || query.isValidating}
              onClick={() => {
                const tokens = [...previousPageTokens];
                setPageToken(tokens.pop() ?? "");
                setPreviousPageTokens(tokens);
              }}
            >
              Previous page
            </Button>
            <Button
              size="small"
              variant="outlined"
              disabled={!query.data?.next_page_token || query.isValidating}
              onClick={() => {
                const next = query.data?.next_page_token;
                if (!next) return;
                setPreviousPageTokens((tokens) => [...tokens, pageToken]);
                setPageToken(next);
              }}
            >
              Next page
            </Button>
          </Stack>
        </Paper>
      </Stack>

      {/* Task Details & History Modal */}
      {selectedTask && actionType === null && (
        <Dialog open onClose={() => setSelectedTask(null)} maxWidth="md" fullWidth>
          <DialogTitle>
            <Stack direction="row" justifyContent="space-between" alignItems="center">
              <Typography variant="h6">{activeTask?.task_name || activeTask?.node_id || selectedTask.task_name || selectedTask.node_id}</Typography>
              <SlaBadge deadlineEpochMs={activeTask?.sla_deadline_epoch_ms || activeTask?.due_at_epoch_ms} />
            </Stack>
          </DialogTitle>
          <DialogContent dividers>
            <Stack spacing={2}>
              {detailQuery.isLoading ? <LoadingPanel label="Loading current task details..." /> : null}
              {detailQuery.error ? <ErrorPanel title="Current task details unavailable" detail={detailQuery.error instanceof TaskApiError ? `Code: ${detailQuery.error.code}` : "The detail query failed."} onRetry={() => { void detailQuery.mutate(); }} /> : null}
              <Box>
                <Typography variant="subtitle2" color="text.secondary">Work Item ID</Typography>
                <Typography variant="body2">{activeTask?.work_item_id || activeTask?.id || selectedTask.work_item_id || selectedTask.id}</Typography>
              </Box>
              <Stack direction="row" spacing={4}>
                <Box>
                  <Typography variant="subtitle2" color="text.secondary">Workflow</Typography>
                  <Typography variant="body2">{activeTask?.workflow_type || selectedTask.workflow_type} (v{activeTask?.workflow_version || selectedTask.workflow_version})</Typography>
                </Box>
                <Box>
                  <Typography variant="subtitle2" color="text.secondary">Status</Typography>
                  <Chip label={activeTask?.status || selectedTask.status || "UNKNOWN"} size="small" />
                </Box>
                <Box>
                  <Typography variant="subtitle2" color="text.secondary">Version</Typography>
                  <Typography variant="body2">{activeTask?.version ?? selectedTask.version ?? 1}</Typography>
                </Box>
              </Stack>
              <Stack direction="row" spacing={4}>
                <Box>
                  <Typography variant="subtitle2" color="text.secondary">Assignee</Typography>
                  <Typography variant="body2">{activeTask?.assignee_id || "None"}</Typography>
                </Box>
                <Box>
                  <Typography variant="subtitle2" color="text.secondary">Candidate Group</Typography>
                  <Typography variant="body2">{activeTask?.candidate_group || "None"}</Typography>
                </Box>
              </Stack>

              {linkedCaseId ? (
                <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#fafcfa" }}>
                  <Stack direction="row" spacing={1} alignItems="center" justifyContent="space-between" flexWrap="wrap">
                    <Box>
                      <Typography variant="subtitle2" fontWeight={700}>Linked Case &amp; Documents</Typography>
                      <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
                        Case / Instance: {linkedCaseId}
                        {linkedCaseQuery.data && typeof linkedCaseQuery.data.orchestration_status === "string"
                          ? ` · ${linkedCaseQuery.data.orchestration_status}`
                          : ""}
                      </Typography>
                    </Box>
                    <Stack direction="row" spacing={1}>
                      <Button
                        size="small"
                        variant="outlined"
                        onClick={() => platform.navigate(`/cases?caseId=${encodeURIComponent(linkedCaseId)}`)}
                      >
                        Open Case
                      </Button>
                      <Button
                        size="small"
                        variant="outlined"
                        onClick={() => platform.navigate(`/monitoring?instanceId=${encodeURIComponent(linkedCaseId)}`)}
                      >
                        View Process Map
                      </Button>
                    </Stack>
                  </Stack>
                  {(linkedDocsQuery.data?.length ?? 0) > 0 ? (
                    <Stack direction="row" spacing={0.75} sx={{ mt: 1, flexWrap: "wrap", rowGap: 0.75 }}>
                      {(linkedDocsQuery.data ?? []).map((doc, idx) => (
                        <Chip
                          key={doc.id ?? idx}
                          size="small"
                          variant="outlined"
                          label={doc.file_name || doc.name || doc.id || `Document ${idx + 1}`}
                        />
                      ))}
                    </Stack>
                  ) : null}
                </Paper>
              ) : null}

              <Divider sx={{ my: 1 }} />
              <Typography variant="subtitle1" fontWeight={700}>Task History</Typography>
              {historyQuery.isLoading ? (
                <LoadingPanel label="Loading task history..." />
              ) : historyQuery.error ? (
                <ErrorPanel
                  title="Task history unavailable"
                  detail={historyQuery.error instanceof TaskApiError ? `Code: ${historyQuery.error.code}` : "The history query failed."}
                  onRetry={() => { void historyQuery.mutate(); }}
                />
              ) : (historyQuery.data?.entries ?? []).length === 0 ? (
                <Typography variant="body2" color="text.secondary">No task history entries on this page</Typography>
              ) : (
                <Stack spacing={1}>
                  {historyQuery.data?.entries?.map((entry, index) => (
                    <Box key={`${entry.source}:${entry.audit_id || entry.engine_sequence || index}`} sx={{ p: 1, bgcolor: "background.default", borderRadius: 1 }}>
                      <Typography variant="body2" fontWeight={600}>
                        {entry.action} by {entry.actor_id || "system"}
                      </Typography>
                      <Typography variant="caption" color="text.secondary">
                        {entry.source} • {new Date(entry.occurred_at_epoch_ms).toLocaleString()}
                        {entry.source === "ENGINE" ? ` • Engine event ${entry.engine_sequence}` : ""}
                      </Typography>
                    </Box>
                  ))}
                </Stack>
              )}
              {!historyQuery.error && !historyQuery.isLoading && (currentHistoryPage?.previous.length || historyQuery.data?.next_page_token) ? (
                <Stack direction="row" spacing={1}>
                  <Button disabled={!currentHistoryPage?.previous.length} onClick={() => {
                    if (!detailTaskId || !currentHistoryPage?.previous.length) return;
                    setHistoryPage({ taskId: detailTaskId, token: currentHistoryPage.previous.at(-1) ?? "", previous: currentHistoryPage.previous.slice(0, -1) });
                  }}>Previous history page</Button>
                  <Button disabled={!historyQuery.data?.next_page_token} onClick={() => {
                    if (!detailTaskId || !historyQuery.data?.next_page_token) return;
                    setHistoryPage({ taskId: detailTaskId, token: historyQuery.data.next_page_token, previous: [...(currentHistoryPage?.previous ?? []), historyPageToken] });
                  }}>Next history page</Button>
                </Stack>
              ) : null}
            </Stack>
          </DialogContent>
          <DialogActions>
            {(activeTask ?? selectedTask).assignee_id ? (
              <>
                <Button onClick={() => openAction(activeTask ?? selectedTask, "delegate")} disabled={detailQuery.isLoading || Boolean(detailQuery.error)}>Delegate</Button>
                <Button variant="contained" onClick={() => openAction(activeTask ?? selectedTask, "complete")} disabled={detailQuery.isLoading || Boolean(detailQuery.error)}>Complete</Button>
              </>
            ) : (
              <Button variant="contained" onClick={() => void handleClaim(activeTask ?? selectedTask)}>Claim</Button>
            )}
            <Button onClick={() => setSelectedTask(null)}>Close</Button>
          </DialogActions>
        </Dialog>
      )}

      {/* Complete Dialog */}
      {selectedTask && actionType === "complete" && (
        <Dialog open onClose={() => { if (!isSubmitting) setActionType(null); }} maxWidth="xs" fullWidth>
          <DialogTitle>Complete Task</DialogTitle>
          <DialogContent>
            <Stack spacing={2} sx={{ mt: 1 }}>
              {actionError && (
                <ErrorPanel
                  title={actionError.title}
                  detail={actionError.detail}
                  {...(actionError.retryable && commandIntent
                    ? { onRetry: () => { void executeCommand(commandIntent); } }
                    : {})}
                />
              )}
              <Typography variant="body2">
                Decide on: <strong>{selectedTask.task_name || selectedTask.node_id}</strong>
              </Typography>
              {formKey ? (
                <Box>
                  <Typography variant="subtitle2" sx={{ mb: 1 }}>Task form · {formQuery.data?.form.name || formKey}</Typography>
                  {formQuery.isLoading ? <LoadingPanel label="Loading published form..." /> : null}
                  {formQuery.error ? <ErrorPanel title="Published task form unavailable" detail={formQuery.error instanceof TaskApiError ? `Code: ${formQuery.error.code}` : "The form query failed."} onRetry={() => { void formQuery.mutate(); }} /> : null}
                  {formQuery.data ? <TaskFormFields
                    version={formQuery.data.published_version}
                    values={formOutputs}
                    onChange={setFormOutputs}
                  /> : null}
                </Box>
              ) : null}
              <FormControl fullWidth size="small">
                <InputLabel>Decision</InputLabel>
                <Select
                  value={decision}
                  label="Decision"
                  onChange={(e) => {
                    setDecision(e.target.value);
                    setCommandIntent(null);
                    setActionError(null);
                  }}
                >
                  <MenuItem value="APPROVED">APPROVED</MenuItem>
                  <MenuItem value="REJECTED">REJECTED</MenuItem>
                  <MenuItem value="CHANGES_REQUESTED">CHANGES_REQUESTED</MenuItem>
                </Select>
              </FormControl>
            </Stack>
          </DialogContent>
          <DialogActions>
            <Button onClick={() => { setActionType(null); setCommandIntent(null); setActionError(null); }} disabled={isSubmitting}>Cancel</Button>
            <Button variant="contained" onClick={() => void handleCompleteSubmit()} disabled={isSubmitting || detailQuery.isLoading || Boolean(detailQuery.error) || Boolean(formKey && (formQuery.isLoading || !formQuery.data || !isValidTaskForm(formQuery.data.published_version, formOutputs)))}>
              Submit Decision
            </Button>
          </DialogActions>
        </Dialog>
      )}

      {/* Delegate Dialog */}
      {selectedTask && actionType === "delegate" && (
        <Dialog open onClose={() => { if (!isSubmitting) setActionType(null); }} maxWidth="xs" fullWidth>
          <DialogTitle>Delegate Task</DialogTitle>
          <DialogContent>
            <Stack spacing={2} sx={{ mt: 1 }}>
              {actionError && (
                <ErrorPanel
                  title={actionError.title}
                  detail={actionError.detail}
                  {...(actionError.retryable && commandIntent
                    ? { onRetry: () => { void executeCommand(commandIntent); } }
                    : {})}
                />
              )}
              <FormControl fullWidth size="small">
                <InputLabel>Delegate To</InputLabel>
                <Select
                  value={delegateType}
                  label="Delegate To"
                  onChange={(e) => {
                    setDelegateType(e.target.value as "user" | "group");
                    setCommandIntent(null);
                    setActionError(null);
                  }}
                >
                  <MenuItem value="user">User (Assignee)</MenuItem>
                  <MenuItem value="group">Candidate Group</MenuItem>
                </Select>
              </FormControl>
              {delegateType === "user" && delegateUsers.length > 0 ? (
                <FormControl size="small" fullWidth>
                  <InputLabel id="delegate-user-select-label">Select User</InputLabel>
                  <Select
                    labelId="delegate-user-select-label"
                    label="Select User"
                    value={delegateUsers.some((u) => u.id === delegateTarget) ? delegateTarget : ""}
                    onChange={(e) => {
                      setDelegateTarget(String(e.target.value));
                      setCommandIntent(null);
                      setActionError(null);
                    }}
                  >
                    {delegateUsers.map((u) => (
                      <MenuItem key={u.id} value={u.id}>{u.username ? `${u.username} (${u.id})` : u.id}</MenuItem>
                    ))}
                  </Select>
                </FormControl>
              ) : null}
              {delegateType === "group" && delegateQueues.length > 0 ? (
                <FormControl size="small" fullWidth>
                  <InputLabel id="delegate-group-select-label">Select Queue</InputLabel>
                  <Select
                    labelId="delegate-group-select-label"
                    label="Select Queue"
                    value={delegateQueues.some((g) => g.group_id === delegateTarget) ? delegateTarget : ""}
                    onChange={(e) => {
                      setDelegateTarget(String(e.target.value));
                      setCommandIntent(null);
                      setActionError(null);
                    }}
                  >
                    {delegateQueues.map((g) => (
                      <MenuItem key={g.group_id} value={g.group_id}>{g.group_id}</MenuItem>
                    ))}
                  </Select>
                </FormControl>
              ) : null}
              <TextField
                size="small"
                label={delegateType === "user" ? "Target Assignee ID" : "Target Group Name"}
                placeholder={delegateType === "user" ? "e.g. officer-2" : "e.g. credit-team"}
                value={delegateTarget}
                onChange={(e) => {
                  setDelegateTarget(e.target.value);
                  setCommandIntent(null);
                  setActionError(null);
                }}
                fullWidth
              />
            </Stack>
          </DialogContent>
          <DialogActions>
            <Button onClick={() => { setActionType(null); setCommandIntent(null); setActionError(null); }} disabled={isSubmitting}>Cancel</Button>
            <Button
              variant="contained"
              onClick={() => void handleDelegateSubmit()}
              disabled={isSubmitting || detailQuery.isLoading || Boolean(detailQuery.error) || !delegateTarget.trim()}
            >
              Delegate
            </Button>
          </DialogActions>
        </Dialog>
      )}
    </Page>
  );
}

class TaskApiError extends Error {
  constructor(message: string, readonly code: string, readonly retryable: boolean) {
    super(message);
    this.name = "TaskApiError";
  }
}

function TaskFormFields({
  version,
  values,
  onChange,
}: {
  version: PublishedFormVersion;
  values: Record<string, FormOutputValue>;
  onChange: (values: Record<string, FormOutputValue>) => void;
}) {
  const parsed = parseTaskForm(version);
  if (!parsed) return <ErrorPanel title="Published form cannot be rendered" detail="The published schema or UI schema is invalid or contains an unsupported field type." />;
  const names = [...new Set([...(parsed.ui.order ?? []), ...Object.keys(parsed.schema.properties).filter((name) => !(parsed.ui.order ?? []).includes(name))])];
  return (
    <Stack spacing={1.5}>
      {names.map((name) => {
        const field = parsed.schema.properties[name];
        if (!field) return null;
        const uiField = parsed.ui.fields?.[name] ?? {};
        const required = parsed.schema.required?.includes(name) ?? false;
        const label = `${field.title || name}${required ? " *" : ""}`;
        const value = values[name];
        const help = uiField.help_text || field.description;
        if (field.type === "boolean") {
          return <Box component="label" key={name} sx={{ display: "flex", alignItems: "center", gap: 1, py: 0.5 }}>
            <input type="checkbox" checked={Boolean(value)} onChange={(event) => onChange({ ...values, [name]: event.target.checked })} />
            <Typography variant="body2">{label}</Typography>
            {help ? <Typography variant="caption" color="text.secondary">{help}</Typography> : null}
          </Box>;
        }
        if (field.enum?.length) {
          return <FormControl key={name} fullWidth size="small" required={required}>
            <InputLabel>{label}</InputLabel>
            <Select value={value === undefined ? "" : String(value)} label={label} onChange={(event) => {
              const selected = field.enum?.find((option) => String(option) === event.target.value);
              if (selected !== undefined) onChange({ ...values, [name]: selected });
              else { const next = { ...values }; delete next[name]; onChange(next); }
            }}>
              <MenuItem value=""><em>Select…</em></MenuItem>
              {field.enum.map((option) => <MenuItem key={String(option)} value={String(option)}>{String(option)}</MenuItem>)}
            </Select>
            {help ? <Typography variant="caption" color="text.secondary" sx={{ mt: 0.5 }}>{help}</Typography> : null}
          </FormControl>;
        }
        const isArray = field.type === "array";
        const inputValue = isArray
          ? (Array.isArray(value) ? value.join(", ") : "")
          : value === undefined ? "" : String(value);
        return <TextField
          key={name}
          fullWidth
          size="small"
          required={required}
          label={label}
          helperText={help}
          placeholder={uiField.placeholder}
          multiline={field.type === "string" && uiField.widget === "textarea"}
          minRows={field.type === "string" && uiField.widget === "textarea" ? 3 : undefined}
          type={field.type === "integer" ? "number" : "text"}
          value={inputValue}
          inputProps={{
            min: field.minimum,
            max: field.maximum,
            minLength: field.minLength,
            maxLength: field.maxLength,
            step: field.type === "integer" ? 1 : undefined,
          }}
          onChange={(event) => {
            const raw = event.target.value;
            if (raw === "") {
              const next = { ...values };
              delete next[name];
              onChange(next);
            } else if (isArray) {
              const tokens = raw.split(",").map((token) => token.trim()).filter(Boolean);
              const items = tokens.map((token) => field.items?.type === "integer" ? Number(token) : field.items?.type === "boolean" ? token.toLowerCase() === "true" : token);
              onChange({ ...values, [name]: items });
            } else {
              onChange({ ...values, [name]: field.type === "integer" ? Number(raw) : raw });
            }
          }}
        />;
      })}
    </Stack>
  );
}

function parseTaskForm(version: PublishedFormVersion): { schema: TaskFormSchema; ui: TaskFormUiSchema } | null {
  try {
    const schema = JSON.parse(version.schema_json) as TaskFormSchema;
    const ui = JSON.parse(version.ui_schema_json || "{}") as TaskFormUiSchema;
    if (!schema || schema.type !== "object" || !schema.properties || typeof schema.properties !== "object" || Array.isArray(schema.properties) || !ui || typeof ui !== "object" || Array.isArray(ui)) return null;
    if (Object.keys(ui).some((key) => key !== "order" && key !== "fields")) return null;
    if (schema.required && (!Array.isArray(schema.required) || schema.required.some((name) => typeof name !== "string" || !schema.properties[name]))) return null;
    if (ui.order && (!Array.isArray(ui.order) || ui.order.some((name) => typeof name !== "string" || !schema.properties[name]) || new Set(ui.order).size !== ui.order.length)) return null;
    if (ui.fields && (typeof ui.fields !== "object" || Array.isArray(ui.fields))) return null;
    for (const [name, field] of Object.entries(schema.properties)) {
      if (!field || !["string", "integer", "boolean", "array"].includes(field.type)) return null;
      if (field.type === "array" && !["string", "integer", "boolean"].includes(field.items?.type ?? "")) return null;
      if (field.enum && (!Array.isArray(field.enum) || field.enum.some((option) => !["string", "number", "boolean"].includes(typeof option)))) return null;
      const uiField = ui.fields?.[name];
      if (uiField && (Object.keys(uiField).some((key) => !["widget", "width", "placeholder", "help_text"].includes(key))
        || (uiField.widget !== undefined && !["default", "textarea"].includes(uiField.widget))
        || (uiField.widget === "textarea" && (field.type !== "string" || field.enum?.length))
        || (uiField.width !== undefined && !["full", "half"].includes(uiField.width)))) return null;
    }
    if (Object.keys(ui.fields ?? {}).some((name) => !schema.properties[name])) return null;
    return { schema, ui };
  } catch {
    return null;
  }
}

function isValidTaskForm(version: PublishedFormVersion, values: Record<string, FormOutputValue>): boolean {
  const parsed = parseTaskForm(version);
  if (!parsed || parsed.schema.additionalProperties !== false) return false;
  const propertyNames = Object.keys(parsed.schema.properties);
  if (Object.keys(values).some((name) => !propertyNames.includes(name))) return false;
  if ((parsed.schema.required ?? []).some((name) => values[name] === undefined || values[name] === "")) return false;
  return Object.entries(values).every(([name, value]) => {
    const field = parsed.schema.properties[name];
    if (!field) return false;
    if (field.type === "string") return typeof value === "string" && value.length >= (field.minLength ?? 0) && value.length <= (field.maxLength ?? Number.MAX_SAFE_INTEGER) && (!field.enum || field.enum.includes(value));
    if (field.type === "integer") return typeof value === "number" && Number.isSafeInteger(value) && value >= (field.minimum ?? Number.MIN_SAFE_INTEGER) && value <= (field.maximum ?? Number.MAX_SAFE_INTEGER) && (!field.enum || field.enum.includes(value));
    if (field.type === "boolean") return typeof value === "boolean" && (!field.enum || field.enum.includes(value));
    return Array.isArray(value) && value.length >= (field.minItems ?? 0) && value.length <= (field.maxItems ?? 256) && value.every((item) => field.items?.type === "string" ? typeof item === "string" : field.items?.type === "integer" ? typeof item === "number" && Number.isSafeInteger(item) : typeof item === "boolean");
  });
}

export const contractVersion = "1.0";
export const route = {
  path: "/tasks",
  title: "Tasks",
  Component: TaskWorklist,
};

const moduleContract: RemoteRouteModule = { contractVersion, route };
export default moduleContract;
