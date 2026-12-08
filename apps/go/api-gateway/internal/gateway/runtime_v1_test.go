package gateway

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/golang-jwt/jwt/v5"
)

type stubRuntimeV1Backend struct {
	lastCorrelate CorrelateMessageRequest
	lastListTen   string
	lastResolve   ResolveIncidentRequest
}

func (s *stubRuntimeV1Backend) CorrelateMessage(_ context.Context, req CorrelateMessageRequest) (CorrelateMessageResponse, error) {
	s.lastCorrelate = req
	return CorrelateMessageResponse{
		Correlated:        true,
		MatchedInstanceID: "inst-dao-1",
		MatchedNodeID:     "Task_WaitCallback",
	}, nil
}

func (s *stubRuntimeV1Backend) ListIncidents(_ context.Context, tenantID, instanceID, status string) ([]IncidentRecord, error) {
	s.lastListTen = tenantID
	return []IncidentRecord{
		{
			IncidentID: "inc-1",
			InstanceID: instanceID,
			NodeID:     "Gw_Status",
			Kind:       "NO_GATEWAY_BRANCH",
			Status:     status,
			Message:    "no branch matched",
		},
	}, nil
}

func (s *stubRuntimeV1Backend) ResolveIncident(_ context.Context, req ResolveIncidentRequest) (IncidentRecord, error) {
	s.lastResolve = req
	return IncidentRecord{
		IncidentID: req.IncidentID,
		NodeID:     "Gw_Status",
		Status:     "RESOLVED",
	}, nil
}

func makeRuntimeV1TestGateway(t *testing.T, capabilities []string, backend RuntimeV1Backend) (http.Handler, string) {
	t.Helper()
	now := time.Date(2026, 12, 9, 10, 0, 0, 0, time.UTC)
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	jwtToken := jwt.NewWithClaims(jwt.SigningMethodEdDSA, jwt.MapClaims{
		"iss":          "issuer",
		"sub":          "00000000-0000-4000-8000-000000000010",
		"aud":          []string{"gateway"},
		"exp":          now.Add(time.Hour).Unix(),
		"iat":          now.Add(-time.Minute).Unix(),
		"tenant_id":    "00000000-0000-4000-8000-000000000001",
		"capabilities": capabilities,
	})
	jwtToken.Header["kid"] = "actor-key"
	rawToken, err := jwtToken.SignedString(priv)
	if err != nil {
		t.Fatal(err)
	}
	handler, err := NewHandler(
		&recordingEngine{},
		&recordingHuman{},
		testVerifier(t, pub),
		&workloadSigner{id: "api-gateway", keyID: "gw-k1", key: priv, ttl: time.Minute},
		allowLimiter{},
		staticPolicyProvider{},
		WithRuntimeV1Backend(backend),
	)
	if err != nil {
		t.Fatal(err)
	}
	handler.now = func() time.Time { return now }
	return handler.Routes(), rawToken
}

