import { useEffect, useMemo, useState, type ReactNode } from "react";
import {
  buildCaseIntakeUrl,
  persistCaseIntakeLaunchContext,
  type CaseIntakeLaunchContext,
  type PlatformServices,
} from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Chip,
  EmptyState,
  FormControl,
  InputLabel,
  LoadingPanel,
  MenuItem,
  Paper,
  Select,
  Stack,
  TextField,
  Typography,
} from "@ods/shared-ui";

export interface IntakeOfferingVersion {
  id: string;
  version_number: number;
  workflow_type: string;
  workflow_version: string;
  intake_form_key?: string;
  sla_policy_ref?: string;
  intake_mode?: "FEDERATED_MFE" | "BUILTIN_FORM" | "EXTERNAL_URL" | string;
  mfe_remote_name?: string;
  mfe_route_path?: string;
  external_url?: string;
  required_capabilities?: string[];
  icon_key?: string;
  display_order?: number;
  intake_config?: Record<string, unknown>;
  document_requirements?: unknown[];
}

export interface IntakeOffering {
  id: string;
  project_id?: string;
  code: string;
  name: string;
  description?: string;
  category_code?: string;
  status: string;
  active_version?: IntakeOfferingVersion;
}

interface ProjectSummary {
  id: string;
  project_key?: string;
  name: string;
}

function hasOfferingPermission(
  requiredCaps: readonly string[] | undefined,
  session: PlatformServices["session"],
): boolean {
  if (!requiredCaps || requiredCaps.length === 0) return true;
  if (!session) return true;
  const roles = session.roles ?? [];
  if (roles.some((r) => r.toUpperCase() === "ADMIN" || r.toUpperCase() === "SUPER_ADMIN")) {
    return true;
  }
  if (!session.capabilities) return true;
  const granted = new Set(session.capabilities);
  return requiredCaps.every((cap) => granted.has(cap));
}

