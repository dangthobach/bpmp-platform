package gateway

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/config"
	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/core/ports"
)

type stubEntitlements struct {
	byTenant map[string]TenantEntitlements
}

func (s stubEntitlements) ResolveEntitlements(_ context.Context, tenantID, _ string) (TenantEntitlements, error) {
	if e, ok := s.byTenant[tenantID]; ok {
		return e, nil
	}
	return TenantEntitlements{AuthzEpoch: 1}, nil
}

type stubMemberships struct {
	list []TenantMembershipSummary
}

func (s stubMemberships) ListActiveMemberships(_ context.Context, _ string) ([]TenantMembershipSummary, error) {
	return s.list, nil
}

type memSessionStore struct {
	items map[string]ports.BrowserSession
}

func newMemSessionStore() *memSessionStore {
	return &memSessionStore{items: make(map[string]ports.BrowserSession)}
}

func (s *memSessionStore) Get(_ context.Context, token string) (ports.BrowserSession, error) {
	v, ok := s.items[token]
	if !ok {
		return ports.BrowserSession{}, ports.ErrBrowserSessionNotFound
	}
	return v, nil
}

func (s *memSessionStore) Create(_ context.Context, token string, session ports.BrowserSession) error {
	s.items[token] = session
	return nil
}

func (s *memSessionStore) Delete(_ context.Context, token string) error {
	delete(s.items, token)
	return nil
}

