//! Admin HTTP handlers for tenant-scoped Data Access Policies (P1.5).
//!
//! Endpoints (mounted under `/admin/v1`):
//! - `GET  /admin/v1/data-access-policies`
//! - `POST /admin/v1/data-access-policies`
//! - `PUT  /admin/v1/data-access-policies/:id`
//! - `POST /admin/v1/data-access-policies/:id/compile`
//! - `POST /admin/v1/data-access-policies/:id/promote`

use std::collections::BTreeMap;

use authz_core::{
    policy_ast::{
        compile_policy_to_rego, ConditionNode, DataAccessPolicyDoc, FieldVisibilityOverride,
        PolicyEffect, PolicyScope,
    },
    AuthzError,
};
use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgRow, Row};
use uuid::Uuid;

use crate::{error::ApiError, middleware::service_auth::ServicePrincipal, state::AppState};

#[derive(Debug, Deserialize)]
pub struct ListDataAccessPoliciesQuery {
    pub tenant_id: Option<Uuid>,
    pub status: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct TenantOptionalQuery {
    pub tenant_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDataAccessPolicyRequest {
    pub tenant_id: Uuid,
    pub name: String,
    pub effect: PolicyEffect,
    #[serde(default)]
    pub applies_to: PolicyScope,
    pub condition_ast: ConditionNode,
    #[serde(default)]
    pub field_visibility_overrides: BTreeMap<String, FieldVisibilityOverride>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateDataAccessPolicyRequest {
    pub tenant_id: Uuid,
    pub expected_version: Option<i32>,
    pub name: String,
    pub effect: PolicyEffect,
    #[serde(default)]
    pub applies_to: PolicyScope,
    pub condition_ast: ConditionNode,
    #[serde(default)]
    pub field_visibility_overrides: BTreeMap<String, FieldVisibilityOverride>,
}

#[derive(Debug, Deserialize)]
pub struct PromoteDataAccessPolicyRequest {
    pub tenant_id: Option<Uuid>,
    /// Target lifecycle state. Defaults to the next promotion stage (`DRAFT -> SHADOW -> ACTIVE`).
    pub target_status: Option<String>,
    pub expected_version: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct DataAccessPolicyResponse {
    pub tenant_id: Uuid,
    pub policy_id: Uuid,
    pub version: i32,
    pub name: String,
    pub effect: String,
    pub status: String,
    pub applies_to: serde_json::Value,
    pub condition_ast: serde_json::Value,
    pub field_visibility_overrides: serde_json::Value,
    pub compiled_rego: String,
    pub created_by: Option<Uuid>,
    pub published_by: Option<Uuid>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CompileDataAccessPolicyResponse {
    pub tenant_id: Uuid,
    pub policy_id: Uuid,
    pub version: i32,
    pub status: String,
    pub compiled_rego: String,
}

/// `GET /admin/v1/data-access-policies`
pub async fn list_policies(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Query(query): Query<ListDataAccessPoliciesQuery>,
) -> Result<Json<Vec<DataAccessPolicyResponse>>, ApiError> {
    let tenant_id = resolve_tenant_id(&principal, query.tenant_id)?;
    require_policy_read(&principal, tenant_id)?;

    if let Some(status) = query.status.as_deref() {
        if !matches!(status, "DRAFT" | "SHADOW" | "ACTIVE" | "ARCHIVED") {
            return Err(invalid_request(
                "status filter must be one of: DRAFT, SHADOW, ACTIVE, ARCHIVED",
            ));
        }
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 200);

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, tenant_id).await?;

    let rows = sqlx::query(
        r#"SELECT tenant_id, policy_id, version, name, effect, status,
                  applies_to, condition_ast, field_visibility_overrides,
                  compiled_rego, created_by, published_by, published_at,
                  created_at, updated_at
           FROM data_access_policies
           WHERE tenant_id = $1
             AND ($2::varchar IS NULL OR status = $2)
           ORDER BY updated_at DESC
           LIMIT $3"#,
    )
    .bind(tenant_id)
    .bind(query.status.as_deref())
    .bind(limit)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let items = rows
        .iter()
        .map(row_to_response)
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    Ok(Json(items))
}

/// `POST /admin/v1/data-access-policies`
pub async fn create_policy(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Json(req): Json<CreateDataAccessPolicyRequest>,
) -> Result<(StatusCode, Json<DataAccessPolicyResponse>), ApiError> {
    require_policy_manage(&principal, req.tenant_id)?;
    let trimmed_name = validate_name(&req.name)?;

    let policy_id = Uuid::new_v4();
    let doc = DataAccessPolicyDoc {
        policy_id: policy_id.to_string(),
        version: 1,
        effect: req.effect,
        applies_to: req.applies_to,
        condition_ast: req.condition_ast,
        field_visibility_overrides: req.field_visibility_overrides,
    };
    let compiled_rego = compile_policy_to_rego(&doc).map_err(AuthzError::from)?;

    let applies_to_json = serde_json::to_value(&doc.applies_to).map_err(AuthzError::from)?;
    let condition_ast_json = serde_json::to_value(&doc.condition_ast).map_err(AuthzError::from)?;
    let overrides_json =
        serde_json::to_value(&doc.field_visibility_overrides).map_err(AuthzError::from)?;
    let actor_uuid = actor_uuid_from_principal(&principal);

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, req.tenant_id).await?;

    let row = sqlx::query(
        r#"INSERT INTO data_access_policies (
               tenant_id, policy_id, version, name, effect, status,
               applies_to, condition_ast, field_visibility_overrides,
               compiled_rego, created_by
           )
           VALUES ($1, $2, 1, $3, $4, 'DRAFT', $5, $6, $7, $8, $9)
           RETURNING tenant_id, policy_id, version, name, effect, status,
                     applies_to, condition_ast, field_visibility_overrides,
                     compiled_rego, created_by, published_by, published_at,
                     created_at, updated_at"#,
    )
    .bind(req.tenant_id)
    .bind(policy_id)
    .bind(trimmed_name)
    .bind(doc.effect.as_str())
    .bind(&applies_to_json)
    .bind(&condition_ast_json)
    .bind(&overrides_json)
    .bind(&compiled_rego)
    .bind(actor_uuid)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(row_to_response(&row)?)))
}

