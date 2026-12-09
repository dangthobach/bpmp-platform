package gateway

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/config"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/core/ports"
	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	platformauthz "github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
	"github.com/dangthobach/bpmp-platform/go/platform/txntoken"
	"github.com/golang-jwt/jwt/v5"
	"google.golang.org/protobuf/proto"
)

type memoryBrowserSessionStore struct {
	sessions map[string]ports.BrowserSession
}

func (s *memoryBrowserSessionStore) Get(_ context.Context, token string) (ports.BrowserSession, error) {
	sess, ok := s.sessions[token]
	if !ok {
		return ports.BrowserSession{}, ports.ErrBrowserSessionNotFound
	}
	return sess, nil
}

func (s *memoryBrowserSessionStore) Create(_ context.Context, token string, session ports.BrowserSession) error {
	s.sessions[token] = session
	return nil
}

func (s *memoryBrowserSessionStore) Delete(_ context.Context, token string) error {
	delete(s.sessions, token)
	return nil
}

func newTestTTSSignerAndVerifier(t *testing.T) (*txntoken.Signer, *txntoken.Verifier) {
	t.Helper()
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	signer, err := txntoken.NewEdDSASigner(
		"https://tts.internal.platform.io",
		"urn:platform:trust-domain:bpmp-test",
		"tts-test-key",
		priv,
		3*time.Minute,
	)
	if err != nil {
		t.Fatal(err)
	}
	verifier, err := txntoken.NewEdDSAVerifier(
		"https://tts.internal.platform.io",
		"urn:platform:trust-domain:bpmp-test",
		map[string]ed25519.PublicKey{"tts-test-key": pub},
		5*time.Second,
	)
	if err != nil {
		t.Fatal(err)
	}
	return signer, verifier
}

