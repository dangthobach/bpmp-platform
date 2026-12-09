package gateway

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"strconv"
	"strings"
	"time"

	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	platformauthz "github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/txntoken"
	"google.golang.org/protobuf/proto"
)

const (
	ttsExchangePath      = "/internal/v1/tts/exchange"
	maxTTSBodyBytes      = 64 << 10
	defaultTTSClockSkew  = 30 * time.Second
	defaultGatewaySPIFFE = "spiffe://bpmp.internal/ns/edge/sa/api-gateway"
)

// TTSService implements the gateway-embedded Transaction Token Service (RFC 8693 +
// draft-ietf-oauth-transaction-tokens) backed by an EdDSA txntoken.Signer.
type TTSService struct {
	signer       *txntoken.Signer
	verifier     *txntoken.Verifier
	defaultReqWL string
}

// NewTTSService creates a TTSService with a derived verifier for replacement/downscoping flows.
func NewTTSService(signer *txntoken.Signer, defaultReqWL string) (*TTSService, error) {
	if signer == nil {
		return nil, errors.New("txntoken signer is required")
	}
	verifier, err := signer.Verifier(defaultTTSClockSkew)
	if err != nil {
		return nil, err
	}
	reqWL := strings.TrimSpace(defaultReqWL)
	if reqWL == "" {
		reqWL = defaultGatewaySPIFFE
	}
	if !strings.HasPrefix(reqWL, "spiffe://") {
		return nil, errors.New("TTS default requesting workload must be a SPIFFE URI")
	}
	return &TTSService{
		signer:       signer,
		verifier:     verifier,
		defaultReqWL: reqWL,
	}, nil
}

// WithTxnTokenSigner configures the Transaction Token Service (TTS) on the gateway Handler.
// When enabled, POST /internal/v1/tts/exchange is mounted and upstream proxy requests attach
// short-lived EdDSA transaction tokens in the `Txn-Token` header (never inside `Authorization`).
func WithTxnTokenSigner(signer *txntoken.Signer) HandlerOption {
	return func(h *Handler) error {
		if signer == nil {
			return errors.New("txntoken signer is required")
		}
		reqWL := defaultGatewaySPIFFE
		if h.workload != nil && strings.TrimSpace(h.workload.id) != "" {
			reqWL = "spiffe://bpmp.internal/ns/edge/sa/" + strings.TrimSpace(h.workload.id)
		}
		svc, err := NewTTSService(signer, reqWL)
		if err != nil {
			return err
		}
		h.txnSigner = signer
		h.ttsService = svc
		return nil
	}
}

type ttsExchangeRequest struct {
	GrantType          string   `json:"grant_type"`
	RequestedTokenType string   `json:"requested_token_type"`
	SubjectToken       string   `json:"subject_token,omitempty"`
	SubjectTokenType   string   `json:"subject_token_type,omitempty"`
	Scope              string   `json:"scope,omitempty"`
	Scopes             []string `json:"scopes,omitempty"`
	ReqWL              string   `json:"req_wl,omitempty"`
	ActingWorkload     string   `json:"acting_workload,omitempty"`
	MayAct             string   `json:"may_act,omitempty"`
	TenantID           string   `json:"tenant_id,omitempty"`
	Zookie             string   `json:"zookie,omitempty"`
	ActiveTaskID       string   `json:"active_task_id,omitempty"`
	ProcessInstanceID  string   `json:"process_instance_id,omitempty"`
	AuthzEpoch         uint64   `json:"authz_epoch,omitempty"`
	OrgUnitIDs         []string `json:"org_unit_ids,omitempty"`
	AuthAMR            []string `json:"auth_amr,omitempty"`
	Channel            string   `json:"channel,omitempty"`
}

type ttsExchangeResponse struct {
	AccessToken     string `json:"access_token"`
	IssuedTokenType string `json:"issued_token_type"`
	TokenType       string `json:"token_type"`
	ExpiresIn       int64  `json:"expires_in"`
	Scope           string `json:"scope,omitempty"`
	Txn             string `json:"txn"`
}

