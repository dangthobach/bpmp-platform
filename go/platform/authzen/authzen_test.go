package authzen

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestAuthZENRouterOPABackendAndBatchSemantics(t *testing.T) {
	// Simulated OPA Sidecar returning AuthZEN decisions
	opaServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var body struct {
			Input EvaluationRequest `json:"input"`
		}
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
			http.Error(w, "bad", http.StatusBadRequest)
			return
		}
		decision := body.Input.Action.Name == "ods:customer_case:read"
		reason := "ALLOWED"
		if !decision {
			reason = "DSOD_VIOLATION"
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"result": map[string]any{
				"decision": decision,
				"context":  map[string]any{"reason_code": reason},
			},
		})
	}))
	defer opaServer.Close()

	router, err := NewRouter(NewOPABackend(opaServer.URL, "/v1/data/bpmp/authz/decision", opaServer.Client()))
	if err != nil {
		t.Fatal(err)
	}
	pdpServer := httptest.NewServer(router.HTTPHandler())
	defer pdpServer.Close()

	client := NewClient(pdpServer.URL, pdpServer.Client())
	baseSubject := Subject{Type: "user", ID: "usr-1", Properties: map[string]any{"tenant_id": "tnt_acme"}}
	baseResource := Resource{Type: "ods:customer_case", ID: "urn:bpmp:tnt_acme:ods:customer_case:c-1"}

	// 1. Single ALLOW
	res, err := client.Evaluate(context.Background(), EvaluationRequest{
		Subject: baseSubject, Action: Action{Name: "ods:customer_case:read"}, Resource: baseResource,
	})
	if err != nil || !res.Decision {
		t.Fatalf("expected ALLOW, got res=%+v err=%v", res, err)
	}

	// 2. Single DENY returns HTTP 200 (nil transport err) with decision=false & reason_code
	denyRes, err := client.Evaluate(context.Background(), EvaluationRequest{
		Subject: baseSubject, Action: Action{Name: "ods:customer_case:delete"}, Resource: baseResource,
	})
	if err != nil || denyRes.Decision || denyRes.Context["reason_code"] != "DSOD_VIOLATION" {
		t.Fatalf("expected valid DENY with reason_code, got res=%+v err=%v", denyRes, err)
	}

	// 3. Batch deny_on_first_deny short-circuits after first deny
	batch, err := client.EvaluateBatch(context.Background(), EvaluationsRequest{
		Subject:  &baseSubject,
		Resource: &baseResource,
		Options:  &EvaluationsOptions{EvaluationsSemantic: SemanticsDenyOnFirstDeny},
		Evaluations: []EvaluationRequest{
			{Action: Action{Name: "ods:customer_case:read"}},
			{Action: Action{Name: "ods:customer_case:delete"}},
			{Action: Action{Name: "ods:customer_case:read"}},
		},
	})
	if err != nil || len(batch.Evaluations) != 2 || !batch.Evaluations[0].Decision || batch.Evaluations[1].Decision {
		t.Fatalf("expected deny_on_first_deny short-circuit len=2, got %+v err=%v", batch, err)
	}

	// 4. Transport failure triggers Fail-Closed ErrPDPUnavailable
	deadServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
	}))
	defer deadServer.Close()
	deadClient := NewClient(deadServer.URL, deadServer.Client())
	failRes, failErr := deadClient.Evaluate(context.Background(), EvaluationRequest{
		Subject: baseSubject, Action: Action{Name: "ods:customer_case:read"}, Resource: baseResource,
	})
	if failRes.Decision || !errors.Is(failErr, ErrPDPUnavailable) {
		t.Fatalf("expected fail-closed ErrPDPUnavailable, got res=%+v err=%v", failRes, failErr)
	}
}

func TestAuthZENRouterWithOpenFGAReBACIntersectionAndZookieConsistency(t *testing.T) {
	var seenConsistency string
	var seenTuple map[string]string
	fgaAllowed := true

	fgaServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var body struct {
			TupleKey    map[string]string `json:"tuple_key"`
			Consistency string            `json:"consistency"`
		}
		_ = json.NewDecoder(r.Body).Decode(&body)
		seenTuple = body.TupleKey
		seenConsistency = body.Consistency
		_ = json.NewEncoder(w).Encode(map[string]any{"allowed": fgaAllowed})
	}))
	defer fgaServer.Close()

	opaAlwaysAllow := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_ = json.NewEncoder(w).Encode(map[string]any{"result": map[string]any{"decision": true}})
	}))
	defer opaAlwaysAllow.Close()

	router, err := NewRouter(NewOPABackend(opaAlwaysAllow.URL, "", opaAlwaysAllow.Client()))
	if err != nil {
		t.Fatal(err)
	}
	router.RegisterReBACBackend("ods:document", NewOpenFGABackend(OpenFGAConfig{
		BaseURL:    fgaServer.URL,
		StoreID:    "store-bpmp-1",
		HTTPClient: fgaServer.Client(),
	}))

	req := EvaluationRequest{
		Subject:  Subject{Type: "user", ID: "usr-9"},
		Action:   Action{Name: "ods:document:read"},
		Resource: Resource{Type: "ods:document", ID: "urn:bpmp:tnt_acme:ods:document:doc-7"},
		Context:  map[string]any{"zookie": "zk_000099"},
	}

	// 1. Both OPA and OpenFGA allow, and zookie triggers HIGHER_CONSISTENCY
	res, err := router.Evaluate(context.Background(), req)
	if err != nil || !res.Decision {
		t.Fatalf("expected intersection ALLOW, got res=%+v err=%v", res, err)
	}
	if seenConsistency != "HIGHER_CONSISTENCY" || seenTuple["relation"] != "can_read" {
		t.Fatalf("unexpected OpenFGA request: consistency=%q tuple=%+v", seenConsistency, seenTuple)
	}

	// 2. When OpenFGA denies object sharing, Router denies even though OPA allowed RBAC
	fgaAllowed = false
	denyRes, err := router.Evaluate(context.Background(), req)
	if err != nil || denyRes.Decision || denyRes.Context["reason_code"] != "REBAC_RELATION_DENIED" {
		t.Fatalf("expected ReBAC DENY, got res=%+v err=%v", denyRes, err)
	}
}
