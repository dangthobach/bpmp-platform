import type { ReactNode } from "react";
import { Box, Button, Chip, FormControl, InputLabel, MenuItem, Select, Stack, TextField, Typography } from "@ods/shared-ui";

export interface NavbarProjectOption {
  id: string;
  name: string;
  project_key?: string;
}

export interface NavbarTenantOption {
  tenant_id: string;
  tenant_code?: string;
  tenant_name?: string;
  is_current?: boolean;
}

interface Props {
  title: string;
  localPreview: boolean;
  canSearchModules: boolean;
  moduleSearch: string;
  loading: boolean;
  sidebarCollapsed?: boolean | undefined;
  onToggleSidebar?: (() => void) | undefined;
  tenantLabel?: string | undefined;
  tenantTitle?: string | undefined;
  tenants?: readonly NavbarTenantOption[] | undefined;
  activeTenantId?: string | undefined;
  onSwitchTenant?: ((tenantId: string) => void) | undefined;
  actorLabel?: string | undefined;
  actorTitle?: string | undefined;
  projects?: readonly NavbarProjectOption[] | undefined;
  activeProjectId?: string | undefined;
  onSelectProject?: ((projectId: string) => void) | undefined;
  onModuleSearch(value: string): void;
  onRefresh(): void;
  onOpenNotifications?: (() => void) | undefined;
  onLogout?: (() => void) | undefined;
}

export function WorkspaceNavbar({
  title,
  localPreview,
  canSearchModules,
  moduleSearch,
  loading,
  sidebarCollapsed = false,
  onToggleSidebar,
  tenantLabel,
  tenantTitle,
  tenants,
  activeTenantId,
  onSwitchTenant,
  actorLabel,
  actorTitle,
  projects,
  activeProjectId,
  onSelectProject,
  onModuleSearch,
  onRefresh,
  onOpenNotifications,
  onLogout,
}: Props): ReactNode {
  return <Box component="header" role="region" aria-label="Workspace toolbar" sx={{ minHeight: 58, px: { xs: 2, md: 3 }, display: "flex", alignItems: "center", justifyContent: "space-between", gap: 2, bgcolor: "rgba(255,255,255,.94)", borderBottom: "1px solid #e2e7e3", position: "sticky", top: 0, zIndex: 5, backdropFilter: "blur(12px)" }}>
    <Stack direction="row" spacing={1} alignItems="center" sx={{ minWidth: 0 }}>
      {onToggleSidebar ? (
        <Box
          component="button"
          type="button"
          onClick={onToggleSidebar}
          aria-label={sidebarCollapsed ? "Expand navigation" : "Collapse navigation"}
          aria-expanded={!sidebarCollapsed}
          title={sidebarCollapsed ? "Mở rộng menu" : "Thu gọn menu"}
          sx={{
            width: 30,
            height: 30,
            border: "1px solid #e2e8f0",
            borderRadius: 1.5,
            bgcolor: "#ffffff",
            color: "#475569",
            display: "grid",
            placeItems: "center",
            cursor: "pointer",
            mr: 0.5,
            "&:hover": { bgcolor: "#f8fafc", borderColor: "#cbd5e1" },
          }}
        >
          <svg width={15} height={15} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
            <rect x="3" y="3" width="18" height="18" rx="2" />
            <path d="M9 3v18" />
          </svg>
        </Box>
      ) : null}
      <Typography variant="body2" color="text.secondary" noWrap>Organizations</Typography>
      <Typography aria-hidden="true" color="text.disabled">›</Typography>
      <Typography variant="body2" fontWeight={750} textTransform="capitalize" noWrap>{title}</Typography>
      {localPreview && <Chip size="small" label="Local preview" color="success" variant="outlined" />}
    </Stack>
    <Stack direction="row" spacing={1} alignItems="center">
      {canSearchModules && <TextField size="small" label="Find a module" value={moduleSearch} onChange={(event) => onModuleSearch(event.target.value)} sx={{ width: { xs: 145, sm: 220 } }} />}
      {onSelectProject && projects && projects.length > 0 && (
        <FormControl size="small" sx={{ minWidth: 180 }}>
          <InputLabel id="ods-global-project-select">Service / Project</InputLabel>
          <Select
            labelId="ods-global-project-select"
            label="Service / Project"
            value={activeProjectId ?? ""}
            onChange={(event) => onSelectProject(String(event.target.value))}
          >
            <MenuItem value="">All Projects</MenuItem>
            {projects.map((p) => (
              <MenuItem key={p.id} value={p.id}>{p.name}</MenuItem>
            ))}
          </Select>
        </FormControl>
      )}
      {onSwitchTenant && tenants && tenants.length > 1 ? (
        <FormControl size="small" sx={{ minWidth: 165 }}>
          <InputLabel id="ods-global-tenant-select">Tenant</InputLabel>
          <Select
            labelId="ods-global-tenant-select"
            label="Tenant"
            value={activeTenantId ?? ""}
            onChange={(event) => onSwitchTenant(String(event.target.value))}
          >
            {tenants.map((t) => (
              <MenuItem key={t.tenant_id} value={t.tenant_id}>
                {t.tenant_name || t.tenant_code || t.tenant_id}
              </MenuItem>
            ))}
          </Select>
        </FormControl>
      ) : (
        tenantLabel && <Chip size="small" label={tenantLabel} color="success" variant="outlined" title={tenantTitle} />
      )}
      {actorLabel && <Chip size="small" label={actorLabel} variant="outlined" title={actorTitle} />}
      {onOpenNotifications && (
        <Button type="button" variant="outlined" size="small" onClick={onOpenNotifications} title="Open Notification workspace">
          Notifications
        </Button>
      )}
      <Button type="button" variant="outlined" size="small" onClick={onRefresh} disabled={loading} title="Reload the signed module catalog">Refresh</Button>
      {onLogout && (
        <Button type="button" variant="outlined" color="inherit" size="small" onClick={onLogout} title="Sign out of current session">
          Sign out
        </Button>
      )}
    </Stack>
  </Box>;
}
