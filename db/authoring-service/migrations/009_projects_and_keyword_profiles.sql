BEGIN;

CREATE TABLE projects (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    project_key TEXT NOT NULL CHECK (length(project_key) BETWEEN 1 AND 256),
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 512),
    description TEXT NOT NULL DEFAULT '' CHECK (length(description) <= 4096),
    status TEXT NOT NULL DEFAULT 'ACTIVE'
        CHECK (status IN ('ACTIVE', 'ARCHIVED')),
    revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID NOT NULL,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, project_key)
);

CREATE INDEX projects_live_page
    ON projects (tenant_id, id);

CREATE INDEX projects_search_idx
    ON projects (tenant_id, lower(name), id);

ALTER TABLE process_models
    ADD COLUMN IF NOT EXISTS project_id UUID;

ALTER TABLE process_models
    ADD CONSTRAINT process_models_project_fk
    FOREIGN KEY (tenant_id, project_id)
    REFERENCES projects (tenant_id, id) ON DELETE RESTRICT;

CREATE INDEX process_models_by_project_idx
    ON process_models (tenant_id, project_id, id)
    WHERE NOT is_deleted;

ALTER TABLE decision_models
    ADD COLUMN IF NOT EXISTS project_id UUID;

ALTER TABLE decision_models
    ADD CONSTRAINT decision_models_project_fk
    FOREIGN KEY (tenant_id, project_id)
    REFERENCES projects (tenant_id, id) ON DELETE RESTRICT;

CREATE INDEX decision_models_by_project_idx
    ON decision_models (tenant_id, project_id, id);

ALTER TABLE form_definitions
    ADD COLUMN IF NOT EXISTS project_id UUID;

ALTER TABLE form_definitions
    ADD CONSTRAINT form_definitions_project_fk
    FOREIGN KEY (tenant_id, project_id)
    REFERENCES projects (tenant_id, id) ON DELETE RESTRICT;

CREATE INDEX form_definitions_by_project_idx
    ON form_definitions (tenant_id, project_id, id);

CREATE TABLE keyword_profiles (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    project_id UUID,
    process_model_id UUID,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 256),
    description TEXT NOT NULL DEFAULT '' CHECK (length(description) <= 2048),
    content_max_line INT NOT NULL DEFAULT 8 CHECK (content_max_line BETWEEN 1 AND 50),
    items JSONB NOT NULL DEFAULT '[]'::jsonb
        CHECK (jsonb_typeof(items) = 'array'),
    revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID NOT NULL,
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, project_id)
        REFERENCES projects (tenant_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (tenant_id, process_model_id)
        REFERENCES process_models (tenant_id, id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX keyword_profiles_unique_name_idx
    ON keyword_profiles (tenant_id, lower(name));

CREATE INDEX keyword_profiles_project_model_idx
    ON keyword_profiles (tenant_id, project_id, process_model_id, id);

CREATE TABLE keyword_profile_assignments (
    tenant_id UUID NOT NULL,
    id UUID NOT NULL,
    profile_id UUID NOT NULL,
    scope_type TEXT NOT NULL
        CHECK (scope_type IN ('TENANT', 'PROJECT', 'PROCESS', 'USER', 'GROUP')),
    scope_id TEXT NOT NULL CHECK (length(scope_id) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by UUID NOT NULL,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, scope_type, scope_id),
    FOREIGN KEY (tenant_id, profile_id)
        REFERENCES keyword_profiles (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX keyword_profile_assignments_profile_idx
    ON keyword_profile_assignments (tenant_id, profile_id, id);

CREATE INDEX keyword_profile_assignments_scope_idx
    ON keyword_profile_assignments (tenant_id, scope_type, lower(scope_id), id);

COMMIT;
