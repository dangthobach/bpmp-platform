//! Effective Permissions, User Sessions, Password Reset Audit, RBAC Directory & User UI Preferences (P1).

use crate::{
    error::ApiError,
    middleware::service_auth::ServicePrincipal,
    state::AppState,
};
use authz_core::AuthzError;
use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct TenantQuery {
    pub tenant_id: Uuid,
}

fn require_cap(
    principal: &ServicePrincipal,
    tenant_id: Uuid,
    accepted_caps: &[&str],
) -> Result<(), ApiError> {
    let matches_tenant = principal.tenant_id.as_deref() == Some(tenant_id.to_string().as_str());
    let has_cap = accepted_caps
        .iter()
        .any(|cap| principal.capabilities.iter().any(|c| c == cap));
    if !matches_tenant || !has_cap {
        return Err(AuthzError::PolicyDenied {
            policy_name: accepted_caps.first().copied().unwrap_or("authz").into(),
            reason: format!(
                "principal lacks required capability {:?} for tenant {tenant_id}",
                accepted_caps
            ),
        }
        .into());
    }
    Ok(())
}

// ─── Effective Permissions for a User (including Role Inheritance) ───────────

#[derive(Debug, Serialize)]
pub struct EffectivePermissionItem {
    pub permission_id: Uuid,
    pub code: String,
    pub resource_type: String,
    pub action: String,
    pub scope: String,
    pub via_roles: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct EffectivePermissionsResponse {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub direct_roles: Vec<String>,
    pub effective_roles: Vec<String>,
    pub permissions: Vec<EffectivePermissionItem>,
}

pub async fn get_user_effective_permissions(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path(user_id): Path<Uuid>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<EffectivePermissionsResponse>, ApiError> {
    require_cap(
        &principal,
        query.tenant_id,
        &[
            "identity.permissions.read",
            "identity.user.read",
            "authz.catalog.read",
        ],
    )?;

    let user_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_account WHERE id = $1 AND tenant_id = $2 AND NOT is_deleted)",
    )
    .bind(user_id)
    .bind(query.tenant_id)
    .fetch_one(&state.pool)
    .await?;

    if !user_exists {
        return Err(AuthzError::UserNotFound {
            user_id,
            tenant_id: query.tenant_id,
        }
        .into());
    }

