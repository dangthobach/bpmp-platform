package decision

import (
	"context"
	"encoding/hex"
	"encoding/json"

	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Persistence stores Decision Runtime releases, chains, and append-only eval audits in authoring_db.
type Persistence interface {
	SaveRelease(ctx context.Context, tenantID, releaseID, modelID string, seq int64, versionID, action, prevVersionID, actorID, reason string) error
	SaveChain(ctx context.Context, tenantID, id, chainKey, name string, steps []string, actorID string) error
	AppendEvalAudit(ctx context.Context, audit EvalAudit) error
}

type PGStore struct {
	pool *pgxpool.Pool
}

func NewPGStore(pool *pgxpool.Pool) *PGStore {
	return &PGStore{pool: pool}
}

func (p *PGStore) SaveRelease(ctx context.Context, tenantID, releaseID, modelID string, seq int64, versionID, action, prevVersionID, actorID, reason string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO decision_releases (
				tenant_id, id, decision_model_id, release_seq, version_id, action,
				previous_version_id, actor_id, reason
			) VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $6, NULLIF($7,'')::uuid, $8, $9)`,
			tenantID, releaseID, modelID, seq, versionID, action, prevVersionID, actorID, reason,
		)
		return err
	})
}

func (p *PGStore) SaveChain(ctx context.Context, tenantID, id, chainKey, name string, steps []string, actorID string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO decision_chains (
				tenant_id, id, chain_key, name, step_model_keys, created_by, updated_by
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $6)
			ON CONFLICT (tenant_id, id) DO UPDATE SET
				name = EXCLUDED.name,
				step_model_keys = EXCLUDED.step_model_keys,
				updated_by = EXCLUDED.updated_by,
				updated_at = NOW(),
				row_version = decision_chains.row_version + 1`,
			tenantID, id, chainKey, name, steps, actorID,
		)
		return err
	})
}

func (p *PGStore) AppendEvalAudit(ctx context.Context, audit EvalAudit) error {
	contentHash, err := hex.DecodeString(audit.ContentHash)
	if err != nil {
		return err
	}
	inputDigest, err := hex.DecodeString(audit.InputDigest)
	if err != nil {
		return err
	}
	outRaw, err := json.Marshal(audit.Output)
	if err != nil {
		return err
	}
	return pgtenant.WithPgxTenantTx(ctx, p.pool, audit.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO decision_eval_audit (
				tenant_id, id, model_key, version_num, content_hash, input_digest,
				output_json, execution_time_ms, correlation_id, evaluated_by, evaluated_at
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7::jsonb, $8, $9, $10, $11)`,
			audit.TenantID, audit.ID, audit.ModelKey, audit.VersionNum, contentHash, inputDigest,
			string(outRaw), audit.ExecutionTimeMs, audit.CorrelationID, audit.EvaluatedBy, audit.EvaluatedAt,
		)
		return err
	})
}
