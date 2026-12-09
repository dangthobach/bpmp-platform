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
	"time"
)

// DecisionKind captures the 3 canonical OPA Partial Evaluation outcomes (Authorization.md §3.3).
type DecisionKind int

const (
	// UnconditionalDeny means OPA returned no matching residual queries -> return empty set immediately without SQL.
	UnconditionalDeny DecisionKind = iota
	// UnconditionalAllow means OPA simplified the filter to true ("") -> query within PostgreSQL FORCE RLS boundary.
	UnconditionalAllow
	// ConditionalAllow means OPA returned residual predicates -> append parameterized SQL WHERE clause.
	ConditionalAllow
)

var (
	ErrOPAUnavailable  = errors.New("opafilter: OPA compile endpoint unavailable (fail-closed)")
	ErrDisallowedField = errors.New("opafilter: residual predicate references non-allowlisted SQL column")
)

type CompileResult struct {
	Decision DecisionKind
	WhereSQL string
	Args     []any
	Masks    map[string]FieldMask
}

type FieldMask struct {
	Replace *MaskReplace `json:"replace,omitempty"`
}

type MaskReplace struct {
	Value any `json:"value"`
}

// Client invokes OPA Partial Evaluation (/v1/compile) and Default-Deny Column Masking.
type Client struct {
	baseURL        string
	allowedColumns map[string]string // opa_field -> safe SQL column identifier
	http           *http.Client
}

func NewClient(baseURL string, allowedColumns map[string]string, httpClient *http.Client) *Client {
	if httpClient == nil {
		httpClient = &http.Client{Timeout: 3 * time.Second}
	}
	cols := make(map[string]string, len(allowedColumns))
	for k, v := range allowedColumns {
		cols[k] = v
	}
	return &Client{
		baseURL:        strings.TrimRight(baseURL, "/"),
		allowedColumns: cols,
		http:           httpClient,
	}
}

type CompileRequest struct {
	Query       string         `json:"query"`
	Input       map[string]any `json:"input"`
	Unknowns    []string       `json:"unknowns"`
	MaskRuleURL string         `json:"-"` // optional e.g. "/v1/data/ods/records/filters/masks"
	TableAlias  string         `json:"-"` // e.g. "records" matching input.records.<col>
}

// Compile calls OPA /v1/compile and translates residual predicates into parameterized PostgreSQL WHERE SQL ($1, $2, ...).
// Always fails closed (UnconditionalDeny + error) on transport or translation errors.
func (c *Client) Compile(ctx context.Context, req CompileRequest, startArgIndex int) (CompileResult, error) {
	if startArgIndex < 1 {
		startArgIndex = 1
	}
	body, err := json.Marshal(req)
	if err != nil {
		return CompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, c.baseURL+"/v1/compile", bytes.NewReader(body))
	if err != nil {
		return CompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	httpReq.Header.Set("Accept", "application/json")

	resp, err := c.http.Do(httpReq)
	if err != nil {
		return CompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return CompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: HTTP %d", ErrOPAUnavailable, resp.StatusCode)
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 2<<20))
	if err != nil {
		return CompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}

	var opaResp struct {
		Result struct {
			Queries [][]opaExpr `json:"queries"`
		} `json:"result"`
	}
	if err := json.Unmarshal(raw, &opaResp); err != nil {
		return CompileResult{Decision: UnconditionalDeny}, fmt.Errorf("%w: malformed compile json: %v", ErrOPAUnavailable, err)
	}

	var masks map[string]FieldMask
	if req.MaskRuleURL != "" {
		masks, err = c.fetchMasks(ctx, req.MaskRuleURL, req.Input, req.TableAlias)
		if err != nil {
			return CompileResult{Decision: UnconditionalDeny}, err
		}
	}

	// Case 1: Unconditional Deny (empty queries array)
	if len(opaResp.Result.Queries) == 0 {
		return CompileResult{Decision: UnconditionalDeny, Masks: masks}, nil
	}

	// Case 2: Unconditional Allow (any empty conjunction [] means unconditionally true)
	for _, q := range opaResp.Result.Queries {
		if len(q) == 0 {
			return CompileResult{Decision: UnconditionalAllow, WhereSQL: "", Masks: masks}, nil
		}
	}

	// Case 3: Conditional Allow -> OR across queries, AND across expressions inside each query
	var args []any
	argIdx := startArgIndex
	orClauses := make([]string, 0, len(opaResp.Result.Queries))
	for _, conjunction := range opaResp.Result.Queries {
		andClauses := make([]string, 0, len(conjunction))
		for _, expr := range conjunction {
			clause, boundArgs, translateErr := c.translateExpr(expr, req.TableAlias, argIdx)
			if translateErr != nil {
				return CompileResult{Decision: UnconditionalDeny}, translateErr
			}
			andClauses = append(andClauses, clause)
			args = append(args, boundArgs...)
			argIdx += len(boundArgs)
		}
		orClauses = append(orClauses, "("+strings.Join(andClauses, " AND ")+")")
	}
	return CompileResult{
		Decision: ConditionalAllow,
		WhereSQL: "(" + strings.Join(orClauses, " OR ") + ")",
		Args:     args,
		Masks:    masks,
	}, nil
}

