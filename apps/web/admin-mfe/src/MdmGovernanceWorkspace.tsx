import { useState, type ReactNode } from "react";
import type { RemoteRouteProps } from "@ods/mfe-contract";
import {
  Box,
  Button,
  Chip,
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

interface ChangeRequest {
  id: string;
  datasetCode: string;
  action: string;
  status: string;
  makerId: string;
  checkerId?: string;
  noteMaker?: string;
  noteChecker?: string;
}

export function MdmGovernanceWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [datasetCode, setDatasetCode] = useState("BRANCHES");
  const [action, setAction] = useState<"INSERT" | "UPDATE" | "DELETE" | "BULK_IMPORT">("INSERT");
  const [noteMaker, setNoteMaker] = useState("Add new branch master data");
  const [recordsJson, setRecordsJson] = useState('[\n  {"code": "HN01", "name": "Hanoi Main", "limit": 500}\n]');
  const [requests, setRequests] = useState<ChangeRequest[]>([]);
  const [checkerNote, setCheckerNote] = useState("Verified against core catalog");

  const [searchField, setSearchField] = useState("name");
  const [searchOp, setSearchOp] = useState("contains");
  const [searchVal, setSearchVal] = useState("");
  const [searchRows, setSearchRows] = useState<Array<Record<string, unknown>>>([]);

  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const createCR = async () => {
    let records: Array<Record<string, unknown>>;
    try {
      const parsed: unknown = JSON.parse(recordsJson);
      if (!Array.isArray(parsed)) throw new Error("Records must be a JSON array of objects.");
      records = parsed as Array<Record<string, unknown>>;
    } catch (e) {
      setError(e instanceof Error ? e.message : "Invalid records JSON.");
      return;
    }
    setBusy(true);
    setError("");
    const res = await platform.callApi<ChangeRequest>({
      method: "POST",
      path: `/v1/mdm/datasets/${encodeURIComponent(datasetCode.trim())}/change-requests`,
      body: { action, note: noteMaker, records },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setRequests((prev) => [res.data, ...prev]);
    setNotice(`Change request ${res.data.id.slice(0, 8)} created (${res.data.status}).`);
  };

  const transitionCR = async (id: string, step: "submit" | "approve" | "reject") => {
    setError("");
    const res = await platform.callApi<ChangeRequest>({
      method: "POST",
      path: `/v1/mdm/change-requests/${encodeURIComponent(id)}/${step}`,
      body: step === "submit" ? {} : { note: checkerNote },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setRequests((prev) => prev.map((r) => (r.id === id ? res.data : r)));
    setNotice(`Change request ${id.slice(0, 8)} → ${res.data.status}.`);
  };

  const runSearch = async () => {
    setBusy(true);
    setError("");
    const conditions = searchField.trim() && searchVal.trim()
      ? [{ field: searchField.trim(), operator: searchOp, value: searchVal.trim() }]
      : [];
    const res = await platform.callApi<{ items: Array<Record<string, unknown>> }>({
      method: "POST",
      path: `/v1/mdm/datasets/${encodeURIComponent(datasetCode.trim())}/search`,
      body: { conditions },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setSearchRows(res.data.items ?? []);
  };

  const cols = searchRows[0] ? Object.keys(searchRows[0]) : [];

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="MDM Governance error" detail={error} /> : null}
      {notice ? <StatusPanel title="MDM Governance status" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Maker-Checker Data Change Request</Typography>
        <Box sx={{ display: "grid", gap: 1.5, gridTemplateColumns: { xs: "1fr", md: "repeat(3, 1fr)" }, mb: 1.5 }}>
          <TextField size="small" label="Dataset Code" value={datasetCode} onChange={(e) => setDatasetCode(e.target.value)} />
          <FormControl size="small">
            <InputLabel id="mdm-cr-action">Action</InputLabel>
            <Select labelId="mdm-cr-action" label="Action" value={action} onChange={(e) => setAction(String(e.target.value) as "INSERT" | "UPDATE" | "DELETE" | "BULK_IMPORT")}>
              <MenuItem value="INSERT">INSERT</MenuItem>
              <MenuItem value="UPDATE">UPDATE</MenuItem>
              <MenuItem value="DELETE">DELETE</MenuItem>
              <MenuItem value="BULK_IMPORT">BULK_IMPORT</MenuItem>
            </Select>
          </FormControl>
          <TextField size="small" label="Maker Note" value={noteMaker} onChange={(e) => setNoteMaker(e.target.value)} />
        </Box>
        <TextField fullWidth multiline minRows={3} label="Records Payload (JSON Array)" value={recordsJson} onChange={(e) => setRecordsJson(e.target.value)} sx={{ mb: 1.5 }} />
        <Button variant="contained" disabled={busy || !datasetCode.trim()} onClick={() => void createCR()}>Create Draft Change Request</Button>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Stack direction={{ xs: "column", md: "row" }} justifyContent="space-between" alignItems={{ md: "center" }} spacing={1.5} sx={{ mb: 1.5 }}>
          <Typography variant="h6">Pending & Recent Change Requests ({requests.length})</Typography>
          <TextField size="small" label="Checker Note" value={checkerNote} onChange={(e) => setCheckerNote(e.target.value)} sx={{ minWidth: 260 }} />
        </Stack>
        <TableContainer>
          <Table size="small">
            <TableHead>
              <TableRow>
                <TableCell>ID</TableCell>
                <TableCell>Dataset</TableCell>
                <TableCell>Action</TableCell>
                <TableCell>Maker</TableCell>
                <TableCell>Status</TableCell>
                <TableCell align="right">Workflow</TableCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {requests.length === 0 ? (
                <TableRow><TableCell colSpan={6}><Typography color="text.secondary">Create a draft change request above to test Maker-Checker flow.</Typography></TableCell></TableRow>
              ) : requests.map((cr) => (
                <TableRow key={cr.id} hover>
                  <TableCell>{cr.id.slice(0, 8)}</TableCell>
                  <TableCell>{cr.datasetCode}</TableCell>
                  <TableCell>{cr.action}</TableCell>
                  <TableCell>{cr.makerId}</TableCell>
                  <TableCell><Chip size="small" label={cr.status} color={cr.status === "APPROVED" ? "success" : cr.status === "REJECTED" ? "error" : "warning"} /></TableCell>
                  <TableCell align="right">
                    <Stack direction="row" spacing={1} justifyContent="flex-end">
                      {cr.status === "DRAFT" ? <Button size="small" variant="outlined" onClick={() => void transitionCR(cr.id, "submit")}>Submit</Button> : null}
                      {cr.status === "PENDING" ? (
                        <>
                          <Button size="small" variant="contained" onClick={() => void transitionCR(cr.id, "approve")}>Approve</Button>
                          <Button size="small" variant="outlined" color="error" onClick={() => void transitionCR(cr.id, "reject")}>Reject</Button>
                        </>
                      ) : null}
                    </Stack>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableContainer>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Advanced Search & Excel/CSV Export</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} sx={{ mb: 2 }}>
          <TextField size="small" label="Field" value={searchField} onChange={(e) => setSearchField(e.target.value)} />
          <FormControl size="small" sx={{ minWidth: 150 }}>
            <InputLabel id="mdm-search-op">Operator</InputLabel>
            <Select labelId="mdm-search-op" label="Operator" value={searchOp} onChange={(e) => setSearchOp(String(e.target.value))}>
              <MenuItem value="eq">Equals (=)</MenuItem>
              <MenuItem value="contains">Contains</MenuItem>
              <MenuItem value="startsWith">Starts With</MenuItem>
              <MenuItem value="gt">Greater Than (&gt;)</MenuItem>
              <MenuItem value="lt">Less Than (&lt;)</MenuItem>
            </Select>
          </FormControl>
          <TextField size="small" label="Value" value={searchVal} onChange={(e) => setSearchVal(e.target.value)} />
          <Button variant="contained" disabled={busy} onClick={() => void runSearch()}>Search</Button>
        </Stack>
        <TableContainer>
          <Table size="small">
            <TableHead><TableRow>{cols.map((c) => <TableCell key={c}>{c}</TableCell>)}</TableRow></TableHead>
            <TableBody>
              {searchRows.length === 0 ? (
                <TableRow><TableCell colSpan={Math.max(cols.length, 1)}><Typography color="text.secondary">No matching records.</Typography></TableCell></TableRow>
              ) : searchRows.map((row, idx) => (
                <TableRow key={idx} hover>{cols.map((c) => <TableCell key={c}>{String(row[c] ?? "")}</TableCell>)}</TableRow>
              ))}
            </TableBody>
          </Table>
        </TableContainer>
      </Paper>
    </Stack>
  );
}
