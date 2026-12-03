param(
    [string]$DatabaseUrl = $env:AUTHZ_DATABASE_URL
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$SeedSql = Join-Path $RepoRoot "apps\rust\authz-control-plane\db\seed\001_seed_enterprise_rbac_admin.sql"

if ([string]::IsNullOrWhiteSpace($DatabaseUrl)) {
    $DatabaseUrl = if ($env:DATABASE_URL) { $env:DATABASE_URL } else { "postgres://postgres:postgres@127.0.0.1:5432/authz" }
}

Write-Host "Applying enterprise RBAC, resource catalog & full ADMIN permissions seed to $DatabaseUrl ..."
psql $DatabaseUrl -v ON_ERROR_STOP=1 -f $SeedSql
if ($LASTEXITCODE -ne 0) {
    throw "Failed to apply enterprise RBAC seed (exit code $LASTEXITCODE)."
}
Write-Host "Successfully seeded resources, permissions, roles, ADMIN full bindings, and attribute schema."
