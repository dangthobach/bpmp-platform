//! Admin HTTP handlers for JIT Break-Glass Impersonation Sessions (P1.4).
//!
//! Endpoints (mounted under `/admin/v1`):
//! - `GET  /admin/v1/break-glass/sessions`
//! - `POST /admin/v1/break-glass/sessions`
//! - `POST /admin/v1/break-glass/sessions/:session_id/approve`
//! - `POST /admin/v1/break-glass/sessions/:session_id/revoke`
//!
//! Enforces:
//! - Active `platform_staff_accounts` identity with `is_platform_staff = true` and FIDO2 MFA (`require_fido2_mfa = true`)
//! - Ticket-bound (`support_ticket_id`) and reason-bound (`business_reason`) requests
//! - Strict TTL window `5..=60` minutes
//! - Dual control on approval (`approver_id != staff_id`)
//! - Fail-closed `SET LOCAL app.current_tenant` (`set_config(..., true)`) for `FORCE ROW LEVEL SECURITY`
//! - Tamper-evident audit logging via `audit.append_event(...)` with `impersonator_id`
//! - Immediate `tenant.authz_epoch` bump on revocation

use authz_core::AuthzError;
use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgRow, Row};
use uuid::Uuid;

use crate::{
    error::ApiError,
    middleware::{request_id::RequestId, service_auth::ServicePrincipal},
    state::AppState,
};

pub const MIN_BREAK_GLASS_TTL_MINUTES: i32 = 5;
pub const MAX_BREAK_GLASS_TTL_MINUTES: i32 = 60;
const MAX_GRANTED_SCOPES: usize = 32;

#[derive(Debug, Deserialize)]
pub struct CreateBreakGlassSessionRequest {
    pub tenant_id: Uuid,
    /// Platform staff UUID requesting break-glass access. If omitted, derived from JWT `actor_id`/`sub`.
    pub staff_id: Option<Uuid>,
    pub support_ticket_id: String,
    pub business_reason: String,
    #[serde(default = "default_access_mode")]
    pub access_mode: String,
    #[serde(default)]
    pub granted_scopes: Vec<String>,
    pub target_subject_id: String,
    pub ttl_minutes: i32,
}

fn default_access_mode() -> String {
    "READ_ONLY".to_owned()
}

