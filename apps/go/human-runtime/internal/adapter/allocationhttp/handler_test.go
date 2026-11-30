package allocationhttp

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

type memStore struct {
	groups map[string]domain.AllocationGroup
}

func (m *memStore) CreateAllocationGroup(_ context.Context, g domain.AllocationGroup) (domain.AllocationGroup, error) {
	m.groups[g.ID] = g
	return g, nil
}
func (m *memStore) GetAllocationGroup(_ context.Context, _, id string) (domain.AllocationGroup, error) {
	g, ok := m.groups[id]
	if !ok {
		return domain.AllocationGroup{}, application.ErrAllocationNotFound
	}
	return g, nil
}
func (m *memStore) GetAllocationGroupByCode(_ context.Context, _, code string) (domain.AllocationGroup, error) {
	for _, g := range m.groups {
		if g.GroupCode == code {
			return g, nil
		}
	}
	return domain.AllocationGroup{}, application.ErrAllocationNotFound
}
func (m *memStore) ListAllocationGroups(_ context.Context, _ string, _ int) ([]domain.AllocationGroup, error) {
	var out []domain.AllocationGroup
	for _, g := range m.groups {
		out = append(out, g)
	}
	return out, nil
}
func (m *memStore) UpdateAllocationGroup(_ context.Context, g domain.AllocationGroup, expected int64) (domain.AllocationGroup, error) {
	cur := m.groups[g.ID]
	if cur.RowVersion != expected {
		return domain.AllocationGroup{}, application.ErrAllocationConflict
	}
	g.RowVersion = expected + 1
	m.groups[g.ID] = g
	return g, nil
}
func (m *memStore) SoftDeleteAllocationGroup(_ context.Context, _, _ string, _ int64, _, _ string, _ time.Time) error {
	return nil
}
func (m *memStore) ReplaceAllocationScopes(_ context.Context, _, _ string, _ []domain.AllocationScope, _ string, _ time.Time) error {
	return nil
}
func (m *memStore) UpsertAllocationUsers(_ context.Context, _, _ string, _ []domain.AllocationUser, _ string, _ time.Time) error {
	return nil
}
func (m *memStore) ListAllocationUsers(_ context.Context, _, _ string) ([]domain.AllocationUser, error) {
	return nil, nil
}
func (m *memStore) UpsertCutOffRule(_ context.Context, r domain.CutOffRule, _ string, _ time.Time) (domain.CutOffRule, error) {
	return r, nil
}
func (m *memStore) DeleteCutOffRule(_ context.Context, _, _, _ string) error { return nil }
func (m *memStore) ListCutOffRules(_ context.Context, _, _ string) ([]domain.CutOffRule, error) {
	return nil, nil
}
func (m *memStore) ReplaceAllocationRoles(_ context.Context, _, _ string, _ []domain.AllocationGroupRole, _ string, _ time.Time) error {
	return nil
}
func (m *memStore) AtomicAssignWorkItem(_ context.Context, p application.AtomicAssignParams) (domain.AllocationHistoryEntry, error) {
	return domain.AllocationHistoryEntry{ID: p.HistoryID, Status: domain.AllocationOutcomeSuccess, AssignedActorID: p.TargetActorID}, nil
}
func (m *memStore) RecordAllocationOutcome(_ context.Context, _ domain.AllocationHistoryEntry, _ *domain.AllocationLateItem) error {
	return nil
}
func (m *memStore) ListAllocationHistory(_ context.Context, _, _, _ string, _ int) ([]domain.AllocationHistoryEntry, error) {
	return nil, nil
}
func (m *memStore) ResetDueGroupCounters(_ context.Context, _ time.Time) (int, error) { return 0, nil }
func (m *memStore) ApplyScheduledUserStatuses(_ context.Context, _ time.Time) (int, error) {
	return 0, nil
}
func (m *memStore) ClaimDueAllocationLateItems(_ context.Context, _ string, _ int, _ time.Duration, _ time.Time) ([]domain.AllocationLateItem, error) {
	return nil, nil
}
func (m *memStore) CompleteAllocationLateItem(_ context.Context, _, _, _, _ string, _ *time.Time, _ time.Time) error {
	return nil
}

func TestAllocationHTTP_CreateAndPrecondition(t *testing.T) {
	svc, err := application.NewAllocationService(&memStore{groups: map[string]domain.AllocationGroup{}})
	if err != nil {
		t.Fatal(err)
	}
	h, err := NewHandler(svc)
	if err != nil {
		t.Fatal(err)
	}
	mux := h.Routes()

	req := httptest.NewRequest(http.MethodPost, "/v1/allocations/groups", bytes.NewBufferString(`{"groupCode":"LOAN_L1","name":"Loan L1"}`))
	req.Header.Set("X-BPMP-Tenant-ID", "11111111-1111-1111-1111-111111111111")
	req.Header.Set("X-BPMP-Actor-ID", "admin")
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, req)
	if rec.Code != http.StatusCreated {
		t.Fatalf("expected 201, got %d body=%s", rec.Code, rec.Body.String())
	}
	var created domain.AllocationGroup
	_ = json.Unmarshal(rec.Body.Bytes(), &created)

	// PATCH without If-Match or expectedVersion -> 428 Precondition Required
	patchReq := httptest.NewRequest(http.MethodPatch, "/v1/allocations/groups/"+created.ID, bytes.NewBufferString(`{"groupCode":"LOAN_L1","name":"Updated","activeStatus":"ACTIVE"}`))
	patchReq.Header.Set("X-BPMP-Tenant-ID", "11111111-1111-1111-1111-111111111111")
	patchReq.Header.Set("X-BPMP-Actor-ID", "admin")
	patchRec := httptest.NewRecorder()
	mux.ServeHTTP(patchRec, patchReq)
	if patchRec.Code != http.StatusPreconditionRequired {
		t.Fatalf("expected 428 without If-Match, got %d", patchRec.Code)
	}
}
