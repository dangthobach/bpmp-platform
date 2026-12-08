import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { readCaseIntakeLaunchContext, type RemoteRouteModule, type RemoteRouteProps } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, FormControl, InputLabel, MenuItem, Page, Paper, Select, Stack, TextField, Typography } from "@ods/shared-ui";
import { BuiltinIntakeWorkspace } from "./BuiltinIntakeWorkspace";
import { ServiceIntakeCatalog, type IntakeOffering } from "./ServiceIntakeCatalog";

interface CaseRecord {
  id: string;
  project_id?: string;
  customer_ref: string;
  workflow_type: string;
  workflow_version: string;
  intake_payload?: Record<string, unknown>;
  business_status: string;
  orchestration_status: string;
  workflow_instance_id?: string;
  version: number;
  created_at: string;
  updated_at: string;
}
interface SearchPage { cases: CaseRecord[]; next_created_at?: string; next_id?: string }
interface SearchCursor { at: string; id: string }
interface CaseView { case: CaseRecord; start_status: string; start_attempts: number; published_version: number; engine_sequence: number; as_of: string }
interface TimelineEntry { event_id: string; aggregate_version: number; event_type: string; occurred_at: string; published_at?: string }
interface TimelinePage { entries: TimelineEntry[] }
interface ProcessEvent { event_id: string; sequence: number; event_type: string; occurred_at: string }
interface ProcessEventPage { events: ProcessEvent[]; next_after_sequence?: number }
interface OfferingVersionSummary {
  id: string;
  version_number: number;
  workflow_type: string;
  workflow_version: string;
  intake_form_key?: string;
  sla_policy_ref?: string;
}
interface OfferingSummary {
  id: string;
  code: string;
  name: string;
  status: string;
  active_version?: OfferingVersionSummary;
}
interface CreateResponse { case: CaseRecord; duplicate: boolean }
interface CreateIntent { body: { customer_ref: string; workflow_type: string; workflow_version: string; offering_version_id?: string }; key: string; commandId: string }

function isSanctionsQuery(): boolean {
  if (typeof window === "undefined") return false;
  return new URLSearchParams(window.location.search).get("view")?.trim().toLowerCase() === "sanctions";
}

function isSanctionsCase(item: CaseRecord): boolean {
  const haystack = [
    item.workflow_type,
    item.business_status,
    item.customer_ref,
    item.intake_payload ? JSON.stringify(item.intake_payload) : "",
  ]
    .join(" ")
    .toLowerCase();
  return /sanction|che_tai|che-tai|chế tài|aml|kyc|compliance|watchlist|pep|embargo/.test(haystack);
}

function CaseWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [sanctionsMode, setSanctionsMode] = useState<boolean>(isSanctionsQuery);
  const [sanctionsOnly, setSanctionsOnly] = useState<boolean>(true);
  const [activeView, setActiveView] = useState<"intake" | "builtin" | "cases">(() =>
    typeof window !== "undefined" && (window.location.pathname === "/" || window.location.pathname.startsWith("/intake"))
      ? "intake"
      : "cases",
  );
  const [selectedBuiltinOffering, setSelectedBuiltinOffering] = useState<IntakeOffering | null>(null);
  const [customerRef, setCustomerRef] = useState("");
  const [filter, setFilter] = useState("");
  const [offerings, setOfferings] = useState<OfferingSummary[]>([]);
  const [selectedOfferingVersionId, setSelectedOfferingVersionId] = useState("");
  const [workflowType, setWorkflowType] = useState("approval");
  const [workflowVersion, setWorkflowVersion] = useState("1");
  const [cursor, setCursor] = useState<SearchCursor | null>(null);
  const [previousCursors, setPreviousCursors] = useState<Array<SearchCursor | null>>([]);
  const [list, setList] = useState<CaseRecord[]>([]);
  const [next, setNext] = useState<{ at: string; id: string } | null>(null);
  const [listLoading, setListLoading] = useState(false);
  const listRequestID = useRef(0);
  const detailRequestID = useRef(0);
  const processPageRequestID = useRef(0);
  const activeDetailID = useRef("");
  const [selectedID, setSelectedID] = useState("");
  const [view, setView] = useState<CaseView | null>(null);
  const [timeline, setTimeline] = useState<TimelineEntry[]>([]);
  const [processEvents, setProcessEvents] = useState<ProcessEvent[]>([]);
  const [nextProcessSequence, setNextProcessSequence] = useState<number | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [intent, setIntent] = useState<CreateIntent | null>(null);

  const refreshList = useCallback(async () => {
    const requestID = ++listRequestID.current;
    setListLoading(true);
    const params = new URLSearchParams({ limit: "25" });
    if (filter) params.set("customer_ref", filter);
    if (platform.activeProjectId) params.set("project_id", platform.activeProjectId);
    if (cursor) { params.set("before_created_at", cursor.at); params.set("before_id", cursor.id); }
    const result = await platform.callApi<SearchPage>({ method: "GET", path: `/v1/customer-cases?${params}` });
    if (requestID !== listRequestID.current) return;
    setListLoading(false);
    if (!result.ok) { setError(result.problem.title); return; }
    setList(result.data.cases ?? []);
    setNext(result.data.next_created_at && result.data.next_id ? { at: result.data.next_created_at, id: result.data.next_id } : null);
    setError("");
  }, [platform, platform.activeProjectId, filter, cursor]);

  const goToNextPage = () => {
    if (listLoading || !next) return;
    setPreviousCursors((current) => [...current, cursor]);
    setCursor(next);
  };

  const goToPreviousPage = () => {
    if (listLoading || previousCursors.length === 0) return;
    const priorCursor = previousCursors[previousCursors.length - 1];
    if (priorCursor === undefined) return;
    setPreviousCursors((current) => current.slice(0, -1));
    setCursor(priorCursor);
  };

  const refreshDetail = useCallback(async (id: string) => {
    const requestID = ++detailRequestID.current;
    processPageRequestID.current += 1;
    const [detail, events, process] = await Promise.all([
      platform.callApi<CaseView>({ method: "GET", path: `/v1/customer-cases/${encodeURIComponent(id)}` }),
      platform.callApi<TimelinePage>({ method: "GET", path: `/v1/customer-cases/${encodeURIComponent(id)}/timeline` }),
      platform.callApi<ProcessEventPage>({ method: "GET", path: `/v1/customer-cases/${encodeURIComponent(id)}/process-events?after_sequence=0&limit=50` }),
    ]);
    if (requestID !== detailRequestID.current) return;
    if (!detail.ok) { setError(detail.problem.title); return; }
    setView(detail.data);
    if (events.ok) setTimeline(events.data.entries ?? []);
    else setError(events.problem.title);
    if (process.ok) {
      setProcessEvents(process.data.events ?? []);
      setNextProcessSequence(process.data.next_after_sequence ?? null);
    }
    else setError(process.problem.title);
  }, [platform]);

  const selectCase = (id: string) => {
    if (activeDetailID.current === id) return;
    activeDetailID.current = id;
    detailRequestID.current += 1;
    processPageRequestID.current += 1;
    setSelectedID(id);
    setView(null);
    setTimeline([]);
    setProcessEvents([]);
    setNextProcessSequence(null);
    setError("");
  };

  const loadMoreProcessEvents = useCallback(async (id: string, afterSequence: number) => {
    const requestID = ++processPageRequestID.current;
    const result = await platform.callApi<ProcessEventPage>({ method: "GET", path: `/v1/customer-cases/${encodeURIComponent(id)}/process-events?after_sequence=${afterSequence}&limit=50` });
    if (requestID !== processPageRequestID.current || activeDetailID.current !== id) return;
    if (!result.ok) { setError(result.problem.title); return; }
    setProcessEvents((current) => [...current, ...(result.data.events ?? [])]);
    setNextProcessSequence(result.data.next_after_sequence ?? null);
  }, [platform]);

  useEffect(() => {
    const syncView = () => {
      const nextSanctions = isSanctionsQuery();
      setSanctionsMode(nextSanctions);
      if (window.location.pathname === "/" || window.location.pathname.startsWith("/intake")) {
        setActiveView("intake");
        return;
      }
      if (window.location.pathname.startsWith("/cases/new")) {
        const ctx = readCaseIntakeLaunchContext();
        if (ctx) {
          setSelectedBuiltinOffering({
            id: ctx.offeringId,
            ...(ctx.projectId ? { project_id: ctx.projectId } : {}),
            code: ctx.offeringCode,
            name: ctx.offeringName,
            status: "ACTIVE",
            active_version: {
              id: ctx.offeringVersionId,
              version_number: 1,
              workflow_type: ctx.workflowType,
              workflow_version: ctx.workflowVersion,
              ...(ctx.intakeFormKey ? { intake_form_key: ctx.intakeFormKey } : {}),
              ...(ctx.slaPolicyRef ? { sla_policy_ref: ctx.slaPolicyRef } : {}),
              intake_mode: "BUILTIN_FORM",
            },
          });
          setActiveView("builtin");
          return;
        }
      }
      if (window.location.pathname.startsWith("/cases") || nextSanctions) setActiveView("cases");
    };
    syncView();
    window.addEventListener("popstate", syncView);
    return () => window.removeEventListener("popstate", syncView);
  }, []);

  useEffect(() => { void refreshList(); }, [refreshList]);
  useEffect(() => {
    let active = true;
    const projectQuery = platform.activeProjectId ? `&project_id=${encodeURIComponent(platform.activeProjectId)}` : "";
    void platform.callApi<{ offerings?: OfferingSummary[] }>({ method: "GET", path: `/v1/service-offerings?status=ACTIVE&limit=50${projectQuery}` })
      .then((res) => {
        if (active && res.ok) {
          setOfferings((res.data.offerings ?? []).filter((o) => o.active_version !== undefined));
        }
      });
    return () => { active = false; };
  }, [platform, platform.activeProjectId]);
  useEffect(() => { if (selectedID) void refreshDetail(selectedID); }, [selectedID, refreshDetail]);

  const selectedOffering = offerings.find((o) => o.active_version?.id === selectedOfferingVersionId);

  function handleSelectBuiltinOffering(offering: IntakeOffering): void {
    const ver = offering.active_version;
    if (ver) {
      setSelectedOfferingVersionId(ver.id);
      setWorkflowType(ver.workflow_type);
      setWorkflowVersion(ver.workflow_version);
    }
    setSelectedBuiltinOffering(offering);
    setActiveView("builtin");
  }

  function handleBuiltinCreated(caseId: string): void {
    setSelectedBuiltinOffering(null);
    setActiveView("cases");
    setCursor(null);
    setPreviousCursors([]);
    selectCase(caseId);
    void refreshList();
  }

  async function createCase(): Promise<void> {
    const pending = intent ?? {
      body: {
        customer_ref: customerRef.trim(),
        workflow_type: workflowType.trim(),
        workflow_version: workflowVersion.trim(),
        ...(selectedOfferingVersionId ? { offering_version_id: selectedOfferingVersionId } : {}),
      },
      key: crypto.randomUUID(), commandId: crypto.randomUUID(),
    };
    if (!pending.body.customer_ref || !pending.body.workflow_type || !pending.body.workflow_version) { setError("All Case fields are required"); return; }
    setIntent(pending);
    setBusy(true);
    try {
      const result = await platform.callApi<CreateResponse, CreateIntent["body"]>({
        method: "POST", path: "/v1/customer-cases", body: pending.body,
        idempotencyKey: pending.key, commandId: pending.commandId,
      });
      if (!result.ok) {
        setError(result.problem.title);
        // Preserve the exact intent only when the server outcome is unknown or
        // retryable. A definitive rejection must unlock the form so the user
        // can correct it instead of repeatedly submitting a known-bad command.
        if (!result.problem.retryable) setIntent(null);
        return;
      }
      setIntent(null);
      setCustomerRef("");
      setError("");
      setCursor(null);
      setPreviousCursors([]);
      selectCase(result.data.case.id);
      await refreshList();
    } finally { setBusy(false); }
  }

  const visibleCases = sanctionsMode && sanctionsOnly ? list.filter(isSanctionsCase) : list;
  const sanctionsMatchedCount = list.filter(isSanctionsCase).length;

  return <Page title={activeView === "intake" ? "Tạo hồ sơ · Danh mục dịch vụ" : activeView === "builtin" && selectedBuiltinOffering ? `Tạo hồ sơ · ${selectedBuiltinOffering.name}` : sanctionsMode ? "Kiểm soát chế tài" : "Customer Cases"}>
    <Stack spacing={2}>
      <Stack direction="row" spacing={1}>
        <Button variant={activeView === "intake" || activeView === "builtin" ? "contained" : "outlined"} color="success" onClick={() => setActiveView("intake")}>
          Tạo hồ sơ (Danh mục dịch vụ)
        </Button>
        <Button variant={activeView === "cases" ? "contained" : "outlined"} onClick={() => setActiveView("cases")}>
          Quản lý Hồ sơ & Case 360
        </Button>
      </Stack>

      {activeView === "intake" ? (
        <Stack spacing={2.5}>
          <ServiceIntakeCatalog platform={platform} onSelectBuiltinOffering={handleSelectBuiltinOffering} />
          <Paper variant="outlined" sx={{ p: 2.5, borderRadius: 2.5 }}>
            <Stack spacing={2}>
              <Box>
                <Typography variant="h6" fontWeight={750}>Khởi tạo hồ sơ trực tiếp (Tạo nhanh)</Typography>
                <Typography variant="body2" color="text.secondary">
                  Tạo mới hồ sơ khách hàng trực tiếp theo quy trình hoặc dịch vụ đang hoạt động.
                </Typography>
              </Box>
              {offerings.length > 0 ? (
                <Stack direction={{ xs: "column", md: "row" }} spacing={1} alignItems="center">
                  <FormControl size="small" sx={{ minWidth: 280 }} disabled={busy || intent !== null}>
                    <InputLabel id="intake-quick-offering-select">Dịch vụ (Service Offering)</InputLabel>
                    <Select
                      labelId="intake-quick-offering-select"
                      label="Dịch vụ (Service Offering)"
                      value={selectedOfferingVersionId}
                      onChange={(event) => {
                        const verId = String(event.target.value);
                        setSelectedOfferingVersionId(verId);
                        const found = offerings.find((o) => o.active_version?.id === verId);
                        if (found?.active_version) {
                          setWorkflowType(found.active_version.workflow_type);
                          setWorkflowVersion(found.active_version.workflow_version);
                        }
                      }}
                    >
                      <MenuItem value="">Nhập quy trình thủ công</MenuItem>
                      {offerings.map((o) => (
                        <MenuItem key={o.id} value={o.active_version?.id ?? ""}>
                          {o.name} ({o.code}) · v{o.active_version?.version_number}
                        </MenuItem>
                      ))}
                    </Select>
                  </FormControl>
                </Stack>
              ) : null}
              <Stack direction={{ xs: "column", md: "row" }} spacing={1.5}>
                <TextField size="small" fullWidth label="Mã khách hàng (Customer reference)" placeholder="VD: CIF-2026-000188" value={customerRef} onChange={(event) => setCustomerRef(event.target.value)} disabled={busy || intent !== null} />
                <TextField size="small" fullWidth label="Loại quy trình (Workflow type)" value={workflowType} onChange={(event) => setWorkflowType(event.target.value)} disabled={busy || intent !== null || selectedOfferingVersionId !== ""} />
                <TextField size="small" sx={{ minWidth: 140 }} label="Phiên bản" value={workflowVersion} onChange={(event) => setWorkflowVersion(event.target.value)} disabled={busy || intent !== null || selectedOfferingVersionId !== ""} />
                <Button variant="contained" color="success" onClick={() => void createCase()} disabled={busy} sx={{ whiteSpace: "nowrap", px: 3 }}>
                  {intent ? "Thử lại tạo hồ sơ" : "Tạo hồ sơ"}
                </Button>
              </Stack>
              {error ? <ErrorPanel title="Không thể tạo hồ sơ" detail={error} onRetry={() => void createCase()} /> : null}
            </Stack>
          </Paper>
        </Stack>
      ) : activeView === "builtin" && selectedBuiltinOffering ? (
        <BuiltinIntakeWorkspace
          platform={platform}
          offering={selectedBuiltinOffering}
          onBack={() => setActiveView("intake")}
          onCreated={handleBuiltinCreated}
        />
      ) : (
      <>
      <Paper sx={{ p: 2 }}><Stack spacing={2}>
        <Typography variant="h6">Create Case</Typography>
        {offerings.length > 0 ? (
          <Stack direction={{ xs: "column", md: "row" }} spacing={1} alignItems="center">
            <FormControl size="small" sx={{ minWidth: 280 }} disabled={busy || intent !== null}>
              <InputLabel id="case-offering-select">Service offering</InputLabel>
              <Select
                labelId="case-offering-select"
                label="Service offering"
                inputProps={{ "aria-label": "Service offering" }}
                value={selectedOfferingVersionId}
                onChange={(event) => {
                  const verId = String(event.target.value);
                  setSelectedOfferingVersionId(verId);
                  const found = offerings.find((o) => o.active_version?.id === verId);
                  if (found?.active_version) {
                    setWorkflowType(found.active_version.workflow_type);
                    setWorkflowVersion(found.active_version.workflow_version);
                  }
                }}
              >
                <MenuItem value="">Manual workflow (or choose Service Offering)</MenuItem>
                {offerings.map((o) => (
                  <MenuItem key={o.id} value={o.active_version?.id ?? ""}>
                    {o.name} ({o.code}) · v{o.active_version?.version_number}
                  </MenuItem>
                ))}
              </Select>
            </FormControl>
            {selectedOffering?.active_version ? (
              <Typography variant="caption" color="text.secondary">
                Pinned: {selectedOffering.active_version.workflow_type}@{selectedOffering.active_version.workflow_version}
                {selectedOffering.active_version.intake_form_key ? ` · Form: ${selectedOffering.active_version.intake_form_key}` : ""}
                {selectedOffering.active_version.sla_policy_ref ? ` · SLA: ${selectedOffering.active_version.sla_policy_ref}` : ""}
              </Typography>
            ) : null}
          </Stack>
        ) : null}
        <Stack direction={{ xs: "column", md: "row" }} spacing={1}>
          <TextField label="Customer reference" value={customerRef} onChange={(event) => setCustomerRef(event.target.value)} disabled={busy || intent !== null} />
          <TextField label="Workflow type" value={workflowType} onChange={(event) => setWorkflowType(event.target.value)} disabled={busy || intent !== null || selectedOfferingVersionId !== ""} />
          <TextField label="Workflow version" value={workflowVersion} onChange={(event) => setWorkflowVersion(event.target.value)} disabled={busy || intent !== null || selectedOfferingVersionId !== ""} />
          <Button variant="contained" onClick={() => void createCase()} disabled={busy}>{intent ? "Retry same request" : "Create"}</Button>
        </Stack>
        {intent ? <Typography>Request outcome is unknown. Retry uses the same idempotency key and payload.</Typography> : null}
      </Stack></Paper>
      <Paper sx={{ p: 2 }}><Stack spacing={2}>
        {sanctionsMode ? (
          <Paper
            variant="outlined"
            sx={{
              p: 1.75,
              borderRadius: 2,
              borderColor: "warning.main",
              bgcolor: "#fff8eb",
            }}
          >
            <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5} justifyContent="space-between" alignItems={{ sm: "center" }}>
              <Box>
                <Stack direction="row" spacing={1} alignItems="center">
                  <Typography variant="subtitle1" fontWeight={750}>Kiểm soát chế tài (Sanctions &amp; Compliance)</Typography>
                  <Chip size="small" color="warning" label={`${sanctionsMatchedCount} hồ sơ chế tài`} />
                </Stack>
                <Typography variant="caption" color="text.secondary">
                  Chế độ lọc chuyên biệt cho hồ sơ kiểm soát chế tài, AML/KYC và tuân thủ.
                </Typography>
              </Box>
              <Stack direction="row" spacing={1}>
                <Button size="small" variant={sanctionsOnly ? "contained" : "outlined"} color="warning" onClick={() => setSanctionsOnly(true)}>
                  Chỉ hồ sơ chế tài
                </Button>
                <Button size="small" variant={!sanctionsOnly ? "contained" : "outlined"} onClick={() => setSanctionsOnly(false)}>
                  Tất cả hồ sơ ({list.length})
                </Button>
              </Stack>
            </Stack>
          </Paper>
        ) : null}
        <Typography variant="h6">{sanctionsMode ? "Danh sách hồ sơ Kiểm soát chế tài" : "Search Cases"}</Typography>
        <Stack direction="row" spacing={1}>
          <TextField label="Exact customer reference" value={filter} onChange={(event) => { listRequestID.current += 1; setNext(null); setFilter(event.target.value); setCursor(null); setPreviousCursors([]); }} />
          <Button onClick={() => void refreshList()}>Refresh</Button>
        </Stack>
        {visibleCases.length === 0 ? (
          <Typography color="text.secondary">
            {sanctionsMode && sanctionsOnly
              ? "Không có hồ sơ kiểm soát chế tài nào trong trang hiện tại."
              : "No Cases found."}
          </Typography>
        ) : visibleCases.map((item) => {
          const taggedSanctions = isSanctionsCase(item);
          return (
          <Button key={item.id} onClick={() => selectCase(item.id)} variant="outlined" aria-pressed={selectedID === item.id}
            sx={{ justifyContent: "space-between", textAlign: "left", py: 1.5, px: 2, borderColor: selectedID === item.id ? "primary.main" : taggedSanctions && sanctionsMode ? "warning.main" : "divider", bgcolor: selectedID === item.id ? "primary.light" : "background.paper", gap: 2 }}>
            <Box sx={{ minWidth: 0 }}>
              <Stack direction="row" spacing={1} alignItems="center">
                <Typography fontWeight={700} noWrap>{item.customer_ref}</Typography>
                {taggedSanctions ? <Chip size="small" color="warning" label="Chế tài" /> : null}
              </Stack>
              <Typography variant="caption" color="text.secondary">{new Date(item.created_at).toLocaleString()} · Version {item.version}</Typography>
            </Box>
            <Box sx={{ flexShrink: 0, textAlign: "right" }}><Typography variant="caption" fontWeight={700}>{item.business_status}</Typography><Typography variant="caption" display="block" color="text.secondary">{item.orchestration_status}</Typography></Box>
          </Button>);
        })}
        {previousCursors.length > 0 ? <Button onClick={goToPreviousPage} disabled={listLoading}>Previous page</Button> : null}
        {next ? <Button onClick={goToNextPage} disabled={listLoading}>Next page</Button> : null}
      </Stack></Paper>
      {view ? <Paper sx={{ p: 2 }}><Stack spacing={1}>
        <Typography variant="h6">Case 360 · {view.case.customer_ref}</Typography>
        <Typography>Case ID: {view.case.id}{view.case.project_id ? ` · Project: ${view.case.project_id}` : ""}</Typography>
        <Typography>Business: {view.case.business_status} · Workflow start: {view.start_status} ({view.start_attempts} attempts)</Typography>
        <Typography>Workflow: {view.case.workflow_type} / {view.case.workflow_version} · Instance: {view.case.workflow_instance_id || "pending"}</Typography>
        {view.case.intake_payload && Object.keys(view.case.intake_payload).length > 0 ? (
          <Box sx={{ p: 1.5, borderRadius: 1, bgcolor: "action.hover" }}>
            <Typography variant="caption" fontWeight={700} display="block">Intake Payload</Typography>
            <Typography variant="caption" component="pre" sx={{ m: 0, whiteSpace: "pre-wrap", fontFamily: "monospace" }}>
              {JSON.stringify(view.case.intake_payload, null, 2)}
            </Typography>
          </Box>
        ) : null}
        <Typography>Case version {view.case.version} · delivered Case event version {view.published_version} · applied Engine sequence {view.engine_sequence} · as of {new Date(view.as_of).toLocaleString()}</Typography>
        {view.published_version < view.case.version ? <Typography color="warning.main">Event delivery is behind the Case record. Refresh to reconcile.</Typography> : null}
        <Button onClick={() => void refreshDetail(view.case.id)}>Refresh Case</Button>
        <Box><Typography variant="h6">Timeline</Typography>{timeline.map((entry) =>
          <Typography key={entry.event_id}>v{entry.aggregate_version} · {entry.event_type} · {new Date(entry.occurred_at).toLocaleString()} · {entry.published_at ? "delivered" : "delivery pending"}</Typography>)}</Box>
        <Box><Typography variant="h6">Workflow process</Typography>
          {processEvents.length === 0 ? <Typography color="text.secondary">No Engine events have been applied yet.</Typography> : processEvents.map((entry) =>
            <Typography key={entry.event_id}>Sequence {entry.sequence} · {entry.event_type} · {new Date(entry.occurred_at).toLocaleString()}</Typography>)}</Box>
        {nextProcessSequence !== null ? <Button onClick={() => void loadMoreProcessEvents(view.case.id, nextProcessSequence)}>Load more Engine events</Button> : null}
      </Stack></Paper> : null}
      {error ? <ErrorPanel title="Case request failed" detail={error} onRetry={() => { void refreshList(); if (selectedID) void refreshDetail(selectedID); }} /> : null}
      </>
      )}
    </Stack>
  </Page>;
}

export const contractVersion = "1.0";
export const route = { path: "/cases", title: "Cases", Component: CaseWorkspace };
const moduleContract: RemoteRouteModule = { contractVersion, route };
export default moduleContract;
