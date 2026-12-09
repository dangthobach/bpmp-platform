package postgres

import (
	"context"
	"encoding/json"
	"fmt"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/integration-hub/internal/application"
	"github.com/dangthobach/bpmp-platform/go/platform/odsruntime"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type Store struct {
	pool *pgxpool.Pool
}

func (s *Store) Pool() *pgxpool.Pool { return s.pool }

func Open(ctx context.Context, dsn string) (*Store, error) {
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		return nil, fmt.Errorf("parse integration postgres dsn: %w", err)
	}
	cfg.MaxConns = 16
	cfg.MinConns = 2
	cfg.MaxConnLifetime = 30 * time.Minute
	cfg.MaxConnIdleTime = 5 * time.Minute
	cfg.HealthCheckPeriod = 30 * time.Second

	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("open integration postgres pool: %w", err)
	}
	pingCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	if err := pool.Ping(pingCtx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("ping integration postgres: %w", err)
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

func (s *Store) AppendOutbox(ctx context.Context, evt application.OutboxEvent) error {
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, evt.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO integration_outbox (
				event_id, tenant_id, aggregate_id, aggregate_version,
				event_type, correlation_id, payload_json, created_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, $8)
			ON CONFLICT (event_id) DO NOTHING
		`, evt.EventID, evt.TenantID, evt.AggregateID, evt.AggregateVersion,
			evt.EventType, evt.CorrelationID, evt.PayloadJSON, evt.OccurredAt)
		return err
	})
}

func (s *Store) FetchUnpublished(ctx context.Context, limit int) ([]odsruntime.OutboxEnvelope, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT event_id, tenant_id, aggregate_id, aggregate_version,
		       event_type, correlation_id, payload_json::text, created_at
		FROM integration_outbox
		WHERE published_at IS NULL
		ORDER BY created_at ASC
		LIMIT $1
	`, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []odsruntime.OutboxEnvelope
	for rows.Next() {
		var env odsruntime.OutboxEnvelope
		var payload string
		if err := rows.Scan(
			&env.EventID, &env.TenantID, &env.AggregateID, &env.AggregateVersion,
			&env.EventType, &env.CorrelationID, &payload, &env.OccurredAt,
		); err != nil {
			return nil, err
		}
		env.SchemaVersion = 1
		env.AggregateType = "ExternalOperation"
		env.Producer = "integration-hub"
		env.Payload = json.RawMessage(payload)
		out = append(out, env)
	}
	return out, rows.Err()
}

func (s *Store) MarkPublished(ctx context.Context, eventID string, publishedAt time.Time) error {
	_, err := s.pool.Exec(ctx, `UPDATE integration_outbox SET published_at = $2 WHERE event_id = $1 AND published_at IS NULL`, eventID, publishedAt)
	return err
}

func (s *Store) LoadAll(ctx context.Context) ([]application.Endpoint, []application.Delivery, error) {
	epRows, err := s.pool.Query(ctx, `
		SELECT id, tenant_id, name, system_type, base_url, secret_ref, auth_mode,
		       timeout_ms, max_attempts, circuit_failure_threshold, circuit_open_seconds,
		       bulkhead_max_concurrency, status, version, created_at, updated_at
		FROM integration_endpoints ORDER BY created_at ASC
	`)
	if err != nil {
		return nil, nil, err
	}
	defer epRows.Close()
	var endpoints []application.Endpoint
	for epRows.Next() {
		var ep application.Endpoint
		var sysType string
		if err := epRows.Scan(
			&ep.ID, &ep.TenantID, &ep.Name, &sysType, &ep.BaseURL, &ep.SecretRef, &ep.AuthMode,
			&ep.TimeoutMS, &ep.MaxAttempts, &ep.CircuitFailureThreshold, &ep.CircuitOpenSeconds,
			&ep.BulkheadMaxConcurrency, &ep.Status, &ep.Version, &ep.CreatedAt, &ep.UpdatedAt,
		); err != nil {
			return nil, nil, err
		}
		ep.SystemType = application.SystemType(sysType)
		ep.CircuitState = application.CircuitClosed
		endpoints = append(endpoints, ep)
	}
	if err := epRows.Err(); err != nil {
		return nil, nil, err
	}

	delRows, err := s.pool.Query(ctx, `
		SELECT id, tenant_id, endpoint_id, correlation_id, downstream_idempotency_key,
		       payload_digest, redacted_summary, status, attempt_count, max_attempts,
		       next_attempt_at, COALESCE(last_response_class, ''), version, created_at, updated_at
		FROM integration_deliveries ORDER BY created_at ASC
	`)
	if err != nil {
		return nil, nil, err
	}
	defer delRows.Close()
	var deliveries []application.Delivery
	for delRows.Next() {
		var d application.Delivery
		var status string
		if err := delRows.Scan(
			&d.ID, &d.TenantID, &d.EndpointID, &d.CorrelationID, &d.DownstreamIdempotencyKey,
			&d.PayloadDigest, &d.RedactedSummary, &status, &d.AttemptCount, &d.MaxAttempts,
			&d.NextAttemptAt, &d.LastResponseClass, &d.Version, &d.CreatedAt, &d.UpdatedAt,
		); err != nil {
			return nil, nil, err
		}
		d.Status = application.DeliveryStatus(status)
		deliveries = append(deliveries, d)
	}
	return endpoints, deliveries, delRows.Err()
}

func (s *Store) UpsertEndpoint(ctx context.Context, ep application.Endpoint) error {
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, ep.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO integration_endpoints (
				id, tenant_id, name, system_type, base_url, secret_ref, auth_mode,
				timeout_ms, max_attempts, circuit_failure_threshold, circuit_open_seconds,
				bulkhead_max_concurrency, status, version, created_at, updated_at
			) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
			ON CONFLICT (id) DO UPDATE SET
				name = EXCLUDED.name,
				base_url = EXCLUDED.base_url,
				secret_ref = EXCLUDED.secret_ref,
				timeout_ms = EXCLUDED.timeout_ms,
				max_attempts = EXCLUDED.max_attempts,
				status = EXCLUDED.status,
				version = EXCLUDED.version,
				updated_at = EXCLUDED.updated_at
		`, ep.ID, ep.TenantID, ep.Name, string(ep.SystemType), ep.BaseURL, ep.SecretRef, ep.AuthMode,
			ep.TimeoutMS, ep.MaxAttempts, ep.CircuitFailureThreshold, ep.CircuitOpenSeconds,
			ep.BulkheadMaxConcurrency, ep.Status, ep.Version, ep.CreatedAt, ep.UpdatedAt)
		return err
	})
}

func (s *Store) UpsertDelivery(ctx context.Context, del application.Delivery) error {
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, del.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO integration_deliveries (
				id, tenant_id, endpoint_id, correlation_id, downstream_idempotency_key,
				payload_digest, redacted_summary, status, attempt_count, max_attempts,
				next_attempt_at, last_response_class, version, created_at, updated_at
			) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
			ON CONFLICT (id) DO UPDATE SET
				status = EXCLUDED.status,
				attempt_count = EXCLUDED.attempt_count,
				max_attempts = EXCLUDED.max_attempts,
				next_attempt_at = EXCLUDED.next_attempt_at,
				last_response_class = EXCLUDED.last_response_class,
				version = EXCLUDED.version,
				updated_at = EXCLUDED.updated_at
		`, del.ID, del.TenantID, del.EndpointID, del.CorrelationID, del.DownstreamIdempotencyKey,
			del.PayloadDigest, del.RedactedSummary, string(del.Status), del.AttemptCount, del.MaxAttempts,
			del.NextAttemptAt, del.LastResponseClass, del.Version, del.CreatedAt, del.UpdatedAt)
		return err
	})
}
