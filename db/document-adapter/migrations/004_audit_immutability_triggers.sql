-- Phase 0 (WP0.4): Enforce append-only UPDATE/DELETE + TRUNCATE triggers on document_audit_log and TRUNCATE on doc_template_versions.

CREATE OR REPLACE FUNCTION document_reject_audit_mutation()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is strictly append-only (operation: %)', TG_TABLE_NAME, TG_OP;
END;
$$;

DROP TRIGGER IF EXISTS trg_document_audit_log_no_mutation ON document_audit_log;
CREATE TRIGGER trg_document_audit_log_no_mutation
    BEFORE UPDATE OR DELETE ON document_audit_log
    FOR EACH ROW EXECUTE FUNCTION document_reject_audit_mutation();

DROP TRIGGER IF EXISTS trg_document_audit_log_no_truncate ON document_audit_log;
CREATE TRIGGER trg_document_audit_log_no_truncate
    BEFORE TRUNCATE ON document_audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION document_reject_audit_mutation();
ALTER TABLE document_audit_log ENABLE ALWAYS TRIGGER trg_document_audit_log_no_truncate;

DROP TRIGGER IF EXISTS trg_doc_template_versions_no_truncate ON doc_template_versions;
CREATE TRIGGER trg_doc_template_versions_no_truncate
    BEFORE TRUNCATE ON doc_template_versions
    FOR EACH STATEMENT EXECUTE FUNCTION document_reject_audit_mutation();
ALTER TABLE doc_template_versions ENABLE ALWAYS TRIGGER trg_doc_template_versions_no_truncate;
