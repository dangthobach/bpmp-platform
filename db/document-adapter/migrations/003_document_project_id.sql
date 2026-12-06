ALTER TABLE documents
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

ALTER TABLE doc_templates
    ADD COLUMN IF NOT EXISTS project_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_documents_tenant_project
    ON documents (tenant_id, project_id);

CREATE INDEX IF NOT EXISTS idx_doc_templates_tenant_project
    ON doc_templates (tenant_id, project_id);