/// `PUT /admin/v1/data-access-policies/:id`
pub async fn update_policy(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path(policy_id): Path<Uuid>,
    Json(req): Json<UpdateDataAccessPolicyRequest>,
) -> Result<Json<DataAccessPolicyResponse>, ApiError> {
    require_policy_manage(&principal, req.tenant_id)?;
    let trimmed_name = validate_name(&req.name)?;

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, req.tenant_id).await?;

    let existing = sqlx::query(
        r#"SELECT version, status
           FROM data_access_policies
           WHERE tenant_id = $1 AND policy_id = $2
           FOR UPDATE"#,
    )
    .bind(req.tenant_id)
    .bind(policy_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthzError::PolicyNotFound { policy_id })?;

    let current_version: i32 = existing.try_get("version")?;
    let current_status: String = existing.try_get("status")?;

    if !matches!(current_status.as_str(), "DRAFT" | "SHADOW") {
        return Err(AuthzError::InvalidPolicyState {
            version_id: policy_id,
            expected_state: "DRAFT or SHADOW",
        }
        .into());
    }
    if let Some(expected) = req.expected_version {
        if expected != current_version {
            return Err(AuthzError::VersionConflict {
                entity: "data_access_policy",
                entity_id: policy_id,
                expected_version: i64::from(expected),
                actual_version: i64::from(current_version),
            }
            .into());
        }
    }

    let next_version = current_version.checked_add(1).ok_or_else(|| {
        AuthzError::Internal("data access policy version overflow".to_owned())
    })?;

    let doc = DataAccessPolicyDoc {
        policy_id: policy_id.to_string(),
        version: next_version as u32,
        effect: req.effect,
        applies_to: req.applies_to,
        condition_ast: req.condition_ast,
        field_visibility_overrides: req.field_visibility_overrides,
    };
    let compiled_rego = compile_policy_to_rego(&doc).map_err(AuthzError::from)?;

    let applies_to_json = serde_json::to_value(&doc.applies_to).map_err(AuthzError::from)?;
    let condition_ast_json = serde_json::to_value(&doc.condition_ast).map_err(AuthzError::from)?;
    let overrides_json =
        serde_json::to_value(&doc.field_visibility_overrides).map_err(AuthzError::from)?;

    let row = sqlx::query(
        r#"UPDATE data_access_policies
           SET version = $3,
               name = $4,
               effect = $5,
               applies_to = $6,
               condition_ast = $7,
               field_visibility_overrides = $8,
               compiled_rego = $9
           WHERE tenant_id = $1 AND policy_id = $2
           RETURNING tenant_id, policy_id, version, name, effect, status,
                     applies_to, condition_ast, field_visibility_overrides,
                     compiled_rego, created_by, published_by, published_at,
                     created_at, updated_at"#,
    )
    .bind(req.tenant_id)
    .bind(policy_id)
    .bind(next_version)
    .bind(trimmed_name)
    .bind(doc.effect.as_str())
    .bind(&applies_to_json)
    .bind(&condition_ast_json)
    .bind(&overrides_json)
    .bind(&compiled_rego)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(Json(row_to_response(&row)?))
}

