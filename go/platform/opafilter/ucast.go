package opafilter

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
)

const (
	// AcceptUCASTAll requests OPA/EOPA Compile API UCAST AST + column masks in a single call.
	AcceptUCASTAll = "application/vnd.opa.ucast.all+json"
	// AcceptMultitarget requests OPA/EOPA Compile API multitarget response.
	AcceptMultitarget = "application/vnd.opa.multitarget+json"
)

var (
	// ErrSortOnMaskedColumn blocks Order-By Oracle attacks attempting to infer masked values via sorting.
	ErrSortOnMaskedColumn = errors.New("opafilter: sorting on an OPA-masked column is forbidden")
	// ErrUnsupportedUCAST indicates an unrecognized or malformed UCAST node (fail-closed).
	ErrUnsupportedUCAST = errors.New("opafilter: unsupported UCAST AST node")
)

// UCASTNode models the portable UCAST intermediate representation returned by OPA Compile API.
type UCASTNode struct {
	Type     string      `json:"type"`               // "compound" | "field"
	Operator string      `json:"operator"`           // "and" | "or" | "not" | "eq" | "ne" | "gt" | "gte" | "lt" | "lte" | "in" | "contains" | "in_subtree_of"
	Field    string      `json:"field,omitempty"`    // e.g. "task_projections.org_unit_id" or "org_unit_id"
	Value    any         `json:"value,omitempty"`    // scalar, slice, or []UCASTNode when Type == "compound"
}

// UCASTCompileOptions controls dual-backend compilation from OPA UCAST AST.
type UCASTCompileOptions struct {
	PolicyPath       string // e.g. "tasklist/include"
	TableAlias       string // e.g. "task_projections"
	UseUUIDClosure   bool   // true for uuid tenant_id/ancestor_id columns, false for text
	OpenSearchPathField     string // e.g. "org_unit_path" (path_hierarchy)
	OpenSearchAncestorField string // e.g. "org_ancestor_ids" (keyword[])
}

// UCASTCompileResult holds both PostgreSQL SQL and OpenSearch bool.filter outputs plus OPA column masks.
type UCASTCompileResult struct {
	Decision         DecisionKind
	WhereSQL         string
	Args             []any
	OpenSearchFilter map[string]any
	Masks            map[string]FieldMask
}

// CompileUCAST calls POST /v1/compile/{policyPath} with Accept: application/vnd.opa.ucast.all+json
// and compiles the returned UCAST AST to both PostgreSQL parameterized SQL (with org_unit_closure EXISTS)
// and OpenSearch Filter Context DSL. Always fails closed on transport or schema errors.
func (c *Client) CompileUCAST(
	ctx context.Context,
	opts UCASTCompileOptions,
	input map[string]any,
	startArgIndex int,
) (UCASTCompileResult, error) {
	if strings.TrimSpace(opts.PolicyPath) == "" {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: empty policy path", ErrOPAUnavailable)
	}
	if startArgIndex < 1 {
		startArgIndex = 1
	}

	payload, err := json.Marshal(map[string]any{"input": input})
	if err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	endpoint := c.baseURL + "/v1/compile/" + strings.TrimLeft(opts.PolicyPath, "/")
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(payload))
	if err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	httpReq.Header.Set("Accept", AcceptUCASTAll)

	resp, err := c.http.Do(httpReq)
	if err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: HTTP %d", ErrOPAUnavailable, resp.StatusCode)
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 2<<20))
	if err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}

	var envelope struct {
		Result struct {
			Query json.RawMessage                  `json:"query"`
			Masks map[string]map[string]FieldMask  `json:"masks"`
		} `json:"result"`
	}
	if err := json.Unmarshal(raw, &envelope); err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: malformed ucast json: %v", ErrOPAUnavailable, err)
	}

	masks := extractTableMasks(envelope.Result.Masks, opts.TableAlias)

	trimmedQuery := bytes.TrimSpace(envelope.Result.Query)
	// OPA UCAST convention: absent/null query means Unconditional Deny; empty object {} means Unconditional Allow.
	if len(trimmedQuery) == 0 || string(trimmedQuery) == "null" {
		return UCASTCompileResult{Decision: UnconditionalDeny, Masks: masks}, nil
	}
	if string(trimmedQuery) == "{}" {
		return UCASTCompileResult{
			Decision:         UnconditionalAllow,
			WhereSQL:         "",
			OpenSearchFilter: map[string]any{"match_all": map[string]any{}},
			Masks:            masks,
		}, nil
	}

	var root UCASTNode
	if err := json.Unmarshal(trimmedQuery, &root); err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny, Masks: masks}, fmt.Errorf("%w: %v", ErrUnsupportedUCAST, err)
	}

	return c.CompileUCASTNode(root, opts, masks, startArgIndex)
}

