package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
)

// OrgClosureEdge represents one ancestor->descendant edge replicated from authz-app.
type OrgClosureEdge struct {
	AncestorID   string `json:"ancestor_id"`
	DescendantID string `json:"descendant_id"`
	Depth        int    `json:"depth"`
}

// OrgUnitClosureEvent is the Kafka payload emitted on bpmp.org.events.v1 when an org tree changes.
type OrgUnitClosureEvent struct {
	TenantID   string           `json:"tenant_id"`
	OrgID      string           `json:"org_id"`
	OrgVersion int64            `json:"org_version"`
	Edges      []OrgClosureEdge `json:"edges"`
	OccurredAt time.Time        `json:"occurred_at"`
}

// DecodeOrgUnitClosureEvent parses and validates an org_unit_closure replication event.
func DecodeOrgUnitClosureEvent(raw []byte) (OrgUnitClosureEvent, error) {
	var evt OrgUnitClosureEvent
	if err := json.Unmarshal(raw, &evt); err != nil {
		return evt, err
	}
	evt.TenantID = strings.TrimSpace(evt.TenantID)
	evt.OrgID = strings.TrimSpace(evt.OrgID)
	if evt.TenantID == "" || evt.OrgID == "" {
		return evt, errors.New("org_unit_closure event requires tenant_id and org_id")
	}
	if evt.OrgVersion <= 0 {
		evt.OrgVersion = 1
	}
	return evt, nil
}

// SyncOrgUnitClosure atomically replaces the local read-only org_unit_closure replica for (tenant_id, org_id)
// inside a transaction-scoped RLS context (SET LOCAL app.current_tenant).
func (s *Store) SyncOrgUnitClosure(ctx context.Context, evt OrgUnitClosureEvent) error {
	if s == nil || s.pool == nil {
		return errors.New("human-runtime postgres store is nil")
	}
	if strings.TrimSpace(evt.TenantID) == "" || strings.TrimSpace(evt.OrgID) == "" {
		return errors.New("tenant_id and org_id are required")
	}
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, evt.TenantID, func(txCtx context.Context, tx pgx.Tx) error {
		var currentVer int64
		err := tx.QueryRow(txCtx, `
			SELECT COALESCE(MAX(org_version), 0)
			FROM org_unit_closure
			WHERE tenant_id = $1 AND org_id = $2
		`, evt.TenantID, evt.OrgID).Scan(&currentVer)
		if err != nil {
			return err
		}
		if evt.OrgVersion > 0 && currentVer > evt.OrgVersion {
			// Ignore stale out-of-order replication events.
			return nil
		}
		if _, err := tx.Exec(txCtx, `
			DELETE FROM org_unit_closure
			WHERE tenant_id = $1 AND org_id = $2
		`, evt.TenantID, evt.OrgID); err != nil {
			return err
		}
		for _, edge := range evt.Edges {
			anc := strings.TrimSpace(edge.AncestorID)
			desc := strings.TrimSpace(edge.DescendantID)
			if anc == "" || desc == "" || edge.Depth < 0 {
				continue
			}
			if _, err := tx.Exec(txCtx, `
				INSERT INTO org_unit_closure (tenant_id, org_id, ancestor_id, descendant_id, depth, org_version, updated_at)
				VALUES ($1, $2, $3, $4, $5, $6, now())
				ON CONFLICT (tenant_id, ancestor_id, descendant_id)
				DO UPDATE SET depth = EXCLUDED.depth, org_version = EXCLUDED.org_version, updated_at = now()
			`, evt.TenantID, evt.OrgID, anc, desc, edge.Depth, evt.OrgVersion); err != nil {
				return err
			}
		}
		return nil
	})
}
