package queryauth

import (
	"context"
	"errors"
	"strings"

	"github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
	"github.com/dangthobach/bpmp-platform/go/platform/opafilter"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
)

const (
	MetadataAuthzZookie     = "x-authz-zookie"
	MetadataAuthzEpochStale = "x-authz-epoch-stale"
)

// HybridQueryGate integrates AuthZEN 1.0 point-checks, OPA UCAST partial-evaluation filtering,
// and Zookie snapshot freshness checks for Projection Service read paths.
type HybridQueryGate struct {
	authzenClient *authzen.Client
	opaFilter     *opafilter.Client
}

func NewHybridQueryGate(azClient *authzen.Client, opaClient *opafilter.Client) (*HybridQueryGate, error) {
	if azClient == nil && opaClient == nil {
		return nil, errors.New("hybrid query gate requires at least one of authzen or opafilter client")
	}
	return &HybridQueryGate{
		authzenClient: azClient,
		opaFilter:     opaClient,
	}, nil
}

// CheckZookie enforces that local projection authz revision >= incoming Zookie epoch.
func CheckZookie(ctx context.Context, localEpoch uint64) error {
	md, ok := metadata.FromIncomingContext(ctx)
	if !ok {
		return nil
	}
	raw := md.Get(MetadataAuthzZookie)
	if len(raw) == 0 || strings.TrimSpace(raw[0]) == "" {
		return nil
	}
	requiredZookie := strings.TrimSpace(raw[0])
	if _, err := authz.ParseZookie(requiredZookie); err != nil {
		return status.Errorf(codes.InvalidArgument, "invalid x-authz-zookie: %v", err)
	}
	if !authz.IsSnapshotFresh(authz.MintZookie(localEpoch), requiredZookie) {
		_ = grpc.SetHeader(ctx, metadata.Pairs(MetadataAuthzEpochStale, "true"))
		return status.Error(codes.FailedPrecondition, "projection authz snapshot behind required zookie")
	}
	return nil
}

// AuthorizeQueryResource checks access to a queryable resource/dashboard via AuthZEN 1.0 (Fail-Closed).
func (g *HybridQueryGate) AuthorizeQueryResource(
	ctx context.Context,
	tenantID, actorID, resourceType, resourceID, action string,
) error {
	if g == nil || g.authzenClient == nil {
		return status.Error(codes.PermissionDenied, "authzen client not configured")
	}
	resp, err := g.authzenClient.Evaluate(ctx, authzen.EvaluationRequest{
		Subject:  authzen.Subject{Type: "user", ID: actorID},
		Resource: authzen.Resource{Type: resourceType, ID: resourceID},
		Action:   authzen.Action{Name: action},
		Context:  map[string]any{"tenant_id": tenantID},
	})
	if err != nil {
		return status.Errorf(codes.Unavailable, "authzen PDP unavailable (fail-closed): %v", err)
	}
	if !resp.Decision {
		return status.Error(codes.PermissionDenied, "query access denied by AuthZEN policy")
	}
	return nil
}

// CompileReadFilter evaluates OPA UCAST partial evaluation and returns SQL/OpenSearch filter + column masks.
func (g *HybridQueryGate) CompileReadFilter(
	ctx context.Context,
	opts opafilter.UCASTCompileOptions,
	input map[string]any,
	startArgIndex int,
) (opafilter.UCASTCompileResult, error) {
	if g == nil || g.opaFilter == nil {
		return opafilter.UCASTCompileResult{Decision: opafilter.UnconditionalDeny}, errors.New("opafilter client not configured")
	}
	return g.opaFilter.CompileUCAST(ctx, opts, input, startArgIndex)
}
