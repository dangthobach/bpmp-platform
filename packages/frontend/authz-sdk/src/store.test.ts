import { describe, expect, it, vi } from "vitest";
import { AuthzStore, type AuthzTransport } from "./store";
import type { DynamicCapabilityManifest } from "./types";

const manifestA: DynamicCapabilityManifest = {
  manifest_version: "2026.12.1",
  tenant_id: "00000000-0000-4000-8000-000000000001",
  tenant_code: "tnt_alpha",
  authz_epoch: 10,
  ttl_seconds: 300,
  principal: { sub: "usr-1", org_unit_ids: ["ou-1"], impersonator: null },
  remotes: [
    {
      remote_name: "task-mfe",
      route_prefix: "/tasks",
      exposed_module: "./route",
      required_capabilities: ["cap:task-mfe:inbox:view"],
    },
  ],
  capabilities: {
    "cap:task-mfe:inbox:view": { granted: true, ui_hints: { max_export_rows: 5000 } },
    "cap:case-mfe:cases_pii:reveal": { granted: false, reason: "MISSING_PERMISSION" },
  },
};

const manifestB: DynamicCapabilityManifest = {
  ...manifestA,
  tenant_id: "00000000-0000-4000-8000-000000000002",
  tenant_code: "tnt_beta",
  authz_epoch: 25,
  capabilities: {
    "cap:monitoring-mfe:instances:view": { granted: true },
  },
};

describe("AuthzStore (@platform/authz-sdk)", () => {
  it("fails closed before manifest loads and evaluates capabilities strictly", async () => {
    const transport: AuthzTransport = {
      fetchManifest: vi.fn().mockResolvedValue({ status: 200, manifest: manifestA }),
      fetchTenants: vi.fn().mockResolvedValue({
        status: 200,
        tenants: [
          { tenant_id: manifestA.tenant_id, tenant_code: "tnt_alpha", is_current: true },
          { tenant_id: manifestB.tenant_id, tenant_code: "tnt_beta", is_current: false },
        ],
      }),
      switchTenant: vi.fn().mockResolvedValue({ status: 200, manifest: manifestB }),
    };

    const store = new AuthzStore(transport);
    // Fail-closed before manifest is loaded
    expect(store.can("cap:task-mfe:inbox:view")).toBe(false);
    expect(store.canAll([])).toBe(false);

    await store.refreshManifest();
    expect(store.can("cap:task-mfe:inbox:view")).toBe(true);
    expect(store.can("cap:case-mfe:cases_pii:reveal")).toBe(false);
    expect(store.getUiHints("cap:task-mfe:inbox:view")).toEqual({ max_export_rows: 5000 });

    // Epoch staleness flag
    store.markEpochStale();
    expect(store.getSnapshot().epochStale).toBe(true);

    // Tenant switch clears Tenant A capabilities & invokes cache-clear listeners
    const onSwitch = vi.fn();
    store.onTenantSwitched(onSwitch);
    const switched = await store.switchTenant(manifestB.tenant_id);
    expect(switched).toBe(true);
    expect(onSwitch).toHaveBeenCalledWith(manifestB.tenant_id);
    expect(store.can("cap:task-mfe:inbox:view")).toBe(false);
    expect(store.can("cap:monitoring-mfe:instances:view")).toBe(true);
    expect(store.getSnapshot().epochStale).toBe(false);
  });
});
