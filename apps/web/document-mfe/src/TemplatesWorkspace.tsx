import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import type { RemoteRouteProps } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Card,
  CardContent,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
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

interface DocTemplate {
  id: string;
  code: string;
  name: string;
  templateType: "DOCX" | "HTML_PDF";
  category: string;
  description: string;
  publishedVersionId?: string;
  latestVersionNum: number;
  rowVersion: number;
}

interface TemplateVersion {
  id: string;
  versionNum: number;
  engineVersion: string;
  fileName: string;
  fileSizeBytes: number;
  placeholders: string[];
  dataSchema: Record<string, unknown>;
  changeNote: string;
  createdAt: string;
}

interface UsageMetric {
  storageProvider: string;
  callerService: string;
  operation: string;
  requestCount: number;
  totalBytes: number;
  avgLatencyMs: number;
  errorCount: number;
}

interface ValidationResult {
  valid: boolean;
  placeholders: string[];
  errors?: string[];
}

export function TemplatesWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [templates, setTemplates] = useState<DocTemplate[]>([]);
  const [analytics, setAnalytics] = useState<UsageMetric[]>([]);
  const [code, setCode] = useState("CONTRACT_LOAN_01");
  const [name, setName] = useState("Loan Agreement");
  const [templateType, setTemplateType] = useState<"DOCX" | "HTML_PDF">("HTML_PDF");
  const [category, setCategory] = useState("CONTRACT");
  const [fileName, setFileName] = useState("contract.html");
  const [changeNote, setChangeNote] = useState("Initial template");
  const [contentBase64, setContentBase64] = useState("");
  const [validation, setValidation] = useState<ValidationResult | null>(null);

  const [selected, setSelected] = useState<{ template: DocTemplate; versions: TemplateVersion[] } | null>(null);
  const [generateCode, setGenerateCode] = useState<string | null>(null);
  const [generateDataJson, setGenerateDataJson] = useState('{\n  "customerName": "Nguyen Van A",\n  "contractNo": "HD-2026-001"\n}');
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(async () => {
    const [tplRes, statRes] = await Promise.all([
      platform.callApi<{ items: DocTemplate[] }>({ method: "GET", path: "/v1/document-templates" }),
      platform.callApi<{ items: UsageMetric[] }>({ method: "GET", path: "/v1/documents/analytics" }),
    ]);
    if (tplRes.ok) setTemplates(tplRes.data.items ?? []);
    if (statRes.ok) setAnalytics(statRes.data.items ?? []);
  }, [platform]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const kpi = useMemo(() => {
    const totalReq = analytics.reduce((s, a) => s + a.requestCount, 0);
    const totalBytes = analytics.reduce((s, a) => s + a.totalBytes, 0);
    const totalErr = analytics.reduce((s, a) => s + a.errorCount, 0);
    const avgLatency = analytics.length > 0
      ? Math.round(analytics.reduce((s, a) => s + a.avgLatencyMs, 0) / analytics.length)
      : 0;
    return { totalReq, totalBytes, totalErr, avgLatency };
  }, [analytics]);

  const handleFileChange = async (file: File | null) => {
    if (!file) return;
    setFileName(file.name);
    if (file.name.toLowerCase().endsWith(".docx")) setTemplateType("DOCX");
    else if (file.name.toLowerCase().endsWith(".html")) setTemplateType("HTML_PDF");
    const buf = await file.arrayBuffer();
    const bytes = new Uint8Array(buf);
    let binary = "";
    for (let i = 0; i < bytes.length; i += 1) binary += String.fromCharCode(bytes[i] ?? 0);
    setContentBase64(btoa(binary));
    setValidation(null);
  };

  const handleValidate = async () => {
    if (!contentBase64) {
      setError("Please select a DOCX or HTML template file first.");
      return;
    }
    setBusy(true);
    setError("");
    const res = await platform.callApi<ValidationResult>({
      method: "POST",
      path: "/v1/document-templates/validate",
      body: { templateType, contentBase64 },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setValidation(res.data);
  };

  const handleUpload = async () => {
    if (!code.trim() || !name.trim() || !contentBase64) {
      setError("Code, Name, and template file are required.");
      return;
    }
    setBusy(true);
    setError("");
    const res = await platform.callApi<{ template: DocTemplate; version: TemplateVersion }>({
      method: "POST",
      path: "/v1/document-templates",
      idempotencyKey: crypto.randomUUID(),
      body: {
        code: code.trim().toUpperCase(),
        name: name.trim(),
        templateType,
        category,
        fileName,
        changeNote,
        contentBase64,
      },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Uploaded ${res.data.template.code} v${res.data.version.versionNum} (${res.data.version.placeholders.length} placeholders).`);
    await refresh();
  };

  const openVersions = async (tplCode: string) => {
    const res = await platform.callApi<{ template: DocTemplate; versions: TemplateVersion[] }>({
      method: "GET",
      path: `/v1/document-templates/${encodeURIComponent(tplCode)}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setSelected(res.data);
  };

  const handleRelease = async (versionId: string, action: "publish" | "rollback") => {
    setError("");
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/document-templates/versions/${encodeURIComponent(versionId)}/${action}`,
      idempotencyKey: crypto.randomUUID(),
      body: { reason: `Operator ${action}` },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Template version ${action}ed successfully.`);
    if (selected) await openVersions(selected.template.code);
    await refresh();
  };

  const handleGenerate = async () => {
    if (!generateCode) return;
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(generateDataJson) as Record<string, unknown>;
    } catch {
      setError("Invalid JSON payload for document generation.");
      return;
    }
    setBusy(true);
    setError("");
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/document-templates/${encodeURIComponent(generateCode)}/generate`,
      idempotencyKey: crypto.randomUUID(),
      body: { data: parsed },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Generated document from ${generateCode} successfully.`);
    setGenerateCode(null);
    await refresh();
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Template error" detail={error} onRetry={() => void refresh()} /> : null}
      {notice ? <StatusPanel title="Template status" detail={notice} /> : null}

      <Box sx={{ display: "grid", gap: 2, gridTemplateColumns: { xs: "1fr", sm: "repeat(2, 1fr)", lg: "repeat(4, 1fr)" } }}>
        <Card variant="outlined"><CardContent><Typography variant="caption" color="text.secondary">TEMPLATES</Typography><Typography variant="h5">{templates.length}</Typography></CardContent></Card>
        <Card variant="outlined"><CardContent><Typography variant="caption" color="text.secondary">OPERATIONS</Typography><Typography variant="h5">{kpi.totalReq}</Typography></CardContent></Card>
        <Card variant="outlined"><CardContent><Typography variant="caption" color="text.secondary">VOLUME (KB)</Typography><Typography variant="h5">{Math.round(kpi.totalBytes / 1024)}</Typography></CardContent></Card>
        <Card variant="outlined"><CardContent><Typography variant="caption" color="text.secondary">AVG LATENCY</Typography><Typography variant="h5">{kpi.avgLatency} ms</Typography></CardContent></Card>
      </Box>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Upload & Validate Document Template (Pure Go DOCX / HTML)</Typography>
        <Box sx={{ display: "grid", gap: 1.5, gridTemplateColumns: { xs: "1fr", md: "repeat(3, 1fr)" }, mb: 2 }}>
          <TextField size="small" label="Template Code (UPPER_SNAKE)" value={code} onChange={(e) => setCode(e.target.value)} />
          <TextField size="small" label="Template Name" value={name} onChange={(e) => setName(e.target.value)} />
          <FormControl size="small">
            <InputLabel id="tpl-type-label">Engine Type</InputLabel>
            <Select labelId="tpl-type-label" label="Engine Type" value={templateType} onChange={(e) => setTemplateType(String(e.target.value) as "DOCX" | "HTML_PDF")}>
              <MenuItem value="DOCX">Word DOCX (go-docx-v1)</MenuItem>
              <MenuItem value="HTML_PDF">HTML / PDF (go-html-v1)</MenuItem>
            </Select>
          </FormControl>
          <TextField size="small" label="Category" value={category} onChange={(e) => setCategory(e.target.value)} />
          <TextField size="small" label="Change Note" value={changeNote} onChange={(e) => setChangeNote(e.target.value)} />
          <Button variant="outlined" component="label">
            {contentBase64 ? `Selected: ${fileName}` : "Choose .docx / .html File"}
            <input hidden type="file" accept=".docx,.html,.htm" onChange={(e) => void handleFileChange(e.target.files?.[0] ?? null)} />
          </Button>
        </Box>

        <Stack direction="row" spacing={1.5} alignItems="center" flexWrap="wrap">
          <Button variant="outlined" disabled={busy || !contentBase64} onClick={() => void handleValidate()}>Validate Schema</Button>
          <Button variant="contained" disabled={busy || !contentBase64} onClick={() => void handleUpload()}>Upload New Version</Button>
        </Stack>

        {validation ? (
          <Alert severity={validation.valid ? "success" : "error"} sx={{ mt: 2 }}>
            {validation.valid
              ? `Valid template — extracted ${validation.placeholders.length} placeholders: ${validation.placeholders.join(", ") || "(none)"}`
              : `Validation failed: ${(validation.errors ?? []).join("; ")}`}
          </Alert>
        ) : null}
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Template Catalog ({templates.length})</Typography>
        <TableContainer>
          <Table size="small">
            <TableHead>
              <TableRow>
                <TableCell>Code</TableCell>
                <TableCell>Name</TableCell>
                <TableCell>Type</TableCell>
                <TableCell>Latest</TableCell>
                <TableCell>Status</TableCell>
                <TableCell align="right">Actions</TableCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {templates.length === 0 ? (
                <TableRow><TableCell colSpan={6}><Typography color="text.secondary">No document templates uploaded yet.</Typography></TableCell></TableRow>
              ) : templates.map((t) => (
                <TableRow key={t.id} hover>
                  <TableCell><Typography fontWeight={700}>{t.code}</Typography></TableCell>
                  <TableCell>{t.name}</TableCell>
                  <TableCell><Chip size="small" label={t.templateType} /></TableCell>
                  <TableCell>v{t.latestVersionNum}</TableCell>
                  <TableCell><Chip size="small" color={t.publishedVersionId ? "success" : "default"} label={t.publishedVersionId ? "PUBLISHED" : "DRAFT"} /></TableCell>
                  <TableCell align="right">
                    <Stack direction="row" spacing={1} justifyContent="flex-end">
                      <Button size="small" variant="outlined" onClick={() => void openVersions(t.code)}>Versions</Button>
                      <Button size="small" variant="contained" disabled={!t.publishedVersionId} onClick={() => setGenerateCode(t.code)}>Generate</Button>
                    </Stack>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableContainer>
      </Paper>

      <Dialog open={selected !== null} onClose={() => setSelected(null)} maxWidth="md" fullWidth>
        <DialogTitle>Versions — {selected?.template.code}</DialogTitle>
        <DialogContent>
          <TableContainer>
            <Table size="small">
              <TableHead>
                <TableRow>
                  <TableCell>Version</TableCell>
                  <TableCell>File</TableCell>
                  <TableCell>Placeholders</TableCell>
                  <TableCell align="right">Action</TableCell>
                </TableRow>
              </TableHead>
              <TableBody>
                {(selected?.versions ?? []).map((v) => {
                  const isPub = selected?.template.publishedVersionId === v.id;
                  return (
                    <TableRow key={v.id}>
                      <TableCell>v{v.versionNum} {isPub ? <Chip size="small" color="success" label="ACTIVE" sx={{ ml: 1 }} /> : null}</TableCell>
                      <TableCell>{v.fileName}</TableCell>
                      <TableCell>{(v.placeholders ?? []).join(", ")}</TableCell>
                      <TableCell align="right">
                        {!isPub ? (
                          <Stack direction="row" spacing={1} justifyContent="flex-end">
                            <Button size="small" variant="contained" onClick={() => void handleRelease(v.id, "publish")}>Publish</Button>
                            {selected?.template.publishedVersionId ? (
                              <Button size="small" variant="outlined" onClick={() => void handleRelease(v.id, "rollback")}>Rollback</Button>
                            ) : null}
                          </Stack>
                        ) : null}
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          </TableContainer>
        </DialogContent>
        <DialogActions><Button onClick={() => setSelected(null)}>Close</Button></DialogActions>
      </Dialog>

      <Dialog open={generateCode !== null} onClose={() => setGenerateCode(null)} maxWidth="sm" fullWidth>
        <DialogTitle>Generate Document — {generateCode}</DialogTitle>
        <DialogContent>
          <TextField
            fullWidth
            multiline
            minRows={6}
            sx={{ mt: 1 }}
            label="Data Payload (JSON)"
            value={generateDataJson}
            onChange={(e) => setGenerateDataJson(e.target.value)}
          />
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setGenerateCode(null)}>Cancel</Button>
          <Button variant="contained" disabled={busy} onClick={() => void handleGenerate()}>Generate</Button>
        </DialogActions>
      </Dialog>
    </Stack>
  );
}
