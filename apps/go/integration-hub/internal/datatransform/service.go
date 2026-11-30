package datatransform

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"sort"
	"strings"
	"sync"
	"time"
)

type ErrorCode string

const (
	CodeInvalidRequest       ErrorCode = "INVALID_REQUEST_STRUCTURE"
	CodeAccessDenied         ErrorCode = "ACCESS_DENIED"
	CodeProcedureBusy        ErrorCode = "PROCEDURE_BUSY"
	CodeProcedureTimeout     ErrorCode = "PROCEDURE_TIMEOUT"
	CodeProcedureBusinessErr ErrorCode = "PROCEDURE_BUSINESS_ERROR"
	CodeDatasourceUnavail    ErrorCode = "DATASOURCE_UNAVAILABLE"
	CodeDatabaseError        ErrorCode = "DATABASE_ERROR"
)

type APIError struct {
	HTTPStatus int
	Code       ErrorCode
	Message    string
	Procedure  string
	Retryable  bool
	RetryAfter int
	Errors     []string
}

func (e *APIError) Error() string { return fmt.Sprintf("%s: %s", e.Code, e.Message) }

type DatasourceConfig struct {
	ID              string `json:"id"`
	TenantID        string `json:"tenantId"`
	SourceKey       string `json:"sourceKey"`
	DBVendor        string `json:"dbVendor"` // POSTGRESQL | SQLSERVER | ORACLE | MYSQL
	DSNTemplate     string `json:"dsnTemplate"`
	SecretRef       string `json:"secretRef"`
	MaxPoolSize     int    `json:"maxPoolSize"`
	MaxConcurrentSP int    `json:"maxConcurrentSp"`
	IsActive        bool   `json:"isActive"`
}

type EntityConfig struct {
	ID              string `json:"id"`
	TenantID        string `json:"tenantId"`
	Alias           string `json:"alias"`
	DatasourceID    string `json:"datasourceId"`
	SchemaName      string `json:"schemaName,omitempty"`
	TableName       string `json:"tableName"`
	CacheTTLSeconds int    `json:"cacheTtlSeconds"`
	IsActive        bool   `json:"isActive"`
}

type EntityPermission struct {
	TenantID         string   `json:"tenantId"`
	ClientID         string   `json:"clientId"`
	EntityAlias      string   `json:"entityAlias"`
	RestrictedFields []string `json:"restrictedFields"`
	CanJoin          bool     `json:"canJoin"`
}

type JoinRule struct {
	TenantID        string `json:"tenantId"`
	ClientID        string `json:"clientId"`
	FromEntityAlias string `json:"fromEntityAlias"`
	ToEntityAlias   string `json:"toEntityAlias"`
	JoinType        string `json:"joinType"` // INNER | LEFT | RIGHT
	IsAllowed       bool   `json:"isAllowed"`
}

type ParamDef struct {
	Name      string `json:"name"`
	Position  int    `json:"position"`
	JDBCType  string `json:"jdbcType"`
	Direction string `json:"direction"` // IN | OUT | INOUT
	Required  bool   `json:"required"`
	MaxLength int    `json:"maxLength,omitempty"`
	Sensitive bool   `json:"sensitive,omitempty"`
}

type StoredProcedureConfig struct {
	ID             string     `json:"id"`
	TenantID       string     `json:"tenantId"`
	Alias          string     `json:"alias"`
	DatasourceID   string     `json:"datasourceId"`
	SchemaName     string     `json:"schemaName,omitempty"`
	ProcedureName  string     `json:"procedureName"`
	RoutineType    string     `json:"routineType"` // PROCEDURE | FUNCTION
	Params         []ParamDef `json:"params"`
	TimeoutSeconds int        `json:"timeoutSeconds"`
	MaxRows        int        `json:"maxRows"`
	Description    string     `json:"description,omitempty"`
	IsActive       bool       `json:"isActive"`
}

type QueryResponse struct {
	Data     []map[string]any `json:"data"`
	Metadata QueryMetadata    `json:"metadata"`
}

