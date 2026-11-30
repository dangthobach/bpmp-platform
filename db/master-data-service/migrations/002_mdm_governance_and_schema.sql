BEGIN;

-- Slice 5 (Hardened): MDM Dynamic Schema, Maker-Checker Workflow, Approver Groups,
-- and Append-Only Audit consolidated into master-data-service (mdm_db).
-- Strict UUID identity (tenant_id UUID, id UUID), bounded column types,
-- composite tenant-scoped FKs, and state-machine invariants.

ALTER TABLE mdm_datasets
    ADD COLUMN IF NOT EXISTS maker_checker_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN IF NOT EXISTS active_model_version_id UUID;

CREATE TABLE IF NOT EXISTS mdm_data_models (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    model_key VARCHAR(100) NOT NULL,
    name VARCHAR(200) NOT NULL,
    description VARCHAR(1000) NOT NULL DEFAULT '',
    latest_version_num INTEGER NOT NULL DEFAULT 0 CHECK (latest_version_num >= 0),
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

CREATE UNIQUE INDEX IF NOT EXISTS uidx_mdm_data_models_key
    ON mdm_data_models (tenant_id, model_key)
    WHERE NOT is_deleted;

CREATE TABLE IF NOT EXISTS mdm_model_versions (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    model_id UUID NOT NULL,
    version_num INTEGER NOT NULL CHECK (version_num > 0),
    fields_schema JSONB NOT NULL,
    status VARCHAR(16) NOT NULL DEFAULT 'DRAFT' CHECK (status IN ('DRAFT', 'VALIDATED', 'PUBLISHED', 'DEPRECATED')),
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, model_id, version_num),
    FOREIGN KEY (tenant_id, model_id)
        REFERENCES mdm_data_models (tenant_id, id) ON DELETE RESTRICT
);

CREATE TABLE IF NOT EXISTS mdm_change_requests (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    dataset_code VARCHAR(100) NOT NULL,
    action VARCHAR(16) NOT NULL CHECK (action IN ('INSERT', 'UPDATE', 'DELETE', 'BULK_IMPORT')),
    payload_json JSONB NOT NULL,
    status VARCHAR(16) NOT NULL CHECK (status IN ('DRAFT', 'PENDING', 'APPROVED', 'REJECTED', 'AUTO_APPROVED')),
    maker_id VARCHAR(128) NOT NULL,
    note_maker VARCHAR(500) NOT NULL DEFAULT '',
    checker_id VARCHAR(128),
    note_checker VARCHAR(500) NOT NULL DEFAULT '',
    row_version BIGINT NOT NULL DEFAULT 1 CHECK (row_version > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    submitted_at TIMESTAMPTZ,
    decided_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, id),
    CHECK (checker_id IS NULL OR checker_id <> maker_id),
    CHECK (status <> 'PENDING' OR submitted_at IS NOT NULL),
    CHECK ((status IN ('APPROVED', 'REJECTED') AND checker_id IS NOT NULL AND decided_at IS NOT NULL)
        OR (status NOT IN ('APPROVED', 'REJECTED') AND checker_id IS NULL)),
    CHECK (status <> 'AUTO_APPROVED' OR decided_at IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS idx_mdm_cr_tenant_dataset_status
    ON mdm_change_requests (tenant_id, dataset_code, status, created_at DESC);

CREATE TABLE IF NOT EXISTS mdm_live_records (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    dataset_code VARCHAR(100) NOT NULL,
    record_json JSONB NOT NULL,
    source_change_request_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, source_change_request_id)
        REFERENCES mdm_change_requests (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_mdm_live_records_dataset
    ON mdm_live_records (tenant_id, dataset_code, created_at DESC);

CREATE TABLE IF NOT EXISTS mdm_approver_groups (
    tenant_id UUID NOT NULL,
    dataset_code VARCHAR(100) NOT NULL,
    group_code VARCHAR(128) NOT NULL,
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, dataset_code, group_code)
);

CREATE TABLE IF NOT EXISTS mdm_audit_log (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    dataset_code VARCHAR(100) NOT NULL,
    change_request_id UUID,
    record_key VARCHAR(128) NOT NULL DEFAULT '',
    action VARCHAR(32) NOT NULL,
    maker_id VARCHAR(128) NOT NULL,
    checker_id VARCHAR(128) NOT NULL DEFAULT '',
    note_maker VARCHAR(500) NOT NULL DEFAULT '',
    note_checker VARCHAR(500) NOT NULL DEFAULT '',
    snapshot_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, change_request_id)
        REFERENCES mdm_change_requests (tenant_id, id) ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS idx_mdm_audit_tenant_dataset_time
    ON mdm_audit_log (tenant_id, dataset_code, occurred_at DESC);

CREATE OR REPLACE FUNCTION reject_mdm_audit_mutation() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'mdm_audit_log is append-only';
END;
$$;

DROP TRIGGER IF EXISTS mdm_audit_log_immutable ON mdm_audit_log;
CREATE TRIGGER mdm_audit_log_immutable
BEFORE UPDATE OR DELETE ON mdm_audit_log
FOR EACH ROW EXECUTE FUNCTION reject_mdm_audit_mutation();

COMMIT;
