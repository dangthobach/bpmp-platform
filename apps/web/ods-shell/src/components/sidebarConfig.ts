export type SidebarDensity = "comfortable" | "compact";

export type SidebarSectionId = "foundation" | "nextgen-bpmp" | "ods";
export type SidebarSectionLayout = "grid" | "list";

export interface SidebarSectionDef {
  id: SidebarSectionId;
  label: string;
  layout: SidebarSectionLayout;
}

export type SidebarIconKey =
  | "automation"
  | "notification"
  | "rule-engine"
  | "intake"
  | "tasklist"
  | "template"
  | "mdm"
  | "identity"
  | "modeler"
  | "operation"
  | "optimization"
  | "task-management"
  | "batches"
  | "sanctions"
  | "default";

export interface SidebarNavItem {
  id: string;
  label: string;
  section: SidebarSectionId;
  remoteName: string;
  path: string;
  description: string;
  keywords: string[];
  iconKey: SidebarIconKey;
  defaultPinned?: boolean;
}

export interface ModuleMetadata {
  category: SidebarSectionId;
  description: string;
  keywords: string[];
  iconKey: SidebarIconKey;
}

export interface SidebarPreferences {
  favorites: string[];
  recents: string[];
  collapsedSections: Record<string, boolean>;
  density: SidebarDensity;
  showQuickAccess: boolean;
  showDescriptions: boolean;
  groupByCategory: boolean;
}

export const SIDEBAR_SECTIONS: readonly SidebarSectionDef[] = [
  { id: "foundation", label: "Foundation Services", layout: "grid" },
  { id: "nextgen-bpmp", label: "Nextgen BPMP", layout: "list" },
  { id: "ods", label: "ODS", layout: "list" },
];

export const DEFAULT_SIDEBAR_ITEMS: readonly SidebarNavItem[] = [
  // Foundation Services (2-column card grid)
  {
    id: "automation",
    label: "Automation Trigger",
    section: "foundation",
    remoteName: "integration-mfe",
    path: "/integrations",
    description: "Endpoints, SFTP & Data Transform",
    keywords: ["automation", "integration", "api", "sftp", "trigger", "esb", "t24"],
    iconKey: "automation",
  },
  {
    id: "notifications",
    label: "Thông báo",
    section: "foundation",
    remoteName: "notification-mfe",
    path: "/notifications",
    description: "Multi-channel templates & alerts",
    keywords: ["notification", "thông báo", "email", "sms", "teams", "alert", "push"],
    iconKey: "notification",
  },
  {
    id: "rule-engine",
    label: "Rule Engine",
    section: "foundation",
    remoteName: "studio-mfe",
    path: "/studio?tab=rules",
    description: "DMN decision tables & FEEL rules",
    keywords: ["rule", "dmn", "decision", "feel", "studio"],
    iconKey: "rule-engine",
  },
  {
    id: "intake",
    label: "Tạo hồ sơ",
    section: "foundation",
    remoteName: "case-mfe",
    path: "/intake",
    description: "Khởi tạo hồ sơ dịch vụ & biểu mẫu",
    keywords: ["tạo hồ sơ", "case", "intake", "dossier", "onboarding", "loan", "application"],
    iconKey: "intake",
    defaultPinned: true,
  },
  {
    id: "tasklist",
    label: "Tasklist",
    section: "foundation",
    remoteName: "task-mfe",
    path: "/tasks",
    description: "Work items, queues & SLA",
    keywords: ["task", "tasklist", "inbox", "human", "work", "claim", "delegate"],
    iconKey: "tasklist",
  },
  {
    id: "template",
    label: "Template",
    section: "foundation",
    remoteName: "document-mfe",
    path: "/documents",
    description: "CSP/ECM storage & document templates",
    keywords: ["document", "template", "file", "docx", "pdf", "ocr", "csp", "ecm"],
    iconKey: "template",
  },
  {
    id: "mdm",
    label: "MDM",
    section: "foundation",
    remoteName: "admin-mfe",
    path: "/admin?tab=mdm",
    description: "Master Data Management & Allocation",
    keywords: ["admin", "mdm", "allocation", "master data", "catalog"],
    iconKey: "mdm",
  },

  // Nextgen BPMP (list rows)
  {
    id: "identity",
    label: "Identity",
    section: "nextgen-bpmp",
    remoteName: "admin-mfe",
    path: "/admin",
    description: "MDM, Allocation, Tenants & Audit",
    keywords: ["identity", "admin", "rbac", "tenant", "audit", "allocation", "maker", "checker"],
    iconKey: "identity",
    defaultPinned: true,
  },
  {
    id: "modeler",
    label: "Modeler",
    section: "nextgen-bpmp",
    remoteName: "studio-mfe",
    path: "/studio",
    description: "BPMN, DMN rules & config",
    keywords: ["modeler", "studio", "bpmn", "dmn", "deploy", "form"],
    iconKey: "modeler",
  },
  {
    id: "operation",
    label: "Operation",
    section: "nextgen-bpmp",
    remoteName: "monitoring-mfe",
    path: "/monitoring",
    description: "Live telemetry, instances & incidents",
    keywords: ["operation", "monitoring", "cockpit", "incident", "metrics", "health"],
    iconKey: "operation",
  },
  {
    id: "optimization",
    label: "Optimization",
    section: "nextgen-bpmp",
    remoteName: "monitoring-mfe",
    path: "/monitoring?tab=optimization",
    description: "SLA analytics & process optimization",
    keywords: ["optimization", "sla", "report", "analytics", "bottleneck"],
    iconKey: "optimization",
  },
  {
    id: "task-management",
    label: "Task Management",
    section: "nextgen-bpmp",
    remoteName: "task-mfe",
    path: "/tasks?tab=management",
    description: "Task routing, escalation & SLA queues",
    keywords: ["task management", "queue", "escalation", "workload"],
    iconKey: "task-management",
  },

  // ODS (list rows)
  {
    id: "batches-retail",
    label: "Batches Retail",
    section: "ods",
    remoteName: "case-mfe",
    path: "/cases",
    description: "Customer cases & lifecycle",
    keywords: ["case", "batches", "retail", "ods", "case 360"],
    iconKey: "batches",
  },
  {
    id: "sanctions-control",
    label: "Kiểm soát chế tài",
    section: "ods",
    remoteName: "case-mfe",
    path: "/cases?view=sanctions",
    description: "Kiểm soát chế tài & tuân thủ hồ sơ",
    keywords: ["kiểm soát chế tài", "sanctions", "compliance", "ods", "case"],
    iconKey: "sanctions",
  },
];

