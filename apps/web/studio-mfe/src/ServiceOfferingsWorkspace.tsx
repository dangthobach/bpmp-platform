import { useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, Paper, Stack, Typography } from "@ods/shared-ui";
import { commandKey, isRecord, rows, send } from "./api";

interface OfferingVersion {
  id: string;
  offering_id: string;
  version_number: number;
  status: string;
  workflow_type: string;
  workflow_version: string;
  intake_form_key?: string;
  sla_policy_ref?: string;
  document_requirements?: unknown;
}

interface OfferingItem {
  id: string;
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

export function ServiceOfferingsWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [selectedId, setSelectedId] = useState("");
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [categoryCode, setCategoryCode] = useState("");
  const [workflowType, setWorkflowType] = useState("");
  const [workflowVersion, setWorkflowVersion] = useState("1");
  const [intakeFormKey, setIntakeFormKey] = useState("");
  const [slaPolicyRef, setSlaPolicyRef] = useState("");
  const [docReqJson, setDocReqJson] = useState('[]');
  const [notice, setNotice] = useState("");
  const [failure, setFailure] = useState("");

  const offerings = useSWR(["studio-offerings"], async () => send<{ offerings: OfferingItem[] }>(platform.callApi, "GET", "/v1/service-offerings?limit=50"));
  const detail = useSWR(selectedId ? ["studio-offering-detail", selectedId] : null, async () => send<OfferingDetail>(platform.callApi, "GET", `/v1/service-offerings/${encodeURIComponent(selectedId)}`));
  const processes = useSWR(["studio-offering-processes"], async () => send(platform.callApi, "GET", "/v1/authoring/process-models"));
  const forms = useSWR(["studio-offering-forms"], async () => send(platform.callApi, "GET", "/v1/authoring/forms"));
  const slaPolicies = useSWR(["studio-offering-sla"], async () => send(platform.callApi, "GET", "/v1/assignment-policies?page_size=50"));
  const datasets = useSWR(["studio-offering-mdm"], async () => send(platform.callApi, "GET", "/v1/mdm/datasets"));