func (h *Handler) handleTTSExchange(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("Pragma", "no-cache")
	if h.txnSigner == nil || h.ttsService == nil {
		writeError(w, errUpstream)
		return
	}

	req, err := parseTTSExchangeRequest(w, r)
	if err != nil {
		writeError(w, errInvalid)
		return
	}
	if req.GrantType != txntoken.GrantTypeTokenExchange ||
		req.RequestedTokenType != txntoken.TokenTypeTxnToken {
		writeError(w, errInvalid)
		return
	}

	now := h.now().UTC()
	requestedScopes := collectRequestedScopes(req.Scope, req.Scopes)

	// RFC 8693 Replacement / Progressive Downscoping flow when subject_token_type is txn_token.
	if req.SubjectTokenType == txntoken.TokenTypeTxnToken {
		parentToken := strings.TrimSpace(req.SubjectToken)
		if parentToken == "" {
			parentToken = strings.TrimSpace(r.Header.Get(txntoken.HeaderName))
		}
		if parentToken == "" {
			writeError(w, errUnauthorized)
			return
		}
		actingWL := strings.TrimSpace(req.ActingWorkload)
		if actingWL == "" {
			actingWL = strings.TrimSpace(req.ReqWL)
		}
		if actingWL == "" {
			actingWL = h.ttsService.defaultReqWL
		}
		if !strings.HasPrefix(actingWL, "spiffe://") {
			writeError(w, errInvalid)
			return
		}
		parentClaims, verifyErr := h.ttsService.verifier.Verify(parentToken, now)
		if verifyErr != nil {
			writeError(w, errUnauthorized)
			return
		}
		effectiveScopes := requestedScopes
		if len(effectiveScopes) == 0 {
			effectiveScopes = parentClaims.Scopes()
		}
		replaced, replaceErr := h.txnSigner.ReplaceAndDownscope(
			h.ttsService.verifier,
			parentToken,
			actingWL,
			effectiveScopes,
			now,
		)
		if replaceErr != nil {
			switch {
			case errors.Is(replaceErr, txntoken.ErrScopeEscalation),
				errors.Is(replaceErr, txntoken.ErrDelegationNotAllowed):
				writeError(w, errForbidden)
			case errors.Is(replaceErr, txntoken.ErrInvalidTxnToken):
				writeError(w, errUnauthorized)
			default:
				writeError(w, errUpstream)
			}
			return
		}
		if parentClaims.Tctx.Zookie != "" {
			w.Header().Set(platformauthz.HeaderZookie, parentClaims.Tctx.Zookie)
		}
		writeJSON(w, http.StatusOK, ttsExchangeResponse{
			AccessToken:     replaced,
			IssuedTokenType: txntoken.TokenTypeTxnToken,
			TokenType:       "N_A",
			ExpiresIn:       int64(h.txnSigner.TTL().Seconds()),
			Scope:           strings.Join(effectiveScopes, " "),
			Txn:             parentClaims.Txn,
		})
		return
	}

	// Standard RFC 8693 initial exchange flow: verify caller's authenticated context.
	tenantHeader := strings.TrimSpace(r.Header.Get("X-BPMP-Tenant-ID"))
	if tenantHeader == "" {
		tenantHeader = strings.TrimSpace(req.TenantID)
	}
	if tenantHeader != "" && !validID(tenantHeader) {
		writeError(w, errInvalid)
		return
	}
	actor, authErr := h.authenticateTTSCaller(r, req, tenantHeader, now)
	if authErr != nil {
		writeError(w, authErr)
		return
	}

	// Enforce scope narrowing (NEVER widening beyond caller's authenticated capabilities).
	effectiveScopes, scopeErr := narrowScopes(actor.capabilities, requestedScopes)
	if scopeErr != nil {
		writeError(w, errForbidden)
		return
	}

	reqWL := strings.TrimSpace(req.ReqWL)
	if reqWL == "" {
		reqWL = h.ttsService.defaultReqWL
	}
	if !strings.HasPrefix(reqWL, "spiffe://") {
		writeError(w, errInvalid)
		return
	}

	var mayAct *txntoken.ActorClaim
	if target := strings.TrimSpace(req.MayAct); target != "" {
		if !strings.HasPrefix(target, "spiffe://") {
			writeError(w, errInvalid)
			return
		}
		mayAct = &txntoken.ActorClaim{Sub: target}
	}

	zookie := strings.TrimSpace(r.Header.Get(platformauthz.HeaderZookie))
	if zookie == "" {
		zookie = strings.TrimSpace(req.Zookie)
	}
	if zookie != "" {
		if _, parseErr := platformauthz.ParseZookie(zookie); parseErr != nil {
			writeError(w, errInvalid)
			return
		}
	}

	authzEpoch := req.AuthzEpoch
	if authzEpoch == 0 {
		if rawEpoch := strings.TrimSpace(r.Header.Get("X-Authz-Epoch")); rawEpoch != "" {
			parsed, parseErr := strconv.ParseUint(rawEpoch, 10, 64)
			if parseErr != nil {
				writeError(w, errInvalid)
				return
			}
			authzEpoch = parsed
		}
	}

	txnID := strings.TrimSpace(r.Header.Get("X-Correlation-ID"))
	if txnID == "" || !validID(txnID) {
		txnID = newTransactionID()
	}

	channel := strings.TrimSpace(req.Channel)
	if channel == "" {
		if actor.fromBrowserSession {
			channel = "portal-bff"
		} else {
			channel = "api-gateway"
		}
	}

	rawToken, issueErr := h.txnSigner.Issue(txntoken.IssueRequest{
		TxnID:  txnID,
		Sub:    actor.actorID,
		ReqWL:  reqWL,
		Scopes: effectiveScopes,
		MayAct: mayAct,
		Tctx: txntoken.TransactionContext{
			TenantID:          actor.tenantID,
			AuthzEpoch:        authzEpoch,
			Roles:             append([]string(nil), actor.roles...),
			Capabilities:      append([]string(nil), effectiveScopes...),
			OrgUnitIDs:        append([]string(nil), req.OrgUnitIDs...),
			ActiveTaskID:      strings.TrimSpace(req.ActiveTaskID),
			ProcessInstanceID: strings.TrimSpace(req.ProcessInstanceID),
			Zookie:            zookie,
		},
		Rctx: txntoken.RequestContext{
			ReqIP:   extractRequestIP(r),
			AuthAMR: append([]string(nil), req.AuthAMR...),
			Channel: channel,
		},
		Now: now,
	})
	if issueErr != nil {
		writeError(w, errUpstream)
		return
	}
	if zookie != "" {
		w.Header().Set(platformauthz.HeaderZookie, zookie)
	}
	writeJSON(w, http.StatusOK, ttsExchangeResponse{
		AccessToken:     rawToken,
		IssuedTokenType: txntoken.TokenTypeTxnToken,
		TokenType:       "N_A",
		ExpiresIn:       int64(h.txnSigner.TTL().Seconds()),
		Scope:           strings.Join(effectiveScopes, " "),
		Txn:             txnID,
	})
}