func newSignedActorContextBytes(t *testing.T, tenantID, actorID string, roles, caps []string) []byte {
	t.Helper()
	raw, err := proto.Marshal(&authv1.SignedActorContext{
		SchemaVersion: 1,
		TenantId:      tenantID,
		ActorId:       actorID,
		Roles:         roles,
		Capabilities:  caps,
	})
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func TestTTSExchangeRFC8693DownscopingAndSignatureVerification(t *testing.T) {
	actorPub, actorPriv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	ttsSigner, ttsVerifier := newTestTTSSignerAndVerifier(t)
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)

	// Issue a valid caller JWT with two capabilities.
	callerJWT := jwt.NewWithClaims(jwt.SigningMethodEdDSA, jwt.MapClaims{
		"iss":          "issuer",
		"sub":          "actor-42",
		"aud":          []string{"gateway"},
		"exp":          now.Add(time.Hour).Unix(),
		"iat":          now.Add(-time.Minute).Unix(),
		"tenant_id":    "tenant-alpha",
		"capabilities": []string{"case.read", "case.create", "document.read"},
	})
	callerJWT.Header["kid"] = "actor-key"
	rawCallerJWT, err := callerJWT.SignedString(actorPriv)
	if err != nil {
		t.Fatal(err)
	}

	h, err := NewHandler(
		&recordingEngine{},
		&recordingHuman{},
		testVerifier(t, actorPub),
		&workloadSigner{id: "api-gateway", keyID: "wl-key", key: actorPriv, ttl: time.Minute},
		newModelRateLimiter(100, time.Minute),
		staticPolicyProvider{},
		WithTxnTokenSigner(ttsSigner),
	)
	if err != nil {
		t.Fatal(err)
	}
	h.now = func() time.Time { return now }
	routes := h.Routes()

	zookie := platformauthz.MintZookie(48219)

	// 1. Standard RFC 8693 exchange (form-urlencoded) with narrowed scope.
	form := url.Values{
		"grant_type":           {txntoken.GrantTypeTokenExchange},
		"requested_token_type": {txntoken.TokenTypeTxnToken},
		"scope":                {"case.read case.create"},
		"may_act":              {"spiffe://bpmp.internal/ns/ods/sa/case-service"},
		"zookie":               {zookie},
	}
	req := httptest.NewRequest(http.MethodPost, "/internal/v1/tts/exchange", strings.NewReader(form.Encode()))
	req.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	req.Header.Set("Authorization", "Bearer "+rawCallerJWT)
	req.Header.Set("X-BPMP-Tenant-ID", "tenant-alpha")
	req.Header.Set("X-Correlation-ID", "corr-tts-001")
	req.Header.Set("X-Forwarded-For", "198.51.100.7")
	rec := httptest.NewRecorder()
	routes.ServeHTTP(rec, req)

	if rec.Code != http.StatusOK {
		t.Fatalf("expected 200 on RFC 8693 exchange, got %d: %s", rec.Code, rec.Body.String())
	}
	var exResp ttsExchangeResponse
	if err = json.Unmarshal(rec.Body.Bytes(), &exResp); err != nil {
		t.Fatal(err)
	}
	if exResp.IssuedTokenType != txntoken.TokenTypeTxnToken || exResp.TokenType != "N_A" || exResp.AccessToken == "" {
		t.Fatalf("unexpected RFC 8693 response: %+v", exResp)
	}

	// Cryptographic EdDSA verification of minted Txn-Token.
	claims, err := ttsVerifier.Verify(exResp.AccessToken, now.Add(10*time.Second))
	if err != nil {
		t.Fatalf("EdDSA signature verification failed: %v", err)
	}
	if claims.Subject != "actor-42" ||
		claims.Txn != "corr-tts-001" ||
		claims.ReqWL != "spiffe://bpmp.internal/ns/edge/sa/api-gateway" ||
		claims.Tctx.TenantID != "tenant-alpha" ||
		claims.Tctx.Zookie != zookie ||
		claims.Rctx.ReqIP != "198.51.100.7" ||
		claims.Scope != "case.read case.create" {
		t.Fatalf("unexpected verified Txn-Token claims: %+v", claims)
	}

	// Tampered signature MUST fail verification.
	tampered := exResp.AccessToken[:len(exResp.AccessToken)-2] + "AA"
	if _, err := ttsVerifier.Verify(tampered, now.Add(10*time.Second)); !errors.Is(err, txntoken.ErrInvalidTxnToken) {
		t.Fatalf("expected tampered Txn-Token to fail verification, got %v", err)
	}

	// 2. Scope widening on initial exchange MUST be rejected (403 Forbidden).
	widenBody := `{"grant_type":"` + txntoken.GrantTypeTokenExchange + `","requested_token_type":"` + txntoken.TokenTypeTxnToken + `","scope":"case.read platform.tenant.manage"}`
	widenReq := httptest.NewRequest(http.MethodPost, "/internal/v1/tts/exchange", strings.NewReader(widenBody))
	widenReq.Header.Set("Content-Type", "application/json")
	widenReq.Header.Set("Authorization", "Bearer "+rawCallerJWT)
	widenReq.Header.Set("X-BPMP-Tenant-ID", "tenant-alpha")
	widenReq.Header.Set("X-Correlation-ID", "corr-tts-002")
	widenRec := httptest.NewRecorder()
	routes.ServeHTTP(widenRec, widenReq)
	if widenRec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 on scope widening, got %d: %s", widenRec.Code, widenRec.Body.String())
	}

	// 3. RFC 8693 replacement/downscoping succeeds for narrow subset & authorized may_act workload.
	downscopeBody := map[string]any{
		"grant_type":           txntoken.GrantTypeTokenExchange,
		"requested_token_type": txntoken.TokenTypeTxnToken,
		"subject_token":        exResp.AccessToken,
		"subject_token_type":   txntoken.TokenTypeTxnToken,
		"acting_workload":      "spiffe://bpmp.internal/ns/ods/sa/case-service",
		"scope":                "case.read",
	}
	rawDownscope, _ := json.Marshal(downscopeBody)
	dsReq := httptest.NewRequest(http.MethodPost, "/internal/v1/tts/exchange", bytes.NewReader(rawDownscope))
	dsReq.Header.Set("Content-Type", "application/json")
	dsRec := httptest.NewRecorder()
	routes.ServeHTTP(dsRec, dsReq)
	if dsRec.Code != http.StatusOK {
		t.Fatalf("expected 200 on valid downscope replacement, got %d: %s", dsRec.Code, dsRec.Body.String())
	}
	var dsResp ttsExchangeResponse
	if err = json.Unmarshal(dsRec.Body.Bytes(), &dsResp); err != nil {
		t.Fatal(err)
	}
	dsClaims, err := ttsVerifier.Verify(dsResp.AccessToken, now.Add(15*time.Second))
	if err != nil {
		t.Fatalf("downscoped token verification failed: %v", err)
	}
	if dsClaims.Scope != "case.read" || dsClaims.OuterActor() != "spiffe://bpmp.internal/ns/ods/sa/case-service" || dsClaims.Txn != claims.Txn || dsClaims.Tctx.Zookie != zookie {
		t.Fatalf("unexpected downscoped token claims: %+v", dsClaims)
	}

	// 4. Downscoping rejection when requesting wider scope than parent Txn-Token.
	escalateBody := map[string]any{
		"grant_type":           txntoken.GrantTypeTokenExchange,
		"requested_token_type": txntoken.TokenTypeTxnToken,
		"subject_token":        exResp.AccessToken,
		"subject_token_type":   txntoken.TokenTypeTxnToken,
		"acting_workload":      "spiffe://bpmp.internal/ns/ods/sa/case-service",
		"scope":                "case.read document.read",
	}
	rawEscalate, _ := json.Marshal(escalateBody)
	escReq := httptest.NewRequest(http.MethodPost, "/internal/v1/tts/exchange", bytes.NewReader(rawEscalate))
	escReq.Header.Set("Content-Type", "application/json")
	escRec := httptest.NewRecorder()
	routes.ServeHTTP(escRec, escReq)
	if escRec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 on parent Txn-Token scope escalation, got %d: %s", escRec.Code, escRec.Body.String())
	}
}