type QueryMetadata struct {
	Offset          int   `json:"offset"`
	Limit           int   `json:"limit"`
	ReturnedCount   int   `json:"returned_count"`
	ExecutionTimeMs int64 `json:"execution_time_ms"`
	HasNext         bool  `json:"has_next"`
	HasPrevious     bool  `json:"has_previous"`
	LastKey         any   `json:"last_key"`
	CacheHit        bool  `json:"cache_hit"`
}

type ProcedureResponse struct {
	ResultSets [][]map[string]any `json:"resultSets"`
	OutParams  map[string]any     `json:"outParams"`
	Metadata   ProcedureMetadata  `json:"metadata"`
}

type ProcedureMetadata struct {
	Procedure       string `json:"procedure"`
	ResultSetCount  int    `json:"resultSetCount"`
	RowCounts       []int  `json:"rowCounts"`
	Truncated       bool   `json:"truncated"`
	ExecutionTimeMs int64  `json:"executionTimeMs"`
	RequestID       string `json:"requestId"`
}

type AuditRecord struct {
	ID              string         `json:"id"`
	TenantID        string         `json:"tenantId"`
	RequestID       string         `json:"requestId"`
	ClientID        string         `json:"clientId"`
	EventType       string         `json:"eventType"` // DYNAMIC_QUERY | PROCEDURE_CALL
	TargetAlias     string         `json:"targetAlias"`
	SanitizedParams map[string]any `json:"sanitizedParams"`
	ReturnedRows    int            `json:"returnedRows"`
	ExecutionTimeMs int64          `json:"executionTimeMs"`
	CacheHit        bool           `json:"cacheHit"`
	Status          string         `json:"status"`
	ErrorCode       string         `json:"errorCode,omitempty"`
	OccurredAt      time.Time      `json:"occurredAt"`
}

// Executor abstracts physical database execution for external staging/warehouse datasources.
type Executor interface {
	ExecuteReadOnlySQL(ctx context.Context, ds DatasourceConfig, q TranslatedQuery) ([]map[string]any, error)
	ExecuteProcedure(ctx context.Context, ds DatasourceConfig, sp StoredProcedureConfig, boundParams map[string]any) ([][]map[string]any, map[string]any, error)
}

type cacheEntry struct {
	resp      QueryResponse
	expiresAt time.Time
}

type Service struct {
	mu          sync.RWMutex
	persistence Persistence
	executor    Executor
	datasources map[string]DatasourceConfig      // tenant:sourceID -> ds
	entities    map[string]EntityConfig          // tenant:alias -> entity
	entityPerms map[string]EntityPermission      // tenant:client:alias -> perm
	joinRules   map[string]bool                  // tenant:client:from:to:type -> allowed
	procedures  map[string]StoredProcedureConfig // tenant:alias -> sp
	procPerms   map[string]bool                  // tenant:client:alias -> allowed
	bulkheads   map[string]chan struct{}         // datasourceID -> semaphore
	cache       map[string]cacheEntry
	audit       []AuditRecord
}

func (s *Service) SetPersistence(p Persistence) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.persistence = p
}

func NewService(exec Executor) *Service {
	return &Service{
		executor:    exec,
		datasources: map[string]DatasourceConfig{},
		entities:    map[string]EntityConfig{},
		entityPerms: map[string]EntityPermission{},
		joinRules:   map[string]bool{},
		procedures:  map[string]StoredProcedureConfig{},
		procPerms:   map[string]bool{},
		bulkheads:   map[string]chan struct{}{},
		cache:       map[string]cacheEntry{},
	}
}