export function ServiceIntakeCatalog({
  platform,
  onSelectBuiltinOffering,
}: {
  platform: PlatformServices;
  onSelectBuiltinOffering(offering: IntakeOffering): void;
}): ReactNode {
  const [offerings, setOfferings] = useState<IntakeOffering[]>([]);
  const [projects, setProjects] = useState<ProjectSummary[]>([]);
  const [selectedProjectId, setSelectedProjectId] = useState(platform.activeProjectId ?? "");
  const [selectedCategory, setSelectedCategory] = useState("ALL");
  const [search, setSearch] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [launchError, setLaunchError] = useState("");

  const storagePrefix = platform.session
    ? `ods-intake:${platform.session.tenantId}:${platform.session.actorId}`
    : "ods-intake:default";

  const [pinnedIds, setPinnedIds] = useState<string[]>(() => {
    try {
      const raw = window.localStorage.getItem(`${storagePrefix}:pinned`);
      return raw ? (JSON.parse(raw) as string[]) : [];
    } catch {
      return [];
    }
  });

  const [recentIds, setRecentIds] = useState<string[]>(() => {
    try {
      const raw = window.localStorage.getItem(`${storagePrefix}:recent`);
      return raw ? (JSON.parse(raw) as string[]) : [];
    } catch {
      return [];
    }
  });

  useEffect(() => {
    if (platform.activeProjectId !== undefined) {
      setSelectedProjectId(platform.activeProjectId);
    }
  }, [platform.activeProjectId]);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    void Promise.all([
      platform.callApi<{ offerings?: IntakeOffering[] }>({
        method: "GET",
        path: "/v1/service-offerings?status=ACTIVE&limit=100",
      }),
      platform.callApi<{ projects?: ProjectSummary[]; items?: ProjectSummary[] }>({
        method: "GET",
        path: "/v1/authoring/projects?limit=100",
      }),
    ]).then(([offRes, projRes]) => {
      if (!active) return;
      setLoading(false);
      if (!offRes.ok) {
        setError(offRes.problem.detail || offRes.problem.title || "Không thể tải danh mục dịch vụ tạo hồ sơ.");
        return;
      }
      const activeOfferings = (offRes.data.offerings ?? []).filter((o) => o.active_version !== undefined);
      setOfferings(activeOfferings);
      if (projRes.ok) {
        setProjects(projRes.data.projects ?? projRes.data.items ?? []);
      }
    });
    return () => { active = false; };
  }, [platform]);

  const projectMap = useMemo(() => {
    const map = new Map<string, ProjectSummary>();
    for (const p of projects) map.set(p.id, p);
    return map;
  }, [projects]);

  const permittedOfferings = useMemo(
    () => offerings.filter((o) => hasOfferingPermission(o.active_version?.required_capabilities, platform.session)),
    [offerings, platform.session],
  );

  const categories = useMemo(() => {
    const set = new Set<string>();
    for (const o of permittedOfferings) {
      if (o.category_code) set.add(o.category_code);
    }
    return Array.from(set).sort();
  }, [permittedOfferings]);

  const filteredOfferings = useMemo(() => {
    const q = search.trim().toLowerCase();
    return permittedOfferings
      .filter((o) => {
        if (selectedProjectId && (o.project_id ?? "") !== selectedProjectId) return false;
        if (selectedCategory !== "ALL" && (o.category_code ?? "") !== selectedCategory) return false;
        if (!q) return true;
        return (
          o.name.toLowerCase().includes(q)
          || o.code.toLowerCase().includes(q)
          || (o.description ?? "").toLowerCase().includes(q)
          || (o.active_version?.workflow_type ?? "").toLowerCase().includes(q)
        );
      })
      .sort((a, b) => (a.active_version?.display_order ?? 100) - (b.active_version?.display_order ?? 100) || a.name.localeCompare(b.name));
  }, [permittedOfferings, selectedProjectId, selectedCategory, search]);

  const pinnedOfferings = useMemo(
    () => permittedOfferings.filter((o) => pinnedIds.includes(o.id)),
    [permittedOfferings, pinnedIds],
  );

  const recentOfferings = useMemo(
    () => recentIds
      .map((id) => permittedOfferings.find((o) => o.id === id))
      .filter((o): o is IntakeOffering => o !== undefined)
      .slice(0, 4),
    [permittedOfferings, recentIds],
  );

  function togglePin(id: string): void {
    setPinnedIds((prev) => {
      const next = prev.includes(id) ? prev.filter((x) => x !== id) : [id, ...prev];
      try { window.localStorage.setItem(`${storagePrefix}:pinned`, JSON.stringify(next)); } catch { /* ignore */ }
      return next;
    });
  }

  function recordRecent(id: string): void {
    setRecentIds((prev) => {
      const next = [id, ...prev.filter((x) => x !== id)].slice(0, 6);
      try { window.localStorage.setItem(`${storagePrefix}:recent`, JSON.stringify(next)); } catch { /* ignore */ }
      return next;
    });
  }

  function isRemoteAvailable(remoteName?: string): boolean {
    if (!remoteName) return false;
    const remotes = platform.availableRemotes;
    if (!remotes || remotes.length === 0) return true;
    return remotes.some((r) => r.name === remoteName);
  }

  function launchOffering(offering: IntakeOffering, forceBuiltin = false): void {
    setLaunchError("");
    const ver = offering.active_version;
    if (!ver) return;

    recordRecent(offering.id);
    if (offering.project_id) {
      platform.setActiveProjectId?.(offering.project_id);
    }

    const mode = forceBuiltin ? "BUILTIN_FORM" : (ver.intake_mode || "BUILTIN_FORM");

    if (mode === "EXTERNAL_URL") {
      const extUrl = (ver.external_url ?? "").trim();
      if (!extUrl.toLowerCase().startsWith("https://")) {
        setLaunchError(`Dịch vụ "${offering.name}" có URL ngoài không hợp lệ (chỉ chấp nhận HTTPS).`);
        return;
      }
      window.open(extUrl, "_blank", "noopener,noreferrer");
      return;
    }

    if (mode === "FEDERATED_MFE") {
      const remoteName = (ver.mfe_remote_name ?? "").trim();
      const routePath = (ver.mfe_route_path ?? "").trim();
      if (!remoteName || !routePath.startsWith("/")) {
        setLaunchError(`Dịch vụ "${offering.name}" chưa cấu hình đầy đủ MFE Remote / Route Path.`);
        return;
      }
      if (!isRemoteAvailable(remoteName)) {
        setLaunchError(`MFE "${remoteName}" của dịch vụ "${offering.name}" hiện chưa được kích hoạt trong hệ thống hoặc tài khoản chưa có quyền truy cập MFE này.`);
        return;
      }
      const context: CaseIntakeLaunchContext = {
        offeringId: offering.id,
        offeringVersionId: ver.id,
        offeringCode: offering.code,
        offeringName: offering.name,
        projectId: offering.project_id ?? "",
        workflowType: ver.workflow_type,
        workflowVersion: ver.workflow_version,
        mfeRemoteName: remoteName,
        ...(ver.intake_form_key ? { intakeFormKey: ver.intake_form_key } : {}),
        ...(ver.sla_policy_ref ? { slaPolicyRef: ver.sla_policy_ref } : {}),
        ...(ver.intake_config ? { intakeConfig: ver.intake_config } : {}),
        returnTo: "/intake",
      };
      if (platform.launchCaseIntake) {
        platform.launchCaseIntake(context, routePath);
      } else {
        persistCaseIntakeLaunchContext(context);
        platform.navigate(buildCaseIntakeUrl(routePath, context));
      }
      return;
    }

    onSelectBuiltinOffering(offering);
  }

  function renderCard(offering: IntakeOffering): ReactNode {
    const ver = offering.active_version;
    const mode = ver?.intake_mode || "BUILTIN_FORM";
    const remoteReady = mode !== "FEDERATED_MFE" || isRemoteAvailable(ver?.mfe_remote_name);
    const project = offering.project_id ? projectMap.get(offering.project_id) : undefined;
    const isPinned = pinnedIds.includes(offering.id);

    return (
      <Paper
        key={offering.id}
        variant="outlined"
        sx={{
          p: 2,
          borderRadius: 2.5,
          display: "flex",
          flexDirection: "column",
          justifyContent: "space-between",
          gap: 1.5,
          borderColor: remoteReady ? "#dbe5df" : "#f0d4a4",
          bgcolor: remoteReady ? "#ffffff" : "#fffcf5",
          transition: "all 0.15s ease",
          "&:hover": { borderColor: "#146c43", boxShadow: "0 4px 14px rgba(20,108,67,0.08)" },
        }}
      >
        <Stack spacing={1}>
          <Stack direction="row" justifyContent="space-between" alignItems="flex-start" spacing={1}>
            <Box sx={{ minWidth: 0 }}>
              <Typography variant="subtitle1" sx={{ fontWeight: 750, lineHeight: 1.25 }} noWrap title={offering.name}>
                {offering.name}
              </Typography>
              <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
                {offering.code} · v{ver?.version_number ?? 1}
              </Typography>
            </Box>
            <Button
              size="small"
              variant="text"
              color={isPinned ? "warning" : "inherit"}
              aria-label={isPinned ? `Bỏ ghim ${offering.name}` : `Ghim ${offering.name}`}
              onClick={() => togglePin(offering.id)}
              sx={{ minWidth: 32, px: 0.5 }}
            >
              {isPinned ? "★" : "☆"}
            </Button>
          </Stack>

          <Stack direction="row" spacing={0.75} sx={{ flexWrap: "wrap", rowGap: 0.5 }}>
            {project ? <Chip size="small" color="success" variant="outlined" label={project.name} /> : null}
            {offering.category_code ? <Chip size="small" variant="outlined" label={offering.category_code} /> : null}
            {mode === "FEDERATED_MFE" ? (
              <Chip
                size="small"
                color={remoteReady ? "primary" : "warning"}
                variant="outlined"
                label={remoteReady ? `MFE: ${ver?.mfe_remote_name}` : `MFE chưa kích hoạt: ${ver?.mfe_remote_name}`}
              />
            ) : mode === "EXTERNAL_URL" ? (
              <Chip size="small" variant="outlined" label="External HTTPS" />
            ) : (
              <Chip size="small" variant="outlined" label="Form tích hợp" />
            )}
          </Stack>

          <Typography variant="body2" color="text.secondary" sx={{ minHeight: 36 }}>
            {offering.description || `Quy trình ${ver?.workflow_type ?? "—"}@${ver?.workflow_version ?? "1"}`}
          </Typography>
        </Stack>

        <Stack direction="row" spacing={1} justifyContent="space-between" alignItems="center">
          <Button
            size="small"
            variant="contained"
            color="success"
            fullWidth
            disabled={!remoteReady}
            onClick={() => launchOffering(offering)}
          >
            {mode === "FEDERATED_MFE"
              ? "Mở MFE tạo hồ sơ →"
              : mode === "EXTERNAL_URL"
                ? "Mở hệ thống tạo hồ sơ ↗"
                : "Tạo hồ sơ ngay"}
          </Button>
          {mode === "FEDERATED_MFE" && !remoteReady && ver?.intake_form_key ? (
            <Button
              size="small"
              variant="outlined"
              onClick={() => launchOffering(offering, true)}
              sx={{ whiteSpace: "nowrap" }}
            >
              Form dự phòng
            </Button>
          ) : null}
        </Stack>
      </Paper>
    );
  }

  return (
    <Stack spacing={2.5}>
      {error ? <Alert severity="error" onClose={() => setError("")}>{error}</Alert> : null}
      {launchError ? <Alert severity="warning" onClose={() => setLaunchError("")}>{launchError}</Alert> : null}

      <Paper variant="outlined" sx={{ p: 2, borderRadius: 2.5 }}>
        <Stack spacing={1.5}>
          <Stack direction={{ xs: "column", md: "row" }} spacing={1.5} alignItems={{ md: "center" }}>
            <TextField
              size="small"
              label="Tìm kiếm dịch vụ tạo hồ sơ..."
              placeholder="Tên dịch vụ, mã dịch vụ, quy trình..."
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              sx={{ flex: 1 }}
            />
            <FormControl size="small" sx={{ minWidth: 220 }}>
              <InputLabel id="intake-project-filter">Project / Service</InputLabel>
              <Select
                labelId="intake-project-filter"
                label="Project / Service"
                value={selectedProjectId}
                onChange={(e) => setSelectedProjectId(String(e.target.value))}
              >
                <MenuItem value="">Tất cả dịch vụ ({permittedOfferings.length})</MenuItem>
                {projects.map((p) => (
                  <MenuItem key={p.id} value={p.id}>{p.name}</MenuItem>
                ))}
              </Select>
            </FormControl>
          </Stack>

          {categories.length > 0 ? (
            <Stack direction="row" spacing={0.75} sx={{ flexWrap: "wrap", rowGap: 0.75 }}>
              <Chip
                size="small"
                label="Tất cả nhóm"
                color={selectedCategory === "ALL" ? "success" : "default"}
                variant={selectedCategory === "ALL" ? "filled" : "outlined"}
                onClick={() => setSelectedCategory("ALL")}
              />
              {categories.map((cat) => (
                <Chip
                  key={cat}
                  size="small"
                  label={cat}
                  color={selectedCategory === cat ? "success" : "default"}
                  variant={selectedCategory === cat ? "filled" : "outlined"}
                  onClick={() => setSelectedCategory(cat)}
                />
              ))}
            </Stack>
          ) : null}
        </Stack>
      </Paper>

      {loading ? <LoadingPanel label="Đang tải danh mục dịch vụ tạo hồ sơ..." /> : null}

      {!loading && pinnedOfferings.length > 0 && !search.trim() && !selectedProjectId && selectedCategory === "ALL" ? (
        <Box>
          <Typography variant="subtitle2" sx={{ fontWeight: 750, mb: 1.25 }}>
            Dịch vụ đã ghim ({pinnedOfferings.length})
          </Typography>
          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(2, 1fr)", lg: "repeat(3, 1fr)" }, gap: 2 }}>
            {pinnedOfferings.map(renderCard)}
          </Box>
        </Box>
      ) : null}

      {!loading && recentOfferings.length > 0 && !search.trim() && !selectedProjectId && selectedCategory === "ALL" ? (
        <Box>
          <Typography variant="subtitle2" sx={{ fontWeight: 750, mb: 1.25 }}>
            Sử dụng gần đây
          </Typography>
          <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(2, 1fr)", lg: "repeat(4, 1fr)" }, gap: 1.5 }}>
            {recentOfferings.map((o) => (
              <Button
                key={o.id}
                variant="outlined"
                onClick={() => launchOffering(o)}
                sx={{ justifyContent: "space-between", textAlign: "left", py: 1, px: 1.5, borderRadius: 2 }}
              >
                <Typography variant="body2" fontWeight={700} noWrap>{o.name}</Typography>
                <Typography variant="caption" color="text.secondary">→</Typography>
              </Button>
            ))}
          </Box>
        </Box>
      ) : null}

      {!loading ? (
        <Box>
          <Typography variant="subtitle2" sx={{ fontWeight: 750, mb: 1.25 }}>
            Danh mục Dịch vụ Tạo hồ sơ ({filteredOfferings.length})
          </Typography>
          {filteredOfferings.length === 0 ? (
            <EmptyState
              title="Chưa có dịch vụ tạo hồ sơ nào phù hợp"
              detail="Cấu hình và Publish Service Offering trong Studio → Service Offerings để dịch vụ xuất hiện tại đây."
            />
          ) : (
            <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", sm: "repeat(2, 1fr)", lg: "repeat(3, 1fr)" }, gap: 2 }}>
              {filteredOfferings.map(renderCard)}
            </Box>
          )}
        </Box>
      ) : null}
    </Stack>
  );
}
