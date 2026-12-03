#!/usr/bin/env bash
set -Eeuo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
seed_sql="${repo_root}/apps/rust/authz-control-plane/db/seed/001_seed_enterprise_rbac_admin.sql"

: "${AUTHZ_DATABASE_URL:=${DATABASE_URL:-postgres://postgres:postgres@127.0.0.1:5432/authz}}"

echo "Applying enterprise RBAC, resource catalog & full ADMIN permissions seed..."
psql "$AUTHZ_DATABASE_URL" -v ON_ERROR_STOP=1 -f "$seed_sql"
echo "Done. Verified tenant, resources, permissions, roles, ADMIN bindings, and attribute schema."
