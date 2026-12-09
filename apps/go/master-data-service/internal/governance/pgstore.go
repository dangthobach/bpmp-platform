package governance

import (
	"context"
	"encoding/json"

	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Persistence persists MDM Maker-Checker change requests, live records, and immutable audit in mdm_db.
type Persistence interface {
	SaveChangeRequest(ctx context.Context, cr ChangeRequest) error
	ApplyApprovedRecordsAndAudit(ctx context.Context, cr ChangeRequest, audit AuditEntry) error
	AppendAudit(ctx context.Context, audit AuditEntry) error
}

type PGStore struct {
	pool *pgxpool.Pool
}

func NewPGStore(pool *pgxpool.Pool) *PGStore {
	return &PGStore{pool: pool}
}

func (p *PGStore) SaveChangeRequest(ctx context.Context, cr ChangeRequest) error {
	payloadRaw, err := json.Marshal(cr.Records)
	if err != nil {
		return err
	}
	return pgtenant.WithPgxTenantTx(ctx, p.pool, cr.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO mdm_change_requests (
				tenant_id, id, dataset_code, action, payload_json, status,
				maker_id, note_maker, checker_id, note_checker, created_at, submitted_at, decided_at
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5::jsonb, $6, $7, $8, NULLIF($9,''), $10, $11, $12, $13)
			ON CONFLICT (tenant_id, id) DO UPDATE SET
				status = EXCLUDED.status,
				checker_id = EXCLUDED.checker_id,
				note_checker = EXCLUDED.note_checker,
				submitted_at = EXCLUDED.submitted_at,
				decided_at = EXCLUDED.decided_at,
				row_version = mdm_change_requests.row_version + 1`,
			cr.TenantID, cr.ID, cr.DatasetCode, cr.Action, string(payloadRaw), cr.Status,
			cr.MakerID, cr.NoteMaker, cr.CheckerID, cr.NoteChecker, cr.CreatedAt, cr.SubmittedAt, cr.DecidedAt,
		)
		return err
	})
}

func (p *PGStore) ApplyApprovedRecordsAndAudit(ctx context.Context, cr ChangeRequest, audit AuditEntry) error {
	payloadRaw, err := json.Marshal(cr.Records)
	if err != nil {
		return err
	}
	return pgtenant.WithPgxTenantTx(ctx, p.pool, cr.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `
			INSERT INTO mdm_change_requests (
				tenant_id, id, dataset_code, action, payload_json, status,
				maker_id, note_maker, checker_id, note_checker, created_at, submitted_at, decided_at
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5::jsonb, $6, $7, $8, NULLIF($9,''), $10, $11, $12, $13)
			ON CONFLICT (tenant_id, id) DO UPDATE SET
				status = EXCLUDED.status,
				checker_id = EXCLUDED.checker_id,
				note_checker = EXCLUDED.note_checker,
				submitted_at = EXCLUDED.submitted_at,
				decided_at = EXCLUDED.decided_at,
				row_version = mdm_change_requests.row_version + 1`,
			cr.TenantID, cr.ID, cr.DatasetCode, cr.Action, string(payloadRaw), cr.Status,
			cr.MakerID, cr.NoteMaker, cr.CheckerID, cr.NoteChecker, cr.CreatedAt, cr.SubmittedAt, cr.DecidedAt,
		); err != nil {
			return err
		}

		if cr.Status == "APPROVED" || cr.Status == "AUTO_APPROVED" {
			for _, rec := range cr.Records {
				recRaw, mErr := json.Marshal(rec)
				if mErr != nil {
					return mErr
				}
				if _, err := tx.Exec(ctx, `
					INSERT INTO mdm_live_records (tenant_id, id, dataset_code, record_json, source_change_request_id)
					VALUES ($1::uuid, $2::uuid, $3, $4::jsonb, $5::uuid)`,
					cr.TenantID, newID(), cr.DatasetCode, string(recRaw), cr.ID,
				); err != nil {
					return err
				}
			}
		}

		_, err := tx.Exec(ctx, `
			INSERT INTO mdm_audit_log (
				tenant_id, id, dataset_code, change_request_id, action,
				maker_id, checker_id, note_maker, note_checker, occurred_at
			) VALUES ($1::uuid, $2::uuid, $3, $4::uuid, $5, $6, $7, $8, $9, $10)`,
			audit.TenantID, audit.ID, audit.DatasetCode, audit.ChangeRequestID, audit.Action,
			audit.MakerID, audit.CheckerID, audit.NoteMaker, audit.NoteChecker, audit.OccurredAt,
		)
		return err
	})
}

func (p *PGStore) AppendAudit(ctx context.Context, audit AuditEntry) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, audit.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO mdm_audit_log (
				tenant_id, id, dataset_code, change_request_id, action,
				maker_id, checker_id, note_maker, note_checker, occurred_at
			) VALUES ($1::uuid, $2::uuid, $3, NULLIF($4,'')::uuid, $5, $6, $7, $8, $9, $10)`,
			audit.TenantID, audit.ID, audit.DatasetCode, audit.ChangeRequestID, audit.Action,
			audit.MakerID, audit.CheckerID, audit.NoteMaker, audit.NoteChecker, audit.OccurredAt,
		)
		return err
	})
}
