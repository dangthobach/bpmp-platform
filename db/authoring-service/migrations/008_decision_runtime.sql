BEGIN;

-- Slice 4 (Hardened): Pure-Go Decision Runtime consolidated into authoring-service (authoring_db).
-- Strict UUID PKs/FKs referencing existing decision_models & decision_model_versions,
-- bounded types, and append-only evaluation audit.

CREATE TABLE IF NOT EXISTS decision_releases (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    decision_model_id UUID NOT NULL,
    release_seq BIGINT NOT NULL CHECK (release_seq > 0),
    version_id UUID NOT NULL,
    action VARCHAR(16) NOT NULL CHECK (action IN ('PUBLISH', 'ROLLBACK')),
    previous_version_id UUID,
    actor_id VARCHAR(128) NOT NULL,
    reason VARCHAR(500) NOT NULL DEFAULT '',
    released_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, decision_model_id, release_seq),
    CHECK (previous_version_id IS DISTINCT FROM version_id),
    CHECK (action <> 'ROLLBACK' OR previous_version_id IS NOT NULL),
    FOREIGN KEY (tenant_id, decision_model_id)
        REFERENCES decision_models (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, version_id)
        REFERENCES decision_model_versions (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, previous_version_id)
        REFERENCES decision_model_versions (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS decision_chains (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    chain_key VARCHAR(100) NOT NULL,
    name VARCHAR(200) NOT NULL,
    step_model_keys VARCHAR(100)[] NOT NULL CHECK (cardinality(step_model_keys) BETWEEN 1 AND 16),
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_by VARCHAR(128) NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    is_deleted BOOLEAN NOT NULL DEFAULT FALSE,
    deleted_at TIMESTAMPTZ,
    deleted_by VARCHAR(128),
    delete_reason VARCHAR(500),
    PRIMARY KEY (tenant_id, id),
    CHECK ((is_deleted AND deleted_at IS NOT NULL AND deleted_by IS NOT NULL AND delete_reason IS NOT NULL)
        OR (NOT is_deleted AND deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS uidx_decision_chains_key
    ON decision_chains (tenant_id, chain_key)
    WHERE NOT is_deleted;

CREATE TABLE IF NOT EXISTS decision_eval_audit (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    model_key VARCHAR(100) NOT NULL,
    version_num BIGINT NOT NULL CHECK (version_num > 0),
    content_hash BYTEA NOT NULL CHECK (octet_length(content_hash) = 32),
    input_digest BYTEA NOT NULL CHECK (octet_length(input_digest) = 32),
    output_json JSONB NOT NULL,
    execution_time_ms INTEGER NOT NULL CHECK (execution_time_ms >= 0),
    correlation_id VARCHAR(128) NOT NULL DEFAULT '',
    evaluated_by VARCHAR(128) NOT NULL,
    evaluated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id)
);

CREATE INDEX IF NOT EXISTS idx_decision_eval_audit_model_time
    ON decision_eval_audit (tenant_id, model_key, evaluated_at DESC, id DESC);

CREATE OR REPLACE FUNCTION reject_decision_eval_audit_mutation() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'decision_eval_audit is append-only';
END;
$$;

DROP TRIGGER IF EXISTS decision_eval_audit_immutable ON decision_eval_audit;
CREATE TRIGGER decision_eval_audit_immutable
BEFORE UPDATE OR DELETE ON decision_eval_audit
FOR EACH ROW EXECUTE FUNCTION reject_decision_eval_audit_mutation();

COMMIT;
