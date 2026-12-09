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
	// HeaderZookie propagates the causal consistency Zookie token across gateway and domain services.
	HeaderZookie = "X-Authz-Zookie"
	zookiePrefix = "zk_"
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
	return TenantKey(tenantID, "authz_epoch", "current")
}

// TenantKey builds a strictly tenant-isolated Redis/cache key (`bpmp:tnt:<tenantID>:<namespace>:<key>`).
// It fails closed whenever tenantID, namespace, or key is empty/whitespace, contains control or
// newline characters, or attempts separator injection via ':' in tenantID or namespace.
// The tenantID is normalized to lowercase for consistent cross-service isolation.
func TenantKey(tenantID, namespace, key string) (string, error) {
	if hasControlOrNewline(tenantID) || hasControlOrNewline(namespace) || hasControlOrNewline(key) {
		return "", ErrInvalidCacheKey
	}
	t := strings.ToLower(strings.TrimSpace(tenantID))
	ns := strings.TrimSpace(namespace)
	k := strings.TrimSpace(key)
	if t == "" || ns == "" || k == "" {
		return "", ErrInvalidCacheKey
	}
	if strings.ContainsAny(t, ": \t") || strings.ContainsAny(ns, ": \t") {
		return "", ErrInvalidCacheKey
	}
	return fmt.Sprintf("bpmp:tnt:%s:%s:%s", t, ns, k), nil
}

// TenantCacheKey is an alias for TenantKey maintained for backward compatibility across callers.
func TenantCacheKey(tenantID, namespace, objectID string) (string, error) {
	return TenantKey(tenantID, namespace, objectID)
}

func hasControlOrNewline(value string) bool {
	for _, r := range value {
		if r < 0x20 || r == 0x7f {
			return true
		}
	}
	return false
}
