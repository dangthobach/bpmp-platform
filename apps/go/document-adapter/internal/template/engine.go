package template

import (
	"archive/zip"
	"bytes"
	"encoding/xml"
	"errors"
	"fmt"
	htmltmpl "html/template"
	"io"
	"regexp"
	"sort"
	"strings"
)

var (
	ErrInvalidTemplate = errors.New("invalid document template")
	docxTokenPattern   = regexp.MustCompile(`\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}`)
	htmlTokenPattern   = regexp.MustCompile(`\{\{\s*\.([a-zA-Z0-9_.-]+)\s*\}\}`)
)

type TemplateType string

const (
	TypeDOCX    TemplateType = "DOCX"
	TypeHTMLPDF TemplateType = "HTML_PDF"
)

type ValidationResult struct {
	Valid        bool           `json:"valid"`
	Placeholders []string       `json:"placeholders"`
	DataSchema   map[string]any `json:"dataSchema"`
	Errors       []string       `json:"errors,omitempty"`
}

type VersionDiff struct {
	Added   []string `json:"added"`
	Removed []string `json:"removed"`
	Common  []string `json:"common"`
}

// ValidateAndExtract inspects a DOCX (OOXML zip) or HTML template, verifies structural validity,
// extracts placeholder keys, and returns a JSON Schema describing the expected data payload.
func ValidateAndExtract(tType TemplateType, content []byte) ValidationResult {
	if len(content) == 0 {
		return ValidationResult{Valid: false, Errors: []string{"template content is empty"}}
	}
	switch tType {
	case TypeDOCX:
		return validateDOCX(content)
	case TypeHTMLPDF:
		return validateHTML(content)
	default:
		return ValidationResult{Valid: false, Errors: []string{fmt.Sprintf("unsupported template type %q", tType)}}
	}
}

func validateDOCX(content []byte) ValidationResult {
	zr, err := zip.NewReader(bytes.NewReader(content), int64(len(content)))
	if err != nil {
		return ValidationResult{Valid: false, Errors: []string{"corrupt DOCX archive: " + err.Error()}}
	}
	foundDocXML := false
	seen := map[string]struct{}{}
	for _, f := range zr.File {
		if f.Name == "word/document.xml" {
			foundDocXML = true
		}
		if !isWordXMLPart(f.Name) {
			continue
		}
		rc, openErr := f.Open()
		if openErr != nil {
			return ValidationResult{Valid: false, Errors: []string{"cannot read " + f.Name}}
		}
		partBytes, readErr := io.ReadAll(rc)
		_ = rc.Close()
		if readErr != nil {
			return ValidationResult{Valid: false, Errors: []string{"cannot read " + f.Name}}
		}
		// Verify XML well-formedness
		dec := xml.NewDecoder(bytes.NewReader(partBytes))
		for {
			_, tokErr := dec.Token()
			if errors.Is(tokErr, io.EOF) {
				break
			}
			if tokErr != nil {
				return ValidationResult{Valid: false, Errors: []string{fmt.Sprintf("malformed XML in %s: %v", f.Name, tokErr)}}
			}
		}
		for _, m := range docxTokenPattern.FindAllSubmatch(partBytes, -1) {
			seen[string(m[1])] = struct{}{}
		}
	}
	if !foundDocXML {
		return ValidationResult{Valid: false, Errors: []string{"missing word/document.xml"}}
	}
	placeholders := sortedKeys(seen)
	return ValidationResult{
		Valid:        true,
		Placeholders: placeholders,
		DataSchema:   buildJSONSchema(placeholders),
	}
}

func validateHTML(content []byte) ValidationResult {
	src := string(content)
	if _, err := htmltmpl.New("validate").Parse(src); err != nil {
		return ValidationResult{Valid: false, Errors: []string{"invalid HTML template syntax: " + err.Error()}}
	}
	seen := map[string]struct{}{}
	for _, m := range htmlTokenPattern.FindAllStringSubmatch(src, -1) {
		seen[m[1]] = struct{}{}
	}
	placeholders := sortedKeys(seen)
	return ValidationResult{
		Valid:        true,
		Placeholders: placeholders,
		DataSchema:   buildJSONSchema(placeholders),
	}
}

