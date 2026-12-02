import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowLeft,
  ArrowRight,
  ArchiveRestore,
  Code2,
  Cpu,
  FilePlus2,
  GitCompare,
  Layers,
  Plus,
  RefreshCw,
  RotateCcw,
  SlidersHorizontal,
  Trash2,
  Upload,
} from "lucide-react";
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useApi } from "../../api/ApiContext";
import { executeBatch } from "../../api/batch";
import { useAuth } from "../../auth/AuthContext";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { EmptyState, ErrorState, LoadingRows } from "../../components/Feedback";
import { IconButton } from "../../components/IconButton";
import { StatusBadge } from "../../components/StatusBadge";
import { DataTable, type DataTableColumn } from "../../components/ui/DataTable";
import { Badge, FormField } from "../../components/ui/Primitives";
import { useRuntimeConfig } from "../../config/ConfigContext";
import { useDirectoryLabels } from "../../hooks/useDirectoryLabels";
import {
  buildPolicy,
  emptyPolicyForm,
  policyFieldsFor,
  policyToForm,
  type PolicyForm,
} from "./policyForm";
import type {
  ConfigurationProfile,
  ConfigurationOwner,
  ConfigurationScopeType,
  ConfigurationVersion,
} from "./types";

type DialogType =
  | "create"
  | "draft"
  | "publish"
  | "batchPublish"
  | "rollback"
  | "restore"
  | "retire"
  | "diff"
  | null;
const scopeTypes: readonly ConfigurationScopeType[] = [
  "PLATFORM",
  "ENVIRONMENT",
  "TENANT",
  "WORKFLOW_TYPE",
  "WORKFLOW_VERSION",
  "APPROVED_INSTANCE_OVERRIDE",
];
const configurationOwners: readonly ConfigurationOwner[] = [
  "ENGINE",
  "API_GATEWAY",
  "HUMAN_RUNTIME",
  "PROJECTION",
  "GOVERNANCE",
  "CONFIGURATION_SERVICE",
  "COCKPIT_GATEWAY",
  "AUTHZ_CONTROL_PLANE",
];

