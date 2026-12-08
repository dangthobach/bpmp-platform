import { useEffect, useMemo, useState, type ReactNode } from "react";
import { createCallApi } from "@ods/call-api";
import {
  buildCaseIntakeUrl,
  persistCaseIntakeLaunchContext,
  readCaseIntakeLaunchContext,
  type CaseIntakeLaunchContext,
  type PlatformServices,
  type PlatformSession,
  type RemoteCatalog,
} from "@ods/mfe-contract";
import { Box, ErrorPanel, LoadingPanel, OdsErrorBoundary, OdsThemeProvider, Page } from "@ods/shared-ui";
import { initializeBrowserTelemetry, recordComponentError, startApiTrace } from "@ods/telemetry";
import { loadShellConfig, type ShellConfig } from "./config";
import { loadCatalog } from "./federation/catalog";
import { createCatalogSignatureVerifier } from "./federation/signature";
import { federationRuntime } from "./federation/runtime";
import { RemoteSlot } from "./federation/RemoteSlot";
import { filterRemotesByCapabilities, navigateShell, resolveRemoteForIntakeLaunch } from "./navigation";
import { WorkspaceSidebar, formatRemoteName } from "./components/WorkspaceSidebar";
import { WorkspaceNavbar, type NavbarProjectOption, type NavbarTenantOption } from "./components/WorkspaceNavbar";

type CatalogState =
  | { status: "loading" }
  | { status: "ready"; catalog: RemoteCatalog }
  | { status: "failed"; error: Error };
type AuthState =
  | { status: "checking" }
  | { status: "authenticated"; session: PlatformSession | null }
  | { status: "failed"; error: Error };

