import { useEffect, useRef, useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Divider,
  EmptyState,
  LoadingPanel,
  Paper,
  SectionCard,
  Stack,
  TextField,
  Typography,
} from "@ods/shared-ui";
import { commandKey, isRecord, rows, send } from "./api";

type ArtifactKind = "decision" | "form";
const definitions = {
  decision: {
    title: "DMN Decision Models",
    list: "/v1/authoring/decision-models?page_size=50",
    collection: "/v1/authoring/decision-models",
    xmlField: "dmn_xml",
    initialField: "initial_dmn_xml",
    initial: '<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/" id="decisions"/>',
  },
  form: {
    title: "Intake & Task Forms",
    list: "/v1/authoring/forms?page_size=50",
    collection: "/v1/authoring/forms",
    xmlField: "schema_json",
    initialField: "schema_json",
    initial: '{\n  "type": "object",\n  "properties": {}\n}',
  },
} as const;
const emptyUISchema = '{\n  "type": "VerticalLayout",\n  "elements": []\n}';

export function ArtifactWorkspace({ platform, kind }: { platform: PlatformServices; kind: ArtifactKind }): ReactNode {
  const definition = definitions[kind];
  const [artifactId, setArtifactId] = useState("");
  const [key, setKey] = useState("");
  const [name, setName] = useState("");
  const [editor, setEditor] = useState<string>(definition.initial);
  const [uiSchema, setUISchema] = useState(emptyUISchema);
  const [tag, setTag] = useState("");
  const [summary, setSummary] = useState("");
  const [notice, setNotice] = useState("");
  const [failure, setFailure] = useState("");
  const retries = useRef(new Map<string, { fingerprint: string; key: string }>());

  const projectId = platform.activeProjectId ?? "";
  const listUrl = projectId ? `${definition.list}&project_id=${encodeURIComponent(projectId)}` : definition.list;
  const list = useSWR(["studio-artifacts", kind, projectId], async () => send(platform.callApi, "GET", listUrl));
  const detailPath = `${definition.collection}/${encodeURIComponent(artifactId)}`;
  const detail = useSWR(artifactId ? ["studio-artifact", kind, artifactId] : null, async () => send(platform.callApi, "GET", detailPath));
  const versions = useSWR(artifactId ? ["studio-artifact-versions", kind, artifactId] : null, async () => send(platform.callApi, "GET", `${detailPath}/versions?page_size=50`));

  const detailRecord = detail.data?.ok && isRecord(detail.data.data) ? detail.data.data : {};
  const artifact = isRecord(detailRecord[kind === "decision" ? "model" : "form"]) ? detailRecord[kind === "decision" ? "model" : "form"] as Record<string, unknown> : {};
  const draft = isRecord(detailRecord.draft) ? detailRecord.draft : {};
  const expectedRevision = Number(kind === "form" ? artifact.revision : draft.revision);
  const items = list.data?.ok ? rows(list.data.data, kind === "decision" ? "models" : "forms") : [];
  const versionItems = versions.data?.ok ? rows(versions.data.data, "versions") : [];

  useEffect(() => {
    const source = kind === "decision" ? draft.dmn_xml : draft.schema_json;
    if (typeof source === "string") setEditor(source);
    if (kind === "form" && typeof draft.ui_schema_json === "string") setUISchema(draft.ui_schema_json);
    if (typeof artifact.name === "string") setName(artifact.name);
  }, [kind, artifactId, draft.revision, draft.dmn_xml, draft.schema_json, draft.ui_schema_json, artifact.name]);

  async function command(method: "POST" | "PUT", path: string, body: unknown, label: string): Promise<boolean> {
    setNotice(""); setFailure("");
    const fingerprint = JSON.stringify({ method, path, body });
    const old = retries.current.get(path);
    const requestKey = old?.fingerprint === fingerprint ? old.key : commandKey();
    retries.current.set(path, { fingerprint, key: requestKey });
    const result = await send(platform.callApi, method, path, body, requestKey);
    if (!result.ok) {
      if (result.problem.status === 409) retries.current.delete(path);
      setFailure(`${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}, request ${result.requestId}). ${result.problem.status === 409 ? "Reload the latest revision before editing." : "Retry unchanged input to reuse the same command identity."}`);
      if (result.problem.status === 409) { await detail.mutate(); await list.mutate(); }
      return false;
    }
    retries.current.delete(path);
    setNotice(`${label} succeeded (${result.requestId}).`);
    return true;
  }

  async function create(): Promise<void> {
    if (!key.trim() || !name.trim()) return;
    const path = definition.collection;
    const body = kind === "decision"
      ? { model_key: key.trim(), name: name.trim(), initial_dmn_xml: editor }
      : { form_key: key.trim(), name: name.trim(), schema_json: editor, ui_schema_json: uiSchema };
    const fingerprint = JSON.stringify({ method: "POST", path, body });
    const previous = retries.current.get(path);
    const requestKey = previous?.fingerprint === fingerprint ? previous.key : commandKey();
    retries.current.set(path, { fingerprint, key: requestKey });
    const result = await send<Record<string, unknown>>(platform.callApi, "POST", path, body, requestKey);
    if (!result.ok) { if (result.problem.status === 409) retries.current.delete(path); setFailure(`${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}).`); return; }
    retries.current.delete(path);
    const record = isRecord(result.data[kind === "decision" ? "model" : "form"]) ? result.data[kind === "decision" ? "model" : "form"] as Record<string, unknown> : {};
    if (typeof record.id === "string") setArtifactId(record.id);
    setKey("");
    setNotice(`${kind === "decision" ? "Decision model" : "Form"} created (${result.requestId}).`);
    await list.mutate();
  }

  async function save(): Promise<void> {
    const revision = expectedRevision;
    if (!artifactId || !Number.isSafeInteger(revision) || revision < 1) return;
    if (kind === "form") {
      try { JSON.parse(editor); JSON.parse(uiSchema); } catch { setFailure("Schema and UI schema must both be valid JSON before saving."); return; }
    }
    const path = `${detailPath}/draft`;
    const body = kind === "decision"
      ? { expected_revision: revision, dmn_xml: editor }
      : { expected_revision: revision, name: name.trim() || String(artifact.name ?? ""), schema_json: editor, ui_schema_json: uiSchema };
    if (await command("PUT", path, body, "Draft save")) await Promise.all([detail.mutate(), list.mutate()]);
  }

  async function validate(): Promise<void> {
    const revision = expectedRevision;
    if (!artifactId || !Number.isSafeInteger(revision) || revision < 1) return;
    if (kind === "form") { try { JSON.parse(editor); JSON.parse(uiSchema); } catch { setFailure("Schema and UI schema must both be valid JSON before validation."); return; } }
    if (await command("POST", `${detailPath}/draft/validate`, { expected_revision: revision }, "Draft validation")) await detail.mutate();
  }

  async function checkin(): Promise<void> {
    const revision = expectedRevision;
    if (!artifactId || !Number.isSafeInteger(revision) || revision < 1 || !tag.trim() || !summary.trim()) return;
    const digestText = kind === "decision" ? editor : `${editor}\n${uiSchema}`;
    const digest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(digestText))), (byte) => byte.toString(16).padStart(2, "0")).join("");
    const body = { expected_revision: revision, revision_digest: digest, version_tag: tag.trim(), summary: summary.trim() };
    if (await command("POST", `${detailPath}/versions`, body, kind === "decision" ? "Version check-in" : "Form publish")) {
      setTag(""); setSummary("");
      await Promise.all([detail.mutate(), versions.mutate(), list.mutate()]);
    }
  }

  return (
    <Stack spacing={2.5}>
      {failure ? <Alert severity="error" role="alert" onClose={() => setFailure("")}>{failure}</Alert> : null}
      {notice ? <Alert severity="success" role="status" onClose={() => setNotice("")}>{notice}</Alert> : null}
      {list.data && !list.data.ok ? <Alert severity="warning" role="alert">List request failed: {list.data.problem.code}</Alert> : null}

      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "340px 1fr" }, gap: 2.5, alignItems: "start" }}>
        <SectionCard title={definition.title} subtitle="Owner validation is authoritative; versions are immutable after check-in">
          <Stack spacing={2}>
            <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#fbfdfb" }}>
              <Stack spacing={1.25}>
                <TextField
                  size="small"
                  fullWidth
                  label={kind === "form" ? "Form key" : "Decision key"}
                  inputProps={{ "aria-label": `${kind} key` }}
                  value={key}
                  onChange={(e) => setKey(e.target.value)}
                />
                <TextField
                  size="small"
                  fullWidth
                  label="Name"
                  inputProps={{ "aria-label": `${kind} name` }}
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                />
                <Button type="button" variant="contained" size="small" disabled={!key.trim() || !name.trim()} onClick={() => void create()}>
                  Create {kind === "form" ? "form" : "decision model"}
                </Button>
              </Stack>
            </Paper>

            {list.isLoading ? <LoadingPanel label="Loading..." /> : null}
            {!list.isLoading && items.length === 0 ? (
              <EmptyState title={`No ${kind === "form" ? "forms" : "decision models"}`} detail="Create one above or enable the authoring service." />
            ) : (
              <Stack spacing={1}>
                {items.map((item, index) => {
                  const id = String(item.id ?? index);
                  const active = id === artifactId;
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
                        justifyContent: "space-between",
                        alignItems: "center",
                      }}
                    >
                      <Button type="button" variant="text" size="small" onClick={() => setArtifactId(id)} sx={{ fontWeight: 700 }}>
                        {String(item.name ?? item.form_key ?? item.model_key ?? item.id)}
                      </Button>
                      <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>{id.slice(0, 10)}</Typography>
                    </Paper>
                  );
                })}
              </Stack>
            )}
          </Stack>
        </SectionCard>

        <SectionCard
          title={artifactId ? `Draft · ${String(artifact.name ?? artifact.model_key ?? artifact.form_key ?? artifactId)}` : `${definition.title} Editor`}
          subtitle={artifactId ? `Revision ${String(expectedRevision || "—")}` : "Select an item from the list to edit"}
        >
          {!artifactId ? (
            <EmptyState title="No artifact selected" detail="Choose an item on the left to edit its draft, validate, and publish immutable versions." />
          ) : (
            <Stack spacing={2}>
              {kind === "form" ? (
                <>
                  <TextField size="small" label="Form display name" inputProps={{ "aria-label": "Artifact display name" }} value={name} onChange={(e) => setName(e.target.value)} />
                  <TextField
                    size="small"
                    label="JSON Schema"
                    multiline
                    minRows={8}
                    inputProps={{ "aria-label": "Form schema JSON", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                    value={editor}
                    onChange={(e) => setEditor(e.target.value)}
                  />
                  <TextField
                    size="small"
                    label="UI Schema JSON"
                    multiline
                    minRows={5}
                    inputProps={{ "aria-label": "Form UI schema JSON", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                    value={uiSchema}
                    onChange={(e) => setUISchema(e.target.value)}
                  />
                </>
              ) : (
                <TextField
                  size="small"
                  label="DMN XML"
                  multiline
                  minRows={12}
                  inputProps={{ "aria-label": "DMN XML draft", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                  value={editor}
                  onChange={(e) => setEditor(e.target.value)}
                />
              )}

              <Divider />

              <Stack direction={{ xs: "column", md: "row" }} spacing={1.25} alignItems={{ md: "center" }} sx={{ flexWrap: "wrap" }}>
                <Button type="button" variant="contained" size="small" disabled={!expectedRevision} onClick={() => void save()}>Save draft</Button>
                <Button type="button" variant="outlined" size="small" disabled={!expectedRevision} onClick={() => void validate()}>Validate draft</Button>
                <TextField size="small" placeholder="Version tag" inputProps={{ "aria-label": "Artifact version tag" }} value={tag} onChange={(e) => setTag(e.target.value)} />
                <TextField size="small" placeholder="Summary" inputProps={{ "aria-label": "Artifact version summary" }} value={summary} onChange={(e) => setSummary(e.target.value)} />
                <Button type="button" variant="contained" color="success" size="small" disabled={draft.validation_status !== "VALID" || !tag.trim() || !summary.trim()} onClick={() => void checkin()}>
                  {kind === "form" ? "Publish form version" : "Check in decision version"}
                </Button>
              </Stack>

              {Array.isArray(draft.diagnostics) && draft.diagnostics.length > 0 ? (
                <Box component="pre" sx={{ m: 0, p: 1.5, bgcolor: "#fff8eb", border: "1px solid #f5d89a", borderRadius: 1.5, fontSize: 12, overflow: "auto" }}>
                  {JSON.stringify(draft.diagnostics, null, 2)}
                </Box>
              ) : null}

              <Box>
                <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1 }}>Immutable Versions ({versionItems.length})</Typography>
                <Box component="pre" sx={{ m: 0, p: 1.5, bgcolor: "#f7faf8", borderRadius: 1.5, fontSize: 12, overflow: "auto", maxHeight: 220 }}>
                  {JSON.stringify(versionItems, null, 2)}
                </Box>
              </Box>
            </Stack>
          )}
        </SectionCard>
      </Box>
    </Stack>
  );
}