    let role_rows = sqlx::query(
        r#"WITH RECURSIVE role_tree AS (
               SELECT r.id, r.code, r.parent_role_id, true AS is_direct, 0 AS depth
               FROM user_role ur
               JOIN role r ON r.id = ur.role_id
                 AND r.tenant_id = ur.tenant_id
                 AND NOT r.is_deleted
               WHERE ur.tenant_id = $1
                 AND ur.user_id = $2
                 AND NOT ur.is_deleted
                 AND ur.resource_scope_id IS NULL
                 AND (ur.expires_at IS NULL OR ur.expires_at > now())
               UNION ALL
               SELECT parent.id, parent.code, parent.parent_role_id, false AS is_direct, rt.depth + 1
               FROM role_tree rt
               JOIN role parent ON parent.id = rt.parent_role_id
                 AND parent.tenant_id = $1
                 AND NOT parent.is_deleted
               WHERE rt.depth < 16
           )
           SELECT DISTINCT code, bool_or(is_direct) AS is_direct
           FROM role_tree
           GROUP BY code
           ORDER BY code"#,
    )
    .bind(query.tenant_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;

    let mut direct_roles = Vec::new();
    let mut effective_roles = Vec::new();
    for row in role_rows {
        let code: String = row.try_get("code")?;
        let is_direct: bool = row.try_get("is_direct")?;
        if is_direct {
            direct_roles.push(code.clone());
        }
        effective_roles.push(code);
    }

    let perm_rows = sqlx::query(
        r#"WITH RECURSIVE role_tree AS (
               SELECT r.id, r.code, r.parent_role_id, 0 AS depth
               FROM user_role ur
               JOIN role r ON r.id = ur.role_id
                 AND r.tenant_id = ur.tenant_id
                 AND NOT r.is_deleted
               WHERE ur.tenant_id = $1
                 AND ur.user_id = $2
                 AND NOT ur.is_deleted
                 AND ur.resource_scope_id IS NULL
                 AND (ur.expires_at IS NULL OR ur.expires_at > now())
               UNION ALL
               SELECT parent.id, parent.code, parent.parent_role_id, rt.depth + 1
               FROM role_tree rt
               JOIN role parent ON parent.id = rt.parent_role_id
                 AND parent.tenant_id = $1
                 AND NOT parent.is_deleted
               WHERE rt.depth < 16
           )
           SELECT p.id, p.code, p.resource_type, p.action, p.scope,
                  array_agg(DISTINCT rt.code ORDER BY rt.code) AS via_roles
           FROM role_tree rt
           JOIN role_permission rp ON rp.role_id = rt.id AND NOT rp.is_deleted
           JOIN permission p ON p.id = rp.permission_id
             AND p.tenant_id = $1
             AND NOT p.is_deleted
           GROUP BY p.id, p.code, p.resource_type, p.action, p.scope
           ORDER BY p.code"#,
    )
    .bind(query.tenant_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;

    let mut permissions = Vec::with_capacity(perm_rows.len());
    for row in perm_rows {
        permissions.push(EffectivePermissionItem {
            permission_id: row.try_get("id")?,
            code: row.try_get("code")?,
            resource_type: row.try_get("resource_type")?,
            action: row.try_get("action")?,
            scope: row.try_get("scope")?,
            via_roles: row.try_get("via_roles")?,
        });
    }

    Ok(Json(EffectivePermissionsResponse {
        tenant_id: query.tenant_id,
        user_id,
        direct_roles,
        effective_roles,
        permissions,
    }))
}

// ─── List Tenant Permissions & Resource Types (IAM Console Tabs) ─────────────

#[derive(Debug, Serialize)]
pub struct PermissionDirectoryEntry {
    pub id: Uuid,
    pub code: String,
    pub resource_type: String,
    pub action: String,
    pub scope: String,
}

#[derive(Debug, Serialize)]
pub struct ResourceTypeDirectoryEntry {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub schema_def: JsonValue,
}

pub async fn list_permissions(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<Vec<PermissionDirectoryEntry>>, ApiError> {
    require_cap(
        &principal,
        query.tenant_id,
        &["authz.catalog.read", "identity.user.read", "identity.permissions.read"],
    )?;

    let rows = sqlx::query(
        r#"SELECT id, code, resource_type, action, scope
           FROM permission
           WHERE tenant_id = $1 AND NOT is_deleted
           ORDER BY code"#,
    )
    .bind(query.tenant_id)
    .fetch_all(&state.pool)
    .await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(PermissionDirectoryEntry {
            id: row.try_get("id")?,
            code: row.try_get("code")?,
            resource_type: row.try_get("resource_type")?,
            action: row.try_get("action")?,
            scope: row.try_get("scope")?,
        });
    }
    Ok(Json(items))
}

pub async fn list_resources(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<Vec<ResourceTypeDirectoryEntry>>, ApiError> {
    require_cap(
        &principal,
        query.tenant_id,
        &["authz.catalog.read", "identity.user.read"],
    )?;

    let rows = sqlx::query(
        r#"SELECT id, code, name, schema_def
           FROM resource_type
           WHERE tenant_id = $1 AND NOT is_deleted
           ORDER BY code"#,
    )
    .bind(query.tenant_id)
    .fetch_all(&state.pool)
    .await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(ResourceTypeDirectoryEntry {
            id: row.try_get("id")?,
            code: row.try_get("code")?,
            name: row.try_get("name")?,
            schema_def: row.try_get("schema_def")?,
        });
    }
    Ok(Json(items))
}