// CompileUCASTNode compiles a parsed UCAST AST into PostgreSQL SQL and OpenSearch bool.filter.
func (c *Client) CompileUCASTNode(
	root UCASTNode,
	opts UCASTCompileOptions,
	masks map[string]FieldMask,
	startArgIndex int,
) (UCASTCompileResult, error) {
	if startArgIndex < 1 {
		startArgIndex = 1
	}
	argIdx := startArgIndex
	var args []any
	whereSQL, err := c.compileNodeSQL(root, opts, &argIdx, &args)
	if err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny, Masks: masks}, err
	}
	osFilter, err := c.compileNodeOpenSearch(root, opts)
	if err != nil {
		return UCASTCompileResult{Decision: UnconditionalDeny, Masks: masks}, err
	}
	return UCASTCompileResult{
		Decision:         ConditionalAllow,
		WhereSQL:         whereSQL,
		Args:             args,
		OpenSearchFilter: osFilter,
		Masks:            masks,
	}, nil
}

func (c *Client) compileNodeSQL(node UCASTNode, opts UCASTCompileOptions, argIdx *int, args *[]any) (string, error) {
	switch strings.ToLower(strings.TrimSpace(node.Type)) {
	case "compound":
		children, err := decodeUCASTChildren(node.Value)
		if err != nil {
			return "", err
		}
		op := strings.ToLower(strings.TrimSpace(node.Operator))
		switch op {
		case "and", "or":
			if len(children) == 0 {
				return "", fmt.Errorf("%w: empty compound %s", ErrUnsupportedUCAST, op)
			}
			joiner := " AND "
			if op == "or" {
				joiner = " OR "
			}
			parts := make([]string, 0, len(children))
			for _, child := range children {
				part, err := c.compileNodeSQL(child, opts, argIdx, args)
				if err != nil {
					return "", err
				}
				parts = append(parts, part)
			}
			return "(" + strings.Join(parts, joiner) + ")", nil
		case "not":
			if len(children) != 1 {
				return "", fmt.Errorf("%w: not requires 1 child", ErrUnsupportedUCAST)
			}
			inner, err := c.compileNodeSQL(children[0], opts, argIdx, args)
			if err != nil {
				return "", err
			}
			return "(NOT " + inner + ")", nil
		default:
			return "", fmt.Errorf("%w: compound operator %q", ErrUnsupportedUCAST, node.Operator)
		}

	case "field":
		fieldKey := stripTableAlias(node.Field, opts.TableAlias)
		sqlCol, allowed := c.allowedColumns[fieldKey]
		if !allowed {
			return "", fmt.Errorf("%w: %s", ErrDisallowedField, fieldKey)
		}
		op := strings.ToLower(strings.TrimSpace(node.Operator))
		switch op {
		case "eq", "equal":
			idx := *argIdx
			*argIdx++
			*args = append(*args, node.Value)
			return fmt.Sprintf("%s = $%d", sqlCol, idx), nil
		case "ne", "neq":
			idx := *argIdx
			*argIdx++
			*args = append(*args, node.Value)
			return fmt.Sprintf("%s <> $%d", sqlCol, idx), nil
		case "gt", "gte", "lt", "lte":
			sqlOp := map[string]string{"gt": ">", "gte": ">=", "lt": "<", "lte": "<="}[op]
			idx := *argIdx
			*argIdx++
			*args = append(*args, node.Value)
			return fmt.Sprintf("%s %s $%d", sqlCol, sqlOp, idx), nil
		case "in":
			vals, err := toStringSlice(node.Value)
			if err != nil || len(vals) == 0 {
				return "FALSE", nil
			}
			idx := *argIdx
			*argIdx++
			*args = append(*args, vals)
			return fmt.Sprintf("%s = ANY($%d::text[])", sqlCol, idx), nil
		case "contains":
			idx := *argIdx
			*argIdx++
			*args = append(*args, node.Value)
			return fmt.Sprintf("$%d = ANY(%s)", idx, sqlCol), nil
		case "in_subtree_of", "org_subtree_match":
			ancestors, err := toStringSlice(node.Value)
			if err != nil || len(ancestors) == 0 {
				return "FALSE", nil
			}
			idx := *argIdx
			*argIdx++
			*args = append(*args, ancestors)
			if opts.UseUUIDClosure {
				return fmt.Sprintf(
					"EXISTS (SELECT 1 FROM org_unit_closure ouc WHERE ouc.tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid AND ouc.ancestor_id = ANY($%d::uuid[]) AND ouc.descendant_id = %s)",
					idx, sqlCol,
				), nil
			}
			return fmt.Sprintf(
				"EXISTS (SELECT 1 FROM org_unit_closure ouc WHERE ouc.tenant_id = NULLIF(current_setting('app.current_tenant', true), '') AND ouc.ancestor_id = ANY($%d::text[]) AND ouc.descendant_id = %s)",
				idx, sqlCol,
			), nil
		default:
			return "", fmt.Errorf("%w: field operator %q", ErrUnsupportedUCAST, node.Operator)
		}

	default:
		return "", fmt.Errorf("%w: node type %q", ErrUnsupportedUCAST, node.Type)
	}
}

