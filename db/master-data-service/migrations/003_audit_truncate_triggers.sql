-- Phase 0 (WP0.4): Enforce BEFORE TRUNCATE statement trigger on mdm_audit_log.

CREATE OR REPLACE FUNCTION mdm_reject_audit_truncate()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_mdm_audit_log_no_truncate ON mdm_audit_log;
CREATE TRIGGER trg_mdm_audit_log_no_truncate
    BEFORE TRUNCATE ON mdm_audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION mdm_reject_audit_truncate();
ALTER TABLE mdm_audit_log ENABLE ALWAYS TRIGGER trg_mdm_audit_log_no_truncate;
