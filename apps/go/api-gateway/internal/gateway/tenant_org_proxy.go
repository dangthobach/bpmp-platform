package gateway

import (
	"bytes"
	"context"
	"encoding/base64"
	"errors"
	"io"
	"net/http"
	"net/url"
	"strings"

	"github.com/dangthobach/bpmp-platform/go/platform/requestmeta"
)

func WithOrganizationProxy(client httpDoer, rawURL string) HandlerOption {
	return func(h *Handler) error {
		baseURL, err := url.Parse(rawURL)
		if err != nil || client == nil || (baseURL.Scheme != "https" && baseURL.Scheme != "http") ||
			baseURL.Host == "" || baseURL.User != nil || baseURL.Path != "" || baseURL.RawQuery != "" || baseURL.Fragment != "" {
			return errors.New("Organization Service upstream must be an HTTP or HTTPS origin")
		}
		h.organizationProxy = &httpsOriginProxy{client: client, baseURL: baseURL}
		return nil
	}
}

// proxyTenantAdmin exposes authz-server's /admin/v1/tenants* endpoints via /v1/admin/tenants*.
func (h *Handler) proxyTenantAdmin(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	if h.authorizationProxy == nil {
		writeError(w, errUpstream)
		return
	}
	if !validPrefixedPath(r.URL, "/v1/admin/tenants") {
		writeError(w, errInvalid)
		return
	}
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	requiredCaps := []string{"tenant.read", "platform.tenant.manage", "authz.catalog.read"}
	delegationCap := "tenant.read"
	if r.Method != http.MethodGet {
		requiredCaps = []string{"tenant.manage", "platform.tenant.manage", "authz.catalog.write"}
		delegationCap = "tenant.manage"
	}
	if !hasAnyCapability(scope.capabilities, requiredCaps) {
		writeError(w, errForbidden)
		return
	}

	token, err := h.workload.signAuthzDelegation(
		scope.tenantID, scope.actorID, delegationCap,
		h.authorizationProxy.audience, scope.occurredAt,
	)
	if err != nil {
		writeError(w, errUpstream)
		return
	}

	target := *h.authorizationProxy.baseURL
	internalPath := strings.TrimPrefix(r.URL.Path, "/v1/admin")
	target.Path += "/admin/v1" + internalPath
	target.RawPath = ""
	target.RawQuery = r.URL.Query().Encode()

	maxRequestBytes := scope.runtimePolicy.MaxRequestBodyBytes
	maxResponseBytes := scope.runtimePolicy.MaxUpstreamResponseBytes
	var body []byte
	if r.Body != nil && r.Method != http.MethodGet {
		body, err = io.ReadAll(io.LimitReader(r.Body, maxRequestBytes+1))
		if err != nil || int64(len(body)) > maxRequestBytes {
			writeError(w, errInvalid)
			return
		}
	}
	timeout := scope.runtimePolicy.UpstreamTimeout
	if timeout <= 0 {
		writeError(w, errUpstream)
		return
	}
	ctx, cancel := context.WithTimeout(upstreamContext(r, scope), timeout)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, r.Method, target.String(), bytes.NewReader(body))
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	request.Header.Set("Authorization", "Bearer "+token)
	if accept := r.Header.Get("Accept"); accept != "" {
		request.Header.Set("Accept", accept)
	}
	if idempotencyKey := r.Header.Get("Idempotency-Key"); idempotencyKey != "" {
		request.Header.Set("Idempotency-Key", idempotencyKey)
	}
	if correlationID := r.Header.Get("X-Correlation-ID"); correlationID != "" {
		request.Header.Set("X-Correlation-ID", correlationID)
	}
	if requestID := r.Header.Get("X-Request-ID"); requestID != "" {
		request.Header.Set("X-Request-ID", requestID)
	}
	if r.Method != http.MethodGet && len(body) > 0 {
		request.Header.Set("Content-Type", "application/json")
	}
	requestmeta.InjectHTTP(ctx, request.Header)

	response, err := h.authorizationProxy.client.Do(request)
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	defer response.Body.Close()
	responseBody, err := io.ReadAll(io.LimitReader(response.Body, maxResponseBytes+1))
	if err != nil || int64(len(responseBody)) > maxResponseBytes {
		writeError(w, errUpstream)
		return
	}
	if contentType := response.Header.Get("Content-Type"); contentType != "" {
		w.Header().Set("Content-Type", contentType)
	}
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(response.StatusCode)
	_, _ = w.Write(responseBody)
}

