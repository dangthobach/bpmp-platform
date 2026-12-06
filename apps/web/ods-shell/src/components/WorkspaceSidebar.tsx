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
  Divider,
  FormControlLabel,
  Stack,
  Switch,
  TextField,
  Tooltip,
  Typography,
} from "@ods/shared-ui";
import {
  DEFAULT_SIDEBAR_PREFERENCES,
  SIDEBAR_CATEGORIES,
  getModuleMetadata,
  loadSidebarPreferences,
  saveSidebarPreferences,
  type ModuleMetadata,
  type SidebarPreferences,
} from "./sidebarConfig";

interface Props {
  remotes: readonly RemoteCatalogEntry[];
  filter: string;
  activeRemoteName: string | undefined;
  collapsed: boolean;
  onSelect(remote: RemoteCatalogEntry): void;
  onToggleCollapsed(): void;
  onOpenIntake?: (() => void) | undefined;
  intakeActive?: boolean | undefined;
  /** Optional storage namespace (e.g., tenantId:actorId) for per-user sidebar preferences. */
  preferencesKey?: string;
  /** Optional metadata overrides for custom categories, icons, descriptions, or search keywords. */
  moduleMetadataOverrides?: Record<string, Partial<ModuleMetadata>>;
}

function ModuleIcon({ iconKey, active }: { iconKey: ModuleMetadata["iconKey"]; active: boolean }): ReactNode {
  const stroke = active ? "#146c43" : "#5c6861";
  const common = { width: 16, height: 16, viewBox: "0 0 24 24", fill: "none", stroke, strokeWidth: 1.9, strokeLinecap: "round" as const, strokeLinejoin: "round" as const };
  switch (iconKey) {
    case "case":
      return <svg {...common}><path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>;
    case "task":
      return <svg {...common}><path d="M9 11l3 3L22 4" /><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11" /></svg>;
    case "document":
      return <svg {...common}><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" /><path d="M14 2v6h6" /><path d="M8 13h8M8 17h6" /></svg>;
    case "integration":
      return <svg {...common}><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71" /><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71" /></svg>;
    case "notification":
      return <svg {...common}><path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9" /><path d="M13.73 21a2 2 0 0 1-3.46 0" /></svg>;
    case "monitoring":
      return <svg {...common}><path d="M3 12h4l3-8 4 16 3-8h4" /></svg>;
    case "studio":
      return <svg {...common}><rect x="3" y="3" width="7" height="7" rx="1.5" /><rect x="14" y="3" width="7" height="7" rx="1.5" /><rect x="14" y="14" width="7" height="7" rx="1.5" /><path d="M10 6.5h4M17.5 10v4" /></svg>;
    case "admin":
      return <svg {...common}><path d="M12 2l7 4v6c0 5-3.5 8.5-7 10-3.5-1.5-7-5-7-10V6l7-4z" /><path d="M9.5 12.5l1.75 1.75 3.5-4" /></svg>;
    default:
      return <svg {...common}><circle cx="12" cy="12" r="8" /><circle cx="12" cy="12" r="3" /></svg>;
  }
}