// ─── User Active Sessions & Revocation ───────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct UserSessionEntry {
    pub id: Uuid,
    pub device_label: String,
    pub ip_address: String,
    pub location_label: String,
    pub mfa_verified: bool,
    pub created_at_epoch_ms: u64,
    pub last_active_at_epoch_ms: u64,
    pub expires_at_epoch_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct UserSessionsResponse {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub sessions: Vec<UserSessionEntry>,
}

pub async fn list_user_sessions(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path(user_id): Path<Uuid>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<UserSessionsResponse>, ApiError> {
    require_cap(
        &principal,
        query.tenant_id,
        &["identity.session.read", "identity.user.read"],
    )?;

    let rows = sqlx::query(
        r#"SELECT id, device_label, ip_address, location_label, mfa_verified,
                  created_at, last_active_at, expires_at
           FROM user_session_registry
           WHERE tenant_id = $1
             AND user_id = $2
             AND revoked_at IS NULL
             AND expires_at > now()
           ORDER BY last_active_at DESC
           LIMIT 50"#,
    )
    .bind(query.tenant_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;

    let mut sessions = Vec::with_capacity(rows.len());
    for row in rows {
        sessions.push(UserSessionEntry {
            id: row.try_get("id")?,
            device_label: row.try_get("device_label")?,
            ip_address: row.try_get("ip_address")?,
            location_label: row.try_get("location_label")?,
            mfa_verified: row.try_get("mfa_verified")?,
            created_at_epoch_ms: row
                .try_get::<chrono::DateTime<chrono::Utc>, _>("created_at")?
                .timestamp_millis()
                .max(0) as u64,
            last_active_at_epoch_ms: row
                .try_get::<chrono::DateTime<chrono::Utc>, _>("last_active_at")?
                .timestamp_millis()
                .max(0) as u64,
            expires_at_epoch_ms: row
                .try_get::<chrono::DateTime<chrono::Utc>, _>("expires_at")?
                .timestamp_millis()
                .max(0) as u64,
        });
    }

    Ok(Json(UserSessionsResponse {
        tenant_id: query.tenant_id,
        user_id,
        sessions,
    }))
}

pub async fn revoke_user_session(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path((user_id, session_id)): Path<(Uuid, Uuid)>,
    Query(query): Query<TenantQuery>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    require_cap(
        &principal,
        query.tenant_id,
        &["identity.session.revoke", "authz.revoke"],
    )?;

    let actor_uuid = principal
        .actor_id
        .as_deref()
        .and_then(|v| Uuid::parse_str(v).ok());

    let res = sqlx::query(
        r#"UPDATE user_session_registry
           SET revoked_at = now(), revoked_by = $4
           WHERE id = $1 AND tenant_id = $2 AND user_id = $3 AND revoked_at IS NULL"#,
    )
    .bind(session_id)
    .bind(query.tenant_id)
    .bind(user_id)
    .bind(actor_uuid)
    .execute(&state.pool)
    .await?;

    Ok((
        StatusCode::OK,
        Json(serde_json::json!({
            "session_id": session_id,
            "user_id": user_id,
            "revoked": res.rows_affected() > 0
        })),
    ))
}

// ─── Password Reset Audit / IdP Dispatch ─────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub tenant_id: Uuid,
    #[serde(default = "default_reset_mode")]
    pub mode: String,
    #[serde(default)]
    pub reason: String,
}

fn default_reset_mode() -> String {
    "EMAIL_LINK".to_owned()
}

#[derive(Debug, Serialize)]
pub struct ResetPasswordResponse {
    pub request_id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub mode: String,
    pub status: String,
    pub created_at_epoch_ms: u64,
}

pub async fn reset_user_password(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Path(user_id): Path<Uuid>,
    Json(payload): Json<ResetPasswordRequest>,
) -> Result<(StatusCode, Json<ResetPasswordResponse>), ApiError> {
    require_cap(
        &principal,
        payload.tenant_id,
        &["identity.password.reset", "identity.profile.manage"],
    )?;

    if !matches!(
        payload.mode.as_str(),
        "EMAIL_LINK" | "TEMPORARY_PASSWORD" | "FORCE_UPDATE_ON_LOGIN"
    ) {
        return Err(AuthzError::InvalidRequest {
            reason: "mode must be EMAIL_LINK, TEMPORARY_PASSWORD, or FORCE_UPDATE_ON_LOGIN".into(),
        }
        .into());
    }

    let user_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_account WHERE id = $1 AND tenant_id = $2 AND NOT is_deleted)",
    )
    .bind(user_id)
    .bind(payload.tenant_id)
    .fetch_one(&state.pool)
    .await?;

    if !user_exists {
        return Err(AuthzError::UserNotFound {
            user_id,
            tenant_id: payload.tenant_id,
        }
        .into());
    }

    let requested_by = principal
        .actor_id
        .as_deref()
        .unwrap_or(&principal.subject)
        .to_owned();

    let row = sqlx::query(
        r#"INSERT INTO user_password_reset_audit (tenant_id, user_id, requested_by, mode, reason, status)
           VALUES ($1, $2, $3, $4, $5, 'DISPATCHED')
           RETURNING id, created_at"#,
    )
    .bind(payload.tenant_id)
    .bind(user_id)
    .bind(&requested_by)
    .bind(&payload.mode)
    .bind(&payload.reason)
    .fetch_one(&state.pool)
    .await?;

    let req_id: Uuid = row.try_get("id")?;
    let created_at: chrono::DateTime<chrono::Utc> = row.try_get("created_at")?;

    Ok((
        StatusCode::ACCEPTED,
        Json(ResetPasswordResponse {
            request_id: req_id,
            tenant_id: payload.tenant_id,
            user_id,
            mode: payload.mode,
            status: "DISPATCHED".to_owned(),
            created_at_epoch_ms: created_at.timestamp_millis().max(0) as u64,
        }),
    ))
}

