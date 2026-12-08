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
