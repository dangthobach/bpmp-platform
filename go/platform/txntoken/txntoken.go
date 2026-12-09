package txntoken

import (
	"crypto/ed25519"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/golang-jwt/jwt/v5"
)

// IETF OAuth Transaction Tokens (draft-ietf-oauth-transaction-tokens-11) & RFC 8693 constants.
const (
	HeaderName             = "Txn-Token"
	TokenMediaType         = "txntoken+jwt"
	GrantTypeTokenExchange = "urn:ietf:params:oauth:grant-type:token-exchange"
	TokenTypeTxnToken      = "urn:ietf:params:oauth:token-type:txn_token"
	TokenTypeAccessToken   = "urn:ietf:params:oauth:token-type:access_token"
	DefaultTTL             = 180 * time.Second
	MaxAllowedTTL          = 5 * time.Minute
)

var (
	ErrInvalidTxnToken      = errors.New("txntoken: invalid or malformed transaction token")
	ErrScopeEscalation      = errors.New("txntoken: requested scope exceeds parent transaction scope")
	ErrDelegationNotAllowed = errors.New("txntoken: acting workload is not authorized by may_act")
)

// ActorClaim models RFC 8693 §4.1 nested delegation chain (`act`).
// Authorization MUST ONLY evaluate the outermost ActorClaim.Sub; nested Act entries are audit-only.
type ActorClaim struct {
	Sub string      `json:"sub"`
	Act *ActorClaim `json:"act,omitempty"`
}

// TransactionContext carries immutable transaction-scoped authorization attributes (`tctx`).
type TransactionContext struct {
	TenantID              string   `json:"tenant_id"`
	AuthzEpoch            uint64   `json:"authz_epoch"`
	Roles                 []string `json:"roles,omitempty"`
	Capabilities          []string `json:"capabilities,omitempty"`
	OrgUnitIDs            []string `json:"org_unit_ids,omitempty"`
	ActiveTaskID          string   `json:"active_task_id,omitempty"`
	ProcessInstanceID     string   `json:"process_instance_id,omitempty"`
	Zookie                string   `json:"zookie,omitempty"`
	ImpersonationTicketID string   `json:"impersonation_ticket_id,omitempty"`
}

// RequestContext carries edge request metadata (`rctx`) for ABAC & audit.
type RequestContext struct {
	ReqIP   string   `json:"req_ip,omitempty"`
	AuthAMR []string `json:"auth_amr,omitempty"`
	Channel string   `json:"channel,omitempty"`
}

// Claims represents the signed JWT payload of a BPMP Transaction Token (Authorization.md §3.2).
type Claims struct {
	jwt.RegisteredClaims
	Txn    string             `json:"txn"`
	ReqWL  string             `json:"req_wl"`
	Scope  string             `json:"scope"`
	Act    *ActorClaim        `json:"act,omitempty"`
	MayAct *ActorClaim        `json:"may_act,omitempty"`
	Tctx   TransactionContext `json:"tctx"`
	Rctx   RequestContext     `json:"rctx,omitempty"`
}

// OuterActor returns ONLY the outermost `act.sub` (RFC 8693 security rule: never authorize on nested `act`).
func (c Claims) OuterActor() string {
	if c.Act == nil {
		return ""
	}
	return c.Act.Sub
}

// Scopes returns the space-delimited scope list parsed into a slice.
func (c Claims) Scopes() []string {
	return strings.Fields(c.Scope)
}

// Signer mints and exchanges short-lived EdDSA Transaction Tokens (TTS core).
type Signer struct {
	issuer      string
	trustDomain string
	keyID       string
	privateKey  ed25519.PrivateKey
	ttl         time.Duration
}

func NewEdDSASigner(issuer, trustDomain, keyID string, privateKey ed25519.PrivateKey, ttl time.Duration) (*Signer, error) {
	if strings.TrimSpace(issuer) == "" || strings.TrimSpace(trustDomain) == "" || strings.TrimSpace(keyID) == "" {
		return nil, errors.New("txntoken: issuer, trustDomain, and keyID are required")
	}
	if len(privateKey) != ed25519.PrivateKeySize {
		return nil, errors.New("txntoken: invalid Ed25519 private key")
	}
	if ttl <= 0 {
		ttl = DefaultTTL
	}
	if ttl > MaxAllowedTTL {
		return nil, fmt.Errorf("txntoken: TTL %v exceeds maximum allowed %v", ttl, MaxAllowedTTL)
	}
	return &Signer{
		issuer:      issuer,
		trustDomain: trustDomain,
		keyID:       keyID,
		privateKey:  privateKey,
		ttl:         ttl,
	}, nil
}

