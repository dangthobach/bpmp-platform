package authz

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
)

const (
	// HeaderEpochStale signals Portal BFF / MFE Shell to reload Dynamic Capability Manifest immediately.
	HeaderEpochStale = "X-Authz-Epoch-Stale"
	zookiePrefix     = "zk_"
)

var (
	ErrInvalidZookie   = errors.New("authz: invalid zookie consistency token")
	ErrInvalidCacheKey = errors.New("authz: invalid tenant cache key component")
)

// MintZookie formats a monotonic consistency sequence into a canonical Zookie token (e.g. zk_00000000000000048219).
func MintZookie(sequence uint64) string {
	return fmt.Sprintf("%s%020d", zookiePrefix, sequence)
}

// ParseZookie decodes a canonical Zookie token back into its monotonic sequence number.
func ParseZookie(raw string) (uint64, error) {
	if !strings.HasPrefix(raw, zookiePrefix) {
		return 0, ErrInvalidZookie
	}
	digits := strings.TrimPrefix(raw, zookiePrefix)
	if len(digits) == 0 || len(digits) > 20 {
		return 0, ErrInvalidZookie
	}
	seq, err := strconv.ParseUint(digits, 10, 64)
	if err != nil {
		return 0, ErrInvalidZookie
	}
	return seq, nil
}

// IsSnapshotFresh verifies causal freshness (anti-"New Enemy Problem", Authorization.md §5.4):
// returns true ONLY if snapshotZookie is at least as fresh as requiredZookie.
func IsSnapshotFresh(snapshotZookie, requiredZookie string) bool {
	if strings.TrimSpace(requiredZookie) == "" {
		return true
	}
	reqSeq, err := ParseZookie(requiredZookie)
	if err != nil {
		return false
	}
	snapSeq, err := ParseZookie(snapshotZookie)
	if err != nil {
		return false
	}
	return snapSeq >= reqSeq
}

// IsTokenEpochStale returns true when the token's embedded authz_epoch lags behind the tenant's current epoch.
func IsTokenEpochStale(tokenEpoch, currentTenantEpoch uint64) bool {
	return currentTenantEpoch > 0 && tokenEpoch < currentTenantEpoch
}

// TenantEpochRedisKey returns the strictly tenant-prefixed Redis key storing tenants.authz_epoch.
func TenantEpochRedisKey(tenantID string) (string, error) {
	return TenantCacheKey(tenantID, "authz_epoch", "current")
}

// TenantCacheKey builds a strictly tenant-isolated non-SQL cache key (Redis/Search/S3)
// preventing cross-tenant collisions when two tenants share identical business IDs (e.g. invoice:1001).
func TenantCacheKey(tenantID, namespace, objectID string) (string, error) {
	t := strings.TrimSpace(tenantID)
	ns := strings.TrimSpace(namespace)
	id := strings.TrimSpace(objectID)
	if t == "" || ns == "" || id == "" ||
		strings.ContainsAny(t, ":\x00 \t\n\r") ||
		strings.ContainsAny(ns, ":\x00 \t\n\r") ||
		strings.ContainsAny(id, "\x00\n\r") {
		return "", ErrInvalidCacheKey
	}
	return fmt.Sprintf("bpmp:tnt:%s:%s:%s", t, ns, id), nil
}