export function App(): ReactNode {
  const [attempt, setAttempt] = useState(0);
  const [bootstrap, setBootstrap] = useState<{ config: ShellConfig; catalog: RemoteCatalog } | null>(null);
  const [state, setState] = useState<CatalogState>({ status: "loading" });
  const [auth, setAuth] = useState<AuthState>({ status: "checking" });
  const [activeRemote, setActiveRemote] = useState("case-mfe");
  const [currentPath, setCurrentPath] = useState(() => window.location.pathname);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [moduleSearch, setModuleSearch] = useState("");
  const [projects, setProjects] = useState<NavbarProjectOption[]>([]);
  const [activeProjectId, setActiveProjectIdState] = useState("");
  const [tenants, setTenants] = useState<NavbarTenantOption[]>([]);
  const [sessionAttempt, setSessionAttempt] = useState(0);
  const config = bootstrap?.config;
  const session = auth.status === "authenticated" ? auth.session : null;
  const setActiveProjectId = (projectId: string) => {
    setActiveProjectIdState(projectId);
    if (session && typeof window !== "undefined") {
      window.localStorage.setItem(`ods-shell:project:${session.tenantId}`, projectId);
    }
  };
  const availableRemotesMemo = useMemo<RemoteCatalog["remotes"]>(() => {
    if (state.status !== "ready") return [];
    const grantedCapabilities = session && Array.isArray(session.capabilities)
      ? new Set(session.capabilities)
      : undefined;
    return filterRemotesByCapabilities(state.catalog.remotes, grantedCapabilities, session?.roles);
  }, [state, session]);

  const launchCaseIntake = (context: CaseIntakeLaunchContext, targetPath: string) => {
    if (context.projectId) {
      setActiveProjectId(context.projectId);
    }
    const targetRemote = resolveRemoteForIntakeLaunch(availableRemotesMemo, targetPath, context.mfeRemoteName);
    if (targetRemote) {
      setActiveRemote(targetRemote.name);
    }
    persistCaseIntakeLaunchContext(context);
    const url = buildCaseIntakeUrl(targetPath, context);
    navigateShell(url);
  };

  const platform = useMemo<PlatformServices>(() => ({
    callApi: createCallApi({
      defaultTimeoutMs: config?.apiTimeoutMs ?? 15_000,
      maxResponseBytes: config?.maxApiResponseBytes ?? 4 * 1024 * 1024,
      ...(config === undefined ? {} : { startTrace: startApiTrace }),
      onProtocolError: (error) => reportError(error, { remote: "shell", phase: "api-protocol" }),
      onEpochStale: () => setSessionAttempt((v) => v + 1),
      onUnauthorized: () => {
        const returnTo = encodeURIComponent(window.location.href);
        window.location.assign(`/auth/oidc/login?return_to=${returnTo}`);
      },
    }),
    navigate: navigateShell,
    reportError,
    session,
    activeProjectId,
    setActiveProjectId,
    availableRemotes: availableRemotesMemo,
    launchCaseIntake,
  }), [config?.apiTimeoutMs, config?.maxApiResponseBytes, session, activeProjectId, availableRemotesMemo]);

  useEffect(() => {
    if (!session) {
      setProjects([]);
      setActiveProjectIdState("");
      return;
    }
    const saved = typeof window !== "undefined" ? (window.localStorage.getItem(`ods-shell:project:${session.tenantId}`) ?? "") : "";
    setActiveProjectIdState(saved);
    let active = true;
    void platform.callApi<{ projects?: NavbarProjectOption[]; items?: NavbarProjectOption[] }>({
      method: "GET",
      path: "/v1/authoring/projects?limit=100",
    }).then((res) => {
      if (!active || !res.ok) return;
      setProjects(res.data.projects ?? res.data.items ?? []);
    });
    void platform.callApi<{ tenants?: NavbarTenantOption[] }>({
      method: "GET",
      path: "/bff/session/tenants",
    }).then((res) => {
      if (!active || !res.ok) return;
      setTenants(res.data.tenants ?? []);
    });
    return () => { active = false; };
  }, [session?.tenantId]);

  const handleSwitchTenant = (targetTenantId: string) => {
    if (!session || targetTenantId === session.tenantId) return;
    setProjects([]);
    setActiveProjectIdState("");
    void platform.callApi({
      method: "POST",
      path: "/bff/session/switch-tenant",
      body: { tenant_id: targetTenantId },
    }).then((res) => {
      if (res.ok) {
        setSessionAttempt((v) => v + 1);
        setAttempt((v) => v + 1);
      }
    });
  };

  useEffect(() => {
    let active = true;
    void fetch("/auth/session", { credentials: "include", cache: "no-store", headers: { Accept: "application/json" } })
      .then(async (response) => {
        if (response.status === 401) {
          const returnTo = encodeURIComponent(window.location.href);
          window.location.assign(`/auth/oidc/login?return_to=${returnTo}`);
          return;
        }
        if (!response.ok) throw new Error(`Session lookup failed (${response.status})`);
        let parsedSession: PlatformSession | null = null;
        try {
          const payload = await response.json() as {
            tenant_id?: unknown;
            tenant_code?: unknown;
            tenant_name?: unknown;
            actor_id?: unknown;
            actor_username?: unknown;
            capabilities?: unknown;
            roles?: unknown;
          };
          if (typeof payload.tenant_id === "string" && typeof payload.actor_id === "string") {
            const capabilities = Array.isArray(payload.capabilities)
              ? payload.capabilities.filter((item): item is string => typeof item === "string")
              : undefined;
            const roles = Array.isArray(payload.roles)
              ? payload.roles.filter((item): item is string => typeof item === "string")
              : undefined;
            parsedSession = {
              tenantId: payload.tenant_id,
              ...(typeof payload.tenant_code === "string" && payload.tenant_code ? { tenantCode: payload.tenant_code } : {}),
              ...(typeof payload.tenant_name === "string" && payload.tenant_name ? { tenantName: payload.tenant_name } : {}),
              actorId: payload.actor_id,
              ...(typeof payload.actor_username === "string" && payload.actor_username ? { actorUsername: payload.actor_username } : {}),
              ...(capabilities !== undefined ? { capabilities } : {}),
              ...(roles !== undefined ? { roles } : {}),
            };
          }
        } catch {
          parsedSession = null;
        }
        if (active) setAuth({ status: "authenticated", session: parsedSession });
      })
      .catch((error: unknown) => {
        if (active) setAuth({ status: "failed", error: error instanceof Error ? error : new Error("Session lookup failed") });
      });
    return () => { active = false; };
  }, [sessionAttempt]);

  useEffect(() => {
    const syncPath = () => setCurrentPath(window.location.pathname);
    window.addEventListener("popstate", syncPath);
    return () => window.removeEventListener("popstate", syncPath);
  }, []);

  useEffect(() => {
    if (auth.status !== "authenticated") return;
    let active = true;
    setState({ status: "loading" });
    setBootstrap(null);
    void loadShellConfig().then(async (loadedConfig) => {
      initializeBrowserTelemetry({
        serviceName: "ods-shell",
        serviceVersion: loadedConfig.shellVersion,
        ...(loadedConfig.telemetryTraceEndpoint === undefined
          ? {}
          : { otlpTraceEndpoint: loadedConfig.telemetryTraceEndpoint }),
      });
      return {
        config: loadedConfig,
        catalog: await loadCatalog(loadedConfig, createCatalogSignatureVerifier(loadedConfig.catalogVerificationKeys)),
      };
    }).then(
      (loaded) => { if (active) { setBootstrap(loaded); setState({ status: "ready", catalog: loaded.catalog }); } },
      (error: unknown) => {
        if (active) setState({ status: "failed", error: error instanceof Error ? error : new Error("catalog failure") });
      },
    );
    return () => { active = false; };
  }, [attempt, auth.status]);

  let content: ReactNode;
  let selectedRemoteName: string | undefined;
  let availableRemotes: RemoteCatalog["remotes"] = [];
  if (auth.status === "checking") {
    content = <Page title="Signing in"><LoadingPanel label="Checking Keycloak session" /></Page>;
  } else if (auth.status === "failed") {
    content = <Page title="Sign in unavailable"><ErrorPanel title="Could not verify your session" detail={auth.error.message} onRetry={() => window.location.reload()} /></Page>;
  } else if (state.status === "loading") {
    content = <Page title="Starting ODS"><LoadingPanel label="Loading application catalog" /></Page>;
  } else if (state.status === "failed") {
    content = <Page title="ODS unavailable"><ErrorPanel title="Application catalog could not be loaded" detail={state.error.message} onRetry={() => setAttempt((value) => value + 1)} /></Page>;
  } else {
    const remotes = availableRemotesMemo;
    availableRemotes = remotes;
    const launchContext = readCaseIntakeLaunchContext();
    const selected = resolveRemoteForIntakeLaunch(remotes, currentPath, launchContext?.mfeRemoteName)
      ?? remotes.find((remote) => remote.name === activeRemote)
      ?? remotes[0];
    selectedRemoteName = selected?.name;
    content = selected && config
      ? <RemoteSlot key={selected.name} entry={selected} runtime={federationRuntime} timeoutMs={config.remoteTimeoutMs} platform={platform} />
      : <Page title="No module"><ErrorPanel title="No modules are configured or permitted for this session" /></Page>;
  }

  const localCasePreview = state.status === "ready" && state.catalog.remotes.some((remote) => remote.name === "case-mfe");
  const notificationRemote = availableRemotes.find((remote) => remote.name === "notification-mfe");
  const isIntakePath = currentPath === "/" || currentPath === "/intake" || currentPath.startsWith("/intake/");
  const activeTitle = isIntakePath
    ? "Tạo hồ sơ"
    : selectedRemoteName === undefined
      ? "Workspace"
      : formatRemoteName(selectedRemoteName);
  const tenantLabel = session
    ? (session.tenantName && session.tenantCode
      ? `${session.tenantName} (${session.tenantCode})`
      : (session.tenantName ?? session.tenantCode ?? `${session.tenantId.slice(0, 8)}…${session.tenantId.slice(-4)}`))
    : undefined;
  const actorLabel = session
    ? (session.actorUsername ?? `${session.actorId.slice(0, 8)}…${session.actorId.slice(-4)}`)
    : undefined;
  return <OdsThemeProvider><Box sx={{ display: "flex", minHeight: "100vh", bgcolor: "#f5f7f5" }}>
    <WorkspaceSidebar
      remotes={availableRemotes}
      filter={moduleSearch}
      activeRemoteName={selectedRemoteName}
      currentPath={currentPath}
      collapsed={sidebarCollapsed}
      workspaceCode={session?.tenantCode ?? "ecmbpm"}
      preferencesKey={session ? `ods-shell:sidebar:${session.tenantId}:${session.actorId}` : "ods-shell:sidebar:v1"}
      onOpenIntake={availableRemotes.some((r) => r.name === "case-mfe") ? () => {
        setActiveRemote("case-mfe");
        navigateShell("/intake");
      } : undefined}
      onOpenNotifications={notificationRemote ? () => {
        setActiveRemote(notificationRemote.name);
        navigateShell(notificationRemote.routeBasePath ?? "/notifications");
      } : undefined}
      intakeActive={isIntakePath}
      onSelect={(remote, targetPath) => {
        setActiveRemote(remote.name);
        const dest = targetPath ?? remote.routeBasePath;
        if (dest !== undefined) navigateShell(dest);
      }}
      onToggleCollapsed={() => setSidebarCollapsed((value) => !value)}
    />
    <Box sx={{ display: "flex", flexDirection: "column", flex: 1, minWidth: 0 }}>
      <WorkspaceNavbar
        title={activeTitle}
        localPreview={localCasePreview}
        canSearchModules={availableRemotes.length > 1}
        moduleSearch={moduleSearch}
        loading={state.status === "loading"}
        sidebarCollapsed={sidebarCollapsed}
        onToggleSidebar={() => setSidebarCollapsed((value) => !value)}
        tenantLabel={tenantLabel}
        tenantTitle={session ? `${tenantLabel} · ${session.tenantId}` : undefined}
        tenants={tenants}
        activeTenantId={session?.tenantId}
        onSwitchTenant={handleSwitchTenant}
        actorLabel={actorLabel}
        actorTitle={session ? `${actorLabel} · ${session.actorId}` : undefined}
        projects={projects}
        activeProjectId={activeProjectId}
        onSelectProject={setActiveProjectId}
        onModuleSearch={setModuleSearch}
        onRefresh={() => setAttempt((value) => value + 1)}
        onOpenNotifications={notificationRemote ? () => {
          setActiveRemote(notificationRemote.name);
          navigateShell(notificationRemote.routeBasePath ?? "/notifications");
        } : undefined}
        onLogout={session ? () => {
          void platform.callApi({ method: "POST", path: "/auth/session/logout" })
            .finally(() => { window.location.assign("/auth/oidc/login"); });
        } : undefined}
      />
      <Box component="main" sx={{ minWidth: 0, flex: 1 }}>
        <OdsErrorBoundary fallbackTitle="Không thể hiển thị phân hệ">
          {content}
        </OdsErrorBoundary>
      </Box>
    </Box>
  </Box></OdsThemeProvider>;
}

function reportError(error: unknown, context: { remote: string; phase: string }): void {
  void error;
  recordComponentError(context);
}
