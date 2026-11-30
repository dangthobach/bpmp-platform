package application

import (
	"context"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

type fakeAllocationStore struct {
	groups   map[string]domain.AllocationGroup
	users    map[string][]domain.AllocationUser
	rules    map[string][]domain.CutOffRule
	history  []domain.AllocationHistoryEntry
	late     []domain.AllocationLateItem
	assigned map[string]string
}

func newFakeAllocationStore() *fakeAllocationStore {
	return &fakeAllocationStore{
		groups:   map[string]domain.AllocationGroup{},
		users:    map[string][]domain.AllocationUser{},
		rules:    map[string][]domain.CutOffRule{},
		assigned: map[string]string{},
	}
}

func (f *fakeAllocationStore) CreateAllocationGroup(_ context.Context, g domain.AllocationGroup) (domain.AllocationGroup, error) {
	f.groups[g.ID] = g
	return g, nil
}
func (f *fakeAllocationStore) GetAllocationGroup(_ context.Context, _, id string) (domain.AllocationGroup, error) {
	g, ok := f.groups[id]
	if !ok {
		return domain.AllocationGroup{}, ErrAllocationNotFound
	}
	return g, nil
}
func (f *fakeAllocationStore) GetAllocationGroupByCode(_ context.Context, _, code string) (domain.AllocationGroup, error) {
	for _, g := range f.groups {
		if g.GroupCode == code {
			return g, nil
		}
	}
	return domain.AllocationGroup{}, ErrAllocationNotFound
}
func (f *fakeAllocationStore) ListAllocationGroups(_ context.Context, _ string, _ int) ([]domain.AllocationGroup, error) {
	out := make([]domain.AllocationGroup, 0, len(f.groups))
	for _, g := range f.groups {
		out = append(out, g)
	}
	return out, nil
}
func (f *fakeAllocationStore) UpdateAllocationGroup(_ context.Context, g domain.AllocationGroup, expected int64) (domain.AllocationGroup, error) {
	cur, ok := f.groups[g.ID]
	if !ok {
		return domain.AllocationGroup{}, ErrAllocationNotFound
	}
	if cur.RowVersion != expected {
		return domain.AllocationGroup{}, ErrAllocationConflict
	}
	g.RowVersion = cur.RowVersion + 1
	f.groups[g.ID] = g
	return g, nil
}
func (f *fakeAllocationStore) SoftDeleteAllocationGroup(_ context.Context, _, id string, expected int64, _, _ string, _ time.Time) error {
	cur, ok := f.groups[id]
	if !ok {
		return ErrAllocationNotFound
	}
	if cur.RowVersion != expected {
		return ErrAllocationConflict
	}
	cur.IsDeleted = true
	f.groups[id] = cur
	return nil
}
func (f *fakeAllocationStore) ReplaceAllocationScopes(_ context.Context, _, _ string, _ []domain.AllocationScope, _ string, _ time.Time) error {
	return nil
}
func (f *fakeAllocationStore) UpsertAllocationUsers(_ context.Context, _, groupID string, users []domain.AllocationUser, _ string, _ time.Time) error {
	f.users[groupID] = users
	return nil
}
func (f *fakeAllocationStore) ListAllocationUsers(_ context.Context, _, groupID string) ([]domain.AllocationUser, error) {
	return f.users[groupID], nil
}
func (f *fakeAllocationStore) UpsertCutOffRule(_ context.Context, r domain.CutOffRule, _ string, _ time.Time) (domain.CutOffRule, error) {
	f.rules[r.AllocationGroupID] = append(f.rules[r.AllocationGroupID], r)
	return r, nil
}
func (f *fakeAllocationStore) DeleteCutOffRule(_ context.Context, _, groupID, ruleID string) error {
	var next []domain.CutOffRule
	for _, r := range f.rules[groupID] {
		if r.ID != ruleID {
			next = append(next, r)
		}
	}
	f.rules[groupID] = next
	return nil
}
func (f *fakeAllocationStore) ListCutOffRules(_ context.Context, _, groupID string) ([]domain.CutOffRule, error) {
	return f.rules[groupID], nil
}
func (f *fakeAllocationStore) ReplaceAllocationRoles(_ context.Context, _, _ string, _ []domain.AllocationGroupRole, _ string, _ time.Time) error {
	return nil
}
func (f *fakeAllocationStore) AtomicAssignWorkItem(_ context.Context, p AtomicAssignParams) (domain.AllocationHistoryEntry, error) {
	f.assigned[p.WorkItemID] = p.TargetActorID
	for i := range f.users[p.AllocationGroupID] {
		if f.users[p.AllocationGroupID][i].ActorID == p.TargetActorID {
			f.users[p.AllocationGroupID][i].TotalCount++
			t := p.OccurredAt
			f.users[p.AllocationGroupID][i].LastAssignedAt = &t
		}
	}
	entry := domain.AllocationHistoryEntry{
		TenantID: p.TenantID, ID: p.HistoryID, AllocationGroupID: p.AllocationGroupID,
		ApplicationID: p.ApplicationID, WorkItemID: p.WorkItemID, AssignedActorID: p.TargetActorID,
		Action: p.Action, Status: domain.AllocationOutcomeSuccess, Reason: p.Reason,
		ProcessedBy: p.ProcessedBy, CorrelationID: p.CorrelationID, CreatedAt: p.OccurredAt,
	}
	f.history = append(f.history, entry)
	return entry, nil
}
func (f *fakeAllocationStore) RecordAllocationOutcome(_ context.Context, entry domain.AllocationHistoryEntry, lateItem *domain.AllocationLateItem) error {
	f.history = append(f.history, entry)
	if lateItem != nil {
		f.late = append(f.late, *lateItem)
	}
	return nil
}
func (f *fakeAllocationStore) ListAllocationHistory(_ context.Context, _, _, _ string, _ int) ([]domain.AllocationHistoryEntry, error) {
	return f.history, nil
}
func (f *fakeAllocationStore) ResetDueGroupCounters(_ context.Context, _ time.Time) (int, error) {
	return 0, nil
}
func (f *fakeAllocationStore) ApplyScheduledUserStatuses(_ context.Context, _ time.Time) (int, error) {
	return 0, nil
}
func (f *fakeAllocationStore) ClaimDueAllocationLateItems(_ context.Context, _ string, _ int, _ time.Duration, _ time.Time) ([]domain.AllocationLateItem, error) {
	var due []domain.AllocationLateItem
	for _, it := range f.late {
		if it.Status == "PENDING" {
			due = append(due, it)
		}
	}
	return due, nil
}
func (f *fakeAllocationStore) CompleteAllocationLateItem(_ context.Context, _, itemID, status, lastErr string, _ *time.Time, _ time.Time) error {
	for i := range f.late {
		if f.late[i].ID == itemID {
			f.late[i].Status = status
			f.late[i].LastError = lastErr
		}
	}
	return nil
}

func TestAllocationService_AutoAllocateAndLateRetry(t *testing.T) {
	store := newFakeAllocationStore()
	svc, err := NewAllocationService(store)
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()

	grp, err := svc.CreateGroup(ctx, domain.AllocationGroup{
		TenantID: "tenant-1", GroupCode: "CREDIT_L1", Name: "Credit Level 1",
		ActiveStatus: domain.AllocationActive, Timezone: "UTC", CreatedBy: "admin", UpdatedBy: "admin",
	})
	if err != nil {
		t.Fatalf("create group: %v", err)
	}
	if err := svc.UpsertUsers(ctx, "tenant-1", grp.ID, []domain.AllocationUser{
		{ActorID: "u1", ActiveStatus: domain.AllocationActive},
		{ActorID: "u2", ActiveStatus: domain.AllocationActive},
	}, "admin"); err != nil {
		t.Fatalf("upsert users: %v", err)
	}
	if _, err := svc.UpsertCutOffRule(ctx, domain.CutOffRule{
		TenantID: "tenant-1", AllocationGroupID: grp.ID,
		ActiveStatus: domain.AllocationActive, DayType: domain.CutOffEveryday,
		ActiveTime: "08:00:00", DeactiveTime: "17:00:00",
	}, "admin"); err != nil {
		t.Fatalf("upsert cutoff: %v", err)
	}

	// Outside cutoff -> ALLOCATION_LATE queued
	lateTime := time.Date(2026, 11, 30, 20, 0, 0, 0, time.UTC)
	res, err := svc.AutoAllocate(ctx, AutoAllocateRequest{
		TenantID: "tenant-1", GroupCode: "CREDIT_L1",
		ApplicationID: "APP-001", WorkItemID: "WI-001", OccurredAt: lateTime,
	})
	if err != nil || res.Status != domain.AllocationOutcomeLate {
		t.Fatalf("expected ALLOCATION_LATE, got %+v err=%v", res, err)
	}
	if len(store.late) != 1 {
		t.Fatalf("expected 1 late item queued, got %d", len(store.late))
	}

	// Next morning -> Late Retry job assigns WI-001 to u1
	svc.now = func() time.Time { return time.Date(2026, 12, 1, 9, 0, 0, 0, time.UTC) }
	retried, err := svc.RunAllocationLateRetry(ctx, "worker-1", 10, time.Minute)
	if err != nil || retried != 1 {
		t.Fatalf("expected 1 late item retried, got %d err=%v", retried, err)
	}
	if store.assigned["WI-001"] != "u1" {
		t.Fatalf("expected WI-001 assigned to u1, got %q", store.assigned["WI-001"])
	}

	// Next allocation within cutoff round-robins to u2
	res2, err := svc.AutoAllocate(ctx, AutoAllocateRequest{
		TenantID: "tenant-1", GroupCode: "CREDIT_L1",
		ApplicationID: "APP-002", WorkItemID: "WI-002",
	})
	if err != nil || res2.Status != domain.AllocationOutcomeSuccess || res2.AssignedActorID != "u2" {
		t.Fatalf("expected round-robin to u2, got %+v err=%v", res2, err)
	}
}
