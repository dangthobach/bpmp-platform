import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import type { RemoteCatalogEntry } from "@ods/mfe-contract";
import {
  Box,
  Button,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControlLabel,
  Stack,
  Switch,
  TextField,
  Tooltip,
  Typography,
} from "@ods/shared-ui";
import {
  DEFAULT_SIDEBAR_ITEMS,
  DEFAULT_SIDEBAR_PREFERENCES,
  SIDEBAR_SECTIONS,
  getModuleMetadata,
  loadSidebarPreferences,
  saveSidebarPreferences,
  type ModuleMetadata,
  type SidebarIconKey,
  type SidebarNavItem,
  type SidebarPreferences,
} from "./sidebarConfig";

interface Props {
  remotes: readonly RemoteCatalogEntry[];
  filter: string;
  activeRemoteName: string | undefined;
  currentPath?: string | undefined;
  collapsed: boolean;
  workspaceCode?: string | undefined;
  onSelect(remote: RemoteCatalogEntry, targetPath?: string): void;
  onToggleCollapsed(): void;
  onOpenIntake?: (() => void) | undefined;
  onOpenNotifications?: (() => void) | undefined;
  intakeActive?: boolean | undefined;
  /** Optional storage namespace (e.g., tenantId:actorId) for per-user sidebar preferences. */
  preferencesKey?: string;
  /** Optional metadata overrides for custom categories, icons, descriptions, or search keywords. */
  moduleMetadataOverrides?: Record<string, Partial<ModuleMetadata>>;
}

function SidebarIcon({
  iconKey,
  color = "#059669",
  size = 18,
}: {
  iconKey: SidebarIconKey;
  color?: string;
  size?: number;
}): ReactNode {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: color,
    strokeWidth: 1.85,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
  };
  switch (iconKey) {
    case "automation":
    case "identity":
    case "batches":
    case "sanctions":
      return (
        <svg {...common}>
          <rect x="3" y="6" width="18" height="14" rx="2.5" />
          <path d="M3 10h18" />
          <path d="M15 14h2" />
        </svg>
      );
    case "notification":
      return (
        <svg {...common}>
          <path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9" />
          <path d="M13.73 21a2 2 0 0 1-3.46 0" />
        </svg>
      );
    case "rule-engine":
    case "modeler":
      return (
        <svg {...common}>
          <circle cx="6" cy="6" r="2.5" />
          <circle cx="18" cy="6" r="2.5" />
          <circle cx="12" cy="18" r="2.5" />
          <path d="M6 8.5v2a3 3 0 0 0 3 3h6a3 3 0 0 0 3-3v-2" />
          <path d="M12 13.5v2" />
        </svg>
      );
    case "intake":
      return (
        <svg {...common}>
          <path d="M12 3l1.8 4.2L18 9l-4.2 1.8L12 15l-1.8-4.2L6 9l4.2-1.8L12 3z" />
          <path d="M19 15l.9 2.1L22 18l-2.1.9L19 21l-.9-2.1L16 18l2.1-.9L19 15z" />
        </svg>
      );
    case "tasklist":
      return (
        <svg {...common}>
          <rect x="4" y="3" width="16" height="18" rx="2" />
          <path d="M9 12l2 2 4-4" />
          <path d="M9 7h6" />
        </svg>
      );
    case "template":
      return (
        <svg {...common}>
          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
          <path d="M14 2v6h6" />
          <path d="M8 13h8M8 17h5" />
        </svg>
      );
    case "mdm":
      return (
        <svg {...common}>
          <path d="M12 2l8.5 5v10L12 22l-8.5-5V7L12 2z" />
          <path d="M12 22V12" />
          <path d="M20.5 7L12 12 3.5 7" />
        </svg>
      );
    case "operation":
      return (
        <svg {...common}>
          <path d="M3 12h4l3-8 4 16 3-8h4" />
        </svg>
      );
    case "optimization":
      return (
        <svg {...common}>
          <path d="M21.21 15.89A10 10 0 1 1 8 2.83" />
          <path d="M22 12A10 10 0 0 0 12 2v10z" />
        </svg>
      );
    case "task-management":
      return (
        <svg {...common}>
          <path d="M4 7h16M4 12h16M4 17h16" />
          <circle cx="9" cy="7" r="2" fill="#ffffff" />
          <circle cx="15" cy="12" r="2" fill="#ffffff" />
          <circle cx="10" cy="17" r="2" fill="#ffffff" />
        </svg>
      );
    default:
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="8" />
          <circle cx="12" cy="12" r="3" />
        </svg>
      );
  }
}

