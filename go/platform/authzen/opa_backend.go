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

// Backend evaluates a single AuthZEN 1.0 request against a concrete policy engine (OPA, OpenFGA, etc.).
type Backend interface {
	Evaluate(ctx context.Context, req EvaluationRequest) (EvaluationResponse, error)
}

// OPABackend delegates AuthZEN 1.0 evaluation requests to an OPA Sidecar data rule
// (default: POST /v1/data/bpmp/authz/decision).
type OPABackend struct {
	baseURL    string
	policyPath string
	client     *http.Client
}

func NewOPABackend(baseURL, policyPath string, client *http.Client) *OPABackend {
	if strings.TrimSpace(policyPath) == "" {
		policyPath = "/v1/data/bpmp/authz/decision"
	}
	if !strings.HasPrefix(policyPath, "/") {
		policyPath = "/" + policyPath
	}
	if client == nil {
		client = &http.Client{Timeout: 3 * time.Second}
	}
	return &OPABackend{
		baseURL:    strings.TrimRight(baseURL, "/"),
		policyPath: policyPath,
		client:     client,
	}
}

func (b *OPABackend) Evaluate(ctx context.Context, req EvaluationRequest) (EvaluationResponse, error) {
	if err := req.Validate(); err != nil {
		return EvaluationResponse{Decision: false}, err
	}
	payload, err := json.Marshal(map[string]any{"input": req})
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: marshal opa input: %v", ErrPDPUnavailable, err)
	}
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, b.baseURL+b.policyPath, bytes.NewReader(payload))
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: build opa request: %v", ErrPDPUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	httpReq.Header.Set("Accept", "application/json")

	resp, err := b.client.Do(httpReq)
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: opa transport error: %v", ErrPDPUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: opa returned HTTP %d", ErrPDPUnavailable, resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: read opa response: %v", ErrPDPUnavailable, err)
	}
	var envelope struct {
		Result *EvaluationResponse `json:"result"`
	}
	if err := json.Unmarshal(body, &envelope); err != nil || envelope.Result == nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: malformed opa decision response", ErrPDPUnavailable)
	}
	return *envelope.Result, nil
}