type opaExpr struct {
	Terms json.RawMessage `json:"terms"`
}

type opaTerm struct {
	Type  string          `json:"type"`
	Value json.RawMessage `json:"value"`
}

func (c *Client) translateExpr(expr opaExpr, tableAlias string, argIdx int) (string, []any, error) {
	var terms []opaTerm
	if err := json.Unmarshal(expr.Terms, &terms); err != nil || len(terms) != 3 {
		return "", nil, fmt.Errorf("%w: unsupported residual expression", ErrOPAUnavailable)
	}
	op, err := extractRefName(terms[0])
	if err != nil {
		return "", nil, err
	}
	sqlOp, ok := map[string]string{
		"eq":    "=",
		"equal": "=",
		"neq":   "<>",
		"gt":    ">",
		"gte":   ">=",
		"lt":    "<",
		"lte":   "<=",
	}[op]
	if !ok {
		return "", nil, fmt.Errorf("%w: unsupported operator %q", ErrOPAUnavailable, op)
	}

	col, val, err := c.extractColumnAndValue(terms[1], terms[2], tableAlias)
	if err != nil {
		return "", nil, err
	}
	return fmt.Sprintf("%s %s $%d", col, sqlOp, argIdx), []any{val}, nil
}

func (c *Client) extractColumnAndValue(left, right opaTerm, tableAlias string) (string, any, error) {
	if col, ok := c.extractAllowedColumn(left, tableAlias); ok {
		var val any
		if err := json.Unmarshal(right.Value, &val); err != nil {
			return "", nil, err
		}
		return col, val, nil
	}
	if col, ok := c.extractAllowedColumn(right, tableAlias); ok {
		var val any
		if err := json.Unmarshal(left.Value, &val); err != nil {
			return "", nil, err
		}
		return col, val, nil
	}
	return "", nil, ErrDisallowedField
}

func (c *Client) extractAllowedColumn(term opaTerm, tableAlias string) (string, bool) {
	if term.Type != "ref" {
		return "", false
	}
	var refParts []opaTerm
	if err := json.Unmarshal(term.Value, &refParts); err != nil || len(refParts) < 3 {
		return "", false
	}
	var root, alias, field string
	_ = json.Unmarshal(refParts[0].Value, &root)
	_ = json.Unmarshal(refParts[1].Value, &alias)
	_ = json.Unmarshal(refParts[2].Value, &field)
	if root != "input" || (tableAlias != "" && alias != tableAlias) {
		return "", false
	}
	sqlCol, allowed := c.allowedColumns[field]
	return sqlCol, allowed
}

