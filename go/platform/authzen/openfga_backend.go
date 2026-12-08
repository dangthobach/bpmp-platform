package authzen

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

// OpenFGABackend implements authzen.Backend backed by an OpenFGA HTTP Check API
// for deep object-sharing graphs (e.g. document-adapter folders/documents, case-service ad-hoc sharing).
type OpenFGABackend struct {
	baseURL       string
	storeID       string
	modelID       string
	relationMap   map[string]string // canonical action -> OpenFGA relation (e.g. "ods:document:read" -> "can_read")
	objectTypeMap map[string]string // AuthZEN resource.type -> OpenFGA object type (e.g. "ods:document" -> "document")
	client        *http.Client
}

type OpenFGAConfig struct {
	BaseURL       string
	StoreID       string
	ModelID       string
	RelationMap   map[string]string
	ObjectTypeMap map[string]string
	HTTPClient    *http.Client
}

func NewOpenFGABackend(cfg OpenFGAConfig) *OpenFGABackend {
	client := cfg.HTTPClient
	if client == nil {
		client = &http.Client{Timeout: 3 * time.Second}
	}
	relMap := cfg.RelationMap
	if relMap == nil {
		relMap = map[string]string{
			"ods:document:read":        "can_read",
			"ods:document:update":      "can_update",
			"ods:document:export":      "can_export",
			"ods:document:delete":      "can_delete",
			"ods:customer_case:read":   "can_read",
			"ods:customer_case:update": "can_update",
		}
	}
	objMap := cfg.ObjectTypeMap
	if objMap == nil {
		objMap = map[string]string{
			"ods:document":      "document",
			"ods:customer_case": "customer_case",
		}
	}
	return &OpenFGABackend{
		baseURL:       strings.TrimRight(cfg.BaseURL, "/"),
		storeID:       strings.TrimSpace(cfg.StoreID),
		modelID:       strings.TrimSpace(cfg.ModelID),
		relationMap:   relMap,
		objectTypeMap: objMap,
		client:        client,
	}
}

func (b *OpenFGABackend) Evaluate(ctx context.Context, req EvaluationRequest) (EvaluationResponse, error) {
	if err := req.Validate(); err != nil {
		return EvaluationResponse{Decision: false}, err
	}
	if b.storeID == "" {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: openfga store_id is empty", ErrPDPUnavailable)
	}
	relation, ok := b.relationMap[req.Action.Name]
	if !ok {
		return EvaluationResponse{
			Decision: false,
			Context:  map[string]any{"reason_code": "REBAC_RELATION_UNMAPPED"},
		}, nil
	}
	objType := b.objectTypeMap[req.Resource.Type]
	if objType == "" {
		objType = req.Resource.Type
	}
	objectID := fmt.Sprintf("%s:%s", objType, req.Resource.ID)
	userRef := fmt.Sprintf("%s:%s", req.Subject.Type, req.Subject.ID)

	payloadMap := map[string]any{
		"tuple_key": map[string]string{
			"user":     userRef,
			"relation": relation,
			"object":   objectID,
		},
	}
	if b.modelID != "" {
		payloadMap["authorization_model_id"] = b.modelID
	}
	// Causal freshness (Phase 4 Zookie): force HIGHER_CONSISTENCY read when zookie is supplied.
	if req.Context != nil {
		if zookie, _ := req.Context["zookie"].(string); strings.TrimSpace(zookie) != "" {
			payloadMap["consistency"] = "HIGHER_CONSISTENCY"
		}
	}
	raw, err := json.Marshal(payloadMap)
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: marshal openfga check: %v", ErrPDPUnavailable, err)
	}
	endpoint := fmt.Sprintf("%s/stores/%s/check", b.baseURL, b.storeID)
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(raw))
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: build openfga request: %v", ErrPDPUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	httpReq.Header.Set("Accept", "application/json")

	resp, err := b.client.Do(httpReq)
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: openfga transport error: %v", ErrPDPUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: openfga returned HTTP %d", ErrPDPUnavailable, resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: read openfga response: %v", ErrPDPUnavailable, err)
	}
	var out struct {
		Allowed bool `json:"allowed"`
	}
	if err := json.Unmarshal(body, &out); err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: malformed openfga response", ErrPDPUnavailable)
	}
	reason := "REBAC_ALLOWED"
	if !out.Allowed {
		reason = "REBAC_RELATION_DENIED"
	}
	return EvaluationResponse{
		Decision: out.Allowed,
		Context:  map[string]any{"reason_code": reason, "engine": "openfga"},
	}, nil
}
