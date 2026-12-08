import { createContext, useContext, useSyncExternalStore, type ReactNode } from "react";
import { AuthzStore, defaultAuthzStore } from "./store";
import type { AuthzSnapshot } from "./types";

const AuthzStoreContext = createContext<AuthzStore>(defaultAuthzStore);

export function AuthzProvider({
  store = defaultAuthzStore,
  children,
}: {
  store?: AuthzStore;
  children: ReactNode;
}): ReactNode {
  return <AuthzStoreContext.Provider value={store}>{children}</AuthzStoreContext.Provider>;
}

export interface UseAuthzResult extends AuthzSnapshot {
  can(capability: string): boolean;
  canAll(capabilities: readonly string[]): boolean;
  canAny(capabilities: readonly string[]): boolean;
  getUiHints(capability: string): Readonly<Record<string, unknown>> | undefined;
  refreshManifest(): Promise<unknown>;
  switchTenant(tenantId: string): Promise<boolean>;
  markEpochStale(): void;
}

export function useAuthz(): UseAuthzResult {
  const store = useContext(AuthzStoreContext);
  const snapshot = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  return {
    ...snapshot,
    can: (cap) => store.can(cap),
    canAll: (caps) => store.canAll(caps),
    canAny: (caps) => store.canAny(caps),
    getUiHints: (cap) => store.getUiHints(cap),
    refreshManifest: () => store.refreshManifest(),
    switchTenant: (tenantId) => store.switchTenant(tenantId),
    markEpochStale: () => store.markEpochStale(),
  };
}

export function useCan(capability: string): boolean {
  return useAuthz().can(capability);
}

export function Can({
  capability,
  fallback = null,
  children,
}: {
  capability: string;
  fallback?: ReactNode;
  children: ReactNode;
}): ReactNode {
  return useCan(capability) ? children : fallback;
}

export function RequireCapability({
  capabilities,
  mode = "ALL",
  fallback = null,
  children,
}: {
  capabilities: readonly string[];
  mode?: "ALL" | "ANY";
  fallback?: ReactNode;
  children: ReactNode;
}): ReactNode {
  const authz = useAuthz();
  const allowed = mode === "ANY" ? authz.canAny(capabilities) : authz.canAll(capabilities);
  return allowed ? children : fallback;
}
