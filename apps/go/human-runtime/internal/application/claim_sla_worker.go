package application

import (
	"context"
	"errors"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
)

// ElevationRevokedEvent signals ODS / OPAL that temporary task elevation must terminate immediately.
type ElevationRevokedEvent struct {
	TenantID         string
	WorkItemID       string
	PreviousAssignee string
	BoundResourceURN string
	Reason           string
	OccurredAt       time.Time
}

type ClaimSLAStore interface {
	ListExpiredClaimedItems(ctx context.Context, now time.Time, limit int) ([]ExpiredClaimedItem, error)
	SaveAutoUnclaimed(ctx context.Context, updated domain.WorkItem, reason string) error
}

type ExpiredClaimedItem struct {
	Item          domain.WorkItem
	FallbackQueue string
}

type ElevationRevocationPublisher interface {
	PublishElevationRevoked(ctx context.Context, event ElevationRevokedEvent) error
}

// ClaimSLAAutoUnclaimWorker enforces Authorization.md §5.3:
// Automatically unclaims tasks held past their claim-relative SLA (claimed_at + claim_sla_seconds)
// back to their candidate queue and immediately emits an elevation revocation event for ODS.
type ClaimSLAAutoUnclaimWorker struct {
	store     ClaimSLAStore
	publisher ElevationRevocationPublisher
	batchSize int
}

func NewClaimSLAAutoUnclaimWorker(store ClaimSLAStore, publisher ElevationRevocationPublisher, batchSize int) (*ClaimSLAAutoUnclaimWorker, error) {
	if store == nil || batchSize <= 0 {
		return nil, errors.New("claim SLA auto-unclaim worker requires store and positive batch size")
	}
	return &ClaimSLAAutoUnclaimWorker{
		store:     store,
		publisher: publisher,
		batchSize: batchSize,
	}, nil
}

func (w *ClaimSLAAutoUnclaimWorker) RunOnce(ctx context.Context, now time.Time) (int, error) {
	expired, err := w.store.ListExpiredClaimedItems(ctx, now.UTC(), w.batchSize)
	if err != nil {
		return 0, err
	}
	processed := 0
	for _, entry := range expired {
		prevAssignee := entry.Item.Assignment.AssigneeID
		unclaimed, unclaimErr := domain.AutoUnclaimOnSLABreach(entry.Item, entry.FallbackQueue, now.UTC())
		if unclaimErr != nil {
			continue
		}
		if err = w.store.SaveAutoUnclaimed(ctx, unclaimed, "CLAIM_SLA_EXPIRED"); err != nil {
			return processed, err
		}
		if w.publisher != nil && entry.Item.BoundResourceURN != "" {
			if err = w.publisher.PublishElevationRevoked(ctx, ElevationRevokedEvent{
				TenantID:         entry.Item.TenantID,
				WorkItemID:       entry.Item.ID,
				PreviousAssignee: prevAssignee,
				BoundResourceURN: entry.Item.BoundResourceURN,
				Reason:           "CLAIM_SLA_EXPIRED",
				OccurredAt:       now.UTC(),
			}); err != nil {
				return processed, err
			}
		}
		processed++
	}
	return processed, nil
}