function FolderIcon(): ReactNode {
  return (
    <svg width={16} height={16} viewBox="0 0 24 24" fill="none" stroke="#059669" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
      <path d="M3 7a2 2 0 0 1 2-2h4.5l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
    </svg>
  );
}

function ChevronIcon({ collapsed }: { collapsed: boolean }): ReactNode {
  return (
    <svg
      width={14}
      height={14}
      viewBox="0 0 24 24"
      fill="none"
      stroke="#94a3b8"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      style={{ transform: collapsed ? "rotate(-90deg)" : "rotate(0deg)", transition: "transform 150ms ease" }}
    >
      <path d="M6 9l6 6 6-6" />
    </svg>
  );
}

export function WorkspaceSidebar({
  remotes,
  filter,
  activeRemoteName,
  currentPath = "",
  collapsed,
  workspaceCode = "ecmbpm",
  onSelect,
  onToggleCollapsed,
  onOpenIntake,
  onOpenNotifications,
  intakeActive = false,
  preferencesKey = "ods-shell:sidebar:v1",
  moduleMetadataOverrides,
}: Props): ReactNode {
  const [prefs, setPrefs] = useState<SidebarPreferences>(() => loadSidebarPreferences(preferencesKey));
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [paletteQuery, setPaletteQuery] = useState("");
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [recentsOpen, setRecentsOpen] = useState(false);
  const [activeItemId, setActiveItemId] = useState<string>("");

  const updatePrefs = useCallback((updater: (prev: SidebarPreferences) => SidebarPreferences) => {
    setPrefs((prev) => {
      const next = updater(prev);
      saveSidebarPreferences(preferencesKey, next);
      return next;
    });
  }, [preferencesKey]);

  // Global Ctrl+K / Cmd+K Quick Access shortcut
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const remoteMap = useMemo(() => {
    const map = new Map<string, RemoteCatalogEntry>();
    for (const r of remotes) map.set(r.name, r);
    return map;
  }, [remotes]);

  // Build available navigation items from DEFAULT_SIDEBAR_ITEMS (filtered by permitted remotes)
  // plus any custom remotes in the catalog that are not covered by defaults.
  const allNavItems = useMemo<SidebarNavItem[]>(() => {
    const items = DEFAULT_SIDEBAR_ITEMS.filter((item) => remoteMap.has(item.remoteName));
    const coveredRemotes = new Set(items.map((i) => i.remoteName));
    for (const remote of remotes) {
      if (!coveredRemotes.has(remote.name)) {
        const meta = getModuleMetadata(remote.name, moduleMetadataOverrides);
        items.push({
          id: remote.name,
          label: formatRemoteName(remote.name),
          section: meta.category,
          remoteName: remote.name,
          path: remote.routeBasePath ?? `/mfe/${remote.name}`,
          description: meta.description,
          keywords: meta.keywords,
          iconKey: meta.iconKey,
        });
      }
    }
    return items;
  }, [remotes, remoteMap, moduleMetadataOverrides]);

  const isItemActive = useCallback((item: SidebarNavItem): boolean => {
    if (item.id === "intake") {
      return intakeActive || currentPath === "/intake" || currentPath.startsWith("/intake/");
    }
    if (intakeActive) return false;
    if (activeItemId && item.id === activeItemId && item.remoteName === activeRemoteName) {
      return true;
    }
    if (currentPath && item.path) {
      const basePath = item.path.split("?")[0] ?? item.path;
      if (currentPath === basePath && !item.path.includes("?")) {
        return item.remoteName === activeRemoteName;
      }
    }
    return item.remoteName === activeRemoteName && !activeItemId;
  }, [intakeActive, currentPath, activeItemId, activeRemoteName]);

  const handleSelectItem = useCallback((item: SidebarNavItem) => {
    setActiveItemId(item.id);
    updatePrefs((prev) => ({
      ...prev,
      recents: [item.id, ...prev.recents.filter((id) => id !== item.id)].slice(0, 6),
    }));
    if (item.id === "intake" && onOpenIntake) {
      onOpenIntake();
      return;
    }
    const remote = remoteMap.get(item.remoteName);
    if (remote) {
      onSelect(remote, item.path);
    }
  }, [onOpenIntake, onSelect, remoteMap, updatePrefs]);

  const toggleFavorite = useCallback((itemId: string) => {
    updatePrefs((prev) => {
      const exists = prev.favorites.includes(itemId);
      return {
        ...prev,
        favorites: exists
          ? prev.favorites.filter((id) => id !== itemId)
          : [...prev.favorites, itemId],
      };
    });
  }, [updatePrefs]);

  const toggleSection = useCallback((sectionId: string) => {
    updatePrefs((prev) => ({
      ...prev,
      collapsedSections: {
        ...prev.collapsedSections,
        [sectionId]: !prev.collapsedSections[sectionId],
      },
    }));
  }, [updatePrefs]);

  const query = filter.trim().toLowerCase();
  const matchesQuery = useCallback((item: SidebarNavItem, q: string) => {
    if (!q) return true;
    return (
      item.label.toLowerCase().includes(q) ||
      item.remoteName.toLowerCase().includes(q) ||
      item.description.toLowerCase().includes(q) ||
      item.keywords.some((kw) => kw.toLowerCase().includes(q))
    );
  }, []);

  const visibleItems = useMemo(
    () => allNavItems.filter((item) => matchesQuery(item, query)),
    [allNavItems, query, matchesQuery],
  );

  const pinnedItems = useMemo(
    () => prefs.favorites
      .map((id) => visibleItems.find((item) => item.id === id))
      .filter((item): item is SidebarNavItem => item !== undefined),
    [prefs.favorites, visibleItems],
  );

  const recentItems = useMemo(
    () => prefs.recents
      .map((id) => allNavItems.find((item) => item.id === id))
      .filter((item): item is SidebarNavItem => item !== undefined),
    [prefs.recents, allNavItems],
  );

  const paletteMatches = useMemo(() => {
    const q = paletteQuery.trim().toLowerCase();
    return allNavItems.filter((item) => matchesQuery(item, q));
  }, [allNavItems, paletteQuery, matchesQuery]);

  const isCompact = prefs.density === "compact";
  const pinnedCollapsed = Boolean(prefs.collapsedSections["pinned"]);

  const renderGridCard = (item: SidebarNavItem) => {
    const active = isItemActive(item);
    const isFav = prefs.favorites.includes(item.id);
    return (
      <Box
        key={item.id}
        sx={{
          position: "relative",
          borderRadius: 2.5,
          border: active ? "1.5px solid #34d399" : "1px solid #edf1ee",
          bgcolor: active ? "#ecfdf5" : "#ffffff",
          boxShadow: active
            ? "0 2px 8px rgba(5, 150, 105, 0.12)"
            : "0 1px 2px rgba(15, 23, 42, 0.03)",
          transition: "all 140ms ease",
          "&:hover": {
            borderColor: active ? "#10b981" : "#cbd8d0",
            bgcolor: active ? "#e6faf0" : "#f9fbfa",
          },
        }}
      >
        <Button
          fullWidth
          type="button"
          aria-label={item.label}
          aria-current={active ? "page" : undefined}
          onClick={() => handleSelectItem(item)}
          sx={{
            display: "flex",
            flexDirection: "column",
            alignItems: "flex-start",
            justifyContent: "space-between",
            textAlign: "left",
            p: isCompact ? 1 : 1.25,
            minHeight: isCompact ? 76 : 88,
            borderRadius: 2.5,
            textTransform: "none",
            color: active ? "#065f46" : "#1e293b",
          }}
        >
          <Box
            aria-hidden="true"
            sx={{
              width: 34,
              height: 34,
              borderRadius: 2,
              display: "grid",
              placeItems: "center",
              bgcolor: active ? "#059669" : "#eaf7f0",
              transition: "background-color 140ms ease",
            }}
          >
            <SidebarIcon iconKey={item.iconKey} color={active ? "#ffffff" : "#059669"} size={18} />
          </Box>
          <Box sx={{ width: "100%", mt: 1, minWidth: 0 }}>
            <Typography
              component="span"
              sx={{
                display: "block",
                fontSize: 12.5,
                fontWeight: active ? 700 : 600,
                lineHeight: 1.25,
                color: active ? "#065f46" : "#1e293b",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {item.label}
            </Typography>
            {prefs.showDescriptions ? (
              <Typography
                component="span"
                variant="caption"
                color="text.secondary"
                sx={{ display: "block", fontSize: 10.5, lineHeight: 1.2, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
              >
                {item.description}
              </Typography>
            ) : null}
          </Box>
        </Button>

        <Box
          component="button"
          type="button"
          aria-label={isFav ? `Unpin ${item.label} from favorites` : `Pin ${item.label} to favorites`}
          aria-pressed={isFav}
          onClick={(e) => {
            e.stopPropagation();
            toggleFavorite(item.id);
          }}
          sx={{
            position: "absolute",
            top: 8,
            right: 8,
            width: 24,
            height: 24,
            display: "grid",
            placeItems: "center",
            border: 0,
            borderRadius: 1.5,
            bgcolor: "transparent",
            color: isFav ? "#f59e0b" : "#cbd5e1",
            cursor: "pointer",
            fontSize: 15,
            lineHeight: 1,
            transition: "color 120ms ease, background-color 120ms ease",
            "&:hover": { color: "#f59e0b", bgcolor: "rgba(245, 158, 11, 0.08)" },
          }}
        >
          {isFav ? "★" : "☆"}
        </Box>
      </Box>
    );
  };

  const renderListRow = (item: SidebarNavItem, keyPrefix: string) => {
    const active = isItemActive(item);
    const isFav = prefs.favorites.includes(item.id);

    const row = (
      <Box
        component="li"
        key={`${keyPrefix}-${item.id}`}
        sx={{ position: "relative", display: "flex", alignItems: "center" }}
      >
        <Button
          fullWidth
          type="button"
          aria-label={item.label}
          aria-current={active ? "page" : undefined}
          title={collapsed ? `${item.label} — ${item.description}` : undefined}
          onClick={() => handleSelectItem(item)}
          sx={{
            justifyContent: collapsed ? "center" : "flex-start",
            gap: 1.25,
            minWidth: 0,
            px: collapsed ? 1 : 1.25,
            pr: collapsed ? 1 : 4,
            py: isCompact ? 0.6 : 0.85,
            borderRadius: 2,
            color: active ? "#065f46" : "#334155",
            bgcolor: active ? "#ecfdf5" : "transparent",
            fontSize: 13.5,
            fontWeight: active ? 700 : 500,
            textTransform: "none",
            textAlign: "left",
            whiteSpace: "nowrap",
            overflow: "hidden",
            transition: "background-color 140ms ease, color 140ms ease",
            "&:hover": { bgcolor: active ? "#dcfce7" : "#f4f7f5" },
          }}
        >
          <Box
            aria-hidden="true"
            sx={{
              width: 24,
              height: 24,
              flex: "0 0 auto",
              display: "grid",
              placeItems: "center",
            }}
          >
            <SidebarIcon iconKey={item.iconKey} color="#059669" size={17} />
          </Box>
          {!collapsed ? (
            <Box sx={{ minWidth: 0, flex: 1, overflow: "hidden" }}>
              <Typography
                component="span"
                sx={{
                  display: "block",
                  fontSize: "inherit",
                  fontWeight: "inherit",
                  lineHeight: 1.3,
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {item.label}
              </Typography>
              {prefs.showDescriptions ? (
                <Typography
                  component="span"
                  variant="caption"
                  color="text.secondary"
                  sx={{ display: "block", fontSize: 11, lineHeight: 1.2, overflow: "hidden", textOverflow: "ellipsis" }}
                >
                  {item.description}
                </Typography>
              ) : null}
            </Box>
          ) : null}
        </Button>

        {!collapsed ? (
          <Box
            component="button"
            type="button"
            aria-label={isFav ? `Unpin ${item.label} from favorites` : `Pin ${item.label} to favorites`}
            aria-pressed={isFav}
            onClick={(e) => {
              e.stopPropagation();
              toggleFavorite(item.id);
            }}
            sx={{
              position: "absolute",
              right: 6,
              width: 24,
              height: 24,
              display: "grid",
              placeItems: "center",
              border: 0,
              borderRadius: 1.5,
              bgcolor: "transparent",
              color: isFav ? "#f59e0b" : "#cbd5e1",
              cursor: "pointer",
              fontSize: 15,
              lineHeight: 1,
              transition: "color 120ms ease, background-color 120ms ease",
              "&:hover": { color: "#f59e0b", bgcolor: "rgba(245, 158, 11, 0.08)" },
            }}
          >
            {isFav ? "★" : "☆"}
          </Box>
        ) : null}
      </Box>
    );

    return collapsed ? (
      <Tooltip key={`${keyPrefix}-${item.id}`} title={`${item.label}${isFav ? " ★" : ""}`} placement="right" arrow>
        <Box>{row}</Box>
      </Tooltip>
    ) : row;
  };

  return (
    <>
      <Box
        component="aside"
        aria-label="OPS Portal sidebar"
        sx={{
          width: { xs: collapsed ? 68 : 260, md: collapsed ? 72 : 280 },
          flex: "0 0 auto",
          display: "flex",
          flexDirection: "column",
          bgcolor: "#ffffff",
          borderRight: "1px solid #e6ece8",
          transition: "width 180ms cubic-bezier(0.2, 0, 0, 1)",
          overflow: "hidden",
        }}
      >
        {/* Brand Header */}
        <Stack
          direction="row"
          alignItems="center"
          spacing={1.25}
          sx={{ px: 1.75, py: 1.5, minHeight: 66 }}
        >
          <Box
            aria-hidden="true"
            sx={{
              width: 38,
              height: 38,
              flex: "0 0 auto",
              display: "grid",
              placeItems: "center",
              borderRadius: 2.5,
              background: "linear-gradient(135deg, #00b87c 0%, #059669 100%)",
              color: "#ffffff",
              boxShadow: "0 2px 8px rgba(5, 150, 105, 0.28)",
            }}
          >
            <svg width={20} height={20} viewBox="0 0 24 24" fill="none" stroke="#ffffff" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
          </Box>
          {!collapsed ? (
            <>
              <Box sx={{ minWidth: 0, flex: 1 }}>
                <Typography variant="subtitle1" fontWeight={800} sx={{ lineHeight: 1.2, color: "#0f172a" }} noWrap>
                  OPS Portal
                </Typography>
                <Typography variant="caption" color="text.secondary" noWrap sx={{ display: "block", fontSize: 11 }}>
                  Smart Operations, Swift Acceleration
                </Typography>
              </Box>
              <Tooltip title="Tìm nhanh (Ctrl+K)" placement="bottom">
                <Box
                  component="button"
                  type="button"
                  aria-label="Open quick access command palette"
                  onClick={() => { setPaletteQuery(""); setPaletteOpen(true); }}
                  sx={{
                    width: 30,
                    height: 30,
                    border: 0,
                    borderRadius: 1.5,
                    bgcolor: "transparent",
                    color: "#64748b",
                    display: "grid",
                    placeItems: "center",
                    cursor: "pointer",
                    "&:hover": { bgcolor: "#f1f5f9", color: "#0f172a" },
                  }}
                >
                  <svg width={16} height={16} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
                    <circle cx="11" cy="11" r="7" />
                    <path d="M21 21l-4.35-4.35" />
                  </svg>
                </Box>
              </Tooltip>
            </>
          ) : null}
        </Stack>

        {/* Scrollable Navigation Area */}
        <Box
          component="nav"
          aria-label="Workspace modules"
          sx={{
            px: 1.5,
            py: 0.5,
            flex: 1,
            overflowY: "auto",
            "&::-webkit-scrollbar": { width: 5 },
            "&::-webkit-scrollbar-thumb": { bgcolor: "#d7e0da", borderRadius: 4 },
          }}
        >
          {/* ĐÃ GHIM (Pinned) Section */}
          {!collapsed && pinnedItems.length > 0 ? (
            <Box sx={{ mb: 2 }}>
              <Button
                fullWidth
                type="button"
                onClick={() => toggleSection("pinned")}
                aria-expanded={!pinnedCollapsed}
                sx={{
                  justifyContent: "space-between",
                  px: 0.5,
                  py: 0.35,
                  minHeight: 26,
                  textTransform: "none",
                  "&:hover": { bgcolor: "#f8faf9" },
                }}
              >
                <Stack direction="row" spacing={0.75} alignItems="center">
                  <Box component="span" sx={{ color: "#f59e0b", fontSize: 13, lineHeight: 1 }}>★</Box>
                  <Typography
                    variant="caption"
                    sx={{ fontWeight: 700, letterSpacing: ".04em", fontSize: 11, color: "#64748b" }}
                  >
                    ĐÃ GHIM ({pinnedItems.length})
                  </Typography>
                </Stack>
                <ChevronIcon collapsed={pinnedCollapsed} />
              </Button>
              {!pinnedCollapsed ? (
                <Stack direction="row" spacing={0.75} flexWrap="wrap" useFlexGap sx={{ mt: 0.75 }}>
                  {pinnedItems.map((item) => {
                    const active = isItemActive(item);
                    return (
                      <Button
                        key={`pin-${item.id}`}
                        type="button"
                        size="small"
                        onClick={() => handleSelectItem(item)}
                        sx={{
                          px: 1.25,
                          py: 0.45,
                          minHeight: 30,
                          borderRadius: 2,
                          textTransform: "none",
                          fontSize: 12.5,
                          fontWeight: 600,
                          gap: 0.75,
                          border: active ? "1px solid #34d399" : "1px solid #e2e8f0",
                          bgcolor: active ? "#ecfdf5" : "#ffffff",
                          color: active ? "#059669" : "#334155",
                          "&:hover": {
                            bgcolor: active ? "#dcfce7" : "#f8fafc",
                            borderColor: active ? "#10b981" : "#cbd5e1",
                          },
                        }}
                      >
                        <SidebarIcon iconKey={item.iconKey} color="#059669" size={14} />
                        <span>{item.label}</span>
                      </Button>
                    );
                  })}
                </Stack>
              ) : null}
            </Box>
          ) : null}

          {/* Categorized Sections */}
          {prefs.groupByCategory && !collapsed && !query ? (
            <Stack spacing={2}>
              {SIDEBAR_SECTIONS.map((section) => {
                const items = visibleItems.filter((item) => item.section === section.id);
                if (items.length === 0) return null;
                const isSectionCollapsed = Boolean(prefs.collapsedSections[section.id]);
                return (
                  <Box key={section.id}>
                    <Button
                      fullWidth
                      type="button"
                      onClick={() => toggleSection(section.id)}
                      aria-expanded={!isSectionCollapsed}
                      sx={{
                        justifyContent: "space-between",
                        px: 0.5,
                        py: 0.4,
                        minHeight: 28,
                        textTransform: "none",
                        "&:hover": { bgcolor: "#f5faf7" },
                      }}
                    >
                      <Stack direction="row" spacing={0.9} alignItems="center">
                        <FolderIcon />
                        <Typography
                          variant="body2"
                          sx={{ fontWeight: 700, fontSize: 13, color: "#059669" }}
                        >
                          {section.label}
                        </Typography>
                      </Stack>
                      <ChevronIcon collapsed={isSectionCollapsed} />
                    </Button>

                    {!isSectionCollapsed ? (
                      section.layout === "grid" ? (
                        <Box
                          sx={{
                            mt: 1,
                            display: "grid",
                            gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
                            gap: 1.25,
                          }}
                        >
                          {items.map((item) => renderGridCard(item))}
                        </Box>
                      ) : (
                        <Stack component="ul" spacing={0.25} sx={{ m: 0, mt: 0.5, p: 0, listStyle: "none" }}>
                          {items.map((item) => renderListRow(item, section.id))}
                        </Stack>
                      )
                    ) : null}
                  </Box>
                );
              })}
            </Stack>
          ) : (
            <Box>
              <Stack component="ul" spacing={0.4} sx={{ m: 0, p: 0, listStyle: "none" }}>
                {visibleItems.map((item) => renderListRow(item, "all"))}
                {remotes.length === 0 && !collapsed ? (
                  <Typography component="li" variant="caption" color="text.secondary" sx={{ px: 1, py: 1 }}>
                    No modules are available for this session.
                  </Typography>
                ) : null}
                {remotes.length > 0 && visibleItems.length === 0 && !collapsed ? (
                  <Typography component="li" variant="caption" color="text.secondary" sx={{ px: 1, py: 1 }}>
                    No matching modules.
                  </Typography>
                ) : null}
              </Stack>
            </Box>
          )}
        </Box>

        {/* Footer: Gần đây, Workspace, Thông báo chung */}
        <Stack spacing={0.25} sx={{ px: 1.5, py: 1.25, borderTop: "1px solid #eef2ef", bgcolor: "#ffffff" }}>
          <Tooltip title={collapsed ? "Gần đây" : ""} placement="right">
            <Button
              fullWidth
              type="button"
              onClick={() => setRecentsOpen(true)}
              sx={{
                justifyContent: collapsed ? "center" : "space-between",
                px: collapsed ? 1 : 1,
                py: 0.7,
                borderRadius: 1.75,
                color: "#475569",
                textTransform: "none",
                fontSize: 13,
                fontWeight: 500,
                "&:hover": { bgcolor: "#f4f7f5" },
              }}
            >
              <Stack direction="row" spacing={1.25} alignItems="center">
                <svg width={16} height={16} viewBox="0 0 24 24" fill="none" stroke="#64748b" strokeWidth={1.85} strokeLinecap="round" strokeLinejoin="round">
                  <circle cx="12" cy="12" r="9" />
                  <path d="M12 7v5l3 2" />
                </svg>
                {!collapsed ? <span>Gần đây</span> : null}
              </Stack>
              {!collapsed ? <Typography component="span" color="text.secondary" sx={{ fontSize: 14 }}>›</Typography> : null}
            </Button>
          </Tooltip>

          <Tooltip title={collapsed ? `Workspace (${workspaceCode})` : ""} placement="right">
            <Button
              fullWidth
              type="button"
              aria-label="Customize sidebar"
              onClick={() => setSettingsOpen(true)}
              sx={{
                justifyContent: collapsed ? "center" : "space-between",
                px: collapsed ? 1 : 1,
                py: 0.7,
                borderRadius: 1.75,
                color: "#475569",
                textTransform: "none",
                fontSize: 13,
                fontWeight: 500,
                "&:hover": { bgcolor: "#f4f7f5" },
              }}
            >
              <Stack direction="row" spacing={1.25} alignItems="center">
                <svg width={16} height={16} viewBox="0 0 24 24" fill="none" stroke="#64748b" strokeWidth={1.85} strokeLinecap="round" strokeLinejoin="round">
                  <rect x="3" y="3" width="7" height="7" rx="1.2" />
                  <rect x="14" y="3" width="7" height="7" rx="1.2" />
                  <rect x="3" y="14" width="7" height="7" rx="1.2" />
                  <rect x="14" y="14" width="7" height="7" rx="1.2" />
                </svg>
                {!collapsed ? <span>Workspace</span> : null}
              </Stack>
              {!collapsed ? (
                <Chip
                  size="small"
                  label={workspaceCode}
                  sx={{
                    height: 20,
                    fontSize: 11,
                    fontWeight: 700,
                    bgcolor: "#e8f8f0",
                    color: "#059669",
                    borderRadius: 1.5,
                  }}
                />
              ) : null}
            </Button>
          </Tooltip>

          <Tooltip title={collapsed ? "Thông báo chung" : ""} placement="right">
            <Button
              fullWidth
              type="button"
              onClick={() => {
                if (onOpenNotifications) {
                  onOpenNotifications();
                } else {
                  const notif = remoteMap.get("notification-mfe");
                  if (notif) onSelect(notif, "/notifications");
                }
              }}
              sx={{
                justifyContent: collapsed ? "center" : "flex-start",
                gap: 1.25,
                px: collapsed ? 1 : 1,
                py: 0.7,
                borderRadius: 1.75,
                color: "#475569",
                textTransform: "none",
                fontSize: 13,
                fontWeight: 500,
                "&:hover": { bgcolor: "#f4f7f5" },
              }}
            >
              <svg width={16} height={16} viewBox="0 0 24 24" fill="none" stroke="#64748b" strokeWidth={1.85} strokeLinecap="round" strokeLinejoin="round">
                <path d="M3 11l18-5v12L3 13v-2z" />
                <path d="M11.6 16.8a3 3 0 1 1-5.8-1.6" />
              </svg>
              {!collapsed ? <span>Thông báo chung</span> : null}
            </Button>
          </Tooltip>

          {collapsed ? (
            <Button
              fullWidth
              type="button"
              onClick={onToggleCollapsed}
              aria-label="Expand navigation"
              aria-expanded={false}
              sx={{ justifyContent: "center", py: 0.6, color: "#64748b", "&:hover": { bgcolor: "#f4f7f5" } }}
            >
              ›
            </Button>
          ) : null}
        </Stack>
      </Box>

      {/* Quick Access Command Palette Dialog (Ctrl+K) */}
      <Dialog open={paletteOpen} onClose={() => setPaletteOpen(false)} maxWidth="sm" fullWidth>
        <DialogTitle sx={{ pb: 1 }}>Tìm nhanh ứng dụng — OPS Portal</DialogTitle>
        <DialogContent>
          <TextField
            autoFocus
            fullWidth
            size="small"
            placeholder="Search by module name, feature (e.g., tạo hồ sơ, template, mdm, allocation)…"
            value={paletteQuery}
            onChange={(e) => setPaletteQuery(e.target.value)}
            sx={{ mt: 0.5, mb: 1.5 }}
          />
          <Stack spacing={0.5} sx={{ maxHeight: 320, overflowY: "auto" }}>
            {paletteMatches.length === 0 ? (
              <Typography variant="body2" color="text.secondary" sx={{ py: 2, textAlign: "center" }}>
                No matching modules found.
              </Typography>
            ) : paletteMatches.map((item) => {
              const isFav = prefs.favorites.includes(item.id);
              return (
                <Button
                  key={`pal-${item.id}`}
                  fullWidth
                  onClick={() => {
                    handleSelectItem(item);
                    setPaletteOpen(false);
                  }}
                  sx={{
                    justifyContent: "space-between",
                    px: 1.5,
                    py: 1,
                    borderRadius: 1.5,
                    color: "text.primary",
                    textTransform: "none",
                    "&:hover": { bgcolor: "#ecfdf5" },
                  }}
                >
                  <Stack direction="row" spacing={1.25} alignItems="center">
                    <SidebarIcon iconKey={item.iconKey} color="#059669" size={18} />
                    <Box sx={{ textAlign: "left" }}>
                      <Typography variant="body2" fontWeight={700}>{item.label}</Typography>
                      <Typography variant="caption" color="text.secondary">
                        {item.description}
                      </Typography>
                    </Box>
                  </Stack>
                  {isFav ? <Chip size="small" label="★ Đã ghim" sx={{ bgcolor: "#fef3c7", color: "#92400e", fontWeight: 700 }} /> : null}
                </Button>
              );
            })}
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setPaletteOpen(false)}>Đóng</Button>
        </DialogActions>
      </Dialog>

      {/* Recents Dialog */}
      <Dialog open={recentsOpen} onClose={() => setRecentsOpen(false)} maxWidth="xs" fullWidth>
        <DialogTitle>Truy cập gần đây</DialogTitle>
        <DialogContent>
          {recentItems.length === 0 ? (
            <Typography variant="body2" color="text.secondary" sx={{ py: 1 }}>
              Chưa có ứng dụng nào được truy cập gần đây.
            </Typography>
          ) : (
            <Stack spacing={0.5}>
              {recentItems.map((item) => (
                <Button
                  key={`rec-${item.id}`}
                  fullWidth
                  onClick={() => {
                    handleSelectItem(item);
                    setRecentsOpen(false);
                  }}
                  sx={{ justifyContent: "flex-start", gap: 1.25, textTransform: "none", py: 1 }}
                >
                  <SidebarIcon iconKey={item.iconKey} color="#059669" size={16} />
                  <Typography variant="body2" fontWeight={600}>{item.label}</Typography>
                </Button>
              ))}
            </Stack>
          )}
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setRecentsOpen(false)}>Đóng</Button>
        </DialogActions>
      </Dialog>

      {/* Sidebar Preferences Dialog */}
      <Dialog open={settingsOpen} onClose={() => setSettingsOpen(false)} maxWidth="xs" fullWidth>
        <DialogTitle>Customize Sidebar</DialogTitle>
        <DialogContent>
          <Stack spacing={1.25} sx={{ pt: 0.5 }}>
            <FormControlLabel
              control={
                <Switch
                  checked={prefs.density === "compact"}
                  onChange={(_, checked) => updatePrefs((p) => ({ ...p, density: checked ? "compact" : "comfortable" }))}
                />
              }
              label="Compact density"
            />
            <FormControlLabel
              control={
                <Switch
                  checked={prefs.groupByCategory}
                  onChange={(_, checked) => updatePrefs((p) => ({ ...p, groupByCategory: checked }))}
                />
              }
              label="Group modules by category"
            />
            <FormControlLabel
              control={
                <Switch
                  checked={prefs.showDescriptions}
                  onChange={(_, checked) => updatePrefs((p) => ({ ...p, showDescriptions: checked }))}
                />
              }
              label="Show module subtitles"
            />
          </Stack>
        </DialogContent>
        <DialogActions sx={{ justifyContent: "space-between", px: 2.5, pb: 2 }}>
          <Button
            color="inherit"
            onClick={() => updatePrefs(() => DEFAULT_SIDEBAR_PREFERENCES)}
          >
            Reset defaults
          </Button>
          <Button variant="contained" onClick={() => setSettingsOpen(false)}>Done</Button>
        </DialogActions>
      </Dialog>
    </>
  );
}

export function formatRemoteName(name: string): string {
  return name.replace(/-mfe$/, "").replaceAll("-", " ");
}
