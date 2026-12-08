import type {
  AuthzSnapshot,
  DynamicCapabilityManifest,
  TenantMembershipSummary,
} from "./types";

export interface AuthzTransport {
  fetchManifest(): Promise<{ status: number; manifest?: DynamicCapabilityManifest }>;
  fetchTenants(): Promise<{ status: number; tenants?: readonly TenantMembershipSummary[] }>;
  switchTenant(tenantId: string): Promise<{ status: number; manifest?: DynamicCapabilityManifest }>;
}

function readCsrfCookie(): string | undefined {
  if (typeof document === "undefined") return undefined;
  const entries = document.cookie ? document.cookie.split(";") : [];
  for (const raw of entries) {
    const idx = raw.indexOf("=");
    if (idx <= 0) continue;
    const name = raw.slice(0, idx).trim();
    if (name === "__Host-bpmp_csrf") {
      return decodeURIComponent(raw.slice(idx + 1).trim());
    }
  }
  return undefined;
}

export function createBrowserAuthzTransport(): AuthzTransport {
  return {
    async fetchManifest() {
      const res = await fetch("/bff/session/manifest", {
        credentials: "include",
        cache: "no-store",
        headers: { Accept: "application/json" },
      });
      if (!res.ok) return { status: res.status };
      return { status: res.status, manifest: (await res.json()) as DynamicCapabilityManifest };
    },
    async fetchTenants() {
      const res = await fetch("/bff/session/tenants", {
        credentials: "include",
        cache: "no-store",
        headers: { Accept: "application/json" },
      });
      if (!res.ok) return { status: res.status };
      const body = (await res.json()) as { tenants?: TenantMembershipSummary[] };
      return { status: res.status, tenants: body.tenants ?? [] };
    },
    async switchTenant(tenantId: string) {
      const headers: Record<string, string> = {
        Accept: "application/json",
        "Content-Type": "application/json",
      };
      const csrf = readCsrfCookie();
      if (csrf) headers["X-CSRF-Token"] = csrf;
      const res = await fetch("/bff/session/switch-tenant", {
        method: "POST",
        credentials: "include",
        cache: "no-store",
        headers,
        body: JSON.stringify({ tenant_id: tenantId }),
      });
      if (!res.ok) return { status: res.status };
      return { status: res.status, manifest: (await res.json()) as DynamicCapabilityManifest };
    },
  };
}

type Listener = () => void;

export class AuthzStore {
  private snapshot: AuthzSnapshot = {
    status: "idle",
    manifest: null,
    tenants: [],
    epochStale: false,
  };
  private readonly listeners = new Set<Listener>();
  private readonly onTenantSwitchedCallbacks = new Set<(newTenantId: string) => void>();

  constructor(private readonly transport: AuthzTransport = createBrowserAuthzTransport()) {}

  getSnapshot = (): AuthzSnapshot => this.snapshot;

  subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  onTenantSwitched(callback: (newTenantId: string) => void): () => void {
    this.onTenantSwitchedCallbacks.add(callback);
    return () => {
      this.onTenantSwitchedCallbacks.delete(callback);
    };
  }

  private emit(next: AuthzSnapshot): void {
    this.snapshot = next;
    for (const listener of this.listeners) {
      listener();
    }
  }

  /** Fail-closed capability evaluation: never grants before manifest is ready, never checks role names. */
  can(capability: string): boolean {
    if (this.snapshot.status !== "ready" || !this.snapshot.manifest) {
      return false;
    }
    return this.snapshot.manifest.capabilities[capability]?.granted === true;
  }

  canAll(capabilities: readonly string[]): boolean {
    if (capabilities.length === 0) return this.snapshot.status === "ready";
    return capabilities.every((cap) => this.can(cap));
  }

  canAny(capabilities: readonly string[]): boolean {
    return capabilities.some((cap) => this.can(cap));
  }

  getUiHints(capability: string): Readonly<Record<string, unknown>> | undefined {
    if (this.snapshot.status !== "ready" || !this.snapshot.manifest) return undefined;
    return this.snapshot.manifest.capabilities[capability]?.ui_hints;
  }

  markEpochStale(): void {
    if (!this.snapshot.epochStale) {
      this.emit({ ...this.snapshot, epochStale: true });
    }
  }

  async refreshManifest(): Promise<DynamicCapabilityManifest | null> {
    this.emit({ ...this.snapshot, status: "loading" });
    try {
      const [manifestRes, tenantsRes] = await Promise.all([
        this.transport.fetchManifest(),
        this.transport.fetchTenants().catch(() => ({ status: 0, tenants: this.snapshot.tenants })),
      ]);
      if (manifestRes.status === 401) {
        this.emit({
          status: "unauthenticated",
          manifest: null,
          tenants: [],
          epochStale: false,
        });
        return null;
      }
      if (!manifestRes.manifest) {
        this.emit({
          status: "error",
          manifest: null,
          tenants: tenantsRes.tenants ?? [],
          epochStale: false,
          error: `Manifest load failed (HTTP ${manifestRes.status})`,
        });
        return null;
      }
      this.emit({
        status: "ready",
        manifest: manifestRes.manifest,
        tenants: tenantsRes.tenants ?? this.snapshot.tenants,
        epochStale: false,
      });
      return manifestRes.manifest;
    } catch (err) {
      this.emit({
        status: "error",
        manifest: null,
        tenants: [],
        epochStale: false,
        error: err instanceof Error ? err.message : "Manifest load failed",
      });
      return null;
    }
  }

  /**
   * Explicit server-verified tenant switch (Authorization.md Workflow 2):
   * clears current tenant manifest immediately, rotates session via BFF, notifies cache-clear hooks.
   */
  async switchTenant(targetTenantId: string): Promise<boolean> {
    const previousTenants = this.snapshot.tenants;
    // Clear active tenant capabilities immediately (fail-closed during transition)
    this.emit({
      status: "loading",
      manifest: null,
      tenants: previousTenants,
      epochStale: false,
    });
    const res = await this.transport.switchTenant(targetTenantId);
    if (res.status === 401) {
      this.emit({ status: "unauthenticated", manifest: null, tenants: [], epochStale: false });
      return false;
    }
    if (!res.manifest) {
      this.emit({
        status: "error",
        manifest: null,
        tenants: previousTenants,
        epochStale: false,
        error: `Tenant switch rejected (HTTP ${res.status})`,
      });
      return false;
    }
    const updatedTenants = previousTenants.map((t) => ({
      ...t,
      is_current: t.tenant_id === res.manifest!.tenant_id,
    }));
    this.emit({
      status: "ready",
      manifest: res.manifest,
      tenants: updatedTenants,
      epochStale: false,
    });
    for (const cb of this.onTenantSwitchedCallbacks) {
      cb(res.manifest.tenant_id);
    }
    return true;
  }
}

export const defaultAuthzStore = new AuthzStore();
