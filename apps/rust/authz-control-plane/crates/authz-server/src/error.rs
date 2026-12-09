//! API error types and `IntoResponse` implementation.
//!
//! All handler errors are converted to structured JSON via this type.
//! Internal details (DB errors) are never exposed to the API caller.

use authz_core::AuthzError;
use authz_http_middleware::{problem_response, RequestMetadata};
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};

/// Wrapper that converts `AuthzError` to an HTTP response.
pub struct ApiError {
    pub inner: AuthzError,
    pub request_id: Option<String>,
}

impl ApiError {
    pub fn new(err: AuthzError) -> Self {
        Self {
            inner: err,
            request_id: None,
        }
    }

    pub fn with_request_id(mut self, id: impl Into<String>) -> Self {
        self.request_id = Some(id.into());
        self
    }
}

impl From<AuthzError> for ApiError {
    fn from(err: AuthzError) -> Self {
        Self::new(err)
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::new(AuthzError::Database(err))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = status_code_for(&self.inner);
        let code = self.inner.error_code().to_owned();

        // Never expose internal error details in the API response
        let message = if self.inner.is_safe_to_expose() {
            self.inner.to_string()
        } else {
            "An internal error occurred. Please contact support.".to_owned()
        };

        let request_id = self.request_id.unwrap_or_default();
        let metadata = RequestMetadata {
            correlation_id: request_id.clone(),
            trace_id: request_id.clone(),
            request_id,
        };
        problem_response(status, &code, &message, &metadata, false)
    }
}

fn status_code_for(err: &AuthzError) -> StatusCode {
    match err {
        AuthzError::TenantNotFound { .. } => StatusCode::NOT_FOUND,
        AuthzError::TenantInactive { .. } => StatusCode::FORBIDDEN,
        AuthzError::TenantCodeConflict { .. } => StatusCode::CONFLICT,
        AuthzError::UserNotFound { .. } => StatusCode::NOT_FOUND,
        AuthzError::UserDeactivated { .. } => StatusCode::FORBIDDEN,
        AuthzError::VersionConflict { .. } => StatusCode::CONFLICT,
        AuthzError::IdempotencyConflict => StatusCode::CONFLICT,
        AuthzError::IdentityProfileConflict => StatusCode::CONFLICT,
        AuthzError::ActorContextIssuerUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        AuthzError::InvalidToken { .. } => StatusCode::UNAUTHORIZED,
        AuthzError::MissingClaim { .. } => StatusCode::UNAUTHORIZED,
        AuthzError::EmergencyRevoked { .. } => StatusCode::FORBIDDEN,
        AuthzError::TemporalGateDenied { .. } => StatusCode::FORBIDDEN,
        AuthzError::PolicyDenied { .. } => StatusCode::FORBIDDEN,
        AuthzError::ReBacDenied => StatusCode::FORBIDDEN,
        AuthzError::PolicyNotFound { .. } => StatusCode::NOT_FOUND,
        AuthzError::PolicyVersionNotFound { .. } => StatusCode::NOT_FOUND,
        AuthzError::InvalidPolicyState { .. } => StatusCode::CONFLICT,
        AuthzError::UnsupportedOperator { .. } => StatusCode::BAD_REQUEST,
        AuthzError::InvalidConditionExpr { .. } => StatusCode::BAD_REQUEST,
        AuthzError::InvalidRequest { .. } => StatusCode::BAD_REQUEST,
        AuthzError::RelationCycleDetected { .. } => StatusCode::CONFLICT,
        AuthzError::FanoutLimitExceeded { .. } => StatusCode::CONFLICT,
        AuthzError::EscapeHatchNotApproved => StatusCode::FORBIDDEN,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
