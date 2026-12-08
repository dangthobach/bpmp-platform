package txntoken

import (
	"crypto/ed25519"
	"errors"
	"testing"
	"time"
)

func TestBreakGlassSupportDelegationEnforcesMFAAndRFC8693Act(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Date(2026, 12, 9, 14, 0, 0, 0, time.UTC)
	signer, _ := NewEdDSASigner("https://tts.internal", "urn:platform:trust-domain:prod-vn", "k1", priv, 3*time.Minute)
	verifier, _ := NewEdDSAVerifier("https://tts.internal", "urn:platform:trust-domain:prod-vn", map[string]ed25519.PublicKey{"k1": pub}, 5*time.Second)

	base := BreakGlassRequest{
		TxnID:                  "txn-bg-1",
		StaffID:                "staff_sre_01",
		IsPlatformStaff:        true,
		StaffAuthAMR:           []string{"pwd", "webauthn"},
		SupportTicketID:        "INC-2026-8841",
		BusinessReason:         "Investigate stuck invoice approval instance for Tenant Alpha",
		TargetTenantID:         "00000000-0000-4000-8000-000000000001",
		TargetSubject:          "usr_tenant_admin",
		RequiresTenantApproval: true,
		TenantAdminApprovedBy:  "usr_tenant_admin",
		SessionTTL:             30 * time.Minute,
		ReqWL:                  "spiffe://prod-vn/ns/support/sa/breakglass-console",
		Now:                    now,
	}

	// 1. Non-platform-staff rejected
	noStaff := base
	noStaff.IsPlatformStaff = false
	if _, err := signer.IssueBreakGlassDelegation(noStaff); !errors.Is(err, ErrNotPlatformStaff) {
		t.Fatalf("expected ErrNotPlatformStaff, got %v", err)
	}

	// 2. Password-only / SMS MFA rejected (FIDO2/WebAuthn required)
	weakMFA := base
	weakMFA.StaffAuthAMR = []string{"pwd", "sms"}
	if _, err := signer.IssueBreakGlassDelegation(weakMFA); !errors.Is(err, ErrPhishingResistantMFA) {
		t.Fatalf("expected ErrPhishingResistantMFA, got %v", err)
	}

	// 3. Missing tenant admin approval rejected when required
	unapproved := base
	unapproved.TenantAdminApprovedBy = ""
	if _, err := signer.IssueBreakGlassDelegation(unapproved); !errors.Is(err, ErrTenantApprovalRequired) {
		t.Fatalf("expected ErrTenantApprovalRequired, got %v", err)
	}

	// 4. Valid Break-Glass issues RFC 8693 Delegation token preserving both sub and act.sub + ticket
	raw, err := signer.IssueBreakGlassDelegation(base)
	if err != nil {
		t.Fatalf("IssueBreakGlassDelegation failed: %v", err)
	}
	claims, err := verifier.Verify(raw, now.Add(time.Minute))
	if err != nil {
		t.Fatalf("Verify failed: %v", err)
	}
	if claims.Subject != "usr_tenant_admin" ||
		claims.OuterActor() != "staff_sre_01" ||
		claims.Tctx.ImpersonationTicketID != "INC-2026-8841" ||
		claims.Rctx.Channel != "break-glass-support" {
		t.Fatalf("unexpected break-glass delegation claims: %+v", claims)
	}
}
