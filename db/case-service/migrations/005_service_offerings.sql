-- Product / Service Offering catalog owned by Case Service.
CREATE TABLE IF NOT EXISTS service_offerings (
  tenant_id uuid NOT NULL,
  id uuid NOT NULL,
  code text NOT NULL,
  name text NOT NULL,
  description text NOT NULL DEFAULT '',
  category_code text NOT NULL DEFAULT '',
  status text NOT NULL DEFAULT 'DRAFT',
  active_version_id uuid,
  row_version bigint NOT NULL DEFAULT 1 CHECK (row_version > 0),
  created_at timestamptz NOT NULL,
  created_by text NOT NULL,
  updated_at timestamptz NOT NULL,
  updated_by text NOT NULL,
  is_deleted boolean NOT NULL DEFAULT false,
  PRIMARY KEY (tenant_id, id),
  CHECK (length(trim(code)) > 0 AND length(trim(name)) > 0),
  CHECK (status IN ('DRAFT', 'ACTIVE', 'ARCHIVED'))
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_service_offerings_tenant_code
  ON service_offerings (tenant_id, lower(code)) WHERE NOT is_deleted;

CREATE INDEX IF NOT EXISTS service_offerings_tenant_status_idx
  ON service_offerings (tenant_id, status, updated_at DESC) WHERE NOT is_deleted;

CREATE TABLE IF NOT EXISTS service_offering_versions (
  tenant_id uuid NOT NULL,
  id uuid NOT NULL,
  offering_id uuid NOT NULL,
  version_number integer NOT NULL CHECK (version_number > 0),
  status text NOT NULL DEFAULT 'DRAFT',
  workflow_type text NOT NULL,
  workflow_version text NOT NULL,
  intake_form_key text NOT NULL DEFAULT '',
  sla_policy_ref text NOT NULL DEFAULT '',
  document_requirements jsonb NOT NULL DEFAULT '[]'::jsonb,
  notification_config jsonb NOT NULL DEFAULT '{}'::jsonb,
  mdm_metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
  created_at timestamptz NOT NULL,
  created_by text NOT NULL,
  published_at timestamptz,
  published_by text,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, offering_id, version_number),
  FOREIGN KEY (tenant_id, offering_id) REFERENCES service_offerings (tenant_id, id),
  CHECK (status IN ('DRAFT', 'PUBLISHED', 'RETIRED')),
  CHECK (length(trim(workflow_type)) > 0 AND length(trim(workflow_version)) > 0)
);

CREATE INDEX IF NOT EXISTS service_offering_versions_offering_idx
  ON service_offering_versions (tenant_id, offering_id, version_number DESC);

ALTER TABLE customer_cases
  ADD COLUMN IF NOT EXISTS offering_id uuid,
  ADD COLUMN IF NOT EXISTS offering_version_id uuid,
  ADD COLUMN IF NOT EXISTS branch_ref text;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'customer_cases_offering_version_fk'
  ) THEN
    ALTER TABLE customer_cases
      ADD CONSTRAINT customer_cases_offering_version_fk
      FOREIGN KEY (tenant_id, offering_version_id)
      REFERENCES service_offering_versions (tenant_id, id);
  END IF;
END $$;

CREATE INDEX IF NOT EXISTS customer_cases_tenant_offering_idx
  ON customer_cases (tenant_id, offering_id, created_at DESC)
  WHERE NOT is_deleted AND offering_id IS NOT NULL;
