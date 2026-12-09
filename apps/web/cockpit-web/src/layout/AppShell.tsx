import { useQueryClient } from "@tanstack/react-query";
import {
  BarChart3,
  Bell,
  Building2,
  Check,
  ChevronDown,
  ChevronRight,
  ClipboardList,
  Clock3,
  Code2,
  Database,
  FileClock,
  Folder,
  GitBranch,
  Globe,
  Home,
  KeyRound,
  Layers,
  LayoutGrid,
  LogOut,
  Megaphone,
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
  Star,
  Sun,
  Users,
  Workflow,
  X,
  type LucideIcon,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type PropsWithChildren } from "react";
import { useAuth } from "../auth/AuthContext";
import { Badge } from "../components/ui/Primitives";
import { useToast } from "../components/ui/Toast";
import { useDirectoryLabels } from "../hooks/useDirectoryLabels";
import { useRealtimeStatus } from "../realtime/RealtimeContext";
import { navigate, usePathname } from "../routing/router";
import "../styles/ops-shell.css";

type GroupId = "workspace" | "foundation" | "observability";
type Workspace = "business" | "admin";

interface NavItem {
  to: string;
  label: string;
  description: string;
  icon: LucideIcon;
  group: GroupId;
  workspace: Workspace;
  keywords: string;
}

interface NavGroup {
  id: GroupId;
  label: string;
  layout: "tiles" | "list";
}

const groups: NavGroup[] = [
  { id: "workspace", label: "Nghiệp vụ", layout: "tiles" },
  { id: "foundation", label: "Foundation Services", layout: "tiles" },
  { id: "observability", label: "Giám sát & Vận hành", layout: "list" },
];

const navigation: NavItem[] = [
  { to: "/portal", label: "Client Portal", description: "Cổng khách hàng & cán bộ nghiệp vụ", icon: Globe, group: "workspace", workspace: "business", keywords: "portal client cases ho so" },
  { to: "/tasklist", label: "Tasklist", description: "Xử lý tác vụ: claim, approve, delegate", icon: ClipboardList, group: "workspace", workspace: "business", keywords: "work items inbox tasks tac vu" },
  { to: "/start", label: "Tạo hồ sơ", description: "Khởi tạo quy trình mới", icon: Play, group: "workspace", workspace: "business", keywords: "start launch trigger instance tao ho so" },
  { to: "/modeler", label: "Modeler", description: "Thiết kế BPMN, DMN & Form", icon: Code2, group: "workspace", workspace: "admin", keywords: "bpmn dmn form studio thiet ke" },
  { to: "/operation", label: "Operation", description: "Vận hành & quản lý instance", icon: Workflow, group: "workspace", workspace: "admin", keywords: "instances runtime monitor van hanh" },
  { to: "/optimize", label: "Optimize", description: "Báo cáo, KPI & heatmap", icon: BarChart3, group: "workspace", workspace: "admin", keywords: "analytics kpi dashboard bao cao" },
  { to: "/identity", label: "Identity", description: "Người dùng & thuộc tính", icon: Users, group: "foundation", workspace: "admin", keywords: "users attributes roles iam nguoi dung" },
  { to: "/access", label: "Access", description: "Chính sách RBAC/ABAC", icon: KeyRound, group: "foundation", workspace: "admin", keywords: "policies rbac catalog permissions phan quyen" },
  { to: "/task-management", label: "Task Mgmt", description: "Queue & quy tắc phân công", icon: Settings2, group: "foundation", workspace: "admin", keywords: "queues assignment rules phan cong" },
  { to: "/foundation", label: "Foundation", description: "Dịch vụ nền tảng dùng chung", icon: LayoutGrid, group: "foundation", workspace: "admin", keywords: "platform services nen tang" },
  { to: "/organizations", label: "Tổ chức", description: "Cây tổ chức & chi nhánh", icon: GitBranch, group: "foundation", workspace: "admin", keywords: "branches hierarchy org to chuc" },
  { to: "/configuration", label: "Cấu hình", description: "Profile engine, WASM, retry", icon: SlidersHorizontal, group: "foundation", workspace: "admin", keywords: "profiles engine wasm retry cau hinh" },
  { to: "/processes", label: "Process explorer", description: "Truy vấn instance nâng cao", icon: Database, group: "observability", workspace: "admin", keywords: "query search instances truy van" },
  { to: "/audit", label: "Audit log", description: "Nhật ký sự kiện & truy vết", icon: FileClock, group: "observability", workspace: "admin", keywords: "history events trail nhat ky" },
];

