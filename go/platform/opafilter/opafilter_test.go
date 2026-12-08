package opafilter

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestOPAPartialEvalThreeStatesAndDefaultDenyMasking(t *testing.T) {
	mode := "conditional"
	revealPII := false

	opaServer := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/v1/data/ods/records/filters/masks" {
			masks := map[string]any{
				"tax_code": map[string]any{"replace": map[string]any{"value": "***REDACTED***"}},
			}
			if revealPII {
				masks["tax_code"] = map[string]any{}
			}
			_ = json.NewEncoder(w).Encode(map[string]any{"result": map[string]any{"records": masks}})
			return
		}
		switch mode {
		case "deny":
			_ = json.NewEncoder(w).Encode(map[string]any{"result": map[string]any{"queries": []any{}}})
		case "allow_all":
			_ = json.NewEncoder(w).Encode(map[string]any{"result": map[string]any{"queries": []any{[]any{}}}})
		case "conditional":
			_ = json.NewEncoder(w).Encode(map[string]any{
				"result": map[string]any{
					"queries": []any{
						[]any{
							map[string]any{
								"terms": []any{
									map[string]any{"type": "ref", "value": []any{map[string]any{"type": "var", "value": "eq"}}},
									map[string]any{"type": "ref", "value": []any{
										map[string]any{"type": "var", "value": "input"},
										map[string]any{"type": "string", "value": "records"},
										map[string]any{"type": "string", "value": "owner_org_unit_id"},
									}},
									map[string]any{"type": "string", "value": "ou_fin_hn"},
								},
							},
						},
					},
				},
			})
		}
	}))
	defer opaServer.Close()

	client := NewClient(opaServer.URL, map[string]string{
		"owner_org_unit_id": "owner_org_unit_id",
		"created_by":        "created_by",
	}, opaServer.Client())

	req := CompileRequest{
		Query:       "data.ods.records.filters.include == true",
		Input:       map[string]any{"user": map[string]any{"sub": "u1"}},
		Unknowns:    []string{"input.records"},
		MaskRuleURL: "/v1/data/ods/records/filters/masks",
		TableAlias:  "records",
	}

	// 1. Conditional Allow -> parameterized SQL WHERE + default-deny masking
	res, err := client.Compile(context.Background(), req, 2)
	if err != nil || res.Decision != ConditionalAllow || res.WhereSQL != "((owner_org_unit_id = $2))" || len(res.Args) != 1 || res.Args[0] != "ou_fin_hn" {
		t.Fatalf("unexpected conditional compile result: %+v err=%v", res, err)
	}
	row := map[string]any{"id": "inv-1", "tax_code": "0102030405", "bank_account": "1900123456"}
	ApplyColumnMasks(row, res.Masks)
	if row["tax_code"] != "***REDACTED***" || row["bank_account"] != "****-****" || row["id"] != "inv-1" {
		t.Fatalf("expected default-deny redaction on tax_code & bank_account, got %+v", row)
	}

	// 2. reveal_pii unmasks tax_code explicitly while keeping bank_account redacted
	revealPII = true
	resPII, err := client.Compile(context.Background(), req, 1)
	if err != nil {
		t.Fatal(err)
	}
	row2 := map[string]any{"id": "inv-1", "tax_code": "0102030405", "bank_account": "1900123456"}
	ApplyColumnMasks(row2, resPII.Masks)
	if row2["tax_code"] != "0102030405" || row2["bank_account"] != "****-****" {
		t.Fatalf("expected tax_code unmasked and bank_account still redacted, got %+v", row2)
	}

	// 3. Unconditional Allow
	mode = "allow_all"
	resAll, err := client.Compile(context.Background(), req, 1)
	if err != nil || resAll.Decision != UnconditionalAllow || resAll.WhereSQL != "" {
		t.Fatalf("expected UnconditionalAllow, got %+v err=%v", resAll, err)
	}

	// 4. Unconditional Deny
	mode = "deny"
	resDeny, err := client.Compile(context.Background(), req, 1)
	if err != nil || resDeny.Decision != UnconditionalDeny {
		t.Fatalf("expected UnconditionalDeny, got %+v err=%v", resDeny, err)
	}
}
