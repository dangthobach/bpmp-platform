import { Component, useMemo, type ErrorInfo, type PropsWithChildren, type ReactNode } from "react";
import {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Alert,
  AppBar,
  Box,
  Button,
  Card,
  CardContent,
  CardHeader,
  Chip,
  CircularProgress,
  Container,
  CssBaseline,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Divider,
  FormControl,
  FormControlLabel,
  InputLabel,
  List,
  ListItem,
  ListItemButton,
  ListItemText,
  MenuItem,
  Paper,
  Select,
  Skeleton,
  Stack,
  Switch,
  Tab,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  Tabs,
  TextField,
  ThemeProvider,
  Toolbar,
  Tooltip,
  Typography,
  createTheme,
} from "@mui/material";

const theme = createTheme({
  cssVariables: true,
  typography: {
    fontFamily: 'Inter, "Segoe UI", Arial, sans-serif',
    button: { textTransform: "none", fontWeight: 650 },
    h2: { fontSize: "1.25rem", fontWeight: 750, letterSpacing: "-0.02em", lineHeight: 1.3 },
    h3: { fontSize: "1.05rem", fontWeight: 700, letterSpacing: "-0.015em", lineHeight: 1.35 },
    h5: { fontSize: "1.125rem", fontWeight: 700, letterSpacing: "-0.015em" },
    h6: { fontSize: "0.975rem", fontWeight: 700, letterSpacing: "-0.01em" },
  },
  palette: {
    primary: { main: "#228255", dark: "#176b45", light: "#dff2e8" },
    background: { default: "#f5f7f5", paper: "#ffffff" },
    text: { primary: "#202622", secondary: "#647069" },
    divider: "#e2e7e3",
  },
  shape: { borderRadius: 10 },
  components: {
    MuiPaper: { styleOverrides: { root: { backgroundImage: "none", borderColor: "#e2e7e3" } } },
    MuiButton: { styleOverrides: { root: { borderRadius: 8, boxShadow: "none", "&:hover": { boxShadow: "none" } } } },
    MuiTableCell: {
      styleOverrides: {
        head: { fontWeight: 700, fontSize: "0.75rem", textTransform: "uppercase", letterSpacing: "0.04em", color: "#5c6861", backgroundColor: "#f7faf8", borderBottom: "1px solid #e2e7e3" },
        body: { fontSize: "0.84rem", borderBottom: "1px solid #eef2ef" },
      },
    },
    MuiTabs: {
      styleOverrides: {
        root: { minHeight: 42 },
        indicator: { height: 2.5, borderRadius: "2px 2px 0 0" },
      },
    },
    MuiTab: {
      styleOverrides: {
        root: { minHeight: 42, textTransform: "none", fontWeight: 650, fontSize: "0.875rem" },
      },
    },
  },
});

export interface OdsThemeProviderProps extends PropsWithChildren {
  mode?: "light" | "dark";
  primaryColor?: string;
}

export function OdsThemeProvider({ children, mode = "light", primaryColor }: OdsThemeProviderProps): ReactNode {
  const activeTheme = useMemo(() => {
    if (mode === "light" && !primaryColor) return theme;
    return createTheme(theme, {
      palette: {
        mode,
        ...(primaryColor ? { primary: { main: primaryColor } } : {}),
        ...(mode === "dark"
          ? {
              background: { default: "#0f1412", paper: "#171d1a" },
              text: { primary: "#edf2ef", secondary: "#a3b1a8" },
              divider: "#28332d",
            }
          : {}),
      },
    });
  }, [mode, primaryColor]);
  return <ThemeProvider theme={activeTheme}><CssBaseline />{children}</ThemeProvider>;
}

