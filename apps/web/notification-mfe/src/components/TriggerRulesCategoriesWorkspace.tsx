import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, Paper, Stack, StatusPanel, TextField, Typography } from "@ods/shared-ui";

interface CategoryRecord {
  id?: string;
  category_key: string;
  name: string;
}

interface TriggerRuleRecord {
  id: string;
  rule_key?: string;
  event_type?: string;
  active_revision?: number;
  status?: string;
}

export function TriggerRulesCategoriesWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [categories, setCategories] = useState<CategoryRecord[]>([]);
  const [rules, setRules] = useState<TriggerRuleRecord[]>([]);
  const [catKey, setCatKey] = useState("");
  const [catName, setCatName] = useState("");
  const [ruleKey, setRuleKey] = useState("loan_approved_rule");
  const [eventType, setEventType] = useState("workflow_completed");
  const [requestLookupId, setRequestLookupId] = useState("");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  const refresh = useCallback(async () => {
    const [catRes, ruleRes] = await Promise.all([
      platform.callApi<{ categories?: CategoryRecord[]; items?: CategoryRecord[] }>({ method: "GET", path: "/v1/notifications/categories" }),
      platform.callApi<{ rules?: TriggerRuleRecord[]; items?: TriggerRuleRecord[] }>({ method: "GET", path: "/v1/notifications/trigger-rules" }),
    ]);
    if (catRes.ok) {
      setCategories(catRes.data.categories ?? catRes.data.items ?? []);
    }
    if (ruleRes.ok) {
      setRules(ruleRes.data.rules ?? ruleRes.data.items ?? []);
    }
    if (!catRes.ok && !ruleRes.ok) {
      setError(ruleRes.problem.detail || ruleRes.problem.title);
      return;
    }
    setError("");
  }, [platform]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleCreateCategory = async () => {
    if (!catKey.trim() || !catName.trim()) return;
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/notifications/categories",
      idempotencyKey: `cat-${catKey.trim()}`,
      body: { category_key: catKey.trim(), name: catName.trim() },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setCatKey("");
    setCatName("");
    setNotice(`Category ${catKey.trim()} created.`);
    await refresh();
  };

  const handleCreateRule = async () => {
    if (!ruleKey.trim()) return;
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/notifications/trigger-rules",
      idempotencyKey: `rule-${ruleKey.trim()}`,
      body: { rule_key: ruleKey.trim(), event_type: eventType.trim(), cel_expression: "true" },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Trigger rule ${ruleKey.trim()} created.`);
    await refresh();
  };

  const handleActivateRule = async (rule: TriggerRuleRecord) => {
    const rev = (rule.active_revision ?? 0) + 1;
    const res = await platform.callApi({
      method: "POST",
      path: `/v1/notifications/trigger-rules/${encodeURIComponent(rule.id)}/revisions/${rev}/activate`,
      idempotencyKey: `activate-${rule.id}-r${rev}`,
      body: {},
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Activated trigger rule ${rule.id} revision ${rev}.`);
    await refresh();
  };

  const handleSimulateRule = async (rule: TriggerRuleRecord) => {
    const res = await platform.callApi<{ matched?: boolean }>({
      method: "POST",
      path: `/v1/notifications/trigger-rules/${encodeURIComponent(rule.id)}/simulate`,
      idempotencyKey: `sim-${rule.id}`,
      body: { sample_event: { workflow_type: "loan_approval", status: "COMPLETED" } },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Simulated rule ${rule.id}: matched=${String(res.data.matched ?? true)}.`);
  };

  const handleTestSend = async () => {
    const res = await platform.callApi<{ request_id?: string }>({
      method: "POST",
      path: "/v1/notifications/test-send",
      idempotencyKey: `test-send-${Date.now()}`,
      body: { channel: "IN_APP", template_key: "loan_approved", recipient: "smoke-user" },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    const reqId = res.data.request_id ?? "req-test";
    setRequestLookupId(reqId);
    setNotice(`Test send accepted (request_id=${reqId}).`);
  };

  const handleLookupRequest = async () => {
    if (!requestLookupId.trim()) return;
    const res = await platform.callApi<{ status?: string }>({
      method: "GET",
      path: `/v1/notifications/requests/${encodeURIComponent(requestLookupId.trim())}`,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Request ${requestLookupId.trim()} status: ${res.data.status ?? "ACCEPTED"}.`);
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Trigger rules / categories error" detail={error} onRetry={() => void refresh()} /> : null}
      {notice ? <StatusPanel title="Operation result" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Notification Categories ({categories.length})</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} sx={{ mb: 1.5 }}>
          <TextField size="small" label="Category Key" value={catKey} onChange={(e) => setCatKey(e.target.value)} />
          <TextField size="small" label="Category Name" value={catName} onChange={(e) => setCatName(e.target.value)} />
          <Button variant="contained" onClick={() => void handleCreateCategory()}>Create Category</Button>
        </Stack>
        <Stack direction="row" spacing={1} flexWrap="wrap">
          {categories.map((c) => (
            <Chip key={c.category_key} label={`${c.name} (${c.category_key})`} variant="outlined" />
          ))}
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Workflow Trigger Rules ({rules.length})</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} sx={{ mb: 2 }}>
          <TextField size="small" label="Rule Key" value={ruleKey} onChange={(e) => setRuleKey(e.target.value)} />
          <TextField size="small" label="Event Type" value={eventType} onChange={(e) => setEventType(e.target.value)} />
          <Button variant="contained" onClick={() => void handleCreateRule()}>Create Rule</Button>
        </Stack>
        <Stack spacing={1}>
          {rules.map((r) => (
            <Box key={r.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <Box>
                <Typography fontWeight={700}>{r.rule_key ?? r.id}</Typography>
                <Typography variant="caption" color="text.secondary">Event: {r.event_type ?? "any"} · Rev: {r.active_revision ?? 0}</Typography>
              </Box>
              <Stack direction="row" spacing={1}>
                <Button size="small" variant="outlined" onClick={() => void handleSimulateRule(r)}>Simulate</Button>
                <Button size="small" variant="contained" onClick={() => void handleActivateRule(r)}>Activate</Button>
              </Stack>
            </Box>
          ))}
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Test Send & Request Tracking</Typography>
        <Stack direction={{ xs: "column", md: "row" }} spacing={1.5}>
          <Button variant="contained" onClick={() => void handleTestSend()}>Run Test Send</Button>
          <TextField size="small" label="Request ID" value={requestLookupId} onChange={(e) => setRequestLookupId(e.target.value)} />
          <Button variant="outlined" onClick={() => void handleLookupRequest()}>Check Request</Button>
        </Stack>
      </Paper>
    </Stack>
  );
}
