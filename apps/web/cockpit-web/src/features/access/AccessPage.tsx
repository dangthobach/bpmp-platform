import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  CirclePlus,
  FileClock,
  GitBranch,
  KeyRound,
  Layers,
  LockKeyhole,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Upload,
  Users,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useApi } from "../../api/ApiContext";
import { useAuth } from "../../auth/AuthContext";
import { Button } from "../../components/Button";
import { EmptyState, ErrorState } from "../../components/Feedback";
import { StatusBadge } from "../../components/StatusBadge";
import { DataTable, type DataTableColumn } from "../../components/ui/DataTable";
import { PageLoader } from "../../components/ui/Loading";
import {
  Badge,
  FormField,
  KpiCard,
  MultiSelect,
  SectionCard,
  Tabs,
} from "../../components/ui/Primitives";
import { useToast } from "../../components/ui/Toast";
import { useRuntimeConfig } from "../../config/ConfigContext";
import {
  authorizationCatalogEntrySchema,
  policyGrantSchema,
  type AuthorizationCatalogEntry,
  type AuthorizationCatalogVersion,
  type CatalogAcknowledgement,
  type CatalogAuditEntry,
} from "./types";

type PolicyDraft = {
  id: string;
  roles: string[];
  actorIds: string;
  catalogEntryKey: string;
  effect: "ALLOW" | "DENY";
  branchIds: string[];
  branchIncludesDescendants: boolean;
  queueIds: string[];
  ownScope: boolean;
  resourceIds: string[];
  tenantScope: boolean;
  readableFields: string[];
  writableFields: string[];
};

type AccessTab = "policies" | "catalog" | "rollout" | "audit";

function entryKey(entry: AuthorizationCatalogEntry) {
  return `${entry.owner_id}/${entry.resource_type}/${entry.action}/${entry.capability}`;
}

function newGrant(): PolicyDraft {
  return {
    id: crypto.randomUUID(),
    roles: [],
    actorIds: "",
    catalogEntryKey: "",
    effect: "ALLOW",
    branchIds: [],
    branchIncludesDescendants: true,
    queueIds: [],
    ownScope: false,
    resourceIds: [],
    tenantScope: false,
    readableFields: [],
    writableFields: [],
  };
}

