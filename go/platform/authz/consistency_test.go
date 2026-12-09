package authz

import (
	"errors"
	"testing"
)

func TestZookieCausalFreshnessAndEpochStaleness(t *testing.T) {
	zkOld := MintZookie(1000)
	zkNew := MintZookie(1005)
	if zkOld != "zk_00000000000000001000" {
		t.Fatalf("unexpected zookie format: %q", zkOld)
	}
	// Stale snapshot (T=1000) MUST NOT satisfy newer document requirement (T=1005) -> prevents New Enemy
	if IsSnapshotFresh(zkOld, zkNew) {
		t.Fatal("stale snapshot must fail causal freshness check")
	}
	if !IsSnapshotFresh(zkNew, zkNew) || !IsSnapshotFresh(MintZookie(1010), zkNew) {
		t.Fatal("fresh snapshot must satisfy causal freshness check")
	}
	if IsSnapshotFresh("corrupt", zkNew) || IsSnapshotFresh(zkNew, "corrupt") {
		t.Fatal("malformed zookie must fail closed")
	}
	if !IsTokenEpochStale(48218, 48219) || IsTokenEpochStale(48219, 48219) {
		t.Fatal("epoch staleness check mismatch")
	}
}

func TestTenantCacheKeyPreventsCrossTenantCollision(t *testing.T) {
	keyA, err := TenantCacheKey("tnt_alpha", "invoice", "invoice:1001")
	if err != nil {
		t.Fatal(err)
	}
	keyB, err := TenantCacheKey("tnt_beta", "invoice", "invoice:1001")
	if err != nil {
		t.Fatal(err)
	}
	if keyA == keyB {
		t.Fatal("identical business IDs across tenants must produce distinct cache keys")
	}
	if _, err := TenantCacheKey("tnt:injected", "invoice", "1"); !errors.Is(err, ErrInvalidCacheKey) {
		t.Fatalf("expected ErrInvalidCacheKey on colon injection, got %v", err)
	}
}

func TestTenantKeyFailClosedAndBusinessKeyIsolation(t *testing.T) {
	// (a) Missing/whitespace/control-char tenantID, namespace, or key MUST fail closed.
	invalidCases := []struct {
		name      string
		tenantID  string
		namespace string
		key       string
	}{
		{"empty_tenant", "", "case", "HS-2026-000001"},
		{"whitespace_tenant", "   ", "case", "HS-2026-000001"},
		{"empty_namespace", "tnt_alpha", "", "HS-2026-000001"},
		{"whitespace_namespace", "tnt_alpha", "  ", "HS-2026-000001"},
		{"empty_key", "tnt_alpha", "case", ""},
		{"whitespace_key", "tnt_alpha", "case", "   "},
		{"newline_in_tenant", "tnt_alpha\n", "case", "HS-2026-000001"},
		{"cr_in_key", "tnt_alpha", "case", "HS-2026-000001\r\nFLUSHALL"},
		{"null_in_namespace", "tnt_alpha", "case\x00", "HS-2026-000001"},
		{"del_control_in_key", "tnt_alpha", "case", "HS-\x7f-000001"},
		{"colon_in_tenant", "tnt:alpha", "case", "HS-2026-000001"},
		{"colon_in_namespace", "tnt_alpha", "case:sub", "HS-2026-000001"},
		{"space_in_tenant", "tnt alpha", "case", "HS-2026-000001"},
	}
	for _, tc := range invalidCases {
		t.Run(tc.name, func(t *testing.T) {
			if got, err := TenantKey(tc.tenantID, tc.namespace, tc.key); !errors.Is(err, ErrInvalidCacheKey) {
				t.Fatalf("expected ErrInvalidCacheKey, got key=%q err=%v", got, err)
			}
		})
	}

	// (b) Two tenants using the exact same business key (HS-2026-000001) MUST produce strictly distinct Redis keys.
	keyA, err := TenantKey("tnt-alpha", "case", "HS-2026-000001")
	if err != nil {
		t.Fatalf("TenantKey tenant A failed: %v", err)
	}
	keyB, err := TenantKey("tnt-beta", "case", "HS-2026-000001")
	if err != nil {
		t.Fatalf("TenantKey tenant B failed: %v", err)
	}
	if keyA == keyB {
		t.Fatalf("two tenants sharing HS-2026-000001 collided: %q", keyA)
	}
	if keyA != "bpmp:tnt:tnt-alpha:case:HS-2026-000001" || keyB != "bpmp:tnt:tnt-beta:case:HS-2026-000001" {
		t.Fatalf("unexpected formatted keys: A=%q B=%q", keyA, keyB)
	}

	// Tenant ID normalization: uppercase and lowercase tenant IDs normalize to the same canonical key.
	keyUpper, err := TenantKey("TNT-ALPHA", "case", "HS-2026-000001")
	if err != nil {
		t.Fatalf("TenantKey uppercase failed: %v", err)
	}
	if keyUpper != keyA {
		t.Fatalf("expected normalized tenant ID key %q, got %q", keyA, keyUpper)
	}
}
