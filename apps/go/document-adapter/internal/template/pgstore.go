package template

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"time"

	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Persistence persists Document Template state and operational usage rollups to document_db.
type Persistence interface {
	SaveTemplateAndVersion(ctx context.Context, tpl Template, ver TemplateVersion) error
	SaveRelease(ctx context.Context, tpl Template, rel ReleaseRecord) error
	RecordUsageRollup(ctx context.Context, tenantID, provider, caller, op string, bytesCount, latencyMs int64, isErr bool, at time.Time) error
	LoadAll(ctx context.Context) ([]Template, []TemplateVersion, []ReleaseRecord, error)
}

type PGStore struct {
	pool *pgxpool.Pool
}

func NewPGStore(pool *pgxpool.Pool) *PGStore {
	return &PGStore{pool: pool}
}

func (p *PGStore) SaveTemplateAndVersion(ctx context.Context, tpl Template, ver TemplateVersion) error {
	checksumBytes, err := hex.DecodeString(ver.SHA256Checksum)
	if err != nil {
		return err
	}
	schemaBytes, err := json.Marshal(ver.DataSchema)
	if err != nil {
		return err
	}
	return pgtenant.WithPgxTenantTx(ctx, p.pool, tpl.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `
			INSERT INTO doc_templates (
				tenant_id, id, code, name, template_type, category, description,
				latest_version_num, row_version, created_by, created_at, updated_by, updated_at
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
			ON CONFLICT (tenant_id, id) DO UPDATE SET
				name = EXCLUDED.name,
				description = EXCLUDED.description,
				latest_version_num = EXCLUDED.latest_version_num,
				row_version = EXCLUDED.row_version,
				updated_by = EXCLUDED.updated_by,
				updated_at = EXCLUDED.updated_at`,
			tpl.TenantID, tpl.ID, tpl.Code, tpl.Name, string(tpl.TemplateType), tpl.Category, tpl.Description,
			tpl.LatestVersionNum, tpl.RowVersion, tpl.CreatedBy, tpl.CreatedAt, tpl.UpdatedBy, tpl.UpdatedAt,
		); err != nil {
			return err
		}

		_, err := tx.Exec(ctx, `
			INSERT INTO doc_template_versions (
				tenant_id, id, template_id, version_num, engine_version, file_name,
				file_size_bytes, sha256_checksum, content_bytes, placeholders, data_schema,
				change_note, created_by, created_at
			) VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, $9, $10, $11::jsonb, $12, $13, $14)`,
			ver.TenantID, ver.ID, ver.TemplateID, ver.VersionNum, ver.EngineVersion, ver.FileName,
			ver.FileSizeBytes, checksumBytes, ver.Content, ver.Placeholders, string(schemaBytes),
			ver.ChangeNote, ver.CreatedBy, ver.CreatedAt,
		)
		return err
	})
}

func (p *PGStore) SaveRelease(ctx context.Context, tpl Template, rel ReleaseRecord) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, tpl.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		if _, err := tx.Exec(ctx, `
			UPDATE doc_templates
			SET published_version_id = $1::uuid, row_version = $2, updated_by = $3, updated_at = $4
			WHERE tenant_id = $5::uuid AND id = $6::uuid AND NOT is_deleted`,
			tpl.PublishedVersionID, tpl.RowVersion, tpl.UpdatedBy, tpl.UpdatedAt, tpl.TenantID, tpl.ID,
		); err != nil {
			return err
		}
		_, err := tx.Exec(ctx, `
			INSERT INTO doc_template_releases (
				tenant_id, id, template_id, release_seq, version_id, action,
				previous_version_id, actor_id, reason, released_at
			) VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $6, NULLIF($7,'')::uuid, $8, $9, $10)`,
			rel.TenantID, rel.ID, rel.TemplateID, rel.ReleaseSeq, rel.VersionID, rel.Action,
			rel.PreviousVersionID, rel.ActorID, rel.Reason, rel.ReleasedAt,
		)
		return err
	})
}