func (s *Service) RegisterDatasource(ds DatasourceConfig) error {
	if ds.TenantID == "" || ds.SourceKey == "" || ds.SecretRef == "" {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "tenantId, sourceKey, and secretRef are required"}
	}
	if ds.ID == "" {
		ds.ID = newUUID()
	}
	if ds.MaxPoolSize <= 0 {
		ds.MaxPoolSize = 20
	}
	if ds.MaxConcurrentSP <= 0 || ds.MaxConcurrentSP >= ds.MaxPoolSize {
		ds.MaxConcurrentSP = ds.MaxPoolSize / 2
		if ds.MaxConcurrentSP < 1 {
			ds.MaxConcurrentSP = 1
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.datasources[ds.TenantID+":"+ds.ID] = ds
	s.bulkheads[ds.ID] = make(chan struct{}, ds.MaxConcurrentSP)
	return nil
}

func (s *Service) RegisterEntity(e EntityConfig) error {
	if !identPattern.MatchString(e.Alias) || !routinePattern.MatchString(e.TableName) {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "invalid entity alias or table name"}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.datasources[e.TenantID+":"+e.DatasourceID]; !ok {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "unknown datasourceId"}
	}
	if e.ID == "" {
		e.ID = newUUID()
	}
	s.entities[e.TenantID+":"+e.Alias] = e
	return nil
}

func (s *Service) GrantEntityPermission(p EntityPermission) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.entityPerms[p.TenantID+":"+p.ClientID+":"+p.EntityAlias] = p
}

func (s *Service) SetJoinRule(r JoinRule) {
	s.mu.Lock()
	defer s.mu.Unlock()
	key := r.TenantID + ":" + r.ClientID + ":" + r.FromEntityAlias + ":" + r.ToEntityAlias + ":" + strings.ToUpper(r.JoinType)
	s.joinRules[key] = r.IsAllowed
}

func (s *Service) RegisterProcedure(sp StoredProcedureConfig) error {
	if sp.TenantID == "" || sp.Alias == "" || !routinePattern.MatchString(sp.ProcedureName) {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "invalid procedure alias or routine name"}
	}
	if sp.RoutineType == "" {
		sp.RoutineType = "PROCEDURE"
	}
	if sp.TimeoutSeconds <= 0 {
		sp.TimeoutSeconds = 30
	}
	if sp.TimeoutSeconds > 300 {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "timeoutSeconds exceeds max 300"}
	}
	if sp.MaxRows <= 0 {
		sp.MaxRows = 1000
	}
	if sp.MaxRows > 10000 {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "maxRows exceeds max 10000"}
	}
	// Validate contiguous parameter positions 1..N
	positions := make(map[int]bool, len(sp.Params))
	for _, p := range sp.Params {
		if !identPattern.MatchString(p.Name) {
			return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "invalid param name: " + p.Name}
		}
		if p.Position < 1 || p.Position > len(sp.Params) || positions[p.Position] {
			return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "param positions must be contiguous from 1"}
		}
		positions[p.Position] = true
		dir := p.Direction
		if dir == "" {
			dir = "IN"
		}
		if sp.RoutineType == "FUNCTION" && dir != "IN" {
			return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "FUNCTION cannot have OUT/INOUT params"}
		}
	}

	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.datasources[sp.TenantID+":"+sp.DatasourceID]; !ok {
		return &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "unknown datasourceId"}
	}
	if sp.ID == "" {
		sp.ID = newUUID()
	}
	s.procedures[sp.TenantID+":"+sp.Alias] = sp
	return nil
}

func (s *Service) GrantProcedurePermission(tenantID, clientID, alias string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.procPerms[tenantID+":"+clientID+":"+alias] = true
}

func (s *Service) InvalidateEntityCache(tenantID, entityAlias string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	prefix := tenantID + ":"
	for k := range s.cache {
		if strings.HasPrefix(k, prefix) && strings.Contains(k, ":"+entityAlias+":") {
			delete(s.cache, k)
		}
	}
}

