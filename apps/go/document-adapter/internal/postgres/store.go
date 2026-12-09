package postgres

import (
	"context"
	"encoding/json"
	"fmt"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/document-adapter/internal/application"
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
		return nil, fmt.Errorf("parse document postgres dsn: %w", err)
	}
	cfg.MaxConns = 16
	cfg.MinConns = 2
	cfg.MaxConnLifetime = 30 * time.Minute
	cfg.MaxConnIdleTime = 5 * time.Minute
	cfg.HealthCheckPeriod = 30 * time.Second

	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("open document postgres pool: %w", err)
	}
	pingCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	if err := pool.Ping(pingCtx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("ping document postgres: %w", err)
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
			INSERT INTO document_outbox (
				event_id, tenant_id, aggregate_type, aggregate_id, aggregate_version,
				event_type, correlation_id, payload_json, created_at
			) VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb, $9)
			ON CONFLICT (event_id) DO NOTHING
		`, evt.EventID, evt.TenantID, evt.AggregateType, evt.AggregateID, evt.AggregateVersion,
			evt.EventType, evt.CorrelationID, evt.PayloadJSON, evt.OccurredAt)
		return err
	})
}

func (s *Store) FetchUnpublished(ctx context.Context, limit int) ([]odsruntime.OutboxEnvelope, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT event_id, tenant_id, aggregate_type, aggregate_id, aggregate_version,
		       event_type, correlation_id, payload_json::text, created_at
		FROM document_outbox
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
			&env.EventID, &env.TenantID, &env.AggregateType, &env.AggregateID,
			&env.AggregateVersion, &env.EventType, &env.CorrelationID, &payload, &env.OccurredAt,
		); err != nil {
			return nil, err
		}
		env.SchemaVersion = 1
		env.Producer = "document-adapter"
		env.Payload = json.RawMessage(payload)
		out = append(out, env)
	}
	return out, rows.Err()
}

func (s *Store) MarkPublished(ctx context.Context, eventID string, publishedAt time.Time) error {
	_, err := s.pool.Exec(ctx, `UPDATE document_outbox SET published_at = $2 WHERE event_id = $1 AND published_at IS NULL`, eventID, publishedAt)
	return err
}

func (s *Store) LoadAll(ctx context.Context) ([]application.UploadSession, []application.Document, error) {
	uRows, err := s.pool.Query(ctx, `
		SELECT id, tenant_id, owner_ref_type, owner_ref_id, file_name, declared_mime, declared_size_bytes,
		       quarantine_object_key, status, version, expires_at, created_by, created_at, updated_at
		FROM document_upload_sessions ORDER BY created_at ASC
	`)
	if err != nil {
		return nil, nil, err
	}
	defer uRows.Close()
	var uploads []application.UploadSession
	for uRows.Next() {
		var u application.UploadSession
		var status string
		if err := uRows.Scan(&u.ID, &u.TenantID, &u.OwnerRefType, &u.OwnerRefID, &u.FileName, &u.DeclaredMIME, &u.DeclaredSizeBytes,
			&u.QuarantineObjectKey, &status, &u.Version, &u.ExpiresAt, &u.CreatedBy, &u.CreatedAt, &u.UpdatedAt); err != nil {
			return nil, nil, err
		}
		u.Status = application.Status(status)
		uploads = append(uploads, u)
	}
	if err := uRows.Err(); err != nil {
		return nil, nil, err
	}

	dRows, err := s.pool.Query(ctx, `
		SELECT id, tenant_id, upload_session_id, owner_ref_type, owner_ref_id, file_name, mime_type, size_bytes,
		       content_sha256, storage_object_key, status, legal_hold, retention_until, ocr_status, version,
		       created_by, created_at, updated_at
		FROM documents ORDER BY created_at ASC
	`)
	if err != nil {
		return nil, nil, err
	}
	defer dRows.Close()
	var docs []application.Document
	for dRows.Next() {
		var d application.Document
		var status string
		if err := dRows.Scan(&d.ID, &d.TenantID, &d.UploadSessionID, &d.OwnerRefType, &d.OwnerRefID, &d.FileName,
			&d.MIMEType, &d.SizeBytes, &d.ContentSHA256, &d.StorageKey, &status, &d.LegalHold,
			&d.RetentionUntil, &d.OCRStatus, &d.Version, &d.CreatedBy, &d.CreatedAt, &d.UpdatedAt); err != nil {
			return nil, nil, err
		}
		d.Status = application.Status(status)
		docs = append(docs, d)
	}
	return uploads, docs, dRows.Err()
}

func (s *Store) UpsertUploadSession(ctx context.Context, session application.UploadSession) error {
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, session.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO document_upload_sessions (
				id, tenant_id, owner_ref_type, owner_ref_id, file_name, declared_mime, declared_size_bytes,
				quarantine_object_key, status, version, expires_at, created_by, created_at, updated_at
			) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
			ON CONFLICT (id) DO UPDATE SET
				status = EXCLUDED.status,
				version = EXCLUDED.version,
				updated_at = EXCLUDED.updated_at
		`, session.ID, session.TenantID, session.OwnerRefType, session.OwnerRefID, session.FileName,
			session.DeclaredMIME, session.DeclaredSizeBytes, session.QuarantineObjectKey, string(session.Status),
			session.Version, session.ExpiresAt, session.CreatedBy, session.CreatedAt, session.UpdatedAt)
		return err
	})
}

func (s *Store) UpsertDocument(ctx context.Context, doc application.Document) error {
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, doc.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO documents (
				id, tenant_id, upload_session_id, owner_ref_type, owner_ref_id, file_name, mime_type, size_bytes,
				content_sha256, storage_object_key, status, legal_hold, retention_until, ocr_status, version,
				created_by, created_at, updated_at
			) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)
			ON CONFLICT (id) DO UPDATE SET
				storage_object_key = EXCLUDED.storage_object_key,
				status = EXCLUDED.status,
				legal_hold = EXCLUDED.legal_hold,
				retention_until = EXCLUDED.retention_until,
				ocr_status = EXCLUDED.ocr_status,
				version = EXCLUDED.version,
				updated_at = EXCLUDED.updated_at
		`, doc.ID, doc.TenantID, doc.UploadSessionID, doc.OwnerRefType, doc.OwnerRefID, doc.FileName,
			doc.MIMEType, doc.SizeBytes, doc.ContentSHA256, doc.StorageKey, string(doc.Status),
			doc.LegalHold, doc.RetentionUntil, doc.OCRStatus, doc.Version, doc.CreatedBy, doc.CreatedAt, doc.UpdatedAt)
		return err
	})
}

func (s *Store) AppendAudit(ctx context.Context, rec application.AuditRecord) error {
	detailsJSON, _ := json.Marshal(map[string]string{"details": rec.Details})
	return pgtenant.WithPgxTenantIdentifierTx(ctx, s.pool, rec.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO document_audit_log (audit_id, tenant_id, actor_id, document_id, action, correlation_id, details_json, occurred_at)
			VALUES ($1,$2,$3,$4,$5,$6,$7::jsonb,$8)
			ON CONFLICT (audit_id) DO NOTHING
		`, rec.AuditID, rec.TenantID, rec.ActorID, rec.DocumentID, rec.Action, rec.CorrelationID, string(detailsJSON), rec.OccurredAt)
		return err
	})
}
