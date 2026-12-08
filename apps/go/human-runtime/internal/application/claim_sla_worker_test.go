package application

import (
	"context"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

type stubClaimSLAStore struct {
	items []ExpiredClaimedItem
	saved []domain.WorkItem
}

func (s *stubClaimSLAStore) ListExpiredClaimedItems(_ context.Context, _ time.Time, _ int) ([]ExpiredClaimedItem, error) {
	return s.items, nil
}

func (s *stubClaimSLAStore) SaveAutoUnclaimed(_ context.Context, updated domain.WorkItem, _ string) error {
	s.saved = append(s.saved, updated)
	return nil
}

type stubElevationPub struct {
	events []ElevationRevokedEvent
}

func (p *stubElevationPub) PublishElevationRevoked(_ context.Context, ev ElevationRevokedEvent) error {
	p.events = append(p.events, ev)
	return nil
}

func TestClaimSLAAutoUnclaimWorkerRevokesElevation(t *testing.T) {
	claimedAt := time.Date(2026, 12, 9, 10, 0, 0, 0, time.UTC)
	now := claimedAt.Add(35 * time.Minute)
	store := &stubClaimSLAStore{
		items: []ExpiredClaimedItem{{
			Item: domain.WorkItem{
				TenantID:            "tnt-1",
				ID:                  "tk-402",
				Status:              domain.WorkItemActive,
				Assignment:          domain.Assignment{AssigneeID: "usr_checker"},
				ClaimedAt:           &claimedAt,
				ClaimSLADuration:    30 * time.Minute,
				BoundResourceURN:    "urn:bpmp:tnt_acme:ods:invoice:inv-9981",
				ElevatedPermissions: []string{"ods:invoice:update"},
				Version:             2,
			},
			FallbackQueue: "grp:tnt_acme:dept.finance.approvers",
		}},
	}
	pub := &stubElevationPub{}
	worker, err := NewClaimSLAAutoUnclaimWorker(store, pub, 50)
	if err != nil {
		t.Fatal(err)
	}
	count, err := worker.RunOnce(context.Background(), now)
	if err != nil || count != 1 {
		t.Fatalf("expected 1 auto-unclaimed item, got count=%d err=%v", count, err)
	}
	if len(store.saved) != 1 || store.saved[0].Assignment.AssigneeID != "" || store.saved[0].Assignment.CandidateGroup != "grp:tnt_acme:dept.finance.approvers" {
		t.Fatalf("unexpected auto-unclaimed state: %+v", store.saved)
	}
	if len(pub.events) != 1 || pub.events[0].PreviousAssignee != "usr_checker" || pub.events[0].Reason != "CLAIM_SLA_EXPIRED" {
		t.Fatalf("expected elevation revocation event, got %+v", pub.events)
	}
}