export interface ConfirmDialogProps {
  open: boolean;
  title: string;
  description: string;
  confirmLabel?: string;
  cancelLabel?: string;
  destructive?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmDialog({
  open,
  title,
  description,
  confirmLabel = "Confirm",
  cancelLabel = "Cancel",
  destructive = false,
  busy = false,
  onConfirm,
  onCancel,
}: ConfirmDialogProps): ReactNode {
  return (
    <Dialog
      open={open}
      onClose={busy ? undefined : onCancel}
      aria-labelledby="ods-confirm-dialog-title"
      aria-describedby="ods-confirm-dialog-description"
      maxWidth="xs"
      fullWidth
    >
      <DialogTitle id="ods-confirm-dialog-title">{title}</DialogTitle>
      <DialogContent>
        <Typography id="ods-confirm-dialog-description" variant="body2" color="text.secondary">
          {description}
        </Typography>
      </DialogContent>
      <DialogActions sx={{ px: 3, pb: 2 }}>
        <Button variant="outlined" onClick={onCancel} disabled={busy}>
          {cancelLabel}
        </Button>
        <Button
          variant="contained"
          color={destructive ? "error" : "primary"}
          onClick={onConfirm}
          disabled={busy}
          autoFocus
        >
          {confirmLabel}
        </Button>
      </DialogActions>
    </Dialog>
  );
}

interface ErrorBoundaryProps {
  children: ReactNode;
  fallbackTitle?: string;
}

interface ErrorBoundaryState {
  error: Error | null;
}

export class OdsErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  override state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  override componentDidCatch(_error: Error, _info: ErrorInfo): void {
    // Error captured in state for user-visible recovery UI.
  }

  override render(): ReactNode {
    if (this.state.error) {
      return (
        <ErrorPanel
          title={this.props.fallbackTitle ?? "Unexpected workspace error"}
          detail={this.state.error.message}
          onRetry={() => this.setState({ error: null })}
        />
      );
    }
    return this.props.children;
  }
}

export type OdsLocale = "vi" | "en";

const I18N_DICTIONARY: Record<OdsLocale, Record<string, string>> = {
  vi: {
    "common.save": "Lưu",
    "common.cancel": "Hủy",
    "common.delete": "Xóa",
    "common.confirm": "Xác nhận",
    "common.validate": "Kiểm tra",
    "common.retry": "Thử lại",
  },
  en: {
    "common.save": "Save",
    "common.cancel": "Cancel",
    "common.delete": "Delete",
    "common.confirm": "Confirm",
    "common.validate": "Validate",
    "common.retry": "Retry",
  },
};

export function translate(locale: OdsLocale, key: string): string {
  return I18N_DICTIONARY[locale]?.[key] ?? I18N_DICTIONARY.en[key] ?? key;
}

export function Page({ title, children }: PropsWithChildren<{ title: string }>): ReactNode {
  return <Container maxWidth={false} sx={{ py: { xs: 2, md: 3 }, px: { xs: 2, md: 3 }, minHeight: "calc(100vh - 58px)" }}><Typography variant="h4" component="h1" sx={{ mb: 2.5, fontSize: { xs: "1.5rem", md: "1.75rem" }, fontWeight: 750, letterSpacing: "-0.035em" }}>{title}</Typography>{children}</Container>;
}

export function ShellHeader({ title, label = "ODS workspace" }: { title: string; label?: string }): ReactNode {
  return <AppBar position="sticky" elevation={0} sx={{ bgcolor: "rgba(255,255,255,.96)", color: "text.primary", borderBottom: "1px solid #e2e7e3", backdropFilter: "blur(12px)" }}><Toolbar sx={{ minHeight: "58px !important", px: { xs: 2, md: 3 }, gap: 1.25 }}>
    <Box aria-hidden="true" sx={{ width: 30, height: 30, display: "grid", placeItems: "center", borderRadius: 2, bgcolor: "primary.main", color: "white", fontWeight: 800, fontSize: 13, boxShadow: "0 0 0 3px #e7f5ec" }}>B</Box>
    <Box sx={{ display: "grid", lineHeight: 1.15 }}><Typography variant="subtitle2" sx={{ fontWeight: 800, letterSpacing: ".035em" }}>{title}</Typography><Typography variant="caption" color="primary.main" sx={{ fontWeight: 650 }}>Process workspace</Typography></Box>
    <Box sx={{ flex: 1 }} />
    <Chip label={label} size="small" variant="outlined" sx={{ borderColor: "#b9dfca", color: "primary.dark", bgcolor: "#eff9f3", fontWeight: 650 }} />
  </Toolbar></AppBar>;
}