  const offeringList = offerings.data?.ok ? (offerings.data.data.offerings ?? []) : [];
  const processRows = processes.data?.ok ? rows(processes.data.data, "process_models", "models", "items") : [];
  const formRows = forms.data?.ok ? rows(forms.data.data, "forms", "items") : [];
  const slaRows = slaPolicies.data?.ok ? rows(slaPolicies.data.data, "policies", "items") : [];
  const mdmRows = datasets.data?.ok ? rows(datasets.data.data, "datasets", "items") : [];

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
      code: code.trim(),
      name: name.trim(),
      description: description.trim(),
      category_code: categoryCode.trim(),
      workflow_type: workflowType.trim(),
      workflow_version: workflowVersion.trim(),
      intake_form_key: intakeFormKey.trim(),
      sla_policy_ref: slaPolicyRef.trim(),
      document_requirements: docReqs,
    }, commandKey());
    if (!res.ok) {
      setFailure(`Create offering failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setSelectedId(res.data.offering.id);
    setCode(""); setName(""); setDescription("");
    setNotice(`Service offering "${res.data.offering.code}" created.`);
    await offerings.mutate();
  }

  async function createVersion(): Promise<void> {
    if (!selectedId) return;
    setFailure(""); setNotice("");
    const docReqs = parseDocRequirements();
    if (!docReqs) return;
    if (!workflowType.trim() || !workflowVersion.trim()) {
      setFailure("Workflow type and version are required.");
      return;
    }
    const res = await send<OfferingVersion>(platform.callApi, "POST", `/v1/service-offerings/${encodeURIComponent(selectedId)}/versions`, {
      workflow_type: workflowType.trim(),
      workflow_version: workflowVersion.trim(),
      intake_form_key: intakeFormKey.trim(),
      sla_policy_ref: slaPolicyRef.trim(),
      document_requirements: docReqs,
    }, commandKey());
    if (!res.ok) {
      setFailure(`Create version failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNotice(`Created draft v${res.data.version_number}.`);
    await Promise.all([detail.mutate(), offerings.mutate()]);
  }

  async function transitionVersion(versionId: string, action: "publish" | "retire"): Promise<void> {
    if (!selectedId) return;
    setFailure(""); setNotice("");
    const res = await send<OfferingVersion>(
      platform.callApi,
      "POST",
      `/v1/service-offerings/${encodeURIComponent(selectedId)}/versions/${encodeURIComponent(versionId)}/${action}`,
      {},
      commandKey(),
    );
    if (!res.ok) {
      setFailure(`${action} failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNotice(`Version v${res.data.version_number} ${action === "publish" ? "published" : "retired"}.`);
    await Promise.all([detail.mutate(), offerings.mutate()]);
  }

  return (
    <Paper sx={{ p: 2, mt: 2 }}>
      <Typography variant="h2">Product & Service Offerings</Typography>
      <Typography color="text.secondary" sx={{ mb: 2 }}>
        Pin tenant products/services to published Process Versions, Intake Forms, SLA Policies, MDM categories and Document Requirements.
      </Typography>
      {failure ? <Typography color="error" role="alert" sx={{ mb: 1 }}>{failure}</Typography> : null}
      {notice ? <Typography color="success.main" role="status" sx={{ mb: 1 }}>{notice}</Typography> : null}

      <Stack spacing={1.5} sx={{ mb: 2 }}>
        <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap" }}>
          <input aria-label="Offering code" placeholder="Code (e.g. retail-loan)" value={code} onChange={(e) => setCode(e.target.value)} />
          <input aria-label="Offering name" placeholder="Name" value={name} onChange={(e) => setName(e.target.value)} />
          <input aria-label="Offering description" placeholder="Description" value={description} onChange={(e) => setDescription(e.target.value)} />
          <select aria-label="MDM category dataset" value={categoryCode} onChange={(e) => setCategoryCode(e.target.value)}>
            <option value="">Category (MDM optional)</option>
            {mdmRows.map((d) => {
              const c = String(d.code ?? "");
              return <option key={c} value={c}>{String(d.name ?? c)} ({c})</option>;
            })}
          </select>
        </Stack>
        <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap" }}>
          <select aria-label="Process model" value={workflowType} onChange={(e) => setWorkflowType(e.target.value)}>
            <option value="">Select Process Model</option>
            {processRows.map((p) => {
              const key = String(p.process_key ?? p.key ?? p.name ?? p.id ?? "");
              return <option key={key} value={key}>{String(p.name ?? key)} ({key})</option>;
            })}
          </select>
          <input aria-label="Workflow type manual" placeholder="or workflow_type" value={workflowType} onChange={(e) => setWorkflowType(e.target.value)} />
          <input aria-label="Workflow version" placeholder="Version (e.g. 1)" value={workflowVersion} onChange={(e) => setWorkflowVersion(e.target.value)} />
          <select aria-label="Intake form" value={intakeFormKey} onChange={(e) => setIntakeFormKey(e.target.value)}>
            <option value="">Select Intake Form (optional)</option>
            {formRows.map((f) => {
              const key = String(f.form_key ?? f.key ?? f.id ?? "");
              return <option key={key} value={key}>{String(f.name ?? key)} ({key})</option>;
            })}
          </select>
          <select aria-label="SLA assignment policy" value={slaPolicyRef} onChange={(e) => setSlaPolicyRef(e.target.value)}>
            <option value="">Select SLA Policy (optional)</option>
            {slaRows.map((s) => {
              const ref = String(s.policy_ref ?? "");
              return <option key={ref} value={ref}>{ref}</option>;
            })}
          </select>
        </Stack>
        <label>
          Document requirements JSON
          <textarea aria-label="Document requirements JSON" rows={3} value={docReqJson} onChange={(e) => setDocReqJson(e.target.value)} style={{ width: "100%" }} />
        </label>
        <Stack direction="row" spacing={1}>
          <Button type="button" variant="contained" onClick={() => void createOffering()}>Create Service Offering</Button>
          <Button type="button" variant="outlined" disabled={!selectedId} onClick={() => void createVersion()}>Add New Draft Version to Selected</Button>
        </Stack>
      </Stack>

      <Typography variant="h3" sx={{ mb: 1 }}>Configured Offerings ({offeringList.length})</Typography>
      <Stack spacing={1} sx={{ mb: 2 }}>
        {offeringList.map((item) => (
          <Box key={item.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <Box>
              <Typography fontWeight={700}>{item.name} ({item.code})</Typography>
              <Typography variant="caption" color="text.secondary">
                {item.active_version
                  ? `Active v${item.active_version.version_number} · ${item.active_version.workflow_type}@${item.active_version.workflow_version}${item.active_version.intake_form_key ? ` · form:${item.active_version.intake_form_key}` : ""}`
                  : "No active published version"}
              </Typography>
            </Box>
            <Stack direction="row" spacing={1} alignItems="center">
              <Chip size="small" color={item.status === "ACTIVE" ? "success" : "default"} label={item.status} />
              <Button size="small" variant={selectedId === item.id ? "contained" : "outlined"} onClick={() => setSelectedId(item.id)}>Inspect</Button>
            </Stack>
          </Box>
        ))}
      </Stack>

      {selectedId && detail.data?.ok && isRecord(detail.data.data) ? (
        <Box sx={{ p: 2, border: "1px solid #d7ded8", borderRadius: 1.5 }}>
          <Typography variant="h3" sx={{ mb: 1 }}>Versions for {detail.data.data.offering.name}</Typography>
          <Stack spacing={1}>
            {(detail.data.data.versions ?? []).map((v) => (
              <Box key={v.id} sx={{ p: 1, bgcolor: "#f8faf8", borderRadius: 1, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <Typography variant="body2">
                  <strong>v{v.version_number}</strong> · {v.status} · {v.workflow_type}@{v.workflow_version}
                  {v.intake_form_key ? ` · form: ${v.intake_form_key}` : ""}
                  {v.sla_policy_ref ? ` · sla: ${v.sla_policy_ref}` : ""}
                </Typography>
                <Stack direction="row" spacing={1}>
                  {v.status === "DRAFT" ? <Button size="small" variant="contained" onClick={() => void transitionVersion(v.id, "publish")}>Publish</Button> : null}
                  {v.status !== "RETIRED" ? <Button size="small" variant="outlined" onClick={() => void transitionVersion(v.id, "retire")}>Retire</Button> : null}
                </Stack>
              </Box>
            ))}
          </Stack>
        </Box>
      ) : null}
    </Paper>
  );
}
