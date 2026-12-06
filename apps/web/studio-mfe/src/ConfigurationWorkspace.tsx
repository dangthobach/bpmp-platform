import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import useSWR from "swr";
import type { PlatformServices } from "@ods/mfe-contract";
import {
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

const owners = [
  "ENGINE",
  "API_GATEWAY",
  "HUMAN_RUNTIME",
  "PROJECTION",
  "GOVERNANCE",
  "CONFIGURATION_SERVICE",
  "COCKPIT_GATEWAY",
  "AUTHZ_CONTROL_PLANE",
  "NOTIFICATION",
] as const;

const scopeTypes = [
  "PLATFORM",
  "ENVIRONMENT",
  "TENANT",
  "PROJECT",
  "WORKFLOW_TYPE",
  "WORKFLOW_VERSION",
  "APPROVED_INSTANCE_OVERRIDE",
] as const;

type ConfigInput = {
  name: string;
  owner: string;
  scopeType: string;
  scopeReference: string;
  schemaVersion: string;
  policyVersion: string;
  reason: string;
  values: string;
};

const initial: ConfigInput = {
  name: "",
  owner: "ENGINE",
  scopeType: "TENANT",
  scopeReference: "",
  schemaVersion: "1",
  policyVersion: "",
  reason: "",
  values: "{}",
};

function versionStatusColor(status: string): "success" | "warning" | "default" {
  if (status === "PUBLISHED" || status === "ACTIVE") return "success";
  if (status === "DRAFT") return "warning";
  return "default";
}

export function ConfigurationWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [profileId, setProfileId] = useState("");
  const [search, setSearch] = useState("");
  const [ownerFilter, setOwnerFilter] = useState("ALL");
  const [versionId, setVersionId] = useState("");
  const [fromVersion, setFromVersion] = useState("");
  const [toVersion, setToVersion] = useState("");
  const [form, setForm] = useState<ConfigInput>(() => ({
    ...initial,
    scopeReference: platform.session?.tenantId ?? "",
  }));
  const [notice, setNotice] = useState("");
  const [failure, setFailure] = useState("");
  const [formDirty, setFormDirty] = useState(false);

  useEffect(() => {
    if (form.scopeType === "PROJECT" && platform.activeProjectId) {
      setForm((prev) => ({ ...prev, scopeReference: platform.activeProjectId ?? prev.scopeReference }));
    }
  }, [form.scopeType, platform.activeProjectId]);

  useEffect(() => {
    if (!profileId && !formDirty && form.scopeType === "TENANT" && !form.scopeReference && platform.session?.tenantId) {
      setForm((current) => ({ ...current, scopeReference: platform.session?.tenantId ?? "" }));
    }
  }, [profileId, formDirty, form.scopeType, form.scopeReference, platform.session?.tenantId]);

  const retries = useRef(new Map<string, { fingerprint: string; key: string }>());
  const profiles = useSWR(["studio-config-profiles"], async () => send(platform.callApi, "GET", "/v1/configuration/profiles?page_size=50"));
  const detail = useSWR(profileId ? ["studio-config-profile", profileId] : null, async () => send(platform.callApi, "GET", `/v1/configuration/profiles/${encodeURIComponent(profileId)}`));
  const diff = useSWR(
    profileId && fromVersion && toVersion ? ["studio-config-diff", profileId, fromVersion, toVersion] : null,
    async () => send(platform.callApi, "GET", `/v1/configuration/profiles/${encodeURIComponent(profileId)}/diff?from_version=${encodeURIComponent(fromVersion)}&to_version=${encodeURIComponent(toVersion)}`),
  );

  const profileRows = useMemo(() => (profiles.data?.ok ? rows(profiles.data.data, "profiles") : []), [profiles.data]);
  const filteredProfiles = useMemo(() => {
    const q = search.trim().toLowerCase();
    return profileRows.filter((item) => {
      if (ownerFilter !== "ALL" && String(item.owner ?? "") !== ownerFilter) return false;
      if (!q) return true;
      return String(item.name ?? item.id ?? "").toLowerCase().includes(q) || String(item.owner ?? "").toLowerCase().includes(q);
    });
  }, [profileRows, search, ownerFilter]);

  const profile = detail.data?.ok && isRecord(detail.data.data) && isRecord(detail.data.data.profile) ? detail.data.data.profile : {};
  const profileVersions = detail.data?.ok && isRecord(detail.data.data) ? rows(detail.data.data, "versions") : [];
  const aggregateVersion = Number(profile.aggregate_version ?? 0);

  useEffect(() => {
    if (form.scopeType === "PROJECT" && platform.activeProjectId) {
      setForm((prev) => ({ ...prev, scopeReference: platform.activeProjectId ?? prev.scopeReference }));
    }
  }, [form.scopeType, platform.activeProjectId]);

  useEffect(() => {
    if (!profileId || formDirty || !detail.data?.ok || !isRecord(detail.data.data) || !isRecord(detail.data.data.profile)) return;
    const loadedProfile = detail.data.data.profile;
    const latestVersion = rows(detail.data.data, "versions").at(-1);
    const scope = isRecord(loadedProfile.scope) ? loadedProfile.scope : {};
    setForm((current) => ({
      ...current,
      name: typeof loadedProfile.name === "string" ? loadedProfile.name : current.name,
      owner: typeof loadedProfile.owner === "string" ? loadedProfile.owner : current.owner,
      scopeType: typeof scope.type === "string" ? scope.type : current.scopeType,
      scopeReference: typeof scope.reference === "string" ? scope.reference : current.scopeReference,
      schemaVersion: latestVersion && typeof latestVersion.schema_version === "number" ? String(latestVersion.schema_version) : current.schemaVersion,
      policyVersion: latestVersion && typeof latestVersion.policy_version === "string" ? latestVersion.policy_version : current.policyVersion,
      values: latestVersion && isRecord(latestVersion.values) ? JSON.stringify(latestVersion.values, null, 2) : current.values,
    }));
  }, [profileId, detail.data, formDirty]);

  async function command(path: string, body: unknown) {
    const fingerprint = JSON.stringify({ method: "POST", path, body });
    const previous = retries.current.get(path);
    const key = previous?.fingerprint === fingerprint ? previous.key : commandKey();
    retries.current.set(path, { fingerprint, key });
    const result = await send<Record<string, unknown>>(platform.callApi, "POST", path, body, key);
    if (result.ok || (!result.ok && result.problem.status === 409)) retries.current.delete(path);
    return result;
  }

  async function mutate(path: string, body: unknown, label: string): Promise<void> {
    setNotice(""); setFailure("");
    const result = await command(path, body);
    if (!result.ok) {
      setFailure(`${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}, request ${result.requestId}). ${result.problem.status === 409 ? "Refresh and review the latest aggregate version." : "Reconcile current profile state before retrying."}`);
      if (result.problem.status === 409) { retries.current.delete(path); await Promise.all([detail.mutate(), profiles.mutate()]); }
      return;
    }
    retries.current.delete(path);
    setNotice(`${label} succeeded (${result.requestId}).`);
    await Promise.all([detail.mutate(), profiles.mutate()]);
  }

  async function values(): Promise<Record<string, unknown> | undefined> {
    try {
      const parsed: unknown = JSON.parse(form.values);
      if (!isRecord(parsed)) throw new Error("Values must be a JSON object.");
      return parsed;
    } catch (error) {
      setFailure(error instanceof Error ? error.message : "Values JSON is invalid.");
      return undefined;
    }
  }

  async function create(): Promise<void> {
    const parsed = await values();
    if (!parsed || !form.name.trim() || !form.reason.trim() || !form.scopeReference.trim() || !form.policyVersion.trim() || !Number.isSafeInteger(Number(form.schemaVersion))) return;
    const result = await command("/v1/configuration/profiles", {
      name: form.name.trim(),
      owner: form.owner,
      scope: { type: form.scopeType, reference: form.scopeReference.trim() },
      schema_version: Number(form.schemaVersion),
      policy_version: form.policyVersion.trim(),
      reason: form.reason.trim(),
      values: parsed,
    });
    if (!result.ok) { setFailure(`${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}).`); return; }
    const newId = typeof result.data.id === "string" ? result.data.id : "";
    if (newId) setProfileId(newId);
    setNotice(`Configuration profile created (${result.requestId}).`);
    await profiles.mutate();
  }

  async function addDraft(): Promise<void> {
    const parsed = await values();
    if (!parsed || !profileId || !form.reason.trim() || !form.policyVersion.trim() || !Number.isSafeInteger(aggregateVersion) || aggregateVersion < 1) return;
    const result = await command(`/v1/configuration/profiles/${encodeURIComponent(profileId)}/versions`, {
      expected_version: aggregateVersion,
      schema_version: Number(form.schemaVersion),
      policy_version: form.policyVersion.trim(),
      reason: form.reason.trim(),
      values: parsed,
    });
    if (!result.ok) {
      setFailure(`${result.problem.title} (${result.problem.code}, HTTP ${result.problem.status}).`);
      if (result.problem.status === 409) await detail.mutate();
      return;
    }
    setNotice(`Configuration draft created (${result.requestId}).`);
    await Promise.all([detail.mutate(), profiles.mutate()]);
  }

  async function transition(action: "publish" | "rollback" | "restore"): Promise<void> {
    if (!versionId || !profileId || !form.reason.trim()) return;
    const body: Record<string, unknown> = { expected_version: aggregateVersion, reason: form.reason.trim() };
    if (action !== "publish") body.policy_version = form.policyVersion.trim();
    await mutate(`/v1/configuration/profiles/${encodeURIComponent(profileId)}/versions/${encodeURIComponent(versionId)}/${action}`, body, `Configuration ${action}`);
  }

  async function retire(): Promise<void> {
    if (profileId && form.reason.trim()) {
      await mutate(`/v1/configuration/profiles/${encodeURIComponent(profileId)}/retire`, {
        expected_version: aggregateVersion,
        reason: form.reason.trim(),
      }, "Configuration retire");
    }
  }

  function update(field: keyof ConfigInput, value: string): void {
    setFormDirty(true);
    setForm((current) => ({ ...current, [field]: value }));
  }

  function startNewProfile(): void {
    setProfileId("");
    setVersionId("");
    setFromVersion("");
    setToVersion("");
    setFormDirty(false);
    setForm({ ...initial, scopeReference: platform.session?.tenantId ?? "" });
  }

  return (
    <Stack spacing={2.5}>
      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(3, 1fr)" }, gap: 2 }}>
        <KpiCard label="Configuration Profiles" value={profileRows.length} hint="Owned by Configuration Service" />
        <KpiCard label="Selected Aggregate" value={profileId ? `v${aggregateVersion}` : "—"} hint={profileId ? String(profile.owner ?? "") : "No profile selected"} />
        <KpiCard label="Profile Versions" value={profileVersions.length} hint="Immutable & draft revisions" tone={profileVersions.length > 0 ? "success" : "default"} />
      </Box>

      {failure ? <Alert severity="error" role="alert" onClose={() => setFailure("")}>{failure}</Alert> : null}
      {notice ? <Alert severity="success" role="status" onClose={() => setNotice("")}>{notice}</Alert> : null}
      {profiles.data && !profiles.data.ok ? (
        <Alert severity="error" role="alert">Configuration API unavailable: {profiles.data.problem.code}</Alert>
      ) : null}

      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "360px 1fr" }, gap: 2.5, alignItems: "start" }}>
        <SectionCard
          title={`Profiles (${filteredProfiles.length})`}
          subtitle="Filter by owner or name"
          action={<Button variant="contained" size="small" onClick={startNewProfile}>New Profile</Button>}
        >
          <Stack spacing={1.5}>
            <TextField
              size="small"
              fullWidth
              placeholder="Search profiles..."
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            <FormControl size="small" fullWidth>
              <InputLabel id="config-owner-filter">Owner</InputLabel>
              <Select
                labelId="config-owner-filter"
                label="Owner"
                value={ownerFilter}
                onChange={(e) => setOwnerFilter(String(e.target.value))}
              >
                <MenuItem value="ALL">All owners</MenuItem>
                {owners.map((v) => <MenuItem key={v} value={v}>{v}</MenuItem>)}
              </Select>
            </FormControl>

            {profiles.isLoading ? <LoadingPanel label="Loading configuration profiles..." /> : null}
            {!profiles.isLoading && filteredProfiles.length === 0 ? (
              <EmptyState title="No configuration profiles" detail="Create a new profile using the editor on the right." />
            ) : (
              <Stack spacing={1}>
                {filteredProfiles.map((item, index) => {
                  const id = String(item.id ?? index);
                  const active = id === profileId;
                  return (
                    <Paper
                      key={id}
                      variant="outlined"
                      onClick={() => { setFormDirty(false); setProfileId(id); setVersionId(""); setFromVersion(""); setToVersion(""); }}
                      sx={{
                        p: 1.5,
                        cursor: "pointer",
                        borderRadius: 2,
                        borderColor: active ? "primary.main" : "#e5eae6",
                        bgcolor: active ? "#f1f9f4" : "#ffffff",
                        "&:hover": { borderColor: "#89c9a6", bgcolor: active ? "#edf7f1" : "#fafcfa" },
                      }}
                    >
                      <Stack direction="row" justifyContent="space-between" alignItems="center" spacing={1}>
                        <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>{String(item.name ?? id)}</Typography>
                        <Chip size="small" label={`v${String(item.aggregate_version ?? 0)}`} variant="outlined" />
                      </Stack>
                      <Stack direction="row" spacing={0.75} sx={{ mt: 0.75, flexWrap: "wrap" }}>
                        {item.owner ? <Chip size="small" label={String(item.owner)} sx={{ fontSize: "0.7rem" }} /> : null}
                        {item.status ? <Chip size="small" label={String(item.status)} color={versionStatusColor(String(item.status))} /> : null}
                      </Stack>
                    </Paper>
                  );
                })}
              </Stack>
            )}
          </Stack>
        </SectionCard>

        <Stack spacing={2.5}>
          <SectionCard
            title={profileId ? `Profile Editor · ${String(profile.name ?? profileId)}` : "Create Configuration Profile"}
            subtitle="Version transitions use aggregate-version checks. Values must conform to the owner policy schema."
          >
            <Stack spacing={2}>
              <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(2, 1fr)" }, gap: 1.5 }}>
                <TextField
                  size="small"
                  label="Profile Name"
                  placeholder="e.g. gateway-runtime-e2e"
                  inputProps={{ "aria-label": "Profile name" }}
                  value={form.name}
                  onChange={(e) => update("name", e.target.value)}
                />
                <FormControl size="small">
                  <InputLabel id="config-owner-label">Owner</InputLabel>
                  <Select
                    labelId="config-owner-label"
                    label="Owner"
                    inputProps={{ "aria-label": "Owner" }}
                    value={form.owner}
                    onChange={(e) => update("owner", String(e.target.value))}
                  >
                    {owners.map((v) => <MenuItem key={v} value={v}>{v}</MenuItem>)}
                  </Select>
                </FormControl>
                <FormControl size="small">
                  <InputLabel id="config-scope-label">Scope Type</InputLabel>
                  <Select
                    labelId="config-scope-label"
                    label="Scope Type"
                    inputProps={{ "aria-label": "Scope type" }}
                    value={form.scopeType}
                    onChange={(e) => update("scopeType", String(e.target.value))}
                  >
                    {scopeTypes.map((v) => <MenuItem key={v} value={v}>{v}</MenuItem>)}
                  </Select>
                </FormControl>
                <TextField
                  size="small"
                  label="Scope Reference"
                  placeholder="Tenant UUID or scope key"
                  inputProps={{ "aria-label": "Scope reference" }}
                  value={form.scopeReference}
                  onChange={(e) => update("scopeReference", e.target.value)}
                />
                <TextField
                  size="small"
                  label="Policy Version"
                  placeholder="e.g. v1.0.0"
                  inputProps={{ "aria-label": "Policy version" }}
                  value={form.policyVersion}
                  onChange={(e) => update("policyVersion", e.target.value)}
                />
                <TextField
                  size="small"
                  type="number"
                  label="Schema Version"
                  inputProps={{ "aria-label": "Schema version", min: 1 }}
                  value={form.schemaVersion}
                  onChange={(e) => update("schemaVersion", e.target.value)}
                />
              </Box>

              <TextField
                size="small"
                label="Configuration Values (JSON)"
                multiline
                minRows={8}
                fullWidth
                inputProps={{ "aria-label": "Configuration values JSON", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
                value={form.values}
                onChange={(e) => update("values", e.target.value)}
              />

              <TextField
                size="small"
                label="Change Reason"
                placeholder="Audit reason for creating or transitioning this profile"
                fullWidth
                inputProps={{ "aria-label": "Configuration reason" }}
                value={form.reason}
                onChange={(e) => update("reason", e.target.value)}
              />

              <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
                <Button
                  type="button"
                  variant="contained"
                  size="small"
                  disabled={!form.name.trim() || !form.reason.trim() || !form.policyVersion.trim()}
                  onClick={() => void create()}
                >
                  Create profile
                </Button>
                <Button
                  type="button"
                  variant="outlined"
                  size="small"
                  disabled={!profileId || !aggregateVersion || !form.reason.trim() || !form.policyVersion.trim()}
                  onClick={() => void addDraft()}
                >
                  Add draft version
                </Button>
              </Stack>
            </Stack>
          </SectionCard>

          {profileId ? (
            <SectionCard
              title={`Version History · Aggregate v${aggregateVersion}`}
              subtitle="Select a version to publish, rollback, restore, or compare diffs"
            >
              <Stack spacing={2}>
                {detail.isLoading ? <LoadingPanel label="Loading profile detail..." /> : null}
                {detail.data && !detail.data.ok ? <Alert severity="error">Profile detail failed: {detail.data.problem.code}</Alert> : null}

                {profileVersions.length > 0 ? (
                  <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
                    <Table size="small">
                      <TableHead>
                        <TableRow>
                          <TableCell>Version</TableCell>
                          <TableCell>Status</TableCell>
                          <TableCell>ID</TableCell>
                          <TableCell align="right">Select</TableCell>
                        </TableRow>
                      </TableHead>
                      <TableBody>
                        {profileVersions.map((v, i) => {
                          const id = String(v.id ?? i);
                          const isSelected = id === versionId;
                          return (
                            <TableRow key={id} selected={isSelected} hover>
                              <TableCell sx={{ fontWeight: 700 }}>{String(v.config_version ?? v.ordinal ?? "—")}</TableCell>
                              <TableCell><Chip size="small" label={String(v.status ?? "UNKNOWN")} color={versionStatusColor(String(v.status ?? ""))} /></TableCell>
                              <TableCell sx={{ fontFamily: "monospace", fontSize: "0.78rem" }}>{id}</TableCell>
                              <TableCell align="right">
                                <Button size="small" variant={isSelected ? "contained" : "outlined"} onClick={() => setVersionId(id)}>
                                  {isSelected ? "Selected" : "Select version"}
                                </Button>
                              </TableCell>
                            </TableRow>
                          );
                        })}
                      </TableBody>
                    </Table>
                  </TableContainer>
                ) : null}

                <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
                  <Button type="button" variant="contained" size="small" disabled={!versionId || !form.reason.trim()} onClick={() => void transition("publish")}>
                    Publish selected
                  </Button>
                  <Button type="button" variant="outlined" size="small" disabled={!versionId || !form.reason.trim() || !form.policyVersion.trim()} onClick={() => void transition("rollback")}>
                    Rollback to selected
                  </Button>
                  <Button type="button" variant="outlined" size="small" disabled={!versionId || !form.reason.trim() || !form.policyVersion.trim()} onClick={() => void transition("restore")}>
                    Restore selected
                  </Button>
                  <Button type="button" variant="outlined" color="error" size="small" disabled={!form.reason.trim() || !aggregateVersion} onClick={() => void retire()}>
                    Retire profile
                  </Button>
                </Stack>

                <Divider />

                <Box>
                  <Typography variant="subtitle2" sx={{ fontWeight: 700, mb: 1.25 }}>Compare Versions (Diff)</Typography>
                  <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5}>
                    <FormControl size="small" fullWidth>
                      <InputLabel id="diff-from-label">Diff from</InputLabel>
                      <Select labelId="diff-from-label" label="Diff from" inputProps={{ "aria-label": "Diff from version" }} value={fromVersion} onChange={(e) => setFromVersion(String(e.target.value))}>
                        <MenuItem value="">None</MenuItem>
                        {profileVersions.map((v) => <MenuItem key={String(v.id)} value={String(v.id)}>{String(v.config_version ?? v.ordinal)}</MenuItem>)}
                      </Select>
                    </FormControl>
                    <FormControl size="small" fullWidth>
                      <InputLabel id="diff-to-label">Diff to</InputLabel>
                      <Select labelId="diff-to-label" label="Diff to" inputProps={{ "aria-label": "Diff to version" }} value={toVersion} onChange={(e) => setToVersion(String(e.target.value))}>
                        <MenuItem value="">None</MenuItem>
                        {profileVersions.map((v) => <MenuItem key={String(v.id)} value={String(v.id)}>{String(v.config_version ?? v.ordinal)}</MenuItem>)}
                      </Select>
                    </FormControl>
                  </Stack>
                  {diff.data && !diff.data.ok ? <Alert severity="error" sx={{ mt: 1.5 }}>Diff failed: {diff.data.problem.code}</Alert> : null}
                  {diff.data?.ok ? (
                    <Box component="pre" sx={{ mt: 1.5, p: 1.5, bgcolor: "#f7faf8", borderRadius: 1.5, fontSize: 12, overflow: "auto", maxHeight: 280 }}>
                      {JSON.stringify(diff.data.data, null, 2)}
                    </Box>
                  ) : null}
                </Box>
              </Stack>
            </SectionCard>
          ) : null}
        </Stack>
      </Box>
    </Stack>
  );
}
