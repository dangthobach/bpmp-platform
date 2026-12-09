package queryauth

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
	"github.com/dangthobach/bpmp-platform/go/platform/opafilter"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
)

func TestHybridQueryGateAuthZENAndZookie(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/access/v1/evaluation":
			_ = json.NewEncoder(w).Encode(authzen.EvaluationResponse{Decision: true})
		case "/v1/compile/ods/records/filters/include":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"result": map[string]any{
					"query": map[string]any{
						"type":     "field",
						"operator": "in_subtree_of",
						"field":    "records.owner_org_unit_id",
						"value":    []any{"ou_hn"},
					},
				},
			})
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	gate, err := NewHybridQueryGate(
		authzen.NewClient(srv.URL, srv.Client()),
		opafilter.NewClient(srv.URL, map[string]string{"owner_org_unit_id": "resource_branch_id"}, srv.Client()),
	)
	if err != nil {
		t.Fatalf("NewHybridQueryGate failed: %v", err)
	}
	if err := gate.AuthorizeQueryResource(context.Background(), "tenant-a", "usr-1", "dashboard", "dash-1", "dashboard:read"); err != nil {
		t.Fatalf("AuthorizeQueryResource failed: %v", err)
	}
	res, err := gate.CompileReadFilter(context.Background(), opafilter.UCASTCompileOptions{
		PolicyPath: "ods/records/filters/include",
		TableAlias: "records",
	}, map[string]any{"user": map[string]any{"sub": "usr-1"}}, 1)
	if err != nil || res.Decision != opafilter.ConditionalAllow {
		t.Fatalf("expected ConditionalAllow, got %+v err=%v", res, err)
	}

	zk := authz.MintZookie(5)
	ctx := metadata.NewIncomingContext(context.Background(), metadata.Pairs(MetadataAuthzZookie, zk))
	if err := CheckZookie(ctx, 5); err != nil {
		t.Fatalf("expected fresh zookie pass, got %v", err)
	}
	if err := CheckZookie(ctx, 4); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("expected FailedPrecondition for stale epoch, got %v", err)
	}
}
