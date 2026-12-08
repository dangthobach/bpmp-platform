package odsruntime

import (
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestLoadActorVerifierAlwaysFailsClosed(t *testing.T) {
	for _, env := range []string{"production", "development", ""} {
		t.Setenv("BPMP_ENV", env)
		t.Setenv("REQUIRE_ACTOR_PROOF", "")
		if _, err := LoadActorVerifier("k1", "master-data-service", ""); err == nil {
			t.Fatalf("expected error when keyPath is empty with BPMP_ENV=%q", env)
		}
	}
}

func TestActorProofMiddlewareNilVerifierFailsClosed(t *testing.T) {
	called := false
	h := ActorProofMiddleware(nil, http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		called = true
		w.WriteHeader(http.StatusOK)
	}))

	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/v1/mdm/datasets", nil))
	if rec.Code != http.StatusUnauthorized || called {
		t.Fatalf("expected 401 fail-closed with nil verifier, got status=%d called=%v", rec.Code, called)
	}

	healthRec := httptest.NewRecorder()
	h.ServeHTTP(healthRec, httptest.NewRequest(http.MethodGet, "/healthz", nil))
	if healthRec.Code != http.StatusOK {
		t.Fatalf("expected /healthz to remain accessible, got %d", healthRec.Code)
	}
}
