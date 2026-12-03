package gateway

import (
	"context"
	"crypto/ed25519"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/golang-jwt/jwt/v5"
	"google.golang.org/grpc"

	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
)

type facetsRecordingHuman struct {
	recordingHuman
	facetsRequest *humanv1.GetWorkItemFacetsRequest
}

func (c *facetsRecordingHuman) GetWorkItemFacets(_ context.Context, req *humanv1.GetWorkItemFacetsRequest, _ ...grpc.CallOption) (*humanv1.GetWorkItemFacetsResponse, error) {
	c.facetsRequest = req
	return &humanv1.GetWorkItemFacetsResponse{
		MyCount:    5,
		TotalCount: 10,
		ByProduct: []*humanv1.ProductFacetCount{
			{ProductCode: "NCLOS_GROUP", Count: 3},
		},
		ByApplication: []*humanv1.ApplicationFacetCount{
			{ProductCode: "NCLOS_GROUP", ApplicationCode: "SDD", Count: 2},
		},
	}, nil
}

func makeP0P1TestGateway(t *testing.T, capabilities []string) (*Handler, *facetsRecordingHuman, string, *string) {
	t.Helper()
	now := time.Date(2026, 12, 3, 14, 0, 0, 0, time.UTC)
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	jwtToken := jwt.NewWithClaims(jwt.SigningMethodEdDSA, jwt.MapClaims{
		"iss": "issuer", "sub": "00000000-0000-4000-8000-000000000010",
		"aud": []string{"gateway"}, "exp": now.Add(time.Hour).Unix(), "iat": now.Add(-time.Minute).Unix(),
		"tenant_id": "00000000-0000-4000-8000-000000000001", "capabilities": capabilities,
	})
	jwtToken.Header["kid"] = "actor-key"
	token, err := jwtToken.SignedString(priv)
	if err != nil {
		t.Fatal(err)
	}
	human := &facetsRecordingHuman{}
	var lastAuthzPath string
	authzClient := doerFunc(func(req *http.Request) (*http.Response, error) {
		if req.URL.Path == "/authz/v1/actor-context" {
			var body struct {
				TenantID           string `json:"tenant_id"`
				AudienceWorkloadID string `json:"audience_workload_id"`
				CommandID          string `json:"command_id"`
			}
			_ = json.NewDecoder(req.Body).Decode(&body)
			respJSON, _ := json.Marshal(actorContextResponse{
				TenantID:           body.TenantID,
				ActorID:            "00000000-0000-4000-8000-000000000010",
				AudienceWorkloadID: body.AudienceWorkloadID,
				CommandID:          body.CommandID,
				IssuedAtEpochMS:    uint64(now.UnixMilli() - 1000),
				ExpiresAtEpochMS:   uint64(now.UnixMilli() + 15000),
				Roles:              []string{"ADMIN"},
				Capabilities:       capabilities,
				SignedActorContext: "cHJvb2Y=",
			})
			return &http.Response{
				StatusCode: http.StatusOK,
				Header:     http.Header{"Content-Type": []string{"application/json"}},
				Body:       io.NopCloser(strings.NewReader(string(respJSON))),
			}, nil
		}
		lastAuthzPath = req.URL.Path
		return &http.Response{
			StatusCode: http.StatusOK,
			Header:     http.Header{"Content-Type": []string{"application/json"}},
			Body:       io.NopCloser(strings.NewReader(`{"ok":true}`)),
		}, nil
	})
	handler, err := NewHandler(
		&recordingEngine{},
		human,
		testVerifier(t, pub),
		&workloadSigner{id: "api-gateway", keyID: "gw-k1", key: priv, ttl: time.Minute},
		allowLimiter{},
		staticPolicyProvider{},
		WithAuthorizationAdmin(authzClient, "https://authz.example.test", "authz-service"),
	)
	if err != nil {
		t.Fatal(err)
	}
	handler.now = func() time.Time { return now }
	return handler, human, token, &lastAuthzPath
}

type allowLimiter struct{}

func (allowLimiter) Allow(context.Context, string) (bool, error) { return true, nil }

