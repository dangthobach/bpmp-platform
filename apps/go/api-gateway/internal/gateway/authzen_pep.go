package gateway

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"

	platformauthz "github.com/dangthobach/bpmp-platform/go/platform/authz"
	"github.com/dangthobach/bpmp-platform/go/platform/authzen"
)

type authzenResponseWriterKey struct{}

// withAuthZENResponseWriter attaches an http.ResponseWriter to ctx so authorizeViaAuthZEN
// can emit X-Authz-Epoch-Stale and X-Authz-Zookie headers directly onto HTTP responses.
func withAuthZENResponseWriter(ctx context.Context, w http.ResponseWriter) context.Context {
	if w == nil {
		return ctx
	}
	return context.WithValue(ctx, authzenResponseWriterKey{}, w)
}

func authzenResponseWriterFromContext(ctx context.Context) http.ResponseWriter {
	if ctx == nil {
		return nil
	}
	w, _ := ctx.Value(authzenResponseWriterKey{}).(http.ResponseWriter)
	return w
}

// WithAuthZENClient configures an OpenID AuthZEN 1.0 PDP client on the gateway Handler.
func WithAuthZENClient(client *authzen.Client) HandlerOption {
	return func(h *Handler) error {
		if client == nil {
			return errors.New("authzen client is required")
		}
		h.authzenClient = client
		return nil
	}
}

type authzenOutcome struct {
	Allowed      bool
	EpochStale   bool
	Zookie       string
	CurrentEpoch uint64
	ReasonCode   string
	Headers      http.Header
}

// ApplyHeaders copies consistency headers (X-Authz-Epoch-Stale, X-Authz-Zookie) onto w.
func (o authzenOutcome) ApplyHeaders(w http.ResponseWriter) {
	if w == nil || len(o.Headers) == 0 {
		return
	}
	for k, vals := range o.Headers {
		for _, v := range vals {
			if strings.TrimSpace(v) != "" {
				w.Header().Set(k, v)
			}
		}
	}
}

// authorizeViaAuthZEN evaluates an authorization decision via the configured OpenID AuthZEN 1.0
// PDP client. It enforces Fail-Closed on transport error or decision == false, and emits
// X-Authz-Epoch-Stale: true and X-Authz-Zookie using go/platform/authz/consistency.go whenever
// epoch drift or a fresher Zookie is reported by the PDP.
func (h *Handler) authorizeViaAuthZEN(
	ctx context.Context,
	scope requestScope,
	resourceType, resourceID, action string,
) (authzenOutcome, error) {
	outcome := authzenOutcome{
		Allowed: false,
		Headers: make(http.Header),
	}
	if h.authzenClient == nil {
		return outcome, errUpstream
	}

	evalCtx := map[string]any{
		"tenant_id":      scope.tenantID,
		"correlation_id": scope.correlationID,
	}
	if scope.zookie != "" {
		evalCtx["zookie"] = scope.zookie
	}
	if scope.authzEpoch > 0 {
		evalCtx["authz_epoch"] = scope.authzEpoch
	}

	req := authzen.EvaluationRequest{
		Subject: authzen.Subject{
			Type: "user",
			ID:   scope.actorID,
			Properties: map[string]any{
				"tenant_id":    scope.tenantID,
				"roles":        append([]string(nil), scope.roles...),
				"capabilities": append([]string(nil), scope.capabilities...),
				"authz_epoch":  scope.authzEpoch,
			},
		},
		Action: authzen.Action{
			Name: action,
		},
		Resource: authzen.Resource{
			Type: resourceType,
			ID:   resourceID,
			Properties: map[string]any{
				"tenant_id": scope.tenantID,
			},
		},
		Context: evalCtx,
	}

	resp, err := h.authzenClient.Evaluate(ctx, req)
	if err != nil {
		return outcome, fmt.Errorf("%w: %v", errUpstream, err)
	}

	if resp.Context != nil {
		if reason, ok := resp.Context["reason_code"].(string); ok {
			outcome.ReasonCode = strings.TrimSpace(reason)
		}
		if rawZookie, ok := resp.Context["zookie"].(string); ok {
			if trimmed := strings.TrimSpace(rawZookie); trimmed != "" {
				if _, parseErr := platformauthz.ParseZookie(trimmed); parseErr == nil {
					outcome.Zookie = trimmed
					outcome.Headers.Set(platformauthz.HeaderZookie, trimmed)
				}
			}
		}
		if currentEpoch, ok := extractUint64Claim(resp.Context, "current_authz_epoch", "authz_epoch"); ok {
			outcome.CurrentEpoch = currentEpoch
			if platformauthz.IsTokenEpochStale(scope.authzEpoch, currentEpoch) {
				outcome.EpochStale = true
				outcome.Headers.Set(platformauthz.HeaderEpochStale, "true")
				if outcome.Zookie == "" {
					outcome.Zookie = platformauthz.MintZookie(currentEpoch)
					outcome.Headers.Set(platformauthz.HeaderZookie, outcome.Zookie)
				}
			}
		}
		if staleFlag, ok := resp.Context["epoch_stale"].(bool); ok && staleFlag {
			outcome.EpochStale = true
			outcome.Headers.Set(platformauthz.HeaderEpochStale, "true")
		}
		if snapshotZookie, ok := resp.Context["snapshot_zookie"].(string); ok && strings.TrimSpace(snapshotZookie) != "" && scope.zookie != "" {
			if !platformauthz.IsSnapshotFresh(strings.TrimSpace(snapshotZookie), scope.zookie) {
				outcome.EpochStale = true
				outcome.Headers.Set(platformauthz.HeaderEpochStale, "true")
				outcome.Headers.Set(platformauthz.HeaderZookie, scope.zookie)
				if w := authzenResponseWriterFromContext(ctx); w != nil {
					outcome.ApplyHeaders(w)
				}
				return outcome, errForbidden
			}
		}
	}

	if w := authzenResponseWriterFromContext(ctx); w != nil {
		outcome.ApplyHeaders(w)
	}

	if !resp.Decision {
		return outcome, errForbidden
	}
	outcome.Allowed = true
	return outcome, nil
}

func extractUint64Claim(m map[string]any, keys ...string) (uint64, bool) {
	for _, key := range keys {
		val, exists := m[key]
		if !exists || val == nil {
			continue
		}
		switch typed := val.(type) {
		case uint64:
			return typed, true
		case int64:
			if typed >= 0 {
				return uint64(typed), true
			}
		case int:
			if typed >= 0 {
				return uint64(typed), true
			}
		case float64:
			if typed >= 0 {
				return uint64(typed), true
			}
		case json.Number:
			if parsed, err := strconv.ParseUint(typed.String(), 10, 64); err == nil {
				return parsed, true
			}
		case string:
			if parsed, err := strconv.ParseUint(strings.TrimSpace(typed), 10, 64); err == nil {
				return parsed, true
			}
		}
	}
	return 0, false
}