#[derive(Debug, Deserialize)]
pub struct ApproveBreakGlassSessionRequest {
    pub tenant_id: Option<Uuid>,
    /// Tenant admin UUID approving the session. If omitted, derived from JWT `actor_id`/`sub`.
    pub approver_id: Option<Uuid>,
    /// Optional TTL override in minutes (must stay within 5..=60 and not exceed `created_at + 60m`).
    pub ttl_minutes: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct RevokeBreakGlassSessionRequest {
    pub tenant_id: Option<Uuid>,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListBreakGlassSessionsQuery {
    pub tenant_id: Option<Uuid>,
    pub status: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct BreakGlassSessionResponse {
    pub tenant_id: Uuid,
    pub session_id: Uuid,
    pub staff_id: Uuid,
    pub support_ticket_id: String,
    pub business_reason: String,
    pub access_mode: String,
    pub granted_scopes: Vec<String>,
    pub target_subject_id: String,
    pub tenant_admin_approved_by: Option<Uuid>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct RevokeBreakGlassSessionResponse {
    pub session: BreakGlassSessionResponse,
    pub authz_epoch: i64,
}

/// `POST /admin/v1/break-glass/sessions`
pub async fn create_session(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    request_id: Option<Extension<RequestId>>,
    Json(req): Json<CreateBreakGlassSessionRequest>,
) -> Result<(StatusCode, Json<BreakGlassSessionResponse>), ApiError> {
    require_break_glass_request_cap(&principal)?;

    let staff_id = resolve_actor_uuid(&principal, req.staff_id, "staff_id")?;
    let support_ticket_id = validate_support_ticket_id(&req.support_ticket_id)?;
    let business_reason = validate_business_reason(&req.business_reason)?;
    let target_subject_id = validate_target_subject_id(&req.target_subject_id)?;
    validate_access_mode(&req.access_mode)?;
    validate_ttl_minutes(req.ttl_minutes)?;
    let granted_scopes = validate_granted_scopes(&req.granted_scopes)?;

    let mut tx = state.pool.begin().await?;

    // 1. Validate platform staff account is active, marked platform staff, and FIDO2 MFA enrolled.
    verify_platform_staff_fido2(&mut tx, staff_id).await?;

    // 2. Verify target tenant exists and is active.
    let tenant_active: Option<bool> = sqlx::query_scalar(
        "SELECT is_active FROM tenant WHERE id = $1 AND NOT is_deleted",
    )
    .bind(req.tenant_id)
    .fetch_optional(&mut *tx)
    .await?;
    match tenant_active {
        None => {
            return Err(AuthzError::TenantNotFound {
                tenant_id: req.tenant_id,
            }
            .into());
        }
        Some(false) => {
            return Err(AuthzError::TenantInactive {
                tenant_id: req.tenant_id,
            }
            .into());
        }
        Some(true) => {}
    }

    // 3. Bind transaction-local tenant context for FORCE ROW LEVEL SECURITY + audit.append_event.
    set_rls_tenant(&mut tx, req.tenant_id).await?;

    let session_id = Uuid::new_v4();
    let now = Utc::now();
    let expires_at = now + Duration::minutes(i64::from(req.ttl_minutes));

    let row = sqlx::query(
        r#"INSERT INTO break_glass_sessions (
               tenant_id, session_id, staff_id, support_ticket_id, business_reason,
               access_mode, granted_scopes, target_subject_id, status, created_at, expires_at
           )
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'PENDING_APPROVAL', $9, $10)
           RETURNING tenant_id, session_id, staff_id, support_ticket_id, business_reason,
                     access_mode, granted_scopes, target_subject_id,
                     tenant_admin_approved_by, status, created_at, expires_at, revoked_at"#,
    )
    .bind(req.tenant_id)
    .bind(session_id)
    .bind(staff_id)
    .bind(support_ticket_id)
    .bind(business_reason)
    .bind(&req.access_mode)
    .bind(&granted_scopes)
    .bind(target_subject_id)
    .bind(now)
    .bind(expires_at)
    .fetch_one(&mut *tx)
    .await?;

    let txn_id = txn_id_from_request(request_id.as_ref());
    append_break_glass_audit(
        &mut tx,
        req.tenant_id,
        &txn_id,
        target_subject_id,
        &staff_id.to_string(),
        "break_glass.session.requested",
        session_id,
        "MUTATED",
        serde_json::json!({
            "session_id": session_id,
            "staff_id": staff_id,
            "support_ticket_id": support_ticket_id,
            "access_mode": req.access_mode,
            "granted_scopes": granted_scopes,
            "ttl_minutes": req.ttl_minutes,
            "status": "PENDING_APPROVAL",
        }),
    )
    .await?;

    tx.commit().await?;

    Ok((StatusCode::CREATED, Json(row_to_response(&row)?)))
}

/// `POST /admin/v1/break-glass/sessions/:session_id/approve`
pub async fn approve_session(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    request_id: Option<Extension<RequestId>>,
    Path(session_id): Path<Uuid>,
    Json(req): Json<ApproveBreakGlassSessionRequest>,
) -> Result<Json<BreakGlassSessionResponse>, ApiError> {
    let tenant_id = resolve_tenant_id(&principal, req.tenant_id)?;
    require_tenant_admin_cap(&principal, tenant_id, "break_glass.approve")?;
    let approver_id = resolve_actor_uuid(&principal, req.approver_id, "approver_id")?;

    if let Some(ttl) = req.ttl_minutes {
        validate_ttl_minutes(ttl)?;
    }

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, tenant_id).await?;

    let existing = sqlx::query(
        r#"SELECT staff_id, support_ticket_id, access_mode, granted_scopes,
                  target_subject_id, status, created_at, expires_at
           FROM break_glass_sessions
           WHERE tenant_id = $1 AND session_id = $2
           FOR UPDATE"#,
    )
    .bind(tenant_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthzError::PolicyNotFound {
        policy_id: session_id,
    })?;

    let staff_id: Uuid = existing.try_get("staff_id")?;
    let support_ticket_id: String = existing.try_get("support_ticket_id")?;
    let access_mode: String = existing.try_get("access_mode")?;
    let granted_scopes: Vec<String> = existing.try_get("granted_scopes")?;
    let target_subject_id: String = existing.try_get("target_subject_id")?;
    let status: String = existing.try_get("status")?;
    let created_at: DateTime<Utc> = existing.try_get("created_at")?;
    let existing_expires_at: DateTime<Utc> = existing.try_get("expires_at")?;

    if status != "PENDING_APPROVAL" {
        return Err(AuthzError::InvalidPolicyState {
            version_id: session_id,
            expected_state: "PENDING_APPROVAL",
        }
        .into());
    }

    // Dual control: approver MUST be distinct from requester.
    enforce_dual_control(staff_id, approver_id)?;

    // Re-verify platform staff is still active and FIDO2-enforced at approval time.
    verify_platform_staff_fido2(&mut tx, staff_id).await?;

    let now = Utc::now();
    let new_expires_at = compute_approved_expires_at(
        created_at,
        existing_expires_at,
        now,
        req.ttl_minutes,
    )?;

    let updated = sqlx::query(
        r#"UPDATE break_glass_sessions
           SET status = 'ACTIVE',
               tenant_admin_approved_by = $3,
               expires_at = $4
           WHERE tenant_id = $1 AND session_id = $2
           RETURNING tenant_id, session_id, staff_id, support_ticket_id, business_reason,
                     access_mode, granted_scopes, target_subject_id,
                     tenant_admin_approved_by, status, created_at, expires_at, revoked_at"#,
    )
    .bind(tenant_id)
    .bind(session_id)
    .bind(approver_id)
    .bind(new_expires_at)
    .fetch_one(&mut *tx)
    .await?;

    let txn_id = txn_id_from_request(request_id.as_ref());
    append_break_glass_audit(
        &mut tx,
        tenant_id,
        &txn_id,
        &target_subject_id,
        &staff_id.to_string(),
        "break_glass.session.approved",
        session_id,
        "ALLOW",
        serde_json::json!({
            "session_id": session_id,
            "staff_id": staff_id,
            "approver_id": approver_id,
            "support_ticket_id": support_ticket_id,
            "access_mode": access_mode,
            "granted_scopes": granted_scopes,
            "expires_at": new_expires_at,
            "status": "ACTIVE",
        }),
    )
    .await?;

    tx.commit().await?;

    Ok(Json(row_to_response(&updated)?))
}

/// `POST /admin/v1/break-glass/sessions/:session_id/revoke`
pub async fn revoke_session(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    request_id: Option<Extension<RequestId>>,
    Path(session_id): Path<Uuid>,
    Json(req): Json<RevokeBreakGlassSessionRequest>,
) -> Result<Json<RevokeBreakGlassSessionResponse>, ApiError> {
    let tenant_id = resolve_tenant_id(&principal, req.tenant_id)?;
    require_tenant_admin_cap(&principal, tenant_id, "break_glass.revoke")?;

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, tenant_id).await?;