export function WorkspaceSidebar({
  remotes,
  filter,
  activeRemoteName,
  collapsed,
  onSelect,
  onToggleCollapsed,
  onOpenIntake,
  intakeActive = false,
  preferencesKey = "ods-shell:sidebar:v1",
  moduleMetadataOverrides,
}: Props): ReactNode {
  const [prefs, setPrefs] = useState<SidebarPreferences>(() => loadSidebarPreferences(preferencesKey));
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [paletteQuery, setPaletteQuery] = useState("");
  const [settingsOpen, setSettingsOpen] = useState(false);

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

  const handleSelectRemote = useCallback((remote: RemoteCatalogEntry) => {
    updatePrefs((prev) => ({
      ...prev,
      recents: [remote.name, ...prev.recents.filter((n) => n !== remote.name)].slice(0, 4),
    }));
    onSelect(remote);
  }, [onSelect, updatePrefs]);

  const toggleFavorite = useCallback((remoteName: string) => {
    updatePrefs((prev) => {
      const exists = prev.favorites.includes(remoteName);
      return {
        ...prev,
        favorites: exists
          ? prev.favorites.filter((n) => n !== remoteName)
          : [...prev.favorites, remoteName],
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
  const matchesQuery = useCallback((remote: RemoteCatalogEntry, q: string) => {
    if (!q) return true;
    const label = formatRemoteName(remote.name).toLowerCase();
    const meta = getModuleMetadata(remote.name, moduleMetadataOverrides);
    return (
      label.includes(q) ||
      remote.name.toLowerCase().includes(q) ||
      meta.description.toLowerCase().includes(q) ||
      meta.keywords.some((kw) => kw.toLowerCase().includes(q))
    );
  }, [moduleMetadataOverrides]);

  const visibleRemotes = useMemo(
    () => remotes.filter((remote) => matchesQuery(remote, query)),
    [remotes, query, matchesQuery],
  );

  const favoriteRemotes = useMemo(
    () => prefs.favorites
      .map((name) => visibleRemotes.find((r) => r.name === name))
      .filter((r): r is RemoteCatalogEntry => r !== undefined),
    [prefs.favorites, visibleRemotes],
  );

  const recentRemotes = useMemo(
    () => prefs.recents
      .map((name) => remotes.find((r) => r.name === name))
      .filter((r): r is RemoteCatalogEntry => r !== undefined),
    [prefs.recents, remotes],
  );

  const paletteMatches = useMemo(() => {
    const q = paletteQuery.trim().toLowerCase();
    return remotes.filter((r) => matchesQuery(r, q));
  }, [remotes, paletteQuery, matchesQuery]);

  const isCompact = prefs.density === "compact";

  const renderModuleRow = (remote: RemoteCatalogEntry, keyPrefix: string) => {
    const active = remote.name === activeRemoteName;
    const label = formatRemoteName(remote.name);
    const meta = getModuleMetadata(remote.name, moduleMetadataOverrides);
    const isFav = prefs.favorites.includes(remote.name);

    const rowButton = (
      <Box
        component="li"
        key={`${keyPrefix}-${remote.name}`}
        sx={{
          position: "relative",
          display: "flex",
          alignItems: "center",
          "&:hover .sidebar-pin-btn, &:focus-within .sidebar-pin-btn": { opacity: 1 },
        }}
      >
        <Button
          fullWidth
          type="button"
          aria-label={label}
          aria-current={active ? "page" : undefined}
          title={collapsed ? `${label} — ${meta.description}` : undefined}
          onClick={() => handleSelectRemote(remote)}
          sx={{
            position: "relative",
            justifyContent: collapsed ? "center" : "flex-start",
            gap: 1.25,
            minWidth: 0,
            px: collapsed ? 1 : 1.25,
            pr: collapsed ? 1 : 4,
            py: isCompact ? 0.65 : 0.95,
            borderRadius: 2,
            color: active ? "primary.dark" : "text.primary",
            bgcolor: active ? "#e6f4ec" : "transparent",
            fontSize: isCompact ? 12.5 : 13.5,
            fontWeight: active ? 750 : 600,
            textTransform: "capitalize",
            textAlign: "left",
            whiteSpace: "nowrap",
            overflow: "hidden",
            transition: "background-color 140ms ease, color 140ms ease",
            "&:before": active
              ? {
                  content: '""',
                  position: "absolute",
                  left: 0,
                  top: 7,
                  bottom: 7,
                  width: 3.5,
                  borderRadius: "0 4px 4px 0",
                  bgcolor: "primary.main",
                }
              : undefined,
            "&:hover": { bgcolor: active ? "#dcf0e5" : "#f2f6f3" },
          }}
        >
          <Box
            aria-hidden="true"
            sx={{
              width: isCompact ? 26 : 30,
              height: isCompact ? 26 : 30,
              flex: "0 0 auto",
              display: "grid",
              placeItems: "center",
              borderRadius: 1.75,
              bgcolor: active ? "#cfeadb" : "#f2f5f3",
              transition: "background-color 140ms ease",
            }}
          >
            <ModuleIcon iconKey={meta.iconKey} active={active} />
          </Box>
          {!collapsed ? (
            <Box sx={{ minWidth: 0, flex: 1, overflow: "hidden" }}>
              <Typography
                component="span"
                sx={{
                  display: "block",
                  fontSize: "inherit",
                  fontWeight: "inherit",
                  lineHeight: 1.25,
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {label}
              </Typography>
              {prefs.showDescriptions ? (
                <Typography
                  component="span"
                  variant="caption"
                  color="text.secondary"
                  sx={{ display: "block", fontSize: 11, lineHeight: 1.2, textTransform: "none", overflow: "hidden", textOverflow: "ellipsis" }}
                >
                  {meta.description}
                </Typography>
              ) : null}
            </Box>
          ) : null}
        </Button>

        {!collapsed ? (
          <Box
            component="button"
            type="button"
            className="sidebar-pin-btn"
            aria-label={isFav ? `Unpin ${label} from favorites` : `Pin ${label} to favorites`}
            aria-pressed={isFav}
            onClick={(e) => {
              e.stopPropagation();
              toggleFavorite(remote.name);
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
              color: isFav ? "#d97706" : "#8a968f",
              opacity: isFav ? 1 : 0,
              cursor: "pointer",
              fontSize: 14,
              lineHeight: 1,
              transition: "opacity 120ms ease, background-color 120ms ease, color 120ms ease",
              "&:hover": { bgcolor: "#e7efe9", color: "#d97706" },
            }}
          >
            {isFav ? "★" : "☆"}
          </Box>
        ) : null}
      </Box>
    );

    return collapsed ? (
      <Tooltip key={`${keyPrefix}-${remote.name}`} title={`${label}${isFav ? " ★" : ""}`} placement="right" arrow>
        <Box>{rowButton}</Box>
      </Tooltip>
    ) : rowButton;
  };

  return (
    <>
      <Box
        component="aside"
        aria-label="BPMP workspace sidebar"
        sx={{
          width: { xs: collapsed ? 68 : 244, md: collapsed ? 72 : 272 },
          flex: "0 0 auto",
          display: "flex",
          flexDirection: "column",
          bgcolor: "#ffffff",
          borderRight: "1px solid #e4eae6",
          transition: "width 180ms cubic-bezier(0.2, 0, 0, 1)",
          overflow: "hidden",
          boxShadow: "1px 0 0 rgba(16, 24, 20, 0.02)",
        }}
      >
        {/* Brand Header */}
        <Stack direction="row" alignItems="center" spacing={1.25} sx={{ px: 1.75, py: 1.5, minHeight: 64, borderBottom: "1px solid #eef2ef" }}>
          <Box
            aria-hidden="true"
            sx={{
              width: 36,
              height: 36,
              flex: "0 0 auto",
              display: "grid",
              placeItems: "center",
              borderRadius: 2.5,
              background: "linear-gradient(135deg, #147a4d 0%, #2eb37e 100%)",
              color: "#ffffff",
              fontWeight: 850,
              fontSize: 15,
              boxShadow: "0 2px 8px rgba(22, 132, 84, 0.28), 0 0 0 3px #e7f5ec",
            }}
          >
            B
          </Box>
          {!collapsed ? (
            <Box sx={{ minWidth: 0, flex: 1 }}>
              <Typography variant="subtitle2" fontWeight={800} textTransform="uppercase" letterSpacing=".04em" noWrap>
                BPMP Platform
              </Typography>
              <Typography variant="caption" color="primary.main" fontWeight={650} noWrap sx={{ display: "block" }}>
                Enterprise Operations Hub
              </Typography>
            </Box>
          ) : null}
        </Stack>

        {/* Quick Access Command Palette Trigger */}
        <Box sx={{ px: 1.25, pt: 1.25, pb: 0.75 }}>
          <Tooltip title={collapsed ? "Quick Jump (Ctrl+K)" : ""} placement="right">
            <Button
              fullWidth
              type="button"
              aria-label="Open quick access command palette"
              onClick={() => { setPaletteQuery(""); setPaletteOpen(true); }}
              sx={{
                justifyContent: collapsed ? "center" : "space-between",
                px: collapsed ? 1 : 1.25,
                py: 0.75,
                borderRadius: 2,
                border: "1px solid #dfe7e2",
                bgcolor: "#f7faf8",
                color: "text.secondary",
                fontSize: 12.5,
                fontWeight: 600,
                "&:hover": { bgcolor: "#eef5f0", borderColor: "#c5d8cc" },
              }}
            >
              <Stack direction="row" spacing={1} alignItems="center">
                <Box aria-hidden="true" component="span" sx={{ fontSize: 14, lineHeight: 1 }}>⌕</Box>
                {!collapsed ? <span>Quick jump…</span> : null}
              </Stack>
              {!collapsed ? (
                <Box
                  component="kbd"
                  sx={{
                    px: 0.75,
                    py: 0.15,
                    borderRadius: 1,
                    bgcolor: "#ffffff",
                    border: "1px solid #d8e1dc",
                    fontSize: 10.5,
                    fontWeight: 700,
                    fontFamily: "inherit",
                    color: "text.secondary",
                  }}
                >
                  Ctrl K
                </Box>
              ) : null}
            </Button>
          </Tooltip>
          {onOpenIntake ? (
            <Tooltip title={collapsed ? "Tạo hồ sơ" : ""} placement="right">
              <Button
                type="button"
                variant={intakeActive ? "contained" : "outlined"}
                color="success"
                fullWidth
                size="small"
                onClick={onOpenIntake}
                sx={{
                  mt: 1,
                  justifyContent: collapsed ? "center" : "flex-start",
                  fontWeight: 750,
                  borderRadius: 2,
                  py: 0.75,
                }}
              >
                {collapsed ? "+" : "+ Tạo hồ sơ"}
              </Button>
            </Tooltip>
          ) : null}
        </Box>

        {/* Navigation Scroll Area */}
        <Box
          component="nav"
          aria-label="Workspace modules"
          sx={{
            px: 1.25,
            py: 0.75,
            flex: 1,
            overflowY: "auto",
            "&::-webkit-scrollbar": { width: 5 },
            "&::-webkit-scrollbar-thumb": { bgcolor: "#d7e0da", borderRadius: 4 },
          }}
        >
          {/* Quick Access Recent Chips */}
          {!collapsed && prefs.showQuickAccess && recentRemotes.length > 0 && !query ? (
            <Box sx={{ mb: 1.5, px: 0.5 }}>
              <Typography variant="overline" color="text.secondary" sx={{ px: 0.75, fontWeight: 750, letterSpacing: ".08em", fontSize: 10.5 }}>
                Recent
              </Typography>
              <Stack direction="row" spacing={0.6} flexWrap="wrap" useFlexGap sx={{ mt: 0.5 }}>
                {recentRemotes.map((r) => (
                  <Chip
                    key={`recent-${r.name}`}
                    size="small"
                    label={formatRemoteName(r.name)}
                    onClick={() => handleSelectRemote(r)}
                    variant={r.name === activeRemoteName ? "filled" : "outlined"}
                    color={r.name === activeRemoteName ? "primary" : "default"}
                    sx={{
                      height: 24,
                      fontSize: 11.5,
                      fontWeight: 600,
                      textTransform: "capitalize",
                      borderColor: "#dbe4de",
                    }}
                  />
                ))}
              </Stack>
            </Box>
          ) : null}

          {/* Favorites Section */}
          {favoriteRemotes.length > 0 ? (
            <Box sx={{ mb: 1.5 }}>
              {!collapsed ? (
                <Typography
                  variant="overline"
                  sx={{ px: 1.25, fontWeight: 750, letterSpacing: ".08em", fontSize: 10.5, color: "#b45309", display: "block" }}
                >
                  ★ Favorites ({favoriteRemotes.length})
                </Typography>
              ) : null}
              <Stack component="ul" spacing={0.35} sx={{ m: 0, mt: 0.4, p: 0, listStyle: "none" }}>
                {favoriteRemotes.map((remote) => renderModuleRow(remote, "fav"))}
              </Stack>
              <Divider sx={{ mt: 1.25, borderColor: "#eef2ef" }} />
            </Box>
          ) : null}

          {/* Categorized or Flat Module Lists */}
          {prefs.groupByCategory && !collapsed && !query ? (
            <Stack spacing={1.25}>
              {SIDEBAR_CATEGORIES.map((cat) => {
                const items = visibleRemotes.filter(
                  (r) => getModuleMetadata(r.name, moduleMetadataOverrides).category === cat.id,
                );
                if (items.length === 0) return null;
                const isSectionCollapsed = Boolean(prefs.collapsedSections[cat.id]);
                return (
                  <Box key={cat.id}>
                    <Button
                      fullWidth
                      type="button"
                      onClick={() => toggleSection(cat.id)}
                      aria-expanded={!isSectionCollapsed}
                      sx={{
                        justifyContent: "space-between",
                        px: 1.25,
                        py: 0.3,
                        minHeight: 26,
                        color: "text.secondary",
                        "&:hover": { bgcolor: "#f5f8f6" },
                      }}
                    >
                      <Typography variant="overline" sx={{ fontWeight: 750, letterSpacing: ".08em", fontSize: 10.5, lineHeight: 1.2 }}>
                        {cat.label}
                      </Typography>
                      <Typography variant="caption" color="text.secondary" sx={{ fontSize: 11, fontWeight: 700 }}>
                        {items.length} {isSectionCollapsed ? "▸" : "▾"}
                      </Typography>
                    </Button>
                    {!isSectionCollapsed ? (
                      <Stack component="ul" spacing={0.35} sx={{ m: 0, mt: 0.35, p: 0, listStyle: "none" }}>
                        {items.map((remote) => renderModuleRow(remote, cat.id))}
                      </Stack>
                    ) : null}
                  </Box>
                );
              })}
            </Stack>
          ) : (
            <Box>
              {!collapsed ? (
                <Typography variant="overline" color="text.secondary" sx={{ px: 1.25, fontWeight: 750, letterSpacing: ".09em", fontSize: 10.5 }}>
                  Workspace
                </Typography>
              ) : null}
              <Stack component="ul" spacing={0.4} sx={{ m: 0, mt: 0.6, p: 0, listStyle: "none" }}>
                {visibleRemotes.map((remote) => renderModuleRow(remote, "all"))}
                {remotes.length === 0 && !collapsed ? (
                  <Typography component="li" variant="caption" color="text.secondary" sx={{ px: 1.25, py: 1 }}>
                    No modules are available for this session.
                  </Typography>
                ) : null}
                {remotes.length > 0 && visibleRemotes.length === 0 && !collapsed ? (
                  <Typography component="li" variant="caption" color="text.secondary" sx={{ px: 1.25, py: 1 }}>
                    No matching modules.
                  </Typography>
                ) : null}
              </Stack>
            </Box>
          )}
        </Box>

        {/* Footer: Customize & Collapse Controls */}
        <Stack spacing={0.5} sx={{ p: 1.25, borderTop: "1px solid #eef2ef", bgcolor: "#fafcfa" }}>
          <Tooltip title={collapsed ? "Customize sidebar" : ""} placement="right">
            <Button
              fullWidth
              type="button"
              aria-label="Customize sidebar"
              onClick={() => setSettingsOpen(true)}
              sx={{
                justifyContent: collapsed ? "center" : "flex-start",
                color: "text.secondary",
                fontSize: 12,
                fontWeight: 600,
                py: 0.65,
                "&:hover": { bgcolor: "#edf3ef" },
              }}
            >
              <Box aria-hidden="true" component="span" sx={{ fontSize: 15, lineHeight: 1, mr: collapsed ? 0 : 1 }}>⚙</Box>
              {!collapsed ? "Customize sidebar" : null}
            </Button>
          </Tooltip>
          <Button
            fullWidth
            type="button"
            onClick={onToggleCollapsed}
            aria-label={collapsed ? "Expand navigation" : "Collapse navigation"}
            aria-expanded={!collapsed}
            sx={{
              justifyContent: collapsed ? "center" : "flex-start",
              color: "text.secondary",
              fontSize: 12,
              fontWeight: 600,
              py: 0.65,
              "&:hover": { bgcolor: "#edf3ef" },
            }}
          >
            <Box aria-hidden="true" component="span" sx={{ fontSize: 18, lineHeight: 1, mr: collapsed ? 0 : 1 }}>
              {collapsed ? "›" : "‹"}
            </Box>
            {!collapsed ? "Collapse navigation" : null}
          </Button>
        </Stack>
      </Box>

      {/* Quick Access Command Palette Dialog (Ctrl+K) */}
      <Dialog open={paletteOpen} onClose={() => setPaletteOpen(false)} maxWidth="sm" fullWidth>
        <DialogTitle sx={{ pb: 1 }}>Quick Access — Jump to Module</DialogTitle>
        <DialogContent>
          <TextField
            autoFocus
            fullWidth
            size="small"
            placeholder="Search by module name, feature (e.g., template, sftp, mdm, allocation)…"
            value={paletteQuery}
            onChange={(e) => setPaletteQuery(e.target.value)}
            sx={{ mt: 0.5, mb: 1.5 }}
          />
          <Stack spacing={0.5} sx={{ maxHeight: 320, overflowY: "auto" }}>
            {paletteMatches.length === 0 ? (
              <Typography variant="body2" color="text.secondary" sx={{ py: 2, textAlign: "center" }}>
                No matching modules found.
              </Typography>
            ) : paletteMatches.map((remote) => {
              const label = formatRemoteName(remote.name);
              const meta = getModuleMetadata(remote.name, moduleMetadataOverrides);
              const isFav = prefs.favorites.includes(remote.name);
              return (
                <Button
                  key={`pal-${remote.name}`}
                  fullWidth
                  onClick={() => {
                    handleSelectRemote(remote);
                    setPaletteOpen(false);
                  }}
                  sx={{
                    justifyContent: "space-between",
                    px: 1.5,
                    py: 1,
                    borderRadius: 1.5,
                    color: "text.primary",
                    textTransform: "capitalize",
                    "&:hover": { bgcolor: "#eef6f1" },
                  }}
                >
                  <Stack direction="row" spacing={1.25} alignItems="center">
                    <ModuleIcon iconKey={meta.iconKey} active={remote.name === activeRemoteName} />
                    <Box sx={{ textAlign: "left" }}>
                      <Typography variant="body2" fontWeight={700}>{label}</Typography>
                      <Typography variant="caption" color="text.secondary" sx={{ textTransform: "none" }}>
                        {meta.description}
                      </Typography>
                    </Box>
                  </Stack>
                  {isFav ? <Chip size="small" label="★ Favorite" sx={{ bgcolor: "#fef3c7", color: "#92400e", fontWeight: 700 }} /> : null}
                </Button>
              );
            })}
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setPaletteOpen(false)}>Close</Button>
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
                  checked={prefs.showQuickAccess}
                  onChange={(_, checked) => updatePrefs((p) => ({ ...p, showQuickAccess: checked }))}
                />
              }
              label="Show Recent quick access chips"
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
