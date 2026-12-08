package domain

import (
	"errors"
	"testing"
	"time"
)

func TestDSoDBlocksSelfApprovalAndSupervisorDelegationBypass(t *testing.T) {
	now := time.Date(2026, 12, 9, 10, 0, 0, 0, time.UTC)
	item := WorkItem{
		TenantID:                 "00000000-0000-4000-8000-000000000001",
		ID:                       "tk-402",
		Status:                   WorkItemActive,
		Assignment:               Assignment{CandidateGroup: "grp:tnt_acme:dept.finance.approvers"},
		DisallowedTaskCompleters: []string{"usr_maker"},
		DisallowedGroups:         []string{"grp:tnt_acme:dept.sales.makers"},
	}

	// 1. Maker trying to claim Step 2 -> DSOD_VIOLATION
	_, err := Claim(item, "usr_maker", map[string]struct{}{"grp:tnt_acme:dept.finance.approvers": {}}, now)
	if !errors.Is(err, ErrDSoDViolation) {
		t.Fatalf("expected ErrDSoDViolation on claim, got %v", err)
	}

	// 2. Supervisor trying to assign/delegate Step 2 back to Maker -> DSOD_DELEGATION_BLOCKED
	err = CheckDSoDAndDBoD(item, "usr_supervisor", nil, TaskActionAssign, Assignment{AssigneeID: "usr_maker"})
	if !errors.Is(err, ErrDSoDDelegationBlocked) {
		t.Fatalf("expected ErrDSoDDelegationBlocked on assign override, got %v", err)
	}
	err = CheckDSoDAndDBoD(item, "usr_checker", nil, TaskActionDelegate, Assignment{CandidateGroup: "grp:tnt_acme:dept.sales.makers"})
	if !errors.Is(err, ErrDSoDDelegationBlocked) {
		t.Fatalf("expected ErrDSoDDelegationBlocked on disallowed group delegate, got %v", err)
	}

	// 3. Independent Checker claiming succeeds & sets ClaimedAt
	claimed, err := Claim(item, "usr_checker", map[string]struct{}{"grp:tnt_acme:dept.finance.approvers": {}}, now)
	if err != nil || claimed.ClaimedAt == nil || claimed.Assignment.AssigneeID != "usr_checker" {
		t.Fatalf("expected clean claim by checker, got item=%+v err=%v", claimed, err)
	}
}

func TestTaskElevationAndClaimSLAAutoUnclaim(t *testing.T) {
	now := time.Date(2026, 12, 9, 10, 0, 0, 0, time.UTC)
	urn := "urn:bpmp:tnt_acme:ods:invoice:inv-9981"
	item := WorkItem{
		TenantID:            "00000000-0000-4000-8000-000000000001",
		ID:                  "tk-402",
		Status:              WorkItemActive,
		Assignment:          Assignment{CandidateGroup: "grp:tnt_acme:dept.finance.approvers"},
		ClaimSLADuration:    30 * time.Minute,
		BoundResourceURN:    urn,
		ElevatedPermissions: []string{"ods:invoice:update"},
	}

	// Before claim -> NO elevation
	if EvaluateTaskElevation(item, "usr_checker", urn, "ods:invoice:update", now) {
		t.Fatal("expected no ODS task elevation before task is claimed")
	}

	// After claim -> elevation granted ONLY for bound resource & listed permission
	claimed, err := Claim(item, "usr_checker", map[string]struct{}{"grp:tnt_acme:dept.finance.approvers": {}}, now)
	if err != nil {
		t.Fatal(err)
	}
	if !EvaluateTaskElevation(claimed, "usr_checker", urn, "ods:invoice:update", now.Add(10*time.Minute)) {
		t.Fatal("expected ODS task elevation while task is actively claimed")
	}
	if EvaluateTaskElevation(claimed, "usr_checker", "urn:bpmp:tnt_acme:ods:invoice:other", "ods:invoice:update", now.Add(10*time.Minute)) {
		t.Fatal("expected no elevation on unbound resource URN")
	}

	// After Claim SLA expires -> elevation automatically revoked & AutoUnclaim succeeds
	afterSLA := now.Add(31 * time.Minute)
	if EvaluateTaskElevation(claimed, "usr_checker", urn, "ods:invoice:update", afterSLA) {
		t.Fatal("expected elevation to fail-closed once claim SLA expires")
	}
	unclaimed, err := AutoUnclaimOnSLABreach(claimed, "grp:tnt_acme:dept.finance.approvers", afterSLA)
	if err != nil || unclaimed.ClaimedAt != nil || unclaimed.Assignment.AssigneeID != "" {
		t.Fatalf("expected auto-unclaim on SLA breach, got item=%+v err=%v", unclaimed, err)
	}

	// After completion -> elevation revoked immediately
	completed, err := RequestCompletion(claimed, "usr_checker", "APPROVE", now.Add(5*time.Minute))
	if err != nil {
		t.Fatal(err)
	}
	if EvaluateTaskElevation(completed, "usr_checker", urn, "ods:invoice:update", now.Add(6*time.Minute)) {
		t.Fatal("expected elevation to terminate immediately once task completion is requested/completed")
	}
}
