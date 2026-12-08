-- Phase 1 (WP1.3): Enable & FORCE PostgreSQL Row-Level Security across all tenant-scoped tables in notification-service.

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
