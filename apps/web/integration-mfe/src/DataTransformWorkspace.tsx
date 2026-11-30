import { useState, type ReactNode } from "react";
import type { RemoteRouteProps } from "@ods/mfe-contract";
import {
  Alert,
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
  Tab,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  Tabs,
  TextField,
  Typography,
} from "@ods/shared-ui";

interface QueryResult {
  data: Array<Record<string, unknown>>;
  metadata: {
    offset: number;
    limit: number;
    returned_count: number;
    execution_time_ms: number;
    has_next: boolean;
    cache_hit: boolean;
  };
}

interface ProcedureResult {
  resultSets: Array<Array<Record<string, unknown>>>;
  outParams: Record<string, unknown>;
  metadata: {
    procedure: string;
    resultSetCount: number;
    rowCounts: number[];
    truncated: boolean;
    executionTimeMs: number;
    requestId: string;
  };
}

export function DataTransformWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [subTab, setSubTab] = useState<"query" | "procedure" | "registry">("query");
  const [entity, setEntity] = useState("customers");
  const [fieldsCsv, setFieldsCsv] = useState("customer_id, full_name, status");
  const [filterField, setFilterField] = useState("status");
  const [filterOp, setFilterOp] = useState("eq");
  const [filterValue, setFilterValue] = useState("ACTIVE");
  const [limit, setLimit] = useState("20");
  const [offset, setOffset] = useState("0");
  const [queryRes, setQueryRes] = useState<QueryResult | null>(null);

  const [procAlias, setProcAlias] = useState("branch_summary");
  const [procParamsJson, setProcParamsJson] = useState('{\n  "fromDate": "2026-11-01",\n  "branch": "HN01"\n}');
  const [procRes, setProcRes] = useState<ProcedureResult | null>(null);

  const [dsKey, setDsKey] = useState("eod_warehouse");
  const [dsVendor, setDsVendor] = useState<"POSTGRESQL" | "SQLSERVER" | "ORACLE" | "MYSQL">("POSTGRESQL");
  const [dsSecretRef, setDsSecretRef] = useState("vault://secrets/dt/eod");
  const [dsDsn, setDsDsn] = useState("postgres://readonly@eod-db.internal:5432/eod");

  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const runQuery = async () => {
    setBusy(true);
    setError("");
    const fields = fieldsCsv.split(",").map((f) => f.trim()).filter(Boolean);
    const filters = filterField.trim()
      ? { [filterField.trim()]: { operator: filterOp, value: filterValue } }
      : undefined;
    const res = await platform.callApi<QueryResult>({
      method: "POST",
      path: "/v1/data-transform/query",
      body: {
        entity: entity.trim(),
        fields,
        filters,
        pagination: { limit: Number(limit) || 20, offset: Number(offset) || 0 },
      },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setQueryRes(res.data);
  };

  const runProcedure = async () => {
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(procParamsJson) as Record<string, unknown>;
    } catch {
      setError("Procedure params must be valid JSON.");
      return;
    }
    setBusy(true);
    setError("");
    const res = await platform.callApi<ProcedureResult>({
      method: "POST",
      path: `/v1/data-transform/procedures/${encodeURIComponent(procAlias.trim())}`,
      body: { params: parsed },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setProcRes(res.data);
  };

  const registerDatasource = async () => {
    setBusy(true);
    setError("");
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/admin/data-transform/datasources",
      body: {
        sourceKey: dsKey.trim(),
        dbVendor: dsVendor,
        dsnTemplate: dsDsn.trim(),
        secretRef: dsSecretRef.trim(),
        maxPoolSize: 20,
        maxConcurrentSp: 10,
        isActive: true,
      },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Registered external read-only datasource "${dsKey.trim()}" (${dsVendor}).`);
  };

  const invalidateCache = async () => {
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/admin/data-transform/cache/invalidate/${encodeURIComponent(entity.trim())}`,
      body: {},
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Invalidated cache for entity "${entity.trim()}".`);
  };

  const queryColumns = queryRes?.data?.[0] ? Object.keys(queryRes.data[0]) : [];

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Data Transform error" detail={error} /> : null}
      {notice ? <StatusPanel title="Data Transform status" detail={notice} /> : null}

      <Tabs value={subTab} onChange={(_, v: "query" | "procedure" | "registry") => setSubTab(v)} sx={{ borderBottom: 1, borderColor: "divider" }}>
        <Tab value="query" label="Dynamic Query Workbench" />
        <Tab value="procedure" label="Stored Procedure Runner" />
        <Tab value="registry" label="Datasources & Cache" />
      </Tabs>

      {subTab === "query" ? (
        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Read-Only Dynamic Query (No Raw SQL)</Typography>
          <Box sx={{ display: "grid", gap: 1.5, gridTemplateColumns: { xs: "1fr", md: "repeat(3, 1fr)" }, mb: 2 }}>
            <TextField size="small" label="Entity Alias" value={entity} onChange={(e) => setEntity(e.target.value)} />
            <TextField size="small" label="Fields (comma-separated)" value={fieldsCsv} onChange={(e) => setFieldsCsv(e.target.value)} />
            <Stack direction="row" spacing={1}>
              <TextField size="small" label="Limit" value={limit} onChange={(e) => setLimit(e.target.value)} sx={{ width: 90 }} />
              <TextField size="small" label="Offset" value={offset} onChange={(e) => setOffset(e.target.value)} sx={{ width: 90 }} />
            </Stack>
            <TextField size="small" label="Filter Field" value={filterField} onChange={(e) => setFilterField(e.target.value)} />
            <FormControl size="small">
              <InputLabel id="dt-filter-op">Operator</InputLabel>
              <Select labelId="dt-filter-op" label="Operator" value={filterOp} onChange={(e) => setFilterOp(String(e.target.value))}>
                <MenuItem value="eq">eq (=)</MenuItem>
                <MenuItem value="ne">ne (&lt;&gt;)</MenuItem>
                <MenuItem value="gt">gt (&gt;)</MenuItem>
                <MenuItem value="gte">gte (&gt;=)</MenuItem>
                <MenuItem value="lt">lt (&lt;)</MenuItem>
                <MenuItem value="lte">lte (&lt;=)</MenuItem>
                <MenuItem value="like">like</MenuItem>
                <MenuItem value="is_null">is_null</MenuItem>
                <MenuItem value="is_not_null">is_not_null</MenuItem>
              </Select>
            </FormControl>
            <TextField size="small" label="Filter Value" value={filterValue} onChange={(e) => setFilterValue(e.target.value)} />
          </Box>
          <Stack direction="row" spacing={1.5} sx={{ mb: 2 }}>
            <Button variant="contained" disabled={busy || !entity.trim()} onClick={() => void runQuery()}>Execute Query</Button>
            <Button variant="outlined" disabled={!entity.trim()} onClick={() => void invalidateCache()}>Invalidate Entity Cache</Button>
          </Stack>

          {queryRes ? (
            <Stack spacing={1.5}>
              <Stack direction="row" spacing={1} flexWrap="wrap">
                <Chip size="small" label={`Rows: ${queryRes.metadata.returned_count}`} />
                <Chip size="small" label={`${queryRes.metadata.execution_time_ms} ms`} />
                <Chip size="small" color={queryRes.metadata.cache_hit ? "success" : "default"} label={queryRes.metadata.cache_hit ? "CACHE HIT" : "CACHE MISS"} />
                <Chip size="small" label={queryRes.metadata.has_next ? "Has Next Page" : "Last Page"} />
              </Stack>
              <TableContainer>
                <Table size="small">
                  <TableHead>
                    <TableRow>{queryColumns.map((col) => <TableCell key={col}>{col}</TableCell>)}</TableRow>
                  </TableHead>
                  <TableBody>
                    {queryRes.data.map((row, idx) => (
                      <TableRow key={idx} hover>
                        {queryColumns.map((col) => <TableCell key={col}>{String(row[col] ?? "")}</TableCell>)}
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </TableContainer>
            </Stack>
          ) : null}
        </Paper>
      ) : null}

      {subTab === "procedure" ? (
        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Registered Stored Procedure Runner</Typography>
          <Stack spacing={1.5} sx={{ mb: 2 }}>
            <TextField size="small" label="Procedure Alias" value={procAlias} onChange={(e) => setProcAlias(e.target.value)} sx={{ maxWidth: 360 }} />
            <TextField multiline minRows={4} label="IN / INOUT Params (JSON)" value={procParamsJson} onChange={(e) => setProcParamsJson(e.target.value)} />
            <Box>
              <Button variant="contained" disabled={busy || !procAlias.trim()} onClick={() => void runProcedure()}>Execute Procedure</Button>
            </Box>
          </Stack>
          {procRes ? (
            <Stack spacing={1.5}>
              {procRes.metadata.truncated ? <Alert severity="warning">Result set was truncated at maxRows limit. Narrow your date range or filter.</Alert> : null}
              <Stack direction="row" spacing={1} flexWrap="wrap">
                <Chip size="small" label={`Result Sets: ${procRes.metadata.resultSetCount}`} />
                <Chip size="small" label={`${procRes.metadata.executionTimeMs} ms`} />
                <Chip size="small" label={`Request ID: ${procRes.metadata.requestId}`} />
              </Stack>
              {Object.keys(procRes.outParams ?? {}).length > 0 ? (
                <Typography variant="body2">OUT Params: {JSON.stringify(procRes.outParams)}</Typography>
              ) : null}
            </Stack>
          ) : null}
        </Paper>
      ) : null}

      {subTab === "registry" ? (
        <Paper variant="outlined" sx={{ p: 2.5 }}>
          <Typography variant="h6" sx={{ mb: 1.5 }}>Register External Read-Only Datasource (ADR-004 Compliant)</Typography>
          <Box sx={{ display: "grid", gap: 1.5, gridTemplateColumns: { xs: "1fr", md: "repeat(2, 1fr)" }, mb: 2 }}>
            <TextField size="small" label="Source Key" value={dsKey} onChange={(e) => setDsKey(e.target.value)} />
            <FormControl size="small">
              <InputLabel id="dt-vendor">DB Vendor</InputLabel>
              <Select labelId="dt-vendor" label="DB Vendor" value={dsVendor} onChange={(e) => setDsVendor(String(e.target.value) as "POSTGRESQL" | "SQLSERVER" | "ORACLE" | "MYSQL")}>
                <MenuItem value="POSTGRESQL">PostgreSQL</MenuItem>
                <MenuItem value="SQLSERVER">SQL Server</MenuItem>
                <MenuItem value="ORACLE">Oracle</MenuItem>
                <MenuItem value="MYSQL">MySQL</MenuItem>
              </Select>
            </FormControl>
            <TextField size="small" label="DSN Template" value={dsDsn} onChange={(e) => setDsDsn(e.target.value)} />
            <TextField size="small" label="Secret Ref (vault://)" value={dsSecretRef} onChange={(e) => setDsSecretRef(e.target.value)} />
          </Box>
          <Button variant="contained" disabled={busy} onClick={() => void registerDatasource()}>Register Datasource</Button>
        </Paper>
      ) : null}
    </Stack>
  );
}
