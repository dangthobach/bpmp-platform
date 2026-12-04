package queryauth

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/sha256"
	"errors"
	"sort"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/projection-service/internal/application"
	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	"github.com/dangthobach/bpmp-platform/go/platform/jwtauth"
	"google.golang.org/protobuf/proto"
)

type Config struct {
	MaxCapabilities int
}

type Authorizer struct {
	verifier        *jwtauth.Verifier
	maxCapabilities int
	now             func() time.Time
	pdp             PDP
	epochs          EpochStore
	bundles         *BundleStore
	ownerID         string
	branchScopes    BranchScopeResolver
	internalKeys    map[string]ed25519.PublicKey
	workloadID      string
	clockSkew       time.Duration
}

func (a *Authorizer) WithBranchScopeResolver(resolver BranchScopeResolver) *Authorizer {
	a.branchScopes = resolver
	return a
}

func (a *Authorizer) WithInternalActorProof(workloadID string, keys map[string]ed25519.PublicKey, clockSkew time.Duration) *Authorizer {
	copied := make(map[string]ed25519.PublicKey, len(keys))
	for id, key := range keys {
		if id != "" && len(key) == ed25519.PublicKeySize {
			copied[id] = append(ed25519.PublicKey(nil), key...)
		}
	}
	a.workloadID = workloadID
	a.internalKeys = copied
	a.clockSkew = clockSkew
	return a
}

func WithDurableBundle(config Config, verifier *jwtauth.Verifier, bundles *BundleStore, ownerID string, epochs EpochStore) (*Authorizer, error) {
	if bundles == nil || ownerID == "" || epochs == nil {
		return nil, errors.New("verified local policy bundles and durable revoke store required")
	}
	authorizer, err := New(config, verifier)
	if err != nil {
		return nil, err
	}
	authorizer.bundles, authorizer.ownerID, authorizer.epochs = bundles, ownerID, epochs
	return authorizer, nil
}

type EpochStore interface {
	Check(context.Context, string, string, uint64) error
}

func WithDurableRevoke(config Config, verifier *jwtauth.Verifier, pdp PDP, epochs EpochStore) (*Authorizer, error) {
	if epochs == nil {
		return nil, errors.New("durable revoke store required")
	}
	a, err := WithPDP(config, verifier, pdp)
	if err != nil {
		return nil, err
	}
	a.epochs = epochs
	return a, nil
}

func WithPDP(config Config, verifier *jwtauth.Verifier, pdp PDP) (*Authorizer, error) {
	if pdp == nil {
		return nil, errors.New("query PDP required")
	}
	authorizer, err := New(config, verifier)
	if err != nil {
		return nil, err
	}
	authorizer.pdp = pdp
	return authorizer, nil
}

func New(config Config, verifier *jwtauth.Verifier) (*Authorizer, error) {
	if verifier == nil || config.MaxCapabilities <= 0 {
		return nil, errors.New("projection query authorizer configuration is invalid")
	}
	return &Authorizer{
		verifier: verifier, maxCapabilities: config.MaxCapabilities,
		now: func() time.Time { return time.Now().UTC() },
	}, nil
}

func (a *Authorizer) AuthorizeQuery(
	ctx context.Context,
	request application.QueryAuthorizationRequest,
) (application.QueryAuthorization, error) {
	if len(request.Credential.SignedProof) == 0 || request.TenantID == "" ||
		request.Policy.PolicyVersion == "" {
		return application.QueryAuthorization{}, application.ErrQueryForbidden
	}
	now := a.now()
	var identity jwtauth.Identity
	var err error
	switch request.Credential.Type {
	case application.ActorProofOriginalJWT:
		identity, err = a.verifier.Verify(
			string(request.Credential.SignedProof), request.TenantID, now,
		)
	case application.ActorProofSignedInternalContext:
		identity, err = a.verifyInternalContext(request.Credential.SignedProof, request.TenantID, now)
	default:
		return application.QueryAuthorization{}, application.ErrQueryForbidden
	}
	if err != nil || len(identity.Capabilities) > a.maxCapabilities {
		return application.QueryAuthorization{}, application.ErrQueryForbidden
	}
	requiredEpoch := max(request.Policy.QueryMinRevokeEpoch, request.Policy.QueryActorRevokeEpochs[identity.Subject])
	if identity.RevokeEpoch < requiredEpoch || request.Policy.QueryMaxTokenAge <= 0 || identity.IssuedAt.IsZero() || now.Sub(identity.IssuedAt) > request.Policy.QueryMaxTokenAge {
		return application.QueryAuthorization{}, application.ErrQueryForbidden
	}
	capabilities, valid := capabilitySet(identity.Capabilities)
	if a.epochs != nil {
		if err := a.epochs.Check(ctx, request.TenantID, identity.Subject, identity.RevokeEpoch); err != nil {
			return application.QueryAuthorization{}, err
		}
	}
	if !valid {
		return application.QueryAuthorization{}, application.ErrQueryForbidden
	}
	if a.bundles != nil {
		if len(identity.Roles) > a.maxCapabilities || !validSet(identity.Roles) {
			return application.QueryAuthorization{}, application.ErrQueryForbidden
		}
		return a.bundles.Evaluate(ctx, request, identity.Subject, identity.Roles, identity.Capabilities, identity.RevokeEpoch, a.ownerID, now, a.branchScopes)
	}
	if a.pdp != nil {
		_, all := capabilities[request.Policy.QueryAllCapability]
		_, own := capabilities[request.Policy.QueryOwnCapability]
		if !all && !own {
			return application.QueryAuthorization{}, application.ErrQueryForbidden
		}
		authorization, err := a.pdp.Evaluate(ctx, request, identity.Subject)
		if err != nil {
			return application.QueryAuthorization{}, err
		}
		if !all {
			ceiling := application.ProcessExpression{Predicate: &application.ProcessPredicate{Field: application.ProcessInitiatorActorID, Operator: application.CompareEqual, Values: []application.QueryValue{{Kind: application.ValueString, String: identity.Subject}}}}
			if authorization.Filter == nil {
				authorization.Filter = &ceiling
			} else {
				authorization.Filter = &application.ProcessExpression{Logical: application.LogicalAnd, Children: []application.ProcessExpression{ceiling, *authorization.Filter}}
			}
		}
		authorization.Capabilities = append([]string(nil), identity.Capabilities...)
		return authorization, nil
	}
	authorization := application.QueryAuthorization{
		SubjectID: identity.Subject, PolicyVersion: request.Policy.PolicyVersion, Capabilities: append([]string(nil), identity.Capabilities...),
	}
	if _, allowed := capabilities[request.Policy.QueryAllCapability]; allowed {
		return authorization, nil
	}
	if _, allowed := capabilities[request.Policy.QueryOwnCapability]; !allowed {
		return application.QueryAuthorization{}, application.ErrQueryForbidden
	}
	authorization.Filter = &application.ProcessExpression{
		Predicate: &application.ProcessPredicate{
			Field: application.ProcessInitiatorActorID, Operator: application.CompareEqual,
			Values: []application.QueryValue{{Kind: application.ValueString, String: identity.Subject}},
		},
	}
	return authorization, nil
}