// TTL returns the configured transaction token lifetime.
func (s *Signer) TTL() time.Duration { return s.ttl }

// Issuer returns the configured token issuer URI.
func (s *Signer) Issuer() string { return s.issuer }

// TrustDomain returns the configured trust domain audience.
func (s *Signer) TrustDomain() string { return s.trustDomain }

// KeyID returns the configured EdDSA signing key identifier.
func (s *Signer) KeyID() string { return s.keyID }

// Verifier derives a matching EdDSA Verifier using the signer's public key.
func (s *Signer) Verifier(clockSkew time.Duration) (*Verifier, error) {
	if s == nil || len(s.privateKey) != ed25519.PrivateKeySize {
		return nil, errors.New("txntoken: signer is not initialized")
	}
	pub, ok := s.privateKey.Public().(ed25519.PublicKey)
	if !ok || len(pub) != ed25519.PublicKeySize {
		return nil, errors.New("txntoken: failed to derive Ed25519 public key")
	}
	return NewEdDSAVerifier(s.issuer, s.trustDomain, map[string]ed25519.PublicKey{s.keyID: pub}, clockSkew)
}

type IssueRequest struct {
	TxnID  string
	Sub    string
	ReqWL  string
	Scopes []string
	Act    *ActorClaim
	MayAct *ActorClaim
	Tctx   TransactionContext
	Rctx   RequestContext
	Now    time.Time
}

func (s *Signer) Issue(req IssueRequest) (string, error) {
	if strings.TrimSpace(req.TxnID) == "" || strings.TrimSpace(req.Sub) == "" || strings.TrimSpace(req.Tctx.TenantID) == "" {
		return "", ErrInvalidTxnToken
	}
	if !strings.HasPrefix(req.ReqWL, "spiffe://") {
		return "", fmt.Errorf("%w: req_wl must be a SPIFFE URI", ErrInvalidTxnToken)
	}
	now := req.Now.UTC()
	if now.IsZero() {
		now = time.Now().UTC()
	}
	claims := Claims{
		RegisteredClaims: jwt.RegisteredClaims{
			Issuer:    s.issuer,
			Subject:   req.Sub,
			Audience:  jwt.ClaimStrings{s.trustDomain},
			IssuedAt:  jwt.NewNumericDate(now),
			ExpiresAt: jwt.NewNumericDate(now.Add(s.ttl)),
		},
		Txn:    req.TxnID,
		ReqWL:  req.ReqWL,
		Scope:  strings.Join(uniqueSortedScopes(req.Scopes), " "),
		Act:    req.Act,
		MayAct: req.MayAct,
		Tctx:   req.Tctx,
		Rctx:   req.Rctx,
	}
	token := jwt.NewWithClaims(jwt.SigningMethodEdDSA, claims)
	token.Header["typ"] = TokenMediaType
	token.Header["kid"] = s.keyID
	return token.SignedString(s.privateKey)
}

// ReplaceAndDownscope implements TTS Replacement Flow / RFC 8693 Delegation with progressive downscoping:
//  - Preserves immutable txn, sub, aud, and tctx (tenant_id, authz_epoch, zookie).
//  - Enforces requestedScopes ⊆ parent.Scopes (never allows privilege escalation).
//  - Checks may_act if present on parent token.
//  - Records actingWorkloadSPIFFE as the new outermost `act` while chaining previous `act` for audit.
func (s *Signer) ReplaceAndDownscope(
	verifier *Verifier,
	parentToken string,
	actingWorkloadSPIFFE string,
	requestedScopes []string,
	now time.Time,
) (string, error) {
	if verifier == nil || !strings.HasPrefix(actingWorkloadSPIFFE, "spiffe://") {
		return "", ErrInvalidTxnToken
	}
	parent, err := verifier.Verify(parentToken, now)
	if err != nil {
		return "", err
	}
	if parent.MayAct != nil && parent.MayAct.Sub != "" && parent.MayAct.Sub != actingWorkloadSPIFFE {
		return "", ErrDelegationNotAllowed
	}
	parentScopeSet := make(map[string]struct{}, len(parent.Scopes()))
	for _, sc := range parent.Scopes() {
		parentScopeSet[sc] = struct{}{}
	}
	normalizedRequested := uniqueSortedScopes(requestedScopes)
	for _, want := range normalizedRequested {
		if _, ok := parentScopeSet[want]; !ok {
			return "", fmt.Errorf("%w: %q not present in parent scope", ErrScopeEscalation, want)
		}
	}
	nextAct := &ActorClaim{
		Sub: actingWorkloadSPIFFE,
		Act: parent.Act,
	}
	nextTctx := parent.Tctx
	if len(parent.Tctx.Capabilities) > 0 {
		nextTctx.Capabilities = normalizedRequested
	}
	return s.Issue(IssueRequest{
		TxnID:  parent.Txn,
		Sub:    parent.Subject,
		ReqWL:  parent.ReqWL,
		Scopes: normalizedRequested,
		Act:    nextAct,
		Tctx:   nextTctx,
		Rctx:   parent.Rctx,
		Now:    now,
	})
}

