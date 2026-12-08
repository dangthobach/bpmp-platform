//! Service-to-service JWT authentication for the PDP HTTP API.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use authz_http_middleware::{metadata_from_extensions, problem_response};
use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
};
use jsonwebtoken::{decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use tokio::sync::RwLock;

use crate::state::AppState;

const JWKS_CACHE_TTL: Duration = Duration::from_secs(300);
const JWKS_REFRESH_COOLDOWN: Duration = Duration::from_secs(15);
const JWKS_HTTP_TIMEOUT: Duration = Duration::from_secs(5);

struct CachedJwks {
    jwks: JwkSet,
    fetched_at: Instant,
}

fn jwks_cache() -> &'static RwLock<HashMap<String, CachedJwks>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedJwks>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn jwks_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(JWKS_HTTP_TIMEOUT)
            .build()
            .expect("build JWKS HTTP client")
    })
}

#[derive(Debug, Deserialize)]
struct ServiceClaims {
    sub: String,
    #[allow(dead_code)]
    iss: Option<String>,
    actor_id: Option<String>,
    #[allow(dead_code)]
    exp: usize,
    #[serde(default)]
    capabilities: Vec<String>,
    tenant_id: Option<String>,
    revoke_epoch: Option<u64>,
    iat: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ServicePrincipal {
    pub subject: String,
    pub signing_key_id: String,
    pub actor_id: Option<String>,
    pub capabilities: Vec<String>,
    pub tenant_id: Option<String>,
    pub revoke_epoch: Option<u64>,
    pub issued_at: Option<i64>,
}

pub async fn require_service_jwt(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(token) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return unauthorized(&req);
    };

    let principal = match verify_jwt(token, &state.jwt_jwks_url, &state.jwt_audience).await {
        Ok(principal) => principal,
        Err(_) => return unauthorized(&req),
    };
    req.extensions_mut().insert(principal);

    next.run(req).await
}

fn is_allowed_algorithm(alg: Algorithm) -> bool {
    matches!(alg, Algorithm::EdDSA | Algorithm::RS256 | Algorithm::ES256)
}

async fn get_cached_jwks(jwks_url: &str, force_refresh: bool) -> Result<JwkSet, String> {
    let now = Instant::now();
    {
        let guard = jwks_cache().read().await;
        if let Some(entry) = guard.get(jwks_url) {
            let age = now.saturating_duration_since(entry.fetched_at);
            if (!force_refresh && age < JWKS_CACHE_TTL)
                || (force_refresh && age < JWKS_REFRESH_COOLDOWN)
            {
                return Ok(entry.jwks.clone());
            }
        }
    }

    let jwks = jwks_http_client()
        .get(jwks_url)
        .send()
        .await
        .map_err(|e| format!("failed to fetch JWKS: {e}"))?
        .error_for_status()
        .map_err(|e| format!("JWKS endpoint rejected request: {e}"))?
        .json::<JwkSet>()
        .await
        .map_err(|e| format!("invalid JWKS response: {e}"))?;

    let mut guard = jwks_cache().write().await;
    guard.insert(
        jwks_url.to_owned(),
        CachedJwks {
            jwks: jwks.clone(),
            fetched_at: Instant::now(),
        },
    );
    Ok(jwks)
}

pub async fn verify_jwt(
    token: &str,
    jwks_url: &str,
    audience: &str,
) -> Result<ServicePrincipal, String> {
    if jwks_url.trim().is_empty() {
        return Err("JWT_JWKS_URL is required".to_owned());
    }
    if audience.trim().is_empty() {
        return Err("JWT_AUDIENCE is required".to_owned());
    }

    let header = decode_header(token).map_err(|e| format!("invalid token header: {e}"))?;
    if !is_allowed_algorithm(header.alg) {
        return Err(format!("disallowed JWT algorithm: {:?}", header.alg));
    }
    let kid = header
        .kid
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| "missing JWT kid header".to_owned())?;

    let mut jwks = get_cached_jwks(jwks_url, false).await?;
    let jwk = match jwks.find(kid) {
        Some(found) => found.clone(),
        None => {
            jwks = get_cached_jwks(jwks_url, true).await?;
            jwks.find(kid)
                .ok_or_else(|| "JWT kid not found in JWKS".to_owned())?
                .clone()
        }
    };
    let key = DecodingKey::from_jwk(&jwk).map_err(|e| format!("invalid JWK: {e}"))?;

    let mut validation = Validation::new(header.alg);
    validation.algorithms = vec![header.alg];
    validation.set_audience(&[audience]);
    if let Ok(expected_issuer) = std::env::var("JWT_ISSUER") {
        let trimmed = expected_issuer.trim();
        if !trimmed.is_empty() {
            validation.set_issuer(&[trimmed]);
        }
    }
    let token = jsonwebtoken::decode::<ServiceClaims>(token, &key, &validation)
        .map_err(|e| format!("invalid token: {e}"))?;
    if token.claims.sub.trim().is_empty() {
        return Err("missing JWT sub claim".to_owned());
    }
    Ok(ServicePrincipal {
        subject: token.claims.sub,
        signing_key_id: kid.to_owned(),
        actor_id: token.claims.actor_id,
        capabilities: token.claims.capabilities,
        tenant_id: token.claims.tenant_id,
        revoke_epoch: token.claims.revoke_epoch,
        issued_at: token.claims.iat,
    })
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