func (c *Client) compileNodeOpenSearch(node UCASTNode, opts UCASTCompileOptions) (map[string]any, error) {
	switch strings.ToLower(strings.TrimSpace(node.Type)) {
	case "compound":
		children, err := decodeUCASTChildren(node.Value)
		if err != nil {
			return nil, err
		}
		op := strings.ToLower(strings.TrimSpace(node.Operator))
		switch op {
		case "and":
			filters := make([]any, 0, len(children))
			for _, child := range children {
				clause, err := c.compileNodeOpenSearch(child, opts)
				if err != nil {
					return nil, err
				}
				filters = append(filters, clause)
			}
			return map[string]any{"bool": map[string]any{"filter": filters}}, nil
		case "or":
			should := make([]any, 0, len(children))
			for _, child := range children {
				clause, err := c.compileNodeOpenSearch(child, opts)
				if err != nil {
					return nil, err
				}
				should = append(should, clause)
			}
			return map[string]any{"bool": map[string]any{"should": should, "minimum_should_match": 1}}, nil
		case "not":
			if len(children) != 1 {
				return nil, fmt.Errorf("%w: not requires 1 child", ErrUnsupportedUCAST)
			}
			inner, err := c.compileNodeOpenSearch(children[0], opts)
			if err != nil {
				return nil, err
			}
			return map[string]any{"bool": map[string]any{"must_not": []any{inner}}}, nil
		default:
			return nil, fmt.Errorf("%w: compound operator %q", ErrUnsupportedUCAST, node.Operator)
		}

	case "field":
		fieldKey := stripTableAlias(node.Field, opts.TableAlias)
		if _, allowed := c.allowedColumns[fieldKey]; !allowed {
			return nil, fmt.Errorf("%w: %s", ErrDisallowedField, fieldKey)
		}
		op := strings.ToLower(strings.TrimSpace(node.Operator))
		switch op {
		case "eq", "equal", "contains":
			return map[string]any{"term": map[string]any{fieldKey: node.Value}}, nil
		case "ne", "neq":
			return map[string]any{"bool": map[string]any{"must_not": []any{map[string]any{"term": map[string]any{fieldKey: node.Value}}}}}, nil
		case "gt", "gte", "lt", "lte":
			return map[string]any{"range": map[string]any{fieldKey: map[string]any{op: node.Value}}}, nil
		case "in":
			vals, err := toStringSlice(node.Value)
			if err != nil || len(vals) == 0 {
				return map[string]any{"match_none": map[string]any{}}, nil
			}
			return map[string]any{"terms": map[string]any{fieldKey: vals}}, nil
		case "in_subtree_of", "org_subtree_match":
			ancestors, err := toStringSlice(node.Value)
			if err != nil || len(ancestors) == 0 {
				return map[string]any{"match_none": map[string]any{}}, nil
			}
			targetField := opts.OpenSearchAncestorField
			if targetField == "" {
				targetField = opts.OpenSearchPathField
			}
			if targetField == "" {
				targetField = "org_ancestor_ids"
			}
			return map[string]any{"terms": map[string]any{targetField: ancestors}}, nil
		default:
			return nil, fmt.Errorf("%w: field operator %q", ErrUnsupportedUCAST, node.Operator)
		}

	default:
		return nil, fmt.Errorf("%w: node type %q", ErrUnsupportedUCAST, node.Type)
	}
}