func TestUpstreamProxiesAttachTxnTokenHeaderSeparatelyFromAuthorizationAndPropagateZookie(t *testing.T) {
	actorPub, actorPriv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	ttsSigner, ttsVerifier := newTestTTSSignerAndVerifier(t)
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)

	csrfSum := sha256.Sum256([]byte("csrf-secret"))
	sessionToken := "browser-session-tok-1"
	signedCtx := newSignedActorContextBytes(t, "tenant-alpha", "actor-browser-1",
		[]string{"case_officer"},
		[]string{"case.read", "document.read", "notification.inbox.read"},
	)
	sessions := &memoryBrowserSessionStore{
		sessions: map[string]ports.BrowserSession{
			sessionToken: {
				TenantID:           "tenant-alpha",
				ActorID:            "actor-browser-1",
				SignedActorContext: signedCtx,
				CSRFTokenSHA256:    csrfSum[:],
				ExpiresAt:          now.Add(time.Hour),
			},
		},
	}

	var capturedHeaders []http.Header
	upstreamClient := doerFunc(func(req *http.Request) (*http.Response, error) {
		capturedHeaders = append(capturedHeaders, req.Header.Clone())
		resp := &http.Response{
			StatusCode: http.StatusOK,
			Header:     http.Header{"Content-Type": []string{"application/json"}, platformauthz.HeaderZookie: []string{platformauthz.MintZookie(50001)}},
			Body:       io.NopCloser(strings.NewReader(`{"ok":true}`)),
		}
		return resp, nil
	})

	h, err := NewHandler(
		&recordingEngine{},
		&recordingHuman{},
		testVerifier(t, actorPub),
		&workloadSigner{id: "api-gateway", keyID: "wl-key", key: actorPriv, ttl: time.Minute},
		newModelRateLimiter(100, time.Minute),
		staticPolicyProvider{},
		WithBrowserSessions(sessions, config.BrowserSession{
			Enabled:            true,
			CookieName:         "__Host-bpmp_session",
			CSRFHeaderName:     "X-CSRF-Token",
			RedisKeyPrefix:     "bff:session:test",
			OperationTimeoutMS: 1000,
			MaxTokenBytes:      256,
			MaxRecordBytes:     8192,
		}),
		WithTxnTokenSigner(ttsSigner),
		WithCaseServiceProxy(upstreamClient, "https://case.internal:8443"),
		WithDocumentAdapterProxy(upstreamClient, "https://doc.internal:8443"),
		WithNotificationServiceProxy(upstreamClient, "https://notif.internal:8443"),
	)
	if err != nil {
		t.Fatal(err)
	}
	h.now = func() time.Time { return now }
	routes := h.Routes()

	reqZookie := platformauthz.MintZookie(48219)
	for i, path := range []string{"/v1/customer-cases", "/v1/documents", "/v1/notifications/inbox"} {
		req := httptest.NewRequest(http.MethodGet, path, nil)
		req.AddCookie(&http.Cookie{Name: "__Host-bpmp_session", Value: sessionToken})
		req.Header.Set("X-Correlation-ID", "corr-proxy-"+string(rune('a'+i)))
		req.Header.Set(platformauthz.HeaderZookie, reqZookie)
		rec := httptest.NewRecorder()
		routes.ServeHTTP(rec, req)
		if rec.Code != http.StatusOK {
			t.Fatalf("GET %s expected 200, got %d: %s", path, rec.Code, rec.Body.String())
		}
		if rec.Header().Get(platformauthz.HeaderZookie) != platformauthz.MintZookie(50001) {
			t.Fatalf("GET %s expected echoed upstream zookie, got %q", path, rec.Header().Get(platformauthz.HeaderZookie))
		}
	}

	if len(capturedHeaders) != 3 {
		t.Fatalf("expected 3 upstream requests, got %d", len(capturedHeaders))
	}
	for i, hdr := range capturedHeaders {
		// Txn-Token MUST be in `Txn-Token` header and NEVER inside `Authorization`.
		if authzVal := hdr.Get("Authorization"); authzVal != "" {
			t.Fatalf("upstream[%d] MUST NOT carry Txn-Token in Authorization header, got %q", i, authzVal)
		}
		rawTxn := hdr.Get(txntoken.HeaderName)
		if rawTxn == "" {
			t.Fatalf("upstream[%d] missing %s header", i, txntoken.HeaderName)
		}
		if hdr.Get(platformauthz.HeaderZookie) != reqZookie {
			t.Fatalf("upstream[%d] missing propagated %s header: got %q", i, platformauthz.HeaderZookie, hdr.Get(platformauthz.HeaderZookie))
		}
		claims, verifyErr := ttsVerifier.Verify(rawTxn, now.Add(5*time.Second))
		if verifyErr != nil {
			t.Fatalf("upstream[%d] Txn-Token signature verification failed: %v", i, verifyErr)
		}
		if claims.Tctx.TenantID != "tenant-alpha" || claims.Subject != "actor-browser-1" || claims.Tctx.Zookie != reqZookie {
			t.Fatalf("upstream[%d] unexpected Txn-Token claims: %+v", i, claims)
		}
		if len(claims.Tctx.Roles) != 1 || claims.Tctx.Roles[0] != "case_officer" {
			t.Fatalf("upstream[%d] expected roles in tctx, got %+v", i, claims.Tctx.Roles)
		}
		if len(claims.Tctx.Capabilities) != 3 {
			t.Fatalf("upstream[%d] expected capabilities in tctx, got %+v", i, claims.Tctx.Capabilities)
		}
	}
}

