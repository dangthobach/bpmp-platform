import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { RemoteRouteModule, RemoteRouteProps } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, Page, Paper, Stack, TextField, Typography } from "@ods/shared-ui";
import { GovernanceWorkspace } from "./GovernanceWorkspace";
import { TenantOrgWorkspace } from "./TenantOrgWorkspace";
import { AllocationWorkspace } from "./AllocationWorkspace";
import { MdmGovernanceWorkspace } from "./MdmGovernanceWorkspace";

interface DatasetSummary {
  id: string;
  code: string;
  name: string;
  current_publication_version: number;
  version: number;
}

interface AuditEntry {
  event_id: string;
  source_service: string;
  aggregate_type: string;
  aggregate_id: string;
  action: string;
  actor_id: string;
  occurred_at: string;
  projection_generation: number;
}

interface AuditSearchResponse {
  entries: AuditEntry[];
  projection_generation: number;
  as_of: string;
}

type AdminTab = "common" | "mdm-gov" | "allocation" | "tenants" | "governance";

function readAdminTabFromSearch(): AdminTab {
  if (typeof window === "undefined") return "common";
  const tab = new URLSearchParams(window.location.search).get("tab")?.trim().toLowerCase();
  if (tab === "mdm" || tab === "mdm-gov") return "mdm-gov";
  if (tab === "identity" || tab === "tenants") return "tenants";
  if (tab === "allocation") return "allocation";
  if (tab === "governance") return "governance";
  return "common";
}

function AdminCommonWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [tab, setTab] = useState<AdminTab>(readAdminTabFromSearch);
  useEffect(() => {
    const syncTab = () => setTab(readAdminTabFromSearch());
    window.addEventListener("popstate", syncTab);
    return () => window.removeEventListener("popstate", syncTab);
  }, []);
  const [datasets, setDatasets] = useState<DatasetSummary[]>([]);
  const [audit, setAudit] = useState<AuditSearchResponse | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [mdmCode, setMdmCode] = useState("");
  const [mdmName, setMdmName] = useState("");
  const [mdmRecordsJson, setMdmRecordsJson] = useState('{"KEY_1":"Value 1"}');

  const refresh = useCallback(async () => {
    const [mdmRes, auditRes] = await Promise.all([
      platform.callApi<{ datasets: DatasetSummary[] }>({ method: "GET", path: "/v1/mdm/datasets" }),
      platform.callApi<AuditSearchResponse>({ method: "GET", path: "/v1/audit/entries?limit=25" }),
    ]);
    if (!mdmRes.ok) {
      setError(mdmRes.problem.detail || mdmRes.problem.title);
      return;
    }
    if (!auditRes.ok) {
      setError(auditRes.problem.detail || auditRes.problem.title);
      return;
    }
    setDatasets(mdmRes.data.datasets ?? []);
    setAudit(auditRes.data);
    setError("");
  }, [platform]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const publishDataset = async () => {
    setError("");
    setNotice("");
    let records: Record<string, string>;
    try {
      const parsed: unknown = JSON.parse(mdmRecordsJson);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error("Records must be a JSON object of string values.");
      records = parsed as Record<string, string>;
    } catch (e) {
      setError(e instanceof Error ? e.message : "Invalid records JSON.");
      return;
    }
    const existing = datasets.find((d) => d.code === mdmCode.trim());
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/mdm/publications",
      idempotencyKey: crypto.randomUUID(),
      body: {
        dataset_code: mdmCode.trim(),
        dataset_name: mdmName.trim() || mdmCode.trim(),
        expected_version: existing?.version ?? 0,
        records,
      },
    });
    if (!res.ok) {
      setError(`MDM publish failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNotice(`Published master data set "${mdmCode.trim()}".`);
    setMdmCode("");
    setMdmName("");
    await refresh();
  };

  const rollbackDataset = async (ds: DatasetSummary) => {
    if (ds.current_publication_version <= 1) return;
    setError("");
    setNotice("");
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/mdm/publications/rollback",
      idempotencyKey: crypto.randomUUID(),
      body: {
        dataset_code: ds.code,
        target_version: ds.current_publication_version - 1,
        expected_version: ds.version,
      },
    });
    if (!res.ok) {
      setError(`MDM rollback failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNotice(`Rolled back "${ds.code}" to v${ds.current_publication_version - 1}.`);
    await refresh();
  };

  const rebuildAudit = async () => {
    setError("");
    setNotice("");
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/audit/rebuild",
      idempotencyKey: crypto.randomUUID(),
      body: {},
    });
    if (!res.ok) {
      setError(`Audit rebuild failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNotice("Audit projection rebuild triggered.");
    await refresh();
  };

  return (
    <Page title="ODS Admin: Master Data, Audit & Governance">
      <Stack spacing={2.5}>
        <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
          <Button variant={tab === "common" ? "contained" : "outlined"} onClick={() => setTab("common")}>
            Master Data & Audit
          </Button>
          <Button variant={tab === "mdm-gov" ? "contained" : "outlined"} onClick={() => setTab("mdm-gov")}>
            MDM Maker-Checker & Search
          </Button>
          <Button variant={tab === "allocation" ? "contained" : "outlined"} onClick={() => setTab("allocation")}>
            Allocation Rules
          </Button>
          <Button variant={tab === "tenants" ? "contained" : "outlined"} onClick={() => setTab("tenants")}>
            Tenants & Organizations
          </Button>
          <Button variant={tab === "governance" ? "contained" : "outlined"} onClick={() => setTab("governance")}>
            Governance Approvals
          </Button>
        </Stack>

        {tab === "governance" ? (
          <GovernanceWorkspace platform={platform} />
        ) : tab === "tenants" ? (
          <TenantOrgWorkspace platform={platform} />
        ) : tab === "allocation" ? (
          <AllocationWorkspace platform={platform} />
        ) : tab === "mdm-gov" ? (
          <MdmGovernanceWorkspace platform={platform} />
        ) : (
          <>
            {error ? <ErrorPanel title="Admin load failed" detail={error} onRetry={() => void refresh()} /> : null}
            {notice ? <Typography color="success.main" role="status">{notice}</Typography> : null}

            <Paper variant="outlined" sx={{ p: 2.5 }}>
              <Typography variant="h6" sx={{ mb: 1.5 }}>Versioned Master Data Sets ({datasets.length})</Typography>
              <Stack direction={{ xs: "column", md: "row" }} spacing={1} sx={{ mb: 2 }}>
                <TextField size="small" label="Dataset Code" value={mdmCode} onChange={(e) => setMdmCode(e.target.value)} />
                <TextField size="small" label="Dataset Name" value={mdmName} onChange={(e) => setMdmName(e.target.value)} />
                <TextField size="small" label="Records JSON" value={mdmRecordsJson} onChange={(e) => setMdmRecordsJson(e.target.value)} sx={{ minWidth: 240 }} />
                <Button variant="contained" disabled={!mdmCode.trim()} onClick={() => void publishDataset()}>Publish</Button>
              </Stack>
              <Stack spacing={1}>
                {datasets.length === 0 ? (
                  <Typography color="text.secondary">No master data sets published yet.</Typography>
                ) : datasets.map((ds) => (
                  <Box key={ds.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                    <Box>
                      <Typography fontWeight={700}>{ds.name} ({ds.code})</Typography>
                      <Typography variant="caption" color="text.secondary">CAS version {ds.version}</Typography>
                    </Box>
                    <Stack direction="row" spacing={1} alignItems="center">
                      <Chip size="small" color="primary" label={`Published v${ds.current_publication_version}`} />
                      {ds.current_publication_version > 1 ? (
                        <Button size="small" variant="outlined" onClick={() => void rollbackDataset(ds)}>Rollback</Button>
                      ) : null}
                    </Stack>
                  </Box>
                ))}
              </Stack>
            </Paper>

            <Paper variant="outlined" sx={{ p: 2.5 }}>
              <Stack direction="row" justifyContent="space-between" alignItems="center" sx={{ mb: 1.5 }}>
                <Typography variant="h6">Rebuildable Audit Projection</Typography>
                <Stack direction="row" spacing={1} alignItems="center">
                  {audit ? (
                    <Typography variant="caption" color="text.secondary">
                      Generation #{audit.projection_generation} · As of {audit.as_of}
                    </Typography>
                  ) : null}
                  <Button size="small" variant="outlined" onClick={() => void rebuildAudit()}>Rebuild</Button>
                </Stack>
              </Stack>
              <Stack spacing={1}>
                {(audit?.entries ?? []).length === 0 ? (
                  <Typography color="text.secondary">No projected audit events.</Typography>
                ) : (audit?.entries ?? []).map((entry) => (
                  <Box key={entry.event_id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5 }}>
                    <Typography fontWeight={700}>{entry.action} — {entry.aggregate_type}:{entry.aggregate_id}</Typography>
                    <Typography variant="caption" color="text.secondary">
                      Source: {entry.source_service} · Actor: {entry.actor_id} · {entry.occurred_at}
                    </Typography>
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
export const route = { path: "/admin", title: "Admin & MDM", Component: AdminCommonWorkspace };
const moduleContract: RemoteRouteModule = { contractVersion, route };
export default moduleContract;
