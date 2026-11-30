package decision

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"sync"
	"time"
)

var ErrNotFound = errors.New("decision model or published release not found")

type PublishedDecision struct {
	TenantID     string
	ModelKey     string
	VersionNum   int64
	ContentHash  string
	Compiled     *CompiledDecision
	ReleaseSeq   int64
	PublishedBy  string
	PublishedAt  time.Time
}

// DecisionEvidence is the immutable, replay-safe payload passed back to callers / BPMP Engine (ADR-001).
type DecisionEvidence struct {
	ModelKey        string         `json:"modelKey"`
	VersionNum      int64          `json:"versionNum"`
	ContentHash     string         `json:"contentHash"`
	InputDigest     string         `json:"inputDigest"`
	Output          map[string]any `json:"output"`
	MatchedRuleIDs  []string       `json:"matchedRuleIds,omitempty"`
	ExecutionTimeMs int64          `json:"executionTimeMs"`
	EvaluatedAt     time.Time      `json:"evaluatedAt"`
}

type EvalAudit struct {
	ID              string         `json:"id"`
	TenantID        string         `json:"tenantId"`
	ModelKey        string         `json:"modelKey"`
	VersionNum      int64          `json:"versionNum"`
	ContentHash     string         `json:"contentHash"`
	InputDigest     string         `json:"inputDigest"`
	Output          map[string]any `json:"output"`
	ExecutionTimeMs int64          `json:"executionTimeMs"`
	CorrelationID   string         `json:"correlationId"`
	EvaluatedBy     string         `json:"evaluatedBy"`
	EvaluatedAt     time.Time      `json:"evaluatedAt"`
}

type RuntimeService struct {
	mu          sync.RWMutex
	persistence Persistence
	active      map[string]PublishedDecision           // tenant:modelKey -> active release
	history     map[string]map[int64]PublishedDecision // tenant:modelKey -> versionNum -> compiled
	chains      map[string][]string                    // tenant:chainKey -> []modelKey
	audit       []EvalAudit
}

func (s *RuntimeService) SetPersistence(p Persistence) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.persistence = p
}

func NewRuntimeService() *RuntimeService {
	return &RuntimeService{
		active:  map[string]PublishedDecision{},
		history: map[string]map[int64]PublishedDecision{},
		chains:  map[string][]string{},
	}
}

// Publish compiles and hot-deploys a DMN version atomically into the in-memory runtime cache.
func (s *RuntimeService) Publish(_ context.Context, tenantID, modelKey string, versionNum int64, dmnXML, actorID string) (PublishedDecision, error) {
	compiled, err := CompileDMN(dmnXML)
	if err != nil {
		return PublishedDecision{}, err
	}
	sum := sha256.Sum256([]byte(dmnXML))
	hashHex := hex.EncodeToString(sum[:])

	s.mu.Lock()
	defer s.mu.Unlock()
	key := tenantID + ":" + modelKey
	var nextSeq int64 = 1
	if prev, exists := s.active[key]; exists {
		nextSeq = prev.ReleaseSeq + 1
	}
	pub := PublishedDecision{
		TenantID:    tenantID,
		ModelKey:    modelKey,
		VersionNum:  versionNum,
		ContentHash: hashHex,
		Compiled:    compiled,
		ReleaseSeq:  nextSeq,
		PublishedBy: actorID,
		PublishedAt: time.Now().UTC(),
	}
	s.active[key] = pub
	if s.history[key] == nil {
		s.history[key] = map[int64]PublishedDecision{}
	}
	s.history[key][versionNum] = pub
	return pub, nil
}

// Rollback switches the active pointer to a previously published version with a monotonic releaseSeq.
func (s *RuntimeService) Rollback(_ context.Context, tenantID, modelKey string, targetVersion int64, actorID string) (PublishedDecision, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	key := tenantID + ":" + modelKey
	verMap := s.history[key]
	target, ok := verMap[targetVersion]
	if !ok {
		return PublishedDecision{}, ErrNotFound
	}
	nextSeq := s.active[key].ReleaseSeq + 1
	target.ReleaseSeq = nextSeq
	target.PublishedBy = actorID
	target.PublishedAt = time.Now().UTC()
	s.active[key] = target
	return target, nil
}

func (s *RuntimeService) RegisterChain(tenantID, chainKey string, stepModelKeys []string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.chains[tenantID+":"+chainKey] = append([]string(nil), stepModelKeys...)
}

func (s *RuntimeService) Evaluate(_ context.Context, tenantID, modelKey, actorID, correlationID string, input map[string]any) (DecisionEvidence, error) {
	start := time.Now()
	s.mu.RLock()
	pub, ok := s.active[tenantID+":"+modelKey]
	s.mu.RUnlock()
	if !ok {
		return DecisionEvidence{}, ErrNotFound
	}

	rawIn, _ := json.Marshal(input)
	inSum := sha256.Sum256(rawIn)
	inDigest := hex.EncodeToString(inSum[:])

	out, ruleIDs, err := pub.Compiled.Evaluate(input)
	if err != nil {
		return DecisionEvidence{}, err
	}
	elapsed := time.Since(start).Milliseconds()
	now := time.Now().UTC()

	ev := DecisionEvidence{
		ModelKey:        modelKey,
		VersionNum:      pub.VersionNum,
		ContentHash:     pub.ContentHash,
		InputDigest:     inDigest,
		Output:          out,
		MatchedRuleIDs:  ruleIDs,
		ExecutionTimeMs: elapsed,
		EvaluatedAt:     now,
	}

	auditRec := EvalAudit{
		ID: newUUID(), TenantID: tenantID, ModelKey: modelKey, VersionNum: pub.VersionNum,
		ContentHash: pub.ContentHash, InputDigest: inDigest, Output: out,
		ExecutionTimeMs: elapsed, CorrelationID: correlationID, EvaluatedBy: actorID, EvaluatedAt: now,
	}
	s.mu.Lock()
	s.audit = append(s.audit, auditRec)
	p := s.persistence
	s.mu.Unlock()
	if p != nil {
		_ = p.AppendEvalAudit(context.Background(), auditRec)
	}
	return ev, nil
}

// EvaluateChain executes a sequence of published decisions, merging each step's outputs into
// the next step's input context and returning the full chain of DecisionEvidence.
func (s *RuntimeService) EvaluateChain(ctx context.Context, tenantID, chainKey, actorID, correlationID string, initialInput map[string]any) ([]DecisionEvidence, map[string]any, error) {
	s.mu.RLock()
	steps, ok := s.chains[tenantID+":"+chainKey]
	s.mu.RUnlock()
	if !ok || len(steps) == 0 {
		return nil, nil, ErrNotFound
	}
	working := make(map[string]any, len(initialInput))
	for k, v := range initialInput {
		working[k] = v
	}
	evidences := make([]DecisionEvidence, 0, len(steps))
	for _, modelKey := range steps {
		ev, err := s.Evaluate(ctx, tenantID, modelKey, actorID, correlationID, working)
		if err != nil {
			return nil, nil, err
		}
		evidences = append(evidences, ev)
		for k, v := range ev.Output {
			working[k] = v
		}
	}
	return evidences, working, nil
}

func (s *RuntimeService) ListAudit(tenantID, modelKey string) []EvalAudit {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []EvalAudit
	for _, a := range s.audit {
		if a.TenantID == tenantID && (modelKey == "" || a.ModelKey == modelKey) {
			out = append(out, a)
		}
	}
	return out
}

func newUUID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
