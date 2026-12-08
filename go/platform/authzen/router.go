package authzen

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
)

// Router implements an OpenID AuthZEN 1.0 PDP Router dispatching requests to OPA (default)
// and optional specialized ReBAC backends (e.g. OpenFGA) by resource.type.
type Router struct {
	primary      Backend
	rebacByType  map[string]Backend
	maxBatchSize int
}

func NewRouter(primary Backend) (*Router, error) {
	if primary == nil {
		return nil, errors.New("authzen: primary PDP backend is required")
	}
	return &Router{
		primary:      primary,
		rebacByType:  make(map[string]Backend),
		maxBatchSize: 100,
	}, nil
}

// RegisterReBACBackend attaches an auxiliary ReBAC backend (e.g. OpenFGA) for a specific resource.type.
// Both primary (OPA RBAC/ABAC/Guardrails) AND ReBAC must allow (defense-in-depth intersection) when registered.
func (r *Router) RegisterReBACBackend(resourceType string, backend Backend) {
	if resourceType != "" && backend != nil {
		r.rebacByType[resourceType] = backend
	}
}

func (r *Router) Evaluate(ctx context.Context, req EvaluationRequest) (EvaluationResponse, error) {
	if err := req.Validate(); err != nil {
		return EvaluationResponse{Decision: false}, err
	}
	res, err := r.primary.Evaluate(ctx, req)
	if err != nil || !res.Decision {
		return EvaluationResponse{Decision: false, Context: res.Context}, err
	}
	if rebac, ok := r.rebacByType[req.Resource.Type]; ok {
		rebacRes, rebacErr := rebac.Evaluate(ctx, req)
		if rebacErr != nil || !rebacRes.Decision {
			return EvaluationResponse{Decision: false, Context: rebacRes.Context}, rebacErr
		}
	}
	return res, nil
}

func (r *Router) EvaluateBatch(ctx context.Context, req EvaluationsRequest) (EvaluationsResponse, error) {
	if len(req.Evaluations) == 0 || len(req.Evaluations) > r.maxBatchSize {
		return EvaluationsResponse{}, ErrInvalidRequest
	}
	semantic := SemanticsExecuteAll
	if req.Options != nil && req.Options.EvaluationsSemantic != "" {
		semantic = req.Options.EvaluationsSemantic
	}
	switch semantic {
	case SemanticsExecuteAll, SemanticsDenyOnFirstDeny, SemanticsPermitOnFirstPermit:
	default:
		return EvaluationsResponse{}, ErrInvalidRequest
	}

	out := make([]EvaluationResponse, 0, len(req.Evaluations))
	for _, item := range req.Evaluations {
		merged := mergeDefaults(req, item)
		res, err := r.Evaluate(ctx, merged)
		if err != nil {
			return EvaluationsResponse{}, err
		}
		out = append(out, res)
		if semantic == SemanticsDenyOnFirstDeny && !res.Decision {
			break
		}
		if semantic == SemanticsPermitOnFirstPermit && res.Decision {
			break
		}
	}
	return EvaluationsResponse{Evaluations: out}, nil
}

func mergeDefaults(parent EvaluationsRequest, item EvaluationRequest) EvaluationRequest {
	if item.Subject.Type == "" && parent.Subject != nil {
		item.Subject = *parent.Subject
	}
	if item.Action.Name == "" && parent.Action != nil {
		item.Action = *parent.Action
	}
	if item.Resource.Type == "" && parent.Resource != nil {
		item.Resource = *parent.Resource
	}
	if item.Context == nil && parent.Context != nil {
		item.Context = parent.Context
	}
	return item
}

// HTTPHandler exposes canonical OpenID AuthZEN 1.0 endpoints:
//   - POST /access/v1/evaluation
//   - POST /access/v1/evaluations
func (r *Router) HTTPHandler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /access/v1/evaluation", func(w http.ResponseWriter, req *http.Request) {
		var body EvaluationRequest
		if err := json.NewDecoder(http.MaxBytesReader(w, req.Body, 1<<20)).Decode(&body); err != nil {
			writeAuthzenError(w, http.StatusBadRequest, "invalid_request")
			return
		}
		res, err := r.Evaluate(req.Context(), body)
		if errors.Is(err, ErrInvalidRequest) {
			writeAuthzenError(w, http.StatusBadRequest, "invalid_request")
			return
		}
		if err != nil {
			writeAuthzenError(w, http.StatusServiceUnavailable, "pdp_unavailable")
			return
		}
		writeAuthzenJSON(w, http.StatusOK, res)
	})

	mux.HandleFunc("POST /access/v1/evaluations", func(w http.ResponseWriter, req *http.Request) {
		var body EvaluationsRequest
		if err := json.NewDecoder(http.MaxBytesReader(w, req.Body, 2<<20)).Decode(&body); err != nil {
			writeAuthzenError(w, http.StatusBadRequest, "invalid_request")
			return
		}
		res, err := r.EvaluateBatch(req.Context(), body)
		if errors.Is(err, ErrInvalidRequest) {
			writeAuthzenError(w, http.StatusBadRequest, "invalid_request")
			return
		}
		if err != nil {
			writeAuthzenError(w, http.StatusServiceUnavailable, "pdp_unavailable")
			return
		}
		writeAuthzenJSON(w, http.StatusOK, res)
	})
	return mux
}

func writeAuthzenJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}

func writeAuthzenError(w http.ResponseWriter, status int, code string) {
	writeAuthzenJSON(w, status, map[string]any{"error": code})
}