// ─── User UI Preferences (/admin/v1/me/preferences) ──────────────────────────

#[derive(Debug, Serialize, Deserialize)]
pub struct UserPreferencesPayload {
    pub tenant_id: Option<Uuid>,
    pub pinned_nav_ids: Vec<String>,
    #[serde(default)]
    pub recent_nav_visits: Vec<JsonValue>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_locale")]
    pub locale: String,
    #[serde(default)]
    pub extra: JsonValue,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

fn default_theme() -> String {
    "light".to_owned()
}

fn default_locale() -> String {
    "vi".to_owned()
}

#[derive(Debug, Serialize)]
pub struct UserPreferencesResponse {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub pinned_nav_ids: Vec<String>,
    pub recent_nav_visits: Vec<JsonValue>,
    pub sidebar_collapsed: bool,
    pub theme: String,
    pub locale: String,
    pub extra: JsonValue,
    pub version: i64,
}

fn extract_self_actor(principal: &ServicePrincipal) -> Result<Uuid, ApiError> {
    principal
        .actor_id
        .as_deref()
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(|| {
            AuthzError::PolicyDenied {
                policy_name: "user_preferences".into(),
                reason: "actor_id is required for self preferences".into(),
            }
            .into()
        })
}

pub async fn get_my_preferences(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Query(query): Query<TenantQuery>,
) -> Result<Json<UserPreferencesResponse>, ApiError> {
    require_cap(&principal, query.tenant_id, &["user.preferences.read"])?;
    let user_id = extract_self_actor(&principal)?;

    let row = sqlx::query(
        r#"SELECT pinned_nav_ids, recent_nav_visits, sidebar_collapsed, theme, locale, extra, version
           FROM user_ui_preference
           WHERE tenant_id = $1 AND user_id = $2"#,
    )
    .bind(query.tenant_id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?;

    if let Some(row) = row {
        let pinned_json: JsonValue = row.try_get("pinned_nav_ids")?;
        let recent_json: JsonValue = row.try_get("recent_nav_visits")?;
        let pinned_nav_ids: Vec<String> =
            serde_json::from_value(pinned_json).unwrap_or_default();
        let recent_nav_visits: Vec<JsonValue> =
            serde_json::from_value(recent_json).unwrap_or_default();
        return Ok(Json(UserPreferencesResponse {
            tenant_id: query.tenant_id,
            user_id,
            pinned_nav_ids,
            recent_nav_visits,
            sidebar_collapsed: row.try_get("sidebar_collapsed")?,
            theme: row.try_get("theme")?,
            locale: row.try_get("locale")?,
            extra: row.try_get("extra")?,
            version: row.try_get("version")?,
        }));
    }

    Ok(Json(UserPreferencesResponse {
        tenant_id: query.tenant_id,
        user_id,
        pinned_nav_ids: vec!["nav-create-case".into(), "nav-tasklist".into()],
        recent_nav_visits: vec![],
        sidebar_collapsed: false,
        theme: "light".into(),
        locale: "vi".into(),
        extra: serde_json::json!({}),
        version: 0,
    }))
}

pub async fn put_my_preferences(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Query(query): Query<TenantQuery>,
    Json(payload): Json<UserPreferencesPayload>,
) -> Result<Json<UserPreferencesResponse>, ApiError> {
    let tenant_id = payload.tenant_id.unwrap_or(query.tenant_id);
    require_cap(&principal, tenant_id, &["user.preferences.write"])?;
    let user_id = extract_self_actor(&principal)?;

    if !matches!(payload.theme.as_str(), "light" | "dark" | "system") {
        return Err(AuthzError::InvalidRequest {
            reason: "theme must be light, dark, or system".into(),
        }
        .into());
    }
    if payload.pinned_nav_ids.len() > 24 || payload.recent_nav_visits.len() > 20 {
        return Err(AuthzError::InvalidRequest {
            reason: "preferences exceed maximum item bounds".into(),
        }
        .into());
    }

    let pinned_json = serde_json::to_value(&payload.pinned_nav_ids).unwrap_or_default();
    let recent_json = serde_json::to_value(&payload.recent_nav_visits).unwrap_or_default();
    let extra_json = if payload.extra.is_object() {
        payload.extra
    } else {
        serde_json::json!({})
    };

    let row = sqlx::query(
        r#"INSERT INTO user_ui_preference
               (tenant_id, user_id, pinned_nav_ids, recent_nav_visits, sidebar_collapsed, theme, locale, extra, version)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1)
           ON CONFLICT (tenant_id, user_id) DO UPDATE
           SET pinned_nav_ids    = EXCLUDED.pinned_nav_ids,
               recent_nav_visits = EXCLUDED.recent_nav_visits,
               sidebar_collapsed = EXCLUDED.sidebar_collapsed,
               theme             = EXCLUDED.theme,
               locale            = EXCLUDED.locale,
               extra             = EXCLUDED.extra,
               version           = user_ui_preference.version + 1
           RETURNING version"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(&pinned_json)
    .bind(&recent_json)
    .bind(payload.sidebar_collapsed)
    .bind(&payload.theme)
    .bind(&payload.locale)
    .bind(&extra_json)
    .fetch_one(&state.pool)
    .await?;

    let version: i64 = row.try_get("version")?;

    Ok(Json(UserPreferencesResponse {
        tenant_id,
        user_id,
        pinned_nav_ids: payload.pinned_nav_ids,
        recent_nav_visits: payload.recent_nav_visits,
        sidebar_collapsed: payload.sidebar_collapsed,
        theme: payload.theme,
        locale: payload.locale,
        extra: extra_json,
        version,
    }))
}