export function ErrorPanel({ title, detail, onRetry }: { title: string; detail?: string; onRetry?: () => void }): ReactNode {
  return <Alert severity="error" action={onRetry ? <Button color="inherit" onClick={onRetry}>Retry</Button> : undefined}>
    <Typography fontWeight={700}>{title}</Typography>{detail ? <Typography>{detail}</Typography> : null}
  </Alert>;
}

export function LoadingPanel({ label }: { label: string }): ReactNode {
  return <Stack direction="row" spacing={2} alignItems="center" role="status"><CircularProgress size={22} /><Typography>{label}</Typography></Stack>;
}

export interface SimpleListItem {
  id: string;
  primary: string;
  secondary?: string;
  onClick?: () => void;
  action?: ReactNode;
}

export function SimpleList({ items, emptyLabel }: { items: SimpleListItem[]; emptyLabel: string }): ReactNode {
  if (items.length === 0) return <Paper variant="outlined" sx={{ p: 4, textAlign: "center", borderStyle: "dashed", bgcolor: "#fbfcfb" }}><Typography color="text.secondary">{emptyLabel}</Typography></Paper>;
  return <List disablePadding sx={{ display: "grid", gap: 1 }}>{items.map((item) => (
    <ListItem key={item.id} disablePadding sx={{ border: "1px solid #e5eae6", borderRadius: 2, bgcolor: "background.paper", overflow: "hidden", alignItems: "stretch", "&:hover": { borderColor: "#b9dfca", bgcolor: "#fcfefc" } }}>
      {item.onClick ? (
        <ListItemButton onClick={item.onClick} sx={{ minWidth: 0, py: 1.5, px: 2, gap: 1.5, "&:hover": { bgcolor: "transparent" } }}>
          <Box aria-hidden="true" sx={{ width: 34, height: 34, flex: "0 0 auto", display: "grid", placeItems: "center", borderRadius: 1.5, bgcolor: "#e8f5ed", color: "primary.dark", fontWeight: 750, fontSize: 12 }}>{item.primary.trim().slice(0, 1).toUpperCase()}</Box>
          <ListItemText primary={item.primary} secondary={item.secondary} primaryTypographyProps={{ fontWeight: 700, fontSize: 13 }} secondaryTypographyProps={{ fontSize: 11.5, sx: { mt: 0.35 } }} />
        </ListItemButton>
      ) : <ListItemText sx={{ px: 2, py: 1.5 }} primary={item.primary} secondary={item.secondary} />}
      {item.action ? <Box sx={{ display: "flex", alignItems: "center", gap: 1, px: 1.5, flexShrink: 0 }}>{item.action}</Box> : null}
    </ListItem>
  ))}</List>;
}

export function SlaBadge({ deadlineEpochMs }: { deadlineEpochMs?: number | undefined }): ReactNode {
  if (!deadlineEpochMs) return null;
  const now = Date.now();
  const diffHours = (deadlineEpochMs - now) / (1000 * 60 * 60);
  if (diffHours < 0) {
    return <Chip label="SLA Breached" size="small" color="error" variant="filled" />;
  }
  if (diffHours < 2) {
    return <Chip label={`At Risk (${Math.max(1, Math.ceil(diffHours * 60))}m)`} size="small" color="warning" variant="filled" />;
  }
  return <Chip label={`Due in ${Math.round(diffHours)}h`} size="small" color="success" variant="outlined" />;
}

export function StalenessIndicator({
  lastSyncedAt,
  onRefresh,
  isRefreshing,
}: {
  lastSyncedAt?: Date;
  onRefresh?: () => void;
  isRefreshing?: boolean;
}): ReactNode {
  const formatted = lastSyncedAt ? lastSyncedAt.toLocaleTimeString() : "Never";
  return (
    <Stack direction="row" spacing={1} alignItems="center" sx={{ mb: 1.5 }}>
      <Typography variant="caption" color="text.secondary">
        Last reconciled: {formatted}
      </Typography>
      {onRefresh && (
        <Button size="small" variant="text" onClick={onRefresh} disabled={isRefreshing}>
          {isRefreshing ? "Refreshing..." : "Reconcile"}
        </Button>
      )}
    </Stack>
  );
}