func TestRuntimeV1CorrelateAndIncidentRoutesRequireAuthAndCapabilities(t *testing.T) {
	backend := &stubRuntimeV1Backend{}
	tenantID := "00000000-0000-4000-8000-000000000001"
	routes, token := makeRuntimeV1TestGateway(t, []string{
		"workflow.message.correlate",
		"workflow.incident.read",
		"workflow.incident.resolve",
	}, backend)

	// 0a. Unauthenticated requests MUST be rejected with 401 (fail-closed)
	for _, tc := range []struct {
		method string
		path   string
		body   string
	}{
		{http.MethodPost, "/v1/runtime/messages/correlate", `{"message_name":"m","correlation_key":"k"}`},
		{http.MethodGet, "/v1/management/incidents", ""},
		{http.MethodPost, "/v1/management/incidents/inc-1/resolve", `{}`},
	} {
		req := httptest.NewRequest(tc.method, tc.path, bytes.NewBufferString(tc.body))
		req.Header.Set("X-Tenant-ID", "spoofed-tenant")
		req.Header.Set("X-BPMP-Tenant-ID", tenantID)
		req.Header.Set("X-Command-ID", "cmd-unauth")
		req.Header.Set("Idempotency-Key", "idem-unauth")
		req.Header.Set("X-Correlation-ID", "corr-unauth")
		rec := httptest.NewRecorder()
		routes.ServeHTTP(rec, req)
		if rec.Code != http.StatusUnauthorized {
			t.Fatalf("%s %s without auth: expected 401, got %d", tc.method, tc.path, rec.Code)
		}
	}

	// 0b. Authenticated caller lacking required capability MUST receive 403
	noCapRoutes, noCapToken := makeRuntimeV1TestGateway(t, []string{"task.read"}, backend)
	forbidReq := httptest.NewRequest(http.MethodGet, "/v1/management/incidents", nil)
	forbidReq.Header.Set("Authorization", "Bearer "+noCapToken)
	forbidReq.Header.Set("X-BPMP-Tenant-ID", tenantID)
	forbidReq.Header.Set("X-Correlation-ID", "corr-forbid")
	forbidRec := httptest.NewRecorder()
	noCapRoutes.ServeHTTP(forbidRec, forbidReq)
	if forbidRec.Code != http.StatusForbidden {
		t.Fatalf("GET /v1/management/incidents without capability: expected 403, got %d", forbidRec.Code)
	}

	// 1. Correlate message fails closed when correlation_key is missing
	badReq := httptest.NewRequest(http.MethodPost, "/v1/runtime/messages/correlate", bytes.NewBufferString(`{"message_name":"core_callback"}`))
	badReq.Header.Set("Authorization", "Bearer "+token)
	badReq.Header.Set("X-BPMP-Tenant-ID", tenantID)
	badReq.Header.Set("X-Command-ID", "cmd-1")
	badReq.Header.Set("Idempotency-Key", "idem-1")
	badReq.Header.Set("X-Correlation-ID", "corr-1")
	badRec := httptest.NewRecorder()
	routes.ServeHTTP(badRec, badReq)
	if badRec.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for missing correlation_key, got %d", badRec.Code)
	}

	// 2. Correlate message succeeds and overrides spoofed body tenant_id with verified scope tenant
	okBody := `{"tenant_id":"evil-tenant","message_name":"core_callback","correlation_key":"REQ-1","variables":{"request_status":"SUCCESS"}}`
	okReq := httptest.NewRequest(http.MethodPost, "/v1/runtime/messages/correlate", bytes.NewBufferString(okBody))
	okReq.Header.Set("Authorization", "Bearer "+token)
	okReq.Header.Set("X-BPMP-Tenant-ID", tenantID)
	okReq.Header.Set("X-Command-ID", "cmd-2")
	okReq.Header.Set("Idempotency-Key", "idem-2")
	okReq.Header.Set("X-Correlation-ID", "corr-2")
	okRec := httptest.NewRecorder()
	routes.ServeHTTP(okRec, okReq)
	if okRec.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d: %s", okRec.Code, okRec.Body.String())
	}
	if backend.lastCorrelate.TenantID != tenantID || backend.lastCorrelate.CorrelationKey != "REQ-1" {
		t.Fatalf("unexpected correlate request (tenant spoofing check): %+v", backend.lastCorrelate)
	}

	// 3. List incidents binds tenant strictly to verified scope
	listReq := httptest.NewRequest(http.MethodGet, "/v1/management/incidents?instance_id=inst-1&status=OPEN", nil)
	listReq.Header.Set("Authorization", "Bearer "+token)
	listReq.Header.Set("X-BPMP-Tenant-ID", tenantID)
	listReq.Header.Set("X-Tenant-ID", "evil-tenant")
	listReq.Header.Set("X-Correlation-ID", "corr-3")
	listRec := httptest.NewRecorder()
	routes.ServeHTTP(listRec, listReq)
	if listRec.Code != http.StatusOK {
		t.Fatalf("expected 200 for list incidents, got %d: %s", listRec.Code, listRec.Body.String())
	}
	if backend.lastListTen != tenantID {
		t.Fatalf("expected verified tenant %q, got %q", tenantID, backend.lastListTen)
	}

	// 4. Resolve incident binds tenant & actor strictly to verified scope and defaults grant_retries to 1
	resReq := httptest.NewRequest(http.MethodPost, "/v1/management/incidents/inc-1/resolve", bytes.NewBufferString(`{"tenant_id":"evil-tenant","actor_id":"evil-actor","updated_variables":{"request_status":"SUCCESS"}}`))
	resReq.Header.Set("Authorization", "Bearer "+token)
	resReq.Header.Set("X-BPMP-Tenant-ID", tenantID)
	resReq.Header.Set("X-Command-ID", "cmd-4")
	resReq.Header.Set("Idempotency-Key", "idem-4")
	resReq.Header.Set("X-Correlation-ID", "corr-4")
	resRec := httptest.NewRecorder()
	routes.ServeHTTP(resRec, resReq)
	if resRec.Code != http.StatusOK {
		t.Fatalf("expected 200 for resolve incident, got %d: %s", resRec.Code, resRec.Body.String())
	}
	var payload map[string]any
	if err := json.Unmarshal(resRec.Body.Bytes(), &payload); err != nil {
		t.Fatalf("decode resolve response: %v", err)
	}
	if backend.lastResolve.GrantRetries != 1 || backend.lastResolve.IncidentID != "inc-1" ||
		backend.lastResolve.TenantID != tenantID || backend.lastResolve.ActorID != "00000000-0000-4000-8000-000000000010" {
		t.Fatalf("unexpected resolve request: %+v", backend.lastResolve)
	}
}