    let existing = sqlx::query(
        r#"SELECT staff_id, target_subject_id, status
           FROM break_glass_sessions
           WHERE tenant_id = $1 AND session_id = $2
           FOR UPDATE"#,
    )
    .bind(tenant_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AuthzError::PolicyNotFound {
        policy_id: session_id,
    })?;

    let staff_id: Uuid = existing.try_get("staff_id")?;
    let target_subject_id: String = existing.try_get("target_subject_id")?;
    let prev_status: String = existing.try_get("status")?;

    let updated = sqlx::query(
        r#"UPDATE break_glass_sessions
           SET status = 'REVOKED',
               revoked_at = COALESCE(revoked_at, now())
           WHERE tenant_id = $1 AND session_id = $2
           RETURNING tenant_id, session_id, staff_id, support_ticket_id, business_reason,
                     access_mode, granted_scopes, target_subject_id,
                     tenant_admin_approved_by, status, created_at, expires_at, revoked_at"#,
    )
    .bind(tenant_id)
    .bind(session_id)
    .fetch_one(&mut *tx)
    .await?;

    // Immediately bump tenant.authz_epoch to invalidate any cached break-glass credentials.
    let new_epoch: i64 = sqlx::query_scalar(
        "UPDATE tenant SET authz_epoch = authz_epoch + 1 WHERE id = $1 RETURNING authz_epoch",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;

    let revoker_ref = principal
        .actor_id
        .as_deref()
        .unwrap_or(&principal.subject)
        .to_owned();
    let txn_id = txn_id_from_request(request_id.as_ref());
    append_break_glass_audit(
        &mut tx,
        tenant_id,
        &txn_id,
        &target_subject_id,
        &staff_id.to_string(),
        "break_glass.session.revoked",
        session_id,
        "MUTATED",
        serde_json::json!({
            "session_id": session_id,
            "staff_id": staff_id,
            "revoked_by": revoker_ref,
            "previous_status": prev_status,
            "new_authz_epoch": new_epoch,
            "reason": req.reason.as_deref().unwrap_or(""),
        }),
    )
    .await?;

    tx.commit().await?;

    Ok(Json(RevokeBreakGlassSessionResponse {
        session: row_to_response(&updated)?,
        authz_epoch: new_epoch,
    }))
}

/// `GET /admin/v1/break-glass/sessions`
pub async fn list_sessions(
    State(state): State<AppState>,
    Extension(principal): Extension<ServicePrincipal>,
    Query(query): Query<ListBreakGlassSessionsQuery>,
) -> Result<Json<Vec<BreakGlassSessionResponse>>, ApiError> {
    let tenant_id = resolve_tenant_id(&principal, query.tenant_id)?;
    require_tenant_admin_read_cap(&principal, tenant_id)?;

    if let Some(status) = query.status.as_deref() {
        if !matches!(status, "PENDING_APPROVAL" | "ACTIVE" | "EXPIRED" | "REVOKED") {
            return Err(invalid_request(
                "status filter must be one of: PENDING_APPROVAL, ACTIVE, EXPIRED, REVOKED",
            ));
        }
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 200);

    let mut tx = state.pool.begin().await?;
    set_rls_tenant(&mut tx, tenant_id).await?;

    let rows = sqlx::query(
        r#"SELECT tenant_id, session_id, staff_id, support_ticket_id, business_reason,
                  access_mode, granted_scopes, target_subject_id,
                  tenant_admin_approved_by, status, created_at, expires_at, revoked_at
           FROM break_glass_sessions
           WHERE tenant_id = $1
             AND ($2::varchar IS NULL OR status = $2)
           ORDER BY created_at DESC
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

async fn verify_platform_staff_fido2(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    staff_id: Uuid,
) -> Result<(), ApiError> {
    let row = sqlx::query(
        r#"SELECT is_platform_staff, require_fido2_mfa, is_active
           FROM platform_staff_accounts
           WHERE staff_id = $1"#,
    )
    .bind(staff_id)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(row) = row else {
        return Err(AuthzError::PolicyDenied {
            policy_name: "break_glass_platform_staff".into(),
            reason: format!("platform staff account {staff_id} not found"),
        }
        .into());
    };

    let is_platform_staff: bool = row.try_get("is_platform_staff")?;
    let require_fido2_mfa: bool = row.try_get("require_fido2_mfa")?;
    let is_active: bool = row.try_get("is_active")?;

    if !is_active || !is_platform_staff || !require_fido2_mfa {
        return Err(AuthzError::PolicyDenied {
            policy_name: "break_glass_platform_staff".into(),
            reason: "platform staff account must be active with FIDO2 MFA enrolled".into(),
        }
        .into());
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn append_break_glass_audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant_id: Uuid,
    txn_id: &str,
    actor_id: &str,
    impersonator_id: &str,
    action: &str,
    session_id: Uuid,
    decision: &str,
    payload: serde_json::Value,
) -> Result<(), sqlx::Error> {
    let resource_urn = format!("urn:bpmp:authz:break-glass-session:{session_id}");
    sqlx::query(
        "SELECT audit.append_event($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(tenant_id)
    .bind(txn_id)
    .bind(actor_id)
    .bind(impersonator_id)
    .bind(action)
    .bind(&resource_urn)
    .bind(decision)
    .bind(&payload)
    .execute(&mut **tx)
    .await?;
    Ok(())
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

fn enforce_dual_control(staff_id: Uuid, approver_id: Uuid) -> Result<(), ApiError> {
    if staff_id == approver_id {
        return Err(AuthzError::PolicyDenied {
            policy_name: "break_glass_dual_control".into(),
            reason: "dual control violation: approver must be different from requesting staff"
                .into(),
        }
        .into());
    }
    Ok(())
}

fn compute_approved_expires_at(
    created_at: DateTime<Utc>,
    existing_expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
    requested_ttl_minutes: Option<i32>,
) -> Result<DateTime<Utc>, ApiError> {
    let max_allowed_by_schema = created_at + Duration::minutes(i64::from(MAX_BREAK_GLASS_TTL_MINUTES));
    if max_allowed_by_schema <= now {
        return Err(invalid_request(
            "break-glass request has exceeded the 60-minute maximum window since creation",
        ));
    }

    let desired_duration = match requested_ttl_minutes {
        Some(mins) => {
            validate_ttl_minutes(mins)?;
            Duration::minutes(i64::from(mins))
        }
        None => (existing_expires_at - created_at).clamp(
            Duration::minutes(i64::from(MIN_BREAK_GLASS_TTL_MINUTES)),
            Duration::minutes(i64::from(MAX_BREAK_GLASS_TTL_MINUTES)),
        ),
    };

    let candidate = now + desired_duration;
    let clamped = candidate.min(max_allowed_by_schema);
    if clamped <= created_at || clamped <= now {
        return Err(invalid_request(
            "computed break-glass expiration timestamp is no longer valid",
        ));
    }
    Ok(clamped)
}

fn row_to_response(row: &PgRow) -> Result<BreakGlassSessionResponse, sqlx::Error> {
    Ok(BreakGlassSessionResponse {
        tenant_id: row.try_get("tenant_id")?,
        session_id: row.try_get("session_id")?,
        staff_id: row.try_get("staff_id")?,
        support_ticket_id: row.try_get("support_ticket_id")?,
        business_reason: row.try_get("business_reason")?,
        access_mode: row.try_get("access_mode")?,
        granted_scopes: row.try_get("granted_scopes")?,
        target_subject_id: row.try_get("target_subject_id")?,
        tenant_admin_approved_by: row.try_get("tenant_admin_approved_by")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

fn require_break_glass_request_cap(principal: &ServicePrincipal) -> Result<(), ApiError> {
    let has_cap = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "platform.break_glass.request"
                | "platform.break_glass.manage"
                | "platform.tenant.manage"
        )
    });
    if !has_cap {
        return Err(AuthzError::PolicyDenied {
            policy_name: "break_glass_request".into(),
            reason: "principal lacks platform break-glass request capability".into(),
        }
        .into());
    }
    Ok(())
}

fn require_tenant_admin_cap(
    principal: &ServicePrincipal,
    tenant_id: Uuid,
    required_action: &str,
) -> Result<(), ApiError> {
    let is_platform = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "platform.break_glass.manage" | "platform.tenant.manage"
        )
    });
    if is_platform {
        return Ok(());
    }
    let has_tenant_cap = principal.capabilities.iter().any(|c| {
        c == required_action
            || matches!(
                c.as_str(),
                "tenant.break_glass.manage" | "tenant.manage" | "authz.policy.manage"
            )
    });
    if !has_tenant_cap || principal.tenant_id.as_deref() != Some(tenant_id.to_string().as_str()) {
        return Err(AuthzError::PolicyDenied {
            policy_name: required_action.into(),
            reason: format!("principal lacks {required_action} permission for tenant {tenant_id}"),
        }
        .into());
    }
    Ok(())
}

fn require_tenant_admin_read_cap(
    principal: &ServicePrincipal,
    tenant_id: Uuid,
) -> Result<(), ApiError> {
    let is_platform = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "platform.break_glass.read"
                | "platform.break_glass.manage"
                | "platform.tenant.read"
                | "platform.tenant.manage"
        )
    });
    if is_platform {
        return Ok(());
    }
    let has_tenant_cap = principal.capabilities.iter().any(|c| {
        matches!(
            c.as_str(),
            "break_glass.read"
                | "break_glass.approve"
                | "break_glass.revoke"
                | "tenant.break_glass.read"
                | "tenant.break_glass.manage"
                | "tenant.read"
                | "tenant.manage"
        )
    });
    if !has_tenant_cap || principal.tenant_id.as_deref() != Some(tenant_id.to_string().as_str()) {
        return Err(AuthzError::PolicyDenied {
            policy_name: "break_glass_read".into(),
            reason: format!("principal lacks break-glass read permission for tenant {tenant_id}"),
        }
        .into());
    }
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

fn resolve_actor_uuid(
    principal: &ServicePrincipal,
    requested: Option<Uuid>,
    field_name: &str,
) -> Result<Uuid, ApiError> {
    let principal_uuid = principal
        .actor_id
        .as_deref()
        .and_then(|s| Uuid::parse_str(s).ok())
        .or_else(|| Uuid::parse_str(&principal.subject).ok());

    match (requested, principal_uuid) {
        (Some(req_id), Some(p_id)) if req_id != p_id => Err(AuthzError::PolicyDenied {
            policy_name: "break_glass_actor_binding".into(),
            reason: format!("{field_name} does not match authenticated actor identity"),
        }
        .into()),
        (Some(req_id), _) => Ok(req_id),
        (None, Some(p_id)) => Ok(p_id),
        (None, None) => Err(invalid_request(&format!(
            "{field_name} is required when JWT actor_id/sub is not a UUID"
        ))),
    }
}

fn txn_id_from_request(request_id: Option<&Extension<RequestId>>) -> String {
    request_id
        .map(|Extension(id)| id.0.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

fn validate_support_ticket_id(ticket: &str) -> Result<&str, ApiError> {
    let trimmed = ticket.trim();
    if trimmed.len() < 3 || trimmed.len() > 128 {
        return Err(invalid_request(
            "support_ticket_id must be between 3 and 128 characters",
        ));
    }
    Ok(trimmed)
}

fn validate_business_reason(reason: &str) -> Result<&str, ApiError> {
    let trimmed = reason.trim();
    if trimmed.len() < 10 || trimmed.len() > 2000 {
        return Err(invalid_request(
            "business_reason must be between 10 and 2000 characters",
        ));
    }
    Ok(trimmed)
}

fn validate_target_subject_id(subject: &str) -> Result<&str, ApiError> {
    let trimmed = subject.trim();
    if trimmed.is_empty() || trimmed.len() > 200 {
        return Err(invalid_request(
            "target_subject_id must be between 1 and 200 characters",
        ));
    }
    Ok(trimmed)
}

fn validate_access_mode(mode: &str) -> Result<(), ApiError> {
    if !matches!(mode, "READ_ONLY" | "LIMITED_WRITE") {
        return Err(invalid_request(
            "access_mode must be 'READ_ONLY' or 'LIMITED_WRITE'",
        ));
    }
    Ok(())
}

fn validate_ttl_minutes(ttl: i32) -> Result<(), ApiError> {
    if !(MIN_BREAK_GLASS_TTL_MINUTES..=MAX_BREAK_GLASS_TTL_MINUTES).contains(&ttl) {
        return Err(invalid_request(
            "ttl_minutes must be between 5 and 60 minutes",
        ));
    }
    Ok(())
}

fn validate_granted_scopes(scopes: &[String]) -> Result<Vec<String>, ApiError> {
    if scopes.len() > MAX_GRANTED_SCOPES {
        return Err(invalid_request(&format!(
            "granted_scopes may contain at most {MAX_GRANTED_SCOPES} items"
        )));
    }
    let mut cleaned = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let trimmed = scope.trim();
        if trimmed.is_empty() || trimmed.len() > 160 {
            return Err(invalid_request(
                "each granted_scope must be 1..=160 characters",
            ));
        }
        cleaned.push(trimmed.to_owned());
    }
    Ok(cleaned)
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
    fn validates_ttl_bounds_and_dual_control() {
        assert!(validate_ttl_minutes(4).is_err());
        assert!(validate_ttl_minutes(5).is_ok());
        assert!(validate_ttl_minutes(60).is_ok());
        assert!(validate_ttl_minutes(61).is_err());

        let staff = Uuid::new_v4();
        let admin = Uuid::new_v4();
        assert!(enforce_dual_control(staff, staff).is_err());
        assert!(enforce_dual_control(staff, admin).is_ok());
    }

    #[test]
    fn computes_approved_expires_at_within_60m_schema_cap() {
        let created_at = Utc::now() - Duration::minutes(10);
        let original_expires = created_at + Duration::minutes(30);
        let now = Utc::now();

        let approved =
            compute_approved_expires_at(created_at, original_expires, now, Some(60))
                .expect("should clamp to created_at + 60m");
        assert!(approved <= created_at + Duration::minutes(60));
        assert!(approved > now);
    }
}