func (s *Service) ExecuteQuery(ctx context.Context, tenantID, clientID, requestID string, req QueryRequest) (QueryResponse, error) {
	start := time.Now()
	if requestID == "" {
		requestID = newUUID()
	}

	s.mu.RLock()
	mainEntity, ok := s.entities[tenantID+":"+req.Entity]
	mainPerm, permOK := s.entityPerms[tenantID+":"+clientID+":"+req.Entity]
	if !ok || !mainEntity.IsActive || !permOK {
		s.mu.RUnlock()
		s.recordAudit(tenantID, requestID, clientID, "DYNAMIC_QUERY", req.Entity, nil, 0, 0, false, "DENIED", string(CodeAccessDenied))
		return QueryResponse{}, &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "client lacks permission for entity"}
	}
	ds, dsOK := s.datasources[tenantID+":"+mainEntity.DatasourceID]
	if !dsOK || !ds.IsActive {
		s.mu.RUnlock()
		return QueryResponse{}, &APIError{HTTPStatus: http.StatusServiceUnavailable, Code: CodeDatasourceUnavail, Message: "datasource unavailable", Retryable: true}
	}

	resolvedTables := map[string]string{req.Entity: qualifiedTable(mainEntity)}
	aliasToEntity := map[string]string{req.Entity: req.Entity}
	if req.Alias != "" {
		aliasToEntity[req.Alias] = req.Entity
	}
	restrictedByEntity := map[string]map[string]bool{req.Entity: toSet(mainPerm.RestrictedFields)}

	if len(req.Joins) > 0 && !mainPerm.CanJoin {
		s.mu.RUnlock()
		return QueryResponse{}, &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "primary entity cannot participate in join"}
	}
	for _, j := range req.Joins {
		je, jOK := s.entities[tenantID+":"+j.Entity]
		jp, jpOK := s.entityPerms[tenantID+":"+clientID+":"+j.Entity]
		if !jOK || !je.IsActive || !jpOK || !jp.CanJoin {
			s.mu.RUnlock()
			return QueryResponse{}, &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "join entity not permitted"}
		}
		if je.DatasourceID != mainEntity.DatasourceID {
			s.mu.RUnlock()
			return QueryResponse{}, &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: "cross-datasource joins are not supported"}
		}
		ruleKey := tenantID + ":" + clientID + ":" + req.Entity + ":" + j.Entity + ":" + strings.ToUpper(j.JoinType)
		if !s.joinRules[ruleKey] {
			s.mu.RUnlock()
			return QueryResponse{}, &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "join rule not allowed"}
		}
		resolvedTables[j.Entity] = qualifiedTable(je)
		aliasToEntity[j.Alias] = j.Entity
		restrictedByEntity[j.Entity] = toSet(jp.RestrictedFields)
	}
	s.mu.RUnlock()

	// Check restricted fields across projection, filters, sort, groupBy, aggregations
	if err := checkRestrictedFields(req, aliasToEntity, restrictedByEntity); err != nil {
		s.recordAudit(tenantID, requestID, clientID, "DYNAMIC_QUERY", req.Entity, nil, 0, 0, false, "DENIED", string(CodeAccessDenied))
		return QueryResponse{}, err
	}

	// Cache lookup per authenticated client
	cacheKey := buildCacheKey(tenantID, clientID, req.Entity, req)
	if mainEntity.CacheTTLSeconds > 0 {
		s.mu.RLock()
		if ce, found := s.cache[cacheKey]; found && time.Now().Before(ce.expiresAt) {
			s.mu.RUnlock()
			resp := ce.resp
			resp.Metadata.CacheHit = true
			s.recordAudit(tenantID, requestID, clientID, "DYNAMIC_QUERY", req.Entity, nil, resp.Metadata.ReturnedCount, time.Since(start).Milliseconds(), true, "SUCCESS", "")
			return resp, nil
		}
		s.mu.RUnlock()
	}

	translated, err := TranslateQuery(req, resolvedTables, ds.ID)
	if err != nil {
		return QueryResponse{}, &APIError{HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest, Message: err.Error()}
	}
	if s.executor == nil {
		return QueryResponse{}, &APIError{HTTPStatus: http.StatusServiceUnavailable, Code: CodeDatasourceUnavail, Message: "query executor not configured", Retryable: true}
	}

	rows, execErr := s.executor.ExecuteReadOnlySQL(ctx, ds, translated)
	elapsed := time.Since(start).Milliseconds()
	if execErr != nil {
		s.recordAudit(tenantID, requestID, clientID, "DYNAMIC_QUERY", req.Entity, nil, 0, elapsed, false, "FAILED", string(CodeDatabaseError))
		return QueryResponse{}, &APIError{HTTPStatus: http.StatusInternalServerError, Code: CodeDatabaseError, Message: "query execution failed"}
	}

	hasNext := false
	if len(rows) > translated.Limit && !(translated.IsAggregate && len(req.GroupBy) == 0) {
		hasNext = true
		rows = rows[:translated.Limit]
	}
	var lastKey any
	if translated.KeysetField != "" && len(rows) > 0 {
		col := translated.KeysetField
		if idx := strings.LastIndex(col, "."); idx >= 0 {
			col = col[idx+1:]
		}
		lastKey = rows[len(rows)-1][col]
	}

	resp := QueryResponse{
		Data: rows,
		Metadata: QueryMetadata{
			Offset:          translated.Offset,
			Limit:           translated.Limit,
			ReturnedCount:   len(rows),
			ExecutionTimeMs: elapsed,
			HasNext:         hasNext,
			HasPrevious:     translated.Offset > 0,
			LastKey:         lastKey,
			CacheHit:        false,
		},
	}
	if mainEntity.CacheTTLSeconds > 0 {
		s.mu.Lock()
		s.cache[cacheKey] = cacheEntry{resp: resp, expiresAt: time.Now().Add(time.Duration(mainEntity.CacheTTLSeconds) * time.Second)}
		s.mu.Unlock()
	}
	s.recordAudit(tenantID, requestID, clientID, "DYNAMIC_QUERY", req.Entity, nil, len(rows), elapsed, false, "SUCCESS", "")
	return resp, nil
}

