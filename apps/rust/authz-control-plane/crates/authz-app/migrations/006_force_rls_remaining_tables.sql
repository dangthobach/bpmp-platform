-- Phase 0 (P0.1.2): Enforce ENABLE + FORCE ROW LEVEL SECURITY on the remaining
-- tenant-scoped tables owned by authz-app (app_outbox, user_role_assignment_expiries,
-- service_account_scopes, identity_security_audit_log).

DO $$
DECLARE
    tbl TEXT;
    pol_name TEXT;
BEGIN
    FOREACH tbl IN ARRAY ARRAY[
        'app_outbox',
        'user_role_assignment_expiries',
        'service_account_scopes',
        'identity_security_audit_log'
    ]
    LOOP
        IF to_regclass(format('%I.%I', current_schema(), tbl)) IS NULL THEN
            CONTINUE;
        END IF;

        pol_name := 'p_tenant_isolation_' || tbl;
        EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', current_schema(), tbl);
        EXECUTE format('ALTER TABLE %I.%I FORCE ROW LEVEL SECURITY', current_schema(), tbl);
        EXECUTE format('DROP POLICY IF EXISTS %I ON %I.%I', pol_name, current_schema(), tbl);
        EXECUTE format(
            'CREATE POLICY %I ON %I.%I AS PERMISSIVE FOR ALL ' ||
            'USING (tenant_id = NULLIF(COALESCE(NULLIF(current_setting(''app.current_tenant'', true), ''''), NULLIF(current_setting(''app.tenant_id'', true), '''')), '''')::uuid) ' ||
            'WITH CHECK (tenant_id = NULLIF(COALESCE(NULLIF(current_setting(''app.current_tenant'', true), ''''), NULLIF(current_setting(''app.tenant_id'', true), '''')), '''')::uuid)',
            pol_name, current_schema(), tbl
        );
    END LOOP;
END $$;
