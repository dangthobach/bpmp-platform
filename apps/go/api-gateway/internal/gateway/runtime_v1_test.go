package gateway

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

type stubRuntimeV1Backend struct {
	lastCorrelate CorrelateMessageRequest
	lastResolve   ResolveIncidentRequest
}

func (s *stubRuntimeV1Backend) CorrelateMessage(_ context.Context, req CorrelateMessageRequest) (CorrelateMessageResponse, error) {
	s.lastCorrelate = req
	return CorrelateMessageResponse{
		Correlated:        true,
		MatchedInstanceID: "inst-dao-1",
		MatchedNodeID:     "Task_WaitCallback",
	}, nil
}

func (s *stubRuntimeV1Backend) ListIncidents(_ context.Context, _, instanceID, status string) ([]IncidentRecord, error) {
	return []IncidentRecord{
		{
			IncidentID: "inc-1",
			InstanceID: instanceID,
			NodeID:     "Gw_Status",
			Kind:       "NO_GATEWAY_BRANCH",
			Status:     status,
			Message:    "no branch matched",
		},
	}, nil
}

func (s *stubRuntimeV1Backend) ResolveIncident(_ context.Context, req ResolveIncidentRequest) (IncidentRecord, error) {
	s.lastResolve = req
	return IncidentRecord{
		IncidentID: req.IncidentID,
		NodeID:     "Gw_Status",
		Status:     "RESOLVED",
	}, nil
}

func TestRuntimeV1CorrelateAndIncidentRoutes(t *testing.T) {
	backend := &stubRuntimeV1Backend{}
	handler := NewRuntimeV1Handler(backend)

	// 1. Correlate message fails closed when correlation_key is missing
	badReq := httptest.NewRequest(http.MethodPost, "/v1/runtime/messages/correlate", bytes.NewBufferString(`{"message_name":"core_callback"}`))
	badRec := httptest.NewRecorder()
	handler.ServeHTTP(badRec, badReq)
	if badRec.Code != http.StatusBadRequest {
		t.Fatalf("expected 400 for missing correlation_key, got %d", badRec.Code)
	}

	// 2. Correlate message succeeds with variables
	okBody := `{"message_name":"core_callback","correlation_key":"REQ-1","variables":{"request_status":"SUCCESS"}}`
	okReq := httptest.NewRequest(http.MethodPost, "/v1/runtime/messages/correlate", bytes.NewBufferString(okBody))
	okReq.Header.Set("X-Tenant-ID", "tenant-1")
	okRec := httptest.NewRecorder()
	handler.ServeHTTP(okRec, okReq)
	if okRec.Code != http.StatusOK {
		t.Fatalf("expected 200, got %d", okRec.Code)
	}
	if backend.lastCorrelate.TenantID != "tenant-1" || backend.lastCorrelate.CorrelationKey != "REQ-1" {
		t.Fatalf("unexpected correlate request: %+v", backend.lastCorrelate)
	}

	// 3. List incidents
	listReq := httptest.NewRequest(http.MethodGet, "/v1/management/incidents?instance_id=inst-1&status=OPEN", nil)
	listRec := httptest.NewRecorder()
	handler.ServeHTTP(listRec, listReq)
	if listRec.Code != http.StatusOK {
		t.Fatalf("expected 200 for list incidents, got %d", listRec.Code)
	}

	// 4. Resolve incident defaults grant_retries to 1
	resReq := httptest.NewRequest(http.MethodPost, "/v1/management/incidents/inc-1/resolve", bytes.NewBufferString(`{"updated_variables":{"request_status":"SUCCESS"}}`))
	resRec := httptest.NewRecorder()
	handler.ServeHTTP(resRec, resReq)
	if resRec.Code != http.StatusOK {
		t.Fatalf("expected 200 for resolve incident, got %d", resRec.Code)
	}
	var payload map[string]any
	if err := json.Unmarshal(resRec.Body.Bytes(), &payload); err != nil {
		t.Fatalf("decode resolve response: %v", err)
	}
	if backend.lastResolve.GrantRetries != 1 || backend.lastResolve.IncidentID != "inc-1" {
		t.Fatalf("unexpected resolve request: %+v", backend.lastResolve)
	}
}
