import { useState, type ReactNode } from "react";
import type { RemoteRouteProps } from "@ods/mfe-contract";
import {
  Box,
  Button,
  Chip,
  ErrorPanel,
  Paper,
  Stack,
  StatusPanel,
  TextField,
  Typography,
} from "@ods/shared-ui";

interface DecisionEvidence {
  modelKey: string;
  versionNum: number;
  contentHash: string;
  inputDigest: string;
  output: Record<string, unknown>;
  matchedRuleIds?: string[];
  executionTimeMs: number;
}

const SAMPLE_DMN = `<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/">
  <decision id="credit_tier" name="Credit Tier">
    <decisionTable hitPolicy="FIRST">
      <input label="Score"><inputExpression><text>score</text></inputExpression></input>
      <output name="tier"/>
      <rule id="r1"><inputEntry><text>&gt;= 750</text></inputEntry><outputEntry><text>"GOLD"</text></outputEntry></rule>
      <rule id="r2"><inputEntry><text>[600..750)</text></inputEntry><outputEntry><text>"SILVER"</text></outputEntry></rule>
      <rule id="r3"><inputEntry><text>-</text></inputEntry><outputEntry><text>"STANDARD"</text></outputEntry></rule>
    </decisionTable>
  </decision>
</definitions>`;

export function DecisionRuntimeWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [modelKey, setModelKey] = useState("credit_tier");
  const [versionNum, setVersionNum] = useState("1");
  const [dmnXml, setDmnXml] = useState(SAMPLE_DMN);
  const [inputJson, setInputJson] = useState('{\n  "score": 780\n}');
  const [evidence, setEvidence] = useState<DecisionEvidence | null>(null);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const publish = async () => {
    setBusy(true);
    setError("");
    const res = await platform.callApi<{ releaseSeq: number; contentHash: string }>({
      method: "POST",
      path: `/v1/decisions/${encodeURIComponent(modelKey.trim())}/publish`,
      idempotencyKey: crypto.randomUUID(),
      body: { versionNum: Number(versionNum) || 1, dmnXml },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Hot-deployed ${modelKey} v${versionNum} (release #${res.data.releaseSeq}, sha256=${res.data.contentHash.slice(0, 12)}…).`);
  };

  const evaluate = async () => {
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(inputJson) as Record<string, unknown>;
    } catch {
      setError("Input payload must be valid JSON.");
      return;
    }
    setBusy(true);
    setError("");
    const res = await platform.callApi<DecisionEvidence>({
      method: "POST",
      path: `/v1/decisions/${encodeURIComponent(modelKey.trim())}/evaluate`,
      body: { input: parsed },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setEvidence(res.data);
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Decision Runtime error" detail={error} /> : null}
      {notice ? <StatusPanel title="Decision Runtime status" detail={notice} /> : null}

      <Box sx={{ display: "grid", gap: 2.5, gridTemplateColumns: { xs: "1fr", lg: "1.2fr 1fr" } }}>
        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Hot-Deploy DMN Decision Table (Pure Go Evaluator)</Typography>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5} sx={{ mb: 1.5 }}>
            <TextField size="small" label="Decision Key" value={modelKey} onChange={(e) => setModelKey(e.target.value)} fullWidth />
            <TextField size="small" label="Version" value={versionNum} onChange={(e) => setVersionNum(e.target.value)} sx={{ width: 120 }} />
          </Stack>
          <TextField fullWidth multiline minRows={10} label="DMN 1.3 XML" value={dmnXml} onChange={(e) => setDmnXml(e.target.value)} sx={{ mb: 1.5 }} />
          <Button variant="contained" disabled={busy || !modelKey.trim()} onClick={() => void publish()}>Publish & Hot-Deploy</Button>
        </Paper>

        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Evaluate & Inspect ADR-001 DecisionEvidence</Typography>
          <TextField fullWidth multiline minRows={6} label="Evaluation Input (JSON)" value={inputJson} onChange={(e) => setInputJson(e.target.value)} sx={{ mb: 1.5 }} />
          <Button variant="contained" disabled={busy || !modelKey.trim()} onClick={() => void evaluate()} sx={{ mb: 2 }}>Evaluate Decision</Button>

          {evidence ? (
            <Stack spacing={1.25} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 2, bgcolor: "#f8fbf9" }}>
              <Stack direction="row" spacing={1} flexWrap="wrap">
                <Chip size="small" color="success" label={`v${evidence.versionNum}`} />
                <Chip size="small" label={`${evidence.executionTimeMs} ms`} />
                <Chip size="small" label={`Rules: ${(evidence.matchedRuleIds ?? []).join(", ") || "none"}`} />
              </Stack>
              <Typography variant="body2" fontWeight={700}>Output: {JSON.stringify(evidence.output)}</Typography>
              <Typography variant="caption" color="text.secondary">Content SHA-256: {evidence.contentHash.slice(0, 24)}…</Typography>
              <Typography variant="caption" color="text.secondary">Input Digest: {evidence.inputDigest.slice(0, 24)}…</Typography>
            </Stack>
          ) : null}
        </Paper>
      </Box>
    </Stack>
  );
}