/// `POST /admin/v1/data-access-policies/:id/compile`
pub async fn compile_policy(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path(policy_id): Path<Uuid>,
    Query(query): Query<TenantOptionalQuery>,
) -> Result<Json<CompileDataAccessPolicyResponse>, ApiError> {
    let tenant_id = resolve_tenant_id(&principal, query.tenant_id)?;
    require_policy_manage(&principal, tenant_id)?;

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, tenant_id).await?;

    let row = sqlx::query(
        r#"SELECT version, effect, status, applies_to, condition_ast, field_visibility_overrides
           FROM data_access_policies
           WHERE tenant_id = $1 AND policy_id = $2
           FOR UPDATE"#,
    )
    .bind(tenant_id)
    .bind(policy_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthzError::PolicyNotFound { policy_id })?;

    let version: i32 = row.try_get("version")?;
    let status: String = row.try_get("status")?;
    let doc = row_to_policy_doc(policy_id, &row)?;
    let compiled_rego = compile_policy_to_rego(&doc).map_err(AuthzError::from)?;

    sqlx::query(
        r#"UPDATE data_access_policies
           SET compiled_rego = $3
           WHERE tenant_id = $1 AND policy_id = $2"#,
    )
    .bind(tenant_id)
    .bind(policy_id)
    .bind(&compiled_rego)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(Json(CompileDataAccessPolicyResponse {
        tenant_id,
        policy_id,
        version,
        status,
        compiled_rego,
    }))
}

/// `POST /admin/v1/data-access-policies/:id/promote`
///
/// Enforces staged lifecycle promotion: `DRAFT -> SHADOW -> ACTIVE` (and optional archival to `ARCHIVED`).
pub async fn promote_policy(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path(policy_id): Path<Uuid>,
    Json(req): Json<PromoteDataAccessPolicyRequest>,
) -> Result<Json<DataAccessPolicyResponse>, ApiError> {
    let tenant_id = resolve_tenant_id(&principal, req.tenant_id)?;
    require_policy_manage(&principal, tenant_id)?;

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, tenant_id).await?;

    let row = sqlx::query(
        r#"SELECT version, effect, status, applies_to, condition_ast, field_visibility_overrides
           FROM data_access_policies
           WHERE tenant_id = $1 AND policy_id = $2
           FOR UPDATE"#,
    )
    .bind(tenant_id)
    .bind(policy_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthzError::PolicyNotFound { policy_id })?;

    let current_version: i32 = row.try_get("version")?;
    let current_status: String = row.try_get("status")?;

    if let Some(expected) = req.expected_version {
        if expected != current_version {
            return Err(AuthzError::VersionConflict {
                entity: "data_access_policy",
                entity_id: policy_id,
                expected_version: i64::from(expected),
                actual_version: i64::from(current_version),
            }
            .into());
        }
    }

    let next_status = resolve_next_status(&current_status, req.target_status.as_deref())?;

    // Re-validate and compile AST before promotion (fail-closed).
    let doc = row_to_policy_doc(policy_id, &row)?;
    let compiled_rego = compile_policy_to_rego(&doc).map_err(AuthzError::from)?;
    let actor_uuid = actor_uuid_from_principal(&principal);

    let updated_row = if next_status == "ACTIVE" {
        let updated = sqlx::query(
            r#"UPDATE data_access_policies
               SET status = 'ACTIVE',
                   compiled_rego = $3,
                   published_by = $4,
                   published_at = now()
               WHERE tenant_id = $1 AND policy_id = $2
               RETURNING tenant_id, policy_id, version, name, effect, status,
                         applies_to, condition_ast, field_visibility_overrides,
                         compiled_rego, created_by, published_by, published_at,
                         created_at, updated_at"#,
        )
        .bind(tenant_id)
        .bind(policy_id)
        .bind(&compiled_rego)
        .bind(actor_uuid)
        .fetch_one(&mut *tx)
        .await?;

        // Bump tenant authz_epoch so OPAL / evaluators observe policy activation.
        sqlx::query("UPDATE tenant SET authz_epoch = authz_epoch + 1 WHERE id = $1")
            .bind(tenant_id)
            .execute(&mut *tx)
            .await?;

        updated
    } else {
        let updated = sqlx::query(
            r#"UPDATE data_access_policies
               SET status = $3,
                   compiled_rego = $4
               WHERE tenant_id = $1 AND policy_id = $2
               RETURNING tenant_id, policy_id, version, name, effect, status,
                         applies_to, condition_ast, field_visibility_overrides,
                         compiled_rego, created_by, published_by, published_at,
                         created_at, updated_at"#,
        )
        .bind(tenant_id)
        .bind(policy_id)
        .bind(next_status)
        .bind(&compiled_rego)
        .fetch_one(&mut *tx)
        .await?;

        if next_status == "SHADOW" || next_status == "ARCHIVED" {
            sqlx::query("UPDATE tenant SET authz_epoch = authz_epoch + 1 WHERE id = $1")
                .bind(tenant_id)
                .execute(&mut *tx)
                .await?;
        }

        updated
    };

    tx.commit().await?;

    Ok(Json(row_to_response(&updated_row)?))
}

