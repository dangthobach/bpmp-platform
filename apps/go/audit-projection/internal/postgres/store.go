package postgres

import (
	"context"
	"encoding/json"
	"fmt"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/audit-projection/internal/application"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type Store struct {
	pool *pgxpool.Pool
}

func Open(ctx context.Context, dsn string) (*Store, error) {
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		return nil, fmt.Errorf("parse audit postgres dsn: %w", err)
	}
	cfg.MaxConns = 16
	cfg.MinConns = 2
	cfg.MaxConnLifetime = 30 * time.Minute
	cfg.MaxConnIdleTime = 5 * time.Minute
	cfg.HealthCheckPeriod = 30 * time.Second

	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("open audit postgres pool: %w", err)
	}
	pingCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	if err := pool.Ping(pingCtx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("ping audit postgres: %w", err)
	}
	return &Store{pool: pool}, nil
}

func (s *Store) Close() {
	if s != nil && s.pool != nil {
		s.pool.Close()
	}
}

func (s *Store) Ping(ctx context.Context) error {
	pingCtx, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	return s.pool.Ping(pingCtx)
}

// UpsertEntry persists a redacted projected audit entry idempotently (safe for Kafka replay).
func (s *Store) UpsertEntry(ctx context.Context, entry application.ProjectedEntry) error {
	metaJSON, _ := json.Marshal(entry.RedactedMetadata)
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, entry.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO audit_projection_entries (
				tenant_id, event_id, source_service, aggregate_type, aggregate_id,
				action, actor_id, correlation_id, occurred_at, redacted_metadata,
				legal_hold, projection_generation
			) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::jsonb, $11, $12)
			ON CONFLICT (tenant_id, event_id) DO NOTHING
		`, entry.TenantID, entry.EventID, entry.SourceService, entry.AggregateType, entry.AggregateID,
			entry.Action, entry.ActorID, entry.CorrelationID, entry.OccurredAt, string(metaJSON),
			entry.LegalHold, entry.ProjectionGeneration)
		return err
	})
}

func (s *Store) SearchEntries(ctx context.Context, tenantID string, q application.SearchQuery) ([]application.ProjectedEntry, int64, error) {
	limit := q.Limit
	if limit <= 0 || limit > 100 {
		limit = 25
	}
	entries := make([]application.ProjectedEntry, 0, limit)
	var maxGen int64 = 1
	err := pgtenant.WithPgxTenantIdentifierReadTx(ctx, s.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT event_id, tenant_id, source_service, aggregate_type, aggregate_id,
			       action, actor_id, correlation_id, occurred_at, redacted_metadata::text,
			       legal_hold, projection_generation
			FROM audit_projection_entries
			WHERE tenant_id = $1
			  AND ($2 = '' OR source_service = $2)
			  AND ($3 = '' OR aggregate_type = $3)
			  AND ($4 = '' OR aggregate_id = $4)
			  AND ($5 = '' OR actor_id = $5)
			  AND ($6 = '' OR event_id < $6)
			ORDER BY occurred_at DESC, event_id DESC
			LIMIT $7
		`, tenantID, q.SourceService, q.AggregateType, q.AggregateID, q.ActorID, q.AfterEventID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()

		for rows.Next() {
			var e application.ProjectedEntry
			var metaRaw string
			if err := rows.Scan(
				&e.EventID, &e.TenantID, &e.SourceService, &e.AggregateType, &e.AggregateID,
				&e.Action, &e.ActorID, &e.CorrelationID, &e.OccurredAt, &metaRaw,
				&e.LegalHold, &e.ProjectionGeneration,
			); err != nil {
				return err
			}
			e.RedactedMetadata = make(map[string]string)
			if metaRaw != "" {
				_ = json.Unmarshal([]byte(metaRaw), &e.RedactedMetadata)
			}
			if e.ProjectionGeneration > maxGen {
				maxGen = e.ProjectionGeneration
			}
			entries = append(entries, e)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, 0, err
	}
	return entries, maxGen, nil
}
