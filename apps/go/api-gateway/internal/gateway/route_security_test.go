package gateway

import (
	"bytes"
	"crypto/ed25519"
	"go/ast"
	"go/parser"
	"go/token"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
	"time"
)

// TestAllMountedGatewayRoutesEnforceFailClosedAuth walks every route registered in
// Handler.Routes() (including direct mux registrations outside publicOperationDefinitions)
// and proves that no unauthenticated shadow API can reach an upstream handler.
func TestAllMountedGatewayRoutesEnforceFailClosedAuth(t *testing.T) {
	fset := token.NewFileSet()
	file, err := parser.ParseFile(fset, "handler.go", nil, 0)
	if err != nil {
		t.Fatalf("parse handler.go: %v", err)
	}

	var directPatterns []string
	ast.Inspect(file, func(n ast.Node) bool {
		fn, ok := n.(*ast.FuncDecl)
		if !ok || fn.Name.Name != "Routes" {
			return true
		}
		ast.Inspect(fn.Body, func(inner ast.Node) bool {
			call, ok := inner.(*ast.CallExpr)
			if !ok {
				return true
			}
			sel, ok := call.Fun.(*ast.SelectorExpr)
			if !ok || (sel.Sel.Name != "HandleFunc" && sel.Sel.Name != "Handle") || len(call.Args) < 1 {
				return true
			}
			if lit, ok := call.Args[0].(*ast.BasicLit); ok && lit.Kind == token.STRING {
				if pattern, unquoteErr := strconv.Unquote(lit.Value); unquoteErr == nil {
					directPatterns = append(directPatterns, pattern)
				}
			}
			return true
		})
		return false
	})

	if len(directPatterns) == 0 {
		t.Fatal("failed to extract any direct mux patterns from Handler.Routes()")
	}

	// Build a Handler with all optional proxies/backends mounted using a fail-on-call upstream.
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	var upstreamTouched bool
	failUpstream := doerFunc(func(r *http.Request) (*http.Response, error) {
		upstreamTouched = true
		return &http.Response{
			StatusCode: http.StatusOK,
			Header:     http.Header{"Content-Type": []string{"application/json"}},
			Body:       io.NopCloser(strings.NewReader(`{}`)),
		}, nil
	})
	handler, err := NewHandler(
		&recordingEngine{},
		&recordingHuman{},
		testVerifier(t, pub),
		&workloadSigner{id: "api-gateway", keyID: "gw-k1", key: priv, ttl: time.Minute},
		allowLimiter{},
		staticPolicyProvider{},
		WithRuntimeV1Backend(&stubRuntimeV1Backend{}),
		WithCaseServiceProxy(failUpstream, "https://case.internal"),
		WithNotificationServiceProxy(failUpstream, "https://notification.internal"),
		WithDocumentAdapterProxy(failUpstream, "https://document.internal"),
		WithIntegrationHubProxy(failUpstream, "https://integration.internal"),
		WithMasterDataProxy(failUpstream, "https://mdm.internal"),
		WithAuditProjectionProxy(failUpstream, "https://audit.internal"),
		WithAllocationProxy(failUpstream, "https://allocation.internal"),
		WithDecisionProxy(failUpstream, "https://decision.internal"),
		WithAuthorizationAdmin(failUpstream, "https://authz.internal", "authz-service"),
		WithOrganizationProxy(failUpstream, "https://org.internal"),
		WithRealtimeProxy(failUpstream, "https://realtime.internal"),
	)
	if err != nil {
		t.Fatalf("NewHandler: %v", err)
	}
	routes := handler.Routes()

	// Explicit allowlist of intentionally unauthenticated endpoints.
	publicAllowlist := map[string]bool{
		"GET /metrics":            true,
		"GET /auth/oidc/login":    true,
		"GET /auth/oidc/callback": true,
	}

	// Combine extracted direct mux patterns + proxy patterns + publicOperationDefinitions.
	checked := map[string]bool{}
	testPatterns := append([]string(nil), directPatterns...)
	for _, op := range PublicOperations() {
		testPatterns = append(testPatterns, op.Method+" "+op.Path)
	}
	// Also explicitly cover wildcard proxy prefixes built in loops in Handler.Routes().
	testPatterns = append(testPatterns,
		"GET /v1/notifications/templates",
		"POST /v1/notifications/send",
		"GET /v1/documents",
		"POST /v1/documents/uploads",
		"GET /v1/document-templates",
		"POST /v1/document-templates",
		"GET /v1/admin/endpoints",
		"POST /v1/data-transform/query",
		"POST /v1/admin/data-transform/datasources",
		"GET /v1/mdm/datasets",
		"POST /v1/mdm/datasets/d1/change-requests",
		"GET /v1/allocations",
		"POST /v1/allocations/rules",
		"POST /v1/decisions/eval",
	)

	for _, pattern := range testPatterns {
		if checked[pattern] || publicAllowlist[pattern] {
			continue
		}
		checked[pattern] = true
		parts := strings.SplitN(pattern, " ", 2)
		if len(parts) != 2 {
			continue
		}
		method, path := parts[0], parts[1]
		// Replace Go 1.22 mux placeholders with valid concrete segments.
		concretePath := strings.NewReplacer(
			"{rest...}", "probe",
			"{incidentId}", "inc-1",
			"{tenantID}", "00000000-0000-4000-8000-000000000001",
			"{orgID}", "org-1",
			"{nodeID}", "node-1",
			"{branchID}", "branch-1",
			"{requestID}", "req-1",
			"{instanceID}", "inst-1",
			"{workItemID}", "wi-1",
			"{caseID}", "case-1",
			"{batchID}", "batch-1",
			"{queryID}", "q-1",
			"{dashboardID}", "d-1",
			"{exportID}", "e-1",
			"{draftID}", "dr-1",
			"{versionID}", "v-1",
			"{modelID}", "m-1",
			"{formID}", "f-1",
			"{projectID}", "p-1",
			"{profileID}", "pr-1",
			"{assignmentID}", "a-1",
			"{userID}", "00000000-0000-4000-8000-000000000010",
			"{sessionID}", "00000000-0000-4000-8000-000000000099",
			"{roleID}", "00000000-0000-4000-8000-000000000020",
			"{key}", "k1",
			"{scopeType}", "tenant",
			"{scopeID}", "s1",
		).Replace(path)

		upstreamTouched = false
		var body io.Reader
		if method == http.MethodPost || method == http.MethodPut || method == http.MethodPatch {
			body = bytes.NewBufferString(`{}`)
		}
		req := httptest.NewRequest(method, concretePath, body)
		req.Header.Set("X-BPMP-Tenant-ID", "00000000-0000-4000-8000-000000000001")
		req.Header.Set("X-Command-ID", "cmd-route-sec")
		req.Header.Set("Idempotency-Key", "idem-route-sec")
		req.Header.Set("X-Correlation-ID", "corr-route-sec")
		rec := httptest.NewRecorder()
		routes.ServeHTTP(rec, req)

		if rec.Code == http.StatusOK || rec.Code == http.StatusCreated || rec.Code == http.StatusAccepted || rec.Code == http.StatusNoContent {
			t.Fatalf("SHADOW / UNAUTHENTICATED ROUTE DETECTED: %s %s returned %d without credentials", method, concretePath, rec.Code)
		}
		if upstreamTouched {
			t.Fatalf("SHADOW / UNAUTHENTICATED ROUTE REACHED UPSTREAM: %s %s", method, concretePath)
		}
	}
}