export function StatusPanel({
  title,
  detail,
  pending = false,
}: {
  title: string;
  detail?: string;
  pending?: boolean;
}): ReactNode {
  return (
    <Alert severity={pending ? "info" : "success"} role="status" aria-live="polite">
      <Typography fontWeight={700}>{title}</Typography>
      {detail ? <Typography>{detail}</Typography> : null}
    </Alert>
  );
}

export function SectionCard({
  title,
  subtitle,
  action,
  children,
}: PropsWithChildren<{ title: string; subtitle?: string; action?: ReactNode }>): ReactNode {
  return (
    <Paper variant="outlined" sx={{ borderRadius: 2.5, overflow: "hidden", bgcolor: "background.paper" }}>
      <Box sx={{ px: 2.5, py: 2, borderBottom: "1px solid #edf1ee", display: "flex", alignItems: "center", justifyContent: "space-between", gap: 2, flexWrap: "wrap", bgcolor: "#fbfdfb" }}>
        <Box sx={{ minWidth: 0 }}>
          <Typography variant="h6" sx={{ fontWeight: 750, color: "text.primary" }}>{title}</Typography>
          {subtitle ? <Typography variant="body2" color="text.secondary" sx={{ mt: 0.25 }}>{subtitle}</Typography> : null}
        </Box>
        {action ? <Stack direction="row" spacing={1} alignItems="center" sx={{ flexShrink: 0 }}>{action}</Stack> : null}
      </Box>
      <Box sx={{ p: 2.5 }}>{children}</Box>
    </Paper>
  );
}

export function KpiCard({
  label,
  value,
  hint,
  tone = "default",
}: {
  label: string;
  value: string | number;
  hint?: string;
  tone?: "default" | "success" | "warning" | "error";
}): ReactNode {
  const accent = tone === "success" ? "#176b45" : tone === "warning" ? "#b45309" : tone === "error" ? "#b91c1c" : "#202622";
  return (
    <Paper variant="outlined" sx={{ p: 2, borderRadius: 2, bgcolor: "background.paper", minWidth: 0 }}>
      <Typography variant="caption" color="text.secondary" sx={{ fontWeight: 700, textTransform: "uppercase", letterSpacing: "0.05em" }}>
        {label}
      </Typography>
      <Typography variant="h4" sx={{ mt: 0.5, fontWeight: 800, fontSize: "1.5rem", color: accent, letterSpacing: "-0.02em" }}>
        {value}
      </Typography>
      {hint ? <Typography variant="caption" color="text.secondary" sx={{ display: "block", mt: 0.25 }}>{hint}</Typography> : null}
    </Paper>
  );
}

export function EmptyState({ title, detail, action }: { title: string; detail?: string; action?: ReactNode }): ReactNode {
  return (
    <Paper variant="outlined" sx={{ p: 4, textAlign: "center", borderStyle: "dashed", borderColor: "#d4ddd7", bgcolor: "#fafcfa", borderRadius: 2 }}>
      <Typography variant="subtitle1" sx={{ fontWeight: 700, color: "text.primary" }}>{title}</Typography>
      {detail ? <Typography variant="body2" color="text.secondary" sx={{ mt: 0.5, maxWidth: 520, mx: "auto" }}>{detail}</Typography> : null}
      {action ? <Box sx={{ mt: 2 }}>{action}</Box> : null}
    </Paper>
  );
}

export {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Alert,
  Box,
  Button,
  Card,
  CardContent,
  CardHeader,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Divider,
  FormControl,
  FormControlLabel,
  InputLabel,
  MenuItem,
  Paper,
  Select,
  Skeleton,
  Stack,
  Switch,
  Tab,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  Tabs,
  TextField,
  Tooltip,
  Typography,
};
