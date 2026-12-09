package authz

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"sync/atomic"
	"time"
)

const (
	// KafkaHeaderTctx is the signed Kafka header carrying tenant/actor authorization context (Finding 3e).
	KafkaHeaderTctx = "x-bpmp-tctx"
)

var (
	ErrStalePDPEpoch  = errors.New("authz: local PDP epoch lags behind token authz_epoch after bounded wait (fail-closed)")
	ErrInvalidTctx    = errors.New("authz: invalid or tampered Kafka tctx header")
	ErrExpiredTctx    = errors.New("authz: Kafka tctx header has expired")
	ErrMissingSigning = errors.New("authz: Kafka tctx signing key is required")
)

// ─── Finding 3d: Bounded-wait PDP authz_epoch consistency guard ──────────────

// EpochProvider returns the local Edge PDP / OPAL bundle epoch currently loaded for tenantID.
type EpochProvider func(ctx context.Context, tenantID string) (uint64, error)

// EpochSyncGuard enforces causal freshness between a token's authz_epoch and the local PDP snapshot.
// If localEpoch < requiredEpoch, it waits up to MaxWait before failing closed with ErrStalePDPEpoch.
type EpochSyncGuard struct {
	LocalEpoch   EpochProvider
	MaxWait      time.Duration
	PollInterval time.Duration
}

func (g *EpochSyncGuard) EnsureFresh(ctx context.Context, tenantID string, requiredEpoch uint64) error {
	if requiredEpoch == 0 {
		return nil
	}
	if g == nil || g.LocalEpoch == nil {
		return ErrStalePDPEpoch
	}
	maxWait := g.MaxWait
	if maxWait <= 0 {
		maxWait = 75 * time.Millisecond
	}
	poll := g.PollInterval
	if poll <= 0 {
		poll = 5 * time.Millisecond
	}

	local, err := g.LocalEpoch(ctx, tenantID)
	if err == nil && local >= requiredEpoch {
		return nil
	}

	deadline := time.NewTimer(maxWait)
	defer deadline.Stop()
	ticker := time.NewTicker(poll)
	defer ticker.Stop()

	for {
		select {
		case <-ctx.Done():
			return fmt.Errorf("%w: %v", ErrStalePDPEpoch, ctx.Err())
		case <-deadline.C:
			return ErrStalePDPEpoch
		case <-ticker.C:
			local, err = g.LocalEpoch(ctx, tenantID)
			if err == nil && local >= requiredEpoch {
				return nil
			}
		}
	}
}

// ─── Finding 6: Shadow Mode side-by-side policy evaluator ────────────────────

// PolicyEvalRequest is the canonical input evaluated by both primary and shadow policies.
type PolicyEvalRequest struct {
	TenantID    string
	ActorID     string
	Action      string
	ResourceURN string
	AuthzEpoch  uint64
}

// PolicyEvaluator evaluates a policy decision for a request.
type PolicyEvaluator interface {
	Evaluate(ctx context.Context, req PolicyEvalRequest) (DecisionResult, error)
}

// ShadowDivergence captures a disagreement between enforced Primary and candidate Shadow policy.
type ShadowDivergence struct {
	Request        PolicyEvalRequest
	Primary        DecisionResult
	Shadow         DecisionResult
	ShadowError    error
	PrimaryLatency time.Duration
	ShadowLatency  time.Duration
}

// ShadowEvaluator runs Primary (enforced) and Shadow (candidate) policies side-by-side.
// Primary's outcome is ALWAYS returned untouched; divergences are recorded via counters and OnDivergence.
type ShadowEvaluator struct {
	Primary      PolicyEvaluator
	Shadow       PolicyEvaluator
	OnDivergence func(ShadowDivergence)

	totalEvaluations atomic.Uint64
	divergences      atomic.Uint64
	shadowDenies     atomic.Uint64 // Primary ALLOW -> Shadow DENY
	shadowAllows     atomic.Uint64 // Primary DENY  -> Shadow ALLOW
}

