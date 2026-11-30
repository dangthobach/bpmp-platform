package decision

import (
	"encoding/xml"
	"errors"
	"fmt"
	"strconv"
	"strings"
)

var (
	ErrInvalidDMN     = errors.New("invalid DMN definition")
	ErrUniqueConflict = errors.New("UNIQUE hit policy matched multiple rules")
)

type CompiledDecision struct {
	ID        string
	Name      string
	HitPolicy string // UNIQUE | FIRST | COLLECT
	Inputs    []string
	Outputs   []string
	Rules     []CompiledRule
}

type CompiledRule struct {
	ID           string
	InputTests   []string
	OutputValues []string
}

type dmnDefinitions struct {
	Decisions []dmnDecision `xml:"decision"`
}

type dmnDecision struct {
	ID    string        `xml:"id,attr"`
	Name  string        `xml:"name,attr"`
	Table *dmnTable     `xml:"decisionTable"`
}

type dmnTable struct {
	HitPolicy string      `xml:"hitPolicy,attr"`
	Inputs    []dmnInput  `xml:"input"`
	Outputs   []dmnOutput `xml:"output"`
	Rules     []dmnRule   `xml:"rule"`
}

type dmnInput struct {
	Label string `xml:"label,attr"`
	Expr  struct {
		Text string `xml:"text"`
	} `xml:"inputExpression"`
}

type dmnOutput struct {
	Name  string `xml:"name,attr"`
	Label string `xml:"label,attr"`
}

type dmnRule struct {
	ID            string     `xml:"id,attr"`
	InputEntries  []dmnEntry `xml:"inputEntry"`
	OutputEntries []dmnEntry `xml:"outputEntry"`
}

type dmnEntry struct {
	Text string `xml:"text"`
}

// CompileDMN parses a DMN XML document into an immutable in-memory CompiledDecision
// suitable for sub-millisecond hot-deployed evaluation.
func CompileDMN(dmnXML string) (*CompiledDecision, error) {
	var defs dmnDefinitions
	if err := xml.Unmarshal([]byte(dmnXML), &defs); err != nil {
		return nil, fmt.Errorf("%w: %v", ErrInvalidDMN, err)
	}
	for _, dec := range defs.Decisions {
		if dec.Table == nil {
			continue
		}
		hp := strings.ToUpper(strings.TrimSpace(dec.Table.HitPolicy))
		if hp == "" {
			hp = "UNIQUE"
		}
		if hp != "UNIQUE" && hp != "FIRST" && hp != "COLLECT" {
			return nil, fmt.Errorf("%w: unsupported hitPolicy %q", ErrInvalidDMN, hp)
		}
		inputs := make([]string, len(dec.Table.Inputs))
		for i, in := range dec.Table.Inputs {
			name := strings.TrimSpace(in.Expr.Text)
			if name == "" {
				name = strings.TrimSpace(in.Label)
			}
			if name == "" {
				return nil, fmt.Errorf("%w: input[%d] missing expression text", ErrInvalidDMN, i)
			}
			inputs[i] = name
		}
		outputs := make([]string, len(dec.Table.Outputs))
		for i, out := range dec.Table.Outputs {
			name := strings.TrimSpace(out.Name)
			if name == "" {
				name = strings.TrimSpace(out.Label)
			}
			if name == "" {
				return nil, fmt.Errorf("%w: output[%d] missing name", ErrInvalidDMN, i)
			}
			outputs[i] = name
		}
		rules := make([]CompiledRule, len(dec.Table.Rules))
		for i, r := range dec.Table.Rules {
			if len(r.InputEntries) != len(inputs) || len(r.OutputEntries) != len(outputs) {
				return nil, fmt.Errorf("%w: rule %q entry count mismatch", ErrInvalidDMN, r.ID)
			}
			inTests := make([]string, len(r.InputEntries))
			for j, ie := range r.InputEntries {
				inTests[j] = strings.TrimSpace(ie.Text)
			}
			outVals := make([]string, len(r.OutputEntries))
			for j, oe := range r.OutputEntries {
				outVals[j] = strings.TrimSpace(oe.Text)
			}
			rules[i] = CompiledRule{ID: r.ID, InputTests: inTests, OutputValues: outVals}
		}
		return &CompiledDecision{
			ID:        dec.ID,
			Name:      dec.Name,
			HitPolicy: hp,
			Inputs:    inputs,
			Outputs:   outputs,
			Rules:     rules,
		}, nil
	}
	return nil, fmt.Errorf("%w: no decisionTable found", ErrInvalidDMN)
}

