export type SidebarDensity = "comfortable" | "compact";

export type SidebarCategoryId = "operations" | "platform" | "governance";

export interface SidebarCategoryDef {
  id: SidebarCategoryId;
  label: string;
}

export interface ModuleMetadata {
  category: SidebarCategoryId;
  description: string;
  keywords: string[];
  iconKey: "case" | "task" | "document" | "integration" | "notification" | "studio" | "admin" | "monitoring" | "default";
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

export const SIDEBAR_CATEGORIES: readonly SidebarCategoryDef[] = [
  { id: "operations", label: "Operations" },
  { id: "platform", label: "Platform & Data" },
  { id: "governance", label: "Studio & Admin" },
];

export const DEFAULT_MODULE_METADATA: Record<string, ModuleMetadata> = {
  "case-mfe": {
    category: "operations",
    description: "Customer cases & lifecycle",
    keywords: ["case", "dossier", "onboarding", "loan", "application"],
    iconKey: "case",
  },
  "task-mfe": {
    category: "operations",
    description: "Work items, queues & SLA",
    keywords: ["task", "inbox", "human", "work", "claim", "delegate"],
    iconKey: "task",
  },
  "document-mfe": {
    category: "operations",
    description: "CSP/ECM storage & templates",
    keywords: ["document", "file", "template", "docx", "pdf", "ocr", "csp", "ecm"],
    iconKey: "document",
  },
  "integration-mfe": {
    category: "platform",
    description: "Endpoints, SFTP & Data Transform",
    keywords: ["integration", "api", "sftp", "query", "procedure", "esb", "t24"],
    iconKey: "integration",
  },
  "notification-mfe": {
    category: "platform",
    description: "Multi-channel templates & alerts",
    keywords: ["notification", "email", "sms", "teams", "alert", "push"],
    iconKey: "notification",
  },
  "monitoring-mfe": {
    category: "platform",
    description: "Live telemetry & SLA metrics",
    keywords: ["monitoring", "metrics", "sla", "cockpit", "report", "health"],
    iconKey: "monitoring",
  },
  "studio-mfe": {
    category: "governance",
    description: "BPMN, DMN rules & config",
    keywords: ["studio", "bpmn", "dmn", "decision", "rule", "deploy", "form"],
    iconKey: "studio",
  },
  "admin-mfe": {
    category: "governance",
    description: "MDM, Allocation, Tenants & Audit",
    keywords: ["admin", "mdm", "allocation", "maker", "checker", "tenant", "audit"],
    iconKey: "admin",
  },
};

export const DEFAULT_SIDEBAR_PREFERENCES: SidebarPreferences = {
  favorites: [],
  recents: [],
  collapsedSections: {},
  density: "comfortable",
  showQuickAccess: true,
  showDescriptions: false,
  groupByCategory: true,
};

export function getModuleMetadata(remoteName: string, overrides?: Record<string, Partial<ModuleMetadata>>): ModuleMetadata {
  const base = DEFAULT_MODULE_METADATA[remoteName] ?? {
    category: "operations" as const,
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
      favorites: Array.isArray(parsed.favorites) ? parsed.favorites.filter((x): x is string => typeof x === "string") : [],
      recents: Array.isArray(parsed.recents) ? parsed.recents.filter((x): x is string => typeof x === "string").slice(0, 5) : [],
      collapsedSections: parsed.collapsedSections && typeof parsed.collapsedSections === "object" ? parsed.collapsedSections : {},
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