export function AccessPage() {
  const api = useApi();
  const config = useRuntimeConfig();
  const { identity } = useAuth();
  const queryClient = useQueryClient();
  const toast = useToast();

  const [activeTab, setActiveTab] = useState<AccessTab>("policies");
  const [enabledEntries, setEnabledEntries] = useState<Set<string>>(new Set());
  const [grants, setGrants] = useState<PolicyDraft[]>([]);
  const [selectedVersionId, setSelectedVersionId] = useState("");
  const [selectedOrganizationId, setSelectedOrganizationId] = useState("");
  const [editingDraft, setEditingDraft] = useState<AuthorizationCatalogVersion | null>(null);
  const [publishReason, setPublishReason] = useState("");
  const [draftReason, setDraftReason] = useState("");
  const [formError, setFormError] = useState("");

  useEffect(() => {
    setSelectedOrganizationId("");
    setSelectedVersionId("");
    setEditingDraft(null);
    setEnabledEntries(new Set());
    setGrants([]);
    setDraftReason("");
    setPublishReason("");
    setFormError("");
  }, [identity?.tenantId]);

  const ownerEntries = useQuery({
    queryKey: ["authz-owner-catalog", identity?.tenantId],
    queryFn: () => api.listAuthorizationCatalogEntries(),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });
  const registeredRoles = useQuery({
    queryKey: ["authz-roles", identity?.tenantId],
    queryFn: () => api.listAuthorizationRoles(),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });
  const versions = useQuery({
    queryKey: ["authz-catalog-versions", identity?.tenantId],
    queryFn: () => api.listAuthorizationCatalogVersions(),
    enabled: Boolean(identity),
    staleTime: 0,
  });
  const catalogAudit = useQuery({
    queryKey: ["authz-catalog-audit", identity?.tenantId],
    queryFn: () => api.listAuthorizationCatalogAudit(100),
    enabled: Boolean(identity),
    staleTime: 0,
  });
  const assignmentGroups = useQuery({
    queryKey: ["human-assignment-groups", identity?.tenantId],
    queryFn: () => api.listAccessQueues(),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });
  const organizations = useQuery({
    queryKey: ["organizations", identity?.tenantId, "authz-scope"],
    queryFn: () => api.listOrganizations(0, config.maxPageSize),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
  });

  const effectiveOrganizationId = selectedOrganizationId || organizations.data?.[0]?.id || "";
  const organization = useQuery({
    queryKey: ["organization", identity?.tenantId, effectiveOrganizationId],
    queryFn: () => api.getOrganization(effectiveOrganizationId),
    enabled: Boolean(identity && effectiveOrganizationId),
    staleTime: config.staleTimeMs,
  });

  const entries = ownerEntries.data ?? [];
  const enabledOwnerEntries = useMemo(
    () => entries.filter((entry) => enabledEntries.has(entryKey(entry))),
    [entries, enabledEntries],
  );
  const roleOptions = useMemo(
    () => (registeredRoles.data ?? []).map((role) => ({ value: role.code, label: role.code, meta: role.name })),
    [registeredRoles.data],
  );
  const branches = useMemo(
    () => (organization.data?.nodes ?? []).filter((node) => node.kind === "BRANCH" && node.is_active),
    [organization.data],
  );
  const branchScopePreview = useMemo(() => {
    const nodes = organization.data?.nodes ?? [];
    const activeBranches = nodes.filter((node) => node.kind === "BRANCH" && node.is_active);
    const children = new Map<string, string[]>();
    for (const node of nodes.filter((item) => item.is_active)) {
      if (node.parent_id) children.set(node.parent_id, [...(children.get(node.parent_id) ?? []), node.id]);
    }
    return (selectedIds: string[], includeDescendants: boolean) => {
      const selected = new Set(selectedIds);
      if (!includeDescendants) return activeBranches.filter((branch) => selected.has(branch.id));
      const reachable = new Set(selectedIds);
      const queue = [...selectedIds];
      while (queue.length) {
        for (const childId of children.get(queue.shift()!) ?? []) {
          if (!reachable.has(childId)) {
            reachable.add(childId);
            queue.push(childId);
          }
        }
      }
      return activeBranches.filter((branch) => reachable.has(branch.id));
    };
  }, [organization.data]);

  const publishedVersion = versions.data?.find((version) => version.state === "PUBLISHED");
  const currentVersion =
    versions.data?.find((version) => version.id === selectedVersionId) ??
    publishedVersion ??
    versions.data?.[0];

  const acknowledgements = useQuery({
    queryKey: ["authz-catalog-acknowledgements", identity?.tenantId, currentVersion?.id],
    queryFn: () => api.listAuthorizationCatalogAcknowledgements(currentVersion!.id),
    enabled: Boolean(identity && currentVersion?.state === "PUBLISHED"),
    staleTime: 0,
  });

  const refreshVersions = () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: ["authz-catalog-versions", identity?.tenantId] }),
      queryClient.invalidateQueries({ queryKey: ["authz-catalog-audit", identity?.tenantId] }),
    ]);

  const draftMutation = useMutation({
    mutationFn: () => {
      const selected = entries.filter((entry) => enabledEntries.has(entryKey(entry)));
      if (selected.length === 0) {
        throw new Error("Enable at least one registered action in the Action Catalog tab.");
      }
      const policyGrants = grants.map((grant) => {
        const target = entries.find(
          (entry) => entryKey(entry) === grant.catalogEntryKey && enabledEntries.has(entryKey(entry)),
        );
        if (!target) {
          throw new Error("Every policy grant must target an enabled catalog action.");
        }
        const actorIds = grant.actorIds
          .split(/[\n,;]/)
          .map((actorId) => actorId.trim())
          .filter(Boolean);
        const roles = grant.roles.map((r) => r.trim()).filter(Boolean);
        if (actorIds.length === 0 && roles.length === 0) {
          throw new Error("Every policy grant requires at least one role code or actor ID.");
        }
        const hasNarrowScope =
          grant.branchIds.length > 0 ||
          grant.queueIds.length > 0 ||
          grant.ownScope ||
          grant.resourceIds.length > 0;
        if (grant.tenantScope === hasNarrowScope) {
          throw new Error("Choose either Tenant-wide scope OR at least one narrow scope per policy.");
        }
        return {
          grant_id: grant.id,
          owner_id: target.owner_id,
          actor_ids: [...new Set(actorIds)].sort(),
          roles: [...new Set(roles)].sort(),
          required_capabilities: [target.capability],
          resource_type: target.resource_type,
          action: target.action,
          effect: grant.effect,
          branch_scope_ids: grant.branchIds,
          branch_includes_descendants: grant.branchIncludesDescendants,
          queue_scope_ids: grant.queueIds,
          own_scope: grant.ownScope,
          resource_scope_ids: grant.resourceIds,
          tenant_scope: grant.tenantScope,
          readable_fields: grant.readableFields,
          writable_fields: grant.writableFields,
        };
      });
      const snapshot = {
        schema_version: 1,
        entries: entries.map((entry) => ({ ...entry, enabled: enabledEntries.has(entryKey(entry)) })),
        policy_grants: policyGrants,
      };
      return editingDraft
        ? api.updateAuthorizationCatalogDraft(editingDraft.id, editingDraft.draft_revision, snapshot, draftReason)
        : api.createAuthorizationCatalogDraft(snapshot, draftReason);
    },
    onSuccess: async (created) => {
      toast.success(
        editingDraft ? `Updated draft v${created.version_num}` : `Created catalog draft v${created.version_num}`,
        "Proceed to Versions & Rollout to validate and publish.",
      );
      setFormError("");
      setSelectedVersionId(created.id);
      setEditingDraft(null);
      setDraftReason("");
      await refreshVersions();
      setActiveTab("rollout");
    },
    onError: (error) => {
      const msg = error instanceof Error ? error.message : "Failed to save catalog draft.";
      setFormError(msg);
      toast.error("Draft save failed", msg);
    },
  });

  const validateMutation = useMutation({
    mutationFn: (version: AuthorizationCatalogVersion) => api.validateAuthorizationCatalog(version.id),
    onSuccess: async () => {
      toast.success("Catalog validated", "Ready to sign and publish.");
      setFormError("");
      await refreshVersions();
    },
    onError: (error) => {
      const msg = error instanceof Error ? error.message : "Validation failed.";
      setFormError(msg);
      toast.error("Validation failed", msg);
    },
  });

  const publishMutation = useMutation({
    mutationFn: (version: AuthorizationCatalogVersion) =>
      api.publishAuthorizationCatalog(version.id, version.version_num, publishReason),
    onSuccess: async (result) => {
      toast.success(
        `Published ${result.policy_version}`,
        `Signed bundle sequence ${result.bundle_sequence} is now active.`,
      );
      setPublishReason("");
      setFormError("");
      await refreshVersions();
    },
    onError: (error) => {
      const msg = error instanceof Error ? error.message : "Publish failed.";
      setFormError(msg);
      toast.error("Publish failed", msg);
    },
  });

  function toggleEntry(entry: AuthorizationCatalogEntry) {
    const key = entryKey(entry);
    setEnabledEntries((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }

  function patchGrant(id: string, patch: Partial<PolicyDraft>) {
    setGrants((current) =>
      current.map((grant) => {
        if (grant.id !== id) return grant;
        const updated = { ...grant, ...patch };
        if (patch.tenantScope === true) {
          updated.branchIds = [];
          updated.queueIds = [];
          updated.ownScope = false;
          updated.resourceIds = [];
        } else if (patch.branchIds || patch.queueIds || patch.ownScope || patch.resourceIds) {
          const hasNarrowScope =
            updated.branchIds.length > 0 ||
            updated.queueIds.length > 0 ||
            updated.ownScope ||
            updated.resourceIds.length > 0;
          if (hasNarrowScope) updated.tenantScope = false;
        }
        return updated;
      }),
    );
  }

  function selectGrantEntry(id: string, selectedEntryKey: string) {
    const entry = entries.find((candidate) => entryKey(candidate) === selectedEntryKey);
    const supported = new Set(entry?.supported_scope_types ?? []);
    const existing = grants.find((g) => g.id === id);
    patchGrant(id, {
      catalogEntryKey: selectedEntryKey,
      readableFields: [],
      writableFields: [],
      branchIds: supported.has("branch") ? existing?.branchIds ?? [] : [],
      queueIds: supported.has("queue") ? existing?.queueIds ?? [] : [],
      resourceIds: supported.has("resource") ? existing?.resourceIds ?? [] : [],
      tenantScope: existing?.tenantScope ?? false,
      ownScope: supported.has("own") ? existing?.ownScope ?? false : false,
    });
  }

  function toggleArray(values: string[], value: string) {
    return values.includes(value) ? values.filter((current) => current !== value) : [...values, value];
  }

  function loadDraft(version: AuthorizationCatalogVersion, asNewDraft = false) {
    const snapshotEntries = version.snapshot.entries.flatMap((value) => {
      const parsed = authorizationCatalogEntrySchema.safeParse(value);
      return parsed.success ? [{ ...parsed.data, enabled: value.enabled === true }] : [];
    });
    const loadedGrants = version.snapshot.policy_grants.flatMap((value) => {
      const parsed = policyGrantSchema.safeParse(value);
      if (!parsed.success) return [];
      const catalogEntry = entries.find(
        (entry) =>
          entry.owner_id === parsed.data.owner_id &&
          entry.resource_type === parsed.data.resource_type &&
          entry.action === parsed.data.action &&
          parsed.data.required_capabilities.includes(entry.capability),
      );
      return [
        {
          id: parsed.data.grant_id,
          roles: parsed.data.roles,
          actorIds: parsed.data.actor_ids.join("\n"),
          catalogEntryKey: catalogEntry ? entryKey(catalogEntry) : "",
          effect: parsed.data.effect,
          branchIds: parsed.data.branch_scope_ids,
          branchIncludesDescendants: parsed.data.branch_includes_descendants,
          queueIds: parsed.data.queue_scope_ids,
          ownScope: parsed.data.own_scope,
          resourceIds: parsed.data.resource_scope_ids,
          tenantScope: parsed.data.tenant_scope,
          readableFields: parsed.data.readable_fields,
          writableFields: parsed.data.writable_fields,
        } satisfies PolicyDraft,
      ];
    });
    setEnabledEntries(new Set(snapshotEntries.filter((entry) => entry.enabled).map(entryKey)));
    setGrants(loadedGrants);
    setEditingDraft(asNewDraft ? null : version);
    setSelectedVersionId(asNewDraft ? "" : version.id);
    setFormError("");
    setActiveTab("policies");
    toast.info(
      asNewDraft ? `Cloned v${version.version_num} into new draft` : `Loaded draft v${version.version_num}`,
      "Modify policies and save when ready.",
    );
  }

  const catalogColumns: DataTableColumn<AuthorizationCatalogEntry>[] = [
    {
      id: "action",
      header: "Resource / Action",
      sortValue: (e) => `${e.resource_type}.${e.action}`,
      searchValue: (e) => `${e.resource_type}.${e.action} ${e.manifest_version}`,
      accessor: (e) => (
        <div>
          <strong>{e.resource_type}.{e.action}</strong>
          <div style={{ fontSize: 11.5, color: "var(--muted)" }}>Manifest {e.manifest_version}</div>
        </div>
      ),
    },
    {
      id: "owner",
      header: "Service Owner",
      sortValue: (e) => e.owner_id,
      accessor: (e) => <Badge tone="neutral">{e.owner_id}</Badge>,
    },
    {
      id: "capability",
      header: "Capability",
      sortValue: (e) => e.capability,
      accessor: (e) => <code style={{ fontSize: 12 }}>{e.capability}</code>,
    },
    {
      id: "scopes",
      header: "Supported Scopes",
      searchValue: (e) => e.supported_scope_types.join(" "),
      accessor: (e) => (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
          {(e.supported_scope_types.length ? e.supported_scope_types : ["tenant"]).map((scope) => (
            <Badge key={scope} tone="info">{scope}</Badge>
          ))}
        </div>
      ),
    },
    {
      id: "enabled",
      header: "Enabled",
      align: "center",
      width: 90,
      sortValue: (e) => (enabledEntries.has(entryKey(e)) ? 1 : 0),
      accessor: (e) => (
        <input
          type="checkbox"
          aria-label={`Enable ${e.resource_type}.${e.action}`}
          checked={enabledEntries.has(entryKey(e))}
          onChange={() => toggleEntry(e)}
        />
      ),
    },
  ];

  const ackColumns: DataTableColumn<CatalogAcknowledgement>[] = [
    {
      id: "consumer",
      header: "Consumer",
      sortValue: (a) => `${a.consumer_type} ${a.consumer_id}`,
      accessor: (a) => (
        <span>
          <strong>{a.consumer_type}</strong> · {a.consumer_id}
        </span>
      ),
    },
    {
      id: "sequence",
      header: "Bundle Seq",
      sortValue: (a) => a.bundle_sequence,
      accessor: (a) => <Badge tone="info">#{a.bundle_sequence}</Badge>,
    },
    {
      id: "hash",
      header: "Content Hash",
      sortValue: (a) => a.bundle_content_hash,
      accessor: (a) => <code style={{ fontSize: 11.5 }}>{a.bundle_content_hash.slice(0, 18)}…</code>,
    },
    {
      id: "applied",
      header: "Applied At",
      sortValue: (a) => a.acknowledged_at_epoch_ms,
      accessor: (a) => <span>{new Date(a.acknowledged_at_epoch_ms).toLocaleString()}</span>,
    },
  ];

  const auditColumns: DataTableColumn<CatalogAuditEntry>[] = [
    {
      id: "time",
      header: "Timestamp",
      sortValue: (i) => i.occurred_at,
      accessor: (i) => <span>{new Date(i.occurred_at).toLocaleString()}</span>,
    },
    {
      id: "action",
      header: "Action",
      sortValue: (i) => i.action,
      accessor: (i) => <StatusBadge status={i.action} />,
    },
    {
      id: "version",
      header: "Version",
      sortValue: (i) => i.version_num,
      accessor: (i) => <Badge tone="neutral">v{i.version_num}</Badge>,
    },
    {
      id: "actor",
      header: "Actor",
      sortValue: (i) => i.actor_ref,
      accessor: (i) => <span className="mono">{i.actor_ref}</span>,
    },
    {
      id: "reason",
      header: "Reason",
      sortValue: (i) => i.reason ?? "",
      accessor: (i) => <span>{i.reason || "—"}</span>,
    },
    {
      id: "request",
      header: "Request ID",
      sortValue: (i) => i.request_id,
      accessor: (i) => <code style={{ fontSize: 11.5 }}>{i.request_id}</code>,
    },
  ];

  if (ownerEntries.isPending || versions.isPending) {
    return <PageLoader label="Loading Access Control" sublabel="Fetching owner manifests, policies, and catalog versions..." />;
  }
  if (ownerEntries.isError || versions.isError) {
    const error = ownerEntries.error ?? versions.error;
    return (
      <ErrorState
        message={error instanceof Error ? error.message : "Failed to load Access catalog."}
        retry={() => {
          void ownerEntries.refetch();
          void versions.refetch();
        }}
      />
    );
  }

  return (
    <div className="access-page">
      <header className="page-header">
        <div>
          <h1>Access Control & Policies</h1>
          <p>
            Manage service-registered action catalogs, role/actor policy grants, and signed bundle rollouts.
            Changes take effect at runtime only after validation and cryptographic publish.
          </p>
        </div>
        <div className="page-header__actions">
          <Button
            icon={RefreshCw}
            onClick={() => {
              void refreshVersions();
              void ownerEntries.refetch();
              void registeredRoles.refetch();
            }}
          >
            Refresh
          </Button>
          {publishedVersion ? (
            <Button onClick={() => loadDraft(publishedVersion, true)}>
              Clone from v{publishedVersion.version_num}
            </Button>
          ) : null}
          <Button
            icon={CirclePlus}
            variant="primary"
            onClick={() => {
              setActiveTab("policies");
              setGrants((current) => [...current, newGrant()]);
            }}
          >
            Add policy
          </Button>
        </div>
      </header>

      <div className="ui-kpi-grid">
        <KpiCard
          icon={ShieldCheck}
          label="Published Catalog"
          value={publishedVersion ? `v${publishedVersion.version_num}` : "Not published"}
          sublabel={publishedVersion ? `${publishedVersion.snapshot.policy_grants.length} active grants` : "Draft required"}
        />
        <KpiCard
          icon={KeyRound}
          label="Draft Policies"
          value={grants.length}
          sublabel={editingDraft ? `Editing draft v${editingDraft.version_num}` : "Unsaved form state"}
          tone="info"
        />
        <KpiCard
          icon={Layers}
          label="Enabled Actions"
          value={`${enabledEntries.size} / ${entries.length}`}
          sublabel="Owner manifest actions"
        />
        <KpiCard
          icon={Users}
          label="Registered Roles"
          value={registeredRoles.data?.length ?? 0}
          sublabel="Available for policy grants"
        />
      </div>

      {formError ? <div className="form-error" role="alert" style={{ marginBottom: 14 }}>{formError}</div> : null}

      <Tabs
        activeId={activeTab}
        onChange={(id) => setActiveTab(id as AccessTab)}
        tabs={[
          { id: "policies", label: "Role Policies", icon: KeyRound, count: grants.length },
          { id: "catalog", label: "Action Catalog", icon: Layers, count: enabledEntries.size },
          { id: "rollout", label: "Versions & Rollout", icon: GitBranch, count: versions.data?.length ?? 0 },
          { id: "audit", label: "Audit History", icon: FileClock, count: catalogAudit.data?.length ?? 0 },
        ]}
      />

      {activeTab === "policies" ? (
        <SectionCard
          title="Role & Actor Policy Grants"
          subtitle="Define allow/deny rules against enabled catalog actions. Branch scopes evaluate parent/child hierarchy; queues intersect with branches when combined."
          actions={
            <>
              {(organizations.data?.length ?? 0) > 1 ? (
                <select
                  className="dt-filter-select"
                  aria-label="Organization scope context"
                  value={effectiveOrganizationId}
                  onChange={(e) => setSelectedOrganizationId(e.target.value)}
                >
                  {organizations.data?.map((item) => (
                    <option key={item.id} value={item.id}>{item.name}</option>
                  ))}
                </select>
              ) : null}
              <Button icon={CirclePlus} onClick={() => setGrants((current) => [...current, newGrant()])}>
                Add policy
              </Button>
            </>
          }
          noPadding
        >
          {grants.length === 0 ? (
            <EmptyState
              title="No policy grants in draft"
              detail="Add a policy grant or clone from the currently published catalog version."
              action={
                <div style={{ display: "flex", gap: 8, justifyContent: "center" }}>
                  {publishedVersion ? (
                    <Button onClick={() => loadDraft(publishedVersion, true)}>
                      Clone v{publishedVersion.version_num}
                    </Button>
                  ) : null}
                  <Button icon={CirclePlus} variant="primary" onClick={() => setGrants([newGrant()])}>
                    Add first policy
                  </Button>
                </div>
              }
            />
          ) : (
            <div className="access-policy-list">
              {grants.map((grant, index) => {
                const selectedEntry = entries.find((entry) => entryKey(entry) === grant.catalogEntryKey);
                const supportedScopes = new Set(selectedEntry?.supported_scope_types ?? []);
                const matchedBranches = branchScopePreview(grant.branchIds, grant.branchIncludesDescendants);
                const inactiveScopeIds = grant.branchIds.filter(
                  (id) => !branches.some((branch) => branch.id === id),
                );
                return (
                  <article className="access-policy-card" key={grant.id}>
                    <div className="access-policy-card__heading">
                      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                        <strong>Policy #{index + 1}</strong>
                        <Badge tone={grant.effect === "ALLOW" ? "success" : "danger"}>{grant.effect}</Badge>
                        {grant.tenantScope ? <Badge tone="info">Tenant-wide</Badge> : null}
                      </div>
                      <Button
                        icon={Trash2}
                        size="sm"
                        variant="ghost"
                        onClick={() => setGrants((current) => current.filter((item) => item.id !== grant.id))}
                      >
                        Remove
                      </Button>
                    </div>

                    <div className="ui-form-grid ui-form-grid--3">
                      <FormField
                        label="Role codes"
                        hint="Pick registered roles or press Enter to add a custom role code."
                      >
                        <MultiSelect
                          options={roleOptions}
                          value={grant.roles}
                          onChange={(roles) => patchGrant(grant.id, { roles })}
                          placeholder="Select roles..."
                        />
                      </FormField>

                      <FormField
                        label="Actor IDs (optional)"
                        hint="One UUID or subject ID per line (matches direct actor OR roles)."
                      >
                        <textarea
                          className="ui-textarea ui-textarea--mono"
                          rows={2}
                          value={grant.actorIds}
                          onChange={(e) => patchGrant(grant.id, { actorIds: e.target.value })}
                          placeholder="00000000-0000-4000-8000-000000000002"
                        />
                      </FormField>

                      <FormField
                        label="Resource / Action"
                        required
                        hint={enabledOwnerEntries.length === 0 ? "Enable actions in the Action Catalog tab first." : undefined}
                      >
                        <select
                          className="ui-select"
                          value={grant.catalogEntryKey}
                          onChange={(e) => selectGrantEntry(grant.id, e.target.value)}
                        >
                          <option value="">Select enabled action...</option>
                          {enabledOwnerEntries.map((entry) => (
                            <option value={entryKey(entry)} key={entryKey(entry)}>
                              {entry.owner_id} · {entry.resource_type}.{entry.action} ({entry.capability})
                            </option>
                          ))}
                        </select>
                      </FormField>

                      <FormField label="Decision">
                        <select
                          className="ui-select"
                          value={grant.effect}
                          onChange={(e) =>
                            patchGrant(grant.id, { effect: e.target.value as PolicyDraft["effect"] })
                          }
                        >
                          <option value="ALLOW">Allow</option>
                          <option value="DENY">Deny</option>
                        </select>
                      </FormField>

                      <FormField
                        label="Branch scope"
                        hint={
                          !selectedEntry
                            ? "Select an action first to inspect supported scopes."
                            : !supportedScopes.has("branch")
                              ? "Owner manifest does not declare branch scope for this action."
                              : "Select one or more branches (Ctrl/Cmd+Click for multiple)."
                        }
                      >
                        {supportedScopes.has("branch") ? (
                          <select
                            className="ui-select"
                            multiple
                            style={{ minHeight: 88 }}
                            value={grant.branchIds}
                            onChange={(e) =>
                              patchGrant(grant.id, {
                                branchIds: Array.from(e.target.selectedOptions, (option) => option.value),
                              })
                            }
                          >
                            {inactiveScopeIds.map((id) => (
                              <option key={id} value={id}>{id} (inactive)</option>
                            ))}
                            {branches.map((branch) => (
                              <option key={branch.id} value={branch.id}>
                                {branch.path} · {branch.name}
                              </option>
                            ))}
                          </select>
                        ) : (
                          <input className="ui-input" disabled value="Not supported by action" />
                        )}
                      </FormField>

                      <FormField
                        label="Queue / assignment group scope"
                        hint={
                          !selectedEntry
                            ? "Select an action first to inspect supported scopes."
                            : !supportedScopes.has("queue")
                              ? "Owner manifest does not declare queue scope for this action."
                              : "Candidate groups from Human Runtime assignment policies."
                        }
                      >
                        {supportedScopes.has("queue") && !assignmentGroups.isError ? (
                          <select
                            className="ui-select"
                            multiple
                            style={{ minHeight: 88 }}
                            value={grant.queueIds}
                            onChange={(e) =>
                              patchGrant(grant.id, {
                                queueIds: Array.from(e.target.selectedOptions, (option) => option.value),
                              })
                            }
                          >
                            {(assignmentGroups.data ?? []).map((group) => (
                              <option key={group.group_id} value={group.group_id}>
                                {group.group_id} ({group.policy_count} policies)
                              </option>
                            ))}
                          </select>
                        ) : (
                          <input
                            className="ui-input"
                            disabled
                            value={assignmentGroups.isError ? "Queues unavailable" : "Not supported by action"}
                          />
                        )}
                      </FormField>

                      {supportedScopes.has("resource") ? (
                        <FormField label="Resource IDs (optional)" fullWidth>
                          <input
                            className="ui-input"
                            value={grant.resourceIds.join(", ")}
                            onChange={(e) =>
                              patchGrant(grant.id, {
                                resourceIds: e.target.value
                                  .split(",")
                                  .map((item) => item.trim())
                                  .filter(Boolean),
                              })
                            }
                            placeholder="Comma-separated resource IDs"
                          />
                        </FormField>
                      ) : null}
                    </div>

                    {selectedEntry ? (
                      <div className="access-policy-options">
                        <label>
                          <input
                            type="checkbox"
                            checked={grant.tenantScope}
                            onChange={(e) => patchGrant(grant.id, { tenantScope: e.target.checked })}
                          />
                          Tenant-wide scope (clears narrow scopes)
                        </label>
                        {grant.branchIds.length > 0 ? (
                          <label>
                            <input
                              type="checkbox"
                              checked={grant.branchIncludesDescendants}
                              onChange={(e) =>
                                patchGrant(grant.id, { branchIncludesDescendants: e.target.checked })
                              }
                            />
                            Include child branches
                          </label>
                        ) : null}
                        {supportedScopes.has("own") ? (
                          <label>
                            <input
                              type="checkbox"
                              checked={grant.ownScope}
                              onChange={(e) => patchGrant(grant.id, { ownScope: e.target.checked })}
                            />
                            Own resources only
                          </label>
                        ) : null}
                      </div>
                    ) : null}

                    {grant.branchIds.length > 0 ? (
                      <aside className="access-scope-preview" aria-label={`Scope preview policy ${index + 1}`}>
                        <strong>Branch scope preview</strong>
                        {organization.isPending ? (
                          <p>Loading organization hierarchy...</p>
                        ) : organization.isError ? (
                          <p>Organization tree unavailable; cannot preview branch descendants.</p>
                        ) : (
                          <>
                            <p>
                              {matchedBranches.length} active branch(es) matched
                              {organization.data?.version !== undefined ? ` (org version ${organization.data.version})` : ""}.
                            </p>
                            {inactiveScopeIds.length > 0 ? (
                              <p role="alert" style={{ color: "var(--danger)" }}>
                                {inactiveScopeIds.length} selected branch(es) are inactive or outside this organization.
                              </p>
                            ) : null}
                            <ul>
                              {matchedBranches.map((branch) => (
                                <li key={branch.id}>{branch.path} · {branch.name}</li>
                              ))}
                            </ul>
                          </>
                        )}
                      </aside>
                    ) : null}

                    {selectedEntry && grant.effect === "ALLOW" && (selectedEntry.readable_fields.length > 0 || selectedEntry.writable_fields.length > 0) ? (
                      <div className="access-field-grants">
                        <fieldset>
                          <legend>Readable fields</legend>
                          {selectedEntry.readable_fields.length ? (
                            selectedEntry.readable_fields.map((field) => (
                              <label key={field}>
                                <input
                                  type="checkbox"
                                  checked={grant.readableFields.includes(field)}
                                  onChange={() =>
                                    patchGrant(grant.id, {
                                      readableFields: toggleArray(grant.readableFields, field),
                                    })
                                  }
                                />
                                {field}
                              </label>
                            ))
                          ) : (
                            <small>None declared by owner.</small>
                          )}
                        </fieldset>
                        <fieldset>
                          <legend>Writable fields</legend>
                          {selectedEntry.writable_fields.length ? (
                            selectedEntry.writable_fields.map((field) => (
                              <label key={field}>
                                <input
                                  type="checkbox"
                                  checked={grant.writableFields.includes(field)}
                                  onChange={() =>
                                    patchGrant(grant.id, {
                                      writableFields: toggleArray(grant.writableFields, field),
                                    })
                                  }
                                />
                                {field}
                              </label>
                            ))
                          ) : (
                            <small>None declared by owner.</small>
                          )}
                        </fieldset>
                      </div>
                    ) : null}
                  </article>
                );
              })}
            </div>
          )}

          <div
            className="access-draft-footer"
            style={{ display: "grid", gridTemplateColumns: "minmax(200px, 1fr) minmax(240px, 1.2fr) auto", gap: 14, alignItems: "center" }}
          >
            <span style={{ display: "inline-flex", alignItems: "center", gap: 8, fontSize: 12.5, color: "var(--muted)" }}>
              <LockKeyhole size={15} aria-hidden="true" />
              Changes remain local in this form until saved as a draft.
            </span>
            <input
              className="ui-input"
              value={draftReason}
              onChange={(e) => setDraftReason(e.target.value)}
              maxLength={1000}
              placeholder="Change reason (required to save draft)..."
              aria-label="Draft change reason"
            />
            <Button
              icon={CirclePlus}
              variant="primary"
              loading={draftMutation.isPending}
              onClick={() => draftMutation.mutate()}
              disabled={entries.length === 0 || draftReason.trim().length === 0}
            >
              {editingDraft ? `Update draft v${editingDraft.version_num}` : "Create catalog draft"}
            </Button>
          </div>
        </SectionCard>
      ) : null}

      {activeTab === "catalog" ? (
        <DataTable
          title="Registered Action Catalog"
          subtitle="Actions declared by service owner manifests. Enable actions here before referencing them in policy grants."
          data={entries}
          columns={catalogColumns}
          getRowId={(e) => entryKey(e)}
          searchPlaceholder="Search action, resource, owner, or capability..."
          exportFileName="access-action-catalog"
          emptyTitle="No owner manifests registered"
          emptyDetail="Service owners must register resource/action manifests before tenant catalogs can be configured."
          headerActions={<Badge tone="success">{enabledEntries.size} enabled</Badge>}
        />
      ) : null}

      {activeTab === "rollout" ? (
        <SectionCard
          title="Catalog Versions & Signed Bundle Rollout"
          subtitle="Validate drafts, publish signed bundles, and inspect consumer acknowledgements."
          actions={
            <Button icon={RefreshCw} size="sm" onClick={() => void refreshVersions()}>
              Refresh
            </Button>
          }
          noPadding
        >
          {(versions.data ?? []).length === 0 ? (
            <EmptyState
              title="No catalog versions yet"
              detail="Save a catalog draft from the Role Policies tab to start the version lifecycle."
            />
          ) : (
            <div className="access-lifecycle">
              <div className="access-version-list" role="list" aria-label="Catalog versions">
                {versions.data?.map((version) => (
                  <button
                    type="button"
                    key={version.id}
                    className={`access-version-row ${currentVersion?.id === version.id ? "is-selected" : ""}`}
                    onClick={() => setSelectedVersionId(version.id)}
                  >
                    <span>
                      <strong>v{version.version_num}</strong>
                      <small>{new Date(version.created_at).toLocaleString()}</small>
                    </span>
                    <StatusBadge status={version.state} />
                  </button>
                ))}
              </div>
              {currentVersion ? (
                <div className="access-version-detail">
                  <div className="access-version-detail__top">
                    <div>
                      <strong>Catalog v{currentVersion.version_num}</strong>
                      <StatusBadge status={currentVersion.state} />
                    </div>
                    <span>
                      Policy version:{" "}
                      {currentVersion.state === "PUBLISHED" ? `access-v${currentVersion.version_num}` : "Unpublished"}
                    </span>
                  </div>
                  <p>
                    {currentVersion.snapshot.entries.length} catalog entries ·{" "}
                    {currentVersion.snapshot.policy_grants.length} policy grants
                  </p>
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                    {currentVersion.state === "DRAFT" ? (
                      <>
                        <Button
                          icon={Check}
                          variant="primary"
                          loading={validateMutation.isPending}
                          onClick={() => validateMutation.mutate(currentVersion)}
                        >
                          Validate draft
                        </Button>
                        <Button
                          onClick={() => loadDraft(currentVersion)}
                          disabled={editingDraft?.id === currentVersion.id}
                        >
                          Load into editor
                        </Button>
                      </>
                    ) : null}
                    {currentVersion.state === "PUBLISHED" ? (
                      <Button onClick={() => loadDraft(currentVersion, true)}>
                        Clone as new draft
                      </Button>
                    ) : null}
                  </div>
                  {currentVersion.state === "VALIDATED" ? (
                    <div className="ui-form-grid ui-form-grid--2" style={{ alignItems: "end" }}>
                      <FormField label="Publish reason" required>
                        <input
                          className="ui-input"
                          value={publishReason}
                          onChange={(e) => setPublishReason(e.target.value)}
                          maxLength={1000}
                          placeholder="Reason for publishing this policy bundle"
                        />
                      </FormField>
                      <Button
                        icon={Upload}
                        variant="primary"
                        loading={publishMutation.isPending}
                        onClick={() => publishMutation.mutate(currentVersion)}
                        disabled={publishReason.trim().length === 0}
                      >
                        Publish signed bundle
                      </Button>
                    </div>
                  ) : null}
                  {currentVersion.state === "PUBLISHED" ? (
                    <>
                      <div className="access-published-note">
                        <GitBranch size={16} aria-hidden="true" /> Signed bundle published. Consumer
                        acknowledgements below reflect services that have verified and installed this bundle.
                      </div>
                      <DataTable
                        data={acknowledgements.data ?? []}
                        columns={ackColumns}
                        getRowId={(a) => `${a.consumer_id}/${a.bundle_sequence}`}
                        loading={acknowledgements.isPending}
                        error={acknowledgements.isError ? "Failed to load consumer acknowledgements." : null}
                        onRetry={() => void acknowledgements.refetch()}
                        emptyTitle="No acknowledgements yet"
                        emptyDetail="Waiting for downstream consumers to verify and apply this bundle."
                        searchable={false}
                      />
                    </>
                  ) : null}
                </div>
              ) : null}
            </div>
          )}
        </SectionCard>
      ) : null}

      {activeTab === "audit" ? (
        <DataTable
          title="Catalog & Policy Audit History"
          subtitle="Immutable Authz lifecycle events recorded for draft creation, validation, and bundle publishing."
          data={catalogAudit.data ?? []}
          columns={auditColumns}
          getRowId={(i) => `${i.request_id}/${i.action}/${i.occurred_at}`}
          loading={catalogAudit.isPending}
          error={
            catalogAudit.isError
              ? catalogAudit.error instanceof Error
                ? catalogAudit.error.message
                : "Failed to load audit log."
              : null
          }
          onRetry={() => void catalogAudit.refetch()}
          searchPlaceholder="Search actor, action, reason, or request ID..."
          exportFileName="access-audit-history"
          headerActions={
            <Button icon={RefreshCw} size="sm" onClick={() => void catalogAudit.refetch()}>
              Refresh
            </Button>
          }
        />
      ) : null}
    </div>
  );
}
