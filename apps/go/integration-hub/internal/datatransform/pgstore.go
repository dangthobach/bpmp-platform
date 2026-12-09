package datatransform

import (
	"context"
	"encoding/json"
	"fmt"

	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Persistence stores Data Transform registry metadata and immutable audit logs in integration_db.
type Persistence interface {
	SaveDatasource(ctx context.Context, ds DatasourceConfig, actorID string) error
	SaveEntity(ctx context.Context, ent EntityConfig, actorID string) error
	SaveEntityPermission(ctx context.Context, perm EntityPermission, entityID, actorID string) error
	SaveJoinRule(ctx context.Context, r JoinRule, fromID, toID string) error
	SaveProcedure(ctx context.Context, sp StoredProcedureConfig, actorID string) error
	SaveProcedurePermission(ctx context.Context, tenantID, clientID, procID, actorID string) error
	AppendAudit(ctx context.Context, rec AuditRecord) error
}

type PGStore struct {
	pool *pgxpool.Pool
}

func NewPGStore(pool *pgxpool.Pool) *PGStore {
	return &PGStore{pool: pool}
}

func (p *PGStore) SaveDatasource(ctx context.Context, ds DatasourceConfig, actorID string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, ds.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_datasources (
				tenant_id, id, source_key, db_vendor, dsn_template, secret_ref,
				max_pool_size, max_concurrent_sp, is_active, created_by, updated_by
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, $9, $10, $10)
			ON CONFLICT (tenant_id, source_key) DO UPDATE SET
				db_vendor = EXCLUDED.db_vendor,
				dsn_template = EXCLUDED.dsn_template,
				secret_ref = EXCLUDED.secret_ref,
				max_pool_size = EXCLUDED.max_pool_size,
				max_concurrent_sp = EXCLUDED.max_concurrent_sp,
				is_active = EXCLUDED.is_active,
				updated_by = EXCLUDED.updated_by,
				updated_at = NOW(),
				row_version = dt_datasources.row_version + 1`,
			ds.TenantID, ds.ID, ds.SourceKey, ds.DBVendor, ds.DSNTemplate, ds.SecretRef,
			ds.MaxPoolSize, ds.MaxConcurrentSP, ds.IsActive, actorID,
		)
		return err
	})
}

func (p *PGStore) SaveEntity(ctx context.Context, e EntityConfig, actorID string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, e.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_entities (
				tenant_id, id, alias, datasource_id, schema_name, table_name,
				cache_ttl_seconds, is_active, created_by, updated_by
			) VALUES ($1::uuid, $2::uuid, $3, $4::uuid, $5, $6, $7, $8, $9, $9)
			ON CONFLICT (tenant_id, alias) DO UPDATE SET
				datasource_id = EXCLUDED.datasource_id,
				schema_name = EXCLUDED.schema_name,
				table_name = EXCLUDED.table_name,
				cache_ttl_seconds = EXCLUDED.cache_ttl_seconds,
				is_active = EXCLUDED.is_active,
				updated_by = EXCLUDED.updated_by,
				updated_at = NOW(),
				row_version = dt_entities.row_version + 1`,
			e.TenantID, e.ID, e.Alias, e.DatasourceID, e.SchemaName, e.TableName,
			e.CacheTTLSeconds, e.IsActive, actorID,
		)
		return err
	})
}

func (p *PGStore) SaveEntityPermission(ctx context.Context, perm EntityPermission, entityID, actorID string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, perm.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_client_entity_permissions (
				tenant_id, client_id, entity_id, restricted_fields, can_join, created_by
			) VALUES ($1::uuid, $2, $3::uuid, $4, $5, $6)
			ON CONFLICT (tenant_id, client_id, entity_id) DO UPDATE SET
				restricted_fields = EXCLUDED.restricted_fields,
				can_join = EXCLUDED.can_join`,
			perm.TenantID, perm.ClientID, entityID, perm.RestrictedFields, perm.CanJoin, actorID,
		)
		return err
	})
}

func (p *PGStore) SaveJoinRule(ctx context.Context, r JoinRule, fromID, toID string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, r.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_entity_join_rules (
				tenant_id, id, client_id, from_entity_id, to_entity_id, join_type, is_allowed
			) VALUES ($1::uuid, $2::uuid, $3, $4::uuid, $5::uuid, $6, $7)
			ON CONFLICT (tenant_id, client_id, from_entity_id, to_entity_id, join_type) DO UPDATE SET
				is_allowed = EXCLUDED.is_allowed`,
			r.TenantID, newUUID(), r.ClientID, fromID, toID, r.JoinType, r.IsAllowed,
		)
		return err
	})
}

