use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bpmp_adapter_identity_jwt::JwtIdentityVerifier;
use bpmp_adapter_policy_bundle::VerifiedAuthorizationStore;
use bpmp_authz_contracts::{
    ActorProofCodec, AuthorizationKeyring, AuthorizationProofLimits, WorkloadProofCodec,
    authorization::v1::ActorAttribute,
};
use bpmp_authz_engine::{AuthorizationInput, DecisionType, ResourceAuthorizationInput};
use bpmp_domain_core::{ActorId, PolicyVersion};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use thiserror::Error;

use crate::ports::{
    ActorProofKind, AuthorizationError, AuthorizationProviderPort, AuthorizationRequest,
    AuthorizedPrincipal,
};

/// Media type required in the JWS header `typ` of IETF OAuth Transaction Tokens.
pub const TXN_TOKEN_MEDIA_TYPE: &str = "txntoken+jwt";
/// Asymmetric signing algorithm required in the JWS header `alg` for Transaction Tokens.
pub const TXN_TOKEN_ALGORITHM: &str = "EdDSA";
/// Default maximum allowed Transaction Token lifetime (`exp - iat`), matching TTS `MaxAllowedTTL`.
pub const TXN_TOKEN_MAX_TTL_SECONDS: u64 = 5 * 60;

const DEFAULT_TXN_TOKEN_CLOCK_SKEW_SECONDS: u64 = 5;
const DEFAULT_MAX_TXN_TOKEN_BYTES: usize = 8 * 1_024;
const DEFAULT_MAX_TXN_TOKEN_ROLES: usize = 64;
const DEFAULT_MAX_TXN_TOKEN_CAPABILITIES: usize = 128;
const DEFAULT_MAX_TXN_TOKEN_ATTRIBUTES: usize = 32;
const DEFAULT_MAX_TXN_TOKEN_ATTRIBUTE_VALUES: usize = 32;
const DEFAULT_MAX_TXN_TOKEN_ATTRIBUTE_VALUE_BYTES: usize = 128;
const MAX_ATTRIBUTE_KEY_BYTES: usize = 64;
const ZOOKIE_PREFIX: &str = "zk_";

/// Public key ring storing `Ed25519` verifying keys for Transaction Token (`txntoken+jwt`) `kid` lookup.
#[derive(Debug, Clone, Default)]
pub struct TxnTokenKeyring {
    keys: BTreeMap<String, VerifyingKey>,
}

impl TxnTokenKeyring {
    pub const fn new() -> Self {
        Self {
            keys: BTreeMap::new(),
        }
    }

    /// Inserts a trusted `Ed25519` public key under its rotation-safe `kid`.
    ///
    /// # Errors
    ///
    /// Rejects empty or duplicate key identifiers and malformed `Ed25519` public key bytes.
    pub fn insert(
        &mut self,
        key_id: impl Into<String>,
        public_key: &[u8; 32],
    ) -> Result<(), TxnTokenVerificationError> {
        let key_id = key_id.into();
        if key_id.trim().is_empty() {
            return Err(TxnTokenVerificationError::InvalidKeyId);
        }
        if self.keys.contains_key(&key_id) {
            return Err(TxnTokenVerificationError::DuplicateKeyId(key_id));
        }
        let verifying_key = VerifyingKey::from_bytes(public_key)
            .map_err(|_| TxnTokenVerificationError::InvalidPublicKey)?;
        self.keys.insert(key_id, verifying_key);
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn get(&self, key_id: &str) -> Option<&VerifyingKey> {
        self.keys.get(key_id)
    }
}

/// Deployment-provided verification policy for incoming `txntoken+jwt` proofs.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TxnTokenVerificationConfig {
    pub expected_audiences: BTreeSet<String>,
    pub expected_issuers: BTreeSet<String>,
    pub clock_skew_seconds: u64,
    pub max_ttl_seconds: u64,
    pub max_token_bytes: usize,
    pub max_roles: usize,
    pub max_capabilities: usize,
    pub max_attributes: usize,
    pub max_values_per_attribute: usize,
    pub max_attribute_value_bytes: usize,
    pub require_req_wl_match: bool,
}

impl TxnTokenVerificationConfig {
    pub fn new(expected_audiences: impl IntoIterator<Item = String>) -> Self {
        Self {
            expected_audiences: expected_audiences.into_iter().collect(),
            expected_issuers: BTreeSet::new(),
            clock_skew_seconds: DEFAULT_TXN_TOKEN_CLOCK_SKEW_SECONDS,
            max_ttl_seconds: TXN_TOKEN_MAX_TTL_SECONDS,
            max_token_bytes: DEFAULT_MAX_TXN_TOKEN_BYTES,
            max_roles: DEFAULT_MAX_TXN_TOKEN_ROLES,
            max_capabilities: DEFAULT_MAX_TXN_TOKEN_CAPABILITIES,
            max_attributes: DEFAULT_MAX_TXN_TOKEN_ATTRIBUTES,
            max_values_per_attribute: DEFAULT_MAX_TXN_TOKEN_ATTRIBUTE_VALUES,
            max_attribute_value_bytes: DEFAULT_MAX_TXN_TOKEN_ATTRIBUTE_VALUE_BYTES,
            require_req_wl_match: false,
        }
    }

    #[must_use]
    pub fn with_expected_issuers(
        mut self,
        expected_issuers: impl IntoIterator<Item = String>,
    ) -> Self {
        self.expected_issuers = expected_issuers.into_iter().collect();
        self
    }

    #[must_use]
    pub const fn with_clock_skew_seconds(mut self, clock_skew_seconds: u64) -> Self {
        self.clock_skew_seconds = clock_skew_seconds;
        self
    }

    #[must_use]
    pub const fn with_max_ttl_seconds(mut self, max_ttl_seconds: u64) -> Self {
        self.max_ttl_seconds = max_ttl_seconds;
        self
    }

    #[must_use]
    pub const fn with_max_token_bytes(mut self, max_token_bytes: usize) -> Self {
        self.max_token_bytes = max_token_bytes;
        self
    }

    #[must_use]
    pub const fn with_require_req_wl_match(mut self, require_req_wl_match: bool) -> Self {
        self.require_req_wl_match = require_req_wl_match;
        self
    }

    /// Validates that the Transaction Token verifier policy is well-formed and bounded.
    ///
    /// # Errors
    ///
    /// Rejects empty audiences, blank audience/issuer strings, or zero limits.
    pub fn validate(&self) -> Result<(), TxnTokenVerificationError> {
        if self.expected_audiences.is_empty()
            || self
                .expected_audiences
                .iter()
                .any(|aud| aud.trim().is_empty())
            || self
                .expected_issuers
                .iter()
                .any(|iss| iss.trim().is_empty())
            || self.max_token_bytes == 0
            || self.max_roles == 0
            || self.max_capabilities == 0
            || self.max_attributes == 0
            || self.max_values_per_attribute == 0
            || self.max_attribute_value_bytes == 0
        {
            return Err(TxnTokenVerificationError::InvalidConfiguration);
        }
        Ok(())
    }
}

/// Cryptographically verified claims extracted from an `EdDSA` `txntoken+jwt`.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VerifiedTxnTokenClaims {
    pub txn: String,
    pub sub: String,
    pub tenant_id: String,
    pub roles: Vec<String>,
    pub capabilities: Vec<String>,
    pub attributes: Vec<ActorAttribute>,
    pub revoke_epoch: u64,
    pub zookie: Option<String>,
    pub impersonation_ticket_id: Option<String>,
    pub act_sub: Option<String>,
    pub scope: String,
    pub scopes: Vec<String>,
    pub req_wl: Option<String>,
    pub issued_at_epoch_seconds: u64,
    pub expires_at_epoch_seconds: u64,
}

