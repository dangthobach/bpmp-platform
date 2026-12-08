-- Phase 0 (WP0.4): Enforce append-only UPDATE/DELETE + TRUNCATE triggers on all authoritative authz-db audit tables.

CREATE OR REPLACE FUNCTION authz_reject_audit_mutation()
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
    -- 6 authoritative audit tables that previously had no UPDATE/DELETE triggers
    FOREACH tbl IN ARRAY ARRAY[
        'authz_decision_log',
        'tenant_audit_log',
        'authorization_owner_manifest_audit',
        'authorization_catalog_audit',
        'identity_profile_mutation_audit',
        'user_password_reset_audit'
    ]
    LOOP
        IF to_regclass(tbl) IS NOT NULL THEN
            EXECUTE format('DROP TRIGGER IF EXISTS trg_%I_no_update_delete ON %I', tbl, tbl);
            EXECUTE format(
                'CREATE TRIGGER trg_%I_no_update_delete BEFORE UPDATE OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION authz_reject_audit_mutation()',
                tbl, tbl
            );
            EXECUTE format('DROP TRIGGER IF EXISTS trg_%I_no_truncate ON %I', tbl, tbl);
            EXECUTE format(
                'CREATE TRIGGER trg_%I_no_truncate BEFORE TRUNCATE ON %I FOR EACH STATEMENT EXECUTE FUNCTION authz_reject_audit_mutation()',
                tbl, tbl
            );
            EXECUTE format('ALTER TABLE %I ENABLE ALWAYS TRIGGER trg_%I_no_truncate', tbl, tbl);
        END IF;
    END LOOP;

    -- query_revoke_feed already has UPDATE/DELETE guard; add missing TRUNCATE statement trigger
    IF to_regclass('query_revoke_feed') IS NOT NULL THEN
        DROP TRIGGER IF EXISTS trg_query_revoke_feed_no_truncate ON query_revoke_feed;
        CREATE TRIGGER trg_query_revoke_feed_no_truncate
            BEFORE TRUNCATE ON query_revoke_feed
            FOR EACH STATEMENT EXECUTE FUNCTION authz_reject_audit_mutation();
        ALTER TABLE query_revoke_feed ENABLE ALWAYS TRIGGER trg_query_revoke_feed_no_truncate;
    END IF;
END;
$$;
