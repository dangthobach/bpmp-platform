import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, ErrorPanel, Paper, Stack, StatusPanel, TextField, Typography } from "@ods/shared-ui";

interface SavedQueryRecord {
  id: string;
  name: string;
  version?: number;
}

interface SavedDashboardRecord {
  id: string;
  name: string;
  version?: number;
}

export function SavedQueriesDashboardsWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [queries, setQueries] = useState<SavedQueryRecord[]>([]);
  const [dashboards, setDashboards] = useState<SavedDashboardRecord[]>([]);
  const [queryName, setQueryName] = useState("");
  const [dashboardName, setDashboardName] = useState("");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  const refresh = useCallback(async () => {
    const [qRes, dRes] = await Promise.all([
      platform.callApi<{ items?: SavedQueryRecord[]; saved_queries?: SavedQueryRecord[] }>({ method: "GET", path: "/v1/saved-queries?page_size=25" }),
      platform.callApi<{ items?: SavedDashboardRecord[]; dashboards?: SavedDashboardRecord[] }>({ method: "GET", path: "/v1/saved-dashboards?page_size=25" }),
    ]);
    if (!qRes.ok) {
      setError(qRes.problem.detail || qRes.problem.title);
      return;
    }
    if (!dRes.ok) {
      setError(dRes.problem.detail || dRes.problem.title);
      return;
    }
    setQueries(qRes.data.items ?? qRes.data.saved_queries ?? []);
    setDashboards(dRes.data.items ?? dRes.data.dashboards ?? []);
    setError("");
  }, [platform]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleSaveQuery = async () => {
    if (!queryName.trim()) return;
    const id = `sq-${Date.now()}`;
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/saved-queries",
      idempotencyKey: `save-query-${id}`,
      body: { id, name: queryName.trim(), query: { page_size: 25 } },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setQueryName("");
    setNotice(`Saved query "${queryName.trim()}" created.`);
    await refresh();
  };

  const handleDeleteQuery = async (q: SavedQueryRecord) => {
    const res = await platform.callApi({
      method: "DELETE",
      path: `/v1/saved-queries/${encodeURIComponent(q.id)}?expected_version=${q.version ?? 1}`,
      idempotencyKey: `del-query-${q.id}-${q.version ?? 1}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Saved query ${q.id} deleted.`);
    await refresh();
  };

  const handleSaveDashboard = async () => {
    if (!dashboardName.trim()) return;
    const id = `db-${Date.now()}`;
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/saved-dashboards",
      idempotencyKey: `save-dash-${id}`,
      body: { id, name: dashboardName.trim(), config_json: JSON.stringify({ widgets: ["status_aggregate"] }) },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setDashboardName("");
    setNotice(`Saved dashboard "${dashboardName.trim()}" created.`);
    await refresh();
  };

  const handleDeleteDashboard = async (d: SavedDashboardRecord) => {
    const res = await platform.callApi({
      method: "DELETE",
      path: `/v1/saved-dashboards/${encodeURIComponent(d.id)}?expected_version=${d.version ?? 1}`,
      idempotencyKey: `del-dash-${d.id}-${d.version ?? 1}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Saved dashboard ${d.id} deleted.`);
    await refresh();
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Saved views error" detail={error} onRetry={() => void refresh()} /> : null}
      {notice ? <StatusPanel title="Saved view updated" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Saved Queries ({queries.length})</Typography>
        <Stack direction="row" spacing={1.5} sx={{ mb: 2 }}>
          <TextField size="small" label="New Saved Query Name" value={queryName} onChange={(e) => setQueryName(e.target.value)} />
          <Button variant="contained" onClick={() => void handleSaveQuery()}>Save Query</Button>
        </Stack>
        <Stack spacing={1}>
          {queries.map((q) => (
            <Box key={q.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <Typography fontWeight={600}>{q.name} ({q.id})</Typography>
              <Button size="small" variant="outlined" onClick={() => void handleDeleteQuery(q)}>Delete</Button>
            </Box>
          ))}
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Saved Dashboards ({dashboards.length})</Typography>
        <Stack direction="row" spacing={1.5} sx={{ mb: 2 }}>
          <TextField size="small" label="New Dashboard Name" value={dashboardName} onChange={(e) => setDashboardName(e.target.value)} />
          <Button variant="contained" onClick={() => void handleSaveDashboard()}>Save Dashboard</Button>
        </Stack>
        <Stack spacing={1}>
          {dashboards.map((d) => (
            <Box key={d.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <Typography fontWeight={600}>{d.name} ({d.id})</Typography>
              <Button size="small" variant="outlined" onClick={() => void handleDeleteDashboard(d)}>Delete</Button>
            </Box>
          ))}
        </Stack>
      </Paper>
    </Stack>
  );
}