// RenderDOCX performs pure-Go OOXML placeholder binding with XML escaping across
// word/document.xml, headers, and footers.
func RenderDOCX(templateBytes []byte, data map[string]any) ([]byte, error) {
	zr, err := zip.NewReader(bytes.NewReader(templateBytes), int64(len(templateBytes)))
	if err != nil {
		return nil, fmt.Errorf("%w: %v", ErrInvalidTemplate, err)
	}
	var out bytes.Buffer
	zw := zip.NewWriter(&out)
	for _, f := range zr.File {
		rc, openErr := f.Open()
		if openErr != nil {
			_ = zw.Close()
			return nil, openErr
		}
		raw, readErr := io.ReadAll(rc)
		_ = rc.Close()
		if readErr != nil {
			_ = zw.Close()
			return nil, readErr
		}
		if isWordXMLPart(f.Name) {
			raw = docxTokenPattern.ReplaceAllFunc(raw, func(match []byte) []byte {
				sub := docxTokenPattern.FindSubmatch(match)
				if len(sub) < 2 {
					return match
				}
				val, ok := lookupDotPath(data, string(sub[1]))
				if !ok {
					return match
				}
				var escaped bytes.Buffer
				_ = xml.EscapeText(&escaped, []byte(fmt.Sprint(val)))
				return escaped.Bytes()
			})
		}
		header := f.FileHeader
		w, createErr := zw.CreateHeader(&header)
		if createErr != nil {
			_ = zw.Close()
			return nil, createErr
		}
		if _, writeErr := w.Write(raw); writeErr != nil {
			_ = zw.Close()
			return nil, writeErr
		}
	}
	if err = zw.Close(); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}

// RenderHTML executes a Go html/template safely with auto-escaping.
func RenderHTML(templateBytes []byte, data map[string]any) ([]byte, error) {
	tpl, err := htmltmpl.New("doc").Option("missingkey=zero").Parse(string(templateBytes))
	if err != nil {
		return nil, fmt.Errorf("%w: %v", ErrInvalidTemplate, err)
	}
	var buf bytes.Buffer
	if err = tpl.Execute(&buf, data); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// ComparePlaceholders computes added/removed/common placeholders between two schema placeholder lists.
func ComparePlaceholders(from, to []string) VersionDiff {
	fromSet := make(map[string]struct{}, len(from))
	for _, k := range from {
		fromSet[k] = struct{}{}
	}
	toSet := make(map[string]struct{}, len(to))
	for _, k := range to {
		toSet[k] = struct{}{}
	}
	var diff VersionDiff
	for k := range toSet {
		if _, ok := fromSet[k]; ok {
			diff.Common = append(diff.Common, k)
		} else {
			diff.Added = append(diff.Added, k)
		}
	}
	for k := range fromSet {
		if _, ok := toSet[k]; !ok {
			diff.Removed = append(diff.Removed, k)
		}
	}
	sort.Strings(diff.Added)
	sort.Strings(diff.Removed)
	sort.Strings(diff.Common)
	return diff
}

func isWordXMLPart(name string) bool {
	if name == "word/document.xml" {
		return true
	}
	return strings.HasPrefix(name, "word/header") && strings.HasSuffix(name, ".xml") ||
		strings.HasPrefix(name, "word/footer") && strings.HasSuffix(name, ".xml")
}

func lookupDotPath(data map[string]any, path string) (any, bool) {
	parts := strings.Split(path, ".")
	var current any = data
	for _, p := range parts {
		m, ok := current.(map[string]any)
		if !ok {
			return nil, false
		}
		v, exists := m[p]
		if !exists {
			return nil, false
		}
		current = v
	}
	return current, true
}

func sortedKeys(m map[string]struct{}) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

func buildJSONSchema(placeholders []string) map[string]any {
	props := make(map[string]any, len(placeholders))
	for _, p := range placeholders {
		props[p] = map[string]any{"type": "string"}
	}
	return map[string]any{
		"type":       "object",
		"properties": props,
		"required":   placeholders,
	}
}
