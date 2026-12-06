import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { RemoteRouteModule, RemoteRouteProps } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, FormControl, InputLabel, MenuItem, Page, Paper, Select, Stack, StatusPanel, Tab, Tabs, TextField, Typography } from "@ods/shared-ui";
import { DataTransformWorkspace } from "./DataTransformWorkspace";

interface EndpointRecord {
  id: string;
  name: string;
  system_type: string;
  base_url: string;
  secret_ref: string;
  circuit_state: string;
  status: string;
}

interface DeliveryRecord {
  id: string;
  endpoint_id: string;
  downstream_idempotency_key: string;
  redacted_summary: string;
  status: string;
  attempt_count: number;
  max_attempts: number;
  last_response_class?: string;
  version: number;
}

function IntegrationOpsWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [activeTab, setActiveTab] = useState<"endpoints" | "datatransform">("endpoints");
  const [endpoints, setEndpoints] = useState<EndpointRecord[]>([]);
  const [deliveries, setDeliveries] = useState<DeliveryRecord[]>([]);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [epName, setEpName] = useState("");
  const [epSystemType, setEpSystemType] = useState<"T24_ESB" | "AML" | "RPA" | "IDP_OCR" | "WEBHOOK" | "SFTP">("WEBHOOK");
  const [epBaseUrl, setEpBaseUrl] = useState("https://esb.bank.example/api");
  const [epSecretRef, setEpSecretRef] = useState("vault://secrets/integration/default");

  const refresh = useCallback(async () => {
    const projectQuery = platform.activeProjectId ? `?project_id=${encodeURIComponent(platform.activeProjectId)}` : "";
    const [epRes, delRes] = await Promise.all([
      platform.callApi<{ endpoints: EndpointRecord[] }>({ method: "GET", path: `/v1/admin/endpoints${projectQuery}` }),
      platform.callApi<{ deliveries: DeliveryRecord[] }>({ method: "GET", path: `/v1/admin/integration/deliveries${projectQuery}` }),
    ]);
    if (!epRes.ok) {
      setError(epRes.problem.detail || epRes.problem.title);
      return;
    }
    if (!delRes.ok) {
      setError(delRes.problem.detail || delRes.problem.title);
      return;
    }
    setEndpoints(epRes.data.endpoints ?? []);
    setDeliveries(delRes.data.deliveries ?? []);
    setError("");
  }, [platform]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleCreateEndpoint = async () => {
    if (!epName.trim() || !epBaseUrl.trim() || !epSecretRef.trim()) return;
    setError("");
    setNotice("");
    const res = await platform.callApi<EndpointRecord>({
      method: "POST",
      path: "/v1/admin/endpoints",
      idempotencyKey: crypto.randomUUID(),
      body: {
        name: epName.trim(),
        system_type: epSystemType,
        base_url: epBaseUrl.trim(),
        secret_ref: epSecretRef.trim(),
        auth_mode: "MTLS",
        timeout_ms: 5000,
        max_attempts: 3,
      },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setEpName("");
    setNotice(`Registered external endpoint "${epName.trim()}".`);
    await refresh();
  };

  const handleRetry = async (del: DeliveryRecord) => {
    const res = await platform.callApi<{ delivery: DeliveryRecord }>({
      method: "POST",
      path: `/v1/admin/integration/deliveries/${encodeURIComponent(del.id)}/retry`,
      idempotencyKey: `retry-${del.id}-v${del.version}`,
      body: { expected_version: del.version, reason: "Operator manual retry after downstream recovery" },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Delivery ${del.id} retried with preserved downstream key ${del.downstream_idempotency_key}.`);
    await refresh();
  };

  const handleCompensate = async (del: DeliveryRecord) => {
    const res = await platform.callApi<DeliveryRecord>({
      method: "POST",
      path: `/v1/admin/integration/deliveries/${encodeURIComponent(del.id)}/compensate`,
      idempotencyKey: `comp-${del.id}-v${del.version}`,
      body: { expected_version: del.version, reason: "Operator manual compensation" },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Delivery ${del.id} marked COMPENSATED.`);
    await refresh();
  };

  return (
    <Page title="Integration Hub, SFTP & Data Transform">
      <Stack spacing={2.5}>
        <Tabs value={activeTab} onChange={(_, v: "endpoints" | "datatransform") => setActiveTab(v)} sx={{ borderBottom: 1, borderColor: "divider" }}>
          <Tab value="endpoints" label="External Endpoints & Deliveries" />
          <Tab value="datatransform" label="Data Transform Gateway (Query & SP)" />
        </Tabs>

        {activeTab === "datatransform" ? (
          <DataTransformWorkspace platform={platform} />
        ) : (
        <>
        {error ? <ErrorPanel title="Integration error" detail={error} onRetry={() => void refresh()} /> : null}
        {notice ? <StatusPanel title="Integration status" detail={notice} /> : null}

        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Registered External Endpoints ({endpoints.length})</Typography>
          <Stack direction={{ xs: "column", md: "row" }} spacing={1} sx={{ mb: 2 }}>
            <TextField size="small" label="Endpoint Name" value={epName} onChange={(e) => setEpName(e.target.value)} />
            <FormControl size="small" sx={{ minWidth: 160 }}>
              <InputLabel id="int-system-type-label">System Type</InputLabel>
              <Select labelId="int-system-type-label" label="System Type" inputProps={{ "aria-label": "System Type" }} value={epSystemType} onChange={(e) => setEpSystemType(String(e.target.value) as "T24_ESB" | "AML" | "RPA" | "IDP_OCR" | "WEBHOOK" | "SFTP")}>
                <MenuItem value="T24_ESB">T24_ESB</MenuItem>
                <MenuItem value="AML">AML</MenuItem>
                <MenuItem value="RPA">RPA</MenuItem>
                <MenuItem value="IDP_OCR">IDP_OCR</MenuItem>
                <MenuItem value="WEBHOOK">WEBHOOK</MenuItem>
                <MenuItem value="SFTP">SFTP</MenuItem>
              </Select>
            </FormControl>
            <TextField size="small" label="Base URL" value={epBaseUrl} onChange={(e) => setEpBaseUrl(e.target.value)} />
            <TextField size="small" label="Secret Ref (vault://)" value={epSecretRef} onChange={(e) => setEpSecretRef(e.target.value)} />
            <Button variant="contained" disabled={!epName.trim()} onClick={() => void handleCreateEndpoint()}>Add Endpoint</Button>
          </Stack>
          <Stack spacing={1}>
            {endpoints.length === 0 ? (
              <Typography color="text.secondary">No external endpoints configured.</Typography>
            ) : endpoints.map((ep) => (
              <Box key={ep.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <Box>
                  <Typography fontWeight={700}>{ep.name} ({ep.system_type})</Typography>
                  <Typography variant="caption" color="text.secondary">{ep.base_url} · Secret ref: {ep.secret_ref}</Typography>
                </Box>
                <Chip size="small" label={`Circuit: ${ep.circuit_state}`} color={ep.circuit_state === "CLOSED" ? "success" : "error"} />
              </Box>
            ))}
          </Stack>
        </Paper>

        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Delivery & Reconciliation Ledger ({deliveries.length})</Typography>
          <Stack spacing={1}>
            {deliveries.length === 0 ? (
              <Typography color="text.secondary">No external deliveries recorded.</Typography>
            ) : deliveries.map((del) => (
              <Box key={del.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <Box>
                  <Typography fontWeight={700}>{del.redacted_summary}</Typography>
                  <Typography variant="caption" color="text.secondary">
                    {del.id} · Attempts {del.attempt_count}/{del.max_attempts} · Key: {del.downstream_idempotency_key}
                  </Typography>
                </Box>
                <Stack direction="row" spacing={1} alignItems="center">
                  <Chip size="small" label={del.status} color={del.status === "SUCCEEDED" ? "success" : del.status === "RECONCILING" ? "warning" : "error"} />
                  <Button
                    size="small"
                    variant="outlined"
                    disabled={del.status === "SUCCEEDED" || del.status === "COMPENSATED"}
                    onClick={() => void handleRetry(del)}
                  >
                    Retry
                  </Button>
                  <Button
                    size="small"
                    variant="outlined"
                    disabled={del.status === "SUCCEEDED" || del.status === "COMPENSATED"}
                    onClick={() => void handleCompensate(del)}
                  >
                    Compensate
                  </Button>
                </Stack>
              </Box>
            ))}
          </Stack>
        </Paper>
        </>
        )}
      </Stack>
    </Page>
  );
}

export const contractVersion = "1.0";
export const route = { path: "/integrations", title: "Integrations", Component: IntegrationOpsWorkspace };
const moduleContract: RemoteRouteModule = { contractVersion, route };
export default moduleContract;