// Verifier cryptographically validates incoming `Txn-Token` JWTs (fail-closed).
type Verifier struct {
	issuer      string
	trustDomain string
	keys        map[string]ed25519.PublicKey
	clockSkew   time.Duration
}

func NewEdDSAVerifier(issuer, trustDomain string, keys map[string]ed25519.PublicKey, clockSkew time.Duration) (*Verifier, error) {
	if strings.TrimSpace(issuer) == "" || strings.TrimSpace(trustDomain) == "" || len(keys) == 0 {
		return nil, errors.New("txntoken: issuer, trustDomain, and at least one public key are required")
	}
	copied := make(map[string]ed25519.PublicKey, len(keys))
	for k, pub := range keys {
		if len(pub) != ed25519.PublicKeySize {
			return nil, fmt.Errorf("txntoken: invalid Ed25519 public key for kid %q", k)
		}
		copied[k] = pub
	}
	return &Verifier{
		issuer:      issuer,
		trustDomain: trustDomain,
		keys:        copied,
		clockSkew:   clockSkew,
	}, nil
}

func (v *Verifier) Verify(raw string, now time.Time) (Claims, error) {
	if strings.TrimSpace(raw) == "" {
		return Claims{}, ErrInvalidTxnToken
	}
	if now.IsZero() {
		now = time.Now().UTC()
	}
	var claims Claims
	parser := jwt.NewParser(
		jwt.WithValidMethods([]string{jwt.SigningMethodEdDSA.Alg()}),
		jwt.WithIssuer(v.issuer),
		jwt.WithAudience(v.trustDomain),
		jwt.WithTimeFunc(func() time.Time { return now }),
		jwt.WithLeeway(v.clockSkew),
		jwt.WithIssuedAt(),
		jwt.WithExpirationRequired(),
	)
	token, err := parser.ParseWithClaims(raw, &claims, func(tok *jwt.Token) (any, error) {
		if typ, _ := tok.Header["typ"].(string); typ != TokenMediaType {
			return nil, fmt.Errorf("%w: unexpected typ %q", ErrInvalidTxnToken, typ)
		}
		kid, _ := tok.Header["kid"].(string)
		pub, ok := v.keys[kid]
		if !ok {
			return nil, fmt.Errorf("%w: unknown kid %q", ErrInvalidTxnToken, kid)
		}
		return pub, nil
	})
	if err != nil || !token.Valid {
		return Claims{}, fmt.Errorf("%w: %v", ErrInvalidTxnToken, err)
	}
	if claims.IssuedAt == nil || claims.ExpiresAt == nil {
		return Claims{}, ErrInvalidTxnToken
	}
	if claims.ExpiresAt.Time.Sub(claims.IssuedAt.Time) > MaxAllowedTTL {
		return Claims{}, fmt.Errorf("%w: lifetime exceeds max %v", ErrInvalidTxnToken, MaxAllowedTTL)
	}
	if claims.Txn == "" || claims.Subject == "" || claims.Tctx.TenantID == "" {
		return Claims{}, ErrInvalidTxnToken
	}
	return claims, nil
}

func uniqueSortedScopes(in []string) []string {
	seen := make(map[string]struct{}, len(in))
	out := make([]string, 0, len(in))
	for _, s := range in {
		trimmed := strings.TrimSpace(s)
		if trimmed == "" {
			continue
		}
		if _, dup := seen[trimmed]; !dup {
			seen[trimmed] = struct{}{}
			out = append(out, trimmed)
		}
	}
	return out
}