// proxyOrganization exposes authz-app's /api/v1/organizations* and /api/v1/branch-scopes* endpoints.
func (h *Handler) proxyOrganization(w http.ResponseWriter, r *http.Request) {
	setCorrelationHeader(w, r)
	if h.organizationProxy == nil {
		writeError(w, errUpstream)
		return
	}
	if !validPrefixedPath(r.URL, "/v1/organizations") && !validPrefixedPath(r.URL, "/v1/branch-scopes") {
		writeError(w, errInvalid)
		return
	}
	scope, err := h.authenticateQuery(r)
	if err != nil {
		writeError(w, err)
		return
	}
	requiredCaps := []string{"organization.read", "authz.catalog.read", "identity.user.read"}
	delegationCap := "organization.read"
	if r.Method != http.MethodGet {
		requiredCaps = []string{"organization.manage", "identity.profile.manage", "authz.catalog.write"}
		delegationCap = "organization.manage"
	}
	if !hasAnyCapability(scope.capabilities, requiredCaps) {
		writeError(w, errForbidden)
		return
	}

	target := *h.organizationProxy.baseURL
	target.Path = "/api" + r.URL.Path
	target.RawPath = ""
	target.RawQuery = r.URL.Query().Encode()

	maxRequestBytes := scope.runtimePolicy.MaxRequestBodyBytes
	maxResponseBytes := scope.runtimePolicy.MaxUpstreamResponseBytes
	var body []byte
	if r.Body != nil && r.Method != http.MethodGet {
		body, err = io.ReadAll(io.LimitReader(r.Body, maxRequestBytes+1))
		if err != nil || int64(len(body)) > maxRequestBytes {
			writeError(w, errInvalid)
			return
		}
	}
	timeout := scope.runtimePolicy.UpstreamTimeout
	if timeout <= 0 {
		writeError(w, errUpstream)
		return
	}
	ctx, cancel := context.WithTimeout(upstreamContext(r, scope), timeout)
	defer cancel()
	request, err := http.NewRequestWithContext(ctx, r.Method, target.String(), bytes.NewReader(body))
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	if authHeader := strings.TrimSpace(r.Header.Get("Authorization")); authHeader != "" {
		request.Header.Set("Authorization", authHeader)
	} else if h.authorizationProxy != nil {
		token, signErr := h.workload.signAuthzDelegation(
			scope.tenantID, scope.actorID, delegationCap,
			h.authorizationProxy.audience, scope.occurredAt,
		)
		if signErr != nil {
			writeError(w, errUpstream)
			return
		}
		request.Header.Set("Authorization", "Bearer "+token)
	}
	request.Header.Set("X-Tenant-Id", scope.tenantID)
	request.Header.Set("X-BPMP-Tenant-ID", scope.tenantID)
	request.Header.Set("X-BPMP-Actor-ID", scope.actorID)
	if len(scope.signedActorProof) > 0 {
		request.Header.Set("X-BPMP-Signed-Actor-Context", base64.StdEncoding.EncodeToString(scope.signedActorProof))
	}
	if err := h.attachTxnTokenHeaders(r, request.Header, scope); err != nil {
		writeError(w, errUpstream)
		return
	}
	if accept := r.Header.Get("Accept"); accept != "" {
		request.Header.Set("Accept", accept)
	}
	if idempotencyKey := r.Header.Get("Idempotency-Key"); idempotencyKey != "" {
		request.Header.Set("Idempotency-Key", idempotencyKey)
	}
	if correlationID := r.Header.Get("X-Correlation-ID"); correlationID != "" {
		request.Header.Set("X-Correlation-ID", correlationID)
	}
	if requestID := r.Header.Get("X-Request-ID"); requestID != "" {
		request.Header.Set("X-Request-ID", requestID)
	}
	if r.Method != http.MethodGet && len(body) > 0 {
		request.Header.Set("Content-Type", "application/json")
	}
	requestmeta.InjectHTTP(ctx, request.Header)

	response, err := h.organizationProxy.client.Do(request)
	if err != nil {
		writeError(w, errUpstream)
		return
	}
	defer response.Body.Close()
	responseBody, err := io.ReadAll(io.LimitReader(response.Body, maxResponseBytes+1))
	if err != nil || int64(len(responseBody)) > maxResponseBytes {
		writeError(w, errUpstream)
		return
	}
	if contentType := response.Header.Get("Content-Type"); contentType != "" {
		w.Header().Set("Content-Type", contentType)
	}
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(response.StatusCode)
	_, _ = w.Write(responseBody)
}
