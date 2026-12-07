package metrics

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestRegistryExportsPrometheusMetrics(t *testing.T) {
	reg := NewRegistry("case-service")
	reg.IncCounter("bpmp_cases_created_total", 5)
	reg.SetGauge("bpmp_start_jobs_inflight", 3)
	reg.ObserveDuration("bpmp_http", 42*time.Millisecond)

	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, "/metrics", nil)
	reg.Handler().ServeHTTP(rec, req)

	if rec.Code != http.StatusOK {
		t.Fatalf("expected 200 OK, got %d", rec.Code)
	}
	body := rec.Body.String()
	for _, want := range []string{
		`bpmp_cases_created_total{service="case-service"} 5`,
		`bpmp_start_jobs_inflight{service="case-service"} 3`,
		`bpmp_http_requests_total{service="case-service"} 1`,
		`bpmp_http_duration_ms_sum{service="case-service"} 42`,
	} {
		if !strings.Contains(body, want) {
			t.Fatalf("expected metrics output to contain %q, got:\n%s", want, body)
		}
	}
}