func (s *ShadowEvaluator) Evaluate(ctx context.Context, req PolicyEvalRequest) (DecisionResult, error) {
	if s == nil || s.Primary == nil {
		return DecisionResult{Allowed: false, Reason: "implicit_deny:missing_primary"}, errors.New("authz: primary evaluator is nil")
	}
	s.totalEvaluations.Add(1)

	pStart := time.Now()
	primaryRes, primaryErr := s.Primary.Evaluate(ctx, req)
	pDur := time.Since(pStart)

	if s.Shadow != nil {
		sStart := time.Now()
		shadowRes, shadowErr := s.Shadow.Evaluate(ctx, req)
		sDur := time.Since(sStart)

		if shadowErr != nil || shadowRes.Allowed != primaryRes.Allowed {
			s.divergences.Add(1)
			if primaryRes.Allowed && !shadowRes.Allowed {
				s.shadowDenies.Add(1)
			} else if !primaryRes.Allowed && shadowRes.Allowed {
				s.shadowAllows.Add(1)
			}
			if s.OnDivergence != nil {
				s.OnDivergence(ShadowDivergence{
					Request:        req,
					Primary:        primaryRes,
					Shadow:         shadowRes,
					ShadowError:    shadowErr,
					PrimaryLatency: pDur,
					ShadowLatency:  sDur,
				})
			}
		}
	}
	return primaryRes, primaryErr
}

// Stats returns atomic shadow evaluation counters for Prometheus/logging dashboards.
func (s *ShadowEvaluator) Stats() (total, divergences, shadowDenies, shadowAllows uint64) {
	return s.totalEvaluations.Load(), s.divergences.Load(), s.shadowDenies.Load(), s.shadowAllows.Load()
}

// ─── Finding 3e: Signed Kafka async transaction context header (tctx) ────────

// KafkaTxnContext is propagated in Kafka header `x-bpmp-tctx` signed by the producer.
// Consumers verify the signature, bind PostgreSQL RLS to TenantID, and re-evaluate
// authorization when ReEvaluate is true for sensitive operations.
type KafkaTxnContext struct {
	TenantID      string `json:"tid"`
	ActorID       string `json:"sub"`
	TxnID         string `json:"txn"`
	AuthzEpoch    uint64 `json:"ep"`
	Action        string `json:"act,omitempty"`
	ResourceURN   string `json:"res,omitempty"`
	ReEvaluate    bool   `json:"reeval"`
	IssuedAtUnix  int64  `json:"iat"`
	ExpiresAtUnix int64  `json:"exp"`
}

func SignKafkaTxnContext(secret []byte, tctx KafkaTxnContext) (string, error) {
	if len(secret) == 0 {
		return "", ErrMissingSigning
	}
	if strings.TrimSpace(tctx.TenantID) == "" || strings.TrimSpace(tctx.ActorID) == "" || strings.TrimSpace(tctx.TxnID) == "" {
		return "", ErrInvalidTctx
	}
	raw, err := json.Marshal(tctx)
	if err != nil {
		return "", err
	}
	payloadB64 := base64.RawURLEncoding.EncodeToString(raw)
	mac := hmac.New(sha256.New, secret)
	mac.Write([]byte(payloadB64))
	sigB64 := base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
	return payloadB64 + "." + sigB64, nil
}

func VerifyKafkaTxnContext(secret []byte, headerValue string, now time.Time) (KafkaTxnContext, error) {
	if len(secret) == 0 {
		return KafkaTxnContext{}, ErrMissingSigning
	}
	parts := strings.Split(strings.TrimSpace(headerValue), ".")
	if len(parts) != 2 || parts[0] == "" || parts[1] == "" {
		return KafkaTxnContext{}, ErrInvalidTctx
	}
	providedSig, err := base64.RawURLEncoding.DecodeString(parts[1])
	if err != nil {
		return KafkaTxnContext{}, ErrInvalidTctx
	}
	mac := hmac.New(sha256.New, secret)
	mac.Write([]byte(parts[0]))
	expectedSig := mac.Sum(nil)
	if !hmac.Equal(providedSig, expectedSig) {
		return KafkaTxnContext{}, ErrInvalidTctx
	}
	rawPayload, err := base64.RawURLEncoding.DecodeString(parts[0])
	if err != nil {
		return KafkaTxnContext{}, ErrInvalidTctx
	}
	var tctx KafkaTxnContext
	if err := json.Unmarshal(rawPayload, &tctx); err != nil {
		return KafkaTxnContext{}, ErrInvalidTctx
	}
	if strings.TrimSpace(tctx.TenantID) == "" || strings.TrimSpace(tctx.ActorID) == "" || strings.TrimSpace(tctx.TxnID) == "" {
		return KafkaTxnContext{}, ErrInvalidTctx
	}
	if tctx.ExpiresAtUnix > 0 && now.Unix() > tctx.ExpiresAtUnix {
		return KafkaTxnContext{}, ErrExpiredTctx
	}
	return tctx, nil
}
