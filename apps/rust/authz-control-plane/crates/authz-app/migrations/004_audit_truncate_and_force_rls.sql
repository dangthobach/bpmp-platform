-- Phase 0 (WP0.4): Add TRUNCATE guard on identity_security_audit_log and harden RLS on org_aggregate / org_node.

CREATE OR REPLACE FUNCTION authz_app_reject_audit_truncate()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_identity_security_audit_no_truncate ON identity_security_audit_log;
CREATE TRIGGER trg_identity_security_audit_no_truncate
    BEFORE TRUNCATE ON identity_security_audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION authz_app_reject_audit_truncate();
ALTER TABLE identity_security_audit_log ENABLE ALWAYS TRIGGER trg_identity_security_audit_no_truncate;

-- Harden existing org RLS policies with FORCE ROW LEVEL SECURITY + WITH CHECK,
-- supporting both canonical app.current_tenant and legacy app.tenant_id during transition.
ALTER TABLE org_aggregate ENABLE ROW LEVEL SECURITY;
ALTER TABLE org_aggregate FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation_aggregate ON org_aggregate;
CREATE POLICY tenant_isolation_aggregate ON org_aggregate
    AS PERMISSIVE FOR ALL
    USING (
        tenant_id = NULLIF(
            COALESCE(
                NULLIF(current_setting('app.current_tenant', true), ''),
                NULLIF(current_setting('app.tenant_id', true), '')
            ),
            ''
        )::uuid
    )
    WITH CHECK (
        tenant_id = NULLIF(
            COALESCE(
                NULLIF(current_setting('app.current_tenant', true), ''),
                NULLIF(current_setting('app.tenant_id', true), '')
            ),
            ''
        )::uuid
    );

ALTER TABLE org_node ENABLE ROW LEVEL SECURITY;
ALTER TABLE org_node FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation_node ON org_node;
CREATE POLICY tenant_isolation_node ON org_node
    AS PERMISSIVE FOR ALL
    USING (
        tenant_id = NULLIF(
            COALESCE(
                NULLIF(current_setting('app.current_tenant', true), ''),
                NULLIF(current_setting('app.tenant_id', true), '')
            ),
            ''
        )::uuid
    )
    WITH CHECK (
        tenant_id = NULLIF(
            COALESCE(
                NULLIF(current_setting('app.current_tenant', true), ''),
                NULLIF(current_setting('app.tenant_id', true), '')
            ),
            ''
        )::uuid
    );
