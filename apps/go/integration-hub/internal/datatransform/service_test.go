package datatransform

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"testing"
	"time"
)

type stubExecutor struct {
	lastSQL string
	rows    []map[string]any
	procRS  [][]map[string]any
	procOut map[string]any
	procErr error
	delay   time.Duration
}

func (e *stubExecutor) ExecuteReadOnlySQL(_ context.Context, _ DatasourceConfig, q TranslatedQuery) ([]map[string]any, error) {
	e.lastSQL = q.SQL
	return e.rows, nil
}

func (e *stubExecutor) ExecuteProcedure(ctx context.Context, _ DatasourceConfig, _ StoredProcedureConfig, _ map[string]any) ([][]map[string]any, map[string]any, error) {
	if e.delay > 0 {
		select {
		case <-time.After(e.delay):
		case <-ctx.Done():
			return nil, nil, ctx.Err()
		}
	}
	if e.procErr != nil {
		return nil, nil, e.procErr
	}
	return e.procRS, e.procOut, nil
}

func TestDataTransform_DynamicQueryAndAccessControl(t *testing.T) {
	exec := &stubExecutor{
		rows: []map[string]any{
			{"customer_id": 1001, "full_name": "Nguyen A"},
			{"customer_id": 1002, "full_name": "Tran B"},
			{"customer_id": 1003, "full_name": "Le C"},
		},
	}
	svc := NewService(exec)
	if err := svc.RegisterDatasource(DatasourceConfig{
		ID: "ds1", TenantID: "t1", SourceKey: "eod_wh", DBVendor: "POSTGRESQL", SecretRef: "vault://eod", IsActive: true,
	}); err != nil {
		t.Fatal(err)
	}
	if err := svc.RegisterEntity(EntityConfig{
		TenantID: "t1", Alias: "customers", DatasourceID: "ds1", SchemaName: "eod", TableName: "dim_customers", CacheTTLSeconds: 60, IsActive: true,
	}); err != nil {
		t.Fatal(err)
	}
	svc.GrantEntityPermission(EntityPermission{
		TenantID: "t1", ClientID: "app-clc", EntityAlias: "customers", RestrictedFields: []string{"national_id"}, CanJoin: true,
	})

	// 1. Restricted field must be denied (403)
	_, err := svc.ExecuteQuery(context.Background(), "t1", "app-clc", "req-1", QueryRequest{
		Entity: "customers", Fields: []string{"customer_id", "national_id"},
	})
	var apiErr *APIError
	if !errors.As(err, &apiErr) || apiErr.HTTPStatus != http.StatusForbidden {
		t.Fatalf("expected 403 for restricted field, got %v", err)
	}

	// 2. Valid query with limit=2 -> returns 2 rows + has_next=true + parameterized SQL
	resp, err := svc.ExecuteQuery(context.Background(), "t1", "app-clc", "req-2", QueryRequest{
		Entity: "customers",
		Fields: []string{"customer_id", "full_name"},
		Filters: map[string]FilterSpec{
			"status": {Operator: "eq", Value: "ACTIVE"},
		},
		Sort:       []SortSpec{{Field: "customer_id", Order: "ASC"}},
		Pagination: &PaginationSpec{Limit: 2, Offset: 0},
	})
	if err != nil {
		t.Fatalf("execute query: %v", err)
	}
	if resp.Metadata.ReturnedCount != 2 || !resp.Metadata.HasNext || resp.Metadata.CacheHit {
		t.Fatalf("unexpected query metadata: %+v", resp.Metadata)
	}
	if !strings.Contains(exec.lastSQL, "FROM eod.dim_customers WHERE status = $1 ORDER BY customer_id ASC LIMIT 3") {
		t.Fatalf("unexpected translated SQL: %s", exec.lastSQL)
	}

	// 3. Repeat same query -> CacheHit=true
	resp2, err := svc.ExecuteQuery(context.Background(), "t1", "app-clc", "req-3", QueryRequest{
		Entity: "customers",
		Fields: []string{"customer_id", "full_name"},
		Filters: map[string]FilterSpec{
			"status": {Operator: "eq", Value: "ACTIVE"},
		},
		Sort:       []SortSpec{{Field: "customer_id", Order: "ASC"}},
		Pagination: &PaginationSpec{Limit: 2, Offset: 0},
	})
	if err != nil || !resp2.Metadata.CacheHit {
		t.Fatalf("expected cache hit, got %+v err=%v", resp2.Metadata, err)
	}
}

func TestDataTransform_StoredProcedureValidationMaskingAndTimeout(t *testing.T) {
	exec := &stubExecutor{
		procRS:  [][]map[string]any{{{"branch": "HN01", "total": 100}}},
		procOut: map[string]any{"total": 1},
	}
	svc := NewService(exec)
	_ = svc.RegisterDatasource(DatasourceConfig{
		ID: "ds1", TenantID: "t1", SourceKey: "eod_wh", DBVendor: "SQLSERVER", SecretRef: "vault://eod", MaxPoolSize: 10, MaxConcurrentSP: 2, IsActive: true,
	})
	if err := svc.RegisterProcedure(StoredProcedureConfig{
		TenantID: "t1", Alias: "branch_summary", DatasourceID: "ds1", SchemaName: "dbo", ProcedureName: "usp_branch_summary",
		TimeoutSeconds: 1, MaxRows: 100, IsActive: true,
		Params: []ParamDef{
			{Name: "fromDate", Position: 1, JDBCType: "DATE", Direction: "IN", Required: true},
			{Name: "idNumber", Position: 2, JDBCType: "VARCHAR", Direction: "IN", Sensitive: true},
			{Name: "total", Position: 3, JDBCType: "INTEGER", Direction: "OUT"},
		},
	}); err != nil {
		t.Fatal(err)
	}
	svc.GrantProcedurePermission("t1", "app-clc", "branch_summary")

	// 1. Supplying OUT param or missing required param -> 400
	_, err := svc.ExecuteProcedure(context.Background(), "t1", "app-clc", "r1", "branch_summary", map[string]any{"total": 5})
	var apiErr *APIError
	if !errors.As(err, &apiErr) || apiErr.HTTPStatus != http.StatusBadRequest || len(apiErr.Errors) != 2 {
		t.Fatalf("expected 400 with 2 errors, got %v", err)
	}

	// 2. Success + sensitive param masked in audit
	resp, err := svc.ExecuteProcedure(context.Background(), "t1", "app-clc", "r2", "branch_summary", map[string]any{
		"fromDate": "2026-11-01",
		"idNumber": "001234567890",
	})
	if err != nil || resp.Metadata.ResultSetCount != 1 {
		t.Fatalf("expected success, got %+v err=%v", resp, err)
	}
	audits := svc.ListAudit("t1")
	if len(audits) != 1 || audits[0].SanitizedParams["idNumber"] != "***" {
		t.Fatalf("expected masked sensitive param in audit, got %+v", audits)
	}

	// 3. Timeout -> 504 PROCEDURE_TIMEOUT with retryable=true
	exec.delay = 2 * time.Second
	_, err = svc.ExecuteProcedure(context.Background(), "t1", "app-clc", "r3", "branch_summary", map[string]any{"fromDate": "2026-11-01"})
	if !errors.As(err, &apiErr) || apiErr.HTTPStatus != http.StatusGatewayTimeout || !apiErr.Retryable {
		t.Fatalf("expected 504 retryable timeout, got %v", err)
	}
}
