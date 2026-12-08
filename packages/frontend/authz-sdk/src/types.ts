export interface CapabilityDecision {
  readonly granted: boolean;
  readonly reason?: string;
  readonly ui_hints?: Readonly<Record<string, unknown>>;
}

export interface ManifestRemote {
  readonly remote_name: string;
  readonly entry_url?: string;
  readonly route_prefix: string;
  readonly exposed_module: string;
  readonly required_capabilities: readonly string[];
}

export interface ManifestPrincipal {
  readonly sub: string;
  readonly username?: string;
  readonly org_unit_ids: readonly string[];
  readonly impersonator: string | null;
}

export interface DynamicCapabilityManifest {
  readonly manifest_version: string;
  readonly tenant_id: string;
  readonly tenant_code?: string;
  readonly tenant_name?: string;
  readonly authz_epoch: number;
  readonly ttl_seconds: number;
  readonly principal: ManifestPrincipal;
  readonly remotes: readonly ManifestRemote[];
  readonly capabilities: Readonly<Record<string, CapabilityDecision>>;
}

export interface TenantMembershipSummary {
  readonly tenant_id: string;
  readonly tenant_code?: string;
  readonly tenant_name?: string;
  readonly is_current?: boolean;
}

export type AuthzStatus = "idle" | "loading" | "ready" | "unauthenticated" | "error";

export interface AuthzSnapshot {
  readonly status: AuthzStatus;
  readonly manifest: DynamicCapabilityManifest | null;
  readonly tenants: readonly TenantMembershipSummary[];
  readonly epochStale: boolean;
  readonly error?: string;
}
