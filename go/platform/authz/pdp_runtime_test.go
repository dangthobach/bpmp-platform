package authz

import (
	"context"
	"errors"
	"sync/atomic"
	"testing"
	"time"
)

type evalFunc func(ctx context.Context, req PolicyEvalRequest) (DecisionResult, error)

func (f evalFunc) Evaluate(ctx context.Context, req PolicyEvalRequest) (DecisionResult, error) {
	return f(ctx, req)
}

func TestResolveEffectiveScopesUnionAndExpiry(t *testing.T) {
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)
	expired := now.Add(-1 * time.Minute)
	future := now.Add(1 * time.Hour)

	grants := []DataScopeGrant{
		{Permission: "ods:invoice:read", Scope: ScopeOrgSubtree, ScopeRefID: "ou-north", ExpiresAt: &future},
		{Permission: "ods:invoice:read", Scope: ScopeOrgUnit, ScopeRefID: "ou-hn01"},
		{Permission: "ods:invoice:read", Scope: ScopeCustomSet, ScopeRefID: "set-vip"},
		{Permission: "ods:invoice:read", Scope: ScopeTenantAll, ExpiresAt: &expired}, // expired -> ignored!
		{Permission: "ods:invoice:approve", Scope: ScopeOrgUnit, ScopeRefID: "ou-hn01"},
	}

	readScopes := ResolveEffectiveScopes(grants, "ods:invoice:read", now)
	if readScopes.TenantAll {
		t.Fatal("expired TENANT_ALL grant must not be included")
	}
	if len(readScopes.OrgSubtreeRootIDs) != 1 || readScopes.OrgSubtreeRootIDs[0] != "ou-north" {
		t.Fatalf("unexpected subtree roots: %#v", readScopes.OrgSubtreeRootIDs)
	}
	if len(readScopes.OrgUnitIDs) != 1 || readScopes.OrgUnitIDs[0] != "ou-hn01" {
		t.Fatalf("unexpected org units: %#v", readScopes.OrgUnitIDs)
	}
	if len(readScopes.CustomSetIDs) != 1 || readScopes.CustomSetIDs[0] != "set-vip" {
		t.Fatalf("unexpected custom sets: %#v", readScopes.CustomSetIDs)
	}

	approveScopes := ResolveEffectiveScopes(grants, "ods:invoice:approve", now)
	if len(approveScopes.OrgSubtreeRootIDs) != 0 || len(approveScopes.OrgUnitIDs) != 1 {
		t.Fatalf("approve scope should stay narrow (ORG_UNIT only): %#v", approveScopes)
	}

	deleteScopes := ResolveEffectiveScopes(grants, "ods:invoice:delete", now)
	if !deleteScopes.Empty() {
		t.Fatalf("ungranted permission must yield empty scope set (fail-closed): %#v", deleteScopes)
	}
}

func TestCombineDecisionsPrecedence(t *testing.T) {
	if r := CombineDecisions(DecisionInputs{RoleDeny: true, RBACABACAllowed: true, BoundaryEnforce: true, BoundaryAllowed: true}); r.Allowed {
		t.Fatalf("explicit role deny must override allow: %#v", r)
	}
	if r := CombineDecisions(DecisionInputs{DSoDDeny: true, TBACAllowed: true}); r.Allowed {
		t.Fatalf("DSoD deny must override TBAC allow: %#v", r)
	}
	if r := CombineDecisions(DecisionInputs{BoundaryEnforce: true, BoundaryAllowed: false, RBACABACAllowed: true}); r.Allowed {
		t.Fatalf("permission boundary must restrict RBAC allow: %#v", r)
	}
	if r := CombineDecisions(DecisionInputs{BoundaryEnforce: true, BoundaryAllowed: true, TBACAllowed: true}); !r.Allowed {
		t.Fatalf("boundary intersection with TBAC allow should allow: %#v", r)
	}
	if r := CombineDecisions(DecisionInputs{}); r.Allowed || r.Reason != "implicit_deny" {
		t.Fatalf("empty inputs must implicit-deny: %#v", r)
	}
}

