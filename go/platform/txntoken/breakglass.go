package txntoken

import (
	"errors"
	"fmt"
	"strings"
	"time"
)

const (
	DefaultBreakGlassTTL = 30 * time.Minute
	MaxBreakGlassTTL     = 60 * time.Minute
)

var (
	ErrNotPlatformStaff       = errors.New("breakglass: caller is not verified platform staff")
	ErrPhishingResistantMFA   = errors.New("breakglass: FIDO2/WebAuthn MFA is mandatory for cross-tenant support access")
	ErrBreakGlassTicketNeeded = errors.New("breakglass: support_ticket_id and business reason are required")
	ErrTenantApprovalRequired = errors.New("breakglass: tenant admin approval is required before issuing delegation token")
)

type BreakGlassRequest struct {
	TxnID                  string
	StaffID                string
	IsPlatformStaff        bool
	StaffAuthAMR           []string
	SupportTicketID        string
	BusinessReason         string
	TargetTenantID         string
	TargetSubject          string // target tenant user or virtual support subject
	RequestedScopes        []string
	RequiresTenantApproval bool
	TenantAdminApprovedBy  string
	SessionTTL             time.Duration
	ReqWL                  string
	ReqIP                  string
	AuthzEpoch             uint64
	Now                    time.Time
}

// IssueBreakGlassDelegation mints an auditable RFC 8693 Delegation Txn-Token for JIT
// cross-tenant support access (Authorization.md §5.6):
//   - Requires IsPlatformStaff == true
//   - Requires phishing-resistant MFA ("webauthn" / "fido2" / "hwk")
//   - Requires non-empty support_ticket_id, reason, and tenant approval (when configured)
//   - Sets sub = target_subject, act.sub = platform_staff_id, tctx.impersonation_ticket_id = support_ticket_id
func (s *Signer) IssueBreakGlassDelegation(req BreakGlassRequest) (string, error) {
	if !req.IsPlatformStaff || strings.TrimSpace(req.StaffID) == "" {
		return "", ErrNotPlatformStaff
	}
	if !hasPhishingResistantMFA(req.StaffAuthAMR) {
		return "", ErrPhishingResistantMFA
	}
	if strings.TrimSpace(req.SupportTicketID) == "" || len(strings.TrimSpace(req.BusinessReason)) < 10 {
		return "", ErrBreakGlassTicketNeeded
	}
	if req.RequiresTenantApproval && strings.TrimSpace(req.TenantAdminApprovedBy) == "" {
		return "", ErrTenantApprovalRequired
	}
	ttl := req.SessionTTL
	if ttl <= 0 {
		ttl = DefaultBreakGlassTTL
	}
	if ttl > MaxBreakGlassTTL {
		return "", fmt.Errorf("breakglass: requested TTL %v exceeds max %v", ttl, MaxBreakGlassTTL)
	}
	targetSub := strings.TrimSpace(req.TargetSubject)
	if targetSub == "" {
		targetSub = "support_virtual:" + strings.TrimSpace(req.SupportTicketID)
	}
	scopes := req.RequestedScopes
	if len(scopes) == 0 {
		// Default strictly to least-privilege READ_ONLY audit/support scopes
		scopes = []string{"platform:audit_log:audit_read", "bpmp:process_instance:list"}
	}
	return s.Issue(IssueRequest{
		TxnID:  req.TxnID,
		Sub:    targetSub,
		ReqWL:  req.ReqWL,
		Scopes: scopes,
		Act:    &ActorClaim{Sub: strings.TrimSpace(req.StaffID)},
		Tctx: TransactionContext{
			TenantID:              strings.TrimSpace(req.TargetTenantID),
			AuthzEpoch:            req.AuthzEpoch,
			ImpersonationTicketID: strings.TrimSpace(req.SupportTicketID),
		},
		Rctx: RequestContext{
			ReqIP:   req.ReqIP,
			AuthAMR: req.StaffAuthAMR,
			Channel: "break-glass-support",
		},
		Now: req.Now,
	})
}

func hasPhishingResistantMFA(amr []string) bool {
	for _, method := range amr {
		switch strings.ToLower(strings.TrimSpace(method)) {
		case "webauthn", "fido2", "hwk":
			return true
		}
	}
	return false
}