func TestAuthZENPEPFailClosedAndEpochDriftHeaders(t *testing.T) {
	actorPub, actorPriv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)

	csrfSum := sha256.Sum256([]byte("csrf-secret"))
	sessionToken := "browser-session-authzen"
	signedCtx := newSignedActorContextBytes(t, "tenant-alpha", "actor-1", []string{"case_officer"}, []string{"case.read"})
	sessions := &memoryBrowserSessionStore{
		sessions: map[string]ports.BrowserSession{
			sessionToken: {
				TenantID:           "tenant-alpha",
				ActorID:            "actor-1",
				SignedActorContext: signedCtx,
				CSRFTokenSHA256:    csrfSum[:],
				ExpiresAt:          now.Add(time.Hour),
			},
		},
	}

	var mode string
	pdpServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch mode {
		case "transport_error":
			w.WriteHeader(http.StatusInternalServerError)
		case "deny":
			_ = json.NewEncoder(w).Encode(authzen.EvaluationResponse{
				Decision: false,
				Context: map[string]any{
					"reason_code":         "POLICY_DENIED",
					"current_authz_epoch": 500,
				},
			})
		case "allow_stale_epoch":
			_ = json.NewEncoder(w).Encode(authzen.EvaluationResponse{
				Decision: true,
				Context: map[string]any{
					"current_authz_epoch": 500,
				},
			})
		default:
			_ = json.NewEncoder(w).Encode(authzen.EvaluationResponse{Decision: true})
		}
	}))
	defer pdpServer.Close()

	upstreamCalls := 0
	var upstreamZookie string
	caseUpstream := doerFunc(func(req *http.Request) (*http.Response, error) {
		upstreamCalls++
		upstreamZookie = req.Header.Get(platformauthz.HeaderZookie)
		return &http.Response{
			StatusCode: http.StatusOK,
			Header:     http.Header{"Content-Type": []string{"application/json"}},
			Body:       io.NopCloser(strings.NewReader(`{"items":[]}`)),
		}, nil
	})

	h, err := NewHandler(
		&recordingEngine{},
		&recordingHuman{},
		testVerifier(t, actorPub),
		&workloadSigner{id: "api-gateway", keyID: "wl-key", key: actorPriv, ttl: time.Minute},
		newModelRateLimiter(100, time.Minute),
		staticPolicyProvider{},
		WithBrowserSessions(sessions, config.BrowserSession{
			Enabled:            true,
			CookieName:         "__Host-bpmp_session",
			CSRFHeaderName:     "X-CSRF-Token",
			RedisKeyPrefix:     "bff:session:test",
			OperationTimeoutMS: 1000,
			MaxTokenBytes:      256,
			MaxRecordBytes:     8192,
		}),
		WithCaseServiceProxy(caseUpstream, "https://case.internal:8443"),
		WithAuthZENClient(authzen.NewClient(pdpServer.URL, pdpServer.Client())),
	)
	if err != nil {
		t.Fatal(err)
	}
	h.now = func() time.Time { return now }
	routes := h.Routes()

	sendCaseGet := func(epochHeader string) *httptest.ResponseRecorder {
		req := httptest.NewRequest(http.MethodGet, "/v1/customer-cases", nil)
		req.AddCookie(&http.Cookie{Name: "__Host-bpmp_session", Value: sessionToken})
		req.Header.Set("X-Correlation-ID", "corr-authzen-1")
		if epochHeader != "" {
			req.Header.Set("X-Authz-Epoch", epochHeader)
		}
		rec := httptest.NewRecorder()
		routes.ServeHTTP(rec, req)
		return rec
	}

	// 1. Transport error MUST fail closed and never hit upstream.
	mode = "transport_error"
	rec := sendCaseGet("499")
	if rec.Code != http.StatusBadGateway || upstreamCalls != 0 {
		t.Fatalf("expected fail-closed 502 on PDP transport error (upstreamCalls=%d), got %d", upstreamCalls, rec.Code)
	}

	// 2. decision == false MUST fail closed (403) AND emit X-Authz-Epoch-Stale + X-Authz-Zookie on epoch drift.
	mode = "deny"
	rec = sendCaseGet("499")
	if rec.Code != http.StatusForbidden || upstreamCalls != 0 {
		t.Fatalf("expected fail-closed 403 on PDP deny (upstreamCalls=%d), got %d", upstreamCalls, rec.Code)
	}
	if rec.Header().Get(platformauthz.HeaderEpochStale) != "true" {
		t.Fatalf("expected %s=true on epoch drift, got %q", platformauthz.HeaderEpochStale, rec.Header().Get(platformauthz.HeaderEpochStale))
	}
	if rec.Header().Get(platformauthz.HeaderZookie) != platformauthz.MintZookie(500) {
		t.Fatalf("expected minted zookie %q, got %q", platformauthz.MintZookie(500), rec.Header().Get(platformauthz.HeaderZookie))
	}

	// 3. decision == true with epoch drift emits X-Authz-Epoch-Stale=true & propagates minted Zookie upstream.
	mode = "allow_stale_epoch"
	rec = sendCaseGet("499")
	if rec.Code != http.StatusOK || upstreamCalls != 1 {
		t.Fatalf("expected 200 on PDP allow (upstreamCalls=%d), got %d: %s", upstreamCalls, rec.Code, rec.Body.String())
	}
	if rec.Header().Get(platformauthz.HeaderEpochStale) != "true" {
		t.Fatalf("expected %s=true on stale epoch allow, got %q", platformauthz.HeaderEpochStale, rec.Header().Get(platformauthz.HeaderEpochStale))
	}
	if upstreamZookie != platformauthz.MintZookie(500) {
		t.Fatalf("expected upstream to receive minted zookie %q, got %q", platformauthz.MintZookie(500), upstreamZookie)
	}
}
