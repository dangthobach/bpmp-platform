package datatransform

import (
	"errors"
	"fmt"
	"regexp"
	"sort"
	"strings"
)

var (
	ErrInvalidQuery = errors.New("invalid query structure")
	ErrAccessDenied = errors.New("access denied")

	identPattern    = regexp.MustCompile(`^[a-zA-Z_][a-zA-Z0-9_]*$`)
	qualIdentRegexp = regexp.MustCompile(`^([a-zA-Z_][a-zA-Z0-9_]*\.)?[a-zA-Z_][a-zA-Z0-9_]*$`)
	routinePattern  = regexp.MustCompile(`^[a-zA-Z0-9_$#.]+$`)
)

const (
	MaxJoinEntities = 5
	MaxGroupBy      = 5
	DefaultLimit    = 20
	MaxLimit        = 1000
)

type FilterSpec struct {
	Operator string `json:"operator"`
	DataType string `json:"dataType,omitempty"`
	Value    any    `json:"value,omitempty"`
}

type JoinSpec struct {
	Entity   string `json:"entity"`
	Alias    string `json:"alias"`
	JoinType string `json:"join_type"` // INNER | LEFT | RIGHT
	On       string `json:"on"`
}

type AggregationSpec struct {
	Function string `json:"function"` // COUNT | MIN | MAX | SUM | AVG
	Field    string `json:"field"`
	Alias    string `json:"alias"`
}

type SortSpec struct {
	Field string `json:"field"`
	Order string `json:"order"` // ASC | DESC
}

type PaginationSpec struct {
	Limit   int `json:"limit,omitempty"`
	Offset  int `json:"offset,omitempty"`
	LastKey any `json:"lastKey,omitempty"`
}

type QueryRequest struct {
	Entity       string                `json:"entity"`
	Alias        string                `json:"alias,omitempty"`
	Fields       []string              `json:"fields,omitempty"`
	Filters      map[string]FilterSpec `json:"filters,omitempty"`
	Joins        []JoinSpec            `json:"joins,omitempty"`
	Aggregations []AggregationSpec     `json:"aggregations,omitempty"`
	GroupBy      []string              `json:"groupBy,omitempty"`
	Sort         []SortSpec            `json:"sort,omitempty"`
	Pagination   *PaginationSpec       `json:"pagination,omitempty"`
}

type TranslatedQuery struct {
	SQL          string
	Args         []any
	Limit        int
	Offset       int
	KeysetField  string
	IsAggregate  bool
	DatasourceID string
}