func (p *PGStore) SaveProcedure(ctx context.Context, sp StoredProcedureConfig, actorID string) error {
	paramsRaw, err := json.Marshal(sp.Params)
	if err != nil {
		return err
	}
	return pgtenant.WithPgxTenantTx(ctx, p.pool, sp.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_stored_procedures (
				tenant_id, id, alias, datasource_id, schema_name, procedure_name, routine_type,
				params_definition, timeout_seconds, max_rows, description, is_active, created_by, updated_by
			) VALUES ($1::uuid, $2::uuid, $3, $4::uuid, $5, $6, $7, $8::jsonb, $9, $10, $11, $12, $13, $13)
			ON CONFLICT (tenant_id, alias) DO UPDATE SET
				datasource_id = EXCLUDED.datasource_id,
				schema_name = EXCLUDED.schema_name,
				procedure_name = EXCLUDED.procedure_name,
				routine_type = EXCLUDED.routine_type,
				params_definition = EXCLUDED.params_definition,
				timeout_seconds = EXCLUDED.timeout_seconds,
				max_rows = EXCLUDED.max_rows,
				description = EXCLUDED.description,
				is_active = EXCLUDED.is_active,
				updated_by = EXCLUDED.updated_by,
				updated_at = NOW(),
				row_version = dt_stored_procedures.row_version + 1`,
			sp.TenantID, sp.ID, sp.Alias, sp.DatasourceID, sp.SchemaName, sp.ProcedureName, sp.RoutineType,
			string(paramsRaw), sp.TimeoutSeconds, sp.MaxRows, sp.Description, sp.IsActive, actorID,
		)
		return err
	})
}

func (p *PGStore) SaveProcedurePermission(ctx context.Context, tenantID, clientID, procID, actorID string) error {
	return pgtenant.WithPgxTenantTx(ctx, p.pool, tenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_client_procedure_permissions (tenant_id, client_id, procedure_id, created_by)
			VALUES ($1::uuid, $2, $3::uuid, $4)
			ON CONFLICT (tenant_id, client_id, procedure_id) DO NOTHING`,
			tenantID, clientID, procID, actorID,
		)
		return err
	})
}

func (p *PGStore) AppendAudit(ctx context.Context, rec AuditRecord) error {
	paramsRaw, _ := json.Marshal(rec.SanitizedParams)
	return pgtenant.WithPgxTenantTx(ctx, p.pool, rec.TenantID, func(ctx context.Context, tx pgx.Tx) error {
		_, err := tx.Exec(ctx, `
			INSERT INTO dt_query_audit_log (
				tenant_id, id, request_id, client_id, event_type, target_alias,
				sanitized_params, returned_rows, execution_time_ms, cache_hit, status, error_code, occurred_at
			) VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7::jsonb, $8, $9, $10, $11, $12, $13)`,
			rec.TenantID, rec.ID, rec.RequestID, rec.ClientID, rec.EventType, rec.TargetAlias,
			string(paramsRaw), rec.ReturnedRows, rec.ExecutionTimeMs, rec.CacheHit, rec.Status, rec.ErrorCode, rec.OccurredAt,
		)
		return err
	})
}

// PGReadOnlyExecutor executes translated read-only SQL queries against an external PostgreSQL pool.
type PGReadOnlyExecutor struct {
	pools map[string]*pgxpool.Pool // datasourceID -> pool
}

func NewPGReadOnlyExecutor(pools map[string]*pgxpool.Pool) *PGReadOnlyExecutor {
	return &PGReadOnlyExecutor{pools: pools}
}

func (e *PGReadOnlyExecutor) ExecuteReadOnlySQL(ctx context.Context, ds DatasourceConfig, q TranslatedQuery) ([]map[string]any, error) {
	pool, ok := e.pools[ds.ID]
	if !ok || pool == nil {
		return nil, fmt.Errorf("no pool registered for datasource %s", ds.SourceKey)
	}
	tx, err := pool.BeginTx(ctx, pgx.TxOptions{AccessMode: pgx.ReadOnly})
	if err != nil {
		return nil, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	rows, err := tx.Query(ctx, q.SQL, q.Args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	descs := rows.FieldDescriptions()
	var results []map[string]any
	for rows.Next() {
		vals, valErr := rows.Values()
		if valErr != nil {
			return nil, valErr
		}
		rowMap := make(map[string]any, len(descs))
		for i, fd := range descs {
			rowMap[string(fd.Name)] = vals[i]
		}
		results = append(results, rowMap)
	}
	return results, rows.Err()
}

func (e *PGReadOnlyExecutor) ExecuteProcedure(_ context.Context, ds DatasourceConfig, _ StoredProcedureConfig, _ map[string]any) ([][]map[string]any, map[string]any, error) {
	return nil, nil, fmt.Errorf("stored procedure driver not connected for %s (%s)", ds.SourceKey, ds.DBVendor)
}
