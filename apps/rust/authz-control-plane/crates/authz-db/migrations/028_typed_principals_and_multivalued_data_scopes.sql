-- Migration 028 (Findings 3f & 3a):
--  1. (3f) Replace untyped polymorphic principal_id integrity gap on role_assignments with
--     explicit nullable user_id / group_id columns, XOR CHECK constraint, and two composite FKs:
--       (tenant_id, user_id)  -> user_account(tenant_id, id)
--       (tenant_id, group_id) -> principal_groups(tenant_id, id)
--  2. (3a) Add multi-valued per-permission data scopes table `role_assignment_data_scopes`
--     modeling (permission_code, scope_type, scope_ref_id) with UNION semantics across all
--     5 canonical scopes (SELF, ORG_UNIT, ORG_SUBTREE, CUSTOM_SET, TENANT_ALL) + FORCE RLS.

-- ─── 1. Composite unique key on user_account for cross-tenant-safe FK ────────
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'uq_user_account_tenant_id_id') THEN
        ALTER TABLE user_account ADD CONSTRAINT uq_user_account_tenant_id_id UNIQUE (tenant_id, id);
    END IF;
END $$;

-- ─── 2. Tenant-scoped principal_groups directory for typed group FK ──────────
CREATE TABLE IF NOT EXISTS principal_groups (
    tenant_id   UUID         NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    id          UUID         NOT NULL DEFAULT gen_random_uuid(),
    code        VARCHAR(100) NOT NULL,
    name        VARCHAR(200) NOT NULL,
    created_at  TIMESTAMPTZ  NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ  NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, code)
);

ALTER TABLE principal_groups ENABLE ROW LEVEL SECURITY;
ALTER TABLE principal_groups FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_principal_groups ON principal_groups;
CREATE POLICY p_tenant_isolation_principal_groups ON principal_groups
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);

-- ─── 3. Typed principal columns + XOR CHECK + 2 composite FKs on role_assignments ─
ALTER TABLE role_assignments
    ADD COLUMN IF NOT EXISTS user_id  UUID NULL,
    ADD COLUMN IF NOT EXISTS group_id UUID NULL;

-- Backfill existing rows before enforcing XOR CHECK
UPDATE role_assignments
   SET user_id  = CASE WHEN principal_type = 'USER'  THEN principal_id ELSE NULL END,
       group_id = CASE WHEN principal_type = 'GROUP' THEN principal_id ELSE NULL END
 WHERE user_id IS NULL AND group_id IS NULL;

-- Ensure any existing group principal_ids exist in principal_groups before adding FK
INSERT INTO principal_groups (tenant_id, id, code, name)
SELECT DISTINCT ra.tenant_id, ra.group_id, 'grp-' || left(ra.group_id::text, 8), 'Migrated Group'
  FROM role_assignments ra
 WHERE ra.group_id IS NOT NULL
ON CONFLICT (tenant_id, id) DO NOTHING;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_ra_typed_principal_xor') THEN
        ALTER TABLE role_assignments
            ADD CONSTRAINT chk_ra_typed_principal_xor CHECK (
                ((user_id IS NOT NULL) <> (group_id IS NOT NULL))
                AND (
                    (principal_type = 'USER'  AND user_id IS NOT NULL  AND group_id IS NULL)
                    OR
                    (principal_type = 'GROUP' AND group_id IS NOT NULL AND user_id IS NULL)
                )
            );
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_ra_user_tenant') THEN
        ALTER TABLE role_assignments
            ADD CONSTRAINT fk_ra_user_tenant FOREIGN KEY (tenant_id, user_id)
                REFERENCES user_account (tenant_id, id) ON DELETE CASCADE;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'fk_ra_group_tenant') THEN
        ALTER TABLE role_assignments
            ADD CONSTRAINT fk_ra_group_tenant FOREIGN KEY (tenant_id, group_id)
                REFERENCES principal_groups (tenant_id, id) ON DELETE CASCADE;
    END IF;
END $$;

CREATE INDEX IF NOT EXISTS idx_ra_tenant_user
    ON role_assignments (tenant_id, user_id, expires_at)
    WHERE user_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_ra_tenant_group
    ON role_assignments (tenant_id, group_id, expires_at)
    WHERE group_id IS NOT NULL;

-- ─── 4. Multi-valued per-permission data scopes (3a) ─────────────────────────
CREATE TABLE IF NOT EXISTS role_assignment_data_scopes (
    tenant_id       UUID         NOT NULL,
    scope_grant_id  UUID         NOT NULL DEFAULT gen_random_uuid(),
    assignment_id   UUID         NOT NULL,
    -- Canonical permission URN or action key, e.g. 'ods:invoice:read', 'ods:invoice:approve'
    permission_code VARCHAR(160) NOT NULL,
    scope_type      VARCHAR(24)  NOT NULL CHECK (
        scope_type IN ('SELF', 'ORG_UNIT', 'ORG_SUBTREE', 'CUSTOM_SET', 'TENANT_ALL')
    ),
    -- Required for ORG_UNIT, ORG_SUBTREE, CUSTOM_SET; NULL for SELF / TENANT_ALL
    scope_ref_id    UUID         NULL,
    created_at      TIMESTAMPTZ  NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, scope_grant_id),
    CONSTRAINT fk_rads_assignment FOREIGN KEY (tenant_id, assignment_id)
        REFERENCES role_assignments (tenant_id, assignment_id) ON DELETE CASCADE,
    CONSTRAINT chk_rads_scope_ref CHECK (
        (scope_type IN ('SELF', 'TENANT_ALL') AND scope_ref_id IS NULL)
        OR
        (scope_type IN ('ORG_UNIT', 'ORG_SUBTREE', 'CUSTOM_SET') AND scope_ref_id IS NOT NULL)
    )
);

-- Uniqueness covering nullable scope_ref_id without STABLE predicates
CREATE UNIQUE INDEX IF NOT EXISTS uq_rads_assignment_perm_scope
    ON role_assignment_data_scopes (
        tenant_id,
        assignment_id,
        permission_code,
        scope_type,
        COALESCE(scope_ref_id, '00000000-0000-0000-0000-000000000000'::uuid)
    );

CREATE INDEX IF NOT EXISTS idx_rads_tenant_perm
    ON role_assignment_data_scopes (tenant_id, permission_code, scope_type);

ALTER TABLE role_assignment_data_scopes ENABLE ROW LEVEL SECURITY;
ALTER TABLE role_assignment_data_scopes FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS p_tenant_isolation_rads ON role_assignment_data_scopes;
CREATE POLICY p_tenant_isolation_rads ON role_assignment_data_scopes
    AS PERMISSIVE FOR ALL
    USING (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid);
