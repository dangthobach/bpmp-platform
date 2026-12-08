package gateway

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/api-gateway/internal/core/ports"
	platformauthz "github.com/dangthobach/bpmp-platform/go/platform/authz"
)

const (
	dynamicManifestVersion = "2026.12.1"
	dynamicManifestTTLSecs = 300
)

// TenantEntitlements represents server-side plan entitlements & feature flags for a tenant.
type TenantEntitlements struct {
	AuthzEpoch    uint64
	DisabledCaps  map[string]string // capability_id -> reason ("PLAN_NOT_ENTITLED" | "FEATURE_FLAG_OFF")
	UIHints       map[string]map[string]any
}

// TenantEntitlementProvider resolves plan entitlements, feature flags, and tenant authz_epoch.
type TenantEntitlementProvider interface {
	ResolveEntitlements(ctx context.Context, tenantID, actorID string) (TenantEntitlements, error)
}

// TenantMembershipSummary describes an ACTIVE tenant membership verified server-side.
type TenantMembershipSummary struct {
	TenantID   string `json:"tenant_id"`
	TenantCode string `json:"tenant_code,omitempty"`
	TenantName string `json:"tenant_name,omitempty"`
	IsCurrent  bool   `json:"is_current,omitempty"`
}

// TenantMembershipProvider lists active tenant memberships for an authenticated actor.
type TenantMembershipProvider interface {
	ListActiveMemberships(ctx context.Context, actorID string) ([]TenantMembershipSummary, error)
}

func WithTenantEntitlementProvider(provider TenantEntitlementProvider) HandlerOption {
	return func(h *Handler) error {
		h.entitlementProvider = provider
		return nil
	}
}

func WithTenantMembershipProvider(provider TenantMembershipProvider) HandlerOption {
	return func(h *Handler) error {
		h.membershipProvider = provider
		return nil
	}
}

type manifestCapabilityRule struct {
	ID                  string
	MatchAll            bool
	RequiredPermissions []string
}

type manifestRemoteSpec struct {
	RemoteName           string
	EntryURL             string
	RoutePrefix          string
	ExposedModule        string
	RequiredCapabilities []string
}

