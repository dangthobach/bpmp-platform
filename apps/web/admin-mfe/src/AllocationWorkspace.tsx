import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { RemoteRouteProps } from "@ods/mfe-contract";
import {
  Box,
  Button,
  Chip,
  ErrorPanel,
  FormControl,
  FormControlLabel,
  InputLabel,
  MenuItem,
  Paper,
  Select,
  Stack,
  StatusPanel,
  Switch,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
} from "@ods/shared-ui";

interface AllocationGroup {
  ID: string;
  GroupCode: string;
  Name: string;
  ActiveStatus: "ACTIVE" | "DEACTIVE";
  LimitCheck: boolean;
  ResetCounterByDay: boolean;
  TimeResetCounter: string;
  Timezone: string;
  RowVersion: number;
}

interface AllocationHistory {
  ID: string;
  ApplicationID: string;
  WorkItemID: string;
  AssignedActorID: string;
  Action: string;
  Status: string;
  Reason: string;
  ProcessedBy: string;
  CreatedAt: string;
}

export function AllocationWorkspace({ platform }: RemoteRouteProps): ReactNode {
  const [groups, setGroups] = useState<AllocationGroup[]>([]);
  const [history, setHistory] = useState<AllocationHistory[]>([]);
  const [selectedGroupId, setSelectedGroupId] = useState("");

  const [groupCode, setGroupCode] = useState("CREDIT_L1");
  const [name, setName] = useState("Credit Underwriting L1");
  const [limitCheck, setLimitCheck] = useState(true);
  const [resetByDay, setResetByDay] = useState(true);
  const [timeReset, setTimeReset] = useState("00:00:00");

  const [actorId, setActorId] = useState("officer-01");
  const [limitCase, setLimitCase] = useState("20");
  const [dayType, setDayType] = useState<"EVERYDAY" | "WORKING_DAY" | "WEEKEND">("WORKING_DAY");
  const [activeTime, setActiveTime] = useState("08:00:00");
  const [deactiveTime, setDeactiveTime] = useState("17:30:00");

  const [appId, setAppId] = useState("APP-2026-001");
  const [workItemId, setWorkItemId] = useState("wi-1001");
  const [preAssignee, setPreAssignee] = useState("");

  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(async () => {
    const [gRes, hRes] = await Promise.all([
      platform.callApi<{ items: AllocationGroup[] }>({ method: "GET", path: "/v1/allocations/groups?limit=50" }),
      platform.callApi<{ items: AllocationHistory[] }>({ method: "GET", path: "/v1/allocations/history?limit=25" }),
    ]);
    if (gRes.ok) {
      const items = gRes.data.items ?? [];
      setGroups(items);
      if (!selectedGroupId && items[0]) setSelectedGroupId(items[0].ID);
    }
    if (hRes.ok) setHistory(hRes.data.items ?? []);
  }, [platform, selectedGroupId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const createGroup = async () => {
    setBusy(true);
    setError("");
    const res = await platform.callApi<AllocationGroup>({
      method: "POST",
      path: "/v1/allocations/groups",
      idempotencyKey: crypto.randomUUID(),
      body: {
        groupCode: groupCode.trim().toUpperCase(),
        name: name.trim(),
        activeStatus: "ACTIVE",
        limitCheck,
        resetCounterByDay: resetByDay,
        timeResetCounter: timeReset,
        timezone: "Asia/Ho_Chi_Minh",
      },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Created allocation group "${res.data.GroupCode}".`);
    setSelectedGroupId(res.data.ID);
    await refresh();
  };

  const addAllocationUser = async () => {
    if (!selectedGroupId || !actorId.trim()) return;
    setError("");
    const res = await platform.callApi({
      method: "PUT",
      path: `/v1/allocations/groups/${encodeURIComponent(selectedGroupId)}/users`,
      body: {
        users: [{ ActorID: actorId.trim(), ActiveStatus: "ACTIVE", LimitCase: Number(limitCase) || 20 }],
      },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Updated allocation user "${actorId.trim()}" in group.`);
  };

  const addCutOffRule = async () => {
    if (!selectedGroupId) return;
    setError("");
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/allocations/groups/${encodeURIComponent(selectedGroupId)}/cutoff-rules`,
      body: { activeStatus: "ACTIVE", dayType, activeTime, deactiveTime },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Added CutOff rule (${dayType} ${activeTime}–${deactiveTime}).`);
  };

  const runAutoAssign = async () => {
    if (!selectedGroupId) return;
    setBusy(true);
    setError("");
    const res = await platform.callApi<{ status: string; assignedActorId?: string; reason: string }>({
      method: "POST",
      path: "/v1/allocations/auto-assign",
      idempotencyKey: crypto.randomUUID(),
      body: {
        allocationGroupId: selectedGroupId,
        applicationId: appId.trim(),
        workItemId: workItemId.trim(),
        preAssignee: preAssignee.trim() || undefined,
      },
    });
    setBusy(false);
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Auto-allocate result: ${res.data.status}${res.data.assignedActorId ? ` → ${res.data.assignedActorId}` : ""} (${res.data.reason}).`);
    await refresh();
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Allocation error" detail={error} onRetry={() => void refresh()} /> : null}
      {notice ? <StatusPanel title="Allocation status" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Create Allocation Group (Round-Robin · Cutoff · Limit)</Typography>
        <Box sx={{ display: "grid", gap: 1.5, gridTemplateColumns: { xs: "1fr", md: "repeat(3, 1fr)" }, mb: 1.5 }}>
          <TextField size="small" label="Group Code" value={groupCode} onChange={(e) => setGroupCode(e.target.value)} />
          <TextField size="small" label="Group Name" value={name} onChange={(e) => setName(e.target.value)} />
          <TextField size="small" label="Reset Time (HH:MM:SS)" value={timeReset} onChange={(e) => setTimeReset(e.target.value)} />
        </Box>
        <Stack direction={{ xs: "column", sm: "row" }} spacing={2} alignItems={{ sm: "center" }} sx={{ mb: 1.5 }}>
          <FormControlLabel control={<Switch checked={limitCheck} onChange={(_, c) => setLimitCheck(c)} />} label="Enforce Limit per User" />
          <FormControlLabel control={<Switch checked={resetByDay} onChange={(_, c) => setResetByDay(c)} />} label="Reset Counter Daily" />
          <Button variant="contained" disabled={busy || !groupCode.trim()} onClick={() => void createGroup()}>Create Group</Button>
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Configure Selected Group & Auto-Allocate</Typography>
        <FormControl size="small" sx={{ minWidth: 280, mb: 2 }}>
          <InputLabel id="alloc-group-select">Active Allocation Group</InputLabel>
          <Select labelId="alloc-group-select" label="Active Allocation Group" value={selectedGroupId} onChange={(e) => setSelectedGroupId(String(e.target.value))}>
            {groups.map((g) => <MenuItem key={g.ID} value={g.ID}>{g.GroupCode} — {g.Name} ({g.ActiveStatus})</MenuItem>)}
          </Select>
        </FormControl>

        <Box sx={{ display: "grid", gap: 2, gridTemplateColumns: { xs: "1fr", lg: "repeat(3, 1fr)" } }}>
          <Box sx={{ p: 2, border: "1px solid #e2e7e3", borderRadius: 2 }}>
            <Typography fontWeight={700} sx={{ mb: 1 }}>1. Add / Update User</Typography>
            <Stack spacing={1.25}>
              <TextField size="small" label="Actor ID" value={actorId} onChange={(e) => setActorId(e.target.value)} />
              <TextField size="small" label="Limit Case" value={limitCase} onChange={(e) => setLimitCase(e.target.value)} />
              <Button size="small" variant="outlined" disabled={!selectedGroupId} onClick={() => void addAllocationUser()}>Save User</Button>
            </Stack>
          </Box>

          <Box sx={{ p: 2, border: "1px solid #e2e7e3", borderRadius: 2 }}>
            <Typography fontWeight={700} sx={{ mb: 1 }}>2. CutOff Time Window</Typography>
            <Stack spacing={1.25}>
              <FormControl size="small">
                <InputLabel id="alloc-daytype">Day Type</InputLabel>
                <Select labelId="alloc-daytype" label="Day Type" value={dayType} onChange={(e) => setDayType(String(e.target.value) as "EVERYDAY" | "WORKING_DAY" | "WEEKEND")}>
                  <MenuItem value="WORKING_DAY">Working Day (Mon–Fri)</MenuItem>
                  <MenuItem value="EVERYDAY">Everyday</MenuItem>
                  <MenuItem value="WEEKEND">Weekend</MenuItem>
                </Select>
              </FormControl>
              <Stack direction="row" spacing={1}>
                <TextField size="small" label="From" value={activeTime} onChange={(e) => setActiveTime(e.target.value)} />
                <TextField size="small" label="To" value={deactiveTime} onChange={(e) => setDeactiveTime(e.target.value)} />
              </Stack>
              <Button size="small" variant="outlined" disabled={!selectedGroupId} onClick={() => void addCutOffRule()}>Add CutOff Rule</Button>
            </Stack>
          </Box>

          <Box sx={{ p: 2, border: "1px solid #e2e7e3", borderRadius: 2 }}>
            <Typography fontWeight={700} sx={{ mb: 1 }}>3. Auto-Allocate Work Item</Typography>
            <Stack spacing={1.25}>
              <TextField size="small" label="Application ID" value={appId} onChange={(e) => setAppId(e.target.value)} />
              <TextField size="small" label="Work Item ID" value={workItemId} onChange={(e) => setWorkItemId(e.target.value)} />
              <TextField size="small" label="PreAssignee (optional)" value={preAssignee} onChange={(e) => setPreAssignee(e.target.value)} />
              <Button size="small" variant="contained" disabled={busy || !selectedGroupId} onClick={() => void runAutoAssign()}>Run Auto-Assign</Button>
            </Stack>
          </Box>
        </Box>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Allocation Audit History ({history.length})</Typography>
        <TableContainer>
          <Table size="small">
            <TableHead>
              <TableRow>
                <TableCell>Application</TableCell>
                <TableCell>Work Item</TableCell>
                <TableCell>Assignee</TableCell>
                <TableCell>Action</TableCell>
                <TableCell>Status</TableCell>
                <TableCell>Reason</TableCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {history.length === 0 ? (
                <TableRow><TableCell colSpan={6}><Typography color="text.secondary">No allocation events recorded yet.</Typography></TableCell></TableRow>
              ) : history.map((h) => (
                <TableRow key={h.ID} hover>
                  <TableCell>{h.ApplicationID}</TableCell>
                  <TableCell>{h.WorkItemID}</TableCell>
                  <TableCell>{h.AssignedActorID || "—"}</TableCell>
                  <TableCell>{h.Action}</TableCell>
                  <TableCell><Chip size="small" label={h.Status} color={h.Status === "SUCCESS" ? "success" : h.Status === "ALLOCATION_LATE" ? "warning" : "error"} /></TableCell>
                  <TableCell>{h.Reason}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableContainer>
      </Paper>
    </Stack>
  );
}
