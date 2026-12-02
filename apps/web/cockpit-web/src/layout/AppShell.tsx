import { useQueryClient } from "@tanstack/react-query";
import {
  Activity,
  BarChart3,
  Bell,
  Building2,
  Check,
  ChevronDown,
  ChevronRight,
  ClipboardList,
  Code2,
  Database,
  FileClock,
  GitBranch,
  Globe,
  KeyRound,
  LayoutGrid,
  LogOut,
  Menu,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Play,
  RefreshCw,
  Search,
  Settings2,
  Shield,
  SlidersHorizontal,
  Sun,
  Users,
  Workflow,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type PropsWithChildren } from "react";
import { useAuth } from "../auth/AuthContext";
import { IconButton } from "../components/IconButton";
import { Badge } from "../components/ui/Primitives";
import { useToast } from "../components/ui/Toast";
import { useDirectoryLabels } from "../hooks/useDirectoryLabels";
import { useRealtimeStatus } from "../realtime/RealtimeContext";
import { AppLink, navigate, usePathname } from "../routing/router";

const navigation = [
  { section: "Workspace", to: "/portal", label: "Client Portal", icon: Globe, keywords: "portal client cases" },
  { section: "Workspace", to: "/modeler", label: "Modeler", icon: Code2, keywords: "bpmn dmn form studio" },
  { section: "Workspace", to: "/operation", label: "Operation", icon: Workflow, keywords: "instances runtime monitor" },
  { section: "Workspace", to: "/optimize", label: "Optimize", icon: BarChart3, keywords: "analytics kpi dashboard" },
  { section: "Workspace", to: "/tasklist", label: "Tasklist", icon: ClipboardList, keywords: "work items inbox tasks" },
  { section: "Administration", to: "/identity", label: "Identity", icon: Users, keywords: "users attributes roles iam" },
  { section: "Administration", to: "/access", label: "Access", icon: KeyRound, keywords: "policies rbac catalog permissions" },
  { section: "Administration", to: "/task-management", label: "Task Management", icon: Settings2, keywords: "queues assignment rules" },
  { section: "Administration", to: "/foundation", label: "Foundation", icon: LayoutGrid, keywords: "platform services" },
  { section: "Administration", to: "/audit", label: "Audit log", icon: FileClock, keywords: "history events trail" },
  { section: "Administration", to: "/processes", label: "Process explorer", icon: Database, keywords: "query search instances" },
  { section: "Administration", to: "/organizations", label: "Organization tree", icon: GitBranch, keywords: "branches hierarchy org" },
  { section: "Administration", to: "/configuration", label: "Configuration", icon: SlidersHorizontal, keywords: "profiles engine wasm retry" },
  { section: "Administration", to: "/start", label: "Start workflow", icon: Play, keywords: "launch trigger instance" },
];

type ThemeMode = "light" | "dark";

function readInitialTheme(): ThemeMode {
  if (typeof window === "undefined") return "light";
  const saved = window.localStorage.getItem("bpmp-theme");
  return saved === "dark" ? "dark" : "light";
}

function getInitials(label: string): string {
  const cleaned = label.replace(/[^a-zA-Z0-9\s-]/g, "").trim();
  if (!cleaned) return "BP";
  const parts = cleaned.split(/[\s-]+/).filter(Boolean);
  if (parts.length >= 2) return `${parts[0]?.[0] ?? "B"}${parts[1]?.[0] ?? "P"}`.toUpperCase();
  return cleaned.slice(0, 2).toUpperCase();
}

