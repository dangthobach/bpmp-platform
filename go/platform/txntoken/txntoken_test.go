package txntoken

import (
	"crypto/ed25519"
	"errors"
	"testing"
	"time"
)

func TestTxnTokenIssueVerifyAndRFC8693Downscoping(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Date(2026, 12, 9, 10, 0, 0, 0, time.UTC)
	signer, err := NewEdDSASigner("https://tts.internal.platform.io", "urn:platform:trust-domain:prod-vn", "tts-2026-q4", priv, 3*time.Minute)
	if err != nil {
		t.Fatal(err)
	}
	verifier, err := NewEdDSAVerifier("https://tts.internal.platform.io", "urn:platform:trust-domain:prod-vn", map[string]ed25519.PublicKey{"tts-2026-q4": pub}, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}

	raw, err := signer.Issue(IssueRequest{
		TxnID:  "txn_0193a92b",
		Sub:    "usr_0193a900",
		ReqWL:  "spiffe://prod-vn/ns/edge/sa/api-gateway",
		Scopes: []string{"ods:customer_case:update", "bpmp:user_task:complete"},
		MayAct: &ActorClaim{Sub: "spiffe://prod-vn/ns/bpmp/sa/task-orchestrator"},
		Tctx: TransactionContext{
			TenantID:          "00000000-0000-4000-8000-000000000001",
			AuthzEpoch:        48219,
			OrgUnitIDs:        []string{"ou_fin_hn"},
			ActiveTaskID:      "tk-402",
			ProcessInstanceID: "pi-88102",
			Zookie:            "zk_0001",
		},
		Rctx: RequestContext{ReqIP: "203.113.142.18", AuthAMR: []string{"pwd", "webauthn"}, Channel: "portal-bff"},
		Now:  now,
	})
	if err != nil {
		t.Fatalf("Issue failed: %v", err)
	}

	claims, err := verifier.Verify(raw, now.Add(time.Minute))
	if err != nil {
		t.Fatalf("Verify failed: %v", err)
	}
	if claims.Txn != "txn_0193a92b" || claims.Tctx.ActiveTaskID != "tk-402" || claims.Tctx.Zookie != "zk_0001" {
		t.Fatalf("unexpected verified claims: %+v", claims)
	}

	// 1. Progressive downscoping succeeds for authorized may_act workload
	downscoped, err := signer.ReplaceAndDownscope(
		verifier, raw, "spiffe://prod-vn/ns/bpmp/sa/task-orchestrator",
		[]string{"ods:customer_case:update"}, now.Add(10*time.Second),
	)
	if err != nil {
		t.Fatalf("ReplaceAndDownscope failed: %v", err)
	}
	dsClaims, err := verifier.Verify(downscoped, now.Add(20*time.Second))
	if err != nil {
		t.Fatalf("Verify downscoped failed: %v", err)
	}
	if dsClaims.OuterActor() != "spiffe://prod-vn/ns/bpmp/sa/task-orchestrator" || dsClaims.Scope != "ods:customer_case:update" || dsClaims.Txn != claims.Txn {
		t.Fatalf("unexpected downscoped claims: %+v", dsClaims)
	}

	// 2. Scope escalation MUST be rejected
	if _, err := signer.ReplaceAndDownscope(
		verifier, raw, "spiffe://prod-vn/ns/bpmp/sa/task-orchestrator",
		[]string{"platform:tenant:manage"}, now.Add(10*time.Second),
	); !errors.Is(err, ErrScopeEscalation) {
		t.Fatalf("expected ErrScopeEscalation, got %v", err)
	}

	// 3. Unauthorized acting workload violating may_act MUST be rejected
	if _, err := signer.ReplaceAndDownscope(
		verifier, raw, "spiffe://prod-vn/ns/evil/sa/rogue",
		[]string{"ods:customer_case:update"}, now.Add(10*time.Second),
	); !errors.Is(err, ErrDelegationNotAllowed) {
		t.Fatalf("expected ErrDelegationNotAllowed, got %v", err)
	}

	// 4. Expired token MUST fail verification
	if _, err := verifier.Verify(raw, now.Add(4*time.Minute)); !errors.Is(err, ErrInvalidTxnToken) {
		t.Fatalf("expected ErrInvalidTxnToken on expiry, got %v", err)
	}
}
