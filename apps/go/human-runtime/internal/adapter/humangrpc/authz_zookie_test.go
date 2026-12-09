package humangrpc

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
)

func TestAuthZENAuthorizerSingleBatchAndZookie(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/access/v1/evaluation":
			var req authzen.EvaluationRequest
			_ = json.NewDecoder(r.Body).Decode(&req)
			_ = json.NewEncoder(w).Encode(authzen.EvaluationResponse{
				Decision: req.Action.Name == "USER_TASK:CLAIM",
			})
		case "/access/v1/evaluations":
			var req authzen.EvaluationsRequest
			_ = json.NewDecoder(r.Body).Decode(&req)
			out := make([]authzen.EvaluationResponse, len(req.Evaluations))
			for i, e := range req.Evaluations {
				out[i] = authzen.EvaluationResponse{Decision: e.Action.Name != "USER_TASK:COMPLETE"}
			}
			_ = json.NewEncoder(w).Encode(authzen.EvaluationsResponse{Evaluations: out})
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	azClient := authzen.NewClient(srv.URL, srv.Client())
	authorizer, err := NewAuthZENAuthorizer(azClient)
	if err != nil {
		t.Fatalf("NewAuthZENAuthorizer failed: %v", err)
	}

	if err := authorizer.AuthorizeTask(context.Background(), "tenant-a", "usr-1", "task-1", "USER_TASK:CLAIM", nil); err != nil {
		t.Fatalf("expected CLAIM allowed, got %v", err)
	}
	if err := authorizer.AuthorizeTask(context.Background(), "tenant-a", "usr-1", "task-1", "USER_TASK:COMPLETE", nil); status.Code(err) != codes.PermissionDenied {
		t.Fatalf("expected PermissionDenied for COMPLETE, got %v", err)
	}

	batch, err := authorizer.EvaluateAllowedActionsBatch(
		context.Background(),
		"tenant-a", "usr-1",
		[]string{"t-1", "t-2"},
		[]string{"USER_TASK:READ", "USER_TASK:CLAIM", "USER_TASK:COMPLETE"},
	)
	if err != nil {
		t.Fatalf("EvaluateAllowedActionsBatch failed: %v", err)
	}
	if len(batch["t-1"]) != 2 || len(batch["t-2"]) != 2 {
		t.Fatalf("expected 2 allowed actions per task, got %+v", batch)
	}

	// Zookie freshness: fresh passes, stale fails closed with FailedPrecondition, malformed fails InvalidArgument
	zk := authz.MintZookie(10)
	ctxWithZk := metadata.NewIncomingContext(context.Background(), metadata.Pairs(MetadataAuthzZookie, zk))
	if err := VerifyZookieFreshness(ctxWithZk, 10); err != nil {
		t.Fatalf("expected fresh zookie pass, got %v", err)
	}
	if err := VerifyZookieFreshness(ctxWithZk, 9); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("expected FailedPrecondition for stale epoch, got %v", err)
	}
	badCtx := metadata.NewIncomingContext(context.Background(), metadata.Pairs(MetadataAuthzZookie, "bad_token"))
	if err := VerifyZookieFreshness(badCtx, 12); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("expected InvalidArgument for malformed zookie, got %v", err)
	}
}