func (s *Service) ExecuteProcedure(ctx context.Context, tenantID, clientID, requestID, alias string, params map[string]any) (ProcedureResponse, error) {
	start := time.Now()
	if requestID == "" {
		requestID = newUUID()
	}

	s.mu.RLock()
	sp, ok := s.procedures[tenantID+":"+alias]
	allowed := s.procPerms[tenantID+":"+clientID+":"+alias]
	var ds DatasourceConfig
	var dsOK bool
	var sem chan struct{}
	if ok {
		ds, dsOK = s.datasources[tenantID+":"+sp.DatasourceID]
		sem = s.bulkheads[sp.DatasourceID]
	}
	s.mu.RUnlock()

	// Uniform 403 ACCESS_DENIED to prevent alias enumeration
	if !ok || !sp.IsActive || !allowed {
		s.recordAudit(tenantID, requestID, clientID, "PROCEDURE_CALL", alias, nil, 0, 0, false, "DENIED", string(CodeAccessDenied))
		return ProcedureResponse{}, &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "access denied", Procedure: alias}
	}
	if !dsOK || !ds.IsActive || s.executor == nil {
		return ProcedureResponse{}, &APIError{HTTPStatus: http.StatusServiceUnavailable, Code: CodeDatasourceUnavail, Message: "datasource unavailable", Procedure: alias, Retryable: true, RetryAfter: 5}
	}

	// Validate IN/INOUT parameters & build sanitized audit map
	bound, sanitized, valErrs := validateProcedureParams(sp, params)
	if len(valErrs) > 0 {
		return ProcedureResponse{}, &APIError{
			HTTPStatus: http.StatusBadRequest, Code: CodeInvalidRequest,
			Message: "invalid procedure parameters", Procedure: alias, Errors: valErrs,
		}
	}

	// Acquire per-datasource concurrency bulkhead slot (200ms wait)
	if sem != nil {
		select {
		case sem <- struct{}{}:
			defer func() { <-sem }()
		case <-time.After(200 * time.Millisecond):
			return ProcedureResponse{}, &APIError{
				HTTPStatus: http.StatusServiceUnavailable, Code: CodeProcedureBusy,
				Message: "datasource concurrency limit reached", Procedure: alias, Retryable: true, RetryAfter: 2,
			}
		case <-ctx.Done():
			return ProcedureResponse{}, &APIError{
				HTTPStatus: http.StatusGatewayTimeout, Code: CodeProcedureTimeout,
				Message: "request cancelled", Procedure: alias, Retryable: true,
			}
		}
	}

	execCtx, cancel := context.WithTimeout(ctx, time.Duration(sp.TimeoutSeconds)*time.Second)
	defer cancel()

	resultSets, outParams, err := s.executor.ExecuteProcedure(execCtx, ds, sp, bound)
	elapsed := time.Since(start).Milliseconds()
	if err != nil {
		if errors.Is(err, context.DeadlineExceeded) || errors.Is(execCtx.Err(), context.DeadlineExceeded) {
			s.recordAudit(tenantID, requestID, clientID, "PROCEDURE_CALL", alias, sanitized, 0, elapsed, false, "TIMEOUT", string(CodeProcedureTimeout))
			return ProcedureResponse{}, &APIError{
				HTTPStatus: http.StatusGatewayTimeout, Code: CodeProcedureTimeout,
				Message: "procedure execution timed out", Procedure: alias, Retryable: true,
			}
		}
		var apiErr *APIError
		if errors.As(err, &apiErr) {
			apiErr.Procedure = alias
			s.recordAudit(tenantID, requestID, clientID, "PROCEDURE_CALL", alias, sanitized, 0, elapsed, false, "FAILED", string(apiErr.Code))
			return ProcedureResponse{}, apiErr
		}
		s.recordAudit(tenantID, requestID, clientID, "PROCEDURE_CALL", alias, sanitized, 0, elapsed, false, "FAILED", string(CodeDatabaseError))
		return ProcedureResponse{}, &APIError{
			HTTPStatus: http.StatusInternalServerError, Code: CodeDatabaseError,
			Message: "procedure execution failed", Procedure: alias, Retryable: false,
		}
	}

	// Enforce maxRows truncation per result set
	truncated := false
	rowCounts := make([]int, len(resultSets))
	totalRows := 0
	for i := range resultSets {
		if len(resultSets[i]) > sp.MaxRows {
			resultSets[i] = resultSets[i][:sp.MaxRows]
			truncated = true
		}
		rowCounts[i] = len(resultSets[i])
		totalRows += rowCounts[i]
	}
	if outParams == nil {
		outParams = map[string]any{}
	}

	s.recordAudit(tenantID, requestID, clientID, "PROCEDURE_CALL", alias, sanitized, totalRows, elapsed, false, "SUCCESS", "")
	return ProcedureResponse{
		ResultSets: resultSets,
		OutParams:  outParams,
		Metadata: ProcedureMetadata{
			Procedure:       alias,
			ResultSetCount:  len(resultSets),
			RowCounts:       rowCounts,
			Truncated:       truncated,
			ExecutionTimeMs: elapsed,
			RequestID:       requestID,
		},
	}, nil
}