func (h *Handler) authenticateTTSCaller(
	r *http.Request,
	req ttsExchangeRequest,
	tenantHeader string,
	now time.Time,
) (authenticatedActor, error) {
	if r.Header.Get("Authorization") != "" || len(h.browserSessionTokens(r)) > 0 {
		return h.authenticateActor(r, tenantHeader, now)
	}
	// RFC 8693 allows passing subject_token directly in the form/JSON payload.
	subjectToken := strings.TrimSpace(req.SubjectToken)
	if subjectToken == "" || tenantHeader == "" {
		return authenticatedActor{}, errUnauthorized
	}
	if req.SubjectTokenType != "" && req.SubjectTokenType != txntoken.TokenTypeAccessToken {
		return authenticatedActor{}, errUnauthorized
	}
	actor, err := h.verifier.verify(subjectToken, tenantHeader, now)
	if err != nil {
		return authenticatedActor{}, errUnauthorized
	}
	return authenticatedActor{
		tenantID:     tenantHeader,
		actorID:      actor.ID,
		capabilities: actor.Capabilities,
		proofType:    authv1.ActorProofType_ACTOR_PROOF_TYPE_ORIGINAL_JWT,
		signedProof:  []byte(subjectToken),
	}, nil
}

// attachTxnTokenHeaders mints and attaches a short-lived EdDSA Transaction Token in the
// canonical `Txn-Token` header (NEVER inside `Authorization`) when h.txnSigner is configured,
// and propagates `X-Authz-Zookie` to upstream services.
func (h *Handler) attachTxnTokenHeaders(r *http.Request, upstreamHeaders http.Header, scope requestScope) error {
	zookie := strings.TrimSpace(scope.zookie)
	if zookie == "" && r != nil {
		zookie = strings.TrimSpace(r.Header.Get(platformauthz.HeaderZookie))
	}
	if zookie != "" {
		upstreamHeaders.Set(platformauthz.HeaderZookie, zookie)
	}
	if h.txnSigner == nil {
		return nil
	}
	roles := append([]string(nil), scope.roles...)
	if len(roles) == 0 && len(scope.signedActorProof) > 0 && scope.actorProofType == authv1.ActorProofType_ACTOR_PROOF_TYPE_SIGNED_INTERNAL_CONTEXT {
		var parsed authv1.SignedActorContext
		if proto.Unmarshal(scope.signedActorProof, &parsed) == nil {
			roles = append([]string(nil), parsed.GetRoles()...)
		}
	}
	reqWL := defaultGatewaySPIFFE
	if h.ttsService != nil && h.ttsService.defaultReqWL != "" {
		reqWL = h.ttsService.defaultReqWL
	}
	txnID := strings.TrimSpace(scope.correlationID)
	if txnID == "" {
		txnID = newTransactionID()
	}
	channel := "api-gateway"
	if scope.sessionBound {
		channel = "portal-bff"
	}
	now := scope.occurredAt
	if now.IsZero() {
		now = h.now().UTC()
	}
	token, err := h.txnSigner.Issue(txntoken.IssueRequest{
		TxnID:  txnID,
		Sub:    scope.actorID,
		ReqWL:  reqWL,
		Scopes: append([]string(nil), scope.capabilities...),
		Tctx: txntoken.TransactionContext{
			TenantID:     scope.tenantID,
			AuthzEpoch:   scope.authzEpoch,
			Roles:        roles,
			Capabilities: append([]string(nil), scope.capabilities...),
			Zookie:       zookie,
		},
		Rctx: txntoken.RequestContext{
			ReqIP:   extractRequestIP(r),
			Channel: channel,
		},
		Now: now,
	})
	if err != nil {
		return err
	}
	upstreamHeaders.Set(txntoken.HeaderName, token)
	return nil
}