func TestEpochSyncGuardWaitsAndFailsClosed(t *testing.T) {
	var currentEpoch atomic.Uint64
	currentEpoch.Store(4)

	guard := &EpochSyncGuard{
		LocalEpoch: func(context.Context, string) (uint64, error) {
			return currentEpoch.Load(), nil
		},
		MaxWait:      40 * time.Millisecond,
		PollInterval: 5 * time.Millisecond,
	}

	// Fails closed when local epoch stays behind
	if err := guard.EnsureFresh(context.Background(), "tenant-a", 5); !errors.Is(err, ErrStalePDPEpoch) {
		t.Fatalf("expected ErrStalePDPEpoch, got %v", err)
	}

	// Succeeds when OPAL sync bumps epoch within bounded wait
	go func() {
		time.Sleep(12 * time.Millisecond)
		currentEpoch.Store(5)
	}()
	if err := guard.EnsureFresh(context.Background(), "tenant-a", 5); err != nil {
		t.Fatalf("expected sync to succeed within MaxWait, got %v", err)
	}
}

func TestShadowEvaluatorPreservesPrimaryAndLogsDivergences(t *testing.T) {
	var logged []ShadowDivergence
	shadow := &ShadowEvaluator{
		Primary: evalFunc(func(context.Context, PolicyEvalRequest) (DecisionResult, error) {
			return DecisionResult{Allowed: true, Reason: "allow"}, nil
		}),
		Shadow: evalFunc(func(context.Context, PolicyEvalRequest) (DecisionResult, error) {
			return DecisionResult{Allowed: false, Reason: "candidate_deny"}, nil
		}),
		OnDivergence: func(d ShadowDivergence) { logged = append(logged, d) },
	}

	res, err := shadow.Evaluate(context.Background(), PolicyEvalRequest{
		TenantID: "tenant-a", ActorID: "user-1", Action: "ods:case:approve",
	})
	if err != nil || !res.Allowed {
		t.Fatalf("shadow divergence must never alter primary decision: res=%#v err=%v", res, err)
	}
	total, divs, denies, allows := shadow.Stats()
	if total != 1 || divs != 1 || denies != 1 || allows != 0 || len(logged) != 1 {
		t.Fatalf("unexpected shadow stats: total=%d divs=%d denies=%d allows=%d logged=%d", total, divs, denies, allows, len(logged))
	}
}

func TestKafkaTxnContextSignVerifyAndTamperRejection(t *testing.T) {
	secret := []byte("super-secret-kafka-tctx-signing-key-32b")
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)

	header, err := SignKafkaTxnContext(secret, KafkaTxnContext{
		TenantID:      "11111111-1111-4111-8111-111111111111",
		ActorID:       "actor-42",
		TxnID:         "txn-999",
		AuthzEpoch:    7,
		Action:        "ods:case:disburse",
		ResourceURN:   "urn:bpmp:ods:case:CASE-101",
		ReEvaluate:    true,
		IssuedAtUnix:  now.Unix(),
		ExpiresAtUnix: now.Add(5 * time.Minute).Unix(),
	})
	if err != nil {
		t.Fatalf("sign tctx: %v", err)
	}

	verified, err := VerifyKafkaTxnContext(secret, header, now.Add(1*time.Minute))
	if err != nil {
		t.Fatalf("verify valid tctx: %v", err)
	}
	if verified.TenantID != "11111111-1111-4111-8111-111111111111" || !verified.ReEvaluate || verified.AuthzEpoch != 7 {
		t.Fatalf("unexpected verified tctx: %#v", verified)
	}

	// Tampered header rejected
	if _, err := VerifyKafkaTxnContext(secret, header+"x", now); !errors.Is(err, ErrInvalidTctx) {
		t.Fatalf("expected ErrInvalidTctx on tamper, got %v", err)
	}
	// Expired header rejected
	if _, err := VerifyKafkaTxnContext(secret, header, now.Add(10*time.Minute)); !errors.Is(err, ErrExpiredTctx) {
		t.Fatalf("expected ErrExpiredTctx on expiry, got %v", err)
	}
}
