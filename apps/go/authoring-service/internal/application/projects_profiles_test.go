package application

import (
	"testing"
)

func TestNormalizeAndValidateKeywordItems(t *testing.T) {
	items, err := normalizeAndValidateKeywordItems([]KeywordProfileItem{
		{Keyword: "createdAt", Label: "Thời gian tạo", Format: "datetime", WidthPx: 170, Align: "left", Order: 2, Visible: true, Sortable: true},
		{Keyword: "keyword1", Label: "Loại yêu cầu", Format: "text", WidthPx: 120, Align: "center", Order: 0, Visible: true, Sortable: true, Searchable: true},
	})
	if err != nil {
		t.Fatalf("expected valid items, got err: %v", err)
	}
	if len(items) != 2 {
		t.Fatalf("expected 2 items, got %d", len(items))
	}
	if items[0].Keyword != "keyword1" || items[0].Format != "TEXT" || items[0].Align != "CENTER" {
		t.Fatalf("unexpected first item after normalization/sort: %+v", items[0])
	}
	if items[1].Keyword != "createdAt" || items[1].Format != "DATETIME" || items[1].Align != "LEFT" {
		t.Fatalf("unexpected second item: %+v", items[1])
	}

	// Duplicate keyword (case-insensitive) must fail closed
	if _, err := normalizeAndValidateKeywordItems([]KeywordProfileItem{
		{Keyword: "keyword1", Label: "A", Format: "TEXT", WidthPx: 100, Align: "LEFT"},
		{Keyword: "Keyword1", Label: "B", Format: "TEXT", WidthPx: 100, Align: "LEFT"},
	}); err == nil {
		t.Fatal("expected duplicate keyword to be rejected")
	}

	// Invalid SQL-injection-like keyword key must fail closed
	if _, err := normalizeAndValidateKeywordItems([]KeywordProfileItem{
		{Keyword: "keyword1; DROP TABLE work_items", Label: "Bad", Format: "TEXT", WidthPx: 100, Align: "LEFT"},
	}); err == nil {
		t.Fatal("expected invalid keyword key to be rejected")
	}

	// Invalid format must fail closed
	if _, err := normalizeAndValidateKeywordItems([]KeywordProfileItem{
		{Keyword: "keyword1", Label: "Bad", Format: "UNKNOWN", WidthPx: 100, Align: "LEFT"},
	}); err == nil {
		t.Fatal("expected invalid format to be rejected")
	}
}

func TestAppendProcessKeyWarning(t *testing.T) {
	xmlMatch := `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="loan_approval" isExecutable="true"/></bpmn:definitions>`
	if diags := appendProcessKeyWarning(nil, "loan_approval", xmlMatch); len(diags) != 0 {
		t.Fatalf("expected no warning on matching key, got %+v", diags)
	}

	xmlMismatch := `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="other_key" isExecutable="true"/></bpmn:definitions>`
	diags := appendProcessKeyWarning(nil, "loan_approval", xmlMismatch)
	if len(diags) != 1 || diags[0].Severity != "WARNING" || diags[0].Code != "AUTHORING_PROCESS_KEY_MISMATCH" {
		t.Fatalf("expected AUTHORING_PROCESS_KEY_MISMATCH warning, got %+v", diags)
	}
}
