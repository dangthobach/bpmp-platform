import { useEffect, useRef, useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Alert,
  Box,
  Button,
  Chip,
  Divider,
  EmptyState,
  FormControl,
  InputLabel,
  KpiCard,
  LoadingPanel,
  MenuItem,
  Paper,
  SectionCard,
  Select,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
} from "@ods/shared-ui";
import { commandKey, isRecord, rows, send } from "./api";

function stateColor(state: string): "success" | "warning" | "info" | "default" {
  if (state === "PUBLISHED" || state === "ACTIVE") return "success";
  if (state === "VALIDATED") return "info";
  if (state === "DRAFT") return "warning";
  return "default";
}

export function AccessWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [selectedId, setSelectedId] = useState("");
  const [snapshotJson, setSnapshotJson] = useState('{\n  "schema_version": 1,\n  "entries": [],\n  "policy_grants": []\n}');
  const [reason, setReason] = useState("");
  const [notice, setNotice] = useState("");
  const [failure, setFailure] = useState("");
  const retries = useRef(new Map<string, { fingerprint: string; key: string }>());
  const [selectedProjectId, setSelectedProjectId] = useState(platform.activeProjectId ?? "");
  useEffect(() => {
    if (platform.activeProjectId !== undefined) {
      setSelectedProjectId(platform.activeProjectId);
      setPolicy((prev) => ({ ...prev, project_id: platform.activeProjectId ?? "" }));
    }
  }, [platform.activeProjectId]);
  const [grantBuilder, setGrantBuilder] = useState({
    role: "",
    owner_id: "bpmp-engine",
    resource_type: "workflow_instance",
    action: "*",
    effect: "ALLOW",
  });
  const [policy, setPolicy] = useState({
    policy_ref: "",
    project_id: "",
    workflow_type: "",
    workflow_version: "",
    node_id: "",
    assignee_id: "",
    candidate_group: "",
    sla_duration_ms: 0,
    escalation_policy_ref: "",
    config_version: "",
    expected_version: 0,
  });
  const [profile, setProfile] = useState({ username: "", issuer: "", subject: "" });
  const [roleBindUserId, setRoleBindUserId] = useState("");
  const [roleBindRoleId, setRoleBindRoleId] = useState("");

  const versions = useSWR(["studio-access-versions"], async () => send(platform.callApi, "GET", "/v1/access/catalog/versions"));
  const entries = useSWR(["studio-access-entries"], async () => send(platform.callApi, "GET", "/v1/access/catalog/entries"));
  const audit = useSWR(["studio-access-audit"], async () => send(platform.callApi, "GET", "/v1/access/catalog/audit?limit=100"));
  const roles = useSWR(["studio-access-roles"], async () => send(platform.callApi, "GET", "/v1/access/catalog/roles"));
  const users = useSWR(["studio-access-users"], async () => send(platform.callApi, "GET", "/v1/access/users?limit=50"));
  const queues = useSWR(["studio-access-queues"], async () => send(platform.callApi, "GET", "/v1/access/queues"));
  const projects = useSWR(["studio-access-projects"], async () => send(platform.callApi, "GET", "/v1/authoring/projects?limit=100"));
  const policies = useSWR(["studio-assignment-policies", selectedProjectId], async () =>
    send(platform.callApi, "GET", selectedProjectId ? `/v1/assignment-policies?page_size=50&project_id=${encodeURIComponent(selectedProjectId)}` : "/v1/assignment-policies?page_size=50"),
  );
  const processModels = useSWR(["studio-access-processes", selectedProjectId], async () =>
    send(platform.callApi, "GET", selectedProjectId ? `/v1/authoring/process-models?project_id=${encodeURIComponent(selectedProjectId)}` : "/v1/authoring/process-models"),
  );

  const projectRows = projects.data?.ok ? rows(projects.data.data, "projects", "items") : [];

  const versionRows = versions.data?.ok ? rows(versions.data.data) : [];
  const selected = versionRows.find((v) => v.id === selectedId);
  const auditRows = audit.data?.ok ? rows(audit.data.data) : [];
  const entryRows = entries.data?.ok ? rows(entries.data.data) : [];
  const userRows = users.data?.ok ? rows(users.data.data, "users", "items") : [];
  const roleRows = roles.data?.ok ? rows(roles.data.data, "roles", "items") : [];
  const queueRows = queues.data?.ok ? rows(queues.data.data, "queues", "items") : [];
  const policyRows = policies.data?.ok ? rows(policies.data.data, "policies", "items") : [];
  const processRows = processModels.data?.ok ? rows(processModels.data.data, "process_models", "models", "items") : [];

  async function mutate(method: "POST" | "PUT" | "DELETE", path: string, body: unknown, label: string): Promise<void> {
    setFailure(""); setNotice("");
    const fingerprint = JSON.stringify({ method, path, body });
    const previous = retries.current.get(path);
    const key = previous?.fingerprint === fingerprint ? previous.key : commandKey();
    retries.current.set(path, { fingerprint, key });
    const result = await send(platform.callApi, method, path, body, key);
    if (!result.ok) {
      setFailure(`${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}, request ${result.requestId}). ${result.problem.status === 409 ? "Reload latest revision before editing." : "Review current version before retrying."}`);
      if (result.problem.status === 409) { retries.current.delete(path); await versions.mutate(); }
      return;
    }
    retries.current.delete(path);
    setNotice(`${label} succeeded (${result.requestId}).`);
    await Promise.all([versions.mutate(), audit.mutate()]);
  }

  function parseSnapshot(): Record<string, unknown> | undefined {
    try {
      const parsed: unknown = JSON.parse(snapshotJson);
      if (!isRecord(parsed) || !Array.isArray(parsed.entries) || !Array.isArray(parsed.policy_grants)) {
        throw new Error("Snapshot must contain entries and policy_grants arrays.");
      }
      return parsed;
    } catch (error) {
      setFailure(error instanceof Error ? error.message : "Snapshot JSON is invalid.");
      return undefined;
    }
  }

  async function createDraft(): Promise<void> {
    const snapshot = parseSnapshot();
    if (!snapshot || !reason.trim()) return;
    await mutate("POST", "/v1/access/catalog/versions", { snapshot, reason: reason.trim() }, "Access draft created");
  }

  async function saveDraft(): Promise<void> {
    if (!selected || selected.state !== "DRAFT") return;
    const snapshot = parseSnapshot();
    if (!snapshot || !reason.trim()) return;
    await mutate("PUT", `/v1/access/catalog/versions/${encodeURIComponent(selectedId)}`, {
      expected_draft_revision: Number(selected.draft_revision),
      snapshot,
      reason: reason.trim(),
    }, "Access draft updated");
  }

  async function validate(): Promise<void> {
    if (selected) await mutate("POST", `/v1/access/catalog/versions/${encodeURIComponent(selectedId)}/validate`, {}, "Access catalog validation");
  }

  async function publish(): Promise<void> {
    if (selected?.state === "VALIDATED" && reason.trim()) {
      await mutate("POST", `/v1/access/catalog/versions/${encodeURIComponent(selectedId)}/publish`, {
        expected_version_num: Number(selected.version_num),
        reason: reason.trim(),
      }, "Access catalog publish");
    }
  }

  function loadSelected(id: string): void {
    setSelectedId(id);
    const item = versionRows.find((v) => v.id === id);
    if (item && isRecord(item.snapshot)) setSnapshotJson(JSON.stringify(item.snapshot, null, 2));
  }

  async function savePolicy(): Promise<void> {
    if (!policy.policy_ref.trim() || !policy.workflow_type.trim() || !policy.workflow_version.trim() || !policy.node_id.trim() || !policy.config_version.trim() || ((policy.assignee_id.trim() === "") === (policy.candidate_group.trim() === ""))) {
      setFailure("Assignment policy requires its workflow/node/config fields and exactly one assignee or candidate group.");
      return;
    }
    await mutate("PUT", "/v1/assignment-policies", policy, "Assignment policy saved");
    await Promise.all([policies.mutate(), queues.mutate()]);
  }

  async function provisionProfile(): Promise<void> {
    if (!profile.username.trim() || !profile.issuer.trim() || !profile.subject.trim()) {
      setFailure("Username, IdP issuer and IdP subject are required.");
      return;
    }
    await mutate("POST", "/v1/access/identity/profiles", {
      username: profile.username.trim(),
      issuer: profile.issuer.trim(),
      subject: profile.subject.trim(),
    }, "Tenant access profile provisioned");
    await users.mutate();
  }

  async function bindRole(action: "assign" | "revoke"): Promise<void> {
    if (!roleBindUserId || !roleBindRoleId) {
      setFailure("Select both a user and a role.");
      return;
    }
    const path = `/v1/access/users/${encodeURIComponent(roleBindUserId)}/roles/${encodeURIComponent(roleBindRoleId)}`;
    await mutate(action === "assign" ? "POST" : "DELETE", path, action === "assign" ? {} : undefined, action === "assign" ? "Role assigned" : "Role revoked");
    await users.mutate();
  }

  function appendProjectGrant(): void {
    const parsed = parseSnapshot();
    if (!parsed) return;
    if (!selectedProjectId || !grantBuilder.role.trim()) {
      setFailure("Select a Project and Role before adding a project-scoped policy grant.");
      return;
    }
    const existing = Array.isArray(parsed.policy_grants) ? parsed.policy_grants : [];
    const nextGrant = {
      grant_id: `proj-${selectedProjectId.slice(0, 8)}-${grantBuilder.role.trim()}-${existing.length + 1}`,
      owner_id: grantBuilder.owner_id.trim() || "bpmp-engine",
      roles: [grantBuilder.role.trim()],
      resource_type: grantBuilder.resource_type.trim() || "*",
      action: grantBuilder.action.trim() || "*",
      effect: grantBuilder.effect,
      tenant_scope: false,
      project_scope_ids: [selectedProjectId],
    };
    const updated = { ...parsed, policy_grants: [...existing, nextGrant] };
    setSnapshotJson(JSON.stringify(updated, null, 2));
    setNotice(`Added project-scoped ${grantBuilder.effect} grant for role "${grantBuilder.role}" in project.`);
  }

  function editPolicy(item: Record<string, unknown>): void {
    setPolicy({
      policy_ref: String(item.policy_ref ?? ""),
      project_id: String(item.project_id ?? selectedProjectId),
      workflow_type: String(item.workflow_type ?? ""),
      workflow_version: String(item.workflow_version ?? ""),
      node_id: String(item.node_id ?? ""),
      assignee_id: String(item.assignee_id ?? ""),
      candidate_group: String(item.candidate_group ?? ""),
      sla_duration_ms: Number(item.sla_duration_ms ?? 0),
      escalation_policy_ref: String(item.escalation_policy_ref ?? ""),
      config_version: String(item.config_version ?? ""),
      expected_version: Number(item.version ?? 0),
    });
  }

  function resetPolicy(): void {
    setPolicy({
      policy_ref: "",
      project_id: selectedProjectId,
      workflow_type: "",
      workflow_version: "",
      node_id: "",
      assignee_id: "",
      candidate_group: "",
      sla_duration_ms: 0,
      escalation_policy_ref: "",
      config_version: "",
      expected_version: 0,
    });
  }

  return (
    <Stack spacing={2.5}>
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr 1fr", md: "repeat(4, 1fr)" }, gap: 2 }}>
        <KpiCard label="Catalog Versions" value={versionRows.length} hint="Owner-authorized policy snapshots" />
        <KpiCard label="Directory Users" value={userRows.length} hint="Linked OIDC tenant profiles" tone="success" />
        <KpiCard label="RBAC Roles" value={roleRows.length} hint="Active tenant roles" />
        <KpiCard label="Assignment Policies" value={policyRows.length} hint="Human Runtime routing rules" />
      </Box>

      {failure ? <Alert severity="error" role="alert" onClose={() => setFailure("")}>{failure}</Alert> : null}
      {notice ? <Alert severity="success" role="status" onClose={() => setNotice("")}>{notice}</Alert> : null}

      <SectionCard
        title="Identity & Role Management"
        subtitle="Link verified Keycloak IdP identities to tenant profiles and manage role bindings"
      >
        <Stack spacing={2.5}>
          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "1fr 1fr" }, gap: 2.5 }}>
            <Paper variant="outlined" sx={{ p: 2, borderRadius: 2, bgcolor: "#fbfdfb" }} component="section" aria-label="Provision tenant identity profile">
              <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 0.5 }}>Provision Tenant Access Profile</Typography>
              <Typography variant="caption" color="text.secondary" sx={{ display: "block", mb: 1.5 }}>
                Link an exact OIDC issuer and subject to a BPMP tenant profile. Credentials and IdP role claims are never stored.
              </Typography>
              <Stack spacing={1.5}>
                <TextField
                  size="small"
                  fullWidth
                  label="Identity username"
                  placeholder="e.g. jane.doe"
                  inputProps={{ "aria-label": "Identity username" }}
                  value={profile.username}
                  onChange={(e) => setProfile({ ...profile, username: e.target.value })}
                />
                <TextField
                  size="small"
                  fullWidth
                  label="Keycloak issuer"
                  placeholder="https://idp.example/realms/bpmp"
                  inputProps={{ "aria-label": "Keycloak issuer" }}
                  value={profile.issuer}
                  onChange={(e) => setProfile({ ...profile, issuer: e.target.value })}
                />
                <TextField
                  size="small"
                  fullWidth
                  label="Keycloak subject"
                  placeholder="subject UUID"
                  inputProps={{ "aria-label": "Keycloak subject" }}
                  value={profile.subject}
                  onChange={(e) => setProfile({ ...profile, subject: e.target.value })}
                />
                <Box>
                  <Button
                    type="button"
                    variant="contained"
                    size="small"
                    disabled={!profile.username.trim() || !profile.issuer.trim() || !profile.subject.trim()}
                    onClick={() => void provisionProfile()}
                  >
                    Provision profile
                  </Button>
                </Box>
              </Stack>
            </Paper>

            <Paper variant="outlined" sx={{ p: 2, borderRadius: 2, bgcolor: "#fbfdfb" }} component="section" aria-label="User role assignment">
              <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 0.5 }}>Assign / Revoke Role</Typography>
              <Typography variant="caption" color="text.secondary" sx={{ display: "block", mb: 1.5 }}>
                Grant or revoke tenant RBAC roles for an existing user profile.
              </Typography>
              <Stack spacing={1.5}>
                <FormControl size="small" fullWidth>
                  <InputLabel id="access-user-select">Select user</InputLabel>
                  <Select
                    labelId="access-user-select"
                    label="Select user"
                    inputProps={{ "aria-label": "Select user for role assignment" }}
                    value={roleBindUserId}
                    onChange={(e) => setRoleBindUserId(String(e.target.value))}
                  >
                    <MenuItem value="">Select user</MenuItem>
                    {userRows.map((u) => {
                      const id = String(u.id ?? u.user_id ?? "");
                      return <MenuItem key={id} value={id}>{String(u.username ?? id)} ({id.slice(0, 8)}...)</MenuItem>;
                    })}
                  </Select>
                </FormControl>
                <FormControl size="small" fullWidth>
                  <InputLabel id="access-role-select">Select role</InputLabel>
                  <Select
                    labelId="access-role-select"
                    label="Select role"
                    inputProps={{ "aria-label": "Select role for assignment" }}
                    value={roleBindRoleId}
                    onChange={(e) => setRoleBindRoleId(String(e.target.value))}
                  >
                    <MenuItem value="">Select role</MenuItem>
                    {roleRows.map((r) => {
                      const id = String(r.id ?? r.role_id ?? r.code ?? "");
                      return <MenuItem key={id} value={id}>{String(r.name ?? r.code ?? id)}</MenuItem>;
                    })}
                  </Select>
                </FormControl>
                <Stack direction="row" spacing={1}>
                  <Button type="button" variant="contained" size="small" disabled={!roleBindUserId || !roleBindRoleId} onClick={() => void bindRole("assign")}>
                    Assign role
                  </Button>
                  <Button type="button" variant="outlined" color="error" size="small" disabled={!roleBindUserId || !roleBindRoleId} onClick={() => void bindRole("revoke")}>
                    Revoke role
                  </Button>
                </Stack>
              </Stack>
            </Paper>
          </Box>

          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "1fr 1fr" }, gap: 2.5 }}>
            <Box>
              <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1 }}>Tenant Users ({userRows.length})</Typography>
              {users.data && !users.data.ok ? (
                <Alert severity="warning">User directory unavailable: {users.data.problem.code}</Alert>
              ) : userRows.length === 0 ? (
                <EmptyState title="No users returned" detail="Provision a tenant profile or verify identity.user.read permissions." />
              ) : (
                <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2, maxHeight: 260 }}>
                  <Table size="small" stickyHeader>
                    <TableHead>
                      <TableRow>
                        <TableCell>Username</TableCell>
                        <TableCell>Roles</TableCell>
                        <TableCell>Status</TableCell>
                      </TableRow>
                    </TableHead>
                    <TableBody>
                      {userRows.map((u, idx) => {
                        const userRoles = Array.isArray(u.roles) ? u.roles : [];
                        return (
                          <TableRow key={String(u.id ?? u.user_id ?? idx)} hover>
                            <TableCell sx={{ fontWeight: 650 }}>{String(u.username ?? u.id ?? "—")}</TableCell>
                            <TableCell>
                              <Stack direction="row" spacing={0.5} sx={{ flexWrap: "wrap", rowGap: 0.5 }}>
                                {userRoles.length > 0 ? userRoles.map((r) => <Chip key={String(r)} size="small" label={String(r)} variant="outlined" />) : <Typography variant="caption" color="text.secondary">—</Typography>}
                              </Stack>
                            </TableCell>
                            <TableCell>
                              <Chip size="small" label={u.active === false ? "Inactive" : "Active"} color={u.active === false ? "default" : "success"} />
                            </TableCell>
                          </TableRow>
                        );
                      })}
                    </TableBody>
                  </Table>
                </TableContainer>
              )}
            </Box>

            <Box>
              <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1 }}>Tenant Roles ({roleRows.length})</Typography>
              {roles.data && !roles.data.ok ? (
                <Alert severity="warning">Role catalog unavailable: {roles.data.problem.code}</Alert>
              ) : roleRows.length === 0 ? (
                <EmptyState title="No roles returned" detail="Role definitions are managed by the Authz Control Plane." />
              ) : (
                <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2, maxHeight: 260 }}>
                  <Table size="small" stickyHeader>
                    <TableHead>
                      <TableRow>
                        <TableCell>Code</TableCell>
                        <TableCell>Name</TableCell>
                      </TableRow>
                    </TableHead>
                    <TableBody>
                      {roleRows.map((r, idx) => (
                        <TableRow key={String(r.id ?? r.code ?? idx)} hover>
                          <TableCell sx={{ fontFamily: "monospace", fontSize: "0.8rem" }}>{String(r.code ?? r.id ?? "—")}</TableCell>
                          <TableCell sx={{ fontWeight: 600 }}>{String(r.name ?? r.code ?? "—")}</TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </TableContainer>
              )}
            </Box>
          </Box>
        </Stack>
      </SectionCard>

      <SectionCard
        title="Access Policy Catalog"
        subtitle="Catalog mutations are owner-authorized; role and grant semantics remain enforced in Authz"
      >
        <Stack spacing={2}>
          {versions.isLoading ? <LoadingPanel label="Loading catalog versions..." /> : null}
          {versions.data && !versions.data.ok ? (
            <Alert severity="error" role="alert">Access API unavailable: {versions.data.problem.code}</Alert>
          ) : null}

          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "300px 1fr" }, gap: 2.5, alignItems: "start" }}>
            <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#fbfdfb" }}>
              <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1 }}>Catalog Versions ({versionRows.length})</Typography>
              {versionRows.length === 0 ? (
                <Typography variant="body2" color="text.secondary" sx={{ py: 2, textAlign: "center" }}>
                  No catalog versions yet. Create a draft on the right.
                </Typography>
              ) : (
                <Stack spacing={1}>
                  {versionRows.map((item, i) => {
                    const id = String(item.id ?? i);
                    const active = id === selectedId;
                    return (
                      <Paper
                        key={id}
                        variant="outlined"
                        onClick={() => loadSelected(id)}
                        sx={{
                          p: 1.25,
                          cursor: "pointer",
                          borderRadius: 1.5,
                          borderColor: active ? "primary.main" : "#e5eae6",
                          bgcolor: active ? "#eff9f3" : "#ffffff",
                        }}
                      >
                        <Stack direction="row" justifyContent="space-between" alignItems="center">
                          <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>v{String(item.version_num ?? "?")}</Typography>
                          <Chip size="small" label={String(item.state ?? "UNKNOWN")} color={stateColor(String(item.state ?? ""))} />
                        </Stack>
                        <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace", display: "block", mt: 0.25 }}>
                          {id.slice(0, 18)}
                        </Typography>
                      </Paper>
                    );
                  })}
                </Stack>
              )}
            </Paper>

            <Stack spacing={1.5}>
              <Paper variant="outlined" sx={{ p: 1.5, borderRadius: 2, bgcolor: "#f7faf8" }}>
                <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1 }}>
                  Project-Scoped Policy Grant Builder
                </Typography>
                <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(3, 1fr)" }, gap: 1 }}>
                  <FormControl size="small">
                    <InputLabel id="grant-project-select">Project Scope</InputLabel>
                    <Select
                      labelId="grant-project-select"
                      label="Project Scope"
                      value={selectedProjectId}
                      onChange={(e) => {
                        const pid = String(e.target.value);
                        setSelectedProjectId(pid);
                        setPolicy((prev) => ({ ...prev, project_id: pid }));
                      }}
                    >
                      <MenuItem value="">All projects (Tenant-wide)</MenuItem>
                      {projectRows.map((p) => {
                        const id = String(p.id ?? "");
                        return <MenuItem key={id} value={id}>{String(p.name ?? p.project_key ?? id)}</MenuItem>;
                      })}
                    </Select>
                  </FormControl>
                  <FormControl size="small">
                    <InputLabel id="grant-role-select">Role</InputLabel>
                    <Select
                      labelId="grant-role-select"
                      label="Role"
                      value={grantBuilder.role}
                      onChange={(e) => setGrantBuilder({ ...grantBuilder, role: String(e.target.value) })}
                    >
                      <MenuItem value="">Select role...</MenuItem>
                      {roleRows.map((r) => {
                        const name = String(r.name ?? r.id ?? "");
                        return <MenuItem key={name} value={name}>{name}</MenuItem>;
                      })}
                    </Select>
                  </FormControl>
                  <FormControl size="small">
                    <InputLabel id="grant-effect-select">Effect</InputLabel>
                    <Select
                      labelId="grant-effect-select"
                      label="Effect"
                      value={grantBuilder.effect}
                      onChange={(e) => setGrantBuilder({ ...grantBuilder, effect: String(e.target.value) })}
                    >
                      <MenuItem value="ALLOW">ALLOW</MenuItem>
                      <MenuItem value="DENY">DENY</MenuItem>
                    </Select>
                  </FormControl>
                  <TextField
                    size="small"
                    label="Owner Service"
                    value={grantBuilder.owner_id}
                    onChange={(e) => setGrantBuilder({ ...grantBuilder, owner_id: e.target.value })}
                  />
                  <TextField
                    size="small"
                    label="Resource Type"
                    value={grantBuilder.resource_type}
                    onChange={(e) => setGrantBuilder({ ...grantBuilder, resource_type: e.target.value })}
                  />
                  <TextField
                    size="small"
                    label="Action"
                    value={grantBuilder.action}
                    onChange={(e) => setGrantBuilder({ ...grantBuilder, action: e.target.value })}
                  />
                </Box>
                <Button type="button" size="small" variant="outlined" sx={{ mt: 1 }} onClick={appendProjectGrant}>
                  + Add Project-Scoped Grant to Snapshot
                </Button>
              </Paper>

              <TextField
                label="Catalog Snapshot JSON"
                multiline
                minRows={8}
                fullWidth
                size="small"
                inputProps={{ "aria-label": "Catalog snapshot JSON", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                value={snapshotJson}
                onChange={(e) => setSnapshotJson(e.target.value)}
              />
              <TextField
                label="Change Reason"
                placeholder="Describe why this policy catalog is being drafted or published"
                size="small"
                fullWidth
                inputProps={{ "aria-label": "Access change reason" }}
                value={reason}
                onChange={(e) => setReason(e.target.value)}
              />
              <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
                <Button type="button" variant="contained" size="small" disabled={!reason.trim()} onClick={() => void createDraft()}>
                  Create draft
                </Button>
                <Button type="button" variant="outlined" size="small" disabled={!selected || selected.state !== "DRAFT" || !reason.trim()} onClick={() => void saveDraft()}>
                  Save draft
                </Button>
                <Button type="button" variant="outlined" size="small" disabled={!selected || selected.state !== "DRAFT"} onClick={() => void validate()}>
                  Validate draft
                </Button>
                <Button type="button" variant="contained" color="success" size="small" disabled={!selected || selected.state !== "VALIDATED" || !reason.trim()} onClick={() => void publish()}>
                  Publish catalog
                </Button>
              </Stack>
            </Stack>
          </Box>

          <Divider />

          <Stack spacing={1}>
            {entries.data && !entries.data.ok ? <Alert severity="warning">Owner catalog entries unavailable: {entries.data.problem.code}</Alert> : null}
            {audit.data && !audit.data.ok ? <Alert severity="warning">Access audit unavailable: {audit.data.problem.code}</Alert> : null}
            <Accordion variant="outlined" disableGutters sx={{ borderRadius: 2, "&:before": { display: "none" } }}>
              <AccordionSummary>
                <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>Owner Capability Entries ({entryRows.length})</Typography>
              </AccordionSummary>
              <AccordionDetails>
                <Box component="pre" sx={{ m: 0, p: 1.5, bgcolor: "#f7faf8", borderRadius: 1.5, fontSize: 12, overflow: "auto", maxHeight: 260 }}>
                  {JSON.stringify(entries.data?.ok ? entries.data.data : [], null, 2)}
                </Box>
              </AccordionDetails>
            </Accordion>
            <Accordion variant="outlined" disableGutters sx={{ borderRadius: 2, "&:before": { display: "none" } }}>
              <AccordionSummary>
                <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>Access Audit History ({auditRows.length})</Typography>
              </AccordionSummary>
              <AccordionDetails>
                <Box component="pre" sx={{ m: 0, p: 1.5, bgcolor: "#f7faf8", borderRadius: 1.5, fontSize: 12, overflow: "auto", maxHeight: 260 }}>
                  {JSON.stringify(audit.data?.ok ? audit.data.data : [], null, 2)}
                </Box>
              </AccordionDetails>
            </Accordion>
          </Stack>
        </Stack>
      </SectionCard>

      <SectionCard
        title="Assignment Policies · Human Runtime"
        subtitle="Route user tasks to direct assignees or candidate queues with SLA and escalation rules"
        action={<Button type="button" size="small" variant="outlined" onClick={resetPolicy}>New policy</Button>}
      >
        <Stack spacing={2} component="section" aria-label="Assignment policy management">
          {policies.data && !policies.data.ok ? (
            <Alert severity="error" role="alert">Assignment policies unavailable: {policies.data.problem.code}</Alert>
          ) : null}

          {policyRows.length > 0 ? (
            <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
              <Table size="small">
                <TableHead>
                  <TableRow>
                    <TableCell>Policy Ref</TableCell>
                    <TableCell>Project</TableCell>
                    <TableCell>Workflow</TableCell>
                    <TableCell>Node ID</TableCell>
                    <TableCell>Target</TableCell>
                    <TableCell>SLA (ms)</TableCell>
                    <TableCell align="right">Action</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {policyRows.map((item, idx) => (
                    <TableRow key={String(item.policy_ref ?? idx)} hover>
                      <TableCell sx={{ fontWeight: 700 }}>{String(item.policy_ref ?? "—")}</TableCell>
                      <TableCell sx={{ fontFamily: "monospace", fontSize: "0.75rem" }}>
                        {item.project_id ? String(item.project_id).slice(0, 12) : "Tenant"}
                      </TableCell>
                      <TableCell sx={{ fontFamily: "monospace", fontSize: "0.8rem" }}>{String(item.workflow_type ?? "")}@{String(item.workflow_version ?? "")}</TableCell>
                      <TableCell>{String(item.node_id ?? "—")}</TableCell>
                      <TableCell>
                        <Chip size="small" variant="outlined" label={item.assignee_id ? `User: ${String(item.assignee_id)}` : `Queue: ${String(item.candidate_group ?? "—")}`} />
                      </TableCell>
                      <TableCell>{String(item.sla_duration_ms ?? 0)}</TableCell>
                      <TableCell align="right">
                        <Button size="small" variant="text" onClick={() => editPolicy(item)}>Edit v{String(item.version ?? 0)}</Button>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          ) : null}

          <Paper variant="outlined" sx={{ p: 2, borderRadius: 2, bgcolor: "#fbfdfb" }}>
            <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1.5 }}>
              {policy.expected_version > 0 ? `Editing ${policy.policy_ref} (v${policy.expected_version})` : "Create / Upsert Assignment Policy"}
            </Typography>
            <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(2, 1fr)", lg: "repeat(4, 1fr)" }, gap: 1.5 }}>
              <TextField
                size="small"
                label="Policy Ref"
                inputProps={{ "aria-label": "Policy reference" }}
                disabled={policy.expected_version > 0}
                value={policy.policy_ref}
                onChange={(e) => setPolicy({ ...policy, policy_ref: e.target.value })}
              />
              <FormControl size="small">
                <InputLabel id="policy-project-select">Project Scope</InputLabel>
                <Select
                  labelId="policy-project-select"
                  label="Project Scope"
                  value={policy.project_id}
                  onChange={(e) => setPolicy({ ...policy, project_id: String(e.target.value) })}
                >
                  <MenuItem value="">Tenant-wide</MenuItem>
                  {projectRows.map((p) => {
                    const id = String(p.id ?? "");
                    return <MenuItem key={id} value={id}>{String(p.name ?? p.project_key ?? id)}</MenuItem>;
                  })}
                </Select>
              </FormControl>
              {processRows.length > 0 ? (
                <FormControl size="small" disabled={policy.expected_version > 0}>
                  <InputLabel id="policy-wf-select">Process Model</InputLabel>
                  <Select
                    labelId="policy-wf-select"
                    label="Process Model"
                    inputProps={{ "aria-label": "Workflow type selector" }}
                    value={processRows.some((p) => String(p.model_key ?? p.key ?? p.id) === policy.workflow_type) ? policy.workflow_type : ""}
                    onChange={(e) => setPolicy({ ...policy, workflow_type: String(e.target.value) })}
                  >
                    <MenuItem value="">Custom...</MenuItem>
                    {processRows.map((p) => {
                      const key = String(p.model_key ?? p.key ?? p.id ?? "");
                      return <MenuItem key={key} value={key}>{String(p.name ?? key)}</MenuItem>;
                    })}
                  </Select>
                </FormControl>
              ) : null}
              <TextField
                size="small"
                label="Workflow Type"
                inputProps={{ "aria-label": "Workflow type" }}
                disabled={policy.expected_version > 0}
                value={policy.workflow_type}
                onChange={(e) => setPolicy({ ...policy, workflow_type: e.target.value })}
              />
              <TextField
                size="small"
                label="Workflow Version"
                inputProps={{ "aria-label": "Workflow version" }}
                disabled={policy.expected_version > 0}
                value={policy.workflow_version}
                onChange={(e) => setPolicy({ ...policy, workflow_version: e.target.value })}
              />
              <TextField
                size="small"
                label="Node ID"
                inputProps={{ "aria-label": "Node ID" }}
                disabled={policy.expected_version > 0}
                value={policy.node_id}
                onChange={(e) => setPolicy({ ...policy, node_id: e.target.value })}
              />
              <FormControl size="small">
                <InputLabel id="policy-assignee-select">Direct Assignee</InputLabel>
                <Select
                  labelId="policy-assignee-select"
                  label="Direct Assignee"
                  inputProps={{ "aria-label": "Assignee ID" }}
                  value={policy.assignee_id}
                  onChange={(e) => setPolicy({ ...policy, assignee_id: String(e.target.value), candidate_group: e.target.value ? "" : policy.candidate_group })}
                >
                  <MenuItem value="">No direct assignee</MenuItem>
                  {userRows.map((u) => {
                    const id = String(u.id ?? u.user_id ?? "");
                    return <MenuItem key={id} value={id}>{String(u.username ?? id)}</MenuItem>;
                  })}
                </Select>
              </FormControl>
              <FormControl size="small">
                <InputLabel id="policy-queue-select">Candidate Queue</InputLabel>
                <Select
                  labelId="policy-queue-select"
                  label="Candidate Queue"
                  inputProps={{ "aria-label": "Candidate group" }}
                  value={policy.candidate_group}
                  onChange={(e) => setPolicy({ ...policy, candidate_group: String(e.target.value), assignee_id: e.target.value ? "" : policy.assignee_id })}
                >
                  <MenuItem value="">No candidate group</MenuItem>
                  {queueRows.map((q) => {
                    const code = String(q.code ?? q.id ?? "");
                    return <MenuItem key={code} value={code}>{String(q.name ?? code)}</MenuItem>;
                  })}
                </Select>
              </FormControl>
              <TextField
                size="small"
                type="number"
                label="SLA Duration (ms)"
                inputProps={{ "aria-label": "SLA duration ms" }}
                value={policy.sla_duration_ms}
                onChange={(e) => setPolicy({ ...policy, sla_duration_ms: Number(e.target.value) || 0 })}
              />
              <TextField
                size="small"
                label="Escalation Policy Ref"
                inputProps={{ "aria-label": "Escalation policy ref" }}
                value={policy.escalation_policy_ref}
                onChange={(e) => setPolicy({ ...policy, escalation_policy_ref: e.target.value })}
              />
              <TextField
                size="small"
                label="Config Version"
                inputProps={{ "aria-label": "Config version" }}
                value={policy.config_version}
                onChange={(e) => setPolicy({ ...policy, config_version: e.target.value })}
              />
            </Box>
            <Stack direction="row" spacing={1} sx={{ mt: 2 }}>
              <Button type="button" variant="contained" size="small" onClick={() => void savePolicy()}>
                Save assignment policy
              </Button>
              <Button type="button" variant="outlined" size="small" onClick={resetPolicy}>
                Reset form
              </Button>
            </Stack>
          </Paper>
        </Stack>
      </SectionCard>
    </Stack>
  );
}