// TranslateQuery converts a validated, authorized QueryRequest into a read-only parameterized SQL
// statement using positional placeholders ($1, $2, ...) with N+1 limit for has_next detection.
func TranslateQuery(req QueryRequest, resolvedTables map[string]string, datasourceID string) (TranslatedQuery, error) {
	if !identPattern.MatchString(req.Entity) {
		return TranslatedQuery{}, fmt.Errorf("%w: invalid entity alias %q", ErrInvalidQuery, req.Entity)
	}
	mainTable, ok := resolvedTables[req.Entity]
	if !ok {
		return TranslatedQuery{}, fmt.Errorf("%w: unknown entity %q", ErrInvalidQuery, req.Entity)
	}
	if len(req.Joins)+1 > MaxJoinEntities {
		return TranslatedQuery{}, fmt.Errorf("%w: at most %d entities allowed per join query", ErrInvalidQuery, MaxJoinEntities)
	}
	if len(req.GroupBy) > MaxGroupBy {
		return TranslatedQuery{}, fmt.Errorf("%w: at most %d groupBy fields allowed", ErrInvalidQuery, MaxGroupBy)
	}

	isAgg := len(req.Aggregations) > 0
	if isAgg && req.Pagination != nil && req.Pagination.LastKey != nil {
		return TranslatedQuery{}, fmt.Errorf("%w: keyset pagination is not supported for aggregate queries", ErrInvalidQuery)
	}

	limit := DefaultLimit
	offset := 0
	if req.Pagination != nil {
		if req.Pagination.Limit > 0 {
			limit = req.Pagination.Limit
		}
		if limit > MaxLimit {
			return TranslatedQuery{}, fmt.Errorf("%w: limit exceeds maximum %d", ErrInvalidQuery, MaxLimit)
		}
		if req.Pagination.Offset < 0 {
			return TranslatedQuery{}, fmt.Errorf("%w: offset must be >= 0", ErrInvalidQuery)
		}
		offset = req.Pagination.Offset
	}

	// SELECT list
	var selectCols []string
	for _, f := range req.Fields {
		if f == "*" {
			if len(req.Joins) > 0 || isAgg {
				return TranslatedQuery{}, fmt.Errorf("%w: wildcard * only allowed for single-entity non-aggregate queries", ErrInvalidQuery)
			}
			selectCols = append(selectCols, "*")
			continue
		}
		if !qualIdentRegexp.MatchString(f) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid field identifier %q", ErrInvalidQuery, f)
		}
		selectCols = append(selectCols, f)
	}
	for _, agg := range req.Aggregations {
		fn := strings.ToUpper(strings.TrimSpace(agg.Function))
		switch fn {
		case "COUNT", "MIN", "MAX", "SUM", "AVG":
		default:
			return TranslatedQuery{}, fmt.Errorf("%w: unsupported aggregation function %q", ErrInvalidQuery, agg.Function)
		}
		if agg.Field != "*" && !qualIdentRegexp.MatchString(agg.Field) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid aggregation field %q", ErrInvalidQuery, agg.Field)
		}
		if !identPattern.MatchString(agg.Alias) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid aggregation alias %q", ErrInvalidQuery, agg.Alias)
		}
		selectCols = append(selectCols, fmt.Sprintf("%s(%s) AS %s", fn, agg.Field, agg.Alias))
	}
	if len(selectCols) == 0 {
		return TranslatedQuery{}, fmt.Errorf("%w: fields or aggregations are required", ErrInvalidQuery)
	}

	var sb strings.Builder
	sb.WriteString("SELECT ")
	sb.WriteString(strings.Join(selectCols, ", "))
	sb.WriteString(" FROM ")
	sb.WriteString(mainTable)
	if req.Alias != "" {
		if !identPattern.MatchString(req.Alias) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid entity alias %q", ErrInvalidQuery, req.Alias)
		}
		sb.WriteString(" ")
		sb.WriteString(req.Alias)
	}

	// JOIN clauses
	for _, j := range req.Joins {
		jt := strings.ToUpper(strings.TrimSpace(j.JoinType))
		if jt != "INNER" && jt != "LEFT" && jt != "RIGHT" {
			return TranslatedQuery{}, fmt.Errorf("%w: unsupported join_type %q", ErrInvalidQuery, j.JoinType)
		}
		if !identPattern.MatchString(j.Alias) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid join alias %q", ErrInvalidQuery, j.Alias)
		}
		tbl, exists := resolvedTables[j.Entity]
		if !exists {
			return TranslatedQuery{}, fmt.Errorf("%w: unknown join entity %q", ErrInvalidQuery, j.Entity)
		}
		onClause, err := validateJoinOn(j.On)
		if err != nil {
			return TranslatedQuery{}, err
		}
		sb.WriteString(fmt.Sprintf(" %s JOIN %s %s ON %s", jt, tbl, j.Alias, onClause))
	}

	// WHERE clauses (sorted keys for deterministic SQL/cache)
	var whereParts []string
	var args []any
	addArg := func(v any) string {
		args = append(args, v)
		return fmt.Sprintf("$%d", len(args))
	}

	filterKeys := make([]string, 0, len(req.Filters))
	for k := range req.Filters {
		filterKeys = append(filterKeys, k)
	}
	sort.Strings(filterKeys)

	for _, field := range filterKeys {
		if !qualIdentRegexp.MatchString(field) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid filter field %q", ErrInvalidQuery, field)
		}
		spec := req.Filters[field]
		op := strings.ToLower(strings.TrimSpace(spec.Operator))
		switch op {
		case "eq":
			whereParts = append(whereParts, fmt.Sprintf("%s = %s", field, addArg(spec.Value)))
		case "ne":
			whereParts = append(whereParts, fmt.Sprintf("%s <> %s", field, addArg(spec.Value)))
		case "gt":
			whereParts = append(whereParts, fmt.Sprintf("%s > %s", field, addArg(spec.Value)))
		case "gte":
			whereParts = append(whereParts, fmt.Sprintf("%s >= %s", field, addArg(spec.Value)))
		case "lt":
			whereParts = append(whereParts, fmt.Sprintf("%s < %s", field, addArg(spec.Value)))
		case "lte":
			whereParts = append(whereParts, fmt.Sprintf("%s <= %s", field, addArg(spec.Value)))
		case "like":
			whereParts = append(whereParts, fmt.Sprintf("%s LIKE %s", field, addArg(spec.Value)))
		case "is_null":
			whereParts = append(whereParts, fmt.Sprintf("%s IS NULL", field))
		case "is_not_null":
			whereParts = append(whereParts, fmt.Sprintf("%s IS NOT NULL", field))
		case "between":
			vals, ok := toSlice(spec.Value)
			if !ok || len(vals) != 2 {
				return TranslatedQuery{}, fmt.Errorf("%w: between operator requires exactly 2 values", ErrInvalidQuery)
			}
			whereParts = append(whereParts, fmt.Sprintf("%s BETWEEN %s AND %s", field, addArg(vals[0]), addArg(vals[1])))
		case "in", "not_in":
			vals, ok := toSlice(spec.Value)
			if !ok || len(vals) == 0 {
				return TranslatedQuery{}, fmt.Errorf("%w: %s operator requires a non-empty array", ErrInvalidQuery, op)
			}
			placeholders := make([]string, len(vals))
			for i, v := range vals {
				placeholders[i] = addArg(v)
			}
			sqlOp := "IN"
			if op == "not_in" {
				sqlOp = "NOT IN"
			}
			whereParts = append(whereParts, fmt.Sprintf("%s %s (%s)", field, sqlOp, strings.Join(placeholders, ", ")))
		default:
			return TranslatedQuery{}, fmt.Errorf("%w: unsupported filter operator %q", ErrInvalidQuery, spec.Operator)
		}
	}

	// Keyset cursor predicate
	var keysetField string
	if req.Pagination != nil && req.Pagination.LastKey != nil {
		if len(req.Sort) == 0 {
			return TranslatedQuery{}, fmt.Errorf("%w: keyset pagination requires at least one sort field", ErrInvalidQuery)
		}
		keysetField = req.Sort[0].Field
		if !qualIdentRegexp.MatchString(keysetField) {
			return TranslatedQuery{}, fmt.Errorf("%w: invalid keyset sort field %q", ErrInvalidQuery, keysetField)
		}
		cmp := ">"
		if strings.EqualFold(req.Sort[0].Order, "DESC") {
			cmp = "<"
		}
		whereParts = append(whereParts, fmt.Sprintf("%s %s %s", keysetField, cmp, addArg(req.Pagination.LastKey)))
	}

	if len(whereParts) > 0 {
		sb.WriteString(" WHERE ")
		sb.WriteString(strings.Join(whereParts, " AND "))
	}

	// GROUP BY
	if len(req.GroupBy) > 0 {
		for _, gb := range req.GroupBy {
			if !qualIdentRegexp.MatchString(gb) {
				return TranslatedQuery{}, fmt.Errorf("%w: invalid groupBy field %q", ErrInvalidQuery, gb)
			}
		}
		sb.WriteString(" GROUP BY ")
		sb.WriteString(strings.Join(req.GroupBy, ", "))
	}

	// ORDER BY
	if len(req.Sort) > 0 {
		sortParts := make([]string, 0, len(req.Sort))
		for _, s := range req.Sort {
			if !qualIdentRegexp.MatchString(s.Field) {
				return TranslatedQuery{}, fmt.Errorf("%w: invalid sort field %q", ErrInvalidQuery, s.Field)
			}
			dir := strings.ToUpper(strings.TrimSpace(s.Order))
			if dir == "" {
				dir = "ASC"
			}
			if dir != "ASC" && dir != "DESC" {
				return TranslatedQuery{}, fmt.Errorf("%w: invalid sort order %q", ErrInvalidQuery, s.Order)
			}
			sortParts = append(sortParts, s.Field+" "+dir)
		}
		sb.WriteString(" ORDER BY ")
		sb.WriteString(strings.Join(sortParts, ", "))
	}

	// LIMIT / OFFSET (N+1 for has_next, unless aggregate without groupBy)
	if !(isAgg && len(req.GroupBy) == 0) {
		sb.WriteString(fmt.Sprintf(" LIMIT %d", limit+1))
		if keysetField == "" && offset > 0 {
			sb.WriteString(fmt.Sprintf(" OFFSET %d", offset))
		}
	}

	return TranslatedQuery{
		SQL:          sb.String(),
		Args:         args,
		Limit:        limit,
		Offset:       offset,
		KeysetField:  keysetField,
		IsAggregate:  isAgg,
		DatasourceID: datasourceID,
	}, nil
}

