-- Phase 1 (WP1.3 + WP1.4 Foundation):
--  1. Add authz_epoch to tenant + canonical tenant_memberships, tenant_entitlements, feature_flags tables.
--  2. Add tenant_id UUID to 10 tenant-scoped child tables in authz-db and backfill from parent rows.
--  3. Enforce ENABLE + FORCE ROW LEVEL SECURITY across all tenant-scoped tables in authz-db.

-- 1. Tenant epoch & canonical portal/BFF entitlement tables
ALTER TABLE tenant
    ADD COLUMN IF NOT EXISTS authz_epoch BIGINT NOT NULL DEFAULT 1;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'chk_tenant_code_canonical_len') THEN
        ALTER TABLE tenant
            ADD CONSTRAINT chk_tenant_code_canonical_len
            CHECK (code ~ '^[a-z0-9][a-z0-9_-]{2,30}$') NOT VALID;
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS tenant_memberships (
    tenant_id   UUID NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    user_id     UUID NOT NULL,
    status      VARCHAR(16) NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'SUSPENDED', 'REVOKED')),
    is_default  BOOLEAN NOT NULL DEFAULT FALSE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_tenant_memberships_user_active
    ON tenant_memberships (user_id, tenant_id)
    WHERE status = 'ACTIVE';

CREATE TABLE IF NOT EXISTS tenant_entitlements (
    tenant_id        UUID NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    entitlement_key  VARCHAR(128) NOT NULL,
    plan_code        VARCHAR(64) NOT NULL DEFAULT 'ENTERPRISE',
    enabled          BOOLEAN NOT NULL DEFAULT TRUE,
    limits_json      JSONB NOT NULL DEFAULT '{}'::jsonb,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, entitlement_key)
);

CREATE TABLE IF NOT EXISTS feature_flags (
    tenant_id   UUID NOT NULL REFERENCES tenant(id) ON DELETE RESTRICT,
    flag_key    VARCHAR(128) NOT NULL,
    enabled     BOOLEAN NOT NULL DEFAULT FALSE,
    rollout_pct SMALLINT NOT NULL DEFAULT 100 CHECK (rollout_pct BETWEEN 0 AND 100),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, flag_key)
);

-- 2. Backfill tenant_id UUID onto 10 legacy child tables so direct RLS can be enforced
ALTER TABLE IF EXISTS role_permission ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE role_permission rp SET tenant_id = r.tenant_id FROM role r WHERE rp.role_id = r.id AND rp.tenant_id IS NULL;

ALTER TABLE IF EXISTS resource_instance ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE resource_instance ri SET tenant_id = rt.tenant_id FROM resource_type rt WHERE ri.resource_type_id = rt.id AND ri.tenant_id IS NULL;

ALTER TABLE IF EXISTS resource_acl ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE resource_acl ra SET tenant_id = ri.tenant_id FROM resource_instance ri WHERE ra.resource_instance_id = ri.id AND ra.tenant_id IS NULL;

ALTER TABLE IF EXISTS policy_version ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE policy_version pv SET tenant_id = p.tenant_id FROM policy p WHERE pv.policy_id = p.id AND pv.tenant_id IS NULL;

ALTER TABLE IF EXISTS policy_rule ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE policy_rule pr SET tenant_id = p.tenant_id FROM policy p WHERE pr.policy_id = p.id AND pr.tenant_id IS NULL;

ALTER TABLE IF EXISTS policy_shadow_log ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE policy_shadow_log psl SET tenant_id = pv.tenant_id FROM policy_version pv WHERE psl.policy_version_id = pv.id AND psl.tenant_id IS NULL;

ALTER TABLE IF EXISTS row_filter ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE row_filter rf SET tenant_id = perm.tenant_id FROM permission perm WHERE rf.permission_id = perm.id AND rf.tenant_id IS NULL;

ALTER TABLE IF EXISTS field_filter ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE field_filter ff SET tenant_id = perm.tenant_id FROM permission perm WHERE ff.permission_id = perm.id AND ff.tenant_id IS NULL;

ALTER TABLE IF EXISTS temporal_policy ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE temporal_policy tp SET tenant_id = perm.tenant_id FROM permission perm WHERE tp.permission_id = perm.id AND tp.tenant_id IS NULL;

ALTER TABLE IF EXISTS user_attribute_history ADD COLUMN IF NOT EXISTS tenant_id UUID;
UPDATE user_attribute_history uah SET tenant_id = ua.tenant_id FROM user_account ua WHERE uah.user_id = ua.id AND uah.tenant_id IS NULL;

-- 3. Enable & FORCE Row-Level Security on every table carrying a UUID tenant_id column
DO $$
DECLARE
    rec RECORD;
    pol_name TEXT;
BEGIN
    FOR rec IN
        SELECT c.table_schema, c.table_name
        FROM information_schema.columns c
        JOIN information_schema.tables t
          ON t.table_schema = c.table_schema AND t.table_name = c.table_name
        WHERE c.table_schema = current_schema()
          AND t.table_type = 'BASE TABLE'
          AND c.column_name = 'tenant_id'
          AND c.data_type = 'uuid'
          AND c.table_name NOT IN ('tenant', 'tenant_audit_log', 'tenant_lifecycle_outbox')
    LOOP
        pol_name := 'p_tenant_isolation_' || rec.table_name;
        EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', rec.table_schema, rec.table_name);
        EXECUTE format('ALTER TABLE %I.%I FORCE ROW LEVEL SECURITY', rec.table_schema, rec.table_name);
        EXECUTE format('DROP POLICY IF EXISTS %I ON %I.%I', pol_name, rec.table_schema, rec.table_name);
        EXECUTE format(
            'CREATE POLICY %I ON %I.%I AS PERMISSIVE FOR ALL USING (tenant_id = NULLIF(current_setting(''app.current_tenant'', true), '''')::uuid) WITH CHECK (tenant_id = NULLIF(current_setting(''app.current_tenant'', true), '''')::uuid)',
            pol_name, rec.table_schema, rec.table_name
        );
    END LOOP;
END $$;
