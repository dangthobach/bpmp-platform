//! Internal OPAL Server data source endpoint (P1.3).
//!
//! Exposes `GET /internal/v1/opal/data` (with optional `?tenant_id=<uuid>`)
//! returning a consistent JSON snapshot of:
//! - `tenants`
//! - `roles`
//! - `permission_boundaries`
//! - `user_attributes`
//! - `data_access_policies` (ACTIVE + SHADOW only)
//! - `authz_epochs`
//!
//! Protected by OPAL static bearer token (`OPAL_DATA_SOURCE_TOKEN` / `OPAL_CLIENT_TOKEN`)
//! or service-to-service JWT authentication. Every tenant-scoped query sets
//! `app.current_tenant` transaction-locally to honor `FORCE ROW LEVEL SECURITY`.

use std::collections::BTreeMap;

use authz_core::AuthzError;
use authz_http_middleware::{metadata_from_extensions, problem_response};
use axum::{
    extract::{Extension, Query, Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use crate::{
    error::ApiError,
    middleware::service_auth::{verify_jwt, ServicePrincipal},
    state::AppState,
};

/// Authentication context injected by [`require_opal_or_service_auth`].
#[derive(Debug, Clone)]
pub enum OpalAuthCaller {
    /// Authenticated via configured OPAL bearer token.
    OpalToken,
    /// Authenticated via verified service-to-service JWT.
    ServiceJwt(ServicePrincipal),
}

#[derive(Debug, Deserialize)]
pub struct OpalDataQuery {
    pub tenant_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct OpalDataSnapshot {
    pub generated_at: DateTime<Utc>,
    pub tenants: BTreeMap<Uuid, OpalTenantEntry>,
    pub roles: BTreeMap<Uuid, Vec<OpalRoleEntry>>,
    pub permission_boundaries: BTreeMap<Uuid, Vec<OpalPermissionBoundaryEntry>>,
    pub user_attributes: BTreeMap<Uuid, BTreeMap<Uuid, BTreeMap<String, Vec<String>>>>,
    pub data_access_policies: BTreeMap<Uuid, Vec<OpalDataAccessPolicyEntry>>,
    pub authz_epochs: BTreeMap<Uuid, i64>,
}

#[derive(Debug, Serialize)]
pub struct OpalTenantEntry {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub is_active: bool,
    pub authz_epoch: i64,
}

#[derive(Debug, Serialize)]
pub struct OpalRoleEntry {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub role_kind: String,
    pub template_id: Option<Uuid>,
    pub parent_role_id: Option<Uuid>,
    pub priority: i32,
    pub permissions: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct OpalPermissionBoundaryEntry {
    pub boundary_id: Uuid,
    pub plan_code: String,
    pub allowed_permissions: Vec<String>,
    pub denied_permissions: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct OpalDataAccessPolicyEntry {
    pub policy_id: Uuid,
    pub version: i32,
    pub name: String,
    pub effect: String,
    pub status: String,
    pub applies_to: serde_json::Value,
    pub condition_ast: serde_json::Value,
    pub field_visibility_overrides: serde_json::Value,
    pub compiled_rego: String,
    pub published_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

/// Middleware accepting either a configured OPAL bearer token (`OPAL_DATA_SOURCE_TOKEN`
/// or `OPAL_CLIENT_TOKEN`) or a valid service JWT verified against JWKS.
pub async fn require_opal_or_service_auth(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(token) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| !t.trim().is_empty())
    else {
        return unauthorized(&req);
    };

    if matches_configured_opal_token(token) {
        req.extensions_mut().insert(OpalAuthCaller::OpalToken);
        return next.run(req).await;
    }

    match verify_jwt(token, &state.jwt_jwks_url, &state.jwt_audience).await {
        Ok(principal) => {
            req.extensions_mut()
                .insert(OpalAuthCaller::ServiceJwt(principal));
            next.run(req).await
        }
        Err(_) => unauthorized(&req),
    }
}

/// `GET /internal/v1/opal/data`
pub async fn get_opal_data(
    State(state): State<AppState>,
    Extension(caller): Extension<OpalAuthCaller>,
    Query(query): Query<OpalDataQuery>,
) -> Result<Json<OpalDataSnapshot>, ApiError> {
    authorize_caller(&caller, query.tenant_id)?;

    let mut tx = state.pool.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await?;

    let tenant_rows = sqlx::query(
        r#"SELECT id, code, name, is_active, authz_epoch
           FROM tenant
           WHERE NOT is_deleted
             AND ($1::uuid IS NULL OR id = $1)
           ORDER BY code ASC"#,
    )
    .bind(query.tenant_id)
    .fetch_all(&mut *tx)
    .await?;

    if let Some(requested_id) = query.tenant_id {
        if tenant_rows.is_empty() {
            return Err(AuthzError::TenantNotFound {
                tenant_id: requested_id,
            }
            .into());
        }
    }

    let mut tenants = BTreeMap::new();
    let mut roles = BTreeMap::new();
    let mut permission_boundaries = BTreeMap::new();
    let mut user_attributes = BTreeMap::new();
    let mut data_access_policies = BTreeMap::new();
    let mut authz_epochs = BTreeMap::new();

    for row in tenant_rows {
        let tenant_id: Uuid = row.try_get("id")?;
        let authz_epoch: i64 = row.try_get("authz_epoch")?;
        let entry = OpalTenantEntry {
            id: tenant_id,
            code: row.try_get("code")?,
            name: row.try_get("name")?,
            is_active: row.try_get("is_active")?,
            authz_epoch,
        };
        tenants.insert(tenant_id, entry);
        authz_epochs.insert(tenant_id, authz_epoch);

        // Bind session tenant for FORCE ROW LEVEL SECURITY on all tenant-scoped tables.
        sqlx::query("SELECT set_config('app.current_tenant', $1, true)")
            .bind(tenant_id.to_string())
            .execute(&mut *tx)
            .await?;

        // 1. Roles + linked permission codes
        let role_rows = sqlx::query(
            r#"SELECT r.id,
                      r.code,
                      r.name,
                      r.role_kind,
                      r.template_id,
                      r.parent_role_id,
                      r.priority,
                      COALESCE(
                          array_agg(DISTINCT p.code::text ORDER BY p.code::text)
                              FILTER (WHERE p.code IS NOT NULL),
                          ARRAY[]::text[]
                      ) AS permissions
               FROM role r
               LEFT JOIN role_permission rp
                 ON rp.role_id = r.id
                AND rp.tenant_id = r.tenant_id
                AND NOT rp.is_deleted
               LEFT JOIN permission p
                 ON p.id = rp.permission_id
                AND p.tenant_id = r.tenant_id
                AND NOT p.is_deleted
               WHERE r.tenant_id = $1
                 AND NOT r.is_deleted
               GROUP BY r.id, r.code, r.name, r.role_kind, r.template_id, r.parent_role_id, r.priority
               ORDER BY r.code ASC"#,
        )
        .bind(tenant_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut tenant_roles = Vec::with_capacity(role_rows.len());
        for r in role_rows {
            tenant_roles.push(OpalRoleEntry {
                id: r.try_get("id")?,
                code: r.try_get("code")?,
                name: r.try_get("name")?,
                role_kind: r.try_get("role_kind")?,
                template_id: r.try_get("template_id")?,
                parent_role_id: r.try_get("parent_role_id")?,
                priority: r.try_get("priority")?,
                permissions: r.try_get("permissions")?,
            });
        }
        roles.insert(tenant_id, tenant_roles);

        // 2. Tenant permission boundaries
        let boundary_rows = sqlx::query(
            r#"SELECT boundary_id, plan_code, allowed_permissions, denied_permissions, updated_at
               FROM tenant_permission_boundaries
               WHERE tenant_id = $1
               ORDER BY plan_code ASC, boundary_id ASC"#,
        )
        .bind(tenant_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut tenant_boundaries = Vec::with_capacity(boundary_rows.len());
        for b in boundary_rows {
            tenant_boundaries.push(OpalPermissionBoundaryEntry {
                boundary_id: b.try_get("boundary_id")?,
                plan_code: b.try_get("plan_code")?,
                allowed_permissions: b.try_get("allowed_permissions")?,
                denied_permissions: b.try_get("denied_permissions")?,
                updated_at: b.try_get("updated_at")?,
            });
        }
        permission_boundaries.insert(tenant_id, tenant_boundaries);

        // 3. Dynamic user attributes (active definitions only)
        let attr_rows = sqlx::query(
            r#"SELECT ua.user_id, ua.attribute_key, ua.value_text
               FROM user_attribute ua
               JOIN tenant_attribute_definition tad
                 ON tad.tenant_id = ua.tenant_id
                AND tad.attribute_key = ua.attribute_key
                AND tad.is_active
               WHERE ua.tenant_id = $1
               ORDER BY ua.user_id ASC, ua.attribute_key ASC, ua.value_text ASC"#,
        )
        .bind(tenant_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut tenant_user_attrs: BTreeMap<Uuid, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for a in attr_rows {
            let user_id: Uuid = a.try_get("user_id")?;
            let key: String = a.try_get("attribute_key")?;
            let val: String = a.try_get("value_text")?;
            tenant_user_attrs
                .entry(user_id)
                .or_default()
                .entry(key)
                .or_default()
                .push(val);
        }
        user_attributes.insert(tenant_id, tenant_user_attrs);

        // 4. Data access policies (ACTIVE + SHADOW only)
        let policy_rows = sqlx::query(
            r#"SELECT policy_id, version, name, effect, status,
                      applies_to, condition_ast, field_visibility_overrides,
                      compiled_rego, published_at, updated_at
               FROM data_access_policies
               WHERE tenant_id = $1
                 AND status IN ('ACTIVE', 'SHADOW')
               ORDER BY policy_id ASC"#,
        )
        .bind(tenant_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut tenant_policies = Vec::with_capacity(policy_rows.len());
        for p in policy_rows {
            tenant_policies.push(OpalDataAccessPolicyEntry {
                policy_id: p.try_get("policy_id")?,
                version: p.try_get("version")?,
                name: p.try_get("name")?,
                effect: p.try_get("effect")?,
                status: p.try_get("status")?,
                applies_to: p.try_get("applies_to")?,
                condition_ast: p.try_get("condition_ast")?,
                field_visibility_overrides: p.try_get("field_visibility_overrides")?,
                compiled_rego: p.try_get("compiled_rego")?,
                published_at: p.try_get("published_at")?,
                updated_at: p.try_get("updated_at")?,
            });
        }
        data_access_policies.insert(tenant_id, tenant_policies);
    }

    tx.commit().await?;

    Ok(Json(OpalDataSnapshot {
        generated_at: Utc::now(),
        tenants,
        roles,
        permission_boundaries,
        user_attributes,
        data_access_policies,
        authz_epochs,
    }))
}

fn authorize_caller(caller: &OpalAuthCaller, requested_tenant: Option<Uuid>) -> Result<(), ApiError> {
    match caller {
        OpalAuthCaller::OpalToken => Ok(()),
        OpalAuthCaller::ServiceJwt(principal) => {
            let has_global_cap = principal.capabilities.iter().any(|c| {
                matches!(
                    c.as_str(),
                    "authz.opal.read"
                        | "platform.opal.read"
                        | "platform.tenant.read"
                        | "platform.tenant.manage"
                )
            });
            if has_global_cap {
                return Ok(());
            }
            if let Some(tid) = requested_tenant {
                let has_tenant_cap = principal.capabilities.iter().any(|c| {
                    matches!(
                        c.as_str(),
                        "authz.policy.read" | "authz.catalog.read" | "tenant.read" | "tenant.manage"
                    )
                });
                if has_tenant_cap && principal.tenant_id.as_deref() == Some(tid.to_string().as_str())
                {
                    return Ok(());
                }
            }
            Err(AuthzError::PolicyDenied {
                policy_name: "opal_data_snapshot".into(),
                reason: "principal lacks permission to read OPAL data snapshot".into(),
            }
            .into())
        }
    }
}

fn matches_configured_opal_token(provided: &str) -> bool {
    for env_key in ["OPAL_DATA_SOURCE_TOKEN", "OPAL_CLIENT_TOKEN"] {
        if let Ok(expected) = std::env::var(env_key) {
            let expected = expected.trim();
            if !expected.is_empty() && constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
                return true;
            }
        }
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn unauthorized(request: &Request) -> Response {
    let metadata = metadata_from_extensions(request.extensions());
    problem_response(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Unauthorized",
        &metadata,
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_behaves_correctly() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"short", b"longer"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn authorizes_opal_token_and_scoped_service_jwt() {
        let tid = Uuid::new_v4();
        assert!(authorize_caller(&OpalAuthCaller::OpalToken, None).is_ok());
        assert!(authorize_caller(&OpalAuthCaller::OpalToken, Some(tid)).is_ok());

        let tenant_principal = ServicePrincipal {
            subject: "svc-tenant".into(),
            signing_key_id: "k1".into(),
            actor_id: None,
            capabilities: vec!["authz.policy.read".into()],
            tenant_id: Some(tid.to_string()),
            revoke_epoch: None,
            issued_at: None,
        };
        assert!(authorize_caller(
            &OpalAuthCaller::ServiceJwt(tenant_principal.clone()),
            Some(tid)
        )
        .is_ok());
        assert!(authorize_caller(&OpalAuthCaller::ServiceJwt(tenant_principal), None).is_err());
    }
}