func (s *Service) ListAudit(tenantID string) []AuditRecord {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []AuditRecord
	for _, a := range s.audit {
		if a.TenantID == tenantID {
			out = append(out, a)
		}
	}
	return out
}

func (s *Service) recordAudit(tenantID, reqID, clientID, eventType, alias string, params map[string]any, rows int, elapsed int64, cacheHit bool, status, errCode string) {
	rec := AuditRecord{
		ID: newUUID(), TenantID: tenantID, RequestID: reqID, ClientID: clientID,
		EventType: eventType, TargetAlias: alias, SanitizedParams: params,
		ReturnedRows: rows, ExecutionTimeMs: elapsed, CacheHit: cacheHit,
		Status: status, ErrorCode: errCode, OccurredAt: time.Now().UTC(),
	}
	s.mu.Lock()
	s.audit = append(s.audit, rec)
	p := s.persistence
	s.mu.Unlock()
	if p != nil {
		_ = p.AppendAudit(context.Background(), rec)
	}
}

func validateProcedureParams(sp StoredProcedureConfig, input map[string]any) (bound map[string]any, sanitized map[string]any, errs []string) {
	bound = map[string]any{}
	sanitized = map[string]any{}
	lowerIn := make(map[string]any, len(input))
	defByLower := make(map[string]ParamDef, len(sp.Params))
	for _, p := range sp.Params {
		defByLower[strings.ToLower(p.Name)] = p
	}
	for k, v := range input {
		lk := strings.ToLower(k)
		def, exists := defByLower[lk]
		if !exists {
			errs = append(errs, "unknown parameter: "+k)
			continue
		}
		if strings.EqualFold(def.Direction, "OUT") {
			errs = append(errs, "cannot supply value for OUT parameter: "+def.Name)
			continue
		}
		lowerIn[lk] = v
	}
	for _, p := range sp.Params {
		if strings.EqualFold(p.Direction, "OUT") {
			continue
		}
		v, provided := lowerIn[strings.ToLower(p.Name)]
		if !provided || v == nil {
			if p.Required {
				errs = append(errs, "missing required parameter: "+p.Name)
			}
			continue
		}
		switch typed := v.(type) {
		case map[string]any, []any:
			errs = append(errs, "parameter must be scalar: "+p.Name)
			continue
		case string:
			if p.MaxLength > 0 && len(typed) > p.MaxLength {
				errs = append(errs, fmt.Sprintf("parameter %s exceeds maxLength %d", p.Name, p.MaxLength))
				continue
			}
		}
		bound[p.Name] = v
		if p.Sensitive {
			sanitized[p.Name] = "***"
		} else {
			s := fmt.Sprint(v)
			if len(s) > 200 {
				s = s[:200]
			}
			sanitized[p.Name] = s
		}
	}
	sort.Strings(errs)
	return bound, sanitized, errs
}

