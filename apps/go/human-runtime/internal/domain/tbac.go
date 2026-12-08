package domain

import (
	"errors"
	"fmt"
	"strings"
	"time"
)

// TaskAction represents the canonical 8-verb User Task lifecycle (Authorization.md §2.2 & §5.3).
type TaskAction string

const (
	TaskActionRead     TaskAction = "read"
	TaskActionClaim    TaskAction = "claim"
	TaskActionUnclaim  TaskAction = "unclaim"
	TaskActionAssign   TaskAction = "assign"
	TaskActionDelegate TaskAction = "delegate"
	TaskActionResolve  TaskAction = "resolve"
	TaskActionComplete TaskAction = "complete"
	TaskActionEscalate TaskAction = "escalate"
)

// Canonical SoD & TBAC error codes aligned with Authorization.md §3.2 & §5.3.
var (
	ErrDSoDViolation          = errors.New("DSOD_VIOLATION: actor is barred by Dynamic Separation of Duties")
	ErrDSoDDelegationBlocked  = errors.New("DSOD_DELEGATION_BLOCKED: target assignee or group violates Dynamic Separation of Duties")
	ErrDBoDViolation          = errors.New("DBOD_VIOLATION: task requires the exact bound actor (Dynamic Binding of Duty)")
	ErrClaimRequiredToAct     = errors.New("TBAC_CLAIM_REQUIRED: task must be claimed by actor before completion")
	ErrDelegationNotActive    = errors.New("TBAC_RESOLVE_INVALID: task has no active delegation to resolve")
	ErrInvalidCandidateGroup  = errors.New("TBAC_INVALID_CANDIDATE_GROUP: candidate group must follow grp:{tenant}:{slug}")
)

// CanonicalCandidateGroup builds a tenant-namespaced candidate group identifier (Authorization.md §2.1).
func CanonicalCandidateGroup(tenantCode, orgOrFuncSlug string) (string, error) {
	t := strings.TrimSpace(tenantCode)
	s := strings.TrimSpace(orgOrFuncSlug)
	if t == "" || s == "" || strings.ContainsAny(t, ": ") || strings.ContainsAny(s, ": ") {
		return "", ErrInvalidCandidateGroup
	}
	return fmt.Sprintf("grp:%s:%s", t, s), nil
}

// CheckDSoDAndDBoD enforces Dynamic Separation of Duties (DSoD) and Dynamic Binding of Duty (DBoD)
// across claim, complete, assign (supervisor override), and delegate transitions (Authorization.md §5.3).
func CheckDSoDAndDBoD(
	item WorkItem,
	actorID string,
	actorGroups map[string]struct{},
	action TaskAction,
	target Assignment,
) error {
	// 1. Check acting principal on claim / complete / resolve
	if action == TaskActionClaim || action == TaskActionComplete || action == TaskActionResolve {
		if isDisallowedActor(item, actorID, actorGroups) {
			return ErrDSoDViolation
		}
		if item.RequiredSameActorID != "" && actorID != item.RequiredSameActorID {
			return ErrDBoDViolation
		}
	}

	// 2. Anti-bypass guard on assign & delegate: target assignee / candidate group MUST NOT violate DSoD or DBoD!
	if action == TaskActionAssign || action == TaskActionDelegate {
		targetGroups := map[string]struct{}{}
		if target.CandidateGroup != "" {
			targetGroups[target.CandidateGroup] = struct{}{}
		}
		if isDisallowedActor(item, target.AssigneeID, targetGroups) {
			return ErrDSoDDelegationBlocked
		}
		if item.RequiredSameActorID != "" && target.AssigneeID != "" && target.AssigneeID != item.RequiredSameActorID {
			return ErrDBoDViolation
		}
	}
	return nil
}

