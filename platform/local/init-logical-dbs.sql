-- Standard Logical Database & Dedicated Role Bootstrap for BPMP Platform (ADR-011)
-- Creates 11 isolated logical databases + 11 service-owned roles so local/dev and
-- 4-cluster production deployments share identical logical ownership boundaries.
--
-- Usage (local/dev single-cluster bootstrap):
--   psql -v ON_ERROR_STOP=1 -U postgres -f platform/local/init-logical-dbs.sql

-- Cluster A (Control Plane & Governance): authz_db, configuration_db, governance_db, mdm_db
-- Cluster B (Core Operational OLTP):      authoring_db, case_db, human_db, document_db, integration_db
-- Cluster C (High-Throughput Messaging):  notification_db
-- Cluster D (Read Models & Audit Search): projection_db, audit_db

DO $$
DECLARE
  spec RECORD;
BEGIN
  FOR spec IN
    SELECT * FROM (VALUES
      ('authz_svc',         'authz_db',         'access'),
      ('configuration_svc', 'configuration_db', 'cfg'),
      ('governance_svc',    'governance_db',    'gov'),
      ('mdm_svc',           'mdm_db',           'mdm'),
      ('authoring_svc',     'authoring_db',     'authoring'),
      ('case_svc',          'case_db',          'case_svc'),
      ('human_svc',         'human_db',         'human'),
      ('document_svc',      'document_db',      'document'),
      ('integration_svc',   'integration_db',   'integration'),
      ('notification_svc',  'notification_db',  'notification'),
      ('projection_svc',    'projection_db',    'projection'),
      ('audit_svc',         'audit_db',         'audit_search')
    ) AS t(role_name, db_name, schema_name)
  LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = spec.role_name) THEN
      EXECUTE format('CREATE ROLE %I LOGIN PASSWORD %L', spec.role_name, spec.role_name || '_local_dev');
    END IF;
  END LOOP;
END $$;

SELECT 'CREATE DATABASE ' || quote_ident(db_name) || ' OWNER ' || quote_ident(role_name)
FROM (VALUES
  ('authz_svc',         'authz_db'),
  ('configuration_svc', 'configuration_db'),
  ('governance_svc',    'governance_db'),
  ('mdm_svc',           'mdm_db'),
  ('authoring_svc',     'authoring_db'),
  ('case_svc',          'case_db'),
  ('human_svc',         'human_db'),
  ('document_svc',      'document_db'),
  ('integration_svc',   'integration_db'),
  ('notification_svc',  'notification_db'),
  ('projection_svc',    'projection_db'),
  ('audit_svc',         'audit_db')
) AS t(role_name, db_name)
WHERE NOT EXISTS (SELECT 1 FROM pg_database WHERE datname = t.db_name)
\gexec
