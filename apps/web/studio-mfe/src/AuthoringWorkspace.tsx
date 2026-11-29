import { useEffect, useRef, useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Chip,
  Divider,
  EmptyState,
  KpiCard,
  LoadingPanel,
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
} from "@ods/shared-ui";
import { commandKey, isRecord, rows, send } from "./api";
import { ArtifactWorkspace } from "./ArtifactWorkspace";
import { BpmnCanvas } from "./VisualCanvas";

const starterBpmn = '<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="new-process"><bpmn:startEvent id="start"/><bpmn:endEvent id="end"/><bpmn:sequenceFlow id="start-to-end" sourceRef="start" targetRef="end"/></bpmn:process></bpmn:definitions>';
type Notice = { kind: "status" | "alert"; text: string };

function deploymentColor(status: string): "success" | "error" | "warning" | "default" {
  if (status === "ACTIVE") return "success";
  if (status === "FAILED") return "error";
  if (status === "ROLLED_BACK" || status === "CANCELLED") return "warning";
  return "default";
}

export function AuthoringWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [artifact, setArtifact] = useState<"process" | "decision" | "form">("process");

  return (
    <Stack spacing={2}>
      <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
        <Button type="button" size="small" variant={artifact === "process" ? "contained" : "outlined"} onClick={() => setArtifact("process")}>
          BPMN process
        </Button>
        <Button type="button" size="small" variant={artifact === "decision" ? "contained" : "outlined"} onClick={() => setArtifact("decision")}>
          DMN decision
        </Button>
        <Button type="button" size="small" variant={artifact === "form" ? "contained" : "outlined"} onClick={() => setArtifact("form")}>
          Forms
        </Button>
      </Stack>

      {artifact === "process" ? <ProcessWorkspace platform={platform} /> : null}
      {artifact === "decision" ? <ArtifactWorkspace platform={platform} kind="decision" /> : null}
      {artifact === "form" ? <ArtifactWorkspace platform={platform} kind="form" /> : null}
    </Stack>
  );
}

function ProcessWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [modelId, setModelId] = useState("");
  const [xml, setXml] = useState(starterBpmn);
  const [editorMode, setEditorMode] = useState<"visual" | "source">("visual");
  const [modelKey, setModelKey] = useState("");
  const [modelName, setModelName] = useState("");
  const [versionTag, setVersionTag] = useState("");
  const [summary, setSummary] = useState("");
  const [versionId, setVersionId] = useState("");
  const [deploymentId, setDeploymentId] = useState("");
  const [environment, setEnvironment] = useState("stage");
  const [notice, setNotice] = useState<Notice | null>(null);
  const retry = useRef(new Map<string, { digest: string; key: string }>());

  const models = useSWR(["studio-process-models"], async () => send(platform.callApi, "GET", "/v1/authoring/process-models?page_size=50"));
  const detail = useSWR(modelId ? ["studio-process-model", modelId] : null, async () => send(platform.callApi, "GET", `/v1/authoring/process-models/${encodeURIComponent(modelId)}`));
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
  useEffect(() => { if (typeof draft.bpmn_xml === "string") setXml(draft.bpmn_xml); }, [modelId, draft.revision, draft.bpmn_xml]);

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
    const body = { model_key: modelKey.trim(), name: modelName.trim(), initial_bpmn_xml: xml };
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
    setModelKey("");
    setModelName("");
    setNotice({ kind: "status", text: `Process model created (${result.requestId}).` });
    await models.mutate();
  }

  async function saveDraft(): Promise<void> {
    const revision = Number(draft.revision);
    if (!modelId || !Number.isSafeInteger(revision) || revision < 1) return;
    const body = { expected_revision: revision, bpmn_xml: xml, ...(typeof draft.base_version_id === "string" && draft.base_version_id ? { base_version_id: draft.base_version_id } : {}) };
    const fingerprint = JSON.stringify(body);
    const previous = retry.current.get("save");
    const key = previous?.digest === fingerprint ? previous.key : commandKey();
    retry.current.set("save", { digest: fingerprint, key });
    if (await run("Draft save", "PUT", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/draft`, body, key)) {
      retry.current.delete("save");
      await Promise.all([detail.mutate(), models.mutate()]);
    }
  }

  async function validateDraft(): Promise<void> {
    if (await run("Validation", "POST", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/draft/validate`, { expected_revision: Number(draft.revision) })) {
      await detail.mutate();
    }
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

  async function deploy(): Promise<void> {
    if (!modelId || !versionId || !environment.trim()) return;
    if (await run("Deployment", "POST", `/v1/authoring/process-models/${encodeURIComponent(modelId)}/deployments`, { process_model_version_id: versionId, target_environment: environment.trim() })) {
      await deployments.mutate();
    }
  }

  async function rollback(): Promise<void> {
    if (!deploymentId) return;
    if (await run("Rollback", "POST", `/v1/authoring/deployments/${encodeURIComponent(deploymentId)}/rollback`, {})) {
      await Promise.all([deployment.mutate(), deployments.mutate()]);
    }
  }

  const modelRows = models.data?.ok ? rows(models.data.data, "models") : [];
  const versionRows = versions.data?.ok ? rows(versions.data.data, "versions") : [];
  const deploymentRows = deployments.data?.ok ? rows(deployments.data.data, "deployments") : [];

  return (
    <Stack spacing={2.5}>
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(3, 1fr)" }, gap: 2 }}>
        <KpiCard label="Process Models" value={modelRows.length} hint="Tenant BPMN 2.0 definitions" />
        <KpiCard label="Checked-in Versions" value={versionRows.length} hint={modelId ? `Model: ${String(model.model_key ?? modelId)}` : "Select a model"} />
        <KpiCard label="Deployments" value={deploymentRows.length} hint="Immutable runtime activations" tone={deploymentRows.length > 0 ? "success" : "default"} />
      </Box>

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

      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "340px 1fr" }, gap: 2.5, alignItems: "start" }}>
        <SectionCard title="Process Models" subtitle="Draft edits use expected revisions; only checked-in versions deploy">
          <Stack spacing={2}>
            <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#fbfdfb" }}>
              <Typography variant="caption" color="text.secondary" sx={{ fontWeight: 700, textTransform: "uppercase", letterSpacing: "0.05em" }}>
                New Process Model
              </Typography>
              <Stack spacing={1.25} sx={{ mt: 1 }}>
                <TextField
                  size="small"
                  fullWidth
                  label="Model key"
                  placeholder="e.g. claims-approval"
                  inputProps={{ "aria-label": "New model key" }}
                  value={modelKey}
                  onChange={(e) => setModelKey(e.target.value)}
                />
                <TextField
                  size="small"
                  fullWidth
                  label="Name"
                  placeholder="e.g. Claims Approval"
                  inputProps={{ "aria-label": "New model name" }}
                  value={modelName}
                  onChange={(e) => setModelName(e.target.value)}
                />
                <Button type="button" variant="contained" size="small" disabled={!modelKey.trim() || !modelName.trim()} onClick={() => void createModel()}>
                  Create process model
                </Button>
              </Stack>
            </Paper>

            {models.isLoading ? <LoadingPanel label="Loading models..." /> : null}
            {!models.isLoading && modelRows.length === 0 ? (
              <EmptyState title="No process models" detail="Create a BPMN process model above or enable the authoring service." />
            ) : (
              <Stack spacing={1}>
                {modelRows.map((item, index) => {
                  const id = String(item.id ?? index);
                  const active = id === modelId;
                  return (
                    <Paper
                      key={id}
                      variant="outlined"
                      sx={{
                        p: 1.25,
                        borderRadius: 2,
                        borderColor: active ? "primary.main" : "#e5eae6",
                        bgcolor: active ? "#f1f9f4" : "#ffffff",
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 1,
                      }}
                    >
                      <Button
                        type="button"
                        variant="text"
                        size="small"
                        onClick={() => { setModelId(id); setNotice(null); }}
                        sx={{ justifyContent: "flex-start", fontWeight: 700, textAlign: "left" }}
                      >
                        {String(item.name ?? item.model_key ?? item.id)}
                      </Button>
                      <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
                        {id.slice(0, 10)}
                      </Typography>
                    </Paper>
                  );
                })}
              </Stack>
            )}
          </Stack>
        </SectionCard>

        {!modelId ? (
          <SectionCard title="BPMN Workbench" subtitle="Visual canvas, XML source editor, version check-in and deployments">
            <EmptyState
              title="Select a process model"
              detail="Choose a model from the left panel to edit its BPMN 2.0 flow, validate diagnostics, check in immutable versions, and deploy to target environments."
            />
          </SectionCard>
        ) : (
          <Stack spacing={2.5}>
            <SectionCard
              title={`Draft · ${String(model.model_key ?? modelId)}`}
              subtitle={`Revision ${String(draft.revision ?? "—")}${draft.validation_status ? ` · Validation: ${String(draft.validation_status)}` : ""}`}
              action={
                <>
                  <Button type="button" size="small" variant={editorMode === "visual" ? "contained" : "outlined"} onClick={() => setEditorMode("visual")}>
                    Visual canvas
                  </Button>
                  <Button type="button" size="small" variant={editorMode === "source" ? "contained" : "outlined"} onClick={() => setEditorMode("source")}>
                    BPMN source
                  </Button>
                </>
              }
            >
              <Stack spacing={2}>
                {detail.isLoading ? <LoadingPanel label="Loading draft..." /> : null}
                {detail.data && !detail.data.ok ? <Alert severity="error" role="alert">Draft read failed: {detail.data.problem.code}</Alert> : null}

                {editorMode === "visual" ? <BpmnCanvas source={xml} onChange={setXml} /> : null}
                {editorMode === "source" ? (
                  <TextField
                    label="BPMN XML"
                    multiline
                    minRows={12}
                    fullWidth
                    size="small"
                    inputProps={{ "aria-label": "BPMN XML draft", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                    value={xml}
                    onChange={(e) => setXml(e.target.value)}
                  />
                ) : null}

                <Divider />

                <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} alignItems={{ md: "center" }} sx={{ flexWrap: "wrap" }}>
                  <Button type="button" variant="contained" size="small" disabled={!draft.revision} onClick={() => void saveDraft()}>
                    Save draft
                  </Button>
                  <Button type="button" variant="outlined" size="small" disabled={!draft.revision} onClick={() => void validateDraft()}>
                    Validate draft
                  </Button>
                  <TextField
                    size="small"
                    placeholder="Version tag (e.g. v1.0)"
                    inputProps={{ "aria-label": "Version tag" }}
                    value={versionTag}
                    onChange={(e) => setVersionTag(e.target.value)}
                  />
                  <TextField
                    size="small"
                    placeholder="Version summary"
                    inputProps={{ "aria-label": "Version summary" }}
                    value={summary}
                    onChange={(e) => setSummary(e.target.value)}
                  />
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

            <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", md: "1fr 1fr" }, gap: 2.5 }}>
              <SectionCard title={`Immutable Versions (${versionRows.length})`} subtitle="Select a checked-in version to deploy">
                <Stack spacing={1.5}>
                  {versionRows.length === 0 ? (
                    <Typography variant="body2" color="text.secondary">No checked-in versions yet.</Typography>
                  ) : (
                    <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
                      <Table size="small">
                        <TableHead>
                          <TableRow>
                            <TableCell>Tag</TableCell>
                            <TableCell>ID</TableCell>
                            <TableCell align="right">Deploy</TableCell>
                          </TableRow>
                        </TableHead>
                        <TableBody>
                          {versionRows.map((v, index) => {
                            const id = String(v.id ?? index);
                            return (
                              <TableRow key={id} selected={id === versionId} hover>
                                <TableCell sx={{ fontWeight: 700 }}>{String(v.version_tag ?? v.version_num ?? "Version")}</TableCell>
                                <TableCell sx={{ fontFamily: "monospace", fontSize: "0.78rem" }}>{id}</TableCell>
                                <TableCell align="right">
                                  <Button type="button" size="small" variant={id === versionId ? "contained" : "outlined"} onClick={() => setVersionId(id)}>
                                    Select for deploy
                                  </Button>
                                </TableCell>
                              </TableRow>
                            );
                          })}
                        </TableBody>
                      </Table>
                    </TableContainer>
                  )}
                  <Stack direction="row" spacing={1} alignItems="center">
                    <TextField
                      size="small"
                      label="Target environment"
                      inputProps={{ "aria-label": "Target environment" }}
                      value={environment}
                      onChange={(e) => setEnvironment(e.target.value)}
                    />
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
                        <Button type="button" size="small" variant="outlined" color="error" onClick={() => void rollback()}>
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
        )}
      </Box>
    </Stack>
  );
}