func TestBFFDynamicCapabilityManifestAndTenantSwitch(t *testing.T) {
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	const (
		tenantA = "00000000-0000-4000-8000-000000000001"
		tenantB = "00000000-0000-4000-8000-000000000002"
		actorID = "00000000-0000-4000-8000-000000000010"
	)

	sessions := newMemSessionStore()
	csrfRaw := "csrf-initial-token"
	csrfHash := sha256.Sum256([]byte(csrfRaw))
	_ = sessions.Create(context.Background(), "sess-tenant-a", ports.BrowserSession{
		TenantID:        tenantA,
		TenantCode:      "tnt_alpha",
		TenantName:      "Alpha Corp",
		ActorID:         actorID,
		ActorUsername:   "alice",
		CSRFTokenSHA256: csrfHash[:],
		ExpiresAt:       now.Add(time.Hour),
	})

	authzClient := doerFunc(func(req *http.Request) (*http.Response, error) {
		var body struct {
			TenantID string `json:"tenant_id"`
		}
		_ = json.NewDecoder(req.Body).Decode(&body)
		caps := []string{"bpmp:user_task:read", "bpmp:user_task:claim", "ods:customer_case:read"}
		if body.TenantID == tenantB {
			caps = []string{"bpmp:process_instance:list"}
		}
		respJSON, _ := json.Marshal(actorContextResponse{
			TenantID:           body.TenantID,
			ActorID:            actorID,
			AudienceWorkloadID: "api-gateway",
			CommandID:          "manifest-compile",
			IssuedAtEpochMS:    uint64(now.UnixMilli() - 1000),
			ExpiresAtEpochMS:   uint64(now.UnixMilli() + 15000),
			Capabilities:       caps,
			SignedActorContext: "cHJvb2Y=",
		})
		return &http.Response{
			StatusCode: http.StatusOK,
			Header:     http.Header{"Content-Type": []string{"application/json"}},
			Body:       io.NopCloser(strings.NewReader(string(respJSON))),
		}, nil
	})

	handler, err := NewHandler(
		&recordingEngine{},
		&recordingHuman{},
		testVerifier(t, pub),
		&workloadSigner{id: "api-gateway", keyID: "gw-k1", key: priv, ttl: time.Minute},
		allowLimiter{},
		staticPolicyProvider{},
		WithBrowserSessions(sessions, config.BrowserSession{
			Enabled:            true,
			CookieName:         "__Host-bpmp_session",
			CSRFHeaderName:     "X-CSRF-Token",
			RedisKeyPrefix:     "bff:session",
			OperationTimeoutMS: 100,
			MaxTokenBytes:      256,
			MaxRecordBytes:     16384,
		}),
		WithAuthorizationAdmin(authzClient, "https://authz.internal", "authz-service"),
		WithTenantEntitlementProvider(stubEntitlements{
			byTenant: map[string]TenantEntitlements{
				tenantA: {
					AuthzEpoch:   42,
					DisabledCaps: map[string]string{"cap:case-mfe:cases:view": "PLAN_NOT_ENTITLED"},
					UIHints:      map[string]map[string]any{"cap:task-mfe:inbox:view": {"max_export_rows": 5000}},
				},
				tenantB: {AuthzEpoch: 99},
			},
		}),
		WithTenantMembershipProvider(stubMemberships{
			list: []TenantMembershipSummary{
				{TenantID: tenantA, TenantCode: "tnt_alpha", TenantName: "Alpha Corp"},
				{TenantID: tenantB, TenantCode: "tnt_beta", TenantName: "Beta Corp"},
			},
		}),
	)
	if err != nil {
		t.Fatalf("NewHandler: %v", err)
	}
	handler.now = func() time.Time { return now }
	routes := handler.Routes()

	// 1. GET /bff/session/manifest intersects Plan Entitlements ∩ Effective Permissions
	req := httptest.NewRequest(http.MethodGet, "/bff/session/manifest", nil)
	req.AddCookie(&http.Cookie{Name: "__Host-bpmp_session", Value: "sess-tenant-a"})
	rec := httptest.NewRecorder()
	routes.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("GET /bff/session/manifest returned %d: %s", rec.Code, rec.Body.String())
	}
	var manifest DynamicCapabilityManifest
	if err := json.Unmarshal(rec.Body.Bytes(), &manifest); err != nil {
		t.Fatalf("unmarshal manifest: %v", err)
	}
	if manifest.TenantID != tenantA || manifest.AuthzEpoch != 42 {
		t.Fatalf("unexpected manifest header: tenant=%s epoch=%d", manifest.TenantID, manifest.AuthzEpoch)
	}
	if !manifest.Capabilities["cap:task-mfe:inbox:view"].Granted {
		t.Fatal("expected cap:task-mfe:inbox:view to be granted")
	}
	if manifest.Capabilities["cap:case-mfe:cases:view"].Granted ||
		manifest.Capabilities["cap:case-mfe:cases:view"].Reason != "PLAN_NOT_ENTITLED" {
		t.Fatalf("expected cap:case-mfe:cases:view blocked by plan entitlement, got %+v", manifest.Capabilities["cap:case-mfe:cases:view"])
	}

	// 2. POST /bff/session/switch-tenant rejects non-member tenant with 403
	evilSwitch := httptest.NewRequest(http.MethodPost, "/bff/session/switch-tenant",
		bytes.NewBufferString(`{"tenant_id":"00000000-0000-4000-8000-000000000999"}`))
	evilSwitch.AddCookie(&http.Cookie{Name: "__Host-bpmp_session", Value: "sess-tenant-a"})
	evilSwitch.Header.Set("X-CSRF-Token", csrfRaw)
	evilRec := httptest.NewRecorder()
	routes.ServeHTTP(evilRec, evilSwitch)
	if evilRec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for unauthorized tenant switch, got %d", evilRec.Code)
	}

	// 3. POST /bff/session/switch-tenant to Tenant B rotates session cookie & returns Tenant B manifest
	okSwitch := httptest.NewRequest(http.MethodPost, "/bff/session/switch-tenant",
		bytes.NewBufferString(`{"tenant_id":"`+tenantB+`"}`))
	okSwitch.AddCookie(&http.Cookie{Name: "__Host-bpmp_session", Value: "sess-tenant-a"})
	okSwitch.Header.Set("X-CSRF-Token", csrfRaw)
	okRec := httptest.NewRecorder()
	routes.ServeHTTP(okRec, okSwitch)
	if okRec.Code != http.StatusOK {
		t.Fatalf("expected 200 for valid tenant switch, got %d: %s", okRec.Code, okRec.Body.String())
	}
	var manifestB DynamicCapabilityManifest
	if err := json.Unmarshal(okRec.Body.Bytes(), &manifestB); err != nil {
		t.Fatalf("unmarshal tenant B manifest: %v", err)
	}
	if manifestB.TenantID != tenantB || manifestB.AuthzEpoch != 99 {
		t.Fatalf("unexpected Tenant B manifest: %+v", manifestB)
	}
	if !manifestB.Capabilities["cap:monitoring-mfe:instances:view"].Granted ||
		manifestB.Capabilities["cap:task-mfe:inbox:view"].Granted {
		t.Fatalf("unexpected Tenant B capabilities: %+v", manifestB.Capabilities)
	}
	// Old session token must be invalidated
	if _, err := sessions.Get(context.Background(), "sess-tenant-a"); err == nil {
		t.Fatal("expected old session token to be revoked after tenant switch")
	}
}