const PIN_KEY = "bpmp-ops-pinned";
const RECENT_KEY = "bpmp-ops-recent";
const COLLAPSED_GROUPS_KEY = "bpmp-ops-collapsed-groups";

type ThemeMode = "light" | "dark";

function readJson<T>(key: string, fallback: T): T {
  if (typeof window === "undefined") return fallback;
  try {
    const raw = window.localStorage.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

function writeJson(key: string, value: unknown) {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // ignore storage errors
  }
}

function readInitialTheme(): ThemeMode {
  if (typeof window === "undefined") return "light";
  return window.localStorage.getItem("bpmp-theme") === "dark" ? "dark" : "light";
}

function getInitials(label: string): string {
  const cleaned = label.replace(/[^a-zA-Z0-9\s._-]/g, "").trim();
  if (!cleaned) return "BP";
  const parts = cleaned.split(/[\s._-]+/).filter(Boolean);
  if (parts.length >= 2) return `${parts[0]?.[0] ?? "B"}${parts[1]?.[0] ?? "P"}`.toUpperCase();
  return cleaned.slice(0, 2).toUpperCase();
}

export function AppShell({ children }: PropsWithChildren) {
  const [compact, setCompact] = useState(false);
  const [mobileOpen, setMobileOpen] = useState(false);
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);
  const [cmdkOpen, setCmdkOpen] = useState(false);
  const [cmdkQuery, setCmdkQuery] = useState("");
  const [cmdkIndex, setCmdkIndex] = useState(0);
  const [navFilter, setNavFilter] = useState("");
  const [navSearchOpen, setNavSearchOpen] = useState(false);
  const [openMenu, setOpenMenu] = useState<"notifications" | "tenant" | "user" | "recent" | null>(null);
  const [unreadAlerts, setUnreadAlerts] = useState(2);
  const [pinned, setPinned] = useState<string[]>(() => readJson(PIN_KEY, ["/tasklist", "/identity"]));
  const [recent, setRecent] = useState<string[]>(() => readJson(RECENT_KEY, []));
  const [collapsedGroups, setCollapsedGroups] = useState<GroupId[]>(() => readJson(COLLAPSED_GROUPS_KEY, []));
  const [pinnedOpen, setPinnedOpen] = useState(true);

  const queryClient = useQueryClient();
  const toast = useToast();
  const { identity, disconnect } = useAuth();
  const { currentTenant, currentActor } = useDirectoryLabels();
  const realtimeStatus = useRealtimeStatus();
  const pathname = usePathname();
  const headerMenuRef = useRef<HTMLDivElement>(null);
  const footerMenuRef = useRef<HTMLDivElement>(null);
  const navSearchRef = useRef<HTMLInputElement>(null);

  const currentNav = navigation.find((item) => item.to === pathname) ?? navigation[1]!;
  const currentGroup = groups.find((group) => group.id === currentNav.group)!;
  const activeWorkspace = currentNav.workspace;
  const tenantCode = identity?.tenantCode || currentTenant.label;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      window.localStorage.setItem("bpmp-theme", theme);
    } catch {
      // ignore storage errors
    }
  }, [theme]);

  useEffect(() => writeJson(PIN_KEY, pinned), [pinned]);
  useEffect(() => writeJson(COLLAPSED_GROUPS_KEY, collapsedGroups), [collapsedGroups]);

  useEffect(() => {
    setMobileOpen(false);
    setRecent((prev) => {
      const next = [currentNav.to, ...prev.filter((to) => to !== currentNav.to)].slice(0, 6);
      writeJson(RECENT_KEY, next);
      return next;
    });
  }, [currentNav.to]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setCmdkOpen((open) => !open);
        setCmdkQuery("");
        setCmdkIndex(0);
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
      const target = event.target as Node;
      if (headerMenuRef.current?.contains(target) || footerMenuRef.current?.contains(target)) return;
      setOpenMenu(null);
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [openMenu]);

  useEffect(() => {
    if (navSearchOpen) navSearchRef.current?.focus();
  }, [navSearchOpen]);

  const filteredNav = useMemo(() => {
    const q = navFilter.trim().toLowerCase();
    if (!q) return navigation;
    return navigation.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.keywords.includes(q),
    );
  }, [navFilter]);

  const cmdkResults = useMemo(() => {
    const q = cmdkQuery.trim().toLowerCase();
    if (!q) {
      const recentItems = recent
        .map((to) => navigation.find((item) => item.to === to))
        .filter((item): item is NavItem => Boolean(item));
      const rest = navigation.filter((item) => !recent.includes(item.to));
      return [...recentItems, ...rest];
    }
    return navigation.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.keywords.includes(q),
    );
  }, [cmdkQuery, recent]);

  const pinnedItems = pinned
    .map((to) => navigation.find((item) => item.to === to))
    .filter((item): item is NavItem => Boolean(item));
  const recentItems = recent
    .map((to) => navigation.find((item) => item.to === to))
    .filter((item): item is NavItem => Boolean(item));

  const realtimePillState =
    realtimeStatus === "connected"
      ? { className: "is-live", label: "Live" }
      : realtimeStatus === "reconnecting" || realtimeStatus === "connecting"
        ? { className: "is-connecting", label: "Đang kết nối" }
        : { className: "is-offline", label: "Offline" };

  function togglePin(to: string) {
    setPinned((prev) => {
      const isPinned = prev.includes(to);
      const label = navigation.find((item) => item.to === to)?.label ?? to;
      toast.info(isPinned ? "Đã bỏ ghim" : "Đã ghim", label);
      return isPinned ? prev.filter((value) => value !== to) : [...prev, to];
    });
  }

  function toggleGroup(id: GroupId) {
    setCollapsedGroups((prev) => (prev.includes(id) ? prev.filter((value) => value !== id) : [...prev, id]));
  }

  function go(to: string) {
    navigate(to);
    setOpenMenu(null);
  }

  function switchWorkspace(workspace: Workspace) {
    if (workspace === activeWorkspace) return;
    const lastInWorkspace = recentItems.find((item) => item.workspace === workspace);
    go(lastInWorkspace?.to ?? (workspace === "business" ? "/portal" : "/modeler"));
  }

  function handleGlobalRefresh() {
    void queryClient.invalidateQueries();
    toast.info("Đã làm mới", "Toàn bộ dữ liệu đang được đồng bộ lại.");
  }

  function runCmdk(item: NavItem | undefined) {
    if (!item) return;
    go(item.to);
    setCmdkOpen(false);
  }

  const roleLabel = identity?.actorUsername ? "Tenant Admin" : "Người dùng";

  return (
    <div className={`ops-shell ${compact ? "ops-shell--compact" : ""}`}>
      {mobileOpen ? <div className="ops-backdrop" onClick={() => setMobileOpen(false)} aria-hidden="true" /> : null}

      <aside className={`ops-sidebar ${mobileOpen ? "is-mobile-open" : ""}`} aria-label="Điều hướng chính">
        <div className="ops-brand">
          <span className="ops-brand__mark" aria-hidden="true">
            <Settings2 size={20} />
          </span>
          {!compact ? (
            <div className="ops-brand__text">
              <strong>
                OPS <span>Portal</span>
              </strong>
              <small>Smart Operations, Swift Acceleration</small>
            </div>
          ) : null}
          {!compact ? (
            <button
              type="button"
              className="ops-icon-ghost"
              aria-label="Tìm module"
              title="Tìm module"
              onClick={() => {
                setNavSearchOpen((open) => !open);
                if (navSearchOpen) setNavFilter("");
              }}
            >
              {navSearchOpen ? <X size={16} /> : <Search size={16} />}
            </button>
          ) : null}
        </div>

        {navSearchOpen && !compact ? (
          <div className="ops-nav-search">
            <Search size={14} aria-hidden="true" />
            <input
              ref={navSearchRef}
              value={navFilter}
              onChange={(event) => setNavFilter(event.target.value)}
              placeholder="Lọc module..."
              aria-label="Lọc module"
              onKeyDown={(event) => {
                if (event.key === "Enter" && filteredNav[0]) go(filteredNav[0].to);
              }}
            />
            {navFilter ? <span className="ops-nav-search__count">{filteredNav.length}</span> : null}
          </div>
        ) : null}

        <div className="ops-sidebar__scroll">
          {!compact && pinnedItems.length > 0 && !navFilter ? (
            <section className="ops-pinned">
              <button type="button" className="ops-pinned__header" onClick={() => setPinnedOpen((open) => !open)}>
                <span>
                  <Star size={13} className="ops-star is-on" aria-hidden="true" />
                  Đã ghim ({pinnedItems.length})
                </span>
                <ChevronDown size={14} className={pinnedOpen ? "" : "is-rotated"} aria-hidden="true" />
              </button>
              {pinnedOpen ? (
                <div className="ops-pinned__chips">
                  {pinnedItems.map((item) => {
                    const Icon = item.icon;
                    return (
                      <button
                        key={item.to}
                        type="button"
                        className={`ops-chip ${pathname === item.to ? "is-active" : ""}`}
                        onClick={() => go(item.to)}
                        title={item.description}
                      >
                        <Icon size={13} aria-hidden="true" />
                        <span>{item.label}</span>
                      </button>
                    );
                  })}
                </div>
              ) : null}
            </section>
          ) : null}

          {groups.map((group) => {
            const items = filteredNav.filter((item) => item.group === group.id);
            if (items.length === 0) return null;
            const collapsed = collapsedGroups.includes(group.id) && !navFilter;
            return (
              <section key={group.id} className="ops-group">
                {!compact ? (
                  <button
                    type="button"
                    className="ops-group__header"
                    onClick={() => toggleGroup(group.id)}
                    aria-expanded={!collapsed}
                  >
                    <span>
                      <Folder size={15} aria-hidden="true" />
                      {group.label}
                    </span>
                    <ChevronDown size={14} className={collapsed ? "is-rotated" : ""} aria-hidden="true" />
                  </button>
                ) : (
                  <div className="ops-group__divider" />
                )}
                {!collapsed ? (
                  <div className={compact ? "ops-compact-list" : group.layout === "tiles" ? "ops-tiles" : "ops-list"}>
                    {items.map((item) => {
                      const Icon = item.icon;
                      const active = pathname === item.to;
                      const isPinned = pinned.includes(item.to);
                      if (compact) {
                        return (
                          <button
                            key={item.to}
                            type="button"
                            className={`ops-compact-item ${active ? "is-active" : ""}`}
                            onClick={() => go(item.to)}
                            title={`${item.label} — ${item.description}`}
                            aria-label={item.label}
                          >
                            <Icon size={18} aria-hidden="true" />
                          </button>
                        );
                      }
                      if (group.layout === "list") {
                        return (
                          <div key={item.to} className={`ops-list-item ${active ? "is-active" : ""}`}>
                            <button type="button" className="ops-list-item__main" onClick={() => go(item.to)} title={item.description}>
                              <Icon size={16} aria-hidden="true" />
                              <span>{item.label}</span>
                            </button>
                            <button
                              type="button"
                              className="ops-pin-btn"
                              aria-label={isPinned ? `Bỏ ghim ${item.label}` : `Ghim ${item.label}`}
                              onClick={() => togglePin(item.to)}
                            >
                              <Star size={14} className={`ops-star ${isPinned ? "is-on" : ""}`} />
                            </button>
                          </div>
                        );
                      }
                      return (
                        <div key={item.to} className={`ops-tile ${active ? "is-active" : ""}`}>
                          <button
                            type="button"
                            className="ops-tile__main"
                            onClick={() => go(item.to)}
                            title={item.description}
                            aria-current={active ? "page" : undefined}
                          >
                            <span className="ops-tile__icon">
                              <Icon size={17} aria-hidden="true" />
                            </span>
                            <span className="ops-tile__label">{item.label}</span>
                          </button>
                          <button
                            type="button"
                            className="ops-pin-btn ops-tile__pin"
                            aria-label={isPinned ? `Bỏ ghim ${item.label}` : `Ghim ${item.label}`}
                            onClick={() => togglePin(item.to)}
                          >
                            <Star size={14} className={`ops-star ${isPinned ? "is-on" : ""}`} />
                          </button>
                        </div>
                      );
                    })}
                  </div>
                ) : null}
              </section>
            );
          })}
          {filteredNav.length === 0 ? <p className="ops-empty">Không tìm thấy module phù hợp.</p> : null}
        </div>

        <div className="ops-sidebar__footer" ref={footerMenuRef}>
          <div className="ops-popover-anchor">
            <button
              type="button"
              className="ops-footer-item"
              onClick={() => setOpenMenu((menu) => (menu === "recent" ? null : "recent"))}
              title="Gần đây"
            >
              <Clock3 size={16} aria-hidden="true" />
              {!compact ? <span>Gần đây</span> : null}
              {!compact ? <ChevronRight size={14} className="ops-footer-item__end" aria-hidden="true" /> : null}
            </button>
            {openMenu === "recent" ? (
              <div className="ops-popover ops-popover--side">
                <div className="ops-popover__title">Truy cập gần đây</div>
                {recentItems.length === 0 ? <p className="ops-empty">Chưa có lịch sử.</p> : null}
                {recentItems.map((item) => {
                  const Icon = item.icon;
                  return (
                    <button key={item.to} type="button" className="ops-popover__item" onClick={() => go(item.to)}>
                      <Icon size={14} aria-hidden="true" />
                      <span>{item.label}</span>
                      {item.to === pathname ? <Check size={14} className="ops-popover__check" /> : null}
                    </button>
                  );
                })}
              </div>
            ) : null}
          </div>
          <button
            type="button"
            className="ops-footer-item"
            onClick={() => setOpenMenu((menu) => (menu === "tenant" ? null : "tenant"))}
            title={`Workspace: ${currentTenant.title || tenantCode}`}
          >
            <LayoutGrid size={16} aria-hidden="true" />
            {!compact ? <span>Workspace</span> : null}
            {!compact ? <code className="ops-footer-item__end ops-tenant-code">{tenantCode}</code> : null}
          </button>
          <button
            type="button"
            className="ops-footer-item"
            onClick={() => setOpenMenu((menu) => (menu === "notifications" ? null : "notifications"))}
            title="Thông báo chung"
          >
            <Megaphone size={16} aria-hidden="true" />
            {!compact ? <span>Thông báo chung</span> : null}
            {unreadAlerts > 0 ? <span className="ops-count">{unreadAlerts}</span> : null}
          </button>
          <button
            type="button"
            className="ops-footer-item ops-footer-item--muted"
            onClick={() => setCompact((value) => !value)}
            title={compact ? "Mở rộng thanh menu" : "Thu gọn thanh menu"}
          >
            {compact ? <PanelLeftOpen size={16} /> : <PanelLeftClose size={16} />}
            {!compact ? <span>Thu gọn</span> : null}
          </button>
        </div>
      </aside>

      <main className="ops-main">
        <header className="ops-header" ref={headerMenuRef}>
          <div className="ops-header__left">
            <button
              type="button"
              className="ops-hbtn ops-header__mobile"
              aria-label="Mở menu"
              onClick={() => setMobileOpen((open) => !open)}
            >
              {mobileOpen ? <X size={16} /> : <Menu size={16} />}
            </button>
            <nav className="ops-crumbs" aria-label="Breadcrumb">
              <button type="button" className="ops-crumb" onClick={() => go("/portal")}>
                <Home size={13} aria-hidden="true" />
                <span>Trang chủ</span>
              </button>
              <ChevronRight size={13} className="ops-crumb-sep" aria-hidden="true" />
              <div className="ops-popover-anchor">
                <button
                  type="button"
                  className="ops-crumb ops-crumb--tenant"
                  onClick={() => setOpenMenu((menu) => (menu === "tenant" ? null : "tenant"))}
                >
                  <Building2 size={13} aria-hidden="true" />
                  <span>{tenantCode}</span>
                  <ChevronDown size={12} aria-hidden="true" />
                </button>
                {openMenu === "tenant" ? (
                  <div className="ops-popover">
                    <div className="ops-popover__title">Tổ chức / Tenant</div>
                    <div className="ops-popover__meta">
                      <strong>{currentTenant.label}</strong>
                      <span>{identity?.tenantId ?? "—"}</span>
                    </div>
                    <button type="button" className="ops-popover__item" onClick={() => go("/organizations")}>
                      <GitBranch size={14} />
                      <span>Cây tổ chức</span>
                    </button>
                    <button type="button" className="ops-popover__item" onClick={() => go("/configuration")}>
                      <SlidersHorizontal size={14} />
                      <span>Cấu hình tenant</span>
                    </button>
                  </div>
                ) : null}
              </div>
              <ChevronRight size={13} className="ops-crumb-sep" aria-hidden="true" />
              <span className="ops-crumb ops-crumb--static">{currentGroup.label}</span>
              <ChevronRight size={13} className="ops-crumb-sep" aria-hidden="true" />
              <span className="ops-crumb ops-crumb--active" aria-current="page">
                <currentNav.icon size={13} aria-hidden="true" />
                <span>{currentNav.label}</span>
              </span>
            </nav>
          </div>

          <div className="ops-header__right">
            <div className="ops-segment" role="group" aria-label="Không gian làm việc">
              <button
                type="button"
                className={activeWorkspace === "business" ? "is-business" : ""}
                onClick={() => switchWorkspace("business")}
                title="Không gian nghiệp vụ: Client Portal, Tasklist, Tạo hồ sơ"
              >
                <Building2 size={13} aria-hidden="true" />
                <span>Nghiệp vụ</span>
              </button>
              <button
                type="button"
                className={activeWorkspace === "admin" ? "is-admin" : ""}
                onClick={() => switchWorkspace("admin")}
                title="Quản trị hệ thống, Modeler & DevOps"
              >
                <Layers size={13} aria-hidden="true" />
                <span>Quản trị</span>
              </button>
            </div>

            <button
              type="button"
              className="ops-search-trigger"
              onClick={() => {
                setCmdkOpen(true);
                setCmdkQuery("");
                setCmdkIndex(0);
              }}
              aria-label="Mở tìm kiếm nhanh"
            >
              <Search size={14} aria-hidden="true" />
              <span>Tìm module, tác vụ...</span>
              <kbd>Ctrl K</kbd>
            </button>

            <span className={`ops-live ${realtimePillState.className}`} title={`Realtime SSE: ${realtimeStatus}`} role="status">
              <span className="ops-live__dot" aria-hidden="true" />
              <span>{realtimePillState.label}</span>
            </span>

            <button type="button" className="ops-hbtn" title="Làm mới dữ liệu" aria-label="Làm mới dữ liệu" onClick={handleGlobalRefresh}>
              <RefreshCw size={15} />
            </button>

            <div className="ops-popover-anchor">
              <button
                type="button"
                className="ops-hbtn"
                title="Thông báo vận hành"
                aria-label="Thông báo vận hành"
                onClick={() => setOpenMenu((menu) => (menu === "notifications" ? null : "notifications"))}
              >
                <Bell size={15} />
                {unreadAlerts > 0 ? <span className="ops-hbtn__dot" /> : null}
              </button>
              {openMenu === "notifications" ? (
                <div className="ops-popover ops-popover--right ops-popover--wide">
                  <div className="ops-popover__head">
                    <strong>Thông báo vận hành</strong>
                    {unreadAlerts > 0 ? (
                      <button type="button" className="ops-link" onClick={() => setUnreadAlerts(0)}>
                        Đã đọc tất cả
                      </button>
                    ) : null}
                  </div>
                  <div className={`ops-note ${realtimeStatus === "connected" ? "ops-note--ok" : "ops-note--warn"}`}>
                    <div className="ops-note__row">
                      <strong>Kênh realtime</strong>
                      <Badge tone={realtimeStatus === "connected" ? "success" : "warning"}>{realtimeStatus}</Badge>
                    </div>
                    <span>Luồng sự kiện SSE cho tenant {currentTenant.label}.</span>
                  </div>
                  <div className="ops-note ops-note--ok">
                    <strong>Phiên đăng nhập hợp lệ</strong>
                    <span>Đã xác thực với tư cách {currentActor.label}.</span>
                  </div>
                </div>
              ) : null}
            </div>

            <button
              type="button"
              className="ops-hbtn"
              title={theme === "dark" ? "Chế độ sáng" : "Chế độ tối"}
              aria-label="Đổi giao diện sáng/tối"
              onClick={() => setTheme((prev) => (prev === "dark" ? "light" : "dark"))}
            >
              {theme === "dark" ? <Sun size={15} className="ops-sun" /> : <Moon size={15} />}
            </button>

            <span className="ops-vsep" aria-hidden="true" />

            <div className="ops-popover-anchor">
              <button
                type="button"
                className="ops-user"
                title={`Tài khoản: ${currentActor.title || currentActor.label}`}
                onClick={() => setOpenMenu((menu) => (menu === "user" ? null : "user"))}
              >
                <span className="ops-avatar">{getInitials(currentActor.label)}</span>
                <span className="ops-user__text">
                  <strong>{currentActor.label}</strong>
                  <small>{roleLabel}</small>
                </span>
                <ChevronDown size={13} aria-hidden="true" />
              </button>
              {openMenu === "user" ? (
                <div className="ops-popover ops-popover--right ops-popover--wide">
                  <div className="ops-user-card">
                    <span className="ops-avatar ops-avatar--lg">{getInitials(currentActor.label)}</span>
                    <div>
                      <strong>{currentActor.label}</strong>
                      <span>{identity?.actorId ?? "—"}</span>
                    </div>
                  </div>
                  <dl className="ops-kv">
                    <div>
                      <dt>Vai trò</dt>
                      <dd className="ops-kv__accent">{roleLabel}</dd>
                    </div>
                    <div>
                      <dt>Tenant</dt>
                      <dd>{tenantCode}</dd>
                    </div>
                  </dl>
                  <button type="button" className="ops-popover__item" onClick={() => go("/identity")}>
                    <Users size={14} />
                    <span>Hồ sơ & thuộc tính</span>
                  </button>
                  <button type="button" className="ops-popover__item" onClick={() => go("/access")}>
                    <Shield size={14} />
                    <span>Quyền truy cập</span>
                  </button>
                  <button
                    type="button"
                    className="ops-popover__item ops-popover__item--danger"
                    onClick={() => {
                      setOpenMenu(null);
                      disconnect();
                    }}
                  >
                    <LogOut size={14} />
                    <span>Đăng xuất</span>
                  </button>
                </div>
              ) : null}
            </div>
          </div>
        </header>

        <div className="page">{children}</div>
      </main>

      {cmdkOpen ? (
        <div className="cmdk-backdrop" onClick={() => setCmdkOpen(false)}>
          <div
            className="cmdk-dialog"
            role="dialog"
            aria-modal="true"
            aria-label="Tìm kiếm nhanh"
            onClick={(event) => event.stopPropagation()}
          >
            <div className="cmdk-input-row">
              <Search size={16} />
              <input
                autoFocus
                value={cmdkQuery}
                onChange={(event) => {
                  setCmdkQuery(event.target.value);
                  setCmdkIndex(0);
                }}
                onKeyDown={(event) => {
                  if (event.key === "ArrowDown") {
                    event.preventDefault();
                    setCmdkIndex((index) => Math.min(index + 1, cmdkResults.length - 1));
                  } else if (event.key === "ArrowUp") {
                    event.preventDefault();
                    setCmdkIndex((index) => Math.max(index - 1, 0));
                  } else if (event.key === "Enter") {
                    runCmdk(cmdkResults[cmdkIndex]);
                  }
                }}
                placeholder="Nhập tên module hoặc từ khóa (vd: identity, cấu hình, tác vụ)..."
              />
              <kbd className="topbar-v2__kbd">ESC</kbd>
            </div>
            <div className="cmdk-list">
              {!cmdkQuery && recentItems.length > 0 ? <div className="ops-cmdk-label">Gần đây & tất cả module</div> : null}
              {cmdkResults.map((item, index) => {
                const Icon = item.icon;
                const isCurrent = item.to === pathname;
                return (
                  <button
                    key={item.to}
                    type="button"
                    className={`cmdk-item ${index === cmdkIndex ? "is-active" : ""}`}
                    onMouseEnter={() => setCmdkIndex(index)}
                    onClick={() => runCmdk(item)}
                  >
                    <span className="cmdk-item__left">
                      <Icon size={15} />
                      <span>
                        {item.label}
                        <small className="ops-cmdk-desc">{item.description}</small>
                      </span>
                    </span>
                    <span className="cmdk-item__group">
                      {isCurrent ? <Check size={14} /> : groups.find((group) => group.id === item.group)?.label}
                    </span>
                  </button>
                );
              })}
              {cmdkResults.length === 0 ? <div className="ops-empty">Không tìm thấy trang phù hợp.</div> : null}
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
