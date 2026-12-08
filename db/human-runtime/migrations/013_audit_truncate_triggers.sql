-- Phase 0 (WP0.4): Enforce BEFORE TRUNCATE statement triggers on human-runtime append-only audit & history tables.

CREATE OR REPLACE FUNCTION human_reject_audit_truncate()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DO $$
DECLARE
    tbl TEXT;
BEGIN
    FOREACH tbl IN ARRAY ARRAY[
        'human_audit_log',
        'case_allocation_history',
        'human_admin_command_dedup'
    ]
    LOOP
        IF to_regclass(tbl) IS NOT NULL THEN
            EXECUTE format('DROP TRIGGER IF EXISTS trg_%I_no_truncate ON %I', tbl, tbl);
            EXECUTE format(
                'CREATE TRIGGER trg_%I_no_truncate BEFORE TRUNCATE ON %I FOR EACH STATEMENT EXECUTE FUNCTION human_reject_audit_truncate()',
                tbl, tbl
            );
            EXECUTE format('ALTER TABLE %I ENABLE ALWAYS TRIGGER trg_%I_no_truncate', tbl, tbl);
        END IF;
    END LOOP;
END;
$$;
