BEGIN;

-- Slice 3 (Hardened): SFTP protocol, Client Endpoint ACL, Operational KPI Rollups,
-- and Read-Only External Data Transform Gateway (Dynamic Query + Stored Procedure API)
-- consolidated into integration-hub (integration_db).
-- Strict UUID identity (tenant_id UUID, id UUID), bounded types, and tenant-scoped composite FKs.

ALTER TABLE integration_endpoints
    DROP CONSTRAINT IF EXISTS integration_endpoints_system_type_check,
    ADD CONSTRAINT integration_endpoints_system_type_check
        CHECK (system_type IN ('T24_ESB', 'AML', 'RPA', 'IDP_OCR', 'WEBHOOK', 'SFTP')),
    ADD COLUMN IF NOT EXISTS protocol_config JSONB NOT NULL DEFAULT '{}'::jsonb;

CREATE TABLE IF NOT EXISTS integration_client_acls (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    client_principal VARCHAR(128) NOT NULL,
    endpoint_ref_id VARCHAR(128) NOT NULL,
    allowed_paths VARCHAR(255)[] NOT NULL DEFAULT '{}',
    is_allowed BOOLEAN NOT NULL DEFAULT TRUE,
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, client_principal, endpoint_ref_id)
);

CREATE TABLE IF NOT EXISTS integration_metric_rollups (
    tenant_id UUID NOT NULL,
    bucket_minute TIMESTAMPTZ NOT NULL,
    endpoint_ref_id VARCHAR(128) NOT NULL,
    total_requests BIGINT NOT NULL DEFAULT 0 CHECK (total_requests >= 0),
    failed_requests BIGINT NOT NULL DEFAULT 0 CHECK (failed_requests >= 0 AND failed_requests <= total_requests),
    total_latency_ms BIGINT NOT NULL DEFAULT 0 CHECK (total_latency_ms >= 0),
    PRIMARY KEY (tenant_id, bucket_minute, endpoint_ref_id)
);

CREATE TABLE IF NOT EXISTS dt_datasources (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    source_key VARCHAR(64) NOT NULL,
    db_vendor VARCHAR(16) NOT NULL CHECK (db_vendor IN ('POSTGRESQL', 'SQLSERVER', 'ORACLE', 'MYSQL')),
    dsn_template VARCHAR(500) NOT NULL,
    secret_ref VARCHAR(255) NOT NULL,
    max_pool_size SMALLINT NOT NULL DEFAULT 20 CHECK (max_pool_size BETWEEN 2 AND 500),
    max_concurrent_sp SMALLINT NOT NULL DEFAULT 10 CHECK (max_concurrent_sp >= 1 AND max_concurrent_sp < max_pool_size),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, source_key)
);

CREATE TABLE IF NOT EXISTS dt_entities (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    alias VARCHAR(100) NOT NULL,
    datasource_id UUID NOT NULL,
    schema_name VARCHAR(64) NOT NULL DEFAULT '',
    table_name VARCHAR(128) NOT NULL,
    cache_ttl_seconds INTEGER NOT NULL DEFAULT 0 CHECK (cache_ttl_seconds BETWEEN 0 AND 86400),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, alias),
    CHECK (alias ~ '^[a-zA-Z_][a-zA-Z0-9_]*$' AND length(trim(table_name)) > 0),
    FOREIGN KEY (tenant_id, datasource_id)
        REFERENCES dt_datasources (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS dt_client_entity_permissions (
    tenant_id UUID NOT NULL,
    client_id VARCHAR(128) NOT NULL,
    entity_id UUID NOT NULL,
    restricted_fields VARCHAR(128)[] NOT NULL DEFAULT '{}',
    can_join BOOLEAN NOT NULL DEFAULT FALSE,
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, client_id, entity_id),
    FOREIGN KEY (tenant_id, entity_id)
        REFERENCES dt_entities (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS dt_entity_join_rules (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    client_id VARCHAR(128) NOT NULL,
    from_entity_id UUID NOT NULL,
    to_entity_id UUID NOT NULL,
    join_type VARCHAR(8) NOT NULL CHECK (join_type IN ('INNER', 'LEFT', 'RIGHT')),
    is_allowed BOOLEAN NOT NULL DEFAULT TRUE,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, client_id, from_entity_id, to_entity_id, join_type),
    CHECK (from_entity_id <> to_entity_id),
    FOREIGN KEY (tenant_id, from_entity_id)
        REFERENCES dt_entities (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, to_entity_id)
        REFERENCES dt_entities (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS dt_stored_procedures (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    alias VARCHAR(100) NOT NULL,
    datasource_id UUID NOT NULL,
    schema_name VARCHAR(64) NOT NULL DEFAULT '',
    procedure_name VARCHAR(128) NOT NULL,
    routine_type VARCHAR(16) NOT NULL DEFAULT 'PROCEDURE' CHECK (routine_type IN ('PROCEDURE', 'FUNCTION')),
    params_definition JSONB NOT NULL DEFAULT '[]'::jsonb,
    timeout_seconds SMALLINT NOT NULL DEFAULT 30 CHECK (timeout_seconds BETWEEN 1 AND 300),
    max_rows INTEGER NOT NULL DEFAULT 1000 CHECK (max_rows BETWEEN 1 AND 10000),
    description VARCHAR(500) NOT NULL DEFAULT '',
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, alias),
    CHECK (alias ~ '^[A-Za-z0-9_.-]+$' AND procedure_name ~ '^[A-Za-z0-9_$#.]+$'),
    FOREIGN KEY (tenant_id, datasource_id)
        REFERENCES dt_datasources (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS dt_client_procedure_permissions (
    tenant_id UUID NOT NULL,
    client_id VARCHAR(128) NOT NULL,
    procedure_id UUID NOT NULL,
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, client_id, procedure_id),
    FOREIGN KEY (tenant_id, procedure_id)
        REFERENCES dt_stored_procedures (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS dt_query_audit_log (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    request_id VARCHAR(128) NOT NULL,
    client_id VARCHAR(128) NOT NULL,
    event_type VARCHAR(24) NOT NULL CHECK (event_type IN ('DYNAMIC_QUERY', 'PROCEDURE_CALL')),
    target_alias VARCHAR(100) NOT NULL,
    sanitized_params JSONB NOT NULL DEFAULT '{}'::jsonb,
    returned_rows INTEGER NOT NULL DEFAULT 0 CHECK (returned_rows >= 0),
    execution_time_ms INTEGER NOT NULL DEFAULT 0 CHECK (execution_time_ms >= 0),
    cache_hit BOOLEAN NOT NULL DEFAULT FALSE,
    status VARCHAR(16) NOT NULL CHECK (status IN ('SUCCESS', 'DENIED', 'FAILED', 'TIMEOUT')),
    error_code VARCHAR(64) NOT NULL DEFAULT '',
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id)
);

CREATE INDEX IF NOT EXISTS idx_dt_query_audit_tenant_time
    ON dt_query_audit_log (tenant_id, occurred_at DESC, id DESC);

CREATE OR REPLACE FUNCTION reject_dt_audit_mutation() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'dt_query_audit_log is append-only';
END;
$$;

DROP TRIGGER IF EXISTS dt_query_audit_log_immutable ON dt_query_audit_log;
CREATE TRIGGER dt_query_audit_log_immutable
BEFORE UPDATE OR DELETE ON dt_query_audit_log
FOR EACH ROW EXECUTE FUNCTION reject_dt_audit_mutation();

COMMIT;