func extractRefName(term opaTerm) (string, error) {
	if term.Type != "ref" {
		return "", ErrOPAUnavailable
	}
	var refParts []opaTerm
	if err := json.Unmarshal(term.Value, &refParts); err != nil || len(refParts) == 0 {
		return "", ErrOPAUnavailable
	}
	var name string
	if err := json.Unmarshal(refParts[0].Value, &name); err != nil {
		return "", ErrOPAUnavailable
	}
	return name, nil
}

func (c *Client) fetchMasks(ctx context.Context, maskPath string, input map[string]any, tableAlias string) (map[string]FieldMask, error) {
	payload, err := json.Marshal(map[string]any{"input": input})
	if err != nil {
		return nil, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, c.baseURL+maskPath, bytes.NewReader(payload))
	if err != nil {
		return nil, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	httpReq.Header.Set("Content-Type", "application/json")
	resp, err := c.http.Do(httpReq)
	if err != nil {
		return nil, fmt.Errorf("%w: %v", ErrOPAUnavailable, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("%w: mask rule returned HTTP %d", ErrOPAUnavailable, resp.StatusCode)
	}
	var out struct {
		Result map[string]map[string]FieldMask `json:"result"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&out); err != nil {
		return nil, fmt.Errorf("%w: malformed mask json: %v", ErrOPAUnavailable, err)
	}
	if tableAlias != "" && out.Result[tableAlias] != nil {
		return out.Result[tableAlias], nil
	}
	return map[string]FieldMask{}, nil
}

// DefaultSensitiveFields defines fallback Default-Deny masks applied whenever OPA does not
// explicitly unmask a sensitive field with an empty FieldMask{}.
var DefaultSensitiveFields = map[string]any{
	"tax_code":     "***REDACTED***",
	"national_id":  "***REDACTED***",
	"bank_account": "****-****",
	"phone_number": "***-***-****",
}

// ApplyColumnMasks redacts record fields in-place according to Default-Deny semantics:
//   - If masks[field] has Replace != nil -> replace with Replace.Value.
//   - If field is in DefaultSensitiveFields and NOT explicitly present with Replace == nil -> redact by default.
func ApplyColumnMasks(record map[string]any, masks map[string]FieldMask) {
	if record == nil {
		return
	}
	for field := range record {
		if m, exists := masks[field]; exists {
			if m.Replace != nil {
				record[field] = m.Replace.Value
			}
			// Explicit empty FieldMask{} means reveal_pii was granted -> keep original value.
			continue
		}
		if defaultRedacted, sensitive := DefaultSensitiveFields[field]; sensitive {
			record[field] = defaultRedacted
		}
	}
}

// BuildOrgSubtreeExistsPredicate generates a parameterized PostgreSQL EXISTS predicate
// against org_unit_closure instead of inlining large ancestor/descendant ID lists into IN (...).
// Column must be allowlisted in Client.allowedColumns; empty ancestorIDs returns fail-closed "FALSE".
func (c *Client) BuildOrgSubtreeExistsPredicate(opaField string, ancestorIDs []string, argIndex int) (string, []any, error) {
	col, ok := c.allowedColumns[opaField]
	if !ok {
		return "FALSE", nil, fmt.Errorf("%w: %s", ErrDisallowedField, opaField)
	}
	if len(ancestorIDs) == 0 {
		return "FALSE", nil, nil
	}
	if argIndex < 1 {
		argIndex = 1
	}
	sql := fmt.Sprintf(
		"EXISTS (SELECT 1 FROM org_unit_closure ouc WHERE ouc.tenant_id = NULLIF(current_setting('app.current_tenant', true), '')::uuid AND ouc.ancestor_id = ANY($%d::uuid[]) AND ouc.descendant_id = %s)",
		argIndex, col,
	)
	return sql, []any{ancestorIDs}, nil
}
