-- Migration 029 (P1.5):
-- Tenant-scoped Data Access Policies with JSON Policy AST, compiled Rego v1 artifacts,
-- DRAFT -> SHADOW -> ACTIVE -> ARCHIVED lifecycle, and fail-closed FORCE ROW LEVEL SECURITY.

CREATE TABLE IF NOT EXISTS data_access_policies (
    tenant_id                  UUID        NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    policy_id                  UUID        NOT NULL DEFAULT gen_random_uuid(),
    version                    INT         NOT NULL DEFAULT 1 CHECK (version >= 1),
    name                       TEXT        NOT NULL CHECK (length(trim(name)) > 0),
    effect                     VARCHAR(10) NOT NULL CHECK (effect IN ('ALLOW', 'DENY')),
    status                     VARCHAR(16) NOT NULL DEFAULT 'DRAFT'
                                   CHECK (status IN ('DRAFT', 'SHADOW', 'ACTIVE', 'ARCHIVED')),
    applies_to                 JSONB       NOT NULL,
    condition_ast              JSONB       NOT NULL,
    field_visibility_overrides JSONB       NOT NULL DEFAULT '{}'::jsonb,
    compiled_rego              TEXT        NOT NULL DEFAULT '',
    created_by                 UUID        NULL,
    published_by               UUID        NULL,
    published_at               TIMESTAMPTZ NULL,
    created_at                 TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at                 TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, policy_id)
);

CREATE INDEX IF NOT EXISTS idx_data_access_policies_tenant_status_updated
    ON data_access_policies (tenant_id, status, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_data_access_policies_applies_to_gin
    ON data_access_policies USING GIN (applies_to);

DROP TRIGGER IF EXISTS trg_data_access_policies_updated_at ON data_access_policies;
CREATE TRIGGER trg_data_access_policies_updated_at
    BEFORE UPDATE ON data_access_policies
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

ALTER TABLE data_access_policies ENABLE ROW LEVEL SECURITY;
ALTER TABLE data_access_policies FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS p_tenant_isolation_data_access_policies ON data_access_policies;
CREATE POLICY p_tenant_isolation_data_access_policies ON data_access_policies
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);