func TestListWorkItemsAndFacetsQueryParametersForwarded(t *testing.T) {
	handler, human, token, _ := makeP0P1TestGateway(t, []string{"task.read"})
	routes := handler.Routes()

	req := httptest.NewRequest(
		http.MethodGet,
		"/v1/work-items?scope=all&product_code=NCLOS_GROUP&application_code=SDD&workflow_type=nclos_sdd&node_id=ksv_duyet&keyword=CIF884&include_completed=true&sort_by=record_code&sort_dir=asc&page_size=25",
		nil,
	)
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("X-BPMP-Tenant-ID", "00000000-0000-4000-8000-000000000001")
	req.Header.Set("X-Correlation-ID", "corr-test-1")
	rec := httptest.NewRecorder()
	routes.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("GET /v1/work-items returned %d: %s", rec.Code, rec.Body.String())
	}
	if human.listRequest == nil || human.listRequest.GetProductCode() != "NCLOS_GROUP" ||
		human.listRequest.GetApplicationCode() != "SDD" || human.listRequest.GetKeyword() != "CIF884" ||
		!human.listRequest.GetIncludeCompleted() || human.listRequest.GetSortBy() != "record_code" {
		t.Fatalf("ListWorkItemsRequest did not carry query filters: %+v", human.listRequest)
	}

	facetsReq := httptest.NewRequest(http.MethodGet, "/v1/work-items/facets?include_completed=true", nil)
	facetsReq.Header.Set("Authorization", "Bearer "+token)
	facetsReq.Header.Set("X-BPMP-Tenant-ID", "00000000-0000-4000-8000-000000000001")
	facetsReq.Header.Set("X-Correlation-ID", "corr-test-2")
	facetsRec := httptest.NewRecorder()
	routes.ServeHTTP(facetsRec, facetsReq)
	if facetsRec.Code != http.StatusOK {
		t.Fatalf("GET /v1/work-items/facets returned %d: %s", facetsRec.Code, facetsRec.Body.String())
	}
	if human.facetsRequest == nil || !human.facetsRequest.GetIncludeCompleted() {
		t.Fatalf("GetWorkItemFacetsRequest mismatch: %+v", human.facetsRequest)
	}
}

func TestP1AccessSecurityAndPreferencesEndpointsEnforceCapabilities(t *testing.T) {
	allCaps := []string{
		"authz.catalog.read",
		"identity.permissions.read",
		"identity.password.reset",
		"identity.session.read",
		"identity.session.revoke",
		"user.preferences.read",
		"user.preferences.write",
	}
	handler, _, token, lastPath := makeP0P1TestGateway(t, allCaps)
	routes := handler.Routes()

	cases := []struct {
		method   string
		path     string
		body     string
		wantPath string
	}{
		{http.MethodGet, "/v1/access/roles", "", "/admin/v1/roles"},
		{http.MethodGet, "/v1/access/permissions", "", "/admin/v1/permissions"},
		{http.MethodGet, "/v1/access/resources", "", "/admin/v1/resources"},
		{http.MethodGet, "/v1/access/users/00000000-0000-4000-8000-000000000010/effective-permissions", "", "/admin/v1/users/00000000-0000-4000-8000-000000000010/effective-permissions"},
		{http.MethodPost, "/v1/access/users/00000000-0000-4000-8000-000000000010/reset-password", `{"mode":"EMAIL_LINK"}`, "/admin/v1/users/00000000-0000-4000-8000-000000000010/reset-password"},
		{http.MethodGet, "/v1/access/users/00000000-0000-4000-8000-000000000010/sessions", "", "/admin/v1/users/00000000-0000-4000-8000-000000000010/sessions"},
		{http.MethodDelete, "/v1/access/users/00000000-0000-4000-8000-000000000010/sessions/00000000-0000-4000-8000-000000000099", "", "/admin/v1/users/00000000-0000-4000-8000-000000000010/sessions/00000000-0000-4000-8000-000000000099"},
		{http.MethodGet, "/v1/me/preferences", "", "/admin/v1/me/preferences"},
		{http.MethodPut, "/v1/me/preferences", `{"pinned_nav_ids":["nav-tasklist"]}`, "/admin/v1/me/preferences"},
	}

	for _, tc := range cases {
		var bodyReader io.Reader
		if tc.body != "" {
			bodyReader = strings.NewReader(tc.body)
		}
		req := httptest.NewRequest(tc.method, tc.path, bodyReader)
		req.Header.Set("Authorization", "Bearer "+token)
		req.Header.Set("X-BPMP-Tenant-ID", "00000000-0000-4000-8000-000000000001")
		req.Header.Set("X-Correlation-ID", "corr-test-p1")
		if tc.body != "" {
			req.Header.Set("Content-Type", "application/json")
		}
		rec := httptest.NewRecorder()
		routes.ServeHTTP(rec, req)
		if rec.Code != http.StatusOK {
			t.Fatalf("%s %s returned %d: %s", tc.method, tc.path, rec.Code, rec.Body.String())
		}
		if *lastPath != tc.wantPath {
			t.Fatalf("%s %s proxied to %q, want %q", tc.method, tc.path, *lastPath, tc.wantPath)
		}
	}

	// Verify unauthorized caller receives 403 Forbidden (fail-closed)
	noCapHandler, _, noCapToken, _ := makeP0P1TestGateway(t, []string{"task.read"})
	deniedReq := httptest.NewRequest(http.MethodGet, "/v1/me/preferences", nil)
	deniedReq.Header.Set("Authorization", "Bearer "+noCapToken)
	deniedReq.Header.Set("X-BPMP-Tenant-ID", "00000000-0000-4000-8000-000000000001")
	deniedReq.Header.Set("X-Correlation-ID", "corr-test-denied")
	deniedRec := httptest.NewRecorder()
	noCapHandler.Routes().ServeHTTP(deniedRec, deniedReq)
	if deniedRec.Code != http.StatusForbidden {
		t.Fatalf("expected 403 for missing user.preferences.read, got %d", deniedRec.Code)
	}
}
