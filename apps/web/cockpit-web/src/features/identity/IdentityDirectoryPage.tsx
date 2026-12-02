import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Building2,
  KeyRound,
  Plus,
  RefreshCw,
  Search,
  ShieldAlert,
  ShieldCheck,
  Sliders,
  Tag,
  Trash2,
  UserPlus,
  Users,
} from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { useApi } from "../../api/ApiContext";
import type { IdentityUser } from "../../api/types";
import { useAuth } from "../../auth/AuthContext";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { DataTable, type DataTableColumn } from "../../components/ui/DataTable";
import { BpmpLoader } from "../../components/ui/Loading";
import {
  Badge,
  Drawer,
  FormField,
  KpiCard,
  SectionCard,
  Tabs,
} from "../../components/ui/Primitives";
import { useToast } from "../../components/ui/Toast";
import { useRuntimeConfig } from "../../config/ConfigContext";
import { useDirectoryLabels } from "../../hooks/useDirectoryLabels";
import { navigate } from "../../routing/router";

type IdentityTab = "users" | "attributes" | "roles" | "organizations";
type DrawerTab = "attributes" | "profile" | "security";

interface AttrRow {
  id: string;
  key: string;
  valuesText: string;
}

export function IdentityDirectoryPage() {
  const api = useApi();
  const config = useRuntimeConfig();
  const { identity } = useAuth();
  const { currentTenant } = useDirectoryLabels();
  const queryClient = useQueryClient();
  const toast = useToast();

  const [activeTab, setActiveTab] = useState<IdentityTab>("users");
  const [cursors, setCursors] = useState<string[]>([""]);
  const [selectedUser, setSelectedUser] = useState<IdentityUser | null>(null);
  const [drawerTab, setDrawerTab] = useState<DrawerTab>("attributes");

  // Provision profile modal state
  const [provisionOpen, setProvisionOpen] = useState(false);
  const [provUsername, setProvUsername] = useState("");
  const [provIssuer, setProvIssuer] = useState("https://localhost:14443/realms/bpmp-e2e");
  const [provSubject, setProvSubject] = useState("");

  // Attribute definition modal state
  const [attrDefOpen, setAttrDefOpen] = useState(false);
  const [defKey, setDefKey] = useState("");
  const [defType, setDefType] = useState<"string" | "integer" | "boolean">("string");
  const [defMaxValues, setDefMaxValues] = useState("1");
  const [defNamespaces, setDefNamespaces] = useState("");
  const [defDescription, setDefDescription] = useState("");

  // Lookup by attribute state
  const [lookupKey, setLookupKey] = useState("");
  const [lookupValue, setLookupValue] = useState("");
  const [lookupMinInt, setLookupMinInt] = useState("");
  const [lookupMaxInt, setLookupMaxInt] = useState("");

  // Create Role / Permission modal state
  const [roleModalOpen, setRoleModalOpen] = useState(false);
  const [newRoleCode, setNewRoleCode] = useState("");
  const [newRoleName, setNewRoleName] = useState("");
  const [permModalOpen, setPermModalOpen] = useState(false);
  const [newPermCode, setNewPermCode] = useState("");
  const [newPermResource, setNewPermResource] = useState("");
  const [newPermAction, setNewPermAction] = useState("");
  const [newPermScope, setNewPermScope] = useState<"all" | "branch" | "own">("all");

  // Drawer form states
  const [attrRows, setAttrRows] = useState<AttrRow[]>([]);
  const [editUsername, setEditUsername] = useState("");
  const [editIssuer, setEditIssuer] = useState("https://localhost:14443/realms/bpmp-e2e");
  const [editSubject, setEditSubject] = useState("");
  const [editActive, setEditActive] = useState(true);
  const [revokeReason, setRevokeReason] = useState("");

  const cursor = cursors.at(-1) ?? "";

  useEffect(() => {
    setCursors([""]);
    setSelectedUser(null);
  }, [identity?.tenantId]);

  const users = useQuery({
    queryKey: ["identity-users", identity?.tenantId, cursor, config.defaultPageSize],
    queryFn: () => api.listIdentityUsers(cursor, config.defaultPageSize),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });

  const organizations = useQuery({
    queryKey: ["organizations", identity?.tenantId, "identity"],
    queryFn: () => api.listOrganizations(0, config.maxPageSize),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });

  const roles = useQuery({
    queryKey: ["authorization-roles", identity?.tenantId],
    queryFn: () => api.listAuthorizationRoles(),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });

  const attributeDefs = useQuery({
    queryKey: ["identity-attribute-defs", identity?.tenantId],
    queryFn: () => api.listAttributeDefinitions(),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });

  const selectedUserAttributes = useQuery({
    queryKey: ["identity-user-attributes", identity?.tenantId, selectedUser?.user_id],
    queryFn: () => api.getUserAttributes(selectedUser!.user_id),
    enabled: Boolean(identity && selectedUser),
    staleTime: 0,
  });

  useEffect(() => {
    if (!selectedUser) return;
    setEditUsername(selectedUser.username);
    setEditSubject(selectedUser.external_id || selectedUser.user_id);
    setEditActive(selectedUser.is_active);
    setRevokeReason("");
  }, [selectedUser]);

  useEffect(() => {
    if (!selectedUserAttributes.data) return;
    const entries = Object.entries(selectedUserAttributes.data.attributes);
    setAttrRows(
      entries.map(([key, values]) => ({
        id: crypto.randomUUID(),
        key,
        valuesText: values.join(", "),
      })),
    );
  }, [selectedUserAttributes.data]);

  const provisionMutation = useMutation({
    mutationFn: () =>
      api.provisionIdentityProfile({
        username: provUsername.trim(),
        issuer: provIssuer.trim(),
        subject: provSubject.trim(),
      }),
    onSuccess: async (created) => {
      toast.success("Identity profile provisioned", `User ${created.username} linked to tenant.`);
      setProvisionOpen(false);
      setProvUsername("");
      setProvSubject("");
      await queryClient.invalidateQueries({ queryKey: ["identity-users", identity?.tenantId] });
    },
    onError: (err) => toast.error("Provision failed", err instanceof Error ? err.message : "Request failed"),
  });

  const updateProfileMutation = useMutation({
    mutationFn: () =>
      api.updateIdentityProfile(selectedUser!.user_id, {
        username: editUsername.trim(),
        issuer: editIssuer.trim(),
        subject: editSubject.trim(),
        active: editActive,
        expected_version: selectedUser!.version,
      }),
    onSuccess: async (updated) => {
      toast.success("Profile updated", `Version advanced to v${updated.version}.`);
      setSelectedUser((prev) =>
        prev ? { ...prev, username: updated.username, is_active: updated.active, version: updated.version } : null,
      );
      await queryClient.invalidateQueries({ queryKey: ["identity-users", identity?.tenantId] });
    },
    onError: (err) => toast.error("Profile update failed", err instanceof Error ? err.message : "Request failed"),
  });

  const saveAttributesMutation = useMutation({
    mutationFn: () => {
      const attributes: Record<string, string[]> = {};
      for (const row of attrRows) {
        const key = row.key.trim();
        if (!key) continue;
        const vals = row.valuesText
          .split(",")
          .map((v) => v.trim())
          .filter(Boolean);
        if (vals.length > 0) attributes[key] = vals;
      }
      return api.replaceUserAttributes(
        selectedUser!.user_id,
        selectedUserAttributes.data?.attributes_version ?? 0,
        attributes,
      );
    },
    onSuccess: async (updated) => {
      toast.success("User attributes saved", `Attributes version v${updated.attributes_version} committed.`);
      await queryClient.invalidateQueries({
        queryKey: ["identity-user-attributes", identity?.tenantId, selectedUser?.user_id],
      });
    },
    onError: (err) => toast.error("Attribute save failed", err instanceof Error ? err.message : "Request failed"),
  });

  const revokeMutation = useMutation({
    mutationFn: () =>
      api.revokeUserAccess(selectedUser!.user_id, selectedUser!.version, revokeReason.trim() || "Emergency admin revoke"),
    onSuccess: async () => {
      toast.success("Query access revoked", `Emergency revocation applied for ${selectedUser?.username}.`);
      setRevokeReason("");
      await queryClient.invalidateQueries({ queryKey: ["identity-users", identity?.tenantId] });
      setSelectedUser((prev) => (prev ? { ...prev, query_revoked: true, version: prev.version + 1 } : null));
    },
    onError: (err) => toast.error("Revocation failed", err instanceof Error ? err.message : "Request failed"),
  });

  const restoreMutation = useMutation({
    mutationFn: () =>
      api.clearUserRevocation(selectedUser!.user_id, selectedUser!.version, revokeReason.trim() || "Admin restored access"),
    onSuccess: async () => {
      toast.success("Query access restored", `Revocation cleared for ${selectedUser?.username}.`);
      setRevokeReason("");
      await queryClient.invalidateQueries({ queryKey: ["identity-users", identity?.tenantId] });
      setSelectedUser((prev) => (prev ? { ...prev, query_revoked: false, version: prev.version + 1 } : null));
    },
    onError: (err) => toast.error("Restore failed", err instanceof Error ? err.message : "Request failed"),
  });

  const upsertDefMutation = useMutation({
    mutationFn: () =>
      api.upsertAttributeDefinition({
        attribute_key: defKey.trim(),
        value_type: defType,
        max_values: Math.max(1, Number(defMaxValues) || 1),
        workflow_namespaces: defNamespaces
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        description: defDescription.trim(),
        is_active: true,
      }),
    onSuccess: async () => {
      toast.success("Attribute definition saved", `Schema key "${defKey.trim()}" registered.`);
      setAttrDefOpen(false);
      setDefKey("");
      setDefDescription("");
      setDefNamespaces("");
      await queryClient.invalidateQueries({ queryKey: ["identity-attribute-defs", identity?.tenantId] });
    },
    onError: (err) => toast.error("Schema save failed", err instanceof Error ? err.message : "Request failed"),
  });

  const lookupMutation = useMutation({
    mutationFn: () =>
      api.lookupUsersByAttribute({
        key: lookupKey.trim(),
        value: lookupValue.trim() || undefined,
        minInt: lookupMinInt.trim() || undefined,
        maxInt: lookupMaxInt.trim() || undefined,
      }),
    onError: (err) => toast.error("Lookup failed", err instanceof Error ? err.message : "Request failed"),
  });

  const createRoleMutation = useMutation({
    mutationFn: () => api.createAuthorizationRole({ code: newRoleCode.trim(), name: newRoleName.trim() }),
    onSuccess: async () => {
      toast.success("Role created", `Role "${newRoleCode.trim()}" added to tenant.`);
      setRoleModalOpen(false);
      setNewRoleCode("");
      setNewRoleName("");
      await queryClient.invalidateQueries({ queryKey: ["authorization-roles", identity?.tenantId] });
    },
    onError: (err) => toast.error("Create role failed", err instanceof Error ? err.message : "Request failed"),
  });

  const createPermMutation = useMutation({
    mutationFn: () =>
      api.createAuthorizationPermission({
        code: newPermCode.trim(),
        resource_type: newPermResource.trim(),
        action: newPermAction.trim(),
        scope: newPermScope,
      }),
    onSuccess: () => {
      toast.success("Permission created", `Permission "${newPermCode.trim()}" registered.`);
      setPermModalOpen(false);
      setNewPermCode("");
      setNewPermResource("");
      setNewPermAction("");
    },
    onError: (err) => toast.error("Create permission failed", err instanceof Error ? err.message : "Request failed"),
  });

  const userRows = users.data?.users ?? [];
  const roleRows = roles.data ?? [];

  const userColumns: DataTableColumn<IdentityUser>[] = [
    {
      id: "user",
      header: "User",
      minWidth: 180,
      sortValue: (u) => u.username,
      searchValue: (u) => `${u.username} ${u.user_id} ${u.external_id}`,
      csvValue: (u) => u.username,
      accessor: (u) => (
        <div>
          <strong style={{ display: "block" }}>{u.username}</strong>
          <span className="mono" style={{ fontSize: 11, color: "var(--muted)" }}>{u.user_id}</span>
        </div>
      ),
    },
    {
      id: "external",
      header: "External Subject",
      minWidth: 180,
      sortValue: (u) => u.external_id ?? "",
      csvValue: (u) => u.external_id ?? "",
      accessor: (u) => <span className="mono" style={{ fontSize: 12 }}>{u.external_id || "—"}</span>,
    },
    {
      id: "roles",
      header: "Roles",
      minWidth: 180,
      searchValue: (u) => u.roles.join(" "),
      csvValue: (u) => u.roles.join(";"),
      accessor: (u) => (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
          {u.roles.length > 0 ? (
            u.roles.map((r) => <Badge key={r} tone="success">{r}</Badge>)
          ) : (
            <span style={{ color: "var(--muted)" }}>None</span>
          )}
        </div>
      ),
    },
    {
      id: "account",
      header: "Account",
      sortValue: (u) => (u.is_active ? "Active" : "Inactive"),
      accessor: (u) => <Badge tone={u.is_active ? "success" : "danger"}>{u.is_active ? "Active" : "Inactive"}</Badge>,
    },
    {
      id: "query_access",
      header: "Query Access",
      sortValue: (u) => (u.query_revoked ? "Revoked" : "Current"),
      accessor: (u) => (
        <Badge tone={u.query_revoked ? "danger" : "info"}>
          {u.query_revoked ? "Revoked" : "Current"}
        </Badge>
      ),
    },
    {
      id: "version",
      header: "Version",
      align: "right",
      sortValue: (u) => u.version,
      accessor: (u) => <span className="mono">v{u.version}</span>,
    },
    {
      id: "actions",
      header: "Actions",
      align: "right",
      hideable: false,
      accessor: (u) => (
        <Button
          size="sm"
          icon={Sliders}
          onClick={(e) => {
            e.stopPropagation();
            setSelectedUser(u);
            setDrawerTab("attributes");
          }}
        >
          Manage
        </Button>
      ),
    },
  ];

  function refreshAll() {
    void users.refetch();
    void organizations.refetch();
    void roles.refetch();
    void attributeDefs.refetch();
  }

  return (
    <div className="identity-page">
      <header className="page-header">
        <div>
          <h1>Identity & Directory</h1>
          <p>
            Manage tenant identity profiles, dynamic user attributes (ABAC), attribute schemas,
            authorization roles, emergency revocations, and organization bindings.
          </p>
        </div>
        <div className="page-header__actions">
          <Button icon={RefreshCw} onClick={refreshAll}>Refresh</Button>
          <Button icon={Building2} onClick={() => navigate("/organizations")}>Organization tree</Button>
          <Button icon={KeyRound} onClick={() => navigate("/access")}>Access policies</Button>
          <Button icon={UserPlus} variant="primary" onClick={() => setProvisionOpen(true)}>
            Provision user
          </Button>
        </div>
      </header>

      <div className="ui-kpi-grid">
        <KpiCard
          icon={Users}
          label="Users (Current Page)"
          value={userRows.length}
          sublabel={`${userRows.filter((u) => u.is_active).length} active · ${userRows.filter((u) => u.query_revoked).length} revoked`}
        />
        <KpiCard
          icon={Tag}
          label="Attribute Schemas"
          value={attributeDefs.data?.length ?? 0}
          sublabel="Tenant ABAC definitions"
          tone="info"
        />
        <KpiCard
          icon={ShieldCheck}
          label="Authorization Roles"
          value={roles.data?.length ?? 0}
          sublabel="Registered role codes"
        />
        <KpiCard
          icon={Building2}
          label="Organizations"
          value={organizations.data?.length ?? 0}
          sublabel={currentTenant.label}
        />
      </div>

      <Tabs
        activeId={activeTab}
        onChange={(id) => setActiveTab(id as IdentityTab)}
        tabs={[
          { id: "users", label: "Users Directory", icon: Users, count: userRows.length },
          { id: "attributes", label: "Attributes & Schema", icon: Tag, count: attributeDefs.data?.length ?? 0 },
          { id: "roles", label: "Roles & Permissions", icon: KeyRound, count: roles.data?.length ?? 0 },
          { id: "organizations", label: "Organizations", icon: Building2, count: organizations.data?.length ?? 0 },
        ]}
      />

      {activeTab === "users" ? (
        <DataTable
          title="Tenant User Directory"
          subtitle="Click any user row or Manage to inspect and edit dynamic attributes, profile status, and emergency revocation."
          data={userRows}
          columns={userColumns}
          getRowId={(u) => u.user_id}
          loading={users.isPending}
          error={users.isError ? (users.error instanceof Error ? users.error.message : "Failed to load users") : null}
          onRetry={() => void users.refetch()}
          searchPlaceholder="Search by username, UUID, external subject, or role..."
          exportFileName="bpmp-identity-users"
          onRowClick={(u) => {
            setSelectedUser(u);
            setDrawerTab("attributes");
          }}
          filters={[
            {
              id: "status",
              label: "Account",
              options: [
                { value: "active", label: "Active" },
                { value: "inactive", label: "Inactive" },
                { value: "revoked", label: "Query Revoked" },
              ],
              predicate: (u, val) =>
                val === "active" ? u.is_active : val === "inactive" ? !u.is_active : u.query_revoked,
            },
          ]}
          cursorPagination={{
            pageNumber: cursors.length,
            hasPrevious: cursors.length > 1,
            hasNext: Boolean(users.data?.next_page_token),
            onPrevious: () => setCursors((prev) => prev.slice(0, -1)),
            onNext: () => {
              if (users.data?.next_page_token) setCursors((prev) => [...prev, users.data!.next_page_token]);
            },
          }}
          headerActions={
            <Button icon={UserPlus} size="sm" variant="primary" onClick={() => setProvisionOpen(true)}>
              Provision user
            </Button>
          }
        />
      ) : null}

      {activeTab === "attributes" ? (
        <div style={{ display: "grid", gap: 18 }}>
          <DataTable
            title="Per-Tenant Attribute Schema Definitions"
            subtitle="Registered ABAC attribute keys enforced during user attribute updates and workflow policy evaluation."
            data={attributeDefs.data ?? []}
            getRowId={(d) => d.id}
            loading={attributeDefs.isPending}
            error={
              attributeDefs.isError
                ? attributeDefs.error instanceof Error
                  ? attributeDefs.error.message
                  : "Failed to load attribute definitions"
                : null
            }
            onRetry={() => void attributeDefs.refetch()}
            searchPlaceholder="Search attribute key, type, or description..."
            exportFileName="bpmp-attribute-definitions"
            emptyTitle="No attribute definitions yet"
            emptyDetail="Define typed attribute keys (string, integer, boolean) to standardize user attributes across workflows."
            headerActions={
              <Button icon={Plus} size="sm" variant="primary" onClick={() => setAttrDefOpen(true)}>
                Define attribute
              </Button>
            }
            columns={[
              {
                id: "key",
                header: "Attribute Key",
                sortValue: (d) => d.attribute_key,
                accessor: (d) => <code style={{ fontWeight: 700 }}>{d.attribute_key}</code>,
              },
              {
                id: "type",
                header: "Value Type",
                sortValue: (d) => d.value_type,
                accessor: (d) => <Badge tone="info">{d.value_type}</Badge>,
              },
              {
                id: "max",
                header: "Max Values",
                align: "right",
                sortValue: (d) => d.max_values,
                accessor: (d) => <span>{d.max_values}</span>,
              },
              {
                id: "namespaces",
                header: "Workflow Namespaces",
                searchValue: (d) => d.workflow_namespaces.join(" "),
                accessor: (d) =>
                  d.workflow_namespaces.length > 0 ? (
                    <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                      {d.workflow_namespaces.map((ns) => <Badge key={ns}>{ns}</Badge>)}
                    </div>
                  ) : (
                    <span style={{ color: "var(--muted)" }}>All namespaces</span>
                  ),
              },
              {
                id: "desc",
                header: "Description",
                sortValue: (d) => d.description,
                accessor: (d) => <span>{d.description || "—"}</span>,
              },
              {
                id: "active",
                header: "Status",
                sortValue: (d) => (d.is_active ? "Active" : "Inactive"),
                accessor: (d) => <Badge tone={d.is_active ? "success" : "neutral"}>{d.is_active ? "Active" : "Inactive"}</Badge>,
              },
            ]}
          />

          <SectionCard
            title="Lookup Users by Attribute"
            subtitle="Query the normalized B-tree user attribute index by exact value or integer range."
          >
            <form
              className="ui-form-grid ui-form-grid--3"
              onSubmit={(e: FormEvent) => {
                e.preventDefault();
                if (lookupKey.trim()) lookupMutation.mutate();
              }}
            >
              <FormField label="Attribute key" required>
                <input
                  className="ui-input"
                  value={lookupKey}
                  onChange={(e) => setLookupKey(e.target.value)}
                  placeholder="e.g. grade, department, team"
                />
              </FormField>
              <FormField label="Exact value">
                <input
                  className="ui-input"
                  value={lookupValue}
                  onChange={(e) => setLookupValue(e.target.value)}
                  placeholder="e.g. group:query-reviewers"
                />
              </FormField>
              <FormField label="Integer range (min / max)">
                <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                  <input
                    className="ui-input"
                    type="number"
                    value={lookupMinInt}
                    onChange={(e) => setLookupMinInt(e.target.value)}
                    placeholder="Min"
                  />
                  <input
                    className="ui-input"
                    type="number"
                    value={lookupMaxInt}
                    onChange={(e) => setLookupMaxInt(e.target.value)}
                    placeholder="Max"
                  />
                </div>
              </FormField>
              <div className="ui-field--full" style={{ display: "flex", alignItems: "center", gap: 12 }}>
                <Button icon={Search} variant="primary" type="submit" loading={lookupMutation.isPending} disabled={!lookupKey.trim()}>
                  Search index
                </Button>
                {lookupMutation.data ? (
                  <span style={{ fontSize: 12.5, color: "var(--muted)" }}>
                    Matched <strong>{lookupMutation.data.user_ids.length}</strong> user(s) for key{" "}
                    <code>{lookupMutation.data.key}</code>
                  </span>
                ) : null}
              </div>
            </form>
            {lookupMutation.data && lookupMutation.data.user_ids.length > 0 ? (
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, marginTop: 12 }}>
                {lookupMutation.data.user_ids.map((uid) => {
                  const match = userRows.find((u) => u.user_id === uid);
                  return (
                    <Button
                      key={uid}
                      size="sm"
                      onClick={() => {
                        if (match) {
                          setSelectedUser(match);
                          setDrawerTab("attributes");
                        }
                      }}
                    >
                      {match ? `${match.username} (${uid.slice(0, 8)}…)` : uid}
                    </Button>
                  );
                })}
              </div>
            ) : null}
          </SectionCard>
        </div>
      ) : null}

      {activeTab === "roles" ? (
        <DataTable
          title="Authorization Roles"
          subtitle="Role codes registered in Authz for policy grants and user assignments."
          data={roleRows}
          getRowId={(r) => r.code}
          loading={roles.isPending}
          error={roles.isError ? "Failed to load authorization roles" : null}
          onRetry={() => void roles.refetch()}
          searchPlaceholder="Search role code..."
          exportFileName="bpmp-authorization-roles"
          headerActions={
            <>
              <Button icon={Plus} size="sm" onClick={() => setPermModalOpen(true)}>Create permission</Button>
              <Button icon={Plus} size="sm" variant="primary" onClick={() => setRoleModalOpen(true)}>Create role</Button>
            </>
          }
          columns={[
            {
              id: "code",
              header: "Role Code",
              sortValue: (r) => r.code,
              accessor: (r) => <Badge tone="success">{r.code}</Badge>,
            },
            {
              id: "name",
              header: "Display Name",
              sortValue: (r) => r.name,
              accessor: (r) => <span>{r.name}</span>,
            },
            {
              id: "assigned_count",
              header: "Users (Current Page)",
              align: "right",
              sortValue: (r) => userRows.filter((u) => u.roles.includes(r.code)).length,
              accessor: (r) => <span>{userRows.filter((u) => u.roles.includes(r.code)).length}</span>,
            },
          ]}
        />
      ) : null}

      {activeTab === "organizations" ? (
        <DataTable
          title="Tenant Organizations"
          subtitle="Organization trees managed through the Authz Organization service (BFF-authenticated)."
          data={organizations.data ?? []}
          getRowId={(o) => o.id}
          loading={organizations.isPending}
          error={
            organizations.isError
              ? organizations.error instanceof Error
                ? organizations.error.message
                : "Failed to load organizations"
              : null
          }
          onRetry={() => void organizations.refetch()}
          searchPlaceholder="Search organization name, code, or ID..."
          exportFileName="bpmp-organizations"
          emptyTitle="No organizations yet"
          emptyDetail="Create an organization in the Organization tree workspace to enable branch-scoped policies."
          headerActions={
            <Button icon={Building2} size="sm" variant="primary" onClick={() => navigate("/organizations")}>
              Open Organization tree
            </Button>
          }
          columns={[
            {
              id: "name",
              header: "Organization",
              sortValue: (o) => o.name,
              accessor: (o) => <strong>{o.name}</strong>,
            },
            {
              id: "code",
              header: "Code",
              sortValue: (o) => o.code,
              accessor: (o) => <code>{o.code}</code>,
            },
            {
              id: "nodes",
              header: "Nodes",
              align: "right",
              sortValue: (o) => o.node_count,
              accessor: (o) => <Badge tone="info">{o.node_count} nodes</Badge>,
            },
            {
              id: "version",
              header: "Version",
              align: "right",
              sortValue: (o) => o.version,
              accessor: (o) => <span className="mono">v{o.version}</span>,
            },
          ]}
        />
      ) : null}

      {/* User Management Slide-Over Drawer */}
      <Drawer
        open={Boolean(selectedUser)}
        title={selectedUser ? selectedUser.username : ""}
        subtitle={selectedUser ? `User ID: ${selectedUser.user_id} · Version v${selectedUser.version}` : ""}
        size="lg"
        onClose={() => setSelectedUser(null)}
      >
        {selectedUser ? (
          <>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 16 }}>
              <Badge tone={selectedUser.is_active ? "success" : "danger"}>
                {selectedUser.is_active ? "Active Account" : "Inactive"}
              </Badge>
              <Badge tone={selectedUser.query_revoked ? "danger" : "info"}>
                {selectedUser.query_revoked ? "Query Access Revoked" : "Query Access Current"}
              </Badge>
              {selectedUser.roles.map((role) => (
                <Badge key={role} tone="neutral">{role}</Badge>
              ))}
            </div>

            <Tabs
              activeId={drawerTab}
              onChange={(id) => setDrawerTab(id as DrawerTab)}
              tabs={[
                { id: "attributes", label: "Dynamic Attributes", icon: Tag, count: attrRows.length },
                { id: "profile", label: "Profile & Status", icon: Users },
                { id: "security", label: "Emergency Revoke", icon: ShieldAlert },
              ]}
            />

            {drawerTab === "attributes" ? (
              selectedUserAttributes.isPending ? (
                <div style={{ padding: 32, display: "grid", placeItems: "center" }}>
                  <BpmpLoader size="md" label="Loading user attributes..." />
                </div>
              ) : selectedUserAttributes.isError ? (
                <div className="form-error" role="alert">
                  {selectedUserAttributes.error instanceof Error
                    ? selectedUserAttributes.error.message
                    : "Failed to load user attributes."}
                </div>
              ) : (
                <div style={{ display: "grid", gap: 14 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                    <span style={{ fontSize: 12.5, color: "var(--muted)" }}>
                      Attributes Version: <strong>v{selectedUserAttributes.data?.attributes_version ?? 0}</strong> (CAS protected)
                    </span>
                    <Button
                      icon={Plus}
                      size="sm"
                      onClick={() =>
                        setAttrRows((prev) => [...prev, { id: crypto.randomUUID(), key: "", valuesText: "" }])
                      }
                    >
                      Add attribute
                    </Button>
                  </div>

                  {attrRows.length === 0 ? (
                    <div style={{ padding: 18, borderRadius: 8, border: "1px dashed var(--line)", textAlign: "center", color: "var(--muted)", fontSize: 13 }}>
                      No dynamic attributes assigned to this user yet. Click "Add attribute" to add key/value pairs.
                    </div>
                  ) : (
                    <div className="ui-kv-list">
                      {attrRows.map((row) => (
                        <div key={row.id} className="ui-kv-row" style={{ gridTemplateColumns: "1fr 1.5fr 36px" }}>
                          <input
                            className="ui-input"
                            list="bpmp-attr-def-keys"
                            value={row.key}
                            placeholder="Attribute key (e.g. grade)"
                            onChange={(e) =>
                              setAttrRows((prev) =>
                                prev.map((item) => (item.id === row.id ? { ...item, key: e.target.value } : item)),
                              )
                            }
                          />
                          <input
                            className="ui-input"
                            value={row.valuesText}
                            placeholder="Comma-separated values (e.g. 4, senior)"
                            onChange={(e) =>
                              setAttrRows((prev) =>
                                prev.map((item) =>
                                  item.id === row.id ? { ...item, valuesText: e.target.value } : item,
                                ),
                              )
                            }
                          />
                          <button
                            type="button"
                            className="topbar-v2__icon-btn"
                            aria-label="Remove attribute"
                            onClick={() => setAttrRows((prev) => prev.filter((item) => item.id !== row.id))}
                          >
                            <Trash2 size={14} />
                          </button>
                        </div>
                      ))}
                    </div>
                  )}

                  <datalist id="bpmp-attr-def-keys">
                    {(attributeDefs.data ?? []).map((def) => (
                      <option key={def.id} value={def.attribute_key} />
                    ))}
                  </datalist>

                  <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, paddingTop: 8 }}>
                    <Button
                      variant="primary"
                      loading={saveAttributesMutation.isPending}
                      onClick={() => saveAttributesMutation.mutate()}
                    >
                      Save attributes
                    </Button>
                  </div>
                </div>
              )
            ) : null}

            {drawerTab === "profile" ? (
              <form
                className="ui-form-grid ui-form-grid--2"
                onSubmit={(e) => {
                  e.preventDefault();
                  updateProfileMutation.mutate();
                }}
              >
                <FormField label="Username" required>
                  <input className="ui-input" value={editUsername} onChange={(e) => setEditUsername(e.target.value)} required />
                </FormField>
                <FormField label="Account Status">
                  <select
                    className="ui-select"
                    value={editActive ? "active" : "inactive"}
                    onChange={(e) => setEditActive(e.target.value === "active")}
                  >
                    <option value="active">Active</option>
                    <option value="inactive">Inactive</option>
                  </select>
                </FormField>
                <FormField label="IdP Issuer" required fullWidth>
                  <input className="ui-input" value={editIssuer} onChange={(e) => setEditIssuer(e.target.value)} required />
                </FormField>
                <FormField label="External IdP Subject" required fullWidth>
                  <input className="ui-input" value={editSubject} onChange={(e) => setEditSubject(e.target.value)} required />
                </FormField>
                <div className="ui-field--full" style={{ display: "flex", justifyContent: "flex-end" }}>
                  <Button variant="primary" type="submit" loading={updateProfileMutation.isPending}>
                    Update profile
                  </Button>
                </div>
              </form>
            ) : null}

            {drawerTab === "security" ? (
              <div style={{ display: "grid", gap: 14 }}>
                <p style={{ margin: 0, fontSize: 13, color: "var(--muted)" }}>
                  Emergency revocation immediately propagates via the signed Authz query-revocation feed to block
                  or restore query and workflow access for this actor across all services.
                </p>
                <FormField label="Audit reason" required>
                  <textarea
                    className="ui-textarea"
                    rows={3}
                    value={revokeReason}
                    onChange={(e) => setRevokeReason(e.target.value)}
                    placeholder="Document the security incident or approval ticket..."
                  />
                </FormField>
                <div style={{ display: "flex", gap: 10 }}>
                  {selectedUser.query_revoked ? (
                    <Button
                      variant="primary"
                      icon={ShieldCheck}
                      loading={restoreMutation.isPending}
                      disabled={!revokeReason.trim()}
                      onClick={() => restoreMutation.mutate()}
                    >
                      Restore query access
                    </Button>
                  ) : (
                    <Button
                      variant="danger"
                      icon={ShieldAlert}
                      loading={revokeMutation.isPending}
                      disabled={!revokeReason.trim()}
                      onClick={() => revokeMutation.mutate()}
                    >
                      Emergency revoke user
                    </Button>
                  )}
                </div>
              </div>
            ) : null}
          </>
        ) : null}
      </Drawer>

      {/* Provision User Modal */}
      <Dialog
        open={provisionOpen}
        title="Provision Identity Profile"
        onClose={() => setProvisionOpen(false)}
        footer={
          <>
            <Button onClick={() => setProvisionOpen(false)}>Cancel</Button>
            <Button
              variant="primary"
              loading={provisionMutation.isPending}
              disabled={!provUsername.trim() || !provIssuer.trim() || !provSubject.trim()}
              onClick={() => provisionMutation.mutate()}
            >
              Provision
            </Button>
          </>
        }
      >
        <div className="ui-form-grid ui-form-grid--1">
          <FormField label="Username" required>
            <input className="ui-input" value={provUsername} onChange={(e) => setProvUsername(e.target.value)} placeholder="jane.doe" />
          </FormField>
          <FormField label="IdP Issuer URL" required>
            <input className="ui-input" value={provIssuer} onChange={(e) => setProvIssuer(e.target.value)} />
          </FormField>
          <FormField label="External IdP Subject" required hint="Must match the OIDC sub claim issued by Keycloak/IdP.">
            <input className="ui-input" value={provSubject} onChange={(e) => setProvSubject(e.target.value)} placeholder="UUID or subject ID" />
          </FormField>
        </div>
      </Dialog>

      {/* Define Attribute Modal */}
      <Dialog
        open={attrDefOpen}
        title="Define User Attribute Schema"
        onClose={() => setAttrDefOpen(false)}
        footer={
          <>
            <Button onClick={() => setAttrDefOpen(false)}>Cancel</Button>
            <Button
              variant="primary"
              loading={upsertDefMutation.isPending}
              disabled={!defKey.trim()}
              onClick={() => upsertDefMutation.mutate()}
            >
              Save schema
            </Button>
          </>
        }
      >
        <div className="ui-form-grid ui-form-grid--2">
          <FormField label="Attribute key" required>
            <input className="ui-input" value={defKey} onChange={(e) => setDefKey(e.target.value)} placeholder="e.g. approval_limit" />
          </FormField>
          <FormField label="Value type" required>
            <select className="ui-select" value={defType} onChange={(e) => setDefType(e.target.value as "string" | "integer" | "boolean")}>
              <option value="string">string</option>
              <option value="integer">integer</option>
              <option value="boolean">boolean</option>
            </select>
          </FormField>
          <FormField label="Max values per user">
            <input className="ui-input" type="number" min={1} max={32} value={defMaxValues} onChange={(e) => setDefMaxValues(e.target.value)} />
          </FormField>
          <FormField label="Workflow namespaces">
            <input className="ui-input" value={defNamespaces} onChange={(e) => setDefNamespaces(e.target.value)} placeholder="Comma-separated (optional)" />
          </FormField>
          <FormField label="Description" fullWidth>
            <textarea className="ui-textarea" rows={2} value={defDescription} onChange={(e) => setDefDescription(e.target.value)} placeholder="How this attribute is used in ABAC policies..." />
          </FormField>
        </div>
      </Dialog>

      {/* Create Role Modal */}
      <Dialog
        open={roleModalOpen}
        title="Create Authorization Role"
        onClose={() => setRoleModalOpen(false)}
        footer={
          <>
            <Button onClick={() => setRoleModalOpen(false)}>Cancel</Button>
            <Button
              variant="primary"
              loading={createRoleMutation.isPending}
              disabled={!newRoleCode.trim() || !newRoleName.trim()}
              onClick={() => createRoleMutation.mutate()}
            >
              Create role
            </Button>
          </>
        }
      >
        <div className="ui-form-grid ui-form-grid--1">
          <FormField label="Role code" required hint="Stable machine identifier (e.g. branch_manager).">
            <input className="ui-input" value={newRoleCode} onChange={(e) => setNewRoleCode(e.target.value)} placeholder="branch_manager" />
          </FormField>
          <FormField label="Display name" required>
            <input className="ui-input" value={newRoleName} onChange={(e) => setNewRoleName(e.target.value)} placeholder="Branch Manager" />
          </FormField>
        </div>
      </Dialog>

      {/* Create Permission Modal */}
      <Dialog
        open={permModalOpen}
        title="Create Authorization Permission"
        onClose={() => setPermModalOpen(false)}
        footer={
          <>
            <Button onClick={() => setPermModalOpen(false)}>Cancel</Button>
            <Button
              variant="primary"
              loading={createPermMutation.isPending}
              disabled={!newPermCode.trim() || !newPermResource.trim() || !newPermAction.trim()}
              onClick={() => createPermMutation.mutate()}
            >
              Create permission
            </Button>
          </>
        }
      >
        <div className="ui-form-grid ui-form-grid--2">
          <FormField label="Permission code" required fullWidth>
            <input className="ui-input" value={newPermCode} onChange={(e) => setNewPermCode(e.target.value)} placeholder="e.g. contract.approve" />
          </FormField>
          <FormField label="Resource type" required>
            <input className="ui-input" value={newPermResource} onChange={(e) => setNewPermResource(e.target.value)} placeholder="contract" />
          </FormField>
          <FormField label="Action" required>
            <input className="ui-input" value={newPermAction} onChange={(e) => setNewPermAction(e.target.value)} placeholder="approve" />
          </FormField>
          <FormField label="Scope" fullWidth>
            <select className="ui-select" value={newPermScope} onChange={(e) => setNewPermScope(e.target.value as "all" | "branch" | "own")}>
              <option value="all">all</option>
              <option value="branch">branch</option>
              <option value="own">own</option>
            </select>
          </FormField>
        </div>
      </Dialog>
    </div>
  );
}
