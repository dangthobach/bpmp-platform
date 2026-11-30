BEGIN;

-- Slice 2 (Hardened): Multi-source storage (CSP/ECM/S3), operational analytics rollups,
-- and pure-Go Document Template module consolidated into document-adapter (document_db).
-- Strict UUID identity (tenant_id UUID, id UUID), 32-byte BYTEA SHA-256,
-- bounded VARCHAR/INT types, and composite tenant-scoped foreign keys.

ALTER TABLE document_upload_sessions
    ADD COLUMN IF NOT EXISTS storage_provider VARCHAR(16) NOT NULL DEFAULT 'CSP'
        CHECK (storage_provider IN ('CSP', 'ECM', 'S3')),
    ADD COLUMN IF NOT EXISTS chunk_count SMALLINT NOT NULL DEFAULT 1 CHECK (chunk_count BETWEEN 1 AND 10000);

ALTER TABLE documents
    ADD COLUMN IF NOT EXISTS storage_provider VARCHAR(16) NOT NULL DEFAULT 'CSP'
        CHECK (storage_provider IN ('CSP', 'ECM', 'S3'));

CREATE TABLE IF NOT EXISTS document_usage_rollups (
    tenant_id UUID NOT NULL,
    bucket_hour TIMESTAMPTZ NOT NULL,
    storage_provider VARCHAR(16) NOT NULL CHECK (storage_provider IN ('CSP', 'ECM', 'S3')),
    caller_service VARCHAR(64) NOT NULL,
    operation VARCHAR(16) NOT NULL CHECK (operation IN ('UPLOAD', 'DOWNLOAD', 'DELETE', 'GENERATE')),
    request_count BIGINT NOT NULL DEFAULT 0 CHECK (request_count >= 0),
    total_bytes BIGINT NOT NULL DEFAULT 0 CHECK (total_bytes >= 0),
    total_latency_ms BIGINT NOT NULL DEFAULT 0 CHECK (total_latency_ms >= 0),
    error_count BIGINT NOT NULL DEFAULT 0 CHECK (error_count >= 0 AND error_count <= request_count),
    PRIMARY KEY (tenant_id, bucket_hour, storage_provider, caller_service, operation)
);

CREATE TABLE IF NOT EXISTS doc_templates (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    code VARCHAR(100) NOT NULL,
    name VARCHAR(200) NOT NULL,
    template_type VARCHAR(16) NOT NULL CHECK (template_type IN ('DOCX', 'HTML_PDF')),
    category VARCHAR(64) NOT NULL,
    description VARCHAR(1000) NOT NULL DEFAULT '',
    published_version_id UUID,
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
    CHECK (code ~ '^[A-Z0-9_]+$' AND length(trim(name)) > 0),
    CHECK ((is_deleted AND deleted_at IS NOT NULL AND deleted_by IS NOT NULL AND delete_reason IS NOT NULL)
        OR (NOT is_deleted AND deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS uidx_doc_templates_tenant_code
    ON doc_templates (tenant_id, code)
    WHERE NOT is_deleted;

CREATE TABLE IF NOT EXISTS doc_template_versions (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    template_id UUID NOT NULL,
    version_num INTEGER NOT NULL CHECK (version_num > 0),
    engine_version VARCHAR(32) NOT NULL CHECK (engine_version IN ('go-docx-v1', 'go-html-v1')),
    document_ref_id VARCHAR(128) NOT NULL DEFAULT '',
    file_name VARCHAR(255) NOT NULL,
    file_size_bytes BIGINT NOT NULL CHECK (file_size_bytes > 0 AND file_size_bytes <= 52428800),
    sha256_checksum BYTEA NOT NULL CHECK (octet_length(sha256_checksum) = 32),
    content_bytes BYTEA NOT NULL CHECK (octet_length(content_bytes) > 0 AND octet_length(content_bytes) <= 52428800),
    placeholders TEXT[] NOT NULL DEFAULT '{}',
    data_schema JSONB NOT NULL DEFAULT '{}'::jsonb,
    change_note VARCHAR(500) NOT NULL DEFAULT '',
    created_by VARCHAR(128) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, template_id, version_num),
    FOREIGN KEY (tenant_id, template_id)
        REFERENCES doc_templates (tenant_id, id) ON DELETE RESTRICT
);

ALTER TABLE doc_templates
    DROP CONSTRAINT IF EXISTS fk_doc_templates_published_version,
    ADD CONSTRAINT fk_doc_templates_published_version
        FOREIGN KEY (tenant_id, published_version_id)
        REFERENCES doc_template_versions (tenant_id, id)
        ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED;

CREATE OR REPLACE FUNCTION reject_doc_template_version_mutation() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'doc_template_versions are immutable';
END;
$$;

DROP TRIGGER IF EXISTS doc_template_versions_immutable ON doc_template_versions;
CREATE TRIGGER doc_template_versions_immutable
BEFORE UPDATE OR DELETE ON doc_template_versions
FOR EACH ROW EXECUTE FUNCTION reject_doc_template_version_mutation();

CREATE TABLE IF NOT EXISTS doc_template_releases (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    template_id UUID NOT NULL,
    release_seq BIGINT NOT NULL CHECK (release_seq > 0),
    version_id UUID NOT NULL,
    action VARCHAR(16) NOT NULL CHECK (action IN ('PUBLISH', 'ROLLBACK')),
    previous_version_id UUID,
    actor_id VARCHAR(128) NOT NULL,
    reason VARCHAR(500) NOT NULL DEFAULT '',
    released_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, template_id, release_seq),
    CHECK (previous_version_id IS DISTINCT FROM version_id),
    CHECK (action <> 'ROLLBACK' OR previous_version_id IS NOT NULL),
    FOREIGN KEY (tenant_id, template_id)
        REFERENCES doc_templates (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, version_id)
        REFERENCES doc_template_versions (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, previous_version_id)
        REFERENCES doc_template_versions (tenant_id, id) ON DELETE RESTRICT
);

COMMIT;