func (a *Authorizer) verifyInternalContext(raw []byte, tenantID string, now time.Time) (jwtauth.Identity, error) {
	if len(a.internalKeys) == 0 || a.workloadID == "" {
		return jwtauth.Identity{}, errors.New("signed internal actor context is not enabled")
	}
	var proof authv1.SignedActorContext
	if proto.Unmarshal(raw, &proof) != nil {
		return jwtauth.Identity{}, errors.New("malformed signed actor context")
	}
	canonical, err := (proto.MarshalOptions{Deterministic: true}).Marshal(&proof)
	if err != nil || !bytes.Equal(canonical, raw) {
		return jwtauth.Identity{}, errors.New("noncanonical signed actor context")
	}
	if proof.GetSchemaVersion() != 1 || proof.GetTenantId() != tenantID || proof.GetActorId() == "" ||
		proof.GetAudienceWorkloadId() != a.workloadID || proof.GetSigningKeyId() == "" ||
		!sort.StringsAreSorted(proof.GetRoles()) || !sort.StringsAreSorted(proof.GetCapabilities()) {
		return jwtauth.Identity{}, errors.New("signed actor context scope is invalid")
	}
	nowMS := uint64(now.UnixMilli())
	skewMS := uint64(a.clockSkew.Milliseconds())
	if proof.GetIssuedAtEpochMs() > nowMS+skewMS || nowMS >= proof.GetExpiresAtEpochMs()+skewMS ||
		proof.GetIssuedAtEpochMs() >= proof.GetExpiresAtEpochMs() {
		return jwtauth.Identity{}, errors.New("signed actor context expired")
	}
	contentHash := append([]byte(nil), proof.GetContentHash()...)
	signature := append([]byte(nil), proof.GetSignature()...)
	proof.ContentHash, proof.Signature = nil, nil
	unsigned, err := (proto.MarshalOptions{Deterministic: true}).Marshal(&proof)
	if err != nil {
		return jwtauth.Identity{}, err
	}
	digest := sha256.Sum256(unsigned)
	key := a.internalKeys[proof.GetSigningKeyId()]
	if !bytes.Equal(contentHash, digest[:]) || len(key) != ed25519.PublicKeySize || !ed25519.Verify(key, digest[:], signature) {
		return jwtauth.Identity{}, errors.New("signed actor context signature is invalid")
	}
	return jwtauth.Identity{
		Subject:      proof.GetActorId(),
		TenantID:     proof.GetTenantId(),
		Roles:        append([]string(nil), proof.GetRoles()...),
		Capabilities: append([]string(nil), proof.GetCapabilities()...),
		RevokeEpoch:  proof.GetRevokeEpoch(),
		IssuedAt:     time.UnixMilli(int64(proof.GetIssuedAtEpochMs())).UTC(),
	}, nil
}

func validSet(values []string) bool {
	seen := make(map[string]struct{}, len(values))
	for _, value := range values {
		if value == "" {
			return false
		}
		if _, ok := seen[value]; ok {
			return false
		}
		seen[value] = struct{}{}
	}
	return true
}

func capabilitySet(values []string) (map[string]struct{}, bool) {
	result := make(map[string]struct{}, len(values))
	for _, value := range values {
		if value == "" {
			return nil, false
		}
		if _, duplicate := result[value]; duplicate {
			return nil, false
		}
		result[value] = struct{}{}
	}
	return result, true
}

var _ application.QueryAuthorizer = (*Authorizer)(nil)