var canonicalCapabilityRules = []manifestCapabilityRule{
	{ID: "cap:ods-shell:nav:view", MatchAll: false, RequiredPermissions: []string{
		"bpmp:user_task:read", "ods:customer_case:read", "bpmp:process_def:list",
		"bpmp:process_instance:list", "ods:document:read", "ods:master_data:read",
		"ods:notification_template:read", "ods:integration_endpoint:read",
	}},
	{ID: "cap:task-mfe:inbox:view", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:read"}},
	{ID: "cap:task-mfe:task:claim", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:claim"}},
	{ID: "cap:task-mfe:task:unclaim", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:unclaim"}},
	{ID: "cap:task-mfe:task:complete", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:complete"}},
	{ID: "cap:task-mfe:task:delegate", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:delegate"}},
	{ID: "cap:task-mfe:task:assign", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:assign"}},
	{ID: "cap:task-mfe:task:bulk", MatchAll: true, RequiredPermissions: []string{"bpmp:user_task:update"}},
	{ID: "cap:case-mfe:cases:view", MatchAll: false, RequiredPermissions: []string{"ods:customer_case:list", "ods:customer_case:read"}},
	{ID: "cap:case-mfe:cases:create", MatchAll: true, RequiredPermissions: []string{"ods:customer_case:create"}},
	{ID: "cap:case-mfe:cases:update", MatchAll: true, RequiredPermissions: []string{"ods:customer_case:update"}},
	{ID: "cap:case-mfe:cases_pii:reveal", MatchAll: true, RequiredPermissions: []string{"ods:customer_case:reveal_pii"}},
	{ID: "cap:studio-mfe:authoring:view", MatchAll: true, RequiredPermissions: []string{"bpmp:process_def:list"}},
	{ID: "cap:studio-mfe:authoring:edit", MatchAll: true, RequiredPermissions: []string{"bpmp:process_def:create", "bpmp:process_def:update"}},
	{ID: "cap:studio-mfe:authoring:deploy", MatchAll: true, RequiredPermissions: []string{"bpmp:process_def:deploy"}},
	{ID: "cap:studio-mfe:access:view", MatchAll: true, RequiredPermissions: []string{"iam:policy_catalog:read"}},
	{ID: "cap:studio-mfe:access:manage", MatchAll: true, RequiredPermissions: []string{"iam:policy_catalog:update", "iam:role:manage"}},
	{ID: "cap:studio-mfe:configuration:view", MatchAll: true, RequiredPermissions: []string{"platform:configuration:read"}},
	{ID: "cap:studio-mfe:configuration:manage", MatchAll: true, RequiredPermissions: []string{"platform:configuration:manage"}},
	{ID: "cap:admin-mfe:mdm:view", MatchAll: false, RequiredPermissions: []string{"ods:master_data:list", "ods:master_data:read"}},
	{ID: "cap:admin-mfe:mdm:edit", MatchAll: true, RequiredPermissions: []string{"ods:master_data:update"}},
	{ID: "cap:admin-mfe:mdm:approve", MatchAll: true, RequiredPermissions: []string{"ods:master_data:approve"}},
	{ID: "cap:admin-mfe:tenants:view", MatchAll: true, RequiredPermissions: []string{"platform:tenant:read"}},
	{ID: "cap:admin-mfe:tenants:manage", MatchAll: true, RequiredPermissions: []string{"platform:tenant:manage"}},
	{ID: "cap:admin-mfe:org:view", MatchAll: true, RequiredPermissions: []string{"iam:org_unit:read"}},
	{ID: "cap:admin-mfe:org:manage", MatchAll: true, RequiredPermissions: []string{"iam:org_unit:manage"}},
	{ID: "cap:admin-mfe:audit:view", MatchAll: true, RequiredPermissions: []string{"platform:audit_log:audit_read"}},
	{ID: "cap:document-mfe:documents:view", MatchAll: false, RequiredPermissions: []string{"ods:document:list", "ods:document:read"}},
	{ID: "cap:document-mfe:documents:upload", MatchAll: true, RequiredPermissions: []string{"ods:document:create"}},
	{ID: "cap:document-mfe:documents:download", MatchAll: true, RequiredPermissions: []string{"ods:document:export"}},
	{ID: "cap:integration-mfe:endpoints:view", MatchAll: true, RequiredPermissions: []string{"ods:integration_endpoint:read"}},
	{ID: "cap:integration-mfe:endpoints:manage", MatchAll: true, RequiredPermissions: []string{"ods:integration_endpoint:update"}},
	{ID: "cap:monitoring-mfe:instances:view", MatchAll: true, RequiredPermissions: []string{"bpmp:process_instance:list"}},
	{ID: "cap:monitoring-mfe:instances:export", MatchAll: true, RequiredPermissions: []string{"bpmp:process_instance:export"}},
	{ID: "cap:notification-mfe:templates:view", MatchAll: true, RequiredPermissions: []string{"ods:notification_template:read"}},
	{ID: "cap:notification-mfe:templates:manage", MatchAll: true, RequiredPermissions: []string{"ods:notification_template:update"}},
	{ID: "cap:notification-mfe:operations:send", MatchAll: true, RequiredPermissions: []string{"ods:notification_message:submit"}},
}

var canonicalRemoteSpecs = []manifestRemoteSpec{
	{RemoteName: "task-mfe", RoutePrefix: "/tasks", ExposedModule: "./route", RequiredCapabilities: []string{"cap:task-mfe:inbox:view"}},
	{RemoteName: "case-mfe", RoutePrefix: "/cases", ExposedModule: "./route", RequiredCapabilities: []string{"cap:case-mfe:cases:view"}},
	{RemoteName: "studio-mfe", RoutePrefix: "/studio", ExposedModule: "./route", RequiredCapabilities: []string{"cap:studio-mfe:authoring:view"}},
	{RemoteName: "admin-mfe", RoutePrefix: "/admin", ExposedModule: "./route", RequiredCapabilities: []string{"cap:admin-mfe:mdm:view"}},
	{RemoteName: "document-mfe", RoutePrefix: "/documents", ExposedModule: "./route", RequiredCapabilities: []string{"cap:document-mfe:documents:view"}},
	{RemoteName: "integration-mfe", RoutePrefix: "/integrations", ExposedModule: "./route", RequiredCapabilities: []string{"cap:integration-mfe:endpoints:view"}},
	{RemoteName: "monitoring-mfe", RoutePrefix: "/monitoring", ExposedModule: "./route", RequiredCapabilities: []string{"cap:monitoring-mfe:instances:view"}},
	{RemoteName: "notification-mfe", RoutePrefix: "/notifications", ExposedModule: "./route", RequiredCapabilities: []string{"cap:notification-mfe:templates:view"}},
}

type DynamicCapabilityDecision struct {
	Granted bool           `json:"granted"`
	Reason  string         `json:"reason,omitempty"`
	UIHints map[string]any `json:"ui_hints,omitempty"`
}

type DynamicManifestRemote struct {
	RemoteName           string   `json:"remote_name"`
	EntryURL             string   `json:"entry_url,omitempty"`
	RoutePrefix          string   `json:"route_prefix"`
	ExposedModule        string   `json:"exposed_module"`
	RequiredCapabilities []string `json:"required_capabilities"`
}

type DynamicManifestPrincipal struct {
	Sub          string   `json:"sub"`
	Username     string   `json:"username,omitempty"`
	OrgUnitIDs   []string `json:"org_unit_ids"`
	Impersonator *string  `json:"impersonator"`
}

type DynamicCapabilityManifest struct {
	ManifestVersion string                               `json:"manifest_version"`
	TenantID        string                               `json:"tenant_id"`
	TenantCode      string                               `json:"tenant_code,omitempty"`
	TenantName      string                               `json:"tenant_name,omitempty"`
	AuthzEpoch      uint64                               `json:"authz_epoch"`
	TTLSeconds      int                                  `json:"ttl_seconds"`
	Principal       DynamicManifestPrincipal             `json:"principal"`
	Remotes         []DynamicManifestRemote              `json:"remotes"`
	Capabilities    map[string]DynamicCapabilityDecision `json:"capabilities"`
}

func (h *Handler) loadValidBrowserSession(w http.ResponseWriter, r *http.Request) (string, ports.BrowserSession, bool) {
	tokens := h.browserSessionTokens(r)
	if len(tokens) != 1 || tokens[0] == "" || len(tokens[0]) > h.sessionConfig.MaxTokenBytes {
		if len(tokens) == 1 {
			clearSessionCookies(w, h.sessionConfig.CookieName)
		}
		writeError(w, errUnauthorized)
		return "", ports.BrowserSession{}, false
	}
	session, err := h.sessionStore.Get(r.Context(), tokens[0])
	if errors.Is(err, ports.ErrBrowserSessionNotFound) {
		clearSessionCookies(w, h.sessionConfig.CookieName)
		writeError(w, errUnauthorized)
		return "", ports.BrowserSession{}, false
	}
	if err != nil {
		writeError(w, errUpstream)
		return "", ports.BrowserSession{}, false
	}
	if !validID(session.TenantID) || !validID(session.ActorID) ||
		len(session.CSRFTokenSHA256) != sha256.Size || !session.ExpiresAt.After(h.now().UTC()) {
		clearSessionCookies(w, h.sessionConfig.CookieName)
		writeError(w, errUnauthorized)
		return "", ports.BrowserSession{}, false
	}
	return tokens[0], session, true
}

func (h *Handler) compileDynamicManifest(ctx context.Context, session ports.BrowserSession) (DynamicCapabilityManifest, error) {
	if h.authorizationProxy == nil || h.workload == nil || h.workload.id == "" {
		return DynamicCapabilityManifest{}, errUpstream
	}
	policy, err := h.policyProvider.Policy(session.TenantID)
	if err != nil {
		return DynamicCapabilityManifest{}, errUpstream
	}
	signedCtx, err := h.authorizationProxy.issueActorContext(
		ctx, h.workload, session.TenantID, session.ActorID,
		h.workload.id, "manifest-compile", policy, h.now().UTC(),
	)
	if err != nil {
		return DynamicCapabilityManifest{}, errUpstream
	}
	entitlements := TenantEntitlements{AuthzEpoch: 1}
	if h.entitlementProvider != nil {
		resolved, entErr := h.entitlementProvider.ResolveEntitlements(ctx, session.TenantID, session.ActorID)
		if entErr != nil {
			return DynamicCapabilityManifest{}, errUpstream
		}
		entitlements = resolved
		if entitlements.AuthzEpoch == 0 {
			entitlements.AuthzEpoch = 1
		}
	}

	// Effective Capabilities = Plan Entitlements ∩ Feature Flags ∩ Resolved UI Capabilities(Effective Perms)
	decisions := make(map[string]DynamicCapabilityDecision, len(canonicalCapabilityRules))
	for _, rule := range canonicalCapabilityRules {
		if reason, blocked := entitlements.DisabledCaps[rule.ID]; blocked {
			decisions[rule.ID] = DynamicCapabilityDecision{Granted: false, Reason: reason}
			continue
		}
		satisfied := rule.MatchAll
		for _, perm := range rule.RequiredPermissions {
			hasPerm := platformauthz.HasCanonicalPermission(signedCtx.capabilities, perm, nil)
			if rule.MatchAll && !hasPerm {
				satisfied = false
				break
			}
			if !rule.MatchAll && hasPerm {
				satisfied = true
				break
			}
		}
		if !satisfied {
			decisions[rule.ID] = DynamicCapabilityDecision{Granted: false, Reason: "MISSING_PERMISSION"}
			continue
		}
		dec := DynamicCapabilityDecision{Granted: true}
		if hints, ok := entitlements.UIHints[rule.ID]; ok && len(hints) > 0 {
			dec.UIHints = hints
		}
		decisions[rule.ID] = dec
	}

	remotes := make([]DynamicManifestRemote, 0, len(canonicalRemoteSpecs))
	for _, spec := range canonicalRemoteSpecs {
		allowed := true
		for _, capID := range spec.RequiredCapabilities {
			if !decisions[capID].Granted {
				allowed = false
				break
			}
		}
		if allowed {
			remotes = append(remotes, DynamicManifestRemote{
				RemoteName:           spec.RemoteName,
				EntryURL:             spec.EntryURL,
				RoutePrefix:          spec.RoutePrefix,
				ExposedModule:        spec.ExposedModule,
				RequiredCapabilities: spec.RequiredCapabilities,
			})
		}
	}

	return DynamicCapabilityManifest{
		ManifestVersion: dynamicManifestVersion,
		TenantID:        session.TenantID,
		TenantCode:      session.TenantCode,
		TenantName:      session.TenantName,
		AuthzEpoch:      entitlements.AuthzEpoch,
		TTLSeconds:      dynamicManifestTTLSecs,
		Principal: DynamicManifestPrincipal{
			Sub:          session.ActorID,
			Username:     session.ActorUsername,
			OrgUnitIDs:   []string{},
			Impersonator: nil,
		},
		Remotes:      remotes,
		Capabilities: decisions,
	}, nil
}

// getDynamicCapabilityManifest serves GET /bff/session/manifest (Authorization.md §3.1 & §5.2).
func (h *Handler) getDynamicCapabilityManifest(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	w.Header().Set("Cache-Control", "no-store")
	_, session, ok := h.loadValidBrowserSession(w, r)
	if !ok {
		return
	}
	manifest, err := h.compileDynamicManifest(r.Context(), session)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, manifest)
}

// listSessionTenants serves GET /bff/session/tenants (Workflow 2: server-side tenant membership list).
func (h *Handler) listSessionTenants(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	w.Header().Set("Cache-Control", "no-store")
	_, session, ok := h.loadValidBrowserSession(w, r)
	if !ok {
		return
	}
	memberships, err := h.resolveActorTenants(r.Context(), session)
	if err != nil {
		writeError(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"active_tenant_id": session.TenantID,
		"tenants":          memberships,
	})
}

func (h *Handler) resolveActorTenants(ctx context.Context, session ports.BrowserSession) ([]TenantMembershipSummary, error) {
	if h.membershipProvider != nil {
		list, err := h.membershipProvider.ListActiveMemberships(ctx, session.ActorID)
		if err != nil {
			return nil, errUpstream
		}
		out := make([]TenantMembershipSummary, len(list))
		for i, item := range list {
			item.IsCurrent = item.TenantID == session.TenantID
			out[i] = item
		}
		return out, nil
	}
	return []TenantMembershipSummary{{
		TenantID:   session.TenantID,
		TenantCode: session.TenantCode,
		TenantName: session.TenantName,
		IsCurrent:  true,
	}}, nil
}

// switchSessionTenant serves POST /bff/session/switch-tenant (Workflow 2: Explicit Tenant Switch).
// Verifies server-side ACTIVE membership, rotates HttpOnly session + CSRF cookies, and returns fresh manifest.
func (h *Handler) switchSessionTenant(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	w.Header().Set("Cache-Control", "no-store")
	oldToken, session, ok := h.loadValidBrowserSession(w, r)
	if !ok {
		return
	}
	if !h.validCSRFToken(r, session.CSRFTokenSHA256) {
		writeError(w, errForbidden)
		return
	}
	var body struct {
		TenantID string `json:"tenant_id"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 4096)).Decode(&body); err != nil {
		writeError(w, errInvalid)
		return
	}
	targetTenantID := strings.TrimSpace(body.TenantID)
	if !validID(targetTenantID) {
		writeError(w, errInvalid)
		return
	}

	memberships, err := h.resolveActorTenants(r.Context(), session)
	if err != nil {
		writeError(w, err)
		return
	}
	var matched *TenantMembershipSummary
	for i := range memberships {
		if memberships[i].TenantID == targetTenantID {
			matched = &memberships[i]
			break
		}
	}
	if matched == nil {
		writeError(w, errForbidden)
		return
	}

	newSessionToken, err := randomOIDCToken(32)
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	newCSRFToken, err := randomOIDCToken(32)
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	newCSRFHash := sha256.Sum256([]byte(newCSRFToken))
	newSession := ports.BrowserSession{
		TenantID:        matched.TenantID,
		TenantCode:      matched.TenantCode,
		TenantName:      matched.TenantName,
		ActorID:         session.ActorID,
		ActorUsername:   session.ActorUsername,
		CSRFTokenSHA256: newCSRFHash[:],
		ExpiresAt:       session.ExpiresAt,
	}
	if err = h.sessionStore.Create(r.Context(), newSessionToken, newSession); err != nil {
		writeError(w, errUpstream)
		return
	}
	_ = h.sessionStore.Delete(r.Context(), oldToken)

	manifest, err := h.compileDynamicManifest(r.Context(), newSession)
	if err != nil {
		_ = h.sessionStore.Delete(r.Context(), newSessionToken)
		writeError(w, err)
		return
	}

	maxAge := int(time.Until(newSession.ExpiresAt).Seconds())
	if maxAge < 1 {
		maxAge = 60
	}
	http.SetCookie(w, &http.Cookie{
		Name: h.sessionConfig.CookieName, Value: newSessionToken, Path: "/",
		Expires: newSession.ExpiresAt, MaxAge: maxAge,
		HttpOnly: true, Secure: true, SameSite: http.SameSiteLaxMode,
	})
	http.SetCookie(w, &http.Cookie{
		Name: csrfCookieName, Value: newCSRFToken, Path: "/",
		Expires: newSession.ExpiresAt, MaxAge: maxAge,
		HttpOnly: false, Secure: true, SameSite: http.SameSiteStrictMode,
	})
	writeJSON(w, http.StatusOK, manifest)
}