// Evaluate executes the compiled DMN table against `input`.
// For UNIQUE and FIRST, returns a single map[string]any (empty map if no rule matched).
// For COLLECT, returns {"results": []map[string]any}.
func (c *CompiledDecision) Evaluate(input map[string]any) (map[string]any, []string, error) {
	var matched []map[string]any
	var matchedIDs []string
	for _, rule := range c.Rules {
		ok := true
		for i, expr := range rule.InputTests {
			val := input[c.Inputs[i]]
			if !evalUnaryTest(expr, val) {
				ok = false
				break
			}
		}
		if !ok {
			continue
		}
		row := make(map[string]any, len(c.Outputs))
		for i, outName := range c.Outputs {
			row[outName] = parseLiteral(rule.OutputValues[i])
		}
		matched = append(matched, row)
		matchedIDs = append(matchedIDs, rule.ID)
		if c.HitPolicy == "FIRST" {
			return row, matchedIDs, nil
		}
	}

	switch c.HitPolicy {
	case "UNIQUE":
		if len(matched) > 1 {
			return nil, matchedIDs, ErrUniqueConflict
		}
		if len(matched) == 0 {
			return map[string]any{}, nil, nil
		}
		return matched[0], matchedIDs, nil
	case "FIRST":
		return map[string]any{}, nil, nil
	case "COLLECT":
		return map[string]any{"results": matched}, matchedIDs, nil
	default:
		return nil, nil, fmt.Errorf("%w: unsupported hitPolicy %q", ErrInvalidDMN, c.HitPolicy)
	}
}

func evalUnaryTest(expr string, val any) bool {
	trimmed := strings.TrimSpace(expr)
	if trimmed == "" || trimmed == "-" {
		return true
	}
	// Comma-separated disjunction: "A", "B"
	if strings.Contains(trimmed, ",") && !strings.HasPrefix(trimmed, "[") && !strings.HasPrefix(trimmed, "(") {
		for _, part := range strings.Split(trimmed, ",") {
			if evalUnaryTest(part, val) {
				return true
			}
		}
		return false
	}
	// Range: [a..b], (a..b], [a..b), (a..b)
	if (strings.HasPrefix(trimmed, "[") || strings.HasPrefix(trimmed, "(")) &&
		(strings.HasSuffix(trimmed, "]") || strings.HasSuffix(trimmed, ")")) &&
		strings.Contains(trimmed, "..") {
		num, ok := toFloat(val)
		if !ok {
			return false
		}
		incLow := strings.HasPrefix(trimmed, "[")
		incHigh := strings.HasSuffix(trimmed, "]")
		bounds := strings.Split(trimmed[1:len(trimmed)-1], "..")
		if len(bounds) != 2 {
			return false
		}
		low, err1 := strconv.ParseFloat(strings.TrimSpace(bounds[0]), 64)
		high, err2 := strconv.ParseFloat(strings.TrimSpace(bounds[1]), 64)
		if err1 != nil || err2 != nil {
			return false
		}
		lowOK := (incLow && num >= low) || (!incLow && num > low)
		highOK := (incHigh && num <= high) || (!incHigh && num < high)
		return lowOK && highOK
	}
	// Comparisons: >=, <=, >, <
	for _, op := range []string{">=", "<=", ">", "<"} {
		if strings.HasPrefix(trimmed, op) {
			num, ok := toFloat(val)
			if !ok {
				return false
			}
			target, err := strconv.ParseFloat(strings.TrimSpace(strings.TrimPrefix(trimmed, op)), 64)
			if err != nil {
				return false
			}
			switch op {
			case ">=":
				return num >= target
			case "<=":
				return num <= target
			case ">":
				return num > target
			case "<":
				return num < target
			}
		}
	}
	// Exact literal match (string, bool, number)
	lit := parseLiteral(trimmed)
	if f1, ok1 := toFloat(val); ok1 {
		if f2, ok2 := toFloat(lit); ok2 {
			return f1 == f2
		}
	}
	return fmt.Sprint(val) == fmt.Sprint(lit)
}

func parseLiteral(raw string) any {
	s := strings.TrimSpace(raw)
	if len(s) >= 2 && ((s[0] == '"' && s[len(s)-1] == '"') || (s[0] == '\'' && s[len(s)-1] == '\'')) {
		return s[1 : len(s)-1]
	}
	if s == "true" {
		return true
	}
	if s == "false" {
		return false
	}
	if i, err := strconv.ParseInt(s, 10, 64); err == nil {
		return i
	}
	if f, err := strconv.ParseFloat(s, 64); err == nil {
		return f
	}
	return s
}

func toFloat(v any) (float64, bool) {
	switch n := v.(type) {
	case int:
		return float64(n), true
	case int64:
		return float64(n), true
	case float64:
		return n, true
	case float32:
		return float64(n), true
	case string:
		f, err := strconv.ParseFloat(strings.TrimSpace(n), 64)
		return f, err == nil
	default:
		return 0, false
	}
}