fn resolve_next_status(
    current: &str,
    requested: Option<&str>,
) -> Result<&'static str, ApiError> {
    match (current, requested) {
        ("DRAFT", None) | ("DRAFT", Some("SHADOW")) => Ok("SHADOW"),
        ("SHADOW", None) | ("SHADOW", Some("ACTIVE")) => Ok("ACTIVE"),
        ("DRAFT", Some("ARCHIVED"))
        | ("SHADOW", Some("ARCHIVED"))
        | ("ACTIVE", Some("ARCHIVED")) => Ok("ARCHIVED"),
        ("DRAFT", Some("ACTIVE")) => Err(invalid_request(
            "invalid transition DRAFT -> ACTIVE: policy must be promoted through SHADOW first",
        )),
        ("ACTIVE", None) => Err(invalid_request(
            "policy is already ACTIVE; specify target_status='ARCHIVED' to archive",
        )),
        ("ARCHIVED", _) => Err(invalid_request("ARCHIVED policies cannot be promoted")),
        (_, Some(other)) => Err(invalid_request(&format!(
            "unsupported transition {current} -> {other}"
        ))),
        _ => Err(invalid_request(&format!(
            "policy in status '{current}' cannot be promoted"
        ))),
    }
}

fn row_to_policy_doc(policy_id: Uuid, row: &PgRow) -> Result<DataAccessPolicyDoc, ApiError> {
    let version: i32 = row.try_get("version")?;
    let effect_str: String = row.try_get("effect")?;
    let applies_to_val: serde_json::Value = row.try_get("applies_to")?;
    let condition_ast_val: serde_json::Value = row.try_get("condition_ast")?;
    let overrides_val: serde_json::Value = row.try_get("field_visibility_overrides")?;

    let effect = match effect_str.as_str() {
        "ALLOW" => PolicyEffect::Allow,
        "DENY" => PolicyEffect::Deny,
        other => {
            return Err(AuthzError::InvalidConditionExpr {
                reason: format!("invalid stored policy effect '{other}'"),
            }
            .into());
        }
    };
    let applies_to: PolicyScope = serde_json::from_value(applies_to_val).map_err(|e| {
        AuthzError::InvalidConditionExpr {
            reason: format!("invalid stored applies_to: {e}"),
        }
    })?;
    let condition_ast: ConditionNode = serde_json::from_value(condition_ast_val).map_err(|e| {
        AuthzError::InvalidConditionExpr {
            reason: format!("invalid stored condition_ast: {e}"),
        }
    })?;
    let field_visibility_overrides: BTreeMap<String, FieldVisibilityOverride> =
        serde_json::from_value(overrides_val).map_err(|e| AuthzError::InvalidConditionExpr {
            reason: format!("invalid stored field_visibility_overrides: {e}"),
        })?;

    Ok(DataAccessPolicyDoc {
        policy_id: policy_id.to_string(),
        version: u32::try_from(version).unwrap_or(1),
        effect,
        applies_to,
        condition_ast,
        field_visibility_overrides,
    })
}

