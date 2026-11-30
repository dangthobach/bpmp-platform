package template

import (
	"archive/zip"
	"bytes"
	"context"
	"io"
	"strings"
	"testing"
)

func buildMinimalDOCX(t *testing.T, documentXML string) []byte {
	t.Helper()
	var buf bytes.Buffer
	zw := zip.NewWriter(&buf)
	w, err := zw.Create("word/document.xml")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = w.Write([]byte(documentXML)); err != nil {
		t.Fatal(err)
	}
	if err = zw.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func readDOCXDocumentXML(t *testing.T, docxBytes []byte) string {
	t.Helper()
	zr, err := zip.NewReader(bytes.NewReader(docxBytes), int64(len(docxBytes)))
	if err != nil {
		t.Fatalf("invalid generated docx zip: %v", err)
	}
	for _, f := range zr.File {
		if f.Name == "word/document.xml" {
			rc, err := f.Open()
			if err != nil {
				t.Fatal(err)
			}
			raw, _ := io.ReadAll(rc)
			_ = rc.Close()
			return string(raw)
		}
	}
	t.Fatal("word/document.xml not found")
	return ""
}

func TestTemplateLifecycle_DOCXUploadComparePublishGenerate(t *testing.T) {
	svc := NewService()
	ctx := context.Background()

	v1Doc := buildMinimalDOCX(t, `<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Hello {{customer.name}} - Contract {{contractNo}}</w:t></w:r></w:p></w:body></w:document>`)
	tpl, v1, err := svc.UploadTemplate(ctx, UploadTemplateRequest{
		TenantID: "t1", ActorID: "admin", Code: "CONTRACT_01", Name: "Loan Contract",
		TemplateType: TypeDOCX, Category: "CONTRACT", FileName: "contract_v1.docx", Content: v1Doc,
	})
	if err != nil {
		t.Fatalf("upload v1: %v", err)
	}
	if tpl.LatestVersionNum != 1 || len(v1.Placeholders) != 2 {
		t.Fatalf("unexpected v1 metadata: tpl=%+v placeholders=%v", tpl, v1.Placeholders)
	}

	v2Doc := buildMinimalDOCX(t, `<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Hello {{customer.name}} - Amount {{amount}}</w:t></w:r></w:p></w:body></w:document>`)
	_, v2, err := svc.UploadTemplate(ctx, UploadTemplateRequest{
		TenantID: "t1", ActorID: "admin", Code: "CONTRACT_01", Name: "Loan Contract",
		TemplateType: TypeDOCX, Category: "CONTRACT", FileName: "contract_v2.docx", Content: v2Doc,
	})
	if err != nil {
		t.Fatalf("upload v2: %v", err)
	}

	diff, err := svc.CompareVersions(ctx, "t1", "CONTRACT_01", 1, 2)
	if err != nil {
		t.Fatalf("compare: %v", err)
	}
	if len(diff.Added) != 1 || diff.Added[0] != "amount" || len(diff.Removed) != 1 || diff.Removed[0] != "contractNo" {
		t.Fatalf("unexpected diff: %+v", diff)
	}

	// Publish v1, then generate with XML-sensitive characters
	if _, err := svc.PublishOrRollback(ctx, "t1", v1.ID, "PUBLISH", "admin", "initial release"); err != nil {
		t.Fatalf("publish v1: %v", err)
	}
	gen, err := svc.Generate(ctx, "t1", "CONTRACT_01", "CLC", map[string]any{
		"customer":   map[string]any{"name": "VPBank & Partners <HCM>"},
		"contractNo": "HD-2026-001",
	})
	if err != nil {
		t.Fatalf("generate v1: %v", err)
	}
	xmlOut := readDOCXDocumentXML(t, gen.Content)
	if !strings.Contains(xmlOut, "VPBank &amp; Partners &lt;HCM&gt;") || !strings.Contains(xmlOut, "HD-2026-001") {
		t.Fatalf("unexpected rendered XML: %s", xmlOut)
	}

	// Publish v2 then rollback to v1
	if _, err := svc.PublishOrRollback(ctx, "t1", v2.ID, "PUBLISH", "admin", "v2"); err != nil {
		t.Fatalf("publish v2: %v", err)
	}
	rel, err := svc.PublishOrRollback(ctx, "t1", v1.ID, "ROLLBACK", "admin", "revert")
	if err != nil || rel.ReleaseSeq != 3 || rel.Action != "ROLLBACK" {
		t.Fatalf("expected release seq 3 rollback, got %+v err=%v", rel, err)
	}

	analytics := svc.GetUsageAnalytics(ctx, "t1")
	if len(analytics) != 1 || analytics[0].RequestCount != 1 || analytics[0].Operation != "GENERATE" {
		t.Fatalf("unexpected analytics: %+v", analytics)
	}
}
