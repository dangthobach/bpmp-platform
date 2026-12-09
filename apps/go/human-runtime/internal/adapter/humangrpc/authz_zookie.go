package humangrpc

import (
	"context"
	"errors"
	"strings"

	"github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
)

const (
	// MetadataAuthzZookie propagates the caller's consistency token across gRPC hops.
	MetadataAuthzZookie = "x-authz-zookie"
	// MetadataAuthzEpochStale signals the caller/gateway to refresh its capability manifest & policy cache.
	MetadataAuthzEpochStale = "x-authz-epoch-stale"
)

// AuthZENAuthorizer wraps OpenID AuthZEN 1.0 single & batch evaluation + Zookie consistency checks
// for Human Runtime work-item operations. Always fails closed when PDP transport fails.
type AuthZENAuthorizer struct {
	client *authzen.Client
}

func NewAuthZENAuthorizer(client *authzen.Client) (*AuthZENAuthorizer, error) {
	if client == nil {
		return nil, errors.New("authzen client is required")
	}
	return &AuthZENAuthorizer{client: client}, nil
}

// AuthorizeTask evaluates a single task action via AuthZEN 1.0 (Fail-Closed).
func (a *AuthZENAuthorizer) AuthorizeTask(
	ctx context.Context,
	tenantID, actorID, taskID, action string,
	extraContext map[string]any,
) error {
	if a == nil || a.client == nil {
		return status.Error(codes.PermissionDenied, "authzen authorizer unavailable")
	}
	evalCtx := map[string]any{"tenant_id": tenantID}
	for k, v := range extraContext {
		evalCtx[k] = v
	}
	resp, err := a.client.Evaluate(ctx, authzen.EvaluationRequest{
		Subject:  authzen.Subject{Type: "user", ID: actorID},
		Resource: authzen.Resource{Type: "user_task", ID: taskID},
		Action:   authzen.Action{Name: action},
		Context:  evalCtx,
	})
	if err != nil {
		return status.Errorf(codes.Unavailable, "authzen PDP unavailable (fail-closed): %v", err)
	}
	if !resp.Decision {
		return status.Error(codes.PermissionDenied, "denied by AuthZEN policy")
	}
	return nil
}

// EvaluateAllowedActionsBatch pre-computes allowed actions per task row in a single AuthZEN batch call
// (semantics: execute_all) so Tasklist responses populate items[].allowed_actions without N+1 calls.
func (a *AuthZENAuthorizer) EvaluateAllowedActionsBatch(
	ctx context.Context,
	tenantID, actorID string,
	taskIDs []string,
	actions []string,
) (map[string][]string, error) {
	out := make(map[string][]string, len(taskIDs))
	if len(taskIDs) == 0 || len(actions) == 0 {
		return out, nil
	}
	if a == nil || a.client == nil {
		return nil, status.Error(codes.PermissionDenied, "authzen authorizer unavailable")
	}
	evals := make([]authzen.EvaluationRequest, 0, len(taskIDs)*len(actions))
	type pair struct{ taskID, action string }
	pairs := make([]pair, 0, len(taskIDs)*len(actions))
	for _, tid := range taskIDs {
		out[tid] = []string{}
		for _, act := range actions {
			evals = append(evals, authzen.EvaluationRequest{
				Subject:  authzen.Subject{Type: "user", ID: actorID},
				Resource: authzen.Resource{Type: "user_task", ID: tid},
				Action:   authzen.Action{Name: act},
				Context:  map[string]any{"tenant_id": tenantID},
			})
			pairs = append(pairs, pair{taskID: tid, action: act})
		}
	}
	batchResp, err := a.client.EvaluateBatch(ctx, authzen.EvaluationsRequest{
		Options:     &authzen.EvaluationsOptions{EvaluationsSemantic: authzen.SemanticsExecuteAll},
		Evaluations: evals,
	})
	if err != nil {
		return nil, status.Errorf(codes.Unavailable, "authzen batch PDP unavailable (fail-closed): %v", err)
	}
	if len(batchResp.Evaluations) != len(pairs) {
		return nil, status.Error(codes.Internal, "authzen batch response count mismatch")
	}
	for i, res := range batchResp.Evaluations {
		if res.Decision {
			p := pairs[i]
			out[p.taskID] = append(out[p.taskID], p.action)
		}
	}
	return out, nil
}

// VerifyZookieFreshness parses incoming x-authz-zookie gRPC metadata and verifies the local
// snapshot epoch is at least as fresh as the caller's Zookie (preventing the New Enemy Problem).
func VerifyZookieFreshness(ctx context.Context, localSnapshotEpoch uint64) error {
	md, ok := metadata.FromIncomingContext(ctx)
	if !ok {
		return nil
	}
	values := md.Get(MetadataAuthzZookie)
	if len(values) == 0 || strings.TrimSpace(values[0]) == "" {
		return nil
	}
	requiredZookie := strings.TrimSpace(values[0])
	if _, err := authz.ParseZookie(requiredZookie); err != nil {
		return status.Errorf(codes.InvalidArgument, "invalid x-authz-zookie: %v", err)
	}
	if !authz.IsSnapshotFresh(authz.MintZookie(localSnapshotEpoch), requiredZookie) {
		_ = grpc.SetHeader(ctx, metadata.Pairs(MetadataAuthzEpochStale, "true"))
		return status.Error(codes.FailedPrecondition, "authorization snapshot behind required zookie revision")
	}
	return nil
}