fn row_to_response(row: &PgRow) -> Result<DataAccessPolicyResponse, sqlx::Error> {
    Ok(DataAccessPolicyResponse {
        tenant_id: row.try_get("tenant_id")?,
        policy_id: row.try_get("policy_id")?,
        version: row.try_get("version")?,
        name: row.try_get("name")?,
        effect: row.try_get("effect")?,
        status: row.try_get("status")?,
        applies_to: row.try_get("applies_to")?,
        condition_ast: row.try_get("condition_ast")?,
        field_visibility_overrides: row.try_get("field_visibility_overrides")?,
        compiled_rego: row.try_get("compiled_rego")?,
        created_by: row.try_get("created_by")?,
        published_by: row.try_get("published_by")?,
        published_at: row.try_get("published_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn set_rls_tenant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('app.current_tenant', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn resolve_tenant_id(
    principal: &ServicePrincipal,
    requested: Option<Uuid>,
) -> Result<Uuid, ApiError> {
    match (requested, principal.tenant_id.as_deref()) {
        (Some(id), _) => Ok(id),
        (None, Some(claim)) => Uuid::parse_str(claim)
            .map_err(|_| invalid_request("principal tenant_id claim is not a valid UUID")),
        (None, None) => Err(invalid_request("tenant_id is required")),
    }
}

fn require_policy_read(principal: &ServicePrincipal, tenant_id: Uuid) -> Result<(), ApiError> {
    let is_platform = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "platform.tenant.read" | "platform.tenant.manage" | "platform.policy.read"
        )
    });
    if is_platform {
        return Ok(());
    }
    let has_cap = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "authz.policy.read"
                | "authz.policy.manage"
                | "authz.catalog.read"
                | "authz.catalog.write"
                | "tenant.read"
                | "tenant.manage"
        )
    });
    if !has_cap || principal.tenant_id.as_deref() != Some(tenant_id.to_string().as_str()) {
        return Err(AuthzError::PolicyDenied {
            policy_name: "data_access_policy_read".into(),
            reason: format!("principal lacks data access policy read permission for tenant {tenant_id}"),
        }
        .into());
    }
    Ok(())
}

fn require_policy_manage(principal: &ServicePrincipal, tenant_id: Uuid) -> Result<(), ApiError> {
    let is_platform = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "platform.tenant.manage" | "platform.policy.manage"
        )
    });
    if is_platform {
        return Ok(());
    }
    let has_cap = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "authz.policy.manage" | "authz.catalog.write" | "tenant.manage"
        )
    });
    if !has_cap || principal.tenant_id.as_deref() != Some(tenant_id.to_string().as_str()) {
        return Err(AuthzError::PolicyDenied {
            policy_name: "data_access_policy_manage".into(),
            reason: format!("principal lacks data access policy manage permission for tenant {tenant_id}"),
        }
        .into());
    }
    Ok(())
}

fn actor_uuid_from_principal(principal: &ServicePrincipal) -> Option<Uuid> {
    principal
        .actor_id
        .as_deref()
        .and_then(|s| Uuid::parse_str(s).ok())
        .or_else(|| Uuid::parse_str(&principal.subject).ok())
}

fn validate_name(name: &str) -> Result<&str, ApiError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return Err(invalid_request("policy name must be 1..=200 bytes"));
    }
    Ok(trimmed)
}

fn invalid_request(reason: &str) -> ApiError {
    AuthzError::InvalidRequest {
        reason: reason.to_owned(),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_staged_promotion_transitions() {
        assert_eq!(resolve_next_status("DRAFT", None).ok(), Some("SHADOW"));
        assert_eq!(
            resolve_next_status("DRAFT", Some("SHADOW")).ok(),
            Some("SHADOW")
        );
        assert_eq!(resolve_next_status("SHADOW", None).ok(), Some("ACTIVE"));
        assert_eq!(
            resolve_next_status("SHADOW", Some("ACTIVE")).ok(),
            Some("ACTIVE")
        );
        assert_eq!(
            resolve_next_status("ACTIVE", Some("ARCHIVED")).ok(),
            Some("ARCHIVED")
        );
        assert!(resolve_next_status("DRAFT", Some("ACTIVE")).is_err());
        assert!(resolve_next_status("ARCHIVED", Some("ACTIVE")).is_err());
    }
}
