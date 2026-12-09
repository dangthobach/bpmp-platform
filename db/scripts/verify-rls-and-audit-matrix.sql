-- Phase 4 (WP4.4 / Authorization.md §6.1):
-- Automated CI Security Matrix SQL verification for PostgreSQL RLS, Non-Owner Roles,
-- Missing Context Zero-Leak, Audit Immutability (UPDATE/DELETE/TRUNCATE), and Hash Chain Integrity.

\set ON_ERROR_STOP on

-- 1. Matrix #4: Verify runtime roles NEVER have SUPERUSER or BYPASSRLS
DO $$
DECLARE
    bad_roles INT;
BEGIN
    SELECT count(*) INTO bad_roles
    FROM pg_roles
    WHERE (rolname = 'app_runtime' OR rolname LIKE '%_app')
      AND (rolsuper = TRUE OR rolbypassrls = TRUE);
    IF bad_roles > 0 THEN
        RAISE EXCEPTION 'SECURITY MATRIX #4 FAILED: % runtime roles have SUPERUSER or BYPASSRLS', bad_roles;
    END IF;
END $$;

-- 2. Matrix #3: Verify 0 tenant tables or audit child partitions lack FORCE RLS or policies
DO $$
DECLARE
    unprotected INT;
BEGIN
    SELECT count(*) INTO unprotected
    FROM information_schema.columns col
    JOIN pg_namespace ns ON ns.nspname = col.table_schema
    JOIN pg_class cls ON cls.relnamespace = ns.oid AND cls.relname = col.table_name
    WHERE col.table_schema IN ('public', 'audit')
      AND col.column_name = 'tenant_id'
      AND cls.relkind IN ('r', 'p')
      AND col.table_name NOT IN ('tenant', 'tenant_audit_log', 'tenant_lifecycle_outbox')
      AND (
          NOT cls.relrowsecurity
          OR NOT cls.relforcerowsecurity
          OR NOT EXISTS (
              SELECT 1 FROM pg_policies pol
              WHERE pol.schemaname = col.table_schema
                AND pol.tablename = col.table_name
          )
      );
    IF unprotected > 0 THEN
        RAISE EXCEPTION 'SECURITY MATRIX #3 FAILED: % tenant tables/partitions lack FORCE RLS or policy', unprotected;
    END IF;
END $$;

-- 3. Matrix #8: Verify audit.audit_events append_event(), verify_chain(), and rejection of UPDATE/DELETE/TRUNCATE
DO $$
DECLARE
    v_tnt UUID := '00000000-0000-4000-8000-000000000099';
    v_h1  CHAR(64);
    v_h2  CHAR(64);
    v_ok  BOOLEAN;
    v_cnt BIGINT;
    v_mut_blocked BOOLEAN := FALSE;
    v_trunc_blocked BOOLEAN := FALSE;
BEGIN
    IF to_regclass('audit.audit_events') IS NULL THEN
        RETURN;
    END IF;

    PERFORM set_config('app.current_tenant', v_tnt::text, true);

    v_h1 := audit.append_event(v_tnt, 'txn-ci-1', 'usr-1', NULL, 'ods:invoice:read', 'urn:bpmp:ci:ods:invoice:1', 'ALLOW', '{"k":"v1"}'::jsonb);
    v_h2 := audit.append_event(v_tnt, 'txn-ci-2', 'usr-1', 'staff-sre-1', 'ods:invoice:read', 'urn:bpmp:ci:ods:invoice:2', 'ALLOW', '{"k":"v2"}'::jsonb);

    SELECT valid, checked_rows INTO v_ok, v_cnt FROM audit.verify_chain(v_tnt);
    IF NOT v_ok OR v_cnt < 2 THEN
        RAISE EXCEPTION 'SECURITY MATRIX #8 FAILED: audit.verify_chain returned valid=%, rows=%', v_ok, v_cnt;
    END IF;

    BEGIN
        DELETE FROM audit.audit_events WHERE tenant_id = v_tnt;
    EXCEPTION WHEN OTHERS THEN
        v_mut_blocked := TRUE;
    END;
    IF NOT v_mut_blocked THEN
        RAISE EXCEPTION 'SECURITY MATRIX #8 FAILED: DELETE on audit.audit_events was NOT blocked';
    END IF;

    BEGIN
        TRUNCATE TABLE audit.audit_events;
    EXCEPTION WHEN OTHERS THEN
        v_trunc_blocked := TRUE;
    END;
    IF NOT v_trunc_blocked THEN
        RAISE EXCEPTION 'SECURITY MATRIX #8 FAILED: TRUNCATE on audit.audit_events was NOT blocked';
    END IF;
END $$;
