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

// Client is a fail-closed PEP client speaking OpenID AuthZEN 1.0 to an AuthZEN PDP Router.
type Client struct {
	baseURL string
	http    *http.Client
}

func NewClient(baseURL string, httpClient *http.Client) *Client {
	if httpClient == nil {
		httpClient = &http.Client{Timeout: 3 * time.Second}
	}
	return &Client{
		baseURL: strings.TrimRight(baseURL, "/"),
		http:    httpClient,
	}
}

func (c *Client) Evaluate(ctx context.Context, req EvaluationRequest) (EvaluationResponse, error) {
	if err := req.Validate(); err != nil {
		return EvaluationResponse{Decision: false}, err
	}
	raw, err := json.Marshal(req)
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: marshal request: %v", ErrPDPUnavailable, err)
	}
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, c.baseURL+"/access/v1/evaluation", bytes.NewReader(raw))
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: build request: %v", ErrPDPUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	httpReq.Header.Set("Accept", "application/json")

	resp, err := c.http.Do(httpReq)
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: %v", ErrPDPUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: HTTP %d", ErrPDPUnavailable, resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: read body: %v", ErrPDPUnavailable, err)
	}
	var out EvaluationResponse
	if err := json.Unmarshal(body, &out); err != nil {
		return EvaluationResponse{Decision: false}, fmt.Errorf("%w: invalid json: %v", ErrPDPUnavailable, err)
	}
	// AuthZEN Access Request Approval Profile 1.0 (§3.2): a deny with access_request context MUST remain denied.
	if out.Context != nil {
		if _, hasApprovalReq := out.Context["access_request"]; hasApprovalReq && !out.Decision {
			out.Decision = false
		}
	}
	return out, nil
}

func (c *Client) EvaluateBatch(ctx context.Context, req EvaluationsRequest) (EvaluationsResponse, error) {
	raw, err := json.Marshal(req)
	if err != nil {
		return EvaluationsResponse{}, fmt.Errorf("%w: marshal batch: %v", ErrPDPUnavailable, err)
	}
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, c.baseURL+"/access/v1/evaluations", bytes.NewReader(raw))
	if err != nil {
		return EvaluationsResponse{}, fmt.Errorf("%w: build batch: %v", ErrPDPUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	httpReq.Header.Set("Accept", "application/json")

	resp, err := c.http.Do(httpReq)
	if err != nil {
		return EvaluationsResponse{}, fmt.Errorf("%w: %v", ErrPDPUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return EvaluationsResponse{}, fmt.Errorf("%w: HTTP %d", ErrPDPUnavailable, resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 2<<20))
	if err != nil {
		return EvaluationsResponse{}, fmt.Errorf("%w: read batch: %v", ErrPDPUnavailable, err)
	}
	var out EvaluationsResponse
	if err := json.Unmarshal(body, &out); err != nil {
		return EvaluationsResponse{}, fmt.Errorf("%w: invalid batch json: %v", ErrPDPUnavailable, err)
	}
	return out, nil
}
