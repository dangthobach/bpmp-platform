import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, FormControl, InputLabel, MenuItem, Paper, Select, Stack, TextField, Typography } from "@ods/shared-ui";

interface TenantItem {
  id: string;
  code: string;
  name: string;
  is_active: boolean;
  version: number;
  created_at?: string;
}

interface OrgNodeItem {
  id: string;
  code: string;
  name: string;
  kind: string;
  parent_id?: string | null;
  path?: string;
  is_active?: boolean;
}

interface OrganizationItem {
  id: string;
  tenant_id?: string;
  root_node_id?: string;
  version?: number;
  name?: string;
  code?: string;
  nodes?: OrgNodeItem[];
}

export function TenantOrgWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [tenants, setTenants] = useState<TenantItem[]>([]);
  const [orgs, setOrgs] = useState<OrganizationItem[]>([]);
  const [selectedOrg, setSelectedOrg] = useState<OrganizationItem | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  const [tenantCode, setTenantCode] = useState("");
  const [tenantName, setTenantName] = useState("");

  const [orgRootCode, setOrgRootCode] = useState("");
  const [orgRootName, setOrgRootName] = useState("");
  const [nodeParentId, setNodeParentId] = useState("");
  const [nodeCode, setNodeCode] = useState("");
  const [nodeName, setNodeName] = useState("");
  const [nodeKind, setNodeKind] = useState<"SUBSIDIARY" | "BRANCH" | "DEPARTMENT">("BRANCH");

  const loadAll = useCallback(async () => {
    setError("");
    const [tenantRes, orgRes] = await Promise.all([
      platform.callApi<TenantItem[] | { tenants?: TenantItem[] }>({ method: "GET", path: "/v1/admin/tenants?limit=50" }),
      platform.callApi<OrganizationItem[] | { organizations?: OrganizationItem[] }>({ method: "GET", path: "/v1/organizations" }),
    ]);
    const errors: string[] = [];
    if (tenantRes.ok) {
      const list = Array.isArray(tenantRes.data) ? tenantRes.data : (tenantRes.data.tenants ?? []);
      setTenants(list);
    } else {
      errors.push(`Tenants: ${tenantRes.problem.detail || tenantRes.problem.title} (HTTP ${tenantRes.problem.status})`);
    }
    if (orgRes.ok) {
      const list = Array.isArray(orgRes.data) ? orgRes.data : (orgRes.data.organizations ?? []);
      setOrgs(list);
    } else {
      errors.push(`Organizations: ${orgRes.problem.detail || orgRes.problem.title} (HTTP ${orgRes.problem.status})`);
    }
    if (errors.length > 0) setError(errors.join(" | "));
  }, [platform]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const createTenant = async () => {
    if (!tenantCode.trim() || !tenantName.trim()) return;
    setError("");
    setNotice("");
    const res = await platform.callApi<TenantItem>({
      method: "POST",
      path: "/v1/admin/tenants",
      body: { code: tenantCode.trim(), name: tenantName.trim() },
      idempotencyKey: crypto.randomUUID(),
    });
    if (!res.ok) {
      setError(`Create tenant failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setTenantCode("");
    setTenantName("");
    setNotice(`Tenant "${res.data.code}" created (${res.data.id}).`);
    await loadAll();
  };

  const toggleTenantStatus = async (tenant: TenantItem) => {
    setError("");
    setNotice("");
    const nextStatus = tenant.is_active ? "SUSPENDED" : "ACTIVE";
    const res = await platform.callApi<TenantItem>({
      method: "PUT",
      path: `/v1/admin/tenants/${encodeURIComponent(tenant.id)}/status`,
      body: { status: nextStatus, expected_version: tenant.version },
      idempotencyKey: crypto.randomUUID(),
    });
    if (!res.ok) {
      setError(`Update tenant status failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNotice(`Tenant "${tenant.code}" status updated to ${nextStatus}.`);
    await loadAll();
  };

  const loadOrgDetail = async (orgId: string) => {
    setError("");
    const res = await platform.callApi<OrganizationItem>({
      method: "GET",
      path: `/v1/organizations/${encodeURIComponent(orgId)}`,
    });
    if (!res.ok) {
      setError(`Load organization failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setSelectedOrg(res.data);
    setNodeParentId(res.data.root_node_id ?? res.data.nodes?.[0]?.id ?? "");
  };

  const createOrganization = async () => {
    if (!orgRootCode.trim() || !orgRootName.trim()) return;
    setError("");
    setNotice("");
    const res = await platform.callApi<OrganizationItem>({
      method: "POST",
      path: "/v1/organizations",
      body: { root_code: orgRootCode.trim(), root_name: orgRootName.trim() },
      idempotencyKey: crypto.randomUUID(),
    });
    if (!res.ok) {
      setError(`Create organization failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setOrgRootCode("");
    setOrgRootName("");
    setNotice(`Organization created (${res.data.id}).`);
    await loadAll();
    if (res.data.id) await loadOrgDetail(res.data.id);
  };

  const addOrgNode = async () => {
    if (!selectedOrg || !nodeParentId || !nodeCode.trim() || !nodeName.trim()) return;
    setError("");
    setNotice("");
    const res = await platform.callApi<OrgNodeItem>({
      method: "POST",
      path: `/v1/organizations/${encodeURIComponent(selectedOrg.id)}/nodes`,
      body: {
        parent_id: nodeParentId,
        code: nodeCode.trim(),
        name: nodeName.trim(),
        kind: nodeKind,
      },
      idempotencyKey: crypto.randomUUID(),
    });
    if (!res.ok) {
      setError(`Add org node failed: ${res.problem.detail || res.problem.title}`);
      return;
    }
    setNodeCode("");
    setNodeName("");
    setNotice(`Added ${nodeKind} "${res.data.code}" to organization.`);
    await loadOrgDetail(selectedOrg.id);
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Tenant / Organization error" detail={error} onRetry={() => void loadAll()} /> : null}
      {notice ? <Typography color="success.main" role="status">{notice}</Typography> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Stack direction="row" justifyContent="space-between" alignItems="center" sx={{ mb: 1.5 }}>
          <Typography variant="h6">Tenant Registry ({tenants.length})</Typography>
          {platform.session?.tenantId ? (
            <Chip size="small" color="success" variant="outlined" label={`Active tenant: ${platform.session.tenantCode ?? platform.session.tenantId}`} />
          ) : null}
        </Stack>
        <Stack direction="row" spacing={1.5} sx={{ mb: 2, flexWrap: "wrap" }}>
          <TextField size="small" label="Tenant Code" value={tenantCode} onChange={(e) => setTenantCode(e.target.value)} />
          <TextField size="small" label="Tenant Name" value={tenantName} onChange={(e) => setTenantName(e.target.value)} />
          <Button variant="contained" disabled={!tenantCode.trim() || !tenantName.trim()} onClick={() => void createTenant()}>
            Create Tenant
          </Button>
        </Stack>
        <Stack spacing={1}>
          {tenants.length === 0 ? (
            <Typography color="text.secondary">No tenants returned.</Typography>
          ) : tenants.map((t) => (
            <Box key={t.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center", gap: 1 }}>
              <Box>
                <Typography fontWeight={700}>{t.name} ({t.code})</Typography>
                <Typography variant="caption" color="text.secondary">{t.id} · v{t.version}</Typography>
              </Box>
              <Stack direction="row" spacing={1} alignItems="center">
                <Chip size="small" color={t.is_active ? "success" : "default"} label={t.is_active ? "ACTIVE" : "SUSPENDED"} />
                <Button size="small" variant="outlined" onClick={() => void toggleTenantStatus(t)}>
                  {t.is_active ? "Suspend" : "Activate"}
                </Button>
              </Stack>
            </Box>
          ))}
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Organizations & Branch Hierarchy ({orgs.length})</Typography>
        <Stack direction="row" spacing={1.5} sx={{ mb: 2, flexWrap: "wrap" }}>
          <TextField size="small" label="Root Code" value={orgRootCode} onChange={(e) => setOrgRootCode(e.target.value)} />
          <TextField size="small" label="Root Name" value={orgRootName} onChange={(e) => setOrgRootName(e.target.value)} />
          <Button variant="contained" disabled={!orgRootCode.trim() || !orgRootName.trim()} onClick={() => void createOrganization()}>
            Create Organization
          </Button>
        </Stack>
        <Stack direction="row" spacing={1} sx={{ mb: 2, flexWrap: "wrap" }}>
          {orgs.map((org) => (
            <Button key={org.id} size="small" variant={selectedOrg?.id === org.id ? "contained" : "outlined"} onClick={() => void loadOrgDetail(org.id)}>
              {org.name ?? org.code ?? org.id}
            </Button>
          ))}
        </Stack>

        {selectedOrg ? (
          <Box sx={{ p: 2, border: "1px solid #e2e7e3", borderRadius: 1.5 }}>
            <Typography fontWeight={700} sx={{ mb: 1 }}>Organization {selectedOrg.id}</Typography>
            <Stack direction="row" spacing={1} sx={{ mb: 2, flexWrap: "wrap", rowGap: 1 }} alignItems="center">
              <FormControl size="small" sx={{ minWidth: 200 }}>
                <InputLabel id="org-parent-node-label">Parent node</InputLabel>
                <Select labelId="org-parent-node-label" label="Parent node" inputProps={{ "aria-label": "Parent org node" }} value={nodeParentId} onChange={(e) => setNodeParentId(String(e.target.value))}>
                  <MenuItem value="">Select parent node</MenuItem>
                  {(selectedOrg.nodes ?? []).map((n) => (
                    <MenuItem key={n.id} value={n.id}>{n.kind}: {n.name} ({n.code})</MenuItem>
                  ))}
                </Select>
              </FormControl>
              <FormControl size="small" sx={{ minWidth: 150 }}>
                <InputLabel id="org-node-kind-label">Kind</InputLabel>
                <Select labelId="org-node-kind-label" label="Kind" inputProps={{ "aria-label": "Node kind" }} value={nodeKind} onChange={(e) => setNodeKind(String(e.target.value) as "SUBSIDIARY" | "BRANCH" | "DEPARTMENT")}>
                  <MenuItem value="SUBSIDIARY">SUBSIDIARY</MenuItem>
                  <MenuItem value="BRANCH">BRANCH</MenuItem>
                  <MenuItem value="DEPARTMENT">DEPARTMENT</MenuItem>
                </Select>
              </FormControl>
              <TextField size="small" label="Node Code" value={nodeCode} onChange={(e) => setNodeCode(e.target.value)} />
              <TextField size="small" label="Node Name" value={nodeName} onChange={(e) => setNodeName(e.target.value)} />
              <Button variant="contained" size="small" disabled={!nodeParentId || !nodeCode.trim() || !nodeName.trim()} onClick={() => void addOrgNode()}>
                Add Node
              </Button>
            </Stack>
            <Stack spacing={0.75}>
              {(selectedOrg.nodes ?? []).map((n) => (
                <Box key={n.id} sx={{ p: 1, bgcolor: "#f8faf8", borderRadius: 1, display: "flex", justifyContent: "space-between" }}>
                  <Typography variant="body2"><strong>{n.kind}</strong> · {n.name} ({n.code})</Typography>
                  <Typography variant="caption" color="text.secondary">{n.path ?? n.id}</Typography>
                </Box>
              ))}
            </Stack>
          </Box>
        ) : null}
      </Paper>
    </Stack>
  );
}
