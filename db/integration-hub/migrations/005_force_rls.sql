-- Phase 1 (WP1.3): Add tenant_id to integration_callback_inbox and enable FORCE RLS across all tenant-scoped tables in integration-hub.

ALTER TABLE IF EXISTS integration_callback_inbox
    ADD COLUMN IF NOT EXISTS tenant_id TEXT;
CREATE INDEX IF NOT EXISTS idx_integration_callback_inbox_tenant
    ON integration_callback_inbox (tenant_id, binding_id, provider_key, external_event_id);

DO $$
DECLARE
    rec RECORD;
    pol_name TEXT;
    expr TEXT;
BEGIN
    FOR rec IN
        SELECT c.table_schema, c.table_name, c.data_type
        FROM information_schema.columns c
        JOIN information_schema.tables t
          ON t.table_schema = c.table_schema AND t.table_name = c.table_name
        WHERE c.table_schema = current_schema()
          AND t.table_type = 'BASE TABLE'
          AND c.column_name = 'tenant_id'
    LOOP
        pol_name := 'p_tenant_isolation_' || rec.table_name;
        expr := CASE WHEN rec.data_type = 'uuid'
            THEN 'tenant_id = NULLIF(current_setting(''app.current_tenant'', true), '''')::uuid'
            ELSE 'tenant_id = NULLIF(current_setting(''app.current_tenant'', true), '''')'
        END;
        EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', rec.table_schema, rec.table_name);
        EXECUTE format('ALTER TABLE %I.%I FORCE ROW LEVEL SECURITY', rec.table_schema, rec.table_name);
        EXECUTE format('DROP POLICY IF EXISTS %I ON %I.%I', pol_name, rec.table_schema, rec.table_name);
        EXECUTE format('CREATE POLICY %I ON %I.%I AS PERMISSIVE FOR ALL USING (%s) WITH CHECK (%s)',
            pol_name, rec.table_schema, rec.table_name, expr, expr);
    END LOOP;
END $$;
