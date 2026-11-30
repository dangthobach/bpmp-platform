package domain

import (
	"testing"
	"time"
)

func TestEvaluateCutoff_PrecedenceAndWindows(t *testing.T) {
	loc := time.FixedZone("ICT", 7*3600)
	// Monday 2026-11-30 10:00 +07:00
	monMorning := time.Date(2026, 11, 30, 10, 0, 0, 0, loc)
	// Monday 2026-11-30 18:30 +07:00
	monEvening := time.Date(2026, 11, 30, 18, 30, 0, 0, loc)
	// Sunday 2026-11-29 10:00 +07:00
	sunMorning := time.Date(2026, 11, 29, 10, 0, 0, 0, loc)

	if !EvaluateCutoff(nil, monMorning, loc) {
		t.Fatal("expected empty rules to allow allocation")
	}

	rules := []CutOffRule{
		{ActiveStatus: AllocationActive, DayType: CutOffWorkingDay, ActiveTime: "08:00:00", DeactiveTime: "17:30:00"},
	}
	if !EvaluateCutoff(rules, monMorning, loc) {
		t.Fatal("expected Monday 10:00 to be within working-day cutoff")
	}
	if EvaluateCutoff(rules, monEvening, loc) {
		t.Fatal("expected Monday 18:30 to be outside working-day cutoff")
	}
	if EvaluateCutoff(rules, sunMorning, loc) {
		t.Fatal("expected Sunday 10:00 to be outside working-day cutoff")
	}

	// Specific date overrides day_type (e.g. half-day 08:00-09:30 on 2026-11-30)
	rulesWithOverride := append(rules, CutOffRule{
		ActiveStatus: AllocationActive,
		SpecificDate: "2026-11-30",
		ActiveTime:   "08:00:00",
		DeactiveTime: "09:30:00",
	})
	if EvaluateCutoff(rulesWithOverride, monMorning, loc) {
		t.Fatal("expected specific_date rule to take precedence over working-day rule")
	}
}

func TestSelectAssignee_PreAssigneeAndRoundRobin(t *testing.T) {
	t1 := time.Date(2026, 11, 30, 9, 0, 0, 0, time.UTC)
	t2 := time.Date(2026, 11, 30, 9, 5, 0, 0, time.UTC)
	limit2 := 2

	group := AllocationGroup{
		TenantID:     "t1",
		GroupCode:    "LOAN_REVIEW",
		Name:         "Loan Review",
		ActiveStatus: AllocationActive,
		LimitCheck:   true,
	}

	users := []AllocationUser{
		{ActorID: "alice", ActiveStatus: AllocationActive, TotalCount: 2, LimitCase: &limit2, LastAssignedAt: &t1},
		{ActorID: "bob", ActiveStatus: AllocationActive, TotalCount: 1, LimitCase: &limit2, LastAssignedAt: &t2},
		{ActorID: "carol", ActiveStatus: AllocationActive, TotalCount: 1, LimitCase: &limit2, LastAssignedAt: &t1},
		{ActorID: "dave", ActiveStatus: AllocationDeactive, TotalCount: 0, LimitCase: &limit2},
	}

	// 1. Round-robin picks carol (totalCount=1, earlier lastAssignedAt than bob; alice at limit=2; dave inactive)
	chosen, fallback, _ := SelectAssignee(group, users, "")
	if chosen == nil || chosen.ActorID != "carol" || fallback {
		t.Fatalf("expected carol without fallback, got %+v fallback=%v", chosen, fallback)
	}

	// 2. Eligible preAssignee (bob) is picked directly
	chosen, fallback, _ = SelectAssignee(group, users, "bob")
	if chosen == nil || chosen.ActorID != "bob" || fallback {
		t.Fatalf("expected preAssignee bob, got %+v fallback=%v", chosen, fallback)
	}

	// 3. Ineligible preAssignee (dave=deactive or alice=at limit) falls back to round-robin (carol)
	chosen, fallback, _ = SelectAssignee(group, users, "alice")
	if chosen == nil || chosen.ActorID != "carol" || !fallback {
		t.Fatalf("expected fallback to carol, got %+v fallback=%v", chosen, fallback)
	}

	// 4. Inactive group fails
	group.ActiveStatus = AllocationDeactive
	chosen, _, _ = SelectAssignee(group, users, "bob")
	if chosen != nil {
		t.Fatalf("expected nil for inactive group, got %+v", chosen)
	}
}

func TestComputeScheduledStatus(t *testing.T) {
	now := time.Date(2026, 11, 30, 12, 0, 0, 0, time.UTC)
	past := now.Add(-10 * time.Minute)
	future := now.Add(10 * time.Minute)

	status, changed := ComputeScheduledStatus(AllocationUser{
		ActiveStatus: AllocationDeactive,
		AutoActiveAt: &past,
	}, now)
	if !changed || status != AllocationActive {
		t.Fatalf("expected flip to ACTIVE, got %s changed=%v", status, changed)
	}

	status, changed = ComputeScheduledStatus(AllocationUser{
		ActiveStatus:   AllocationActive,
		AutoDeactiveAt: &future,
	}, now)
	if changed || status != AllocationActive {
		t.Fatalf("expected no flip for future deactive time, got %s changed=%v", status, changed)
	}
}
