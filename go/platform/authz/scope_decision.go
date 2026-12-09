package authz

import (
	"sort"
	"strings"
	"time"
)

// ScopeType enumerates all 5 canonical ODS data scope granularities (Finding 3a).
type ScopeType string

const (
	ScopeSelf       ScopeType = "SELF"
	ScopeOrgUnit    ScopeType = "ORG_UNIT"
	ScopeOrgSubtree ScopeType = "ORG_SUBTREE"
	ScopeCustomSet  ScopeType = "CUSTOM_SET"
	ScopeTenantAll  ScopeType = "TENANT_ALL"
)

// DataScopeGrant represents one (permission, scope_type, scope_ref_id) grant
// so a single principal can hold multiple scopes per action with UNION semantics (Finding 3a).
type DataScopeGrant struct {
	Permission string
	Scope      ScopeType
	ScopeRefID string
	ExpiresAt  *time.Time
}

// EffectiveScopeSet is the UNION of all active, non-expired DataScopeGrants for a permission.
type EffectiveScopeSet struct {
	TenantAll         bool
	Self              bool
	OrgUnitIDs        []string
	OrgSubtreeRootIDs []string
	CustomSetIDs      []string
}

// Empty returns true when no active scope grant exists (fail-closed -> zero rows).
func (s EffectiveScopeSet) Empty() bool {
	return !s.TenantAll && !s.Self &&
		len(s.OrgUnitIDs) == 0 &&
		len(s.OrgSubtreeRootIDs) == 0 &&
		len(s.CustomSetIDs) == 0
}

// ResolveEffectiveScopes computes the UNION of all non-expired grants matching permission.
// Expiry is evaluated directly against `now` (Finding 3d) without relying on authz_epoch bumps.
func ResolveEffectiveScopes(grants []DataScopeGrant, permission string, now time.Time) EffectiveScopeSet {
	target := strings.TrimSpace(permission)
	if target == "" {
		return EffectiveScopeSet{}
	}
	var out EffectiveScopeSet
	orgUnits := make(map[string]struct{})
	subtrees := make(map[string]struct{})
	customSets := make(map[string]struct{})

	for _, g := range grants {
		if strings.TrimSpace(g.Permission) != target {
			continue
		}
		if g.ExpiresAt != nil && !now.Before(*g.ExpiresAt) {
			continue
		}
		ref := strings.TrimSpace(g.ScopeRefID)
		switch g.Scope {
		case ScopeTenantAll:
			out.TenantAll = true
		case ScopeSelf:
			out.Self = true
		case ScopeOrgUnit:
			if ref != "" {
				orgUnits[ref] = struct{}{}
			}
		case ScopeOrgSubtree:
			if ref != "" {
				subtrees[ref] = struct{}{}
			}
		case ScopeCustomSet:
			if ref != "" {
				customSets[ref] = struct{}{}
			}
		}
	}
	out.OrgUnitIDs = sortedKeys(orgUnits)
	out.OrgSubtreeRootIDs = sortedKeys(subtrees)
	out.CustomSetIDs = sortedKeys(customSets)
	return out
}

func sortedKeys(m map[string]struct{}) []string {
	if len(m) == 0 {
		return nil
	}
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

// DecisionInputs captures all orthogonal policy evaluation signals for deterministic IAM combination (Finding 3h).
type DecisionInputs struct {
	GuardrailDeny   bool
	BoundaryDeny    bool
	RoleDeny        bool
	DSoDDeny        bool
	BoundaryEnforce bool
	BoundaryAllowed bool
	RBACABACAllowed bool
	TBACAllowed     bool
}

// DecisionResult records the combined fail-closed outcome and canonical reason code.
type DecisionResult struct {
	Allowed bool
	Reason  string
}

// CombineDecisions applies the canonical fail-closed IAM decision algorithm (Finding 3h):
//  1. Explicit Deny overrides everything (Guardrail / Boundary DENY / Role DENY / DSoD).
//  2. Permission Boundary intersection: when BoundaryEnforce is true, BoundaryAllowed must be true.
//  3. Allow if (RBAC/ABAC || TBAC) grants access; otherwise Implicit Deny.
func CombineDecisions(in DecisionInputs) DecisionResult {
	switch {
	case in.GuardrailDeny:
		return DecisionResult{Allowed: false, Reason: "explicit_deny:guardrail"}
	case in.BoundaryDeny:
		return DecisionResult{Allowed: false, Reason: "explicit_deny:permission_boundary"}
	case in.RoleDeny:
		return DecisionResult{Allowed: false, Reason: "explicit_deny:role"}
	case in.DSoDDeny:
		return DecisionResult{Allowed: false, Reason: "explicit_deny:dsod"}
	case in.BoundaryEnforce && !in.BoundaryAllowed:
		return DecisionResult{Allowed: false, Reason: "boundary_not_allowed"}
	case in.RBACABACAllowed || in.TBACAllowed:
		return DecisionResult{Allowed: true, Reason: "allow"}
	default:
		return DecisionResult{Allowed: false, Reason: "implicit_deny"}
	}
}