/// Fail-closed verification error for `txntoken+jwt` proofs.
#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum TxnTokenVerificationError {
    #[error("transaction token verification configuration is invalid")]
    InvalidConfiguration,
    #[error("transaction token keyring must contain at least one public key")]
    EmptyKeyring,
    #[error("transaction token key identifier must not be empty")]
    InvalidKeyId,
    #[error("duplicate transaction token key identifier: {0}")]
    DuplicateKeyId(String),
    #[error("invalid Ed25519 public key bytes")]
    InvalidPublicKey,
    #[error("transaction token exceeds configured byte limit")]
    TokenTooLarge,
    #[error("transaction token is malformed: {0}")]
    MalformedToken(String),
    #[error("unexpected transaction token typ header: {0}")]
    InvalidTokenType(String),
    #[error("unsupported transaction token alg header: {0}")]
    UnsupportedAlgorithm(String),
    #[error("transaction token header is missing kid")]
    MissingKeyId,
    #[error("transaction token references unknown kid: {0}")]
    UnknownKey(String),
    #[error("transaction token Ed25519 signature verification failed")]
    InvalidSignature,
    #[error("transaction token issuer is not trusted")]
    IssuerMismatch,
    #[error("transaction token audience does not match expected trust domain")]
    AudienceMismatch,
    #[error("transaction token is outside its validity window")]
    OutsideValidityWindow,
    #[error("transaction token lifetime exceeds maximum allowed TTL")]
    TokenLifetimeExceeded,
    #[error("transaction token claims are invalid: {0}")]
    InvalidClaims(String),
    #[error("transaction token zookie is malformed")]
    InvalidZookie,
}

/// Fail-closed verifier for IETF OAuth Transaction Tokens (`txntoken+jwt`, `EdDSA`).
#[derive(Debug, Clone)]
pub struct TxnTokenVerifier {
    config: TxnTokenVerificationConfig,
    keyring: TxnTokenKeyring,
}

impl TxnTokenVerifier {
    /// Creates a new fail-closed `txntoken+jwt` verifier from validated policy and key ring.
    ///
    /// # Errors
    ///
    /// Rejects invalid configuration or an empty public key ring.
    pub fn new(
        config: TxnTokenVerificationConfig,
        keyring: TxnTokenKeyring,
    ) -> Result<Self, TxnTokenVerificationError> {
        config.validate()?;
        if keyring.is_empty() {
            return Err(TxnTokenVerificationError::EmptyKeyring);
        }
        Ok(Self { config, keyring })
    }

    pub const fn config(&self) -> &TxnTokenVerificationConfig {
        &self.config
    }

    /// Verifies compact JWS structure, `typ`/`alg`/`kid`, `Ed25519` signature, and claims.
    ///
    /// # Errors
    ///
    /// Fails closed on any malformed encoding, algorithm confusion, unknown key, invalid
    /// signature, temporal violation, audience/issuer mismatch, or invalid `tctx`/`act` claim.
    pub fn verify(
        &self,
        token: &str,
        evaluated_at_epoch_seconds: u64,
    ) -> Result<VerifiedTxnTokenClaims, TxnTokenVerificationError> {
        let segments = parse_compact_jws(token, self.config.max_token_bytes)?;
        let header = decode_and_validate_header(segments.header_b64)?;
        let Some(verifying_key) = self.keyring.get(&header.kid) else {
            return Err(TxnTokenVerificationError::UnknownKey(header.kid));
        };

        verify_ed25519_signature(
            verifying_key,
            segments.signing_input,
            segments.signature_b64,
        )?;

        let payload_bytes = URL_SAFE_NO_PAD.decode(segments.payload_b64).map_err(|_| {
            TxnTokenVerificationError::MalformedToken("invalid payload base64url".into())
        })?;
        let raw_claims: RawTxnTokenClaims =
            serde_json::from_slice(&payload_bytes).map_err(|_| {
                TxnTokenVerificationError::MalformedToken("invalid payload JSON".into())
            })?;

        self.validate_claims(raw_claims, evaluated_at_epoch_seconds)
    }

    fn validate_claims(
        &self,
        raw: RawTxnTokenClaims,
        evaluated_at_epoch_seconds: u64,
    ) -> Result<VerifiedTxnTokenClaims, TxnTokenVerificationError> {
        self.validate_identity_and_trust_scope(&raw)?;
        self.validate_temporal_claims(raw.iat, raw.exp, raw.nbf, evaluated_at_epoch_seconds)?;

        let act_sub = extract_outer_actor_sub(raw.act)?;
        let req_wl = normalize_optional_claim(raw.req_wl, "req_wl")?;
        if self.config.require_req_wl_match && req_wl.is_none() {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "req_wl is required by verifier configuration".into(),
            ));
        }
        let impersonation_ticket_id = normalize_optional_claim(
            raw.tctx.impersonation_ticket_id,
            "tctx.impersonation_ticket_id",
        )?;

        let zookie = normalize_optional_claim(raw.tctx.zookie, "tctx.zookie")?;
        let zookie_seq = zookie.as_deref().map(parse_zookie).transpose()?;
        let revoke_epoch = resolve_revoke_epoch(
            raw.tctx.revoke_epoch,
            raw.tctx.authz_epoch,
            raw.revoke_epoch,
            zookie_seq,
        )?;

        let roles =
            canonicalize_bounded_strings(raw.tctx.roles, self.config.max_roles, "tctx.roles")?;
        let capabilities = canonicalize_bounded_strings(
            raw.tctx.capabilities,
            self.config.max_capabilities,
            "tctx.capabilities",
        )?;
        let attributes = match raw.tctx.attributes {
            Some(raw_attrs) => parse_txn_token_attributes(raw_attrs, &self.config)?,
            None => Vec::new(),
        };

        let scope = raw.scope.unwrap_or_default();
        let scopes = scope
            .split_whitespace()
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();

        Ok(VerifiedTxnTokenClaims {
            txn: raw.txn,
            sub: raw.sub,
            tenant_id: raw.tctx.tenant_id,
            roles,
            capabilities,
            attributes,
            revoke_epoch,
            zookie,
            impersonation_ticket_id,
            act_sub,
            scope,
            scopes,
            req_wl,
            issued_at_epoch_seconds: raw.iat,
            expires_at_epoch_seconds: raw.exp,
        })
    }

    fn validate_identity_and_trust_scope(
        &self,
        raw: &RawTxnTokenClaims,
    ) -> Result<(), TxnTokenVerificationError> {
        if !self.config.expected_issuers.is_empty() {
            let issuer = raw
                .iss
                .as_deref()
                .ok_or(TxnTokenVerificationError::IssuerMismatch)?;
            if !self.config.expected_issuers.contains(issuer) {
                return Err(TxnTokenVerificationError::IssuerMismatch);
            }
        }
        if !raw.aud.matches(&self.config.expected_audiences) {
            return Err(TxnTokenVerificationError::AudienceMismatch);
        }
        if raw.sub.trim().is_empty() {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "sub must be non-empty".into(),
            ));
        }
        if raw.txn.trim().is_empty() {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "txn must be non-empty".into(),
            ));
        }
        if raw.tctx.tenant_id.trim().is_empty() {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "tctx.tenant_id must be non-empty".into(),
            ));
        }
        Ok(())
    }

    fn validate_temporal_claims(
        &self,
        iat: u64,
        exp: u64,
        nbf: Option<u64>,
        evaluated_at_epoch_seconds: u64,
    ) -> Result<(), TxnTokenVerificationError> {
        if iat >= exp {
            return Err(TxnTokenVerificationError::OutsideValidityWindow);
        }
        if self.config.max_ttl_seconds > 0 && exp.saturating_sub(iat) > self.config.max_ttl_seconds
        {
            return Err(TxnTokenVerificationError::TokenLifetimeExceeded);
        }
        // Require `exp > now - clock_skew` without underflow: `now < exp + clock_skew`.
        let latest_valid_time = exp
            .checked_add(self.config.clock_skew_seconds)
            .ok_or(TxnTokenVerificationError::OutsideValidityWindow)?;
        if evaluated_at_epoch_seconds >= latest_valid_time {
            return Err(TxnTokenVerificationError::OutsideValidityWindow);
        }
        // Require `iat <= now + clock_skew`.
        let max_issued_at = evaluated_at_epoch_seconds
            .checked_add(self.config.clock_skew_seconds)
            .ok_or(TxnTokenVerificationError::OutsideValidityWindow)?;
        if iat > max_issued_at || nbf.is_some_and(|not_before| not_before > max_issued_at) {
            return Err(TxnTokenVerificationError::OutsideValidityWindow);
        }
        Ok(())
    }
}

