BEGIN;

-- Slice 5 (Hardened): Identity & Entitlement extensions for authz-control-plane (authz_db).
-- Strict UUID tenant_id/id, bounded VARCHAR, and temporal CHECK constraints.

CREATE TABLE IF NOT EXISTS user_role_assignment_expiries (
    tenant_id UUID NOT NULL,
    actor_id VARCHAR(128) NOT NULL,
    role_code VARCHAR(100) NOT NULL,
    expires_at TIMESTAMPTZ,
    assigned_by VARCHAR(128) NOT NULL,
    assigned_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    revoked_at TIMESTAMPTZ,
    PRIMARY KEY (tenant_id, actor_id, role_code),
    CHECK (expires_at IS NULL OR expires_at > assigned_at),
    CHECK (revoked_at IS NULL OR revoked_at >= assigned_at)
);

CREATE INDEX IF NOT EXISTS idx_user_role_expiries_due
    ON user_role_assignment_expiries (expires_at)
    WHERE expires_at IS NOT NULL AND revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS service_account_scopes (
    tenant_id UUID NOT NULL,
    client_id VARCHAR(128) NOT NULL,
    capability_code VARCHAR(128) NOT NULL,
    expires_at TIMESTAMPTZ,
    granted_by VARCHAR(128) NOT NULL,
    granted_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, client_id, capability_code),
    CHECK (expires_at IS NULL OR expires_at > granted_at)
);

CREATE TABLE IF NOT EXISTS identity_security_audit_log (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    actor_id VARCHAR(128) NOT NULL,
    actor_type VARCHAR(24) NOT NULL CHECK (actor_type IN ('USER', 'SERVICE_ACCOUNT', 'SYSTEM')),
    action VARCHAR(64) NOT NULL,
    target_type VARCHAR(64) NOT NULL,
    target_id VARCHAR(128) NOT NULL,
    correlation_id VARCHAR(128) NOT NULL DEFAULT '',
    details_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, id)
);

CREATE INDEX IF NOT EXISTS idx_identity_audit_tenant_time
    ON identity_security_audit_log (tenant_id, occurred_at DESC, id DESC);

CREATE OR REPLACE FUNCTION reject_identity_audit_mutation() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'identity_security_audit_log is append-only';
END;
$$;

DROP TRIGGER IF EXISTS identity_security_audit_immutable ON identity_security_audit_log;
CREATE TRIGGER identity_security_audit_immutable
BEFORE UPDATE OR DELETE ON identity_security_audit_log
FOR EACH ROW EXECUTE FUNCTION reject_identity_audit_mutation();

COMMIT;