export function AppShell({ children }: PropsWithChildren) {
  const [compact, setCompact] = useState(false);
  const [mobileOpen, setMobileOpen] = useState(false);
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);
  const [cmdkOpen, setCmdkOpen] = useState(false);
  const [cmdkQuery, setCmdkQuery] = useState("");
  const [openMenu, setOpenMenu] = useState<"notifications" | "tenant" | "user" | null>(null);
  const [unreadAlerts, setUnreadAlerts] = useState(2);

  const queryClient = useQueryClient();
  const toast = useToast();
  const { identity, disconnect } = useAuth();
  const { currentTenant, currentActor } = useDirectoryLabels();
  const realtimeStatus = useRealtimeStatus();
  const pathname = usePathname();
  const menuAreaRef = useRef<HTMLDivElement>(null);

  const currentNav = navigation.find((item) => item.to === pathname) ?? navigation[4]!;
  const CurrentIcon = currentNav.icon;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      window.localStorage.setItem("bpmp-theme", theme);
    } catch {
      // ignore storage errors
    }
  }, [theme]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setCmdkOpen((open) => !open);
        setCmdkQuery("");
      } else if (event.key === "Escape") {
        setCmdkOpen(false);
        setOpenMenu(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  useEffect(() => {
    if (!openMenu) return;
    const onMouseDown = (event: MouseEvent) => {
      if (menuAreaRef.current && !menuAreaRef.current.contains(event.target as Node)) {
        setOpenMenu(null);
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [openMenu]);

  useEffect(() => {
    setMobileOpen(false);
  }, [pathname]);

  const cmdkResults = useMemo(() => {
    const q = cmdkQuery.trim().toLowerCase();
    if (!q) return navigation;
    return navigation.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.section.toLowerCase().includes(q) ||
        item.keywords.includes(q),
    );
  }, [cmdkQuery]);

  const realtimePillState =
    realtimeStatus === "connected"
      ? { className: "is-live", label: "Live" }
      : realtimeStatus === "reconnecting" || realtimeStatus === "connecting"
        ? { className: "is-connecting", label: "Connecting" }
        : { className: "is-offline", label: "Offline" };

  function handleGlobalRefresh() {
    void queryClient.invalidateQueries();
    toast.info("Workspace refreshed", "All active data queries are synchronizing.");
  }

  return (
    <div className={`app-shell ${compact ? "app-shell--compact" : ""}`}>
      {mobileOpen ? (
        <div
          className="ui-drawer-backdrop"
          style={{ zIndex: 70 }}
          onClick={() => setMobileOpen(false)}
          aria-hidden="true"
        />
      ) : null}

      <aside className={`sidebar ${mobileOpen ? "is-mobile-open" : ""}`}>
        <div className="brand">
          <span className="brand__mark"><Activity size={18} /></span>
          <strong>BPMP</strong>
          <span>Cockpit</span>
        </div>
        <nav aria-label="Primary">
          {(["Workspace", "Administration"] as const).map((section) => (
            <div className="nav-section" key={section}>
              {!compact ? <div className="nav-section__label">{section}</div> : null}
              {navigation.filter((item) => item.section === section).map(({ to, label, icon: Icon }) => (
                <AppLink
                  key={to}
                  to={to}
                  className={pathname === to ? "active is-active" : undefined}
                  aria-label={label}
                  title={compact ? label : undefined}
                >
                  <Icon size={17} aria-hidden="true" />
                  <span>{label}</span>
                </AppLink>
              ))}
            </div>
          ))}
        </nav>
        <div className="sidebar__footer">
          <IconButton
            icon={compact ? PanelLeftOpen : PanelLeftClose}
            label={compact ? "Expand navigation" : "Collapse navigation"}
            onClick={() => setCompact((value) => !value)}
          />
        </div>
      </aside>

      <main className="main">
        <header className="topbar-v2">
          <div className="topbar-v2__left">
            <button
              type="button"
              className="topbar-v2__icon-btn topbar-v2__mobile-menu"
              aria-label="Open navigation menu"
              onClick={() => setMobileOpen((open) => !open)}
            >
              {mobileOpen ? <X size={16} /> : <Menu size={16} />}
            </button>

            <div className="topbar-v2__breadcrumbs" aria-label="Breadcrumb">
              <span className="topbar-v2__crumb-group">{currentNav.section}</span>
              <ChevronRight size={14} className="topbar-v2__crumb-sep" aria-hidden="true" />
              <span className="topbar-v2__crumb-current">
                <CurrentIcon size={14} aria-hidden="true" />
                <span>{currentNav.label}</span>
              </span>
            </div>
          </div>

          <div className="topbar-v2__center">
            <button
              type="button"
              className="topbar-v2__search-trigger"
              onClick={() => {
                setCmdkOpen(true);
                setCmdkQuery("");
              }}
              aria-label="Open quick command search"
            >
              <Search size={14} aria-hidden="true" />
              <span className="topbar-v2__search-text">Jump to module, policy, user...</span>
              <kbd className="topbar-v2__kbd">Ctrl K</kbd>
            </button>
          </div>

          <div className="topbar-v2__right" ref={menuAreaRef}>
            <span
              className={`topbar-v2__status-pill ${realtimePillState.className}`}
              title={`Realtime SSE stream: ${realtimeStatus}`}
              role="status"
            >
              <span className="topbar-v2__status-dot" aria-hidden="true" />
              <span>{realtimePillState.label}</span>
            </span>

            <button
              type="button"
              className="topbar-v2__icon-btn"
              title="Refresh active data"
              aria-label="Refresh active data"
              onClick={handleGlobalRefresh}
            >
              <RefreshCw size={15} />
            </button>

            <button
              type="button"
              className="topbar-v2__icon-btn"
              title={theme === "dark" ? "Switch to light mode" : "Switch to dark mode"}
              aria-label="Toggle color theme"
              onClick={() => setTheme((prev) => (prev === "dark" ? "light" : "dark"))}
            >
              {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
            </button>

            {/* Notifications popover */}
            <div className="ui-popover-anchor">
              <button
                type="button"
                className="topbar-v2__icon-btn"
                title="Notifications"
                aria-label="Notifications"
                onClick={() => setOpenMenu((m) => (m === "notifications" ? null : "notifications"))}
              >
                <Bell size={15} />
                {unreadAlerts > 0 ? <span className="topbar-v2__badge-dot">{unreadAlerts}</span> : null}
              </button>
              {openMenu === "notifications" ? (
                <div className="ui-popover" style={{ minWidth: 310 }}>
                  <div className="ui-popover__header">
                    <strong>Platform Notifications</strong>
                    {unreadAlerts > 0 ? (
                      <button
                        type="button"
                        className="link-button"
                        style={{ color: "var(--green-600)", fontWeight: 600 }}
                        onClick={() => setUnreadAlerts(0)}
                      >
                        Mark all read
                      </button>
                    ) : null}
                  </div>
                  <div className="ui-popover__body">
                    <div style={{ display: "grid", gap: 4, padding: "6px 8px", borderRadius: 6, background: "var(--surface-subtle)" }}>
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                        <strong style={{ fontSize: 12.5 }}>Realtime Stream</strong>
                        <Badge tone={realtimeStatus === "connected" ? "success" : "warning"}>{realtimeStatus}</Badge>
                      </div>
                      <span style={{ fontSize: 11.5, color: "var(--muted)" }}>
                        SSE event channel synchronized for tenant {currentTenant.label}.
                      </span>
                    </div>
                    <div style={{ display: "grid", gap: 4, padding: "6px 8px", borderRadius: 6, background: "var(--surface-subtle)" }}>
                      <strong style={{ fontSize: 12.5 }}>Identity & Authz Sync</strong>
                      <span style={{ fontSize: 11.5, color: "var(--muted)" }}>
                        Active session authenticated as {currentActor.label}.
                      </span>
                    </div>
                  </div>
                </div>
              ) : null}
            </div>

            {/* Tenant popover */}
            <div className="ui-popover-anchor">
              <button
                type="button"
                className="topbar-v2__tenant-btn"
                title={`Tenant: ${currentTenant.title || currentTenant.label}`}
                onClick={() => setOpenMenu((m) => (m === "tenant" ? null : "tenant"))}
              >
                <Building2 size={14} aria-hidden="true" />
                <span>{currentTenant.label}</span>
                <ChevronDown size={13} aria-hidden="true" />
              </button>
              {openMenu === "tenant" ? (
                <div className="ui-popover">
                  <div className="ui-popover__meta">
                    <strong>{currentTenant.label}</strong>
                    <span>ID: {identity?.tenantId ?? "—"}</span>
                  </div>
                  <div className="ui-popover__body">
                    <button
                      type="button"
                      className="ui-popover__item"
                      onClick={() => {
                        setOpenMenu(null);
                        navigate("/organizations");
                      }}
                    >
                      <GitBranch size={14} />
                      <span>Organization tree</span>
                    </button>
                    <button
                      type="button"
                      className="ui-popover__item"
                      onClick={() => {
                        setOpenMenu(null);
                        navigate("/configuration");
                      }}
                    >
                      <SlidersHorizontal size={14} />
                      <span>Tenant configuration</span>
                    </button>
                  </div>
                </div>
              ) : null}
            </div>

            {/* User profile dropdown */}
            <div className="ui-popover-anchor">
              <button
                type="button"
                className="topbar-v2__user-btn"
                title={`Signed in as: ${currentActor.title || currentActor.label}`}
                onClick={() => setOpenMenu((m) => (m === "user" ? null : "user"))}
              >
                <span className="topbar-v2__avatar">{getInitials(currentActor.label)}</span>
                <span>{currentActor.label}</span>
                <ChevronDown size={13} aria-hidden="true" />
              </button>
              {openMenu === "user" ? (
                <div className="ui-popover">
                  <div className="ui-popover__meta">
                    <strong>{currentActor.label}</strong>
                    <span>Actor ID: {identity?.actorId ?? "—"}</span>
                  </div>
                  <div className="ui-popover__body">
                    <button
                      type="button"
                      className="ui-popover__item"
                      onClick={() => {
                        setOpenMenu(null);
                        navigate("/identity");
                      }}
                    >
                      <Users size={14} />
                      <span>Identity & Attributes</span>
                    </button>
                    <button
                      type="button"
                      className="ui-popover__item"
                      onClick={() => {
                        setOpenMenu(null);
                        navigate("/access");
                      }}
                    >
                      <Shield size={14} />
                      <span>Access policies</span>
                    </button>
                    <button
                      type="button"
                      className="ui-popover__item ui-popover__item--danger"
                      onClick={() => {
                        setOpenMenu(null);
                        disconnect();
                      }}
                    >
                      <LogOut size={14} />
                      <span>Sign out</span>
                    </button>
                  </div>
                </div>
              ) : null}
            </div>
          </div>
        </header>

        <div className="page">{children}</div>
      </main>

      {/* Command Palette (Ctrl+K) */}
      {cmdkOpen ? (
        <div className="cmdk-backdrop" onClick={() => setCmdkOpen(false)}>
          <div
            className="cmdk-dialog"
            role="dialog"
            aria-modal="true"
            aria-label="Command palette"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="cmdk-input-row">
              <Search size={16} />
              <input
                autoFocus
                value={cmdkQuery}
                onChange={(e) => setCmdkQuery(e.target.value)}
                placeholder="Type a module name or keyword (e.g. identity, policy, configuration)..."
              />
              <kbd className="topbar-v2__kbd">ESC</kbd>
            </div>
            <div className="cmdk-list">
              {cmdkResults.map((item) => {
                const Icon = item.icon;
                const isCurrent = item.to === pathname;
                return (
                  <button
                    key={item.to}
                    type="button"
                    className={`cmdk-item ${isCurrent ? "is-active" : ""}`}
                    onClick={() => {
                      navigate(item.to);
                      setCmdkOpen(false);
                    }}
                  >
                    <span className="cmdk-item__left">
                      <Icon size={15} />
                      <span>{item.label}</span>
                    </span>
                    <span className="cmdk-item__group">
                      {isCurrent ? <Check size={14} /> : item.section}
                    </span>
                  </button>
                );
              })}
              {cmdkResults.length === 0 ? (
                <div style={{ padding: "18px 12px", textAlign: "center", fontSize: 13, color: "var(--muted)" }}>
                  No matching pages found.
                </div>
              ) : null}
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