func (p *PGStore) RecordUsageRollup(ctx context.Context, tenantID, provider, caller, op string, bytesCount, latencyMs int64, isErr bool, at time.Time) error {
	var errInc int64
	if isErr {
		errInc = 1
	}
	bucket := at.UTC().Truncate(time.Hour)
	return pgtenant.WithPgxTenantTx(ctx, p.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO document_usage_rollups (
				tenant_id, bucket_hour, storage_provider, caller_service, operation,
				request_count, total_bytes, total_latency_ms, error_count
			) VALUES ($1::uuid, $2, $3, $4, $5, 1, $6, $7, $8)
			ON CONFLICT (tenant_id, bucket_hour, storage_provider, caller_service, operation) DO UPDATE SET
				request_count = document_usage_rollups.request_count + 1,
				total_bytes = document_usage_rollups.total_bytes + EXCLUDED.total_bytes,
				total_latency_ms = document_usage_rollups.total_latency_ms + EXCLUDED.total_latency_ms,
				error_count = document_usage_rollups.error_count + EXCLUDED.error_count`,
			tenantID, bucket, provider, caller, op, bytesCount, latencyMs, errInc,
		)
		return err
	})
}

func (p *PGStore) LoadAll(ctx context.Context) ([]Template, []TemplateVersion, []ReleaseRecord, error) {
	var templates []Template
	tRows, err := p.pool.Query(ctx, `
		SELECT tenant_id::text, id::text, code, name, template_type, category, description,
		       COALESCE(published_version_id::text, ''), latest_version_num, row_version,
		       created_by, created_at, updated_by, updated_at, is_deleted
		FROM doc_templates WHERE NOT is_deleted`)
	if err != nil {
		return nil, nil, nil, err
	}
	for tRows.Next() {
		var t Template
		var tt string
		if err = tRows.Scan(&t.TenantID, &t.ID, &t.Code, &t.Name, &tt, &t.Category, &t.Description,
			&t.PublishedVersionID, &t.LatestVersionNum, &t.RowVersion, &t.CreatedBy, &t.CreatedAt, &t.UpdatedBy, &t.UpdatedAt, &t.IsDeleted); err != nil {
			tRows.Close()
			return nil, nil, nil, err
		}
		t.TemplateType = TemplateType(tt)
		templates = append(templates, t)
	}
	tRows.Close()

	var versions []TemplateVersion
	vRows, err := p.pool.Query(ctx, `
		SELECT tenant_id::text, id::text, template_id::text, version_num, engine_version, file_name,
		       file_size_bytes, sha256_checksum, content_bytes, placeholders, data_schema, change_note, created_by, created_at
		FROM doc_template_versions ORDER BY version_num ASC`)
	if err != nil {
		return nil, nil, nil, err
	}
	for vRows.Next() {
		var v TemplateVersion
		var sum, schemaRaw []byte
		if err = vRows.Scan(&v.TenantID, &v.ID, &v.TemplateID, &v.VersionNum, &v.EngineVersion, &v.FileName,
			&v.FileSizeBytes, &sum, &v.Content, &v.Placeholders, &schemaRaw, &v.ChangeNote, &v.CreatedBy, &v.CreatedAt); err != nil {
			vRows.Close()
			return nil, nil, nil, err
		}
		v.SHA256Checksum = hex.EncodeToString(sum)
		_ = json.Unmarshal(schemaRaw, &v.DataSchema)
		versions = append(versions, v)
	}
	vRows.Close()

	var releases []ReleaseRecord
	rRows, err := p.pool.Query(ctx, `
		SELECT tenant_id::text, id::text, template_id::text, release_seq, version_id::text, action,
		       COALESCE(previous_version_id::text, ''), actor_id, reason, released_at
		FROM doc_template_releases ORDER BY release_seq ASC`)
	if err != nil {
		return nil, nil, nil, err
	}
	for rRows.Next() {
		var r ReleaseRecord
		if err = rRows.Scan(&r.TenantID, &r.ID, &r.TemplateID, &r.ReleaseSeq, &r.VersionID, &r.Action,
			&r.PreviousVersionID, &r.ActorID, &r.Reason, &r.ReleasedAt); err != nil {
			rRows.Close()
			return nil, nil, nil, err
		}
		releases = append(releases, r)
	}
	rRows.Close()
	return templates, versions, releases, nil
}
