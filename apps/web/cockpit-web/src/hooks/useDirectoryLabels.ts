import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { useApi } from "../api/ApiContext";
import { useAuth } from "../auth/AuthContext";

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export interface ResolvedLabel {
  label: string;
  title: string;
  isResolved: boolean;
}

export function shortenUuid(value: string): string {
  const trimmed = value.trim();
  if (!UUID_RE.test(trimmed)) return trimmed;
  return `${trimmed.slice(0, 8)}…${trimmed.slice(-4)}`;
}

export function formatTenantDisplay(
  tenantId?: string | null,
  tenantCode?: string | null,
  tenantName?: string | null,
): ResolvedLabel {
  const id = (tenantId ?? "").trim();
  const code = (tenantCode ?? "").trim();
  const name = (tenantName ?? "").trim();
  if (name && code && name.toLowerCase() !== code.toLowerCase()) {
    return {
      label: `${name} (${code})`,
      title: id ? `${name} (${code}) · ${id}` : `${name} (${code})`,
      isResolved: true,
    };
  }
  if (name || code) {
    const text = name || code;
    return {
      label: text,
      title: id ? `${text} · ${id}` : text,
      isResolved: true,
    };
  }
  if (!id) return { label: "—", title: "", isResolved: false };
  return { label: shortenUuid(id), title: id, isResolved: false };
}

export function useDirectoryLabels() {
  const api = useApi();
  const { identity } = useAuth();

  const usersQuery = useQuery({
    queryKey: ["identity-users-directory-lookup", identity?.tenantId],
    queryFn: () => api.listIdentityUsers("", 200),
    enabled: Boolean(identity),
    staleTime: 60_000,
    retry: false,
  });

  const actorMap = useMemo(() => {
    const map = new Map<string, string>();
    if (identity?.actorId && identity.actorUsername) {
      map.set(identity.actorId, identity.actorUsername);
    }
    for (const user of usersQuery.data?.users ?? []) {
      if (user.user_id && user.username) {
        map.set(user.user_id, user.username);
      }
    }
    return map;
  }, [identity?.actorId, identity?.actorUsername, usersQuery.data]);

  const currentTenant = useMemo(
    () => formatTenantDisplay(identity?.tenantId, identity?.tenantCode, identity?.tenantName),
    [identity?.tenantId, identity?.tenantCode, identity?.tenantName],
  );

  const currentActor = useMemo<ResolvedLabel>(() => {
    const id = identity?.actorId ?? "";
    const username = identity?.actorUsername || (id ? actorMap.get(id) : undefined);
    if (username) {
      return { label: username, title: id ? `${username} (${id})` : username, isResolved: true };
    }
    if (!id) return { label: "—", title: "", isResolved: false };
    return { label: shortenUuid(id), title: id, isResolved: false };
  }, [identity?.actorId, identity?.actorUsername, actorMap]);

  function formatActor(actorId?: string | null): ResolvedLabel {
    const raw = (actorId ?? "").trim();
    if (!raw) return { label: "—", title: "", isResolved: false };
    const username = actorMap.get(raw);
    if (username) {
      return { label: username, title: `${username} (${raw})`, isResolved: true };
    }
    if (!UUID_RE.test(raw)) {
      return { label: raw, title: raw, isResolved: true };
    }
    return { label: shortenUuid(raw), title: raw, isResolved: false };
  }

  function formatTenant(tenantId?: string | null): ResolvedLabel {
    const raw = (tenantId ?? "").trim();
    if (!raw) return { label: "—", title: "", isResolved: false };
    if (identity && raw === identity.tenantId) {
      return currentTenant;
    }
    return { label: shortenUuid(raw), title: raw, isResolved: !UUID_RE.test(raw) };
  }

  return {
    actorMap,
    currentTenant,
    currentActor,
    formatActor,
    formatTenant,
  };
}