func isDisallowedActor(item WorkItem, actorID string, actorGroups map[string]struct{}) bool {
	if actorID != "" {
		for _, blocked := range item.DisallowedTaskCompleters {
			if blocked == actorID {
				return true
			}
		}
		for _, blocked := range item.DisallowedUsers {
			if blocked == actorID {
				return true
			}
		}
	}
	for _, blockedGroup := range item.DisallowedGroups {
		if _, member := actorGroups[blockedGroup]; member {
			return true
		}
	}
	return false
}

// Claim transitions an unassigned queued task to the claiming actor, stamping ClaimedAt for SLA timers.
func Claim(item WorkItem, actorID string, actorGroups map[string]struct{}, now time.Time) (WorkItem, error) {
	if item.Status != WorkItemActive {
		return WorkItem{}, fmt.Errorf("work item status %s cannot be claimed", item.Status)
	}
	if !item.CanAct(actorID, actorGroups) {
		return WorkItem{}, errors.New("actor cannot claim work item")
	}
	if err := CheckDSoDAndDBoD(item, actorID, actorGroups, TaskActionClaim, Assignment{AssigneeID: actorID}); err != nil {
		return WorkItem{}, err
	}
	claimedAt := now.UTC()
	item.Assignment = Assignment{AssigneeID: actorID}
	item.ClaimedAt = &claimedAt
	item.Version++
	item.UpdatedAt = claimedAt
	return item, nil
}

// ResolveDelegation returns a delegated task back to the original DelegatedBy owner.
func ResolveDelegation(item WorkItem, actorID string, now time.Time) (WorkItem, error) {
	if item.Status != WorkItemActive || item.DelegatedBy == "" || item.Assignment.AssigneeID != actorID {
		return WorkItem{}, ErrDelegationNotActive
	}
	owner := item.DelegatedBy
	item.Assignment = Assignment{AssigneeID: owner}
	item.DelegatedBy = ""
	item.Version++
	item.UpdatedAt = now.UTC()
	return item, nil
}

// EvaluateTaskElevation implements Just-in-Time Task Elevation to ODS (Authorization.md §3.2 & §5.3):
// Temporary ODS permissions apply ONLY while the bound user task is ACTIVE, CLAIMED by the exact actor,
// and bound to the exact target resource URN. The instant the task completes, cancels, or is unclaimed,
// elevation returns false (fail-closed 403).
func EvaluateTaskElevation(item WorkItem, actorID, resourceURN, permission string, now time.Time) bool {
	if item.Status != WorkItemActive {
		return false
	}
	if item.Assignment.AssigneeID == "" || item.Assignment.AssigneeID != actorID {
		return false
	}
	if item.ClaimedAt == nil || IsClaimSLAExpired(item, now) {
		return false
	}
	if item.BoundResourceURN == "" || item.BoundResourceURN != resourceURN {
		return false
	}
	for _, perm := range item.ElevatedPermissions {
		if perm == permission {
			return true
		}
	}
	return false
}

// IsClaimSLAExpired checks SLA expiration strictly relative to ClaimedAt (never static due date).
func IsClaimSLAExpired(item WorkItem, now time.Time) bool {
	if item.Status != WorkItemActive || item.ClaimedAt == nil || item.ClaimSLADuration <= 0 {
		return false
	}
	return !now.UTC().Before(item.ClaimedAt.Add(item.ClaimSLADuration))
}

// AutoUnclaimOnSLABreach returns an expired claimed task to its candidate queue and revokes ODS elevation.
func AutoUnclaimOnSLABreach(item WorkItem, queueGroup string, now time.Time) (WorkItem, error) {
	if !IsClaimSLAExpired(item, now) {
		return WorkItem{}, errors.New("work item claim SLA has not expired")
	}
	if strings.TrimSpace(queueGroup) == "" {
		return WorkItem{}, ErrInvalidCandidateGroup
	}
	item.Assignment = Assignment{CandidateGroup: strings.TrimSpace(queueGroup)}
	item.ClaimedAt = nil
	item.DelegatedBy = ""
	item.Version++
	item.UpdatedAt = now.UTC()
	return item, nil
}
