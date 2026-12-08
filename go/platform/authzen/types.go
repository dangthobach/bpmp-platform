package authzen

import "errors"

// OpenID AuthZEN Authorization API 1.0 (Final Specification, Jan 2026) wire types.

var (
	// ErrPDPUnavailable indicates a transport, timeout, or authentication failure between PEP and PDP.
	// PEPs MUST fail closed whenever this error is returned.
	ErrPDPUnavailable = errors.New("authzen: PDP transport or authentication failure (fail-closed)")
	// ErrInvalidRequest indicates a malformed AuthZEN evaluation request.
	ErrInvalidRequest = errors.New("authzen: invalid evaluation request")
)

type EvaluationSemantics string

const (
	SemanticsExecuteAll         EvaluationSemantics = "execute_all"
	SemanticsDenyOnFirstDeny    EvaluationSemantics = "deny_on_first_deny"
	SemanticsPermitOnFirstPermit EvaluationSemantics = "permit_on_first_permit"
)

type Subject struct {
	Type       string         `json:"type"`
	ID         string         `json:"id"`
	Properties map[string]any `json:"properties,omitempty"`
}

type Action struct {
	Name       string         `json:"name"`
	Properties map[string]any `json:"properties,omitempty"`
}

type Resource struct {
	Type       string         `json:"type"`
	ID         string         `json:"id"`
	Properties map[string]any `json:"properties,omitempty"`
}

type EvaluationRequest struct {
	Subject  Subject        `json:"subject"`
	Action   Action         `json:"action"`
	Resource Resource       `json:"resource"`
	Context  map[string]any `json:"context,omitempty"`
}

type EvaluationResponse struct {
	Decision bool           `json:"decision"`
	Context  map[string]any `json:"context,omitempty"`
}

type EvaluationsOptions struct {
	EvaluationsSemantic EvaluationSemantics `json:"evaluations_semantic,omitempty"`
}

type EvaluationsRequest struct {
	Subject     *Subject            `json:"subject,omitempty"`
	Action      *Action             `json:"action,omitempty"`
	Resource    *Resource           `json:"resource,omitempty"`
	Context     map[string]any      `json:"context,omitempty"`
	Options     *EvaluationsOptions `json:"options,omitempty"`
	Evaluations []EvaluationRequest `json:"evaluations"`
}

type EvaluationsResponse struct {
	Evaluations []EvaluationResponse `json:"evaluations"`
}

// Validate enforces mandatory AuthZEN 1.0 fields before forwarding to any PDP backend.
func (r EvaluationRequest) Validate() error {
	if r.Subject.Type == "" || r.Subject.ID == "" {
		return ErrInvalidRequest
	}
	if r.Action.Name == "" {
		return ErrInvalidRequest
	}
	if r.Resource.Type == "" || r.Resource.ID == "" {
		return ErrInvalidRequest
	}
	return nil
}
