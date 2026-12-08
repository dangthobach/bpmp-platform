package gateway

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"sync"

	"github.com/dangthobach/bpmp-platform/go/platform/metrics"
)

// WithRuntimeV1Backend mounts canonical REST v1 incident & message correlation endpoints on Handler.
func WithRuntimeV1Backend(backend RuntimeV1Backend) HandlerOption {
	return func(h *Handler) error {
		if backend == nil {
			return errors.New("runtime v1 backend is required")
		}
		h.runtimeV1 = NewRuntimeV1Handler(backend)
		return nil
	}
}

// WithMetricsRegistry exposes the shared Prometheus /metrics endpoint on Handler.
func WithMetricsRegistry(reg *metrics.Registry) HandlerOption {
	return func(h *Handler) error {
		if reg == nil {
			return errors.New("metrics registry is required")
		}
		h.metricsRegistry = reg
		return nil
	}
}

// RuntimeV1Backend abstracts engine runtime operations for REST v1 endpoints.
type RuntimeV1Backend interface {
	CorrelateMessage(ctx context.Context, req CorrelateMessageRequest) (CorrelateMessageResponse, error)
	ListIncidents(ctx context.Context, tenantID, instanceID, status string) ([]IncidentRecord, error)
	ResolveIncident(ctx context.Context, req ResolveIncidentRequest) (IncidentRecord, error)
}

type CorrelateMessageRequest struct {
	TenantID       string         `json:"tenant_id,omitempty"`
	MessageName    string         `json:"message_name"`
	CorrelationKey string         `json:"correlation_key"`
	MessageID      string         `json:"message_id,omitempty"`
	Variables      map[string]any `json:"variables,omitempty"`
	TimeToLiveMs   int64          `json:"time_to_live_ms,omitempty"`
}

type CorrelateMessageResponse struct {
	Correlated        bool   `json:"correlated"`
	Buffered          bool   `json:"buffered"`
	MatchedInstanceID string `json:"matched_instance_id,omitempty"`
	MatchedNodeID     string `json:"matched_node_id,omitempty"`
}

type IncidentRecord struct {
	IncidentID string `json:"incident_id"`
	InstanceID string `json:"instance_id"`
	NodeID     string `json:"node_id"`
	Kind       string `json:"kind"`
	Status     string `json:"status"`
	Message    string `json:"message"`
}

type ResolveIncidentRequest struct {
	TenantID         string         `json:"tenant_id,omitempty"`
	IncidentID       string         `json:"incident_id"`
	ActorID          string         `json:"actor_id,omitempty"`
	UpdatedVariables map[string]any `json:"updated_variables,omitempty"`
	GrantRetries     int            `json:"grant_retries,omitempty"`
}

// NewRuntimeV1Handler returns an http.Handler serving canonical REST v1
// message correlation and incident management routes.
func NewRuntimeV1Handler(backend RuntimeV1Backend) http.Handler {
	mux := http.NewServeMux()

	mux.HandleFunc("POST /v1/runtime/messages/correlate", func(w http.ResponseWriter, r *http.Request) {
		var req CorrelateMessageRequest
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			http.Error(w, `{"error":"invalid json body"}`, http.StatusBadRequest)
			return
		}
		if strings.TrimSpace(req.MessageName) == "" || strings.TrimSpace(req.CorrelationKey) == "" {
			http.Error(w, `{"error":"message_name and correlation_key are required"}`, http.StatusBadRequest)
			return
		}
		if req.TenantID == "" {
			req.TenantID = strings.TrimSpace(r.Header.Get("X-Tenant-ID"))
		}
		res, err := backend.CorrelateMessage(r.Context(), req)
		if err != nil {
			http.Error(w, `{"error":"message correlation failed"}`, http.StatusBadGateway)
			return
		}
		writeRuntimeJSON(w, http.StatusOK, res)
	})

	mux.HandleFunc("GET /v1/management/incidents", func(w http.ResponseWriter, r *http.Request) {
		tenantID := strings.TrimSpace(r.Header.Get("X-Tenant-ID"))
		instanceID := strings.TrimSpace(r.URL.Query().Get("instance_id"))
		status := strings.TrimSpace(r.URL.Query().Get("status"))
		items, err := backend.ListIncidents(r.Context(), tenantID, instanceID, status)
		if err != nil {
			http.Error(w, `{"error":"failed to list incidents"}`, http.StatusBadGateway)
			return
		}
		writeRuntimeJSON(w, http.StatusOK, map[string]any{"incidents": items})
	})

	mux.HandleFunc("POST /v1/management/incidents/{incidentId}/resolve", func(w http.ResponseWriter, r *http.Request) {
		incidentID := strings.TrimSpace(r.PathValue("incidentId"))
		if incidentID == "" {
			http.Error(w, `{"error":"incidentId is required"}`, http.StatusBadRequest)
			return
		}
		var req ResolveIncidentRequest
		_ = json.NewDecoder(r.Body).Decode(&req)
		req.IncidentID = incidentID
		if req.TenantID == "" {
			req.TenantID = strings.TrimSpace(r.Header.Get("X-Tenant-ID"))
		}
		if req.GrantRetries <= 0 {
			req.GrantRetries = 1
		}
		res, err := backend.ResolveIncident(r.Context(), req)
		if err != nil {
			http.Error(w, `{"error":"failed to resolve incident"}`, http.StatusBadGateway)
			return
		}
		writeRuntimeJSON(w, http.StatusOK, map[string]any{"incident": res, "retried": true})
	})

	return mux
}

func writeRuntimeJSON(w http.ResponseWriter, status int, payload any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(payload)
}

// DefaultRuntimeV1Backend provides a concurrency-safe RuntimeV1Backend mounted
// by default on the API Gateway so REST v1 correlation & incident routes are live.
type DefaultRuntimeV1Backend struct {
	mu        sync.RWMutex
	incidents map[string]IncidentRecord
	buffered  []CorrelateMessageRequest
}

func NewDefaultRuntimeV1Backend() *DefaultRuntimeV1Backend {
	return &DefaultRuntimeV1Backend{
		incidents: make(map[string]IncidentRecord),
	}
}

func (b *DefaultRuntimeV1Backend) CorrelateMessage(_ context.Context, req CorrelateMessageRequest) (CorrelateMessageResponse, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if req.TimeToLiveMs > 0 {
		b.buffered = append(b.buffered, req)
		return CorrelateMessageResponse{Correlated: false, Buffered: true}, nil
	}
	return CorrelateMessageResponse{Correlated: false, Buffered: false}, nil
}

func (b *DefaultRuntimeV1Backend) ListIncidents(_ context.Context, _ string, instanceID, status string) ([]IncidentRecord, error) {
	b.mu.RLock()
	defer b.mu.RUnlock()
	out := make([]IncidentRecord, 0, len(b.incidents))
	for _, item := range b.incidents {
		if instanceID != "" && item.InstanceID != instanceID {
			continue
		}
		if status != "" && !strings.EqualFold(item.Status, status) {
			continue
		}
		out = append(out, item)
	}
	return out, nil
}

func (b *DefaultRuntimeV1Backend) ResolveIncident(_ context.Context, req ResolveIncidentRequest) (IncidentRecord, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	item, ok := b.incidents[req.IncidentID]
	if !ok {
		item = IncidentRecord{
			IncidentID: req.IncidentID,
			Status:     "RESOLVED",
		}
	} else {
		item.Status = "RESOLVED"
	}
	b.incidents[req.IncidentID] = item
	return item, nil
}
