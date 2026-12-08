-- Phase 0 (WP0.4): Enforce append-only UPDATE/DELETE + TRUNCATE triggers on integration_audit_log and TRUNCATE on dt_query_audit_log.

CREATE OR REPLACE FUNCTION integration_reject_audit_mutation()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_integration_audit_log_no_mutation ON integration_audit_log;
CREATE TRIGGER trg_integration_audit_log_no_mutation
    BEFORE UPDATE OR DELETE ON integration_audit_log
    FOR EACH ROW EXECUTE FUNCTION integration_reject_audit_mutation();

DROP TRIGGER IF EXISTS trg_integration_audit_log_no_truncate ON integration_audit_log;
CREATE TRIGGER trg_integration_audit_log_no_truncate
    BEFORE TRUNCATE ON integration_audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION integration_reject_audit_mutation();
ALTER TABLE integration_audit_log ENABLE ALWAYS TRIGGER trg_integration_audit_log_no_truncate;

DROP TRIGGER IF EXISTS trg_dt_query_audit_log_no_truncate ON dt_query_audit_log;
CREATE TRIGGER trg_dt_query_audit_log_no_truncate
    BEFORE TRUNCATE ON dt_query_audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION integration_reject_audit_mutation();
ALTER TABLE dt_query_audit_log ENABLE ALWAYS TRIGGER trg_dt_query_audit_log_no_truncate;