struct CompactJwsSegments<'a> {
    header_b64: &'a str,
    payload_b64: &'a str,
    signature_b64: &'a str,
    signing_input: &'a [u8],
}

fn parse_compact_jws(
    token: &str,
    max_token_bytes: usize,
) -> Result<CompactJwsSegments<'_>, TxnTokenVerificationError> {
    if token.is_empty() {
        return Err(TxnTokenVerificationError::MalformedToken(
            "token must not be empty".into(),
        ));
    }
    if token.len() > max_token_bytes {
        return Err(TxnTokenVerificationError::TokenTooLarge);
    }
    if token.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(TxnTokenVerificationError::MalformedToken(
            "token must not contain whitespace".into(),
        ));
    }
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(signature_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(TxnTokenVerificationError::MalformedToken(
            "expected exactly 3 compact JWS segments".into(),
        ));
    };
    if header_b64.is_empty() || payload_b64.is_empty() || signature_b64.is_empty() {
        return Err(TxnTokenVerificationError::MalformedToken(
            "compact JWS segments must not be empty".into(),
        ));
    }
    let signing_input_len = header_b64.len() + 1 + payload_b64.len();
    Ok(CompactJwsSegments {
        header_b64,
        payload_b64,
        signature_b64,
        signing_input: &token.as_bytes()[..signing_input_len],
    })
}

#[derive(Debug, Deserialize)]
struct TxnTokenHeader {
    alg: Option<String>,
    typ: Option<String>,
    kid: Option<String>,
}

struct ValidatedTxnTokenHeader {
    kid: String,
}

fn decode_and_validate_header(
    header_b64: &str,
) -> Result<ValidatedTxnTokenHeader, TxnTokenVerificationError> {
    let header_bytes = URL_SAFE_NO_PAD.decode(header_b64).map_err(|_| {
        TxnTokenVerificationError::MalformedToken("invalid header base64url".into())
    })?;
    let header: TxnTokenHeader = serde_json::from_slice(&header_bytes)
        .map_err(|_| TxnTokenVerificationError::MalformedToken("invalid header JSON".into()))?;
    let typ = header.typ.unwrap_or_default();
    if typ != TXN_TOKEN_MEDIA_TYPE {
        return Err(TxnTokenVerificationError::InvalidTokenType(typ));
    }
    let alg = header.alg.unwrap_or_default();
    if alg != TXN_TOKEN_ALGORITHM {
        return Err(TxnTokenVerificationError::UnsupportedAlgorithm(alg));
    }
    let kid = header.kid.unwrap_or_default();
    if kid.trim().is_empty() {
        return Err(TxnTokenVerificationError::MissingKeyId);
    }
    Ok(ValidatedTxnTokenHeader { kid })
}

