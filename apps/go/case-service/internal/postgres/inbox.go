package postgres

import (
	"context"
	"crypto/sha256"
	"crypto/subtle"
	"strings"

	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/application"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

// ApplyInbox commits the receipt and the caller's Case-owned effects together.
// A duplicate with the same bytes is a no-op; a reused source event ID with
// different bytes is a conflict. The caller must verify the source event first
// and scope all SQL in apply to event.TenantID.
func (s *Store) ApplyInbox(ctx context.Context, event application.InboxEvent,
	apply func(context.Context, pgx.Tx) error) (bool, error) {
	if event.TenantID == uuid.Nil || strings.TrimSpace(event.Source) != event.Source ||
		event.Source == "" || len(event.Source) > 128 ||
		strings.TrimSpace(event.EventID) != event.EventID || event.EventID == "" || len(event.EventID) > 256 ||
		len(event.Payload) == 0 || len(event.Payload) > 1<<20 || event.AppliedAt.IsZero() || apply == nil {
		return false, application.ErrInvalid
	}
	digest := sha256.Sum256(event.Payload)
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, event.TenantID.String(), pgx.TxOptions{})
	if err != nil {
		return false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	tag, err := tx.Exec(ctx, `INSERT INTO case_inbox (tenant_id,source,event_id,payload_digest,applied_at)
		VALUES ($1,$2,$3,$4,$5) ON CONFLICT (tenant_id,source,event_id) DO NOTHING`, event.TenantID, event.Source, event.EventID, digest[:], event.AppliedAt.UTC())
	if err != nil {
		return false, err
	}
	if tag.RowsAffected() == 0 {
		var prior []byte
		err = tx.QueryRow(ctx, `SELECT payload_digest FROM case_inbox
			WHERE tenant_id=$1 AND source=$2 AND event_id=$3`, event.TenantID, event.Source, event.EventID).Scan(&prior)
		if err != nil {
			return false, err
		}
		if subtle.ConstantTimeCompare(prior, digest[:]) != 1 {
			return false, application.ErrConflict
		}
		return false, tx.Commit(ctx)
	}
	if err = apply(ctx, tx); err != nil {
		return false, err
	}
	if err = tx.Commit(ctx); err != nil {
		return false, err
	}
	return true, nil
}
