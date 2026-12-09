-- Phase 2 (WP2.1/WP2.2 / Authorization.md §3.3 & §4):
--  1. Distinguish System Role Templates vs Tenant Custom Roles + Tenant Permission Boundaries.
--  2. Add canonical role_assignments table with Composite PK/FK (tenant_id, role_id) + 5 Data Scopes + FORCE RLS.

-- Global System Role Templates (platform-scoped, no tenant_id) separated cleanly from tenant-scoped roles
CREATE TABLE IF NOT EXISTS system_role_templates (
    template_id    UUID PRIMARY KEY,
    template_code  VARCHAR(64) NOT NULL UNIQUE,
    display_name   VARCHAR(128) NOT NULL,
    permissions    TEXT[] NOT NULL DEFAULT '{}',
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

ALTER TABLE role
    ADD COLUMN IF NOT EXISTS role_kind VARCHAR(24) NOT NULL DEFAULT 'TENANT_CUSTOM'
        CHECK (role_kind IN ('SYSTEM_TEMPLATE', 'TENANT_CUSTOM')),
    ADD COLUMN IF NOT EXISTS template_id UUID NULL REFERENCES system_role_templates(template_id) ON DELETE RESTRICT;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'uq_role_tenant_id_id') THEN
        ALTER TABLE role ADD CONSTRAINT uq_role_tenant_id_id UNIQUE (tenant_id, id);
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS tenant_permission_boundaries (
    tenant_id           UUID NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    boundary_id         UUID NOT NULL,
    plan_code           VARCHAR(64) NOT NULL,
    allowed_permissions TEXT[] NOT NULL DEFAULT '{}',
    denied_permissions  TEXT[] NOT NULL DEFAULT '{}',
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, boundary_id)
);

ALTER TABLE tenant_permission_boundaries ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant_permission_boundaries FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_tpb ON tenant_permission_boundaries;
CREATE POLICY p_tenant_isolation_tpb ON tenant_permission_boundaries
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);

CREATE TABLE IF NOT EXISTS role_assignments (
    tenant_id      UUID NOT NULL,
    assignment_id  UUID NOT NULL,
    principal_type VARCHAR(16) NOT NULL CHECK (principal_type IN ('USER', 'GROUP')),
    principal_id   UUID NOT NULL,
    role_id        UUID NOT NULL,
    data_scope     VARCHAR(24) NOT NULL CHECK (data_scope IN ('SELF', 'ORG_UNIT', 'ORG_SUBTREE', 'CUSTOM_SET', 'TENANT_ALL')),
    scope_ref_id   UUID NULL,
    expires_at     TIMESTAMPTZ NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, assignment_id),
    -- Composite FK strictly prevents cross-tenant role assignment at the database layer
    CONSTRAINT fk_ra_role FOREIGN KEY (tenant_id, role_id)
        REFERENCES role (tenant_id, id) ON DELETE RESTRICT
);

-- NOTE: PostgreSQL forbids STABLE functions like now() in partial index predicates.
-- Include expires_at directly in the index columns so range/null checks use the index cleanly.
CREATE INDEX IF NOT EXISTS idx_ra_tenant_principal
    ON role_assignments (tenant_id, principal_type, principal_id, expires_at);

ALTER TABLE role_assignments ENABLE ROW LEVEL SECURITY;
ALTER TABLE role_assignments FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_ra ON role_assignments;
CREATE POLICY p_tenant_isolation_ra ON role_assignments
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);
