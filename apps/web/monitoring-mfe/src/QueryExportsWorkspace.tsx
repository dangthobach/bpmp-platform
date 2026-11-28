import { useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, Paper, Stack, StatusPanel, TextField, Typography } from "@ods/shared-ui";

interface ExportJob {
  export_id?: string;
  id?: string;
  status?: string;
  row_count?: number;
}

export function QueryExportsWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [maxRows, setMaxRows] = useState("1000");
  const [exportIdInput, setExportIdInput] = useState("");
  const [job, setJob] = useState<ExportJob | null>(null);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  const handleCreateExport = async () => {
    const res = await platform.callApi<{ export?: ExportJob }>({
      method: "POST",
      path: "/v1/query-exports",
      idempotencyKey: `export-${Date.now()}`,
      body: { query: { page_size: 100 }, max_rows: Number(maxRows) || 1000 },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    const created = res.data.export ?? (res.data as unknown as ExportJob);
    setJob(created);
    const id = created.export_id ?? created.id ?? "";
    setExportIdInput(id);
    setNotice(`Async export job ${id} created.`);
    setError("");
  };

  const handlePollExport = async () => {
    if (!exportIdInput.trim()) return;
    const res = await platform.callApi<{ export?: ExportJob }>({
      method: "GET",
      path: `/v1/query-exports/${encodeURIComponent(exportIdInput.trim())}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setJob(res.data.export ?? (res.data as unknown as ExportJob));
    setError("");
  };

  const handleCancelExport = async () => {
    if (!exportIdInput.trim()) return;
    const res = await platform.callApi<{ export?: ExportJob }>({
      method: "DELETE",
      path: `/v1/query-exports/${encodeURIComponent(exportIdInput.trim())}`,
      idempotencyKey: `cancel-export-${exportIdInput.trim()}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setJob(res.data.export ?? (res.data as unknown as ExportJob));
    setNotice(`Export job ${exportIdInput.trim()} cancelled.`);
    setError("");
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Export error" detail={error} /> : null}
      {notice ? <StatusPanel title="Export status" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Async Query Exports</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} sx={{ mb: 2 }}>
          <TextField size="small" label="Max Rows" value={maxRows} onChange={(e) => setMaxRows(e.target.value)} />
          <Button variant="contained" onClick={() => void handleCreateExport()}>Create Export</Button>
        </Stack>

        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5}>
          <TextField size="small" label="Export ID" value={exportIdInput} onChange={(e) => setExportIdInput(e.target.value)} />
          <Button variant="outlined" onClick={() => void handlePollExport()}>Check Status</Button>
          <Button variant="outlined" onClick={() => void handleCancelExport()}>Cancel Export</Button>
        </Stack>

        {job ? (
          <Box sx={{ mt: 2, p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
            <Typography fontWeight={600}>Job: {job.export_id ?? job.id}</Typography>
            <Chip size="small" label={job.status ?? "PENDING"} color={job.status === "COMPLETED" ? "success" : "primary"} />
          </Box>
        ) : null}
      </Paper>
    </Stack>
  );
}