func parseTTSExchangeRequest(w http.ResponseWriter, r *http.Request) (ttsExchangeRequest, error) {
	contentType := strings.ToLower(strings.TrimSpace(r.Header.Get("Content-Type")))
	if strings.HasPrefix(contentType, "application/x-www-form-urlencoded") {
		r.Body = http.MaxBytesReader(w, r.Body, maxTTSBodyBytes)
		if err := r.ParseForm(); err != nil {
			return ttsExchangeRequest{}, err
		}
		var epoch uint64
		if rawEpoch := strings.TrimSpace(r.FormValue("authz_epoch")); rawEpoch != "" {
			parsed, err := strconv.ParseUint(rawEpoch, 10, 64)
			if err != nil {
				return ttsExchangeRequest{}, err
			}
			epoch = parsed
		}
		return ttsExchangeRequest{
			GrantType:          strings.TrimSpace(r.FormValue("grant_type")),
			RequestedTokenType: strings.TrimSpace(r.FormValue("requested_token_type")),
			SubjectToken:       strings.TrimSpace(r.FormValue("subject_token")),
			SubjectTokenType:   strings.TrimSpace(r.FormValue("subject_token_type")),
			Scope:              strings.TrimSpace(r.FormValue("scope")),
			ReqWL:              strings.TrimSpace(r.FormValue("req_wl")),
			ActingWorkload:     strings.TrimSpace(r.FormValue("acting_workload")),
			MayAct:             strings.TrimSpace(r.FormValue("may_act")),
			TenantID:           strings.TrimSpace(r.FormValue("tenant_id")),
			Zookie:             strings.TrimSpace(r.FormValue("zookie")),
			ActiveTaskID:       strings.TrimSpace(r.FormValue("active_task_id")),
			ProcessInstanceID:  strings.TrimSpace(r.FormValue("process_instance_id")),
			AuthzEpoch:         epoch,
			Channel:            strings.TrimSpace(r.FormValue("channel")),
		}, nil
	}
	var req ttsExchangeRequest
	r.Body = http.MaxBytesReader(w, r.Body, maxTTSBodyBytes)
	decoder := json.NewDecoder(r.Body)
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&req); err != nil {
		return ttsExchangeRequest{}, err
	}
	if err := decoder.Decode(&struct{}{}); !errors.Is(err, io.EOF) {
		return ttsExchangeRequest{}, errors.New("trailing JSON data")
	}
	return req, nil
}

func collectRequestedScopes(spaceDelimited string, slice []string) []string {
	seen := make(map[string]struct{})
	var out []string
	add := func(s string) {
		trimmed := strings.TrimSpace(s)
		if trimmed == "" {
			return
		}
		if _, dup := seen[trimmed]; !dup {
			seen[trimmed] = struct{}{}
			out = append(out, trimmed)
		}
	}
	for _, field := range strings.Fields(spaceDelimited) {
		add(field)
	}
	for _, item := range slice {
		for _, field := range strings.Fields(item) {
			add(field)
		}
	}
	return out
}

// narrowScopes guarantees that requested scopes are strictly a subset of granted scopes (never widened).
func narrowScopes(granted, requested []string) ([]string, error) {
	if len(requested) == 0 {
		return collectRequestedScopes("", granted), nil
	}
	grantedSet := make(map[string]struct{}, len(granted))
	for _, capName := range granted {
		trimmed := strings.TrimSpace(capName)
		if trimmed != "" {
			grantedSet[trimmed] = struct{}{}
		}
	}
	for _, want := range requested {
		if _, ok := grantedSet[want]; !ok {
			return nil, txntoken.ErrScopeEscalation
		}
	}
	return requested, nil
}

func extractRequestIP(r *http.Request) string {
	if r == nil {
		return ""
	}
	if xff := strings.TrimSpace(r.Header.Get("X-Forwarded-For")); xff != "" {
		first, _, _ := strings.Cut(xff, ",")
		if trimmed := strings.TrimSpace(first); trimmed != "" {
			return trimmed
		}
	}
	host, _, err := net.SplitHostPort(strings.TrimSpace(r.RemoteAddr))
	if err == nil && host != "" {
		return host
	}
	return strings.TrimSpace(r.RemoteAddr)
}

func newTransactionID() string {
	var buf [12]byte
	_, _ = rand.Read(buf[:])
	return "txn_" + hex.EncodeToString(buf[:])
}