export function ConfigurationPage() {
  const api = useApi();
  const config = useRuntimeConfig();
  const { identity } = useAuth();
  const queryClient = useQueryClient();
  const [pageTokens, setPageTokens] = useState<string[]>([""]);
  const pageToken = pageTokens.at(-1) ?? "";
  const [selectedProfileId, setSelectedProfileId] = useState("");
  const [dialog, setDialog] = useState<DialogType>(null);
  const [name, setName] = useState("");
  const [owner, setOwner] = useState<ConfigurationOwner>("ENGINE");
  const [scopeType, setScopeType] = useState<ConfigurationScopeType>("TENANT");
  const [scopeReference, setScopeReference] = useState(identity?.tenantId ?? "");
  const [schemaVersion, setSchemaVersion] = useState("1");
  const [policyVersion, setPolicyVersion] = useState("");
  const [reason, setReason] = useState("");
  const [policyForm, setPolicyForm] = useState<PolicyForm>(emptyPolicyForm);
  const [rollbackVersionId, setRollbackVersionId] = useState("");
  const [diffFromVersionId, setDiffFromVersionId] = useState("");
  const [diffToVersionId, setDiffToVersionId] = useState("");
  const [formError, setFormError] = useState("");
  const [notice, setNotice] = useState("");
  const [idempotencyKey, setIdempotencyKey] = useState("");
  const [batchSelectedIds, setBatchSelectedIds] = useState<Set<string>>(new Set());
  const [activePolicyTab, setActivePolicyTab] = useState<string>("general");

  const ownerFields = useMemo(() => policyFieldsFor(owner), [owner]);
  const ownerGroups = useMemo(
    () => [...new Set(ownerFields.map(({ group }) => group))],
    [ownerFields],
  );
  const modalTabs = useMemo(
    () => ["general", ...ownerGroups, "preview"],
    [ownerGroups],
  );
  const activeTabIndex = Math.max(0, modalTabs.indexOf(activePolicyTab));

  const profiles = useQuery({
    queryKey: ["configuration-profiles", identity?.tenantId, pageToken, config.defaultPageSize],
    queryFn: () => api.listConfigurationProfiles(pageToken, config.defaultPageSize),
    enabled: Boolean(identity),
    staleTime: config.staleTimeMs,
    placeholderData: keepPreviousData,
  });

  useEffect(() => {
    const rows = profiles.data?.profiles ?? [];
    if (!rows.some(({ id }) => id === selectedProfileId)) {
      setSelectedProfileId(rows[0]?.id ?? "");
    }
  }, [profiles.data, selectedProfileId]);

  useEffect(() => {
    setBatchSelectedIds(new Set());
  }, [pageToken]);

  const detail = useQuery({
    queryKey: ["configuration-profile", identity?.tenantId, selectedProfileId],
    queryFn: () => api.getConfigurationProfile(selectedProfileId),
    enabled: Boolean(identity && selectedProfileId),
    staleTime: config.staleTimeMs,
  });

  const latestDraft = detail.data?.versions.find(({ status }) => status === "DRAFT");
  const rollbackCandidates = detail.data?.versions.filter(
    ({ status, id }) => status !== "DRAFT" && id !== detail.data.profile.current_published_version_id,
  ) ?? [];

  const createMutation = useMutation({
    mutationFn: (key: string) => api.createConfigurationProfile({
      name: name.trim(),
      owner,
      scope: { type: scopeType, reference: scopeReference.trim() },
      schema_version: positive(schemaVersion, "Schema version"),
      policy_version: policyVersion.trim(),
      reason: reason.trim(),
      values: buildPolicy(policyForm, owner),
    }, key),
    async onSuccess(profile) {
      setSelectedProfileId(profile.id);
      setNotice("Configuration draft created");
      closeDialog();
      await refresh();
    },
  });

  const draftMutation = useMutation({
    mutationFn: (key: string) => {
      if (!detail.data) throw new Error("Configuration is not loaded");
      return api.addConfigurationDraft(detail.data.profile.id, {
        expected_version: detail.data.profile.aggregate_version,
        schema_version: positive(schemaVersion, "Schema version"),
        policy_version: policyVersion.trim(),
        reason: reason.trim(),
        values: buildPolicy(policyForm, detail.data.profile.owner),
      }, key);
    },
    async onSuccess() {
      setNotice("New draft created");
      closeDialog();
      await refresh();
    },
  });

  const publishMutation = useMutation({
    mutationFn: (key: string) => {
      if (!detail.data || !latestDraft) throw new Error("No draft is available");
      return api.publishConfiguration(
        detail.data.profile.id,
        latestDraft.id,
        detail.data.profile.aggregate_version,
        reason.trim(),
        key,
      );
    },
    async onSuccess() {
      setNotice("Configuration published");
      closeDialog();
      await refresh();
    },
  });

  const rollbackMutation = useMutation({
    mutationFn: (key: string) => {
      if (!detail.data || !rollbackVersionId) throw new Error("Rollback version is required");
      return api.rollbackConfiguration(
        detail.data.profile.id,
        rollbackVersionId,
        detail.data.profile.aggregate_version,
        policyVersion.trim(),
        reason.trim(),
        key,
      );
    },
    async onSuccess() {
      setNotice("Rollback published as a new version");
      closeDialog();
      await refresh();
    },
  });

  const restoreMutation = useMutation({
    mutationFn: (key: string) => {
      if (!detail.data || !rollbackVersionId) throw new Error("Restore version is required");
      return api.restoreConfiguration(
        detail.data.profile.id,
        rollbackVersionId,
        detail.data.profile.aggregate_version,
        policyVersion.trim(),
        reason.trim(),
        key,
      );
    },
    async onSuccess() {
      setNotice("Configuration restored as a new immutable version");
      closeDialog();
      await refresh();
    },
  });

  const retireMutation = useMutation({
    mutationFn: (key: string) => {
      if (!detail.data) throw new Error("Configuration is not loaded");
      return api.retireConfiguration(
        detail.data.profile.id,
        detail.data.profile.aggregate_version,
        reason.trim(),
        key,
      );
    },
    async onSuccess() {
      setNotice("Configuration retired");
      closeDialog();
      await refresh();
    },
  });

  const diffMutation = useMutation({
    mutationFn: () => {
      if (!detail.data || !diffFromVersionId || !diffToVersionId) {
        throw new Error("Select two versions");
      }
      return api.diffConfiguration(
        detail.data.profile.id,
        diffFromVersionId,
        diffToVersionId,
      );
    },
  });

  const batchPublishMutation = useMutation({
    mutationFn: async (batchKey: string) => {
      const selected = (profiles.data?.profiles ?? [])
        .filter(({ id, latest }) => batchSelectedIds.has(id) && latest?.status === "DRAFT")
        .map((profile) => ({
          profile,
          versionId: profile.latest!.id,
          idempotencyKey: `${batchKey}:${profile.id}`,
        }));
      if (selected.length === 0) throw new Error("Select at least one draft");
      return executeBatch(
        selected,
        { chunkSize: config.batchChunkSize, concurrency: config.batchConcurrency },
        async ({ profile, versionId, idempotencyKey: key }) => {
          await api.publishConfiguration(
            profile.id,
            versionId,
            profile.aggregate_version,
            reason.trim(),
            key,
          );
        },
      );
    },
    async onSuccess(result) {
      setBatchSelectedIds(new Set(result.failed.map(({ item }) => item.profile.id)));
      setNotice(
        result.failed.length === 0
          ? `${result.succeeded.length} configurations published`
          : `${result.succeeded.length} published, ${result.failed.length} require attention`,
      );
      closeDialog();
      await refresh();
    },
  });

  const activeMutation = createMutation.isPending || draftMutation.isPending ||
    publishMutation.isPending || rollbackMutation.isPending ||
    restoreMutation.isPending || retireMutation.isPending ||
    batchPublishMutation.isPending || diffMutation.isPending;
  const mutationError = createMutation.error ?? draftMutation.error ??
    publishMutation.error ?? rollbackMutation.error ?? restoreMutation.error ??
    retireMutation.error ?? batchPublishMutation.error ?? diffMutation.error;

  function openCreate() {
    resetForm();
    setScopeType("TENANT");
    setScopeReference(identity?.tenantId ?? "");
    setDialog("create");
  }

  function openDraft() {
    const source = detail.data?.versions[0];
    const profileOwner = detail.data?.profile.owner ?? "ENGINE";
    resetForm();
    setOwner(profileOwner);
    if (source) {
      setSchemaVersion(String(source.schema_version));
      setPolicyVersion(source.policy_version);
      setPolicyForm(policyToForm(source.values, profileOwner));
    }
    setDialog("draft");
  }

  function closeDialog() {
    createMutation.reset();
    draftMutation.reset();
    publishMutation.reset();
    rollbackMutation.reset();
    restoreMutation.reset();
    retireMutation.reset();
    diffMutation.reset();
    batchPublishMutation.reset();
    setDialog(null);
    setFormError("");
  }

  function resetForm() {
    setName("");
    setOwner("ENGINE");
    setSchemaVersion("1");
    setPolicyVersion("");
    setReason("");
    setPolicyForm(emptyPolicyForm("ENGINE"));
    setRollbackVersionId("");
    setDiffFromVersionId("");
    setDiffToVersionId("");
    setFormError("");
    setIdempotencyKey("");
  }

  async function refresh() {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["configuration-profiles"] }),
      queryClient.invalidateQueries({ queryKey: ["configuration-profile"] }),
    ]);
  }

  function submitPolicy(event: FormEvent) {
    event.preventDefault();
    try {
      if (!policyVersion.trim() || !reason.trim() || (dialog === "create" && !name.trim())) {
        throw new Error("Profile metadata is required");
      }
      buildPolicy(policyForm, dialog === "draft" ? detail.data?.profile.owner ?? owner : owner);
      setFormError("");
      const key = idempotencyKey || crypto.randomUUID();
      setIdempotencyKey(key);
      if (dialog === "create") createMutation.mutate(key);
      if (dialog === "draft") draftMutation.mutate(key);
    } catch (error) {
      setFormError(error instanceof Error ? error.message : "Invalid configuration");
    }
  }

  function submitTransition(event: FormEvent) {
    event.preventDefault();
    if (!reason.trim()) {
      setFormError("Reason is required");
      return;
    }
    const key = idempotencyKey || crypto.randomUUID();
    setIdempotencyKey(key);
    if (dialog === "publish") publishMutation.mutate(key);
    if (dialog === "batchPublish") batchPublishMutation.mutate(key);
    if (dialog === "rollback") {
      if (!rollbackVersionId || !policyVersion.trim()) {
        setFormError("Version and policy version are required");
        return;
      }
      rollbackMutation.mutate(key);
    }
    if (dialog === "restore") {
      if (!rollbackVersionId || !policyVersion.trim()) {
        setFormError("Version and policy version are required");
        return;
      }
      restoreMutation.mutate(key);
    }
    if (dialog === "retire") retireMutation.mutate(key);
  }

  return (
    <>
      <header className="page-header">
        <div>
          <h1>Configuration</h1>
          <p>{profiles.data?.profiles.length ?? 0} profiles on this page</p>
        </div>
        <div className="header-actions">
          <IconButton
            icon={RefreshCw}
            label="Refresh configuration"
            onClick={() => void refresh()}
            disabled={profiles.isFetching || detail.isFetching}
          />
          <Button
            icon={Upload}
            disabled={batchSelectedIds.size === 0}
            onClick={() => {
              setReason("");
              setDialog("batchPublish");
            }}
          >
            Publish selected ({batchSelectedIds.size})
          </Button>
          <Button icon={Plus} variant="primary" onClick={openCreate}>Create profile</Button>
        </div>
      </header>

      {notice ? (
        <div className="inline-notice" role="status">
          <SlidersHorizontal size={16} />
          <span>{notice}</span>
          <button onClick={() => setNotice("")}>Dismiss</button>
        </div>
      ) : null}

      <div className="configuration-layout">
        <ProfileList
          profiles={profiles.data?.profiles ?? []}
          selectedId={selectedProfileId}
          onSelect={setSelectedProfileId}
          batchSelectedIds={batchSelectedIds}
          onBatchSelectionChange={setBatchSelectedIds}
          loading={profiles.isPending}
          error={profiles.isError}
          retry={() => void profiles.refetch()}
          page={pageTokens.length}
          hasNext={Boolean(profiles.data?.next_page_token)}
          previous={() => setPageTokens((tokens) => tokens.slice(0, -1))}
          next={() => {
            const nextToken = profiles.data?.next_page_token;
            if (nextToken) setPageTokens((tokens) => [...tokens, nextToken]);
          }}
        />

        <section className="table-surface configuration-detail">
          <div className="toolbar" aria-label="Configuration tools">
            <strong>{detail.data?.profile.name ?? "Version history"}</strong>
            <div className="toolbar__spacer" />
            <Button icon={FilePlus2} disabled={!detail.data || Boolean(latestDraft)} onClick={openDraft}>
              New draft
            </Button>
            <Button icon={Upload} disabled={!latestDraft} onClick={() => {
              setReason("");
              setDialog("publish");
            }}>
              Publish
            </Button>
            <Button icon={RotateCcw} disabled={rollbackCandidates.length === 0} onClick={() => {
              setReason("");
              setPolicyVersion("");
              setRollbackVersionId("");
              setDialog("rollback");
            }}>
              Rollback
            </Button>
            <Button icon={ArchiveRestore} disabled={rollbackCandidates.length === 0} onClick={() => {
              setReason("");
              setPolicyVersion("");
              setRollbackVersionId("");
              setDialog("restore");
            }}>
              Restore
            </Button>
            <IconButton
              icon={GitCompare}
              label="Compare versions"
              disabled={(detail.data?.versions.length ?? 0) < 2}
              onClick={() => {
                const versions = detail.data?.versions ?? [];
                setDiffFromVersionId(versions[1]?.id ?? "");
                setDiffToVersionId(versions[0]?.id ?? "");
                diffMutation.reset();
                setDialog("diff");
              }}
            />
            <IconButton
              icon={Trash2}
              label="Retire effective configuration"
              disabled={!detail.data?.profile.current_published_version_id}
              onClick={() => {
                setReason("");
                setDialog("retire");
              }}
            />
          </div>
          {detail.isPending && selectedProfileId ? <LoadingRows /> : null}
          {detail.isError ? (
            <ErrorState message="Configuration history could not be loaded" retry={() => void detail.refetch()} />
          ) : null}
          {detail.data ? <VersionTable versions={detail.data.versions} /> : null}
        </section>
      </div>

      <Dialog
        open={dialog === "create" || dialog === "draft"}
        title={dialog === "create" ? "Create configuration profile" : "Create configuration draft"}
        onClose={closeDialog}
        size="wide"
        footer={
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", width: "100%", gap: 12 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Button
                icon={ArrowLeft}
                size="sm"
                type="button"
                disabled={activeTabIndex <= 0}
                onClick={() => setActivePolicyTab(modalTabs[Math.max(0, activeTabIndex - 1)] ?? "general")}
              >
                Previous
              </Button>
              <Button
                icon={ArrowRight}
                size="sm"
                type="button"
                disabled={activeTabIndex >= modalTabs.length - 1}
                onClick={() => setActivePolicyTab(modalTabs[Math.min(modalTabs.length - 1, activeTabIndex + 1)] ?? "general")}
              >
                Next section
              </Button>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Button type="button" onClick={closeDialog}>Cancel</Button>
              <Button variant="primary" type="submit" form="configuration-policy-form" loading={activeMutation}>
                {activeMutation ? "Saving..." : "Save draft"}
              </Button>
            </div>
          </div>
        }
      >
        <form id="configuration-policy-form" onSubmit={submitPolicy} noValidate style={{ margin: "-16px -22px" }}>
          <div className="ui-tabbed-modal">
            <nav className="ui-tabbed-modal__nav" aria-label="Configuration sections">
              <button
                type="button"
                className={`ui-tabbed-modal__tab ${activePolicyTab === "general" ? "is-active" : ""}`}
                onClick={() => setActivePolicyTab("general")}
              >
                <span className="ui-tabbed-modal__tab-left">
                  <Layers size={14} />
                  <span>General & Scope</span>
                </span>
                <Badge tone="neutral">
                  {[dialog === "create" ? name : "ok", scopeReference, schemaVersion, policyVersion, reason]
                    .filter((v) => String(v).trim().length > 0).length}/5
                </Badge>
              </button>

              {ownerGroups.map((group) => {
                const groupFields = ownerFields.filter((f) => f.group === group);
                const filledCount = groupFields.filter((f) => (policyForm[f.key] ?? "").trim().length > 0).length;
                return (
                  <button
                    key={group}
                    type="button"
                    className={`ui-tabbed-modal__tab ${activePolicyTab === group ? "is-active" : ""}`}
                    onClick={() => setActivePolicyTab(group)}
                  >
                    <span className="ui-tabbed-modal__tab-left">
                      <Cpu size={14} />
                      <span>{group}</span>
                    </span>
                    <Badge tone={filledCount === groupFields.length ? "success" : "neutral"}>
                      {filledCount}/{groupFields.length}
                    </Badge>
                  </button>
                );
              })}

              <button
                type="button"
                className={`ui-tabbed-modal__tab ${activePolicyTab === "preview" ? "is-active" : ""}`}
                onClick={() => setActivePolicyTab("preview")}
              >
                <span className="ui-tabbed-modal__tab-left">
                  <Code2 size={14} />
                  <span>JSON Preview</span>
                </span>
              </button>
            </nav>

            <div className="ui-tabbed-modal__content">
              {activePolicyTab === "general" ? (
                <>
                  <div className="ui-tabbed-modal__section-head">
                    <h3>General & Scope</h3>
                    <p>Identify the target service owner, scope binding, and change metadata for this configuration draft.</p>
                  </div>
                  <div className="ui-form-grid ui-form-grid--2">
                    {dialog === "create" ? (
                      <>
                        <FormField label="Profile name" required>
                          <input
                            className="ui-input"
                            value={name}
                            onChange={(e) => setName(e.target.value)}
                            placeholder="e.g. engine-production-default"
                          />
                        </FormField>
                        <FormField label="Owner" required>
                          <select
                            className="ui-select"
                            value={owner}
                            onChange={(e) => {
                              const nextOwner = e.target.value as ConfigurationOwner;
                              setOwner(nextOwner);
                              setPolicyForm(emptyPolicyForm(nextOwner));
                              setActivePolicyTab("general");
                            }}
                          >
                            {configurationOwners.map((item) => (
                              <option key={item} value={item}>{item}</option>
                            ))}
                          </select>
                        </FormField>
                        <FormField label="Scope type" required>
                          <select
                            className="ui-select"
                            value={scopeType}
                            onChange={(e) => setScopeType(e.target.value as ConfigurationScopeType)}
                          >
                            {scopeTypes.map((item) => (
                              <option key={item} value={item}>{item}</option>
                            ))}
                          </select>
                        </FormField>
                        <FormField label="Scope reference" required hint="Tenant UUID, workflow key, or environment ID.">
                          <input
                            className="ui-input"
                            value={scopeReference}
                            onChange={(e) => setScopeReference(e.target.value)}
                            placeholder="00000000-0000-4000-8000-000000000001"
                          />
                        </FormField>
                      </>
                    ) : null}
                    <FormField label="Schema version" required>
                      <input
                        className="ui-input"
                        type="number"
                        min={1}
                        value={schemaVersion}
                        onChange={(e) => setSchemaVersion(e.target.value)}
                      />
                    </FormField>
                    <FormField label="Policy version" required hint="Semantic or monotonic label (e.g. 1.0.0).">
                      <input
                        className="ui-input"
                        value={policyVersion}
                        onChange={(e) => setPolicyVersion(e.target.value)}
                        placeholder="e.g. 2026.12.1"
                      />
                    </FormField>
                    <FormField label="Change reason" required fullWidth hint="Recorded in the immutable configuration audit trail.">
                      <textarea
                        className="ui-textarea"
                        rows={2}
                        value={reason}
                        onChange={(e) => setReason(e.target.value)}
                        placeholder="Describe why this profile or draft is being created..."
                      />
                    </FormField>
                  </div>
                </>
              ) : activePolicyTab === "preview" ? (
                <>
                  <div className="ui-tabbed-modal__section-head">
                    <h3>Draft Payload Preview</h3>
                    <p>Live JSON snapshot of the configuration values currently entered across all sections.</p>
                  </div>
                  <pre
                    style={{
                      margin: 0,
                      padding: 14,
                      borderRadius: 8,
                      border: "1px solid var(--line)",
                      background: "var(--surface-subtle)",
                      fontSize: 12,
                      overflow: "auto",
                      maxHeight: 360,
                    }}
                  >
                    {JSON.stringify(
                      {
                        name: dialog === "create" ? name : detail.data?.profile.name,
                        owner,
                        scope: { type: scopeType, reference: scopeReference },
                        schema_version: Number(schemaVersion) || schemaVersion,
                        policy_version: policyVersion,
                        reason,
                        policy_fields: policyForm,
                      },
                      null,
                      2,
                    )}
                  </pre>
                </>
              ) : (
                <>
                  <div className="ui-tabbed-modal__section-head">
                    <h3>{activePolicyTab}</h3>
                    <p>Configure {activePolicyTab.toLowerCase()} runtime parameters for {owner}.</p>
                  </div>
                  <div className="ui-form-grid ui-form-grid--2">
                    {ownerFields
                      .filter((field) => field.group === activePolicyTab)
                      .map((field) => {
                        const isText =
                          field.integer === false ||
                          field.key.includes("key_scope") ||
                          field.key.includes("worker_id");
                        const unitMatch = field.label.match(/\(([^)]+)\)$/);
                        const cleanLabel = unitMatch ? field.label.replace(/\s*\([^)]+\)$/, "") : field.label;
                        const unit = unitMatch?.[1] ?? (field.label.toLowerCase().includes("bytes") ? "bytes" : undefined);
                        return (
                          <FormField key={field.key} label={cleanLabel} unit={unit} required>
                            <input
                              className="ui-input"
                              type={isText ? "text" : "number"}
                              min={isText ? undefined : 1}
                              value={policyForm[field.key] ?? ""}
                              onChange={(e) =>
                                setPolicyForm((current) => ({ ...current, [field.key]: e.target.value }))
                              }
                              placeholder={isText ? "Enter value" : "Positive integer"}
                            />
                          </FormField>
                        );
                      })}
                  </div>
                </>
              )}
              <MutationError local={formError} remote={mutationError} />
            </div>
          </div>
        </form>
      </Dialog>

      <Dialog
        open={dialog === "publish" || dialog === "batchPublish" ||
          dialog === "rollback" || dialog === "restore" || dialog === "retire"}
        title={
          dialog === "batchPublish"
            ? `Publish ${batchSelectedIds.size} configurations`
            : dialog === "publish"
              ? "Publish configuration"
              : dialog === "rollback"
                ? "Rollback configuration"
                : dialog === "restore"
                  ? "Restore configuration"
                  : "Retire configuration"
        }
        onClose={closeDialog}
        footer={
          <>
            <Button onClick={closeDialog}>Cancel</Button>
            <Button
              variant="primary"
              type="submit"
              form="configuration-transition-form"
              disabled={activeMutation}
            >
              {activeMutation
                ? "Processing"
                : dialog === "rollback"
                  ? "Rollback"
                  : dialog === "restore"
                    ? "Restore"
                    : dialog === "retire"
                      ? "Retire"
                      : "Publish"}
            </Button>
          </>
        }
      >
        <form id="configuration-transition-form" onSubmit={submitTransition}>
          {dialog === "rollback" || dialog === "restore" ? (
            <div className="field-grid">
              <SelectField
                label="Known version"
                value={rollbackVersionId}
                options={rollbackCandidates.map(({ id, ordinal }) => ({ value: id, label: `Version ${ordinal}` }))}
                onChange={setRollbackVersionId}
              />
              <TextField label="New policy version" value={policyVersion} onChange={setPolicyVersion} />
            </div>
          ) : null}
          <div className="field transition-reason">
            <label htmlFor="configuration-reason">Reason</label>
            <textarea id="configuration-reason" rows={4} value={reason} onChange={(event) => setReason(event.target.value)} required />
          </div>
          <MutationError local={formError} remote={mutationError} />
        </form>
      </Dialog>

      <Dialog
        open={dialog === "diff"}
        title="Compare configuration versions"
        onClose={closeDialog}
        size="wide"
        footer={<Button onClick={closeDialog}>Close</Button>}
      >
        <form
          className="configuration-form"
          onSubmit={(event) => {
            event.preventDefault();
            diffMutation.mutate();
          }}
        >
          <div className="field-grid">
            <SelectField
              label="From version"
              value={diffFromVersionId}
              options={(detail.data?.versions ?? []).map(({ id, ordinal }) => ({
                value: id, label: `Version ${ordinal}`,
              }))}
              onChange={setDiffFromVersionId}
            />
            <SelectField
              label="To version"
              value={diffToVersionId}
              options={(detail.data?.versions ?? []).map(({ id, ordinal }) => ({
                value: id, label: `Version ${ordinal}`,
              }))}
              onChange={setDiffToVersionId}
            />
          </div>
          <Button
            type="submit"
            variant="primary"
            disabled={!diffFromVersionId || !diffToVersionId ||
              diffFromVersionId === diffToVersionId || diffMutation.isPending}
          >
            Compare
          </Button>
          {diffMutation.data ? (
            <div className="table-scroll">
              <table>
                <thead><tr><th>Path</th><th>Before</th><th>After</th></tr></thead>
                <tbody>
                  {diffMutation.data.differences.map((difference) => (
                    <tr key={difference.path}>
                      <td><code>{difference.path}</code></td>
                      <td><code>{JSON.stringify(difference.before)}</code></td>
                      <td><code>{JSON.stringify(difference.after)}</code></td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : null}
          <MutationError local={formError} remote={diffMutation.error} />
        </form>
      </Dialog>
    </>
  );
}

function ProfileList({
  profiles,
  selectedId,
  onSelect,
  batchSelectedIds,
  onBatchSelectionChange,
  loading,
  error,
  retry,
  page,
  hasNext,
  previous,
  next,
}: {
  profiles: ConfigurationProfile[];
  selectedId: string;
  onSelect: (id: string) => void;
  batchSelectedIds: Set<string>;
  onBatchSelectionChange: (ids: Set<string>) => void;
  loading: boolean;
  error: boolean;
  retry: () => void;
  page: number;
  hasNext: boolean;
  previous: () => void;
  next: () => void;
}) {
  const draftProfiles = profiles.filter(({ latest }) => latest?.status === "DRAFT");
  const allDraftsSelected = draftProfiles.length > 0 &&
    draftProfiles.every(({ id }) => batchSelectedIds.has(id));

  function toggleProfile(profile: ConfigurationProfile) {
    const next = new Set(batchSelectedIds);
    if (next.has(profile.id)) next.delete(profile.id);
    else next.add(profile.id);
    onBatchSelectionChange(next);
  }

  return (
    <section className="table-surface configuration-profiles">
      {loading ? <LoadingRows /> : null}
      {error ? <ErrorState message="Configuration profiles could not be loaded" retry={retry} /> : null}
      {!loading && !error && profiles.length === 0 ? (
        <EmptyState title="No configuration profiles" detail="Create the first versioned profile." />
      ) : null}
      {profiles.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead><tr><th className="selection-cell">
              <input
                type="checkbox"
                checked={allDraftsSelected}
                disabled={draftProfiles.length === 0}
                onChange={() => onBatchSelectionChange(
                  allDraftsSelected
                    ? new Set()
                    : new Set(draftProfiles.map(({ id }) => id)),
                )}
                aria-label="Select all drafts on this page"
              />
            </th><th>Profile</th><th>Status</th></tr></thead>
            <tbody>
              {profiles.map((profile) => (
                <tr key={profile.id} className={selectedId === profile.id ? "is-selected" : ""} onClick={() => onSelect(profile.id)}>
                  <td className="selection-cell">
                    <input
                      type="checkbox"
                      checked={batchSelectedIds.has(profile.id)}
                      disabled={profile.latest?.status !== "DRAFT"}
                      onClick={(event) => event.stopPropagation()}
                      onChange={() => toggleProfile(profile)}
                      aria-label={`Select ${profile.name} for publishing`}
                    />
                  </td>
                  <td><strong>{profile.name}</strong><span className="cell-secondary">{formatScope(profile)}</span></td>
                  <td><StatusBadge status={profile.latest?.status ?? "empty"} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <footer className="pagination">
        <span>Page {page}</span>
        <div>
          <IconButton icon={ArrowLeft} label="Previous profiles" disabled={page === 1} onClick={previous} />
          <IconButton icon={ArrowRight} label="Next profiles" disabled={!hasNext} onClick={next} />
        </div>
      </footer>
    </section>
  );
}

function VersionTable({ versions }: { versions: ConfigurationVersion[] }) {
  const { formatActor } = useDirectoryLabels();
  const columns: DataTableColumn<ConfigurationVersion>[] = [
    {
      id: "version",
      header: "Version",
      sortValue: (v) => v.ordinal,
      searchValue: (v) => `v${v.ordinal} ${v.config_version}`,
      accessor: (v) => (
        <div>
          <strong>v{v.ordinal}</strong>
          <span className="cell-secondary mono">{v.config_version}</span>
        </div>
      ),
    },
    {
      id: "policy",
      header: "Policy",
      sortValue: (v) => v.policy_version,
      accessor: (v) => <span>{v.policy_version}</span>,
    },
    {
      id: "status",
      header: "Status",
      sortValue: (v) => v.status,
      accessor: (v) => <StatusBadge status={v.status} />,
    },
    {
      id: "created_by",
      header: "Created by",
      sortValue: (v) => formatActor(v.created_by).label,
      accessor: (v) => {
        const actor = formatActor(v.created_by);
        return <span title={actor.title}>{actor.label}</span>;
      },
    },
    {
      id: "reason",
      header: "Reason",
      sortValue: (v) => v.reason,
      accessor: (v) => <span>{v.reason || "—"}</span>,
    },
  ];
  return (
    <DataTable
      data={versions}
      columns={columns}
      getRowId={(v) => v.id}
      searchPlaceholder="Filter versions by policy, actor, or reason..."
      exportFileName="configuration-versions"
      defaultPageSize={10}
    />
  );
}

function TextField({
  label,
  value,
  onChange,
  type = "text",
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  type?: "text" | "number";
}) {
  const id = `configuration-${label.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-")}`;
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input id={id} type={type} min={type === "number" ? 1 : undefined} value={value} onChange={(event) => onChange(event.target.value)} required />
    </div>
  );
}

function SelectField({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: string;
  options: readonly (string | { value: string; label: string })[];
  onChange: (value: string) => void;
}) {
  const id = `configuration-${label.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-")}`;
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <select id={id} value={value} onChange={(event) => onChange(event.target.value)} required>
        <option value="">Select</option>
        {options.map((option) => {
          const item = typeof option === "string" ? { value: option, label: option } : option;
          return <option key={item.value} value={item.value}>{item.label}</option>;
        })}
      </select>
    </div>
  );
}

function MutationError({ local, remote }: { local: string; remote: Error | null }) {
  const message = local || remote?.message;
  return message ? <div className="form-error" role="alert">{message}</div> : null;
}

function positive(raw: string, label: string): number {
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value <= 0) throw new Error(`${label} must be positive`);
  return value;
}

function formatScope(profile: ConfigurationProfile): string {
  return `${profile.owner.replaceAll("_", " ").toLowerCase()} · ${profile.scope.type.replaceAll("_", " ").toLowerCase()} · ${profile.scope.reference}`;
}