// IsColumnMasked returns true when a field is currently redacted by OPA Column Masks or Default-Deny sensitive rules.
func IsColumnMasked(field string, masks map[string]FieldMask) bool {
	if m, exists := masks[field]; exists {
		return m.Replace != nil
	}
	_, sensitive := DefaultSensitiveFields[field]
	return sensitive
}

// ValidateSortColumn enforces both the SQL column allowlist AND blocks sorting on masked columns (Order-By Oracle prevention).
func (c *Client) ValidateSortColumn(field string, masks map[string]FieldMask) (string, error) {
	sqlCol, allowed := c.allowedColumns[field]
	if !allowed {
		return "", fmt.Errorf("%w: %s", ErrDisallowedField, field)
	}
	if IsColumnMasked(field, masks) {
		return "", fmt.Errorf("%w: %s", ErrSortOnMaskedColumn, field)
	}
	return sqlCol, nil
}

func extractTableMasks(all map[string]map[string]FieldMask, tableAlias string) map[string]FieldMask {
	if len(all) == 0 {
		return map[string]FieldMask{}
	}
	if tableAlias != "" && all[tableAlias] != nil {
		return all[tableAlias]
	}
	for _, tableMasks := range all {
		return tableMasks
	}
	return map[string]FieldMask{}
}

func stripTableAlias(field, tableAlias string) string {
	trimmed := strings.TrimSpace(field)
	if tableAlias != "" {
		prefix := tableAlias + "."
		if strings.HasPrefix(trimmed, prefix) {
			return strings.TrimPrefix(trimmed, prefix)
		}
	}
	if idx := strings.LastIndex(trimmed, "."); idx >= 0 && idx+1 < len(trimmed) {
		return trimmed[idx+1:]
	}
	return trimmed
}

func decodeUCASTChildren(raw any) ([]UCASTNode, error) {
	b, err := json.Marshal(raw)
	if err != nil {
		return nil, fmt.Errorf("%w: %v", ErrUnsupportedUCAST, err)
	}
	var children []UCASTNode
	if err := json.Unmarshal(b, &children); err != nil {
		return nil, fmt.Errorf("%w: %v", ErrUnsupportedUCAST, err)
	}
	return children, nil
}

func toStringSlice(raw any) ([]string, error) {
	switch v := raw.(type) {
	case []string:
		return v, nil
	case string:
		if strings.TrimSpace(v) == "" {
			return nil, nil
		}
		return []string{v}, nil
	case []any:
		out := make([]string, 0, len(v))
		for _, item := range v {
			s, ok := item.(string)
			if !ok {
				return nil, fmt.Errorf("%w: non-string slice element", ErrUnsupportedUCAST)
			}
			if strings.TrimSpace(s) != "" {
				out = append(out, s)
			}
		}
		return out, nil
	default:
		return nil, fmt.Errorf("%w: expected string slice", ErrUnsupportedUCAST)
	}
}
