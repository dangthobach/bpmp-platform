import { useEffect, useMemo, useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Divider,
  EmptyState,
  FormControl,
  InputLabel,
  KpiCard,
  LoadingPanel,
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
import { commandKey, rows, send } from "./api";

interface OfferingVersion {
  id: string;
  offering_id: string;
  version_number: number;
  status: string;
  workflow_type: string;
  workflow_version: string;
  intake_form_key?: string;
  sla_policy_ref?: string;
  intake_mode?: string;
  mfe_remote_name?: string;
  mfe_route_path?: string;
  external_url?: string;
  required_capabilities?: string[];
  icon_key?: string;
  display_order?: number;
  document_requirements?: unknown;
}

interface OfferingItem {
  id: string;
  project_id?: string;
  code: string;
  name: string;
  description?: string;
  category_code?: string;
  status: string;
  active_version?: OfferingVersion;
}

interface OfferingDetail {
  offering: OfferingItem;
  versions: OfferingVersion[];
}

function statusChipColor(status: string): "success" | "warning" | "default" {
  if (status === "PUBLISHED" || status === "ACTIVE") return "success";
  if (status === "DRAFT") return "warning";
  return "default";
}

export function ServiceOfferingsWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [selectedId, setSelectedId] = useState("");
  const [search, setSearch] = useState("");
  const [dialogMode, setDialogMode] = useState<"create" | "draft" | null>(null);
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [categoryCode, setCategoryCode] = useState("");
  const [workflowType, setWorkflowType] = useState("");
  const [workflowVersion, setWorkflowVersion] = useState("1");
  const [intakeFormKey, setIntakeFormKey] = useState("");
  const [slaPolicyRef, setSlaPolicyRef] = useState("");
  const [intakeMode, setIntakeMode] = useState<"FEDERATED_MFE" | "BUILTIN_FORM" | "EXTERNAL_URL">("FEDERATED_MFE");
  const [mfeRemoteName, setMfeRemoteName] = useState("");
  const [mfeRoutePath, setMfeRoutePath] = useState("");
  const [externalUrl, setExternalUrl] = useState("");
  const [requiredCapabilitiesCsv, setRequiredCapabilitiesCsv] = useState("");
  const [displayOrder, setDisplayOrder] = useState("100");
  const [docReqJson, setDocReqJson] = useState("[]");
  const [notice, setNotice] = useState("");
  const [failure, setFailure] = useState("");

  const [selectedProjectId, setSelectedProjectId] = useState(platform.activeProjectId ?? "");
  useEffect(() => {
    if (platform.activeProjectId !== undefined) setSelectedProjectId(platform.activeProjectId);
  }, [platform.activeProjectId]);

  const projects = useSWR(["studio-offering-projects"], async () => send(platform.callApi, "GET", "/v1/authoring/projects?limit=100"));
  const offerings = useSWR(["studio-offerings", selectedProjectId], async () =>
    send<{ offerings: OfferingItem[] }>(
      platform.callApi,
      "GET",
      selectedProjectId ? `/v1/service-offerings?limit=50&project_id=${encodeURIComponent(selectedProjectId)}` : "/v1/service-offerings?limit=50",
    ),
  );
  const detail = useSWR(selectedId ? ["studio-offering-detail", selectedId] : null, async () => send<OfferingDetail>(platform.callApi, "GET", `/v1/service-offerings/${encodeURIComponent(selectedId)}`));
  const processes = useSWR(["studio-offering-processes"], async () => send(platform.callApi, "GET", "/v1/authoring/process-models"));
  const forms = useSWR(["studio-offering-forms"], async () => send(platform.callApi, "GET", "/v1/authoring/forms"));
  const slaPolicies = useSWR(["studio-offering-sla"], async () => send(platform.callApi, "GET", "/v1/assignment-policies?page_size=50"));
  const datasets = useSWR(["studio-offering-mdm"], async () => send(platform.callApi, "GET", "/v1/mdm/datasets"));

  const offeringList = useMemo(() => (offerings.data?.ok ? (offerings.data.data.offerings ?? []) : []), [offerings.data]);
  const filteredOfferings = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return offeringList;
    return offeringList.filter((item) => item.name.toLowerCase().includes(q) || item.code.toLowerCase().includes(q) || (item.category_code ?? "").toLowerCase().includes(q));
  }, [offeringList, search]);

  const projectRows = projects.data?.ok ? rows(projects.data.data, "projects", "items") : [];
  const processRows = processes.data?.ok ? rows(processes.data.data, "process_models", "models", "items") : [];
  const formRows = forms.data?.ok ? rows(forms.data.data, "forms", "items") : [];
  const slaRows = slaPolicies.data?.ok ? rows(slaPolicies.data.data, "policies", "items") : [];
  const mdmRows = datasets.data?.ok ? rows(datasets.data.data, "datasets", "items") : [];

  const publishedCount = offeringList.filter((item) => item.status === "PUBLISHED" || item.active_version?.status === "PUBLISHED").length;
  const draftCount = offeringList.filter((item) => item.status === "DRAFT").length;

  function openCreateDialog(): void {
    setFailure("");
    setCode("");
    setName("");
    setDescription("");
    setCategoryCode("");
    setWorkflowType("");
    setWorkflowVersion("1");
    setIntakeFormKey("");
    setSlaPolicyRef("");
    setDocReqJson("[]");
    setDialogMode("create");
  }

  function openDraftDialog(): void {
    if (!selectedId) return;
    setFailure("");
    const active = detail.data?.ok ? detail.data.data.offering.active_version : undefined;
    setWorkflowType(active?.workflow_type ?? "");
    setWorkflowVersion(active?.workflow_version ?? "1");
    setIntakeFormKey(active?.intake_form_key ?? "");
    setSlaPolicyRef(active?.sla_policy_ref ?? "");
    const mode = active?.intake_mode;
    setIntakeMode(mode === "FEDERATED_MFE" || mode === "EXTERNAL_URL" || mode === "BUILTIN_FORM" ? mode : "BUILTIN_FORM");
    setMfeRemoteName(active?.mfe_remote_name ?? "");
    setMfeRoutePath(active?.mfe_route_path ?? "");
    setExternalUrl(active?.external_url ?? "");
    setRequiredCapabilitiesCsv((active?.required_capabilities ?? []).join(", "));
    setDisplayOrder(String(active?.display_order ?? 100));
    setDocReqJson(active?.document_requirements ? JSON.stringify(active.document_requirements, null, 2) : "[]");
    setDialogMode("draft");
  }

  function parseDocRequirements(): unknown[] | undefined {
    try {
      const parsed: unknown = JSON.parse(docReqJson || "[]");
      if (!Array.isArray(parsed)) throw new Error("Document requirements must be a JSON array.");
      return parsed;
    } catch (error) {
      setFailure(error instanceof Error ? error.message : "Invalid document requirements JSON.");
      return undefined;
    }
  }

  async function createOffering(): Promise<void> {
    setFailure(""); setNotice("");
    const docReqs = parseDocRequirements();
    if (!docReqs) return;
    if (!code.trim() || !name.trim() || !workflowType.trim() || !workflowVersion.trim()) {
      setFailure("Code, name, workflow type and workflow version are required.");
      return;
    }
    const res = await send<OfferingDetail>(platform.callApi, "POST", "/v1/service-offerings", {
      project_id: selectedProjectId,
      code: code.trim(),
      name: name.trim(),
      description: description.trim(),
      category_code: categoryCode.trim(),
      workflow_type: workflowType.trim(),
      workflow_version: workflowVersion.trim(),
      intake_form_key: intakeFormKey.trim(),
      sla_policy_ref: slaPolicyRef.trim(),
      intake_mode: intakeMode,
      mfe_remote_name: intakeMode === "FEDERATED_MFE" ? mfeRemoteName.trim() : "",
      mfe_route_path: intakeMode === "FEDERATED_MFE" ? mfeRoutePath.trim() : "",
      external_url: intakeMode === "EXTERNAL_URL" ? externalUrl.trim() : "",
      required_capabilities: requiredCapabilitiesCsv.split(",").map((s) => s.trim()).filter(Boolean),
      display_order: Number(displayOrder) || 100,
      document_requirements: docReqs,
    }, commandKey());
    if (!res.ok) {
      setFailure(`${res.problem.title} (${res.problem.code}, HTTP ${res.problem.status})`);
      return;
    }
    setSelectedId(res.data.offering.id);
    setNotice(`Service offering "${res.data.offering.name}" created (${res.requestId}).`);
    setDialogMode(null);
    await offerings.mutate();
  }

  async function addDraftVersion(): Promise<void> {
    if (!selectedId) return;
    setFailure(""); setNotice("");
    const docReqs = parseDocRequirements();
    if (!docReqs) return;
    if (!workflowType.trim() || !workflowVersion.trim()) {
      setFailure("Workflow type and workflow version are required.");
      return;
    }
    const res = await send<OfferingVersion>(platform.callApi, "POST", `/v1/service-offerings/${encodeURIComponent(selectedId)}/versions`, {
      workflow_type: workflowType.trim(),
      workflow_version: workflowVersion.trim(),
      intake_form_key: intakeFormKey.trim(),
      sla_policy_ref: slaPolicyRef.trim(),
      intake_mode: intakeMode,
      mfe_remote_name: intakeMode === "FEDERATED_MFE" ? mfeRemoteName.trim() : "",
      mfe_route_path: intakeMode === "FEDERATED_MFE" ? mfeRoutePath.trim() : "",
      external_url: intakeMode === "EXTERNAL_URL" ? externalUrl.trim() : "",
      required_capabilities: requiredCapabilitiesCsv.split(",").map((s) => s.trim()).filter(Boolean),
      display_order: Number(displayOrder) || 100,
      document_requirements: docReqs,
    }, commandKey());
    if (!res.ok) {
      setFailure(`${res.problem.title} (${res.problem.code}, HTTP ${res.problem.status})`);
      return;
    }
    setNotice(`Draft version v${res.data.version_number} added (${res.requestId}).`);
    setDialogMode(null);
    await Promise.all([offerings.mutate(), detail.mutate()]);
  }

  async function publishVersion(versionId: string): Promise<void> {
    if (!selectedId) return;
    setFailure(""); setNotice("");
    const res = await send<OfferingDetail>(platform.callApi, "POST", `/v1/service-offerings/${encodeURIComponent(selectedId)}/versions/${encodeURIComponent(versionId)}/publish`, {}, commandKey());
    if (!res.ok) {
      setFailure(`${res.problem.title} (${res.problem.code}, HTTP ${res.problem.status})`);
      return;
    }
    setNotice(`Offering version published (${res.requestId}).`);
    await Promise.all([offerings.mutate(), detail.mutate()]);
  }

  async function retireOffering(id: string): Promise<void> {
    setFailure(""); setNotice("");
    const res = await send<OfferingItem>(platform.callApi, "POST", `/v1/service-offerings/${encodeURIComponent(id)}/retire`, {}, commandKey());
    if (!res.ok) {
      setFailure(`${res.problem.title} (${res.problem.code}, HTTP ${res.problem.status})`);
      return;
    }
    setNotice(`Service offering retired (${res.requestId}).`);
    await Promise.all([offerings.mutate(), detail.mutate()]);
  }

  const selectedDetail = detail.data?.ok ? detail.data.data : null;

  return (
    <Stack spacing={2.5}>
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(3, 1fr)" }, gap: 2 }}>
        <KpiCard label="Total Offerings" value={offeringList.length} hint="Configured tenant service products" />
        <KpiCard label="Published" value={publishedCount} hint="Available for Case intake" tone="success" />
        <KpiCard label="Drafts" value={draftCount} hint="Pending version publication" tone={draftCount > 0 ? "warning" : "default"} />
      </Box>

      {failure ? <Alert severity="error" onClose={() => setFailure("")}>{failure}</Alert> : null}
      {notice ? <Alert severity="success" onClose={() => setNotice("")}>{notice}</Alert> : null}
      {offerings.data && !offerings.data.ok ? (
        <Alert severity="error">
          Service Offerings API unavailable: {offerings.data.problem.code} ({offerings.data.problem.title})
        </Alert>
      ) : null}

      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "380px 1fr" }, gap: 2.5, alignItems: "start" }}>
        <SectionCard
          title={`Offerings Catalog (${filteredOfferings.length})`}
          subtitle="Select a product to inspect pinned versions"
          action={
            <Button variant="contained" size="small" onClick={openCreateDialog}>
              New Offering
            </Button>
          }
        >
          <Stack spacing={1.5}>
            <TextField
              size="small"
              fullWidth
              placeholder="Search by name, code, or category..."
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            {offerings.isLoading ? <LoadingPanel label="Loading service offerings..." /> : null}
            {!offerings.isLoading && filteredOfferings.length === 0 ? (
              <EmptyState
                title="No service offerings configured"
                detail="Create a service offering to bind a published BPMN workflow, intake form, SLA policy, and document requirements."
                action={<Button variant="contained" size="small" onClick={openCreateDialog}>Create Service Offering</Button>}
              />
            ) : (
              <Stack spacing={1}>
                {filteredOfferings.map((item) => {
                  const active = item.id === selectedId;
                  return (
                    <Paper
                      key={item.id}
                      variant="outlined"
                      onClick={() => setSelectedId(item.id)}
                      sx={{
                        p: 1.5,
                        cursor: "pointer",
                        borderRadius: 2,
                        borderColor: active ? "primary.main" : "#e5eae6",
                        bgcolor: active ? "#f1f9f4" : "#ffffff",
                        transition: "border-color 140ms ease, background-color 140ms ease",
                        "&:hover": { borderColor: "#89c9a6", bgcolor: active ? "#edf7f1" : "#fafcfa" },
                      }}
                    >
                      <Stack direction="row" justifyContent="space-between" alignItems="center" spacing={1}>
                        <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>{item.name}</Typography>
                        <Chip size="small" label={item.status} color={statusChipColor(item.status)} />
                      </Stack>
                      <Stack direction="row" spacing={1} alignItems="center" sx={{ mt: 0.75, flexWrap: "wrap" }}>
                        <Chip size="small" variant="outlined" label={item.code} sx={{ fontFamily: "monospace", fontSize: "0.72rem" }} />
                        {item.category_code ? <Chip size="small" variant="outlined" label={item.category_code} /> : null}
                        {item.active_version ? (
                          <Typography variant="caption" color="text.secondary">
                            v{item.active_version.version_number} · {item.active_version.workflow_type}
                          </Typography>
                        ) : null}
                      </Stack>
                    </Paper>
                  );
                })}
              </Stack>
            )}
          </Stack>
        </SectionCard>

        <SectionCard
          title={selectedDetail ? selectedDetail.offering.name : "Offering Details"}
          subtitle={selectedDetail ? `Code: ${selectedDetail.offering.code}${selectedDetail.offering.category_code ? ` · Category: ${selectedDetail.offering.category_code}` : ""}` : "Select an offering from the catalog to manage versions"}
          action={
            selectedDetail ? (
              <>
                <Button variant="outlined" size="small" onClick={openDraftDialog}>
                  Add Draft Version
                </Button>
                <Button
                  variant="outlined"
                  color="error"
                  size="small"
                  disabled={selectedDetail.offering.status === "RETIRED"}
                  onClick={() => void retireOffering(selectedDetail.offering.id)}
                >
                  Retire Offering
                </Button>
              </>
            ) : undefined
          }
        >
          {!selectedId ? (
            <EmptyState
              title="No offering selected"
              detail="Choose an item from the catalog on the left, or click New Offering to register a new tenant product."
            />
          ) : detail.isLoading ? (
            <LoadingPanel label="Loading offering versions..." />
          ) : detail.data && !detail.data.ok ? (
            <Alert severity="error">Failed to load offering detail: {detail.data.problem.code}</Alert>
          ) : selectedDetail ? (
            <Stack spacing={2.5}>
              {selectedDetail.offering.description ? (
                <Typography variant="body2" color="text.secondary">{selectedDetail.offering.description}</Typography>
              ) : null}

              <Divider />

              <Box>
                <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1.25 }}>
                  Version History ({selectedDetail.versions.length})
                </Typography>
                <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
                  <Table size="small">
                    <TableHead>
                      <TableRow>
                        <TableCell>Version</TableCell>
                        <TableCell>Status</TableCell>
                        <TableCell>Workflow</TableCell>
                        <TableCell>Intake Form</TableCell>
                        <TableCell>SLA Policy</TableCell>
                        <TableCell align="right">Actions</TableCell>
                      </TableRow>
                    </TableHead>
                    <TableBody>
                      {selectedDetail.versions.map((v) => (
                        <TableRow key={v.id} hover>
                          <TableCell sx={{ fontWeight: 700 }}>v{v.version_number}</TableCell>
                          <TableCell>
                            <Chip size="small" label={v.status} color={statusChipColor(v.status)} />
                          </TableCell>
                          <TableCell>
                            <Typography variant="body2" sx={{ fontFamily: "monospace", fontSize: "0.8rem" }}>
                              {v.workflow_type}@{v.workflow_version}
                            </Typography>
                          </TableCell>
                          <TableCell>{v.intake_form_key || "—"}</TableCell>
                          <TableCell>{v.sla_policy_ref || "—"}</TableCell>
                          <TableCell align="right">
                            {v.status === "DRAFT" ? (
                              <Button size="small" variant="contained" onClick={() => void publishVersion(v.id)}>
                                Publish
                              </Button>
                            ) : (
                              <Typography variant="caption" color="text.secondary">Locked</Typography>
                            )}
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </TableContainer>
              </Box>
            </Stack>
          ) : null}
        </SectionCard>
      </Box>

      <Dialog open={dialogMode !== null} onClose={() => setDialogMode(null)} maxWidth="sm" fullWidth>
        <DialogTitle>{dialogMode === "create" ? "Create Service Offering" : "Add Draft Offering Version"}</DialogTitle>
        <DialogContent dividers>
          <Stack spacing={2} sx={{ pt: 0.5 }}>
            {dialogMode === "create" ? (
              <>
                <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
                  <TextField
                    label="Offering Code"
                    placeholder="e.g. retail-loan"
                    size="small"
                    fullWidth
                    required
                    value={code}
                    onChange={(e) => setCode(e.target.value)}
                  />
                  <TextField
                    label="Offering Name"
                    placeholder="e.g. Retail Loan Origination"
                    size="small"
                    fullWidth
                    required
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                  />
                </Stack>
                <TextField
                  label="Description"
                  size="small"
                  fullWidth
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                />
                <FormControl size="small" fullWidth>
                  <InputLabel id="offering-project-label">Project (Service Scope)</InputLabel>
                  <Select
                    labelId="offering-project-label"
                    label="Project (Service Scope)"
                    value={selectedProjectId}
                    onChange={(e) => setSelectedProjectId(String(e.target.value))}
                  >
                    <MenuItem value="">Tenant-wide</MenuItem>
                    {projectRows.map((p) => {
                      const val = String(p.id ?? "");
                      return <MenuItem key={val} value={val}>{String(p.name ?? p.project_key ?? val)}</MenuItem>;
                    })}
                  </Select>
                </FormControl>
                <FormControl size="small" fullWidth>
                  <InputLabel id="offering-category-label">Category (MDM optional)</InputLabel>
                  <Select
                    labelId="offering-category-label"
                    label="Category (MDM optional)"
                    value={categoryCode}
                    onChange={(e) => setCategoryCode(String(e.target.value))}
                  >
                    <MenuItem value="">None</MenuItem>
                    {mdmRows.map((d) => {
                      const val = String(d.code ?? d.id ?? "");
                      return <MenuItem key={val} value={val}>{String(d.name ?? val)} ({val})</MenuItem>;
                    })}
                  </Select>
                </FormControl>
                <Divider />
              </>
            ) : null}

            <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
              {processRows.length > 0 ? (
                <FormControl size="small" fullWidth>
                  <InputLabel id="offering-process-label">Process Model</InputLabel>
                  <Select
                    labelId="offering-process-label"
                    label="Process Model"
                    value={processRows.some((p) => String(p.model_key ?? p.key ?? p.id) === workflowType) ? workflowType : ""}
                    onChange={(e) => setWorkflowType(String(e.target.value))}
                  >
                    <MenuItem value="">Custom workflow type...</MenuItem>
                    {processRows.map((p) => {
                      const key = String(p.model_key ?? p.key ?? p.id ?? "");
                      return <MenuItem key={key} value={key}>{String(p.name ?? key)} ({key})</MenuItem>;
                    })}
                  </Select>
                </FormControl>
              ) : null}
              <TextField
                label="Workflow Type"
                placeholder="e.g. approval"
                size="small"
                fullWidth
                required
                value={workflowType}
                onChange={(e) => setWorkflowType(e.target.value)}
              />
              <TextField
                label="Workflow Version"
                size="small"
                sx={{ minWidth: 130 }}
                required
                value={workflowVersion}
                onChange={(e) => setWorkflowVersion(e.target.value)}
              />
            </Stack>

            <Divider />
            <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>
              Cấu hình Đích Tạo Hồ Sơ (Case Intake Routing)
            </Typography>
            <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
              <FormControl size="small" fullWidth>
                <InputLabel id="offering-intake-mode">Intake Mode</InputLabel>
                <Select
                  labelId="offering-intake-mode"
                  label="Intake Mode"
                  value={intakeMode}
                  onChange={(e) => setIntakeMode(e.target.value as "FEDERATED_MFE" | "BUILTIN_FORM" | "EXTERNAL_URL")}
                >
                  <MenuItem value="FEDERATED_MFE">Federated MFE (Redirect sang MFE của Service)</MenuItem>
                  <MenuItem value="BUILTIN_FORM">Built-in Dynamic Form (Form tích hợp)</MenuItem>
                  <MenuItem value="EXTERNAL_URL">External HTTPS URL</MenuItem>
                </Select>
              </FormControl>
              <TextField
                label="Display Order"
                type="number"
                size="small"
                sx={{ minWidth: 130 }}
                value={displayOrder}
                onChange={(e) => setDisplayOrder(e.target.value)}
              />
            </Stack>
            {intakeMode === "FEDERATED_MFE" ? (
              <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
                <TextField
                  label="Target MFE Remote Name"
                  placeholder="e.g. sme-loan-mfe"
                  size="small"
                  fullWidth
                  required
                  value={mfeRemoteName}
                  onChange={(e) => setMfeRemoteName(e.target.value)}
                />
                <TextField
                  label="MFE Create Route Path"
                  placeholder="e.g. /sme-loan/create"
                  size="small"
                  fullWidth
                  required
                  value={mfeRoutePath}
                  onChange={(e) => setMfeRoutePath(e.target.value)}
                />
              </Stack>
            ) : null}
            {intakeMode === "EXTERNAL_URL" ? (
              <TextField
                label="External HTTPS URL"
                placeholder="https://service.bank.internal/intake"
                size="small"
                fullWidth
                required
                value={externalUrl}
                onChange={(e) => setExternalUrl(e.target.value)}
              />
            ) : null}
            <TextField
              label="Required Capabilities (comma-separated, optional)"
              placeholder="e.g. case.create, sme.loan.initiate"
              size="small"
              fullWidth
              value={requiredCapabilitiesCsv}
              onChange={(e) => setRequiredCapabilitiesCsv(e.target.value)}
            />

            <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
              <FormControl size="small" fullWidth>
                <InputLabel id="offering-form-label">Intake Form (optional)</InputLabel>
                <Select
                  labelId="offering-form-label"
                  label="Intake Form (optional)"
                  value={intakeFormKey}
                  onChange={(e) => setIntakeFormKey(String(e.target.value))}
                >
                  <MenuItem value="">None</MenuItem>
                  {formRows.map((f) => {
                    const key = String(f.form_key ?? f.key ?? f.id ?? "");
                    return <MenuItem key={key} value={key}>{String(f.name ?? key)}</MenuItem>;
                  })}
                </Select>
              </FormControl>
              <FormControl size="small" fullWidth>
                <InputLabel id="offering-sla-label">SLA Policy (optional)</InputLabel>
                <Select
                  labelId="offering-sla-label"
                  label="SLA Policy (optional)"
                  value={slaPolicyRef}
                  onChange={(e) => setSlaPolicyRef(String(e.target.value))}
                >
                  <MenuItem value="">None</MenuItem>
                  {slaRows.map((s) => {
                    const ref = String(s.policy_ref ?? s.id ?? "");
                    return <MenuItem key={ref} value={ref}>{ref}</MenuItem>;
                  })}
                </Select>
              </FormControl>
            </Stack>

            <TextField
              label="Document Requirements (JSON array)"
              size="small"
              fullWidth
              multiline
              minRows={3}
              value={docReqJson}
              onChange={(e) => setDocReqJson(e.target.value)}
              inputProps={{ style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
            />
          </Stack>
        </DialogContent>
        <DialogActions sx={{ px: 3, py: 2 }}>
          <Button onClick={() => setDialogMode(null)}>Cancel</Button>
          <Button variant="contained" onClick={() => void (dialogMode === "create" ? createOffering() : addDraftVersion())}>
            {dialogMode === "create" ? "Create Offering" : "Add Draft Version"}
          </Button>
        </DialogActions>
      </Dialog>
    </Stack>
  );
}