fn verify_ed25519_signature(
    verifying_key: &VerifyingKey,
    signing_input: &[u8],
    signature_b64: &str,
) -> Result<(), TxnTokenVerificationError> {
    let signature_bytes = URL_SAFE_NO_PAD.decode(signature_b64).map_err(|_| {
        TxnTokenVerificationError::MalformedToken("invalid signature base64url".into())
    })?;
    let signature = Signature::from_slice(&signature_bytes)
        .map_err(|_| TxnTokenVerificationError::InvalidSignature)?;
    verifying_key
        .verify_strict(signing_input, &signature)
        .map_err(|_| TxnTokenVerificationError::InvalidSignature)
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TxnTokenAudience {
    One(String),
    Many(Vec<String>),
}

impl TxnTokenAudience {
    fn matches(&self, expected: &BTreeSet<String>) -> bool {
        match self {
            Self::One(value) => !value.trim().is_empty() && expected.contains(value),
            Self::Many(values) => {
                !values.is_empty()
                    && values.iter().all(|value| !value.trim().is_empty())
                    && values.iter().any(|value| expected.contains(value))
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawTxnTokenActorClaim {
    sub: String,
    #[serde(default)]
    #[allow(dead_code)]
    act: Option<Box<Self>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawTxnTokenAttributes {
    List(Vec<RawTxnTokenAttributeEntry>),
    Map(BTreeMap<String, RawTxnTokenAttributeValue>),
}

#[derive(Debug, Deserialize)]
struct RawTxnTokenAttributeEntry {
    key: String,
    values: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawTxnTokenAttributeValue {
    Single(String),
    Many(Vec<String>),
}

#[derive(Debug, Deserialize)]
struct RawTxnTokenContext {
    tenant_id: String,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    attributes: Option<RawTxnTokenAttributes>,
    #[serde(default)]
    revoke_epoch: Option<u64>,
    #[serde(default)]
    authz_epoch: Option<u64>,
    #[serde(default)]
    zookie: Option<String>,
    #[serde(default)]
    impersonation_ticket_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawTxnTokenClaims {
    #[serde(default)]
    iss: Option<String>,
    sub: String,
    aud: TxnTokenAudience,
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    iat: u64,
    txn: String,
    #[serde(default)]
    req_wl: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    act: Option<RawTxnTokenActorClaim>,
    #[serde(default)]
    revoke_epoch: Option<u64>,
    tctx: RawTxnTokenContext,
}

fn extract_outer_actor_sub(
    act: Option<RawTxnTokenActorClaim>,
) -> Result<Option<String>, TxnTokenVerificationError> {
    match act {
        Some(actor_claim) => {
            if actor_claim.sub.trim().is_empty() {
                return Err(TxnTokenVerificationError::InvalidClaims(
                    "act.sub must be non-empty when act is present".into(),
                ));
            }
            // RFC 8693 §4.1: authorize ONLY on the outermost act.sub; nested act is audit-only.
            Ok(Some(actor_claim.sub))
        }
        None => Ok(None),
    }
}

fn normalize_optional_claim(
    value: Option<String>,
    field_name: &str,
) -> Result<Option<String>, TxnTokenVerificationError> {
    match value {
        None => Ok(None),
        Some(raw) if raw.is_empty() => Ok(None),
        Some(raw) if raw.trim().is_empty() => Err(TxnTokenVerificationError::InvalidClaims(
            format!("{field_name} must not be whitespace-only"),
        )),
        Some(raw) => Ok(Some(raw)),
    }
}

fn parse_zookie(raw: &str) -> Result<u64, TxnTokenVerificationError> {
    let Some(digits) = raw.strip_prefix(ZOOKIE_PREFIX) else {
        return Err(TxnTokenVerificationError::InvalidZookie);
    };
    if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(TxnTokenVerificationError::InvalidZookie);
    }
    digits
        .parse::<u64>()
        .map_err(|_| TxnTokenVerificationError::InvalidZookie)
}

fn resolve_revoke_epoch(
    tctx_revoke_epoch: Option<u64>,
    tctx_authz_epoch: Option<u64>,
    top_level_revoke_epoch: Option<u64>,
    zookie_seq: Option<u64>,
) -> Result<u64, TxnTokenVerificationError> {
    let mut resolved: Option<u64> = None;
    for candidate in [tctx_revoke_epoch, tctx_authz_epoch, top_level_revoke_epoch]
        .into_iter()
        .flatten()
    {
        if let Some(existing) = resolved
            && existing != candidate
        {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "conflicting revocation epochs in transaction token".into(),
            ));
        }
        resolved = Some(candidate);
    }
    Ok(resolved.or(zookie_seq).unwrap_or(0))
}

fn canonicalize_bounded_strings(
    mut values: Vec<String>,
    limit: usize,
    field_name: &str,
) -> Result<Vec<String>, TxnTokenVerificationError> {
    if values.iter().any(|value| value.trim().is_empty()) {
        return Err(TxnTokenVerificationError::InvalidClaims(format!(
            "{field_name} contains empty entry"
        )));
    }
    values.sort_unstable();
    values.dedup();
    if values.len() > limit {
        return Err(TxnTokenVerificationError::InvalidClaims(format!(
            "{field_name} exceeds configured limit {limit}"
        )));
    }
    Ok(values)
}

fn parse_txn_token_attributes(
    raw: RawTxnTokenAttributes,
    config: &TxnTokenVerificationConfig,
) -> Result<Vec<ActorAttribute>, TxnTokenVerificationError> {
    let mut attributes = match raw {
        RawTxnTokenAttributes::List(entries) => entries
            .into_iter()
            .map(|entry| ActorAttribute {
                key: entry.key,
                values: entry.values,
            })
            .collect::<Vec<_>>(),
        RawTxnTokenAttributes::Map(entries) => entries
            .into_iter()
            .map(|(key, value)| {
                let values = match value {
                    RawTxnTokenAttributeValue::Single(single) => vec![single],
                    RawTxnTokenAttributeValue::Many(many) => many,
                };
                ActorAttribute { key, values }
            })
            .collect::<Vec<_>>(),
    };

    if attributes.len() > config.max_attributes {
        return Err(TxnTokenVerificationError::InvalidClaims(format!(
            "tctx.attributes exceeds configured limit {}",
            config.max_attributes
        )));
    }
    for attr in &mut attributes {
        if attr.key.trim().is_empty() || attr.key.len() > MAX_ATTRIBUTE_KEY_BYTES {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "tctx.attributes contains invalid key".into(),
            ));
        }
        if attr.values.is_empty()
            || attr
                .values
                .iter()
                .any(|v| v.trim().is_empty() || v.len() > config.max_attribute_value_bytes)
        {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "tctx.attributes contains invalid value".into(),
            ));
        }
        attr.values.sort_unstable();
        attr.values.dedup();
        if attr.values.len() > config.max_values_per_attribute {
            return Err(TxnTokenVerificationError::InvalidClaims(format!(
                "tctx.attributes entry exceeds value limit {}",
                config.max_values_per_attribute
            )));
        }
    }
    attributes.sort_unstable_by(|left, right| left.key.cmp(&right.key));
    for pair in attributes.windows(2) {
        if pair[0].key == pair[1].key {
            return Err(TxnTokenVerificationError::InvalidClaims(
                "tctx.attributes contains duplicate key".into(),
            ));
        }
    }
    Ok(attributes)
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct VerifiedActor {
    tenant_id: String,
    actor_id: String,
    roles: Vec<String>,
    capabilities: Vec<String>,
    revoke_epoch: u64,
    audience_workload_id: Option<String>,
    attributes: Vec<ActorAttribute>,
    impersonation_ticket_id: Option<String>,
    act_sub: Option<String>,
    scope: Option<String>,
    txn_id: Option<String>,
    zookie: Option<String>,
}

struct VerifiedRequestIdentity {
    actor: VerifiedActor,
    workload_id: String,
}

/// Fail-closed embedded identity and policy authorization adapter.
pub struct EmbeddedAuthorizationProvider {
    actor_keys: AuthorizationKeyring,
    workload_keys: AuthorizationKeyring,
    proof_limits: AuthorizationProofLimits,
    policies: VerifiedAuthorizationStore,
    jwt_verifier: Option<JwtIdentityVerifier>,
    txn_token_verifier: Option<TxnTokenVerifier>,
}

impl EmbeddedAuthorizationProvider {
    pub const fn new(
        actor_keys: AuthorizationKeyring,
        workload_keys: AuthorizationKeyring,
        proof_limits: AuthorizationProofLimits,
        policies: VerifiedAuthorizationStore,
    ) -> Self {
        Self {
            actor_keys,
            workload_keys,
            proof_limits,
            policies,
            jwt_verifier: None,
            txn_token_verifier: None,
        }
    }

    #[must_use]
    pub fn with_jwt_verifier(mut self, verifier: JwtIdentityVerifier) -> Self {
        self.jwt_verifier = Some(verifier);
        self
    }

    #[must_use]
    pub fn with_txn_token_verifier(mut self, verifier: TxnTokenVerifier) -> Self {
        self.txn_token_verifier = Some(verifier);
        self
    }

    pub const fn policies(&self) -> &VerifiedAuthorizationStore {
        &self.policies
    }

    /// Installs a newly published signed policy bundle in the local evaluator.
    ///
    /// # Errors
    ///
    /// Returns an error when bundle signature or schema validation fails.
    pub fn install_policy_bundle(
        &self,
        bytes: &[u8],
    ) -> Result<
        bpmp_adapter_policy_bundle::InstallOutcome,
        bpmp_adapter_policy_bundle::AuthorizationStoreError,
    > {
        self.policies.install_signed_bundle(bytes)
    }
}

impl AuthorizationProviderPort for EmbeddedAuthorizationProvider {
    fn verify_proofs(&self, request: &AuthorizationRequest<'_>) -> Result<(), AuthorizationError> {
        self.verify_request_identity(request).map(|_| ())
    }

    fn authorize(
        &self,
        request: &AuthorizationRequest<'_>,
    ) -> Result<AuthorizedPrincipal, AuthorizationError> {
        let verified = self.verify_request_identity(request)?;
        let actor = verified.actor;

        let resource_decision = request
            .resource
            .as_ref()
            .map(|resource| {
                self.policies
                    .evaluate_resource_if_catalogued(&ResourceAuthorizationInput {
                        tenant_id: request.tenant_id.as_str(),
                        actor_id: &actor.actor_id,
                        roles: &actor.roles,
                        capabilities: &actor.capabilities,
                        actor_proof_revoke_epoch: actor.revoke_epoch,
                        evaluated_at_epoch_ms: request.evaluated_at_epoch_ms,
                        owner_id: resource.owner_id,
                        resource_type: resource.resource_type,
                        action: resource.action,
                        resource_id: resource.resource_id,
                        resource_owner_actor_id: resource
                            .resource_owned_by_actor
                            .then_some(actor.actor_id.as_str()),
                        resource_branch_path: resource.branch_path,
                        resource_queue_id: resource.queue_id,
                        resource_project_id: request.project_id,
                        actor_attributes: &actor.attributes,
                        resource_attributes: &[],
                    })
            })
            .transpose()
            .map_err(|error| AuthorizationError::Unavailable(error.to_string()))?
            .flatten();

        let (policy_version, bundle_sequence, required_revoke_epoch, matched_grant_ids) =
            if let Some(decision) = resource_decision {
                if decision.decision == DecisionType::Deny {
                    return Err(AuthorizationError::Denied(
                        decision
                            .deny_reason
                            .map_or("UNKNOWN_DENY".to_owned(), |reason| reason.code().to_owned()),
                    ));
                }
                (
                    decision.policy_version,
                    decision.bundle_sequence,
                    decision.required_revoke_epoch,
                    decision.matched_grant_ids,
                )
            } else {
                let decision = self
                    .policies
                    .evaluate(&AuthorizationInput {
                        tenant_id: request.tenant_id.as_str(),
                        actor_id: &actor.actor_id,
                        roles: &actor.roles,
                        capabilities: &actor.capabilities,
                        actor_proof_revoke_epoch: actor.revoke_epoch,
                        evaluated_at_epoch_ms: request.evaluated_at_epoch_ms,
                        workflow_type: request.workflow_type.as_str(),
                        workflow_version: request.workflow_version.as_str(),
                        active_node_id: request.active_node_id,
                        action: request.action,
                        project_id: request.project_id,
                    })
                    .map_err(|error| AuthorizationError::Unavailable(error.to_string()))?;
                if decision.decision == DecisionType::Deny {
                    return Err(AuthorizationError::Denied(
                        decision
                            .deny_reason
                            .map_or("UNKNOWN_DENY".to_owned(), |reason| reason.code().to_owned()),
                    ));
                }
                (
                    decision.policy_version,
                    decision.bundle_sequence,
                    decision.required_revoke_epoch,
                    decision.matched_grant_ids,
                )
            };

        Ok(AuthorizedPrincipal {
            actor_id: ActorId::new(actor.actor_id)
                .map_err(|_| AuthorizationError::InvalidVerifiedIdentity)?,
            roles: actor.roles,
            workload_id: verified.workload_id,
            policy_version: PolicyVersion::new(policy_version)
                .map_err(|_| AuthorizationError::InvalidVerifiedIdentity)?,
            bundle_sequence,
            revoke_epoch: required_revoke_epoch,
            matched_grant_ids,
        })
    }
}

impl EmbeddedAuthorizationProvider {
    fn verify_request_identity(
        &self,
        request: &AuthorizationRequest<'_>,
    ) -> Result<VerifiedRequestIdentity, AuthorizationError> {
        let actor = self.verify_actor(request)?;
        let workload = WorkloadProofCodec::open(
            request.workload_proof,
            &self.workload_keys,
            self.proof_limits,
        )
        .map_err(|error| AuthorizationError::InvalidWorkloadProof(error.to_string()))?;
        if actor.tenant_id != request.tenant_id.as_str()
            || workload.tenant_id != request.tenant_id.as_str()
            || workload.command_id != request.command_id.as_str()
        {
            return Err(AuthorizationError::ScopeMismatch);
        }
        if !valid_at(
            workload.issued_at_epoch_ms,
            workload.expires_at_epoch_ms,
            request.evaluated_at_epoch_ms,
        ) {
            return Err(AuthorizationError::WorkloadProofOutsideValidity);
        }
        if actor
            .audience_workload_id
            .as_deref()
            .is_some_and(|audience| audience != workload.workload_id)
        {
            return Err(AuthorizationError::WorkloadAudienceMismatch);
        }
        let required_revoke_epoch = self
            .policies
            .required_revoke_epoch(request.tenant_id.as_str(), &actor.actor_id)
            .map_err(|error| AuthorizationError::Unavailable(error.to_string()))?;
        if actor.revoke_epoch < required_revoke_epoch {
            return Err(AuthorizationError::Denied("ACTOR_PROOF_REVOKED".into()));
        }
        if actor.txn_id.is_some()
            || actor.act_sub.is_some()
            || actor.impersonation_ticket_id.is_some()
        {
            tracing::debug!(
                tenant_id = %actor.tenant_id,
                actor_id = %actor.actor_id,
                workload_id = %workload.workload_id,
                txn_id = actor.txn_id.as_deref().unwrap_or(""),
                act_sub = actor.act_sub.as_deref().unwrap_or(""),
                impersonation_ticket_id = actor.impersonation_ticket_id.as_deref().unwrap_or(""),
                scope = actor.scope.as_deref().unwrap_or(""),
                zookie = actor.zookie.as_deref().unwrap_or(""),
                "verified transaction token identity",
            );
        }
        Ok(VerifiedRequestIdentity {
            actor,
            workload_id: workload.workload_id,
        })
    }

    fn verify_actor(
        &self,
        request: &AuthorizationRequest<'_>,
    ) -> Result<VerifiedActor, AuthorizationError> {
        match request.actor_proof_kind {
            ActorProofKind::SignedInternalContext => {
                let actor =
                    ActorProofCodec::open(request.actor_proof, &self.actor_keys, self.proof_limits)
                        .map_err(|error| {
                            AuthorizationError::InvalidActorProof(error.to_string())
                        })?;
                if actor.command_id != request.command_id.as_str() {
                    return Err(AuthorizationError::ScopeMismatch);
                }
                if !valid_at(
                    actor.issued_at_epoch_ms,
                    actor.expires_at_epoch_ms,
                    request.evaluated_at_epoch_ms,
                ) {
                    return Err(AuthorizationError::ActorProofOutsideValidity);
                }
                Ok(VerifiedActor {
                    tenant_id: actor.tenant_id,
                    actor_id: actor.actor_id,
                    roles: actor.roles,
                    capabilities: actor.capabilities,
                    revoke_epoch: actor.revoke_epoch,
                    audience_workload_id: Some(actor.audience_workload_id),
                    attributes: actor.attributes,
                    impersonation_ticket_id: None,
                    act_sub: None,
                    scope: None,
                    txn_id: None,
                    zookie: None,
                })
            }
            ActorProofKind::OriginalJwt => {
                let verifier = self.jwt_verifier.as_ref().ok_or_else(|| {
                    AuthorizationError::Unavailable("JWT verifier is not configured".into())
                })?;
                let token = std::str::from_utf8(request.actor_proof).map_err(|_| {
                    AuthorizationError::InvalidActorProof("JWT is not UTF-8".into())
                })?;
                let claims = verifier
                    .verify(token, request.evaluated_at_epoch_ms / 1_000)
                    .map_err(|error| AuthorizationError::InvalidActorProof(error.to_string()))?;
                Ok(VerifiedActor {
                    tenant_id: claims.tenant_id,
                    actor_id: claims.actor_id,
                    roles: claims.roles,
                    capabilities: claims.capabilities,
                    revoke_epoch: claims.revoke_epoch,
                    audience_workload_id: None,
                    attributes: Vec::new(),
                    impersonation_ticket_id: None,
                    act_sub: None,
                    scope: None,
                    txn_id: None,
                    zookie: None,
                })
            }
            ActorProofKind::TxnToken => self.verify_txn_token_actor(request),
        }
    }

    fn verify_txn_token_actor(
        &self,
        request: &AuthorizationRequest<'_>,
    ) -> Result<VerifiedActor, AuthorizationError> {
        let verifier = self.txn_token_verifier.as_ref().ok_or_else(|| {
            AuthorizationError::Unavailable("transaction token verifier is not configured".into())
        })?;
        let token = std::str::from_utf8(request.actor_proof).map_err(|_| {
            AuthorizationError::InvalidActorProof("transaction token is not UTF-8".into())
        })?;
        let claims = verifier
            .verify(token, request.evaluated_at_epoch_ms / 1_000)
            .map_err(|error| match error {
                TxnTokenVerificationError::OutsideValidityWindow => {
                    AuthorizationError::ActorProofOutsideValidity
                }
                other => AuthorizationError::InvalidActorProof(other.to_string()),
            })?;
        if claims.tenant_id != request.tenant_id.as_str() {
            return Err(AuthorizationError::ScopeMismatch);
        }
        let audience_workload_id = if verifier.config().require_req_wl_match {
            claims.req_wl
        } else {
            None
        };
        Ok(VerifiedActor {
            tenant_id: claims.tenant_id,
            actor_id: claims.sub,
            roles: claims.roles,
            capabilities: claims.capabilities,
            revoke_epoch: claims.revoke_epoch,
            audience_workload_id,
            attributes: claims.attributes,
            impersonation_ticket_id: claims.impersonation_ticket_id,
            act_sub: claims.act_sub,
            scope: (!claims.scope.is_empty()).then_some(claims.scope),
            txn_id: Some(claims.txn),
            zookie: claims.zookie,
        })
    }
}

const fn valid_at(issued_at_epoch_ms: u64, expires_at_epoch_ms: u64, evaluated_at: u64) -> bool {
    issued_at_epoch_ms <= evaluated_at && evaluated_at < expires_at_epoch_ms
}

#[cfg(test)]
mod tests {
    use bpmp_authz_contracts::authorization::v1::{
        AuthorizationPolicyBundle, AuthorizationPolicyEffect, AuthorizationPolicyGrant,
        SignedWorkloadContext,
    };
    use bpmp_authz_contracts::{
        AUTHORIZATION_BUNDLE_SCHEMA_VERSION, AUTHORIZATION_PROOF_SCHEMA_VERSION,
        AuthorizationArtifactLimits, AuthorizationBundleCodec, Ed25519Signer,
    };
    use bpmp_domain_core::{CommandId, TenantId, WorkflowType, WorkflowVersion};
    use ed25519_dalek::{Signer as _, SigningKey};
    use serde_json::{Value, json};

    use super::*;

    const TTS_KEY_ID: &str = "tts-2026-q4";
    const POLICY_KEY_ID: &str = "policy-key-1";
    const TRUST_DOMAIN: &str = "urn:platform:trust-domain:prod-vn";
    const ISSUER: &str = "https://tts.internal.platform.io";
    const WORKLOAD_SPIFFE: &str = "spiffe://prod-vn/ns/edge/sa/api-gateway";
    const NOW_SECS: u64 = 1_700_000_100;
    const NOW_MS: u64 = NOW_SECS * 1_000;

    fn tts_signing_key() -> SigningKey {
        SigningKey::from_bytes(&[42; 32])
    }

    fn sign_compact_jws(header: &Value, payload: &Value, key: &SigningKey) -> String {
        let header_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(header).unwrap());
        let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).unwrap());
        let signing_input = format!("{header_b64}.{payload_b64}");
        let signature = key.sign(signing_input.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(signature.to_bytes());
        format!("{signing_input}.{sig_b64}")
    }

    fn valid_header() -> Value {
        json!({
            "alg": TXN_TOKEN_ALGORITHM,
            "typ": TXN_TOKEN_MEDIA_TYPE,
            "kid": TTS_KEY_ID,
        })
    }

    fn valid_payload() -> Value {
        json!({
            "iss": ISSUER,
            "sub": "user-1",
            "aud": [TRUST_DOMAIN],
            "iat": NOW_SECS - 30,
            "exp": NOW_SECS + 150,
            "txn": "txn_0193a92b",
            "req_wl": WORKLOAD_SPIFFE,
            "scope": "bpmp:user_task:complete ods:customer_case:update",
            "act": {
                "sub": "spiffe://prod-vn/ns/bpmp/sa/task-orchestrator",
                "act": {
                    "sub": "spiffe://prod-vn/ns/edge/sa/nested-audit-only"
                }
            },
            "tctx": {
                "tenant_id": "tenant-a",
                "authz_epoch": 2,
                "zookie": "zk_00000000000000000002",
                "roles": ["approver", "operator", "approver"],
                "capabilities": ["workflow.start", "task.complete"],
                "attributes": {
                    "region": ["SOUTH", "NORTH", "NORTH"],
                    "tier": "enterprise"
                },
                "impersonation_ticket_id": "SUP-2026-991"
            }
        })
    }

    fn build_txn_verifier(key: &SigningKey, require_req_wl_match: bool) -> TxnTokenVerifier {
        let mut keyring = TxnTokenKeyring::new();
        keyring
            .insert(TTS_KEY_ID, &key.verifying_key().to_bytes())
            .unwrap();
        let config = TxnTokenVerificationConfig::new([TRUST_DOMAIN.to_owned()])
            .with_expected_issuers([ISSUER.to_owned()])
            .with_clock_skew_seconds(5)
            .with_require_req_wl_match(require_req_wl_match);
        TxnTokenVerifier::new(config, keyring).unwrap()
    }

    fn build_provider(
        tts_key: &SigningKey,
        require_req_wl_match: bool,
        bundle_revoke_epoch: u64,
    ) -> (EmbeddedAuthorizationProvider, Ed25519Signer) {
        let internal_signer = Ed25519Signer::from_bytes(&[11; 32]);
        let mut keyring = AuthorizationKeyring::new();
        keyring
            .insert(POLICY_KEY_ID, &internal_signer.verifying_key_bytes())
            .unwrap();
        let mut workload_keys = AuthorizationKeyring::new();
        workload_keys
            .insert(POLICY_KEY_ID, &internal_signer.verifying_key_bytes())
            .unwrap();
        let mut actor_keys = AuthorizationKeyring::new();
        actor_keys
            .insert(POLICY_KEY_ID, &internal_signer.verifying_key_bytes())
            .unwrap();

        let artifact_limits = AuthorizationArtifactLimits::new(64 * 1_024, 100).unwrap();
        let proof_limits = AuthorizationProofLimits::new(8 * 1_024, 32, 64).unwrap();
        let policies = VerifiedAuthorizationStore::new(keyring, artifact_limits);
        let bundle = AuthorizationPolicyBundle {
            schema_version: AUTHORIZATION_BUNDLE_SCHEMA_VERSION,
            tenant_id: "tenant-a".into(),
            bundle_sequence: 3,
            policy_version: "policy-v3".into(),
            revoke_epoch: bundle_revoke_epoch,
            valid_from_epoch_ms: NOW_MS - 60_000,
            expires_at_epoch_ms: NOW_MS + 600_000,
            grants: vec![AuthorizationPolicyGrant {
                grant_id: "allow-start".into(),
                actor_ids: vec!["user-1".into()],
                roles: vec!["approver".into()],
                required_capabilities: vec!["workflow.start".into()],
                workflow_type: "order".into(),
                workflow_version: "1".into(),
                active_node_id: "start".into(),
                action: "START".into(),
                effect: AuthorizationPolicyEffect::Allow.into(),
                priority: 10,
                project_id: String::new(),
            }],
            catalog_version: 0,
            resource_grants: Vec::new(),
            resource_catalog: Vec::new(),
            actor_revoke_epochs: Vec::new(),
            signing_key_id: String::new(),
            content_hash: Vec::new(),
            signature: Vec::new(),
        };
        let sealed = AuthorizationBundleCodec::seal(
            bundle,
            POLICY_KEY_ID,
            &internal_signer,
            artifact_limits,
        )
        .unwrap();
        policies.install_signed_bundle(&sealed).unwrap();

        let provider =
            EmbeddedAuthorizationProvider::new(actor_keys, workload_keys, proof_limits, policies)
                .with_txn_token_verifier(build_txn_verifier(tts_key, require_req_wl_match));
        (provider, internal_signer)
    }

    fn seal_workload(
        signer: &Ed25519Signer,
        tenant_id: &str,
        workload_id: &str,
        command_id: &str,
    ) -> Vec<u8> {
        let limits = AuthorizationProofLimits::new(8 * 1_024, 32, 64).unwrap();
        WorkloadProofCodec::seal(
            SignedWorkloadContext {
                schema_version: AUTHORIZATION_PROOF_SCHEMA_VERSION,
                tenant_id: tenant_id.into(),
                workload_id: workload_id.into(),
                command_id: command_id.into(),
                issued_at_epoch_ms: NOW_MS - 10_000,
                expires_at_epoch_ms: NOW_MS + 60_000,
                signing_key_id: String::new(),
                content_hash: Vec::new(),
                signature: Vec::new(),
            },
            POLICY_KEY_ID,
            signer,
            limits,
        )
        .unwrap()
    }

    fn make_request<'a>(
        tenant_id: &'a TenantId,
        command_id: &'a CommandId,
        workflow_type: &'a WorkflowType,
        workflow_version: &'a WorkflowVersion,
        token: &'a [u8],
        workload_proof: &'a [u8],
        evaluated_at_epoch_ms: u64,
    ) -> AuthorizationRequest<'a> {
        AuthorizationRequest {
            tenant_id,
            command_id,
            evaluated_at_epoch_ms,
            actor_proof: token,
            actor_proof_kind: ActorProofKind::TxnToken,
            workload_proof,
            workflow_type,
            workflow_version,
            active_node_id: "start",
            action: "START",
            project_id: None,
            resource: None,
        }
    }

    #[test]
    fn valid_txntoken_verifies_eddsa_and_maps_all_claims_and_authorizes() {
        let tts_key = tts_signing_key();
        let token = sign_compact_jws(&valid_header(), &valid_payload(), &tts_key);
        let (provider, workload_signer) = build_provider(&tts_key, true, 2);

        let tenant_id = TenantId::new("tenant-a").unwrap();
        let command_id = CommandId::new("cmd-1").unwrap();
        let workflow_type = WorkflowType::new("order").unwrap();
        let workflow_version = WorkflowVersion::new("1").unwrap();
        let workload_proof = seal_workload(&workload_signer, "tenant-a", WORKLOAD_SPIFFE, "cmd-1");
        let req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            token.as_bytes(),
            &workload_proof,
            NOW_MS,
        );

        let verified = provider.verify_actor(&req).unwrap();
        assert_eq!(verified.tenant_id, "tenant-a");
        assert_eq!(verified.actor_id, "user-1");
        assert_eq!(verified.roles, vec!["approver", "operator"]);
        assert_eq!(
            verified.capabilities,
            vec!["task.complete", "workflow.start"]
        );
        assert_eq!(verified.revoke_epoch, 2);
        assert_eq!(
            verified.audience_workload_id.as_deref(),
            Some(WORKLOAD_SPIFFE)
        );
        assert_eq!(
            verified.impersonation_ticket_id.as_deref(),
            Some("SUP-2026-991")
        );
        // Only outermost act.sub is mapped; nested act is audit-only.
        assert_eq!(
            verified.act_sub.as_deref(),
            Some("spiffe://prod-vn/ns/bpmp/sa/task-orchestrator")
        );
        assert_eq!(
            verified.scope.as_deref(),
            Some("bpmp:user_task:complete ods:customer_case:update")
        );
        assert_eq!(verified.txn_id.as_deref(), Some("txn_0193a92b"));
        assert_eq!(verified.zookie.as_deref(), Some("zk_00000000000000000002"));
        assert_eq!(
            verified.attributes,
            vec![
                ActorAttribute {
                    key: "region".into(),
                    values: vec!["NORTH".into(), "SOUTH".into()],
                },
                ActorAttribute {
                    key: "tier".into(),
                    values: vec!["enterprise".into()],
                },
            ]
        );

        let principal = provider.authorize(&req).unwrap();
        assert_eq!(principal.actor_id.as_str(), "user-1");
        assert_eq!(principal.roles, vec!["approver", "operator"]);
        assert_eq!(principal.workload_id, WORKLOAD_SPIFFE);
        assert_eq!(principal.policy_version.as_str(), "policy-v3");
        assert_eq!(principal.revoke_epoch, 2);
        assert_eq!(principal.matched_grant_ids, vec!["allow-start"]);
    }

    #[test]
    fn valid_txntoken_supports_list_attributes_and_string_aud() {
        let tts_key = tts_signing_key();
        let verifier = build_txn_verifier(&tts_key, false);
        let mut payload = valid_payload();
        payload["aud"] = json!(TRUST_DOMAIN);
        payload["tctx"]["attributes"] = json!([
            { "key": "dept", "values": ["finance", "audit", "finance"] }
        ]);
        let token = sign_compact_jws(&valid_header(), &payload, &tts_key);

        let claims = verifier.verify(&token, NOW_SECS).unwrap();
        assert_eq!(
            claims.scopes,
            vec!["bpmp:user_task:complete", "ods:customer_case:update"]
        );
        assert_eq!(
            claims.attributes,
            vec![ActorAttribute {
                key: "dept".into(),
                values: vec!["audit".into(), "finance".into()],
            }]
        );
    }

    #[test]
    fn rejects_wrong_typ_header() {
        let tts_key = tts_signing_key();
        let verifier = build_txn_verifier(&tts_key, false);
        let header = json!({
            "alg": TXN_TOKEN_ALGORITHM,
            "typ": "JWT",
            "kid": TTS_KEY_ID,
        });
        let token = sign_compact_jws(&header, &valid_payload(), &tts_key);
        assert_eq!(
            verifier.verify(&token, NOW_SECS),
            Err(TxnTokenVerificationError::InvalidTokenType("JWT".into()))
        );
    }

    #[test]
    fn rejects_algorithm_confusion_attacks() {
        let tts_key = tts_signing_key();
        let verifier = build_txn_verifier(&tts_key, false);
        for bad_alg in ["none", "HS256", "RS256", "ES256", ""] {
            let header = json!({
                "alg": bad_alg,
                "typ": TXN_TOKEN_MEDIA_TYPE,
                "kid": TTS_KEY_ID,
            });
            let token = sign_compact_jws(&header, &valid_payload(), &tts_key);
            assert_eq!(
                verifier.verify(&token, NOW_SECS),
                Err(TxnTokenVerificationError::UnsupportedAlgorithm(
                    bad_alg.to_owned()
                ))
            );
        }
    }

    #[test]
    fn rejects_missing_or_unknown_kid() {
        let tts_key = tts_signing_key();
        let verifier = build_txn_verifier(&tts_key, false);

        let missing_kid_header = json!({
            "alg": TXN_TOKEN_ALGORITHM,
            "typ": TXN_TOKEN_MEDIA_TYPE,
        });
        let missing_kid_token = sign_compact_jws(&missing_kid_header, &valid_payload(), &tts_key);
        assert_eq!(
            verifier.verify(&missing_kid_token, NOW_SECS),
            Err(TxnTokenVerificationError::MissingKeyId)
        );

        let unknown_kid_header = json!({
            "alg": TXN_TOKEN_ALGORITHM,
            "typ": TXN_TOKEN_MEDIA_TYPE,
            "kid": "tts-unknown-key",
        });
        let unknown_kid_token = sign_compact_jws(&unknown_kid_header, &valid_payload(), &tts_key);
        assert_eq!(
            verifier.verify(&unknown_kid_token, NOW_SECS),
            Err(TxnTokenVerificationError::UnknownKey(
                "tts-unknown-key".into()
            ))
        );
    }

    #[test]
    fn rejects_invalid_or_tampered_signature() {
        let tts_key = tts_signing_key();
        let rogue_key = SigningKey::from_bytes(&[99; 32]);
        let verifier = build_txn_verifier(&tts_key, false);

        // Signed with a different Ed25519 private key claiming trusted kid.
        let rogue_token = sign_compact_jws(&valid_header(), &valid_payload(), &rogue_key);
        assert_eq!(
            verifier.verify(&rogue_token, NOW_SECS),
            Err(TxnTokenVerificationError::InvalidSignature)
        );

        // Tamper with payload segment while keeping original signature.
        let valid_token = sign_compact_jws(&valid_header(), &valid_payload(), &tts_key);
        let parts = valid_token.split('.').collect::<Vec<_>>();
        let mut tampered_payload = valid_payload();
        tampered_payload["sub"] = json!("admin-escalated");
        let tampered_payload_b64 =
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&tampered_payload).unwrap());
        let tampered_token = format!("{}.{}.{}", parts[0], tampered_payload_b64, parts[2]);
        assert_eq!(
            verifier.verify(&tampered_token, NOW_SECS),
            Err(TxnTokenVerificationError::InvalidSignature)
        );
    }

    #[test]
    fn rejects_expired_or_future_issued_tokens_with_clock_skew_boundaries() {
        let tts_key = tts_signing_key();
        let verifier = build_txn_verifier(&tts_key, false);
        let (provider, workload_signer) = build_provider(&tts_key, false, 1);

        // exp == now - clock_skew (5s): must fail closed (`exp > now - clock_skew` is false).
        let mut expired_payload = valid_payload();
        expired_payload["iat"] = json!(NOW_SECS - 120);
        expired_payload["exp"] = json!(NOW_SECS - 5);
        let expired_token = sign_compact_jws(&valid_header(), &expired_payload, &tts_key);
        assert_eq!(
            verifier.verify(&expired_token, NOW_SECS),
            Err(TxnTokenVerificationError::OutsideValidityWindow)
        );

        let tenant_id = TenantId::new("tenant-a").unwrap();
        let command_id = CommandId::new("cmd-exp").unwrap();
        let workflow_type = WorkflowType::new("order").unwrap();
        let workflow_version = WorkflowVersion::new("1").unwrap();
        let workload_proof =
            seal_workload(&workload_signer, "tenant-a", WORKLOAD_SPIFFE, "cmd-exp");
        let req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            expired_token.as_bytes(),
            &workload_proof,
            NOW_MS,
        );
        assert_eq!(
            provider.verify_proofs(&req),
            Err(AuthorizationError::ActorProofOutsideValidity)
        );

        // exp == now - clock_skew + 1: inside clock skew tolerance -> accepted.
        let mut skew_ok_payload = valid_payload();
        skew_ok_payload["iat"] = json!(NOW_SECS - 120);
        skew_ok_payload["exp"] = json!(NOW_SECS - 4);
        let skew_ok_token = sign_compact_jws(&valid_header(), &skew_ok_payload, &tts_key);
        assert!(verifier.verify(&skew_ok_token, NOW_SECS).is_ok());

        // iat == now + clock_skew + 1: issued too far in the future -> rejected.
        let mut future_payload = valid_payload();
        future_payload["iat"] = json!(NOW_SECS + 6);
        future_payload["exp"] = json!(NOW_SECS + 180);
        let future_token = sign_compact_jws(&valid_header(), &future_payload, &tts_key);
        assert_eq!(
            verifier.verify(&future_token, NOW_SECS),
            Err(TxnTokenVerificationError::OutsideValidityWindow)
        );

        // Lifetime exceeding max_ttl_seconds (300s) -> rejected.
        let mut long_ttl_payload = valid_payload();
        long_ttl_payload["iat"] = json!(NOW_SECS - 10);
        long_ttl_payload["exp"] = json!(NOW_SECS + 301);
        let long_ttl_token = sign_compact_jws(&valid_header(), &long_ttl_payload, &tts_key);
        assert_eq!(
            verifier.verify(&long_ttl_token, NOW_SECS),
            Err(TxnTokenVerificationError::TokenLifetimeExceeded)
        );
    }

    #[test]
    fn rejects_wrong_audience_and_tenant_mismatch() {
        let tts_key = tts_signing_key();
        let (provider, workload_signer) = build_provider(&tts_key, false, 1);

        let mut wrong_aud_payload = valid_payload();
        wrong_aud_payload["aud"] = json!(["urn:platform:trust-domain:other-env"]);
        let wrong_aud_token = sign_compact_jws(&valid_header(), &wrong_aud_payload, &tts_key);

        let tenant_id = TenantId::new("tenant-a").unwrap();
        let command_id = CommandId::new("cmd-aud").unwrap();
        let workflow_type = WorkflowType::new("order").unwrap();
        let workflow_version = WorkflowVersion::new("1").unwrap();
        let workload_proof =
            seal_workload(&workload_signer, "tenant-a", WORKLOAD_SPIFFE, "cmd-aud");
        let wrong_aud_req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            wrong_aud_token.as_bytes(),
            &workload_proof,
            NOW_MS,
        );
        assert!(matches!(
            provider.verify_proofs(&wrong_aud_req),
            Err(AuthorizationError::InvalidActorProof(_))
        ));

        // Tenant mismatch between tctx.tenant_id and command request tenant_id.
        let mut other_tenant_payload = valid_payload();
        other_tenant_payload["tctx"]["tenant_id"] = json!("tenant-b");
        let other_tenant_token = sign_compact_jws(&valid_header(), &other_tenant_payload, &tts_key);
        let tenant_mismatch_req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            other_tenant_token.as_bytes(),
            &workload_proof,
            NOW_MS,
        );
        assert_eq!(
            provider.verify_proofs(&tenant_mismatch_req),
            Err(AuthorizationError::ScopeMismatch)
        );
    }

    #[test]
    fn enforces_req_wl_and_revocation_epoch_and_zookie() {
        let tts_key = tts_signing_key();
        let (provider, workload_signer) = build_provider(&tts_key, true, 5);

        let tenant_id = TenantId::new("tenant-a").unwrap();
        let command_id = CommandId::new("cmd-wl").unwrap();
        let workflow_type = WorkflowType::new("order").unwrap();
        let workflow_version = WorkflowVersion::new("1").unwrap();

        // Workload mismatch when require_req_wl_match == true.
        let mut fresh_payload = valid_payload();
        fresh_payload["tctx"]["authz_epoch"] = json!(5);
        let fresh_token = sign_compact_jws(&valid_header(), &fresh_payload, &tts_key);
        let other_workload = seal_workload(
            &workload_signer,
            "tenant-a",
            "spiffe://prod-vn/ns/edge/sa/other-gateway",
            "cmd-wl",
        );
        let wl_mismatch_req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            fresh_token.as_bytes(),
            &other_workload,
            NOW_MS,
        );
        assert_eq!(
            provider.verify_proofs(&wl_mismatch_req),
            Err(AuthorizationError::WorkloadAudienceMismatch)
        );

        // Revoked token (authz_epoch 2 < bundle required_revoke_epoch 5).
        let stale_token = sign_compact_jws(&valid_header(), &valid_payload(), &tts_key);
        let matching_workload =
            seal_workload(&workload_signer, "tenant-a", WORKLOAD_SPIFFE, "cmd-wl");
        let revoked_req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            stale_token.as_bytes(),
            &matching_workload,
            NOW_MS,
        );
        assert_eq!(
            provider.verify_proofs(&revoked_req),
            Err(AuthorizationError::Denied("ACTOR_PROOF_REVOKED".into()))
        );

        // Zookie-only token with stale zookie sequence (zk_0003 < 5) is also revoked.
        let mut zookie_only_payload = valid_payload();
        zookie_only_payload["tctx"]
            .as_object_mut()
            .unwrap()
            .remove("authz_epoch");
        zookie_only_payload["tctx"]["zookie"] = json!("zk_0003");
        let zookie_stale_token = sign_compact_jws(&valid_header(), &zookie_only_payload, &tts_key);
        let zookie_revoked_req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            zookie_stale_token.as_bytes(),
            &matching_workload,
            NOW_MS,
        );
        assert_eq!(
            provider.verify_proofs(&zookie_revoked_req),
            Err(AuthorizationError::Denied("ACTOR_PROOF_REVOKED".into()))
        );

        // Malformed zookie fails closed.
        let mut bad_zookie_payload = valid_payload();
        bad_zookie_payload["tctx"]["zookie"] = json!("not-a-zookie");
        let bad_zookie_token = sign_compact_jws(&valid_header(), &bad_zookie_payload, &tts_key);
        let verifier = build_txn_verifier(&tts_key, false);
        assert_eq!(
            verifier.verify(&bad_zookie_token, NOW_SECS),
            Err(TxnTokenVerificationError::InvalidZookie)
        );
    }

    #[test]
    fn rejects_malformed_jws_padding_missing_sub_or_txn_and_unconfigured_verifier() {
        let tts_key = tts_signing_key();
        let verifier = build_txn_verifier(&tts_key, false);

        // Reject compact JWS with wrong segment count or base64 padding.
        assert!(matches!(
            verifier.verify("only.two", NOW_SECS),
            Err(TxnTokenVerificationError::MalformedToken(_))
        ));
        assert!(matches!(
            verifier.verify("a.b.c.d", NOW_SECS),
            Err(TxnTokenVerificationError::MalformedToken(_))
        ));
        let valid_token = sign_compact_jws(&valid_header(), &valid_payload(), &tts_key);
        let padded_token = format!("{valid_token}=");
        assert!(matches!(
            verifier.verify(&padded_token, NOW_SECS),
            Err(TxnTokenVerificationError::MalformedToken(_))
        ));

        // Missing sub or txn must fail closed.
        let mut empty_sub_payload = valid_payload();
        empty_sub_payload["sub"] = json!("   ");
        let empty_sub_token = sign_compact_jws(&valid_header(), &empty_sub_payload, &tts_key);
        assert!(matches!(
            verifier.verify(&empty_sub_token, NOW_SECS),
            Err(TxnTokenVerificationError::InvalidClaims(_))
        ));

        let mut empty_txn_payload = valid_payload();
        empty_txn_payload["txn"] = json!("");
        let empty_txn_token = sign_compact_jws(&valid_header(), &empty_txn_payload, &tts_key);
        assert!(matches!(
            verifier.verify(&empty_txn_token, NOW_SECS),
            Err(TxnTokenVerificationError::InvalidClaims(_))
        ));

        // Unconfigured TxnTokenVerifier fails closed with Unavailable.
        let signer = Ed25519Signer::from_bytes(&[11; 32]);
        let mut keys = AuthorizationKeyring::new();
        keys.insert(POLICY_KEY_ID, &signer.verifying_key_bytes())
            .unwrap();
        let mut workload_keys = AuthorizationKeyring::new();
        workload_keys
            .insert(POLICY_KEY_ID, &signer.verifying_key_bytes())
            .unwrap();
        let mut actor_keys = AuthorizationKeyring::new();
        actor_keys
            .insert(POLICY_KEY_ID, &signer.verifying_key_bytes())
            .unwrap();
        let policies = VerifiedAuthorizationStore::new(
            keys,
            AuthorizationArtifactLimits::new(64 * 1_024, 100).unwrap(),
        );
        let unconfigured = EmbeddedAuthorizationProvider::new(
            actor_keys,
            workload_keys,
            AuthorizationProofLimits::new(8 * 1_024, 32, 64).unwrap(),
            policies,
        );
        let tenant_id = TenantId::new("tenant-a").unwrap();
        let command_id = CommandId::new("cmd-unconf").unwrap();
        let workflow_type = WorkflowType::new("order").unwrap();
        let workflow_version = WorkflowVersion::new("1").unwrap();
        let workload_proof = seal_workload(&signer, "tenant-a", WORKLOAD_SPIFFE, "cmd-unconf");
        let req = make_request(
            &tenant_id,
            &command_id,
            &workflow_type,
            &workflow_version,
            valid_token.as_bytes(),
            &workload_proof,
            NOW_MS,
        );
        assert!(matches!(
            unconfigured.verify_proofs(&req),
            Err(AuthorizationError::Unavailable(_))
        ));
    }
}