func checkRestrictedFields(req QueryRequest, aliasToEntity map[string]string, restricted map[string]map[string]bool) error {
	check := func(field string) error {
		if field == "*" {
			if len(restricted[req.Entity]) > 0 {
				return &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "wildcard * forbidden when entity has restricted fields"}
			}
			return nil
		}
		ent := req.Entity
		col := field
		if idx := strings.Index(field, "."); idx > 0 {
			if mapped, ok := aliasToEntity[field[:idx]]; ok {
				ent = mapped
			}
			col = field[idx+1:]
		}
		if restricted[ent][col] {
			return &APIError{HTTPStatus: http.StatusForbidden, Code: CodeAccessDenied, Message: "access denied to restricted field: " + field}
		}
		return nil
	}
	for _, f := range req.Fields {
		if err := check(f); err != nil {
			return err
		}
	}
	for f := range req.Filters {
		if err := check(f); err != nil {
			return err
		}
	}
	for _, s := range req.Sort {
		if err := check(s.Field); err != nil {
			return err
		}
	}
	for _, g := range req.GroupBy {
		if err := check(g); err != nil {
			return err
		}
	}
	for _, a := range req.Aggregations {
		if a.Field != "*" {
			if err := check(a.Field); err != nil {
				return err
			}
		}
	}
	return nil
}

func qualifiedTable(e EntityConfig) string {
	if e.SchemaName != "" {
		return e.SchemaName + "." + e.TableName
	}
	return e.TableName
}

func toSet(items []string) map[string]bool {
	m := make(map[string]bool, len(items))
	for _, it := range items {
		m[it] = true
	}
	return m
}

func buildCacheKey(tenantID, clientID, entity string, req QueryRequest) string {
	raw, _ := json.Marshal(req)
	sum := sha256.Sum256(raw)
	return tenantID + ":" + clientID + ":" + entity + ":" + hex.EncodeToString(sum[:])
}

func newUUID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