export const DEFAULT_MODULE_METADATA: Record<string, ModuleMetadata> = {
  "case-mfe": {
    category: "foundation",
    description: "Customer cases & lifecycle",
    keywords: ["case", "dossier", "onboarding", "loan", "application", "tạo hồ sơ"],
    iconKey: "intake",
  },
  "task-mfe": {
    category: "foundation",
    description: "Work items, queues & SLA",
    keywords: ["task", "inbox", "human", "work", "claim", "delegate"],
    iconKey: "tasklist",
  },
  "document-mfe": {
    category: "foundation",
    description: "CSP/ECM storage & templates",
    keywords: ["document", "file", "template", "docx", "pdf", "ocr", "csp", "ecm"],
    iconKey: "template",
  },
  "integration-mfe": {
    category: "foundation",
    description: "Endpoints, SFTP & Data Transform",
    keywords: ["integration", "api", "sftp", "query", "procedure", "esb", "t24"],
    iconKey: "automation",
  },
  "notification-mfe": {
    category: "foundation",
    description: "Multi-channel templates & alerts",
    keywords: ["notification", "email", "sms", "teams", "alert", "push"],
    iconKey: "notification",
  },
  "monitoring-mfe": {
    category: "nextgen-bpmp",
    description: "Live telemetry & SLA metrics",
    keywords: ["monitoring", "metrics", "sla", "cockpit", "report", "health"],
    iconKey: "operation",
  },
  "studio-mfe": {
    category: "nextgen-bpmp",
    description: "BPMN, DMN rules & config",
    keywords: ["studio", "bpmn", "dmn", "decision", "rule", "deploy", "form"],
    iconKey: "modeler",
  },
  "admin-mfe": {
    category: "nextgen-bpmp",
    description: "MDM, Allocation, Tenants & Audit",
    keywords: ["admin", "mdm", "allocation", "maker", "checker", "tenant", "audit", "identity"],
    iconKey: "identity",
  },
};

export const DEFAULT_SIDEBAR_PREFERENCES: SidebarPreferences = {
  favorites: ["intake", "identity"],
  recents: [],
  collapsedSections: {},
  density: "comfortable",
  showQuickAccess: true,
  showDescriptions: false,
  groupByCategory: true,
};

export function getModuleMetadata(
  remoteName: string,
  overrides?: Record<string, Partial<ModuleMetadata>>,
): ModuleMetadata {
  const base = DEFAULT_MODULE_METADATA[remoteName] ?? {
    category: "ods" as const,
    description: "Workspace module",
    keywords: [remoteName],
    iconKey: "default" as const,
  };
  const custom = overrides?.[remoteName];
  return custom ? { ...base, ...custom } : base;
}

export function loadSidebarPreferences(storageKey: string): SidebarPreferences {
  try {
    if (typeof window === "undefined" || !window.localStorage) return DEFAULT_SIDEBAR_PREFERENCES;
    const raw = window.localStorage.getItem(storageKey);
    if (!raw) return DEFAULT_SIDEBAR_PREFERENCES;
    const parsed = JSON.parse(raw) as Partial<SidebarPreferences>;
    return {
      favorites: Array.isArray(parsed.favorites)
        ? parsed.favorites.filter((x): x is string => typeof x === "string")
        : DEFAULT_SIDEBAR_PREFERENCES.favorites,
      recents: Array.isArray(parsed.recents)
        ? parsed.recents.filter((x): x is string => typeof x === "string").slice(0, 6)
        : [],
      collapsedSections:
        parsed.collapsedSections && typeof parsed.collapsedSections === "object"
          ? parsed.collapsedSections
          : {},
      density: parsed.density === "compact" ? "compact" : "comfortable",
      showQuickAccess: typeof parsed.showQuickAccess === "boolean" ? parsed.showQuickAccess : true,
      showDescriptions: typeof parsed.showDescriptions === "boolean" ? parsed.showDescriptions : false,
      groupByCategory: typeof parsed.groupByCategory === "boolean" ? parsed.groupByCategory : true,
    };
  } catch {
    return DEFAULT_SIDEBAR_PREFERENCES;
  }
}

export function saveSidebarPreferences(storageKey: string, prefs: SidebarPreferences): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(storageKey, JSON.stringify(prefs));
  } catch {
    // ignore quota / private-mode storage errors
  }
}
