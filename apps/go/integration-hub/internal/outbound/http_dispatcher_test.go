package outbound

import (
	"context"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/dangthobach/bpmp-platform/apps/go/integration-hub/internal/application"
)

func TestHTTPDispatcherBlocksLoopbackByDefault(t *testing.T) {
	t.Parallel()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	d := NewHTTPDispatcher(false)
	out := d.Dispatch(context.Background(), application.Endpoint{ID: "ep-1", BaseURL: srv.URL}, application.Delivery{
		ID: "del-1", TenantID: "t-1", CorrelationID: "c-1", DownstreamIdempotencyKey: "idem-1",
	})
	if out.Err == nil || out.ResponseClass != "4xx" {
		t.Fatalf("expected SSRF 4xx block on loopback, got %+v", out)
	}
}

func TestHTTPDispatcherClassifiesResponses(t *testing.T) {
	t.Parallel()
	var gotKey string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotKey = r.Header.Get("Idempotency-Key")
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	d := NewHTTPDispatcher(true)
	out := d.Dispatch(context.Background(), application.Endpoint{ID: "ep-1", BaseURL: srv.URL}, application.Delivery{
		ID: "del-1", TenantID: "t-1", CorrelationID: "c-1", DownstreamIdempotencyKey: "idem-123",
	})
	if out.Err != nil || out.ResponseClass != "2xx" {
		t.Fatalf("expected 2xx success, got %+v", out)
	}
	if gotKey != "idem-123" {
		t.Fatalf("expected Idempotency-Key idem-123, got %q", gotKey)
	}
}
