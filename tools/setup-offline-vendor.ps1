#!/usr/bin/env pwsh
<#
.SYNOPSIS
  B-05: Vendors all Rust workspace dependencies into ./vendor for air-gapped / offline builds.
.PARAMETER CaCertPath
  Optional path to a corporate root CA bundle PEM file to resolve SEC_E_UNTRUSTED_ROOT on Windows.
#>
param(
    [string]$CaCertPath = ""
)

$ErrorActionPreference = "Stop"

if ($CaCertPath -ne "") {
    if (-not (Test-Path $CaCertPath)) {
        throw "CA certificate file not found: $CaCertPath"
    }
    $env:CARGO_HTTP_CAINFO = (Resolve-Path $CaCertPath).Path
    Write-Host "Using custom CA bundle: $env:CARGO_HTTP_CAINFO"
}

Write-Host "==> Vendoring Cargo workspace dependencies into ./vendor ..."
cargo vendor --locked vendor

Write-Host "==> Vendor complete. Enable [source.vendored-sources] in .cargo/config.toml to build fully offline."
