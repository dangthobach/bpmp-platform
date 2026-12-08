import { Suspense, lazy, useEffect, useMemo, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Chip,
  ConfirmDialog,
  LoadingPanel,
  OdsErrorBoundary,
  Paper,
  SectionCard,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
  translate,
} from "@ods/shared-ui";
import { commandKey, isRecord, rows, send } from "./api";
import { ArtifactWorkspace } from "./ArtifactWorkspace";
import type { ModelerDiagnosticItem } from "./modeler/BpmnJsModeler";
import { DEFAULT_CMMN_XML } from "./modeler/CmmnJsModeler";
import { detectBpmnDialect } from "./modeler/dialectDetector";
import { BpmnCompareModal, type ComparableBpmnSource } from "./modeler/BpmnCompareModal";
import { KeywordProfilesModal, type ProcessModelSummaryOption, type ProjectSummaryOption } from "./KeywordProfilesModal";

const LazyBpmnJsModeler = lazy(() => import("./modeler/BpmnJsModeler").then((m) => ({ default: m.BpmnJsModeler })));
const LazyCmmnJsModeler = lazy(() => import("./modeler/CmmnJsModeler").then((m) => ({ default: m.CmmnJsModeler })));

interface ConversionReportItem {
  sourceDialect: string;
  elementId?: string;
  mapping: string;
  severity: "INFO" | "WARNING" | "ERROR";
}

const starterBpmn = '<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="new-process"><bpmn:startEvent id="start"/><bpmn:endEvent id="end"/><bpmn:sequenceFlow id="start-to-end" sourceRef="start" targetRef="end"/></bpmn:process></bpmn:definitions>';
type Notice = { kind: "status" | "alert"; text: string };

function extractBpmnProcessMeta(xmlText: string, fileName: string): { key: string; name: string } {
  const procMatch = xmlText.match(/<(?:\w+:)?process\b([^>]*)>/i);
  const attrs = procMatch?.[1] ?? "";
  const idMatch = attrs.match(/\bid\s*=\s*(?:"([^"]+)"|'([^']+)')/i);
  const nameMatch = attrs.match(/\bname\s*=\s*(?:"([^"]+)"|'([^']+)')/i);
  const fallbackKey = fileName.replace(/\.(bpmn|xml)$/i, "").replace(/[^a-zA-Z0-9_-]+/g, "-").toLowerCase() || "imported-process";
  const key = (idMatch?.[1] ?? idMatch?.[2] ?? fallbackKey).trim();
  const name = (nameMatch?.[1] ?? nameMatch?.[2] ?? key).trim();
  return { key, name };
}

function deploymentColor(status: string): "success" | "error" | "warning" | "default" {
  if (status === "ACTIVE") return "success";
  if (status === "FAILED") return "error";
  if (status === "ROLLED_BACK" || status === "CANCELLED") return "warning";
  return "default";
}

function extractCmmnCaseMeta(xmlText: string): { key: string; name: string } {
  const caseTag = xmlText.match(/<(?:[a-zA-Z0-9_-]+:)?case\b([^>]*)>/i);
  const attrs = caseTag?.[1] ?? "";
  const idMatch = attrs.match(/\bid\s*=\s*(?:"([^"]+)"|'([^']+)')/i);
  const nameMatch = attrs.match(/\bname\s*=\s*(?:"([^"]+)"|'([^']+)')/i);
  const key = (idMatch?.[1] ?? idMatch?.[2] ?? "case-model-1").trim();
  const name = (nameMatch?.[1] ?? nameMatch?.[2] ?? key).trim();
  return { key, name };
}

export function AuthoringWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [artifact, setArtifact] = useState<"process" | "case" | "decision" | "form">("process");
  const [caseXml, setCaseXml] = useState<string>(DEFAULT_CMMN_XML);
  const [caseModelKey, setCaseModelKey] = useState<string>("");
  const [caseModelName, setCaseModelName] = useState<string>("");
  const [caseSaving, setCaseSaving] = useState<boolean>(false);
  const [caseFeedback, setCaseFeedback] = useState<{ kind: "status" | "alert"; text: string } | null>(null);

  async function saveStandaloneCaseModel(nextXml: string): Promise<void> {
    setCaseSaving(true);
    setCaseFeedback(null);
    try {
      const meta = extractCmmnCaseMeta(nextXml);
      const modelKey = caseModelKey.trim() || meta.key;
      const name = caseModelName.trim() || meta.name;
      const res = await platform.callApi<{ case_model?: { id?: string; model_key?: string }; id?: string }>({
        method: "POST",
        path: "/v1/authoring/case-models",
        idempotencyKey: crypto.randomUUID(),
        body: {
          model_key: modelKey,
          name,
          cmmn_xml: nextXml,
          ...(platform.activeProjectId ? { project_id: platform.activeProjectId } : {}),
        },
      });
      if (!res.ok) {
        setCaseFeedback({
          kind: "alert",
          text: `Lưu mô hình CMMN thất bại: ${res.problem.title} (${res.problem.code}, HTTP ${res.problem.status}).`,
        });
        return;
      }
      setCaseXml(nextXml);
      const savedId = res.data.case_model?.id ?? res.data.id ?? modelKey;
      setCaseFeedback({
        kind: "status",
        text: `Đã lưu mô hình CMMN "${name}" (${savedId}) lên Authoring Service (${res.requestId}).`,
      });
    } finally {
      setCaseSaving(false);
    }
  }

  return (
    <Stack spacing={2}>
      <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
        <Button type="button" size="small" variant={artifact === "process" ? "contained" : "outlined"} onClick={() => setArtifact("process")}>
          BPMN process
        </Button>
        <Button type="button" size="small" variant={artifact === "case" ? "contained" : "outlined"} onClick={() => setArtifact("case")}>
          CMMN case
        </Button>
        <Button type="button" size="small" variant={artifact === "decision" ? "contained" : "outlined"} onClick={() => setArtifact("decision")}>
          DMN decision
        </Button>
        <Button type="button" size="small" variant={artifact === "form" ? "contained" : "outlined"} onClick={() => setArtifact("form")}>
          Forms
        </Button>
      </Stack>

      {artifact === "process" ? <ProcessWorkspace platform={platform} /> : null}
      {artifact === "case" ? (
        <Stack spacing={1.5}>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5}>
            <TextField
              size="small"
              label="Case Model Key"
              placeholder="e.g. Case_1"
              value={caseModelKey}
              onChange={(e) => setCaseModelKey(e.target.value)}
            />
            <TextField
              size="small"
              label="Case Model Name"
              placeholder="e.g. Corporate Credit Case"
              value={caseModelName}
              onChange={(e) => setCaseModelName(e.target.value)}
            />
          </Stack>
          {caseFeedback ? (
            <Alert severity={caseFeedback.kind === "alert" ? "error" : "success"} onClose={() => setCaseFeedback(null)}>
              {caseFeedback.text}
            </Alert>
          ) : null}
          <OdsErrorBoundary fallbackTitle="Lỗi hiển thị trình vẽ CMMN">
            <Suspense fallback={<LoadingPanel label="Đang tải CMMN-js Modeler..." />}>
              <LazyCmmnJsModeler
                xml={caseXml}
                onChange={setCaseXml}
                onSaveCaseModel={saveStandaloneCaseModel}
                saving={caseSaving}
              />
            </Suspense>
          </OdsErrorBoundary>
        </Stack>
      ) : null}
      {artifact === "decision" ? <ArtifactWorkspace platform={platform} kind="decision" /> : null}
      {artifact === "form" ? <ArtifactWorkspace platform={platform} kind="form" /> : null}
    </Stack>
  );
}

function ProcessWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [selectedProjectId, setSelectedProjectId] = useState(platform.activeProjectId ?? "");
  useEffect(() => {
    if (platform.activeProjectId !== undefined && platform.activeProjectId !== selectedProjectId) {
      setSelectedProjectId(platform.activeProjectId);
    }
  }, [platform.activeProjectId]);
  const selectProject = (pid: string) => {
    setSelectedProjectId(pid);
    platform.setActiveProjectId?.(pid);
  };
  const [projectSearch, setProjectSearch] = useState("");
  const [newProjectKey, setNewProjectKey] = useState("");
  const [newProjectName, setNewProjectName] = useState("");
  const [newProjectDesc, setNewProjectDesc] = useState("");
  const [showCreateProject, setShowCreateProject] = useState(false);
  const [showKeywordProfiles, setShowKeywordProfiles] = useState(false);
  const [keywordProfilesScoped, setKeywordProfilesScoped] = useState(false);
  const [compareOpen, setCompareOpen] = useState(false);
  const [compareMode, setCompareMode] = useState<"versions" | "models">("versions");
  const [confirmRollbackId, setConfirmRollbackId] = useState<string | null>(null);

  const [modelId, setModelId] = useState("");
  const [xml, setXml] = useState(starterBpmn);
  const [cmmnXml, setCmmnXml] = useState<string>(DEFAULT_CMMN_XML);
  const [cmmnSaving, setCmmnSaving] = useState<boolean>(false);
  const [editorMode, setEditorMode] = useState<"bpmnjs" | "cmmnjs" | "source">("bpmnjs");
  const [conversionReport, setConversionReport] = useState<ConversionReportItem[]>([]);
  const [showCreateModel, setShowCreateModel] = useState(false);
  const [modelKey, setModelKey] = useState("");
  const [modelName, setModelName] = useState("");
  const createImportInputRef = useRef<HTMLInputElement | null>(null);
  const updateDraftInputRef = useRef<HTMLInputElement | null>(null);
  const [versionTag, setVersionTag] = useState("");
  const [summary, setSummary] = useState("");
  const [versionId, setVersionId] = useState("");
  const [deploymentId, setDeploymentId] = useState("");
  const [environment, setEnvironment] = useState("stage");
  const [notice, setNotice] = useState<Notice | null>(null);
  const retry = useRef(new Map<string, { digest: string; key: string }>());

  const projectsSwr = useSWR(
    ["studio-projects", projectSearch],
    async () => send(platform.callApi, "GET", `/v1/authoring/projects?page_size=100${projectSearch.trim() ? `&search=${encodeURIComponent(projectSearch.trim())}` : ""}`),
  );
  const modelsPath = selectedProjectId
    ? `/v1/authoring/process-models?page_size=50&project_id=${encodeURIComponent(selectedProjectId)}`
    : "/v1/authoring/process-models?page_size=50";
  const models = useSWR(["studio-process-models", selectedProjectId], async () => send(platform.callApi, "GET", modelsPath));
  const detail = useSWR(modelId ? ["studio-process-model", modelId] : null, async () => send(platform.callApi, "GET", `/v1/authoring/process-models/${encodeURIComponent(modelId)}`));
  const readiness = useSWR(modelId ? ["studio-process-readiness", modelId] : null, async () => send(platform.callApi, "GET", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/readiness`));
  const versions = useSWR(modelId ? ["studio-process-versions", modelId] : null, async () => send(platform.callApi, "GET", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/versions?page_size=50`));
  const deployments = useSWR(modelId ? ["studio-process-deployments", modelId] : null, async () => send(platform.callApi, "GET", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/deployments?page_size=50`));
  const deployment = useSWR(
    deploymentId ? ["studio-deployment", deploymentId] : null,
    async () => send(platform.callApi, "GET", `/v1/authoring/deployments/${encodeURIComponent(deploymentId)}`),
    {
      refreshInterval: (latest) => {
        if (!latest?.ok || !isRecord(latest.data)) return latest ? 0 : 2_000;
        const value = isRecord(latest.data.deployment) ? latest.data.deployment : latest.data;
        return ["ACTIVE", "FAILED", "ROLLED_BACK", "SUPERSEDED", "CANCELLED"].includes(String(value.status)) ? 0 : 2_000;
      },
    },
  );

  const detailData = detail.data?.ok ? detail.data.data : undefined;
  const model = isRecord(detailData) && isRecord(detailData.model) ? detailData.model : {};
  const draft = isRecord(detailData) && isRecord(detailData.draft) ? detailData.draft : {};

  useEffect(() => {
    if (typeof draft.bpmn_xml === "string" && draft.bpmn_xml.trim()) {
      setXml(draft.bpmn_xml);
    }
  }, [modelId, draft.revision, draft.bpmn_xml]);

  const projectRows = useMemo(() => (projectsSwr.data?.ok ? rows(projectsSwr.data.data, "projects") : []), [projectsSwr.data]);
  const modelRows = useMemo(() => (models.data?.ok ? rows(models.data.data, "models") : []), [models.data]);
  const versionRows = useMemo(() => (versions.data?.ok ? rows(versions.data.data, "versions") : []), [versions.data]);
  const deploymentRows = useMemo(() => (deployments.data?.ok ? rows(deployments.data.data, "deployments") : []), [deployments.data]);

  const projectOptions = useMemo<ProjectSummaryOption[]>(
    () =>
      projectRows.map((p) => ({
        id: String(p.id ?? ""),
        project_key: String(p.project_key ?? ""),
        name: String(p.name ?? p.project_key ?? ""),
      })),
    [projectRows],
  );

  const modelOptions = useMemo<ProcessModelSummaryOption[]>(
    () =>
      modelRows.map((m) => ({
        id: String(m.id ?? ""),
        model_key: String(m.model_key ?? ""),
        name: String(m.name ?? m.model_key ?? ""),
        project_id: typeof m.project_id === "string" ? m.project_id : "",
      })),
    [modelRows],
  );

  const draftDiagnostics = useMemo<ModelerDiagnosticItem[]>(() => {
    if (!Array.isArray(draft.diagnostics)) return [];
    return draft.diagnostics.map((d: unknown) => {
      const rec = isRecord(d) ? d : {};
      return {
        code: String(rec.code ?? "DIAG"),
        severity: String(rec.severity ?? "ERROR"),
        message: String(rec.message ?? ""),
        element_id: typeof rec.element_id === "string" ? rec.element_id : undefined,
        line: typeof rec.line === "number" ? rec.line : undefined,
        column: typeof rec.column === "number" ? rec.column : undefined,
      };
    });
  }, [draft.diagnostics]);

  const compareSources = useMemo<ComparableBpmnSource[]>(() => {
    if (compareMode === "models") {
      return modelRows.map((m) => {
        const id = String(m.id ?? "");
        const label = `${String(m.name ?? m.model_key ?? id)} (${String(m.model_key ?? "")})`;
        if (id === modelId) {
          return { id, label: `${label} [Đang mở]`, xml };
        }
        return {
          id,
          label,
          loadXml: async () => {
            const res = await send(platform.callApi, "GET", `/v1/authoring/process-models/${encodeURIComponent(id)}`);
            if (!res.ok || !isRecord(res.data) || !isRecord(res.data.draft)) return "";
            return String(res.data.draft.bpmn_xml ?? "");
          },
        };
      });
    }
    const list: ComparableBpmnSource[] = [
      { id: "current-draft", label: `Draft hiện tại (rev ${String(draft.revision ?? 1)})`, xml },
    ];
    for (const v of versionRows) {
      const vid = String(v.id ?? "");
      list.push({
        id: vid,
        label: `v${String(v.version_num ?? "")}${v.version_tag ? ` (${String(v.version_tag)})` : ""}`,
        loadXml: async () => {
          const res = await send(
            platform.callApi,
            "GET",
            `/v1/authoring/process-models/${encodeURIComponent(modelId)}/versions/${encodeURIComponent(vid)}`,
          );
          if (!res.ok || !isRecord(res.data) || !isRecord(res.data.version)) return "";
          return String(res.data.version.bpmn_xml ?? "");
        },
      });
    }
    return list;
  }, [compareMode, modelRows, modelId, xml, draft.revision, versionRows, platform.callApi]);

  async function createProject(): Promise<void> {
    if (!newProjectKey.trim() || !newProjectName.trim()) return;
    const res = await send<{ project?: { id?: string } }>(
      platform.callApi,
      "POST",
      "/v1/authoring/projects",
      {
        project_key: newProjectKey.trim(),
        name: newProjectName.trim(),
        description: newProjectDesc.trim(),
      },
      commandKey(),
    );
    if (!res.ok) {
      setNotice({ kind: "alert", text: `${res.problem.title} (${res.problem.code}, HTTP ${res.problem.status}).` });
      return;
    }
    if (res.data.project?.id) setSelectedProjectId(res.data.project.id);
    setNewProjectKey("");
    setNewProjectName("");
    setNewProjectDesc("");
    setShowCreateProject(false);
    setNotice({ kind: "status", text: `Project đã được tạo (${res.requestId}).` });
    await projectsSwr.mutate();
  }

  async function run(name: string, method: "POST" | "PUT", path: string, body: unknown, stableKey?: string): Promise<boolean> {
    const fingerprint = JSON.stringify({ method, path, body });
    const previous = retry.current.get(path);
    const key = stableKey ?? (previous?.digest === fingerprint ? previous.key : commandKey());
    retry.current.set(path, { digest: fingerprint, key });
    const result = await send(platform.callApi, method, path, body, key);
    if (!result.ok) {
      setNotice({ kind: "alert", text: `${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}, request ${result.requestId}). ${result.problem.status === 409 ? "Reload the current revision before continuing." : "For uncertain timeouts, reconcile the latest resource state before retrying."}` });
      if (result.problem.status === 409) { retry.current.delete(path); await detail.mutate(); await models.mutate(); }
      return false;
    }
    retry.current.delete(path);
    setNotice({ kind: "status", text: `${name === "Deployment" ? "Deployment command accepted; activation is asynchronous" : `${name} succeeded`} (${result.requestId}).` });
    return true;
  }

  async function createModel(): Promise<void> {
    if (!modelKey.trim() || !modelName.trim()) return;
    const path = "/v1/authoring/process-models";
    const safeKey = modelKey.trim().replace(/[^a-zA-Z0-9_-]/g, "_");
    const safeName = modelName.trim().replace(/[<>&"]/g, "");
    const canonicalEmptyXml = `<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
                  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
                  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
                  xmlns:di="http://www.omg.org/spec/DD/20100524/DI"
                  xmlns:bpmp="urn:bpmp:bpmn:v1"
                  id="Definitions_${safeKey}"
                  targetNamespace="urn:bpmp:bpmn:v1">
  <bpmn:process id="${safeKey}" name="${safeName}" isExecutable="true">
    <bpmn:startEvent id="StartEvent_1" name="Start"><bpmn:outgoing>Flow_1</bpmn:outgoing></bpmn:startEvent>
    <bpmn:endEvent id="EndEvent_1" name="End"><bpmn:incoming>Flow_1</bpmn:incoming></bpmn:endEvent>
    <bpmn:sequenceFlow id="Flow_1" sourceRef="StartEvent_1" targetRef="EndEvent_1" />
  </bpmn:process>
  <bpmndi:BPMNDiagram id="BPMNDiagram_1">
    <bpmndi:BPMNPlane id="BPMNPlane_1" bpmnElement="${safeKey}">
      <bpmndi:BPMNShape id="StartEvent_1_di" bpmnElement="StartEvent_1"><dc:Bounds x="180" y="160" width="36" height="36" /></bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="EndEvent_1_di" bpmnElement="EndEvent_1"><dc:Bounds x="340" y="160" width="36" height="36" /></bpmndi:BPMNShape>
      <bpmndi:BPMNEdge id="Flow_1_di" bpmnElement="Flow_1"><di:waypoint x="216" y="178" /><di:waypoint x="340" y="178" /></bpmndi:BPMNEdge>
    </bpmndi:BPMNPlane>
  </bpmndi:BPMNDiagram>
</bpmn:definitions>`;
    const initialXml = xml.trim() ? xml : canonicalEmptyXml;
    const body = {
      model_key: modelKey.trim(),
      name: modelName.trim(),
      initial_bpmn_xml: initialXml,
      ...(selectedProjectId ? { project_id: selectedProjectId } : {}),
    };
    const fingerprint = JSON.stringify({ method: "POST", path, body });
    const previous = retry.current.get(path);
    const key = previous?.digest === fingerprint ? previous.key : commandKey();
    retry.current.set(path, { digest: fingerprint, key });
    const result = await send<{ model?: { id?: string } }>(platform.callApi, "POST", path, body, key);
    if (!result.ok) {
      setNotice({ kind: "alert", text: `${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}). ${result.problem.status === 409 ? "Reload before creating another model." : "Retrying unchanged input reuses the same command identity."}` });
      if (result.problem.status === 409) retry.current.delete(path);
      return;
    }
    retry.current.delete(path);
    const createdId = result.data.model?.id;
    if (createdId) setModelId(createdId);
    setXml(initialXml);
    setModelKey("");
    setModelName("");
    setNotice({ kind: "status", text: `Process model created (${result.requestId}).` });
    await models.mutate();
  }

  async function saveDraft(overrideXml?: string): Promise<void> {
    const nextXml = overrideXml ?? xml;
    if (!modelId) {
      throw new Error("Vui lòng chọn hoặc tạo một Process Model trước khi lưu nháp lên Authoring Service.");
    }
    const revision = Number(draft.revision);
    if (!Number.isSafeInteger(revision) || revision < 1) {
      throw new Error("Không xác định được revision hiện tại của bản nháp.");
    }
    const body = { expected_revision: revision, bpmn_xml: nextXml, ...(typeof draft.base_version_id === "string" && draft.base_version_id ? { base_version_id: draft.base_version_id } : {}) };
    const fingerprint = JSON.stringify(body);
    const previous = retry.current.get("save");
    const key = previous?.digest === fingerprint ? previous.key : commandKey();
    retry.current.set("save", { digest: fingerprint, key });
    const ok = await run("Draft save", "PUT", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/draft`, body, key);
    if (ok) {
      retry.current.delete("save");
      setXml(nextXml);
      await Promise.all([detail.mutate(), models.mutate()]);
    } else {
      throw new Error("Lưu bản nháp thất bại; xem thông báo lỗi phía trên.");
    }
  }

  async function handleImportBpmnFile(event: ChangeEvent<HTMLInputElement>, mode: "create-or-load" | "update-draft"): Promise<void> {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    const text = await file.text();
    const dialect = detectBpmnDialect(text);
    if (!dialect.ok) {
      setNotice({ kind: "alert", text: `${dialect.conflictCode}: ${dialect.conflictDetail}` });
      return;
    }
    const meta = extractBpmnProcessMeta(text, file.name);
    setXml(text);
    setEditorMode("bpmnjs");
    setConversionReport([
      {
        sourceDialect: dialect.label,
        mapping: dialect.dialect === "bpmp"
          ? "Canonical urn:bpmp:bpmn:v1 — không cần chuyển đổi."
          : `Phát hiện dialect ${dialect.label} — trình biên dịch Standard sẽ ánh xạ sang canonical WIR.`,
        severity: dialect.dialect === "bpmp" ? "INFO" : "WARNING",
      },
    ]);

    if (mode === "update-draft" && modelId && draft.revision) {
      try {
        await saveDraft(text);
        await validateDraft();
        setNotice({ kind: "status", text: `Đã import "${file.name}" (${dialect.label}), lưu Draft rev ${Number(draft.revision) + 1} và chạy biên dịch kiểm tra.` });
      } catch {
        // Error notice already shown by saveDraft
      }
      return;
    }

    if (!modelKey.trim()) setModelKey(meta.key);
    if (!modelName.trim()) setModelName(meta.name);
    setNotice({ kind: "status", text: `Đã nạp file "${file.name}" (${dialect.label}). Bấm "Create process model" để tạo mới hoặc "Save draft" để cập nhật.` });
  }

  async function validateDraft(): Promise<void> {
    const path = `/v1/authoring/process-models/${encodeURIComponent(modelId)}/draft/validate`;
    const result = await send<{ conversion_report?: { entries?: Array<{ element_id?: string; source_dialect?: string; message?: string; severity?: string }> } }>(
      platform.callApi,
      "POST",
      path,
      { expected_revision: Number(draft.revision), profile: "STANDARD" },
      commandKey(),
    );
    if (!result.ok) {
      setNotice({ kind: "alert", text: `${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}).` });
      return;
    }
    const entries = result.data.conversion_report?.entries;
    if (Array.isArray(entries) && entries.length > 0) {
      setConversionReport(
        entries.map((entry) => ({
          sourceDialect: String(entry.source_dialect ?? "BPMN"),
          ...(entry.element_id ? { elementId: entry.element_id } : {}),
          mapping: String(entry.message ?? ""),
          severity: entry.severity === "ERROR" ? "ERROR" : entry.severity === "WARNING" ? "WARNING" : "INFO",
        })),
      );
    }
    setNotice({ kind: "status", text: `Validation succeeded (${result.requestId}).` });
    await detail.mutate();
  }

  async function checkin(): Promise<void> {
    const revision = Number(draft.revision);
    if (!modelId || !Number.isSafeInteger(revision) || !versionTag.trim() || !summary.trim()) return;
    const digest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(xml))), (byte) => byte.toString(16).padStart(2, "0")).join("");
    const body = { expected_revision: revision, revision_digest: digest, version_tag: versionTag.trim(), summary: summary.trim() };
    if (await run("Version check-in", "POST", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/versions`, body)) {
      setVersionTag("");
      setSummary("");
      await Promise.all([detail.mutate(), versions.mutate(), models.mutate()]);
    }
  }

  async function deploy(targetModelId = modelId, targetVersionId = versionId, targetEnv = environment): Promise<void> {
    if (!targetModelId || !targetVersionId || !targetEnv.trim()) return;
    if (await run("Deployment", "POST", `/v1/authoring/process-models/${encodeURIComponent(targetModelId)}/deployments`, { process_model_version_id: targetVersionId, target_environment: targetEnv.trim() })) {
      await deployments.mutate();
    }
  }

  async function rollback(targetDeploymentId = deploymentId): Promise<void> {
    if (!targetDeploymentId) return;
    if (await run("Rollback", "POST", `/v1/authoring/deployments/${encodeURIComponent(targetDeploymentId)}/rollback`, {})) {
      await Promise.all([deployment.mutate(), deployments.mutate()]);
    }
  }

  const selectedProject = useMemo(
    () => projectRows.find((p) => String(p.id ?? "") === selectedProjectId),
    [projectRows, selectedProjectId],
  );
  const activeDeployment = useMemo(
    () => deploymentRows.find((d) => String(d.status ?? "").toUpperCase() === "ACTIVE"),
    [deploymentRows],
  );

  return (
    <Stack spacing={2}>
      <input
        ref={createImportInputRef}
        type="file"
        accept=".bpmn,.xml"
        style={{ display: "none" }}
        onChange={(e) => void handleImportBpmnFile(e, "create-or-load")}
      />
      <input
        ref={updateDraftInputRef}
        type="file"
        accept=".bpmn,.xml"
        style={{ display: "none" }}
        onChange={(e) => void handleImportBpmnFile(e, "update-draft")}
      />

      {notice ? (
        <Alert severity={notice.kind === "alert" ? "error" : "success"} role={notice.kind} onClose={() => setNotice(null)}>
          {notice.text}
        </Alert>
      ) : null}
      {models.data && !models.data.ok ? (
        <Alert severity="warning" role="alert">
          Could not load process models: {models.data.problem.code}
        </Alert>
      ) : null}

      {!modelId ? (
        /* ==================== LIST VIEW (Projects & App Models Directory) ==================== */
        <Stack spacing={2}>
          <Paper variant="outlined" sx={{ p: 1.75, borderRadius: 2.5, bgcolor: "#ffffff" }}>
            <Stack spacing={1.5}>
              <Stack direction={{ xs: "column", lg: "row" }} spacing={1.25} alignItems={{ lg: "center" }} justifyContent="space-between">
                <Stack direction="row" spacing={1} alignItems="center" sx={{ flexWrap: "wrap", rowGap: 1 }}>
                  <TextField
                    size="small"
                    placeholder="Tìm kiếm dự án..."
                    value={projectSearch}
                    onChange={(e) => setProjectSearch(e.target.value)}
                    sx={{ minWidth: 260 }}
                  />
                  <Button type="button" size="small" variant="contained" onClick={() => void projectsSwr.mutate()}>
                    Tìm kiếm
                  </Button>
                  {selectedProjectId ? (
                    <Chip
                      size="small"
                      color="success"
                      variant="outlined"
                      label={`Đang lọc: ${String(selectedProject?.name ?? selectedProject?.project_key ?? selectedProjectId)}`}
                      onDelete={() => selectProject("")}
                    />
                  ) : null}
                </Stack>

                <Stack direction="row" spacing={1} sx={{ flexShrink: 0, flexWrap: "wrap", rowGap: 0.75 }}>
                  <Button
                    type="button"
                    size="small"
                    variant="outlined"
                    disabled={modelRows.length < 2}
                    onClick={() => {
                      setCompareMode("models");
                      setCompareOpen(true);
                    }}
                  >
                    So sánh Models
                  </Button>
                  <Button
                    type="button"
                    size="small"
                    variant="outlined"
                    onClick={() => {
                      setKeywordProfilesScoped(false);
                      setShowKeywordProfiles(true);
                    }}
                  >
                    Global Config
                  </Button>
                  <Button type="button" size="small" variant="outlined" onClick={() => createImportInputRef.current?.click()}>
                    Import .bpmn file
                  </Button>
                  <Button
                    type="button"
                    size="small"
                    variant="contained"
                    onClick={() => setShowCreateProject((v) => !v)}
                  >
                    {showCreateProject ? "Đóng form" : "+ Thêm mới"}
                  </Button>
                </Stack>
              </Stack>

              {showCreateProject ? (
                <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#f8fbf9" }}>
                  <Stack spacing={1.5}>
                    <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>
                      Tạo Dự án mới (Project)
                    </Typography>
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={1} alignItems={{ sm: "center" }}>
                      <TextField size="small" label="Project key" placeholder="vd: SME" value={newProjectKey} onChange={(e) => setNewProjectKey(e.target.value)} />
                      <TextField size="small" label="Tên dự án" placeholder="vd: Khối Doanh Nghiệp SME" value={newProjectName} onChange={(e) => setNewProjectName(e.target.value)} />
                      <TextField size="small" label="Mô tả nghiệp vụ" placeholder="Các quy trình cấp tín dụng, giải ngân..." value={newProjectDesc} onChange={(e) => setNewProjectDesc(e.target.value)} sx={{ flex: 1 }} />
                      <Button type="button" size="small" variant="contained" disabled={!newProjectKey.trim() || !newProjectName.trim()} onClick={() => void createProject()}>
                        Tạo Project
                      </Button>
                    </Stack>
                  </Stack>
                </Paper>
              ) : null}
            </Stack>
          </Paper>

          {/* Projects Directory Table (Mockup Image 2) */}
          <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2.5, bgcolor: "#ffffff" }}>
            <Table size="small">
              <TableHead>
                <TableRow sx={{ bgcolor: "#f8faf9" }}>
                  <TableCell sx={{ fontWeight: 700 }}>Tên dự án</TableCell>
                  <TableCell sx={{ fontWeight: 700 }}>Mô tả nghiệp vụ</TableCell>
                  <TableCell sx={{ fontWeight: 700 }}>App Models</TableCell>
                  <TableCell sx={{ fontWeight: 700 }}>Key Profiles</TableCell>
                  <TableCell sx={{ fontWeight: 700 }}>Cập nhật</TableCell>
                  <TableCell align="right" sx={{ fontWeight: 700 }}>Thao tác</TableCell>
                </TableRow>
              </TableHead>
              <TableBody>
                {projectRows.length === 0 ? (
                  <TableRow>
                    <TableCell colSpan={6} sx={{ py: 3, textAlign: "center", color: "text.secondary" }}>
                      Chưa có dự án nào — bấm <strong>+ Thêm mới</strong> để tạo Project hoặc <strong>Import .bpmn file</strong> bên dưới.
                    </TableCell>
                  </TableRow>
                ) : (
                  projectRows.map((proj) => {
                    const pid = String(proj.id ?? "");
                    const projModels = modelRows.filter((m) => String(m.project_id ?? "") === pid);
                    const modelCount = Number(proj.process_model_count ?? projModels.length);
                    const profileCount = Number(proj.keyword_profile_count ?? 0);
                    const updatedText = typeof proj.updated_at === "string" && proj.updated_at ? proj.updated_at.slice(0, 16).replace("T", " ") : "—";
                    return (
                      <TableRow key={pid} hover selected={pid === selectedProjectId}>
                        <TableCell>
                          <Button
                            type="button"
                            size="small"
                            variant="text"
                            onClick={() => selectProject(pid === selectedProjectId ? "" : pid)}
                            sx={{ fontWeight: 750, color: "primary.main", textTransform: "none", px: 0.5 }}
                          >
                            📁 {String(proj.name ?? proj.project_key)}
                          </Button>
                        </TableCell>
                        <TableCell sx={{ color: "text.secondary", maxWidth: 360 }}>
                          {String(proj.description ?? "—")}
                        </TableCell>
                        <TableCell>
                          <Stack direction="row" spacing={0.75} alignItems="center" sx={{ flexWrap: "wrap", rowGap: 0.5 }}>
                            <Chip
                              size="small"
                              variant="outlined"
                              color={modelCount > 0 ? "success" : "default"}
                              label={`${modelCount} models`}
                            />
                            {projModels.map((m) => {
                              const mid = String(m.id ?? "");
                              return (
                                <Chip
                                  key={mid}
                                  size="small"
                                  label={String(m.model_key ?? m.name ?? mid)}
                                  onClick={() => {
                                    selectProject(pid);
                                    setModelId(mid);
                                    setNotice(null);
                                  }}
                                  sx={{ cursor: "pointer", fontWeight: 650, bgcolor: "#eef6f1", color: "primary.dark" }}
                                />
                              );
                            })}
                          </Stack>
                        </TableCell>
                        <TableCell>
                          <Button
                            type="button"
                            size="small"
                            variant="text"
                            onClick={() => {
                              selectProject(pid);
                              setKeywordProfilesScoped(true);
                              setShowKeywordProfiles(true);
                            }}
                            sx={{ textTransform: "none", color: "text.secondary" }}
                          >
                            🔑 {profileCount} profiles
                          </Button>
                        </TableCell>
                        <TableCell sx={{ fontSize: "0.8rem", color: "text.secondary" }}>
                          {updatedText}
                        </TableCell>
                        <TableCell align="right">
                          <Stack direction="row" spacing={0.5} justifyContent="flex-end">
                            <Button
                              type="button"
                              size="small"
                              variant="outlined"
                              onClick={() => {
                                selectProject(pid);
                                setShowCreateModel(true);
                              }}
                            >
                              + Model
                            </Button>
                            {projModels[0] ? (
                              <Button
                                type="button"
                                size="small"
                                variant="contained"
                                onClick={() => {
                                  selectProject(pid);
                                  setModelId(String(projModels[0].id ?? ""));
                                  setNotice(null);
                                }}
                              >
                                Mở Modeler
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

          {/* App Models Directory + Create / Import */}
          <SectionCard
            title={`App Models (${modelRows.length})`}
            subtitle={selectedProject ? `Thuộc dự án: ${String(selectedProject.name ?? selectedProject.project_key)} — bấm vào model để mở BPMN-js / CMMN-js / Visual IDE` : "Chọn một Process Model để mở Visual Modeler (bpmn-js, cmmn-js, Camunda 8 Controls, DMN 1.3) hoặc Import file .bpmn"}
          >
            <Stack spacing={1.5}>
              <Stack direction={{ xs: "column", sm: "row" }} spacing={1} alignItems={{ sm: "center" }} justifyContent="space-between">
                <Stack direction="row" spacing={1} alignItems="center" sx={{ flexWrap: "wrap", rowGap: 1 }}>
                  {models.isLoading ? <LoadingPanel label="Loading models..." /> : null}
                  {modelRows.map((item, index) => {
                    const id = String(item.id ?? index);
                    return (
                      <Button
                        key={id}
                        type="button"
                        size="small"
                        variant="outlined"
                        onClick={() => { setModelId(id); setNotice(null); }}
                        sx={{ fontWeight: 650 }}
                      >
                        {String(item.name ?? item.model_key ?? item.id)}
                      </Button>
                    );
                  })}
                </Stack>
                <Button type="button" size="small" variant="text" onClick={() => setShowCreateModel((v) => !v)}>
                  {showCreateModel ? "Ẩn form tạo Model" : "+ Tạo Process Model thủ công"}
                </Button>
              </Stack>

              {showCreateModel || modelRows.length === 0 ? (
                <Stack direction={{ xs: "column", sm: "row" }} spacing={1.25} alignItems={{ sm: "center" }}>
                  <TextField
                    size="small"
                    label="Model key"
                    placeholder="e.g. sdd-disbursement"
                    inputProps={{ "aria-label": "New model key" }}
                    value={modelKey}
                    onChange={(e) => setModelKey(e.target.value)}
                  />
                  <TextField
                    size="small"
                    label="Name"
                    placeholder="e.g. Giải ngân doanh nghiệp (SDD)"
                    inputProps={{ "aria-label": "New model name" }}
                    value={modelName}
                    onChange={(e) => setModelName(e.target.value)}
                  />
                  <Button type="button" variant="contained" size="small" disabled={!modelKey.trim() || !modelName.trim()} onClick={() => void createModel()}>
                    Create process model
                  </Button>
                  <Button type="button" variant="outlined" size="small" onClick={() => createImportInputRef.current?.click()}>
                    Import .bpmn file
                  </Button>
                </Stack>
              ) : null}
            </Stack>
          </SectionCard>
        </Stack>
      ) : (
        /* ==================== DETAIL MODELER VIEW (Mockup Image 3) ==================== */
        <Stack spacing={2}>
          <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2.5, bgcolor: "#ffffff" }}>
            <Stack spacing={1.25}>
              <Stack direction={{ xs: "column", xl: "row" }} spacing={1.25} alignItems={{ xl: "center" }} justifyContent="space-between">
                <Stack direction="row" spacing={1} alignItems="center" sx={{ flexWrap: "wrap", rowGap: 0.75 }}>
                  <Button
                    type="button"
                    size="small"
                    variant="outlined"
                    onClick={() => { setModelId(""); setNotice(null); }}
                  >
                    ← {selectedProject ? String(selectedProject.project_key ?? selectedProject.name) : "Danh sách"}
                  </Button>
                  <Typography variant="subtitle1" sx={{ fontWeight: 800 }}>
                    {String(model.name ?? model.model_key ?? modelId)}
                  </Typography>
                  <Chip size="small" variant="outlined" label={String(model.model_key ?? modelId)} />
                  <Chip
                    size="small"
                    variant="outlined"
                    color={draft.validation_status === "VALID" ? "success" : "default"}
                    label={`rev ${String(draft.revision ?? "—")}${activeDeployment ? " · ACTIVE" : ""}`}
                  />
                </Stack>

                <Stack direction="row" spacing={0.75} sx={{ flexWrap: "wrap", rowGap: 0.75 }}>
                  <Button type="button" size="small" variant={editorMode === "bpmnjs" ? "contained" : "outlined"} onClick={() => setEditorMode("bpmnjs")}>
                    BPMN-js Modeler
                  </Button>
                  <Button type="button" size="small" variant={editorMode === "cmmnjs" ? "contained" : "outlined"} onClick={() => setEditorMode("cmmnjs")}>
                    CMMN 1.1 (cmmn-js)
                  </Button>
                  <Button type="button" size="small" variant={editorMode === "source" ? "contained" : "outlined"} onClick={() => setEditorMode("source")}>
                    BPMN source
                  </Button>
                </Stack>

                <Stack direction="row" spacing={0.75} sx={{ flexWrap: "wrap", rowGap: 0.75 }}>
                  <Button type="button" size="small" variant="outlined" onClick={() => updateDraftInputRef.current?.click()}>
                    Import .bpmn
                  </Button>
                  <Button
                    type="button"
                    size="small"
                    variant="outlined"
                    onClick={() => {
                      setCompareMode("versions");
                      setCompareOpen(true);
                    }}
                  >
                    Compare Version
                  </Button>
                  <Button
                    type="button"
                    size="small"
                    variant="outlined"
                    onClick={() => {
                      setKeywordProfilesScoped(true);
                      setShowKeywordProfiles(true);
                    }}
                  >
                    Key Profiles
                  </Button>
                  <Button type="button" size="small" variant="contained" disabled={!draft.revision} onClick={() => void saveDraft().catch(() => undefined)}>
                    Save
                  </Button>
                </Stack>
              </Stack>

              {readiness.data?.ok && isRecord(readiness.data.data) && Array.isArray(readiness.data.data.checks) ? (
                <Stack direction="row" spacing={1} alignItems="center" sx={{ flexWrap: "wrap", rowGap: 0.75, pt: 0.5 }}>
                  <Typography variant="caption" color="text.secondary" sx={{ fontWeight: 700 }}>
                    Pre-Deploy Readiness:
                  </Typography>
                  {(readiness.data.data.checks as Array<Record<string, unknown>>).map((chk, idx) => {
                    const st = String(chk.status ?? "WARN");
                    const color = st === "PASS" ? "success" : st === "FAIL" ? "error" : "warning";
                    return (
                      <Chip
                        key={String(chk.key ?? idx)}
                        size="small"
                        variant="outlined"
                        color={color}
                        label={`${String(chk.label ?? chk.key)}: ${st}`}
                        title={String(chk.details ?? "")}
                      />
                    );
                  })}
                </Stack>
              ) : null}
            </Stack>
          </Paper>

          {conversionReport.length > 0 ? (
            <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2 }}>
              <Stack spacing={0.75}>
                <Stack direction="row" justifyContent="space-between" alignItems="center">
                  <Typography variant="subtitle2" fontWeight={700}>
                    Conversion Report ({conversionReport.length})
                  </Typography>
                  <Button size="small" variant="text" onClick={() => setConversionReport([])}>Đóng</Button>
                </Stack>
                {conversionReport.map((item, idx) => (
                  <Alert key={idx} severity={item.severity === "ERROR" ? "error" : item.severity === "WARNING" ? "warning" : "info"} sx={{ py: 0.25 }}>
                    <strong>{item.sourceDialect}</strong>{item.elementId ? ` · ${item.elementId}` : ""}: {item.mapping}
                  </Alert>
                ))}
              </Stack>
            </Paper>
          ) : null}

          {editorMode === "bpmnjs" ? (
            <OdsErrorBoundary fallbackTitle="Lỗi hiển thị trình vẽ BPMN">
              <Suspense fallback={<LoadingPanel label="Đang tải BPMN-js Modeler..." />}>
                <LazyBpmnJsModeler
                  xml={xml}
                  onChange={setXml}
                  diagnostics={draftDiagnostics}
                  onSaveDraft={saveDraft}
                  onValidateDraft={validateDraft}
                />
              </Suspense>
            </OdsErrorBoundary>
          ) : null}

          <ConfirmDialog
            open={confirmRollbackId !== null}
            title="Xác nhận Rollback phiên bản triển khai"
            description={`Bạn có chắc muốn rollback deployment ${confirmRollbackId ?? ""}? Quy trình sẽ quay về phiên bản hoạt động trước đó.`}
            confirmLabel={translate("vi", "common.confirm")}
            cancelLabel={translate("vi", "common.cancel")}
            destructive
            onCancel={() => setConfirmRollbackId(null)}
            onConfirm={() => {
              const target = confirmRollbackId;
              setConfirmRollbackId(null);
              if (target) void rollback(target);
            }}
          />

          {editorMode === "cmmnjs" ? (
            <OdsErrorBoundary fallbackTitle="Lỗi hiển thị trình vẽ CMMN">
              <Suspense fallback={<LoadingPanel label="Đang tải CMMN-js Modeler..." />}>
                <LazyCmmnJsModeler
                  xml={cmmnXml}
                  onChange={setCmmnXml}
                  saving={cmmnSaving}
                  onSaveCaseModel={async (nextXml) => {
                    setCmmnSaving(true);
                    try {
                      const meta = extractCmmnCaseMeta(nextXml);
                      const body = {
                        model_key: meta.key,
                        name: meta.name,
                        cmmn_xml: nextXml,
                        ...(selectedProjectId ? { project_id: selectedProjectId } : {}),
                        ...(modelId ? { process_model_id: modelId } : {}),
                      };
                      const ok = await run("CMMN case save", "POST", "/v1/authoring/case-models", body, commandKey());
                      if (ok) {
                        setCmmnXml(nextXml);
                      }
                    } finally {
                      setCmmnSaving(false);
                    }
                  }}
                />
              </Suspense>
            </OdsErrorBoundary>
          ) : null}

          {editorMode === "source" ? (
            <SectionCard title="BPMN 2.0 XML Source" subtitle="Direct OMG BPMN 2.0 XML editing">
              <TextField
                label="BPMN XML"
                multiline
                minRows={16}
                fullWidth
                size="small"
                inputProps={{ "aria-label": "BPMN XML draft", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                value={xml}
                onChange={(e) => setXml(e.target.value)}
              />
            </SectionCard>
          ) : null}
        </Stack>
      )}

      <BpmnCompareModal
        open={compareOpen}
        title={compareMode === "models" ? "So sánh 2 App Models (BPMN)" : `So sánh phiên bản — ${String(model.name ?? model.model_key ?? "")}`}
        sources={compareSources}
        onClose={() => setCompareOpen(false)}
      />

      <KeywordProfilesModal
        open={showKeywordProfiles}
        platform={platform}
        projects={projectOptions}
        models={modelOptions}
        initialProjectId={keywordProfilesScoped ? selectedProjectId : ""}
        initialModelId={keywordProfilesScoped ? modelId : ""}
        onClose={() => setShowKeywordProfiles(false)}
      />

      {/* Draft Lifecycle, Immutable Versions & Deployments Panel */}
      {modelId ? (
        <Stack spacing={2}>
          <SectionCard
            title={`Draft Lifecycle · ${String(model.model_key ?? modelId)}`}
            subtitle={`Revision ${String(draft.revision ?? "—")}${draft.validation_status ? ` · Validation: ${String(draft.validation_status)}` : ""}`}
          >
            <Stack spacing={1.5}>
              {detail.isLoading ? <LoadingPanel label="Loading draft..." /> : null}
              {detail.data && !detail.data.ok ? <Alert severity="error" role="alert">Draft read failed: {detail.data.problem.code}</Alert> : null}

              <Stack direction={{ xs: "column", md: "row" }} spacing={1.25} alignItems={{ md: "center" }} sx={{ flexWrap: "wrap" }}>
                <Button type="button" variant="contained" size="small" disabled={!draft.revision} onClick={() => void saveDraft().catch(() => undefined)}>
                  Save draft
                </Button>
                <Button type="button" variant="outlined" size="small" disabled={!draft.revision} onClick={() => updateDraftInputRef.current?.click()}>
                  Import &amp; Update Draft (.bpmn)
                </Button>
                <Button type="button" variant="outlined" size="small" disabled={!draft.revision} onClick={() => void validateDraft()}>
                  Validate draft
                </Button>
                <TextField size="small" placeholder="Version tag (e.g. v1.0)" inputProps={{ "aria-label": "Version tag" }} value={versionTag} onChange={(e) => setVersionTag(e.target.value)} />
                <TextField size="small" placeholder="Version summary" inputProps={{ "aria-label": "Version summary" }} value={summary} onChange={(e) => setSummary(e.target.value)} />
                <Button
                  type="button"
                  variant="contained"
                  color="success"
                  size="small"
                  disabled={draft.validation_status !== "VALID" || !versionTag.trim() || !summary.trim()}
                  onClick={() => void checkin()}
                >
                  Check in version
                </Button>
              </Stack>

              {isRecord(draft) && Array.isArray(draft.diagnostics) && draft.diagnostics.length > 0 ? (
                <Box component="pre" sx={{ m: 0, p: 1.5, bgcolor: "#fff8eb", border: "1px solid #f5d89a", borderRadius: 1.5, fontSize: 12, overflow: "auto" }}>
                  {JSON.stringify(draft.diagnostics, null, 2)}
                </Box>
              ) : null}
            </Stack>
          </SectionCard>

          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1fr 1fr" }, gap: 2 }}>
            <SectionCard
              title={`Immutable Versions (${versionRows.length})`}
              subtitle="1 project/model có nhiều phiên bản — chỉ duy nhất 1 phiên bản ACTIVE tại một thời điểm"
            >
              <Stack spacing={1.5}>
                {versionRows.length === 0 ? (
                  <Typography variant="body2" color="text.secondary">No checked-in versions yet.</Typography>
                ) : (
                  <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
                    <Table size="small">
                      <TableHead>
                        <TableRow>
                          <TableCell>Tag</TableCell>
                          <TableCell>Runtime</TableCell>
                          <TableCell>ID</TableCell>
                          <TableCell align="right">Deploy</TableCell>
                        </TableRow>
                      </TableHead>
                      <TableBody>
                        {(() => {
                          const activeDep = deploymentRows.find((d) => String(d.status ?? "").toUpperCase() === "ACTIVE");
                          const activeVerId = String(activeDep?.process_model_version_id ?? "");
                          return versionRows.map((v, index) => {
                            const id = String(v.id ?? index);
                            const isActive = Boolean(activeVerId && activeVerId === id);
                            return (
                              <TableRow key={id} selected={id === versionId} hover>
                                <TableCell sx={{ fontWeight: 700 }}>{String(v.version_tag ?? v.version_num ?? "Version")}</TableCell>
                                <TableCell>
                                  <Chip
                                    size="small"
                                    color={isActive ? "success" : "default"}
                                    variant={isActive ? "filled" : "outlined"}
                                    label={isActive ? "ACTIVE" : "INACTIVE"}
                                  />
                                </TableCell>
                                <TableCell sx={{ fontFamily: "monospace", fontSize: "0.78rem" }}>{id}</TableCell>
                                <TableCell align="right">
                                  <Button type="button" size="small" variant={id === versionId ? "contained" : "outlined"} onClick={() => setVersionId(id)}>
                                    Select for deploy
                                  </Button>
                                </TableCell>
                              </TableRow>
                            );
                          });
                        })()}
                      </TableBody>
                    </Table>
                  </TableContainer>
                )}
                <Stack direction="row" spacing={1} alignItems="center">
                  <TextField size="small" label="Target environment" inputProps={{ "aria-label": "Target environment" }} value={environment} onChange={(e) => setEnvironment(e.target.value)} />
                  <Button type="button" variant="contained" size="small" disabled={!versionId} onClick={() => void deploy()}>
                    Deploy selected version
                  </Button>
                </Stack>
              </Stack>
            </SectionCard>

            <SectionCard title={`Deployment History (${deploymentRows.length})`} subtitle="Inspect live activation status or rollback">
              <Stack spacing={1.5}>
                {deploymentRows.length === 0 ? (
                  <Typography variant="body2" color="text.secondary">No deployments recorded yet.</Typography>
                ) : (
                  <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
                    <Table size="small">
                      <TableHead>
                        <TableRow>
                          <TableCell>Status</TableCell>
                          <TableCell>ID</TableCell>
                          <TableCell align="right">Action</TableCell>
                        </TableRow>
                      </TableHead>
                      <TableBody>
                        {deploymentRows.map((d, index) => {
                          const id = String(d.id ?? index);
                          return (
                            <TableRow key={id} selected={id === deploymentId} hover>
                              <TableCell><Chip size="small" label={String(d.status ?? "unknown")} color={deploymentColor(String(d.status ?? ""))} /></TableCell>
                              <TableCell sx={{ fontFamily: "monospace", fontSize: "0.78rem" }}>{id}</TableCell>
                              <TableCell align="right">
                                <Button type="button" size="small" variant="outlined" onClick={() => setDeploymentId(id)}>
                                  Inspect deployment
                                </Button>
                              </TableCell>
                            </TableRow>
                          );
                        })}
                      </TableBody>
                    </Table>
                  </TableContainer>
                )}

                {deploymentId ? (
                  <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#fbfdfb" }} component="section" aria-label="Deployment detail">
                    <Stack direction="row" spacing={1} sx={{ mb: 1 }}>
                      <Button type="button" size="small" variant="outlined" onClick={() => void deployment.mutate()}>
                        Refresh deployment status
                      </Button>
                      <Button type="button" size="small" variant="outlined" color="error" onClick={() => setConfirmRollbackId(deploymentId)}>
                        Rollback this deployment
                      </Button>
                    </Stack>
                    {deployment.data && !deployment.data.ok ? <Alert severity="error" role="alert">Deployment detail failed: {deployment.data.problem.code}</Alert> : null}
                    {deployment.data?.ok ? (
                      <Box component="pre" sx={{ m: 0, p: 1.25, bgcolor: "#ffffff", borderRadius: 1.5, border: "1px solid #e5eae6", fontSize: 12, overflow: "auto", maxHeight: 220 }}>
                        {JSON.stringify(deployment.data.data, null, 2)}
                      </Box>
                    ) : null}
                  </Paper>
                ) : null}
              </Stack>
            </SectionCard>
          </Box>
        </Stack>
      ) : null}
    </Stack>
  );
}
