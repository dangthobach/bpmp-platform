package postgres

import (
	"context"
	"encoding/json"
	"fmt"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/master-data-service/internal/application"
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
		return nil, fmt.Errorf("parse mdm postgres dsn: %w", err)
	}
	cfg.MaxConns = 16
	cfg.MinConns = 2
	cfg.MaxConnLifetime = 30 * time.Minute
	cfg.MaxConnIdleTime = 5 * time.Minute
	cfg.HealthCheckPeriod = 30 * time.Second

	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("open mdm postgres pool: %w", err)
	}
	pingCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	if err := pool.Ping(pingCtx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("ping mdm postgres: %w", err)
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
			INSERT INTO mdm_outbox (
				event_id, tenant_id, dataset_id, publication_version,
				event_type, content_sha256, occurred_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7)
			ON CONFLICT (event_id) DO NOTHING
		`, evt.EventID, evt.TenantID, evt.DatasetID, evt.PublicationVersion,
			evt.EventType, evt.ContentSHA256, evt.OccurredAt)
		return err
	})
}

func (s *Store) FetchUnpublished(ctx context.Context, limit int) ([]odsruntime.OutboxEnvelope, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT event_id, tenant_id, dataset_id, publication_version,
		       event_type, content_sha256, occurred_at
		FROM mdm_outbox
		WHERE published_at IS NULL
		ORDER BY occurred_at ASC
		LIMIT $1
	`, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	var out []odsruntime.OutboxEnvelope
	for rows.Next() {
		var env odsruntime.OutboxEnvelope
		var sha string
		if err := rows.Scan(
			&env.EventID, &env.TenantID, &env.AggregateID, &env.AggregateVersion,
			&env.EventType, &sha, &env.OccurredAt,
		); err != nil {
			return nil, err
		}
		env.SchemaVersion = 1
		env.AggregateType = "MasterDataSet"
		env.Producer = "master-data-service"
		env.CorrelationID = env.EventID
		payload, _ := json.Marshal(map[string]any{"dataset_id": env.AggregateID, "content_sha256": sha})
		env.Payload = payload
		out = append(out, env)
	}
	return out, rows.Err()
}

func (s *Store) MarkPublished(ctx context.Context, eventID string, publishedAt time.Time) error {
	_, err := s.pool.Exec(ctx, `UPDATE mdm_outbox SET published_at = $2 WHERE event_id = $1 AND published_at IS NULL`, eventID, publishedAt)
	return err
}

func (s *Store) LoadAll(ctx context.Context) ([]application.Dataset, []application.Publication, []application.ConsumerAck, error) {
	dsRows, err := s.pool.Query(ctx, `
		SELECT id, tenant_id, code, name, current_publication_version, version, created_at, updated_at
		FROM mdm_datasets ORDER BY created_at ASC
	`)
	if err != nil {
		return nil, nil, nil, err
	}
	defer dsRows.Close()
	var datasets []application.Dataset
	for dsRows.Next() {
		var d application.Dataset
		if err := dsRows.Scan(&d.ID, &d.TenantID, &d.Code, &d.Name, &d.CurrentPublicationVersion, &d.Version, &d.CreatedAt, &d.UpdatedAt); err != nil {
			return nil, nil, nil, err
		}
		datasets = append(datasets, d)
	}
	if err := dsRows.Err(); err != nil {
		return nil, nil, nil, err
	}

	pubRows, err := s.pool.Query(ctx, `
		SELECT p.dataset_id, d.code, p.tenant_id, p.publication_version,
		       p.effective_from, p.effective_to, p.content_sha256, p.records_json,
		       p.rollback_of_version, p.published_by, p.published_at
		FROM mdm_publications p
		JOIN mdm_datasets d ON d.id = p.dataset_id
		ORDER BY p.published_at ASC
	`)
	if err != nil {
		return nil, nil, nil, err
	}
	defer pubRows.Close()
	var pubs []application.Publication
	for pubRows.Next() {
		var p application.Publication
		var raw []byte
		if err := pubRows.Scan(&p.DatasetID, &p.DatasetCode, &p.TenantID, &p.PublicationVersion,
			&p.EffectiveFrom, &p.EffectiveTo, &p.ContentSHA256, &raw,
			&p.RollbackOfVersion, &p.PublishedBy, &p.PublishedAt); err != nil {
			return nil, nil, nil, err
		}
		p.Records = make(map[string]string)
		if len(raw) > 0 {
			_ = json.Unmarshal(raw, &p.Records)
		}
		pubs = append(pubs, p)
	}
	if err := pubRows.Err(); err != nil {
		return nil, nil, nil, err
	}

	ackRows, err := s.pool.Query(ctx, `
		SELECT a.tenant_id, a.dataset_id, a.consumer_id, a.acknowledged_version, d.current_publication_version, a.acked_at
		FROM mdm_consumer_acks a
		JOIN mdm_datasets d ON d.id = a.dataset_id
	`)
	if err != nil {
		return nil, nil, nil, err
	}
	defer ackRows.Close()
	var acks []application.ConsumerAck
	for ackRows.Next() {
		var a application.ConsumerAck
		if err := ackRows.Scan(&a.TenantID, &a.DatasetID, &a.ConsumerID, &a.AcknowledgedVersion, &a.CurrentVersion, &a.AckedAt); err != nil {
			return nil, nil, nil, err
		}
		a.Lag = a.CurrentVersion - a.AcknowledgedVersion
		acks = append(acks, a)
	}
	return datasets, pubs, acks, ackRows.Err()
}

