package opafilter

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestCompileUCASTDualBackendAndOrderByOracleGuard(t *testing.T) {
	var seenAccept string
	opaServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		seenAccept = r.Header.Get("Accept")
		if r.URL.Path != "/v1/compile/tasklist/include" {
			http.NotFound(w, r)
			return
		}
		_ = json.NewEncoder(w).Encode(map[string]any{
			"result": map[string]any{
				"query": map[string]any{
					"type":     "compound",
					"operator": "and",
					"value": []any{
						map[string]any{
							"type":     "field",
							"operator": "in_subtree_of",
							"field":    "task_projections.org_unit_id",
							"value":    []any{"ou_north_hn", "ou_north_hp"},
						},
						map[string]any{
							"type":     "compound",
							"operator": "or",
							"value": []any{
								map[string]any{
									"type":     "field",
									"operator": "lte",
									"field":    "task_projections.loan_amount",
									"value":    2000000000,
								},
								map[string]any{
									"type":     "field",
									"operator": "eq",
									"field":    "task_projections.case_created_by",
									"value":    "usr_0193a900",
								},
							},
						},
					},
				},
				"masks": map[string]any{
					"task_projections": map[string]any{
						"customer_national_id": map[string]any{"replace": map[string]any{"value": "XXXX-XXXX"}},
						"loan_amount":          map[string]any{},
					},
				},
			},
		})
	}))
	defer opaServer.Close()

	client := NewClient(opaServer.URL, map[string]string{
		"org_unit_id":          "t.org_unit_id",
		"loan_amount":          "t.slot_num_1",
		"case_created_by":      "t.case_created_by",
		"customer_national_id": "t.kp_payload->>'customer_national_id'",
	}, opaServer.Client())

	res, err := client.CompileUCAST(context.Background(), UCASTCompileOptions{
		PolicyPath:              "tasklist/include",
		TableAlias:              "task_projections",
		UseUUIDClosure:          false,
		OpenSearchAncestorField: "org_ancestor_ids",
	}, map[string]any{"user": map[string]any{"id": "usr_0193a900"}}, 1)
	if err != nil {
		t.Fatalf("CompileUCAST failed: %v", err)
	}
	if seenAccept != AcceptUCASTAll {
		t.Fatalf("expected Accept %q, got %q", AcceptUCASTAll, seenAccept)
	}
	if res.Decision != ConditionalAllow {
		t.Fatalf("expected ConditionalAllow, got %v", res.Decision)
	}
	if !strings.Contains(res.WhereSQL, "EXISTS (SELECT 1 FROM org_unit_closure ouc") {
		t.Fatalf("expected org_unit_closure EXISTS predicate, got %q", res.WhereSQL)
	}
	if !strings.Contains(res.WhereSQL, "t.slot_num_1 <= $2") || !strings.Contains(res.WhereSQL, "t.case_created_by = $3") {
		t.Fatalf("unexpected SQL predicate: %q", res.WhereSQL)
	}
	if len(res.Args) != 3 {
		t.Fatalf("expected 3 args, got %d (%+v)", len(res.Args), res.Args)
	}

	// OpenSearch filter context must use terms on org_ancestor_ids (zero IN expansion)
	osJSON, _ := json.Marshal(res.OpenSearchFilter)
	if !strings.Contains(string(osJSON), `"org_ancestor_ids":["ou_north_hn","ou_north_hp"]`) {
		t.Fatalf("unexpected OpenSearch filter: %s", osJSON)
	}

	// Order-By Oracle guard: masked column MUST be rejected; unmasked allowlisted column passes
	if _, err := client.ValidateSortColumn("customer_national_id", res.Masks); !errors.Is(err, ErrSortOnMaskedColumn) {
		t.Fatalf("expected ErrSortOnMaskedColumn for masked column, got %v", err)
	}
	if _, err := client.ValidateSortColumn("nonexistent_col; DROP TABLE users", res.Masks); !errors.Is(err, ErrDisallowedField) {
		t.Fatalf("expected ErrDisallowedField for SQLi column, got %v", err)
	}
	col, err := client.ValidateSortColumn("loan_amount", res.Masks)
	if err != nil || col != "t.slot_num_1" {
		t.Fatalf("expected unmasked loan_amount -> t.slot_num_1, got %q err=%v", col, err)
	}
}
