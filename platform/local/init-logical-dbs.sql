-- Standard Logical Database & Dedicated Role Separation Bootstrap for BPMP Platform (ADR-011 + WP1.3)
-- Separates migration-owner roles (<svc>_svc) from non-owner runtime roles (<svc>_app)
-- so runtime services NEVER own tables, NEVER have SUPERUSER, and NEVER have BYPASSRLS.
--
-- Usage (local/dev single-cluster bootstrap):
--   psql -v ON_ERROR_STOP=1 -U postgres -f platform/local/init-logical-dbs.sql

DO $$
DECLARE
  spec RECORD;
  app_role TEXT;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'app_runtime') THEN
    CREATE ROLE app_runtime NOLOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'audit_owner') THEN
    CREATE ROLE audit_owner NOLOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
  END IF;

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
    -- Migration owner role (owns schema/tables; used ONLY for DDL migrations)
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = spec.role_name) THEN
      EXECUTE format(
        'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE PASSWORD %L',
        spec.role_name, spec.role_name || '_local_dev'
      );
    ELSE
      EXECUTE format(
        'ALTER ROLE %I NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE',
        spec.role_name
      );
    END IF;

    -- Dedicated non-owner runtime role (enforces PostgreSQL FORCE RLS strictly)
    app_role := regexp_replace(spec.role_name, '_svc$', '_app');
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = app_role) THEN
      EXECUTE format(
        'CREATE ROLE %I LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE PASSWORD %L',
        app_role, app_role || '_local_dev'
      );
    ELSE
      EXECUTE format(
        'ALTER ROLE %I NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE',
        app_role
      );
    END IF;
    EXECUTE format('GRANT app_runtime TO %I', app_role);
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