func (s *Store) SavePublication(ctx context.Context, ds application.Dataset, pub application.Publication, evt application.OutboxEvent) error {
	recordsJSON, err := json.Marshal(pub.Records)
	if err != nil {
		return err
	}
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, ds.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `
			INSERT INTO mdm_datasets (id, tenant_id, code, name, current_publication_version, version, created_at, updated_at)
			VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
			ON CONFLICT (id) DO UPDATE SET
				name = EXCLUDED.name,
				current_publication_version = EXCLUDED.current_publication_version,
				version = EXCLUDED.version,
				updated_at = EXCLUDED.updated_at
		`, ds.ID, ds.TenantID, ds.Code, ds.Name, ds.CurrentPublicationVersion, ds.Version, ds.CreatedAt, ds.UpdatedAt); err != nil {
			return err
		}

		if _, err := tx.Exec(ctx, `
			INSERT INTO mdm_publications (
				dataset_id, publication_version, tenant_id, effective_from, effective_to,
				content_sha256, records_json, rollback_of_version, published_by, published_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
			ON CONFLICT (dataset_id, publication_version) DO NOTHING
		`, pub.DatasetID, pub.PublicationVersion, pub.TenantID, pub.EffectiveFrom, pub.EffectiveTo,
			pub.ContentSHA256, recordsJSON, pub.RollbackOfVersion, pub.PublishedBy, pub.PublishedAt); err != nil {
			return err
		}

		if _, err := tx.Exec(ctx, `
			INSERT INTO mdm_outbox (
				event_id, tenant_id, dataset_id, publication_version,
				event_type, content_sha256, occurred_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7)
			ON CONFLICT (event_id) DO NOTHING
		`, evt.EventID, evt.TenantID, evt.DatasetID, evt.PublicationVersion,
			evt.EventType, evt.ContentSHA256, evt.OccurredAt); err != nil {
			return err
		}
		return nil
	})
}

func (s *Store) SaveAck(ctx context.Context, ack application.ConsumerAck) error {
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, ack.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO mdm_consumer_acks (tenant_id, dataset_id, consumer_id, acknowledged_version, acked_at)
			VALUES ($1, $2, $3, $4, $5)
			ON CONFLICT (tenant_id, dataset_id, consumer_id) DO UPDATE SET
				acknowledged_version = EXCLUDED.acknowledged_version,
				acked_at = EXCLUDED.acked_at
		`, ack.TenantID, ack.DatasetID, ack.ConsumerID, ack.AcknowledgedVersion, ack.AckedAt)
		return err
	})
}