func validateJoinOn(on string) (string, error) {
	parts := regexp.MustCompile(`(?i)\s+AND\s+`).Split(strings.TrimSpace(on), -1)
	if len(parts) == 0 {
		return "", fmt.Errorf("%w: join ON condition is empty", ErrInvalidQuery)
	}
	cleaned := make([]string, 0, len(parts))
	for _, p := range parts {
		sides := strings.Split(p, "=")
		if len(sides) != 2 {
			return "", fmt.Errorf("%w: join ON must only compare two qualified fields with =", ErrInvalidQuery)
		}
		lhs := strings.TrimSpace(sides[0])
		rhs := strings.TrimSpace(sides[1])
		if !strings.Contains(lhs, ".") || !strings.Contains(rhs, ".") ||
			!qualIdentRegexp.MatchString(lhs) || !qualIdentRegexp.MatchString(rhs) {
			return "", fmt.Errorf("%w: invalid qualified fields in join ON: %q", ErrInvalidQuery, p)
		}
		cleaned = append(cleaned, lhs+" = "+rhs)
	}
	return strings.Join(cleaned, " AND "), nil
}

func toSlice(v any) ([]any, bool) {
	switch s := v.(type) {
	case []any:
		return s, true
	case []string:
		out := make([]any, len(s))
		for i, item := range s {
			out[i] = item
		}
		return out, true
	default:
		return nil, false
	}
}
