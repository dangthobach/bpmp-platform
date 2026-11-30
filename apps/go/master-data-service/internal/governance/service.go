package governance

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/csv"
	"errors"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

var (
	ErrNotFound          = errors.New("mdm resource not found")
	ErrInvalidRequest    = errors.New("invalid mdm request")
	ErrSelfApproval      = errors.New("maker cannot approve or reject own change request")
	ErrInvalidTransition = errors.New("invalid change request state transition")
)

type ChangeRequest struct {
	ID          string           `json:"id"`
	TenantID    string           `json:"tenantId"`
	DatasetCode string           `json:"datasetCode"`
	Action      string           `json:"action"` // INSERT | UPDATE | DELETE | BULK_IMPORT
	Records     []map[string]any `json:"records"`
	Status      string           `json:"status"` // DRAFT | PENDING | APPROVED | REJECTED | AUTO_APPROVED
	MakerID     string           `json:"makerId"`
	NoteMaker   string           `json:"noteMaker,omitempty"`
	CheckerID   string           `json:"checkerId,omitempty"`
	NoteChecker string           `json:"noteChecker,omitempty"`
	CreatedAt   time.Time        `json:"createdAt"`
	SubmittedAt *time.Time       `json:"submittedAt,omitempty"`
	DecidedAt   *time.Time       `json:"decidedAt,omitempty"`
}

type SearchCondition struct {
	Field    string `json:"field"`
	Operator string `json:"operator"` // eq | contains | startsWith | gt | lt | between
	Value    any    `json:"value"`
}

type AuditEntry struct {
	ID              string    `json:"id"`
	TenantID        string    `json:"tenantId"`
	DatasetCode     string    `json:"datasetCode"`
	ChangeRequestID string    `json:"changeRequestId"`
	Action          string    `json:"action"`
	MakerID         string    `json:"makerId"`
	CheckerID       string    `json:"checkerId,omitempty"`
	NoteMaker       string    `json:"noteMaker,omitempty"`
	NoteChecker     string    `json:"noteChecker,omitempty"`
	OccurredAt      time.Time `json:"occurredAt"`
}

type Service struct {
	mu             sync.RWMutex
	persistence    Persistence
	makerCheckerOn map[string]bool             // tenant:datasetCode -> bool (default true)
	changeReqs     map[string]ChangeRequest    // id -> ChangeRequest
	liveRecords    map[string][]map[string]any // tenant:datasetCode -> live records
	audit          []AuditEntry
}

func (s *Service) SetPersistence(p Persistence) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.persistence = p
}

func NewService() *Service {
	return &Service{
		makerCheckerOn: map[string]bool{},
		changeReqs:     map[string]ChangeRequest{},
		liveRecords:    map[string][]map[string]any{},
	}
}

func (s *Service) SetMakerChecker(tenantID, datasetCode string, enabled bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.makerCheckerOn[tenantID+":"+datasetCode] = enabled
}

func (s *Service) CreateChangeRequest(tenantID, datasetCode, action, makerID, note string, records []map[string]any) (ChangeRequest, error) {
	if tenantID == "" || datasetCode == "" || makerID == "" || len(records) == 0 {
		return ChangeRequest{}, ErrInvalidRequest
	}
	now := time.Now().UTC()
	s.mu.Lock()
	defer s.mu.Unlock()
	key := tenantID + ":" + datasetCode
	mcEnabled, exists := s.makerCheckerOn[key]
	if !exists {
		mcEnabled = true
	}

	cr := ChangeRequest{
		ID:          newID(),
		TenantID:    tenantID,
		DatasetCode: datasetCode,
		Action:      action,
		Records:     records,
		Status:      "DRAFT",
		MakerID:     makerID,
		NoteMaker:   note,
		CreatedAt:   now,
	}
	if !mcEnabled {
		cr.Status = "AUTO_APPROVED"
		cr.DecidedAt = &now
		s.applyLocked(key, records)
		s.audit = append(s.audit, AuditEntry{
			ID: newID(), TenantID: tenantID, DatasetCode: datasetCode, ChangeRequestID: cr.ID,
			Action: action, MakerID: makerID, NoteMaker: note, OccurredAt: now,
		})
	}
	s.changeReqs[cr.ID] = cr
	return cr, nil
}

func (s *Service) SubmitChangeRequest(tenantID, crID, actorID string) (ChangeRequest, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	cr, ok := s.changeReqs[crID]
	if !ok || cr.TenantID != tenantID {
		return ChangeRequest{}, ErrNotFound
	}
	if cr.Status != "DRAFT" || cr.MakerID != actorID {
		return ChangeRequest{}, ErrInvalidTransition
	}
	now := time.Now().UTC()
	cr.Status = "PENDING"
	cr.SubmittedAt = &now
	s.changeReqs[crID] = cr
	return cr, nil
}

func (s *Service) DecideChangeRequest(tenantID, crID, checkerID, decision, note string) (ChangeRequest, error) {
	decision = strings.ToUpper(strings.TrimSpace(decision))
	if decision != "APPROVE" && decision != "REJECT" {
		return ChangeRequest{}, ErrInvalidRequest
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	cr, ok := s.changeReqs[crID]
	if !ok || cr.TenantID != tenantID {
		return ChangeRequest{}, ErrNotFound
	}
	if cr.Status != "PENDING" {
		return ChangeRequest{}, ErrInvalidTransition
	}
	if cr.MakerID == checkerID {
		return ChangeRequest{}, ErrSelfApproval
	}
	now := time.Now().UTC()
	cr.CheckerID = checkerID
	cr.NoteChecker = note
	cr.DecidedAt = &now
	if decision == "APPROVE" {
		cr.Status = "APPROVED"
		s.applyLocked(tenantID+":"+cr.DatasetCode, cr.Records)
	} else {
		cr.Status = "REJECTED"
	}
	s.changeReqs[crID] = cr
	auditRec := AuditEntry{
		ID: newID(), TenantID: tenantID, DatasetCode: cr.DatasetCode, ChangeRequestID: cr.ID,
		Action: cr.Action + ":" + cr.Status, MakerID: cr.MakerID, CheckerID: checkerID,
		NoteMaker: cr.NoteMaker, NoteChecker: note, OccurredAt: now,
	}
	s.audit = append(s.audit, auditRec)
	p := s.persistence
	if p != nil {
		if err := p.ApplyApprovedRecordsAndAudit(context.Background(), cr, auditRec); err != nil {
			return ChangeRequest{}, err
		}
	}
	return cr, nil
}

func (s *Service) AdvancedSearch(tenantID, datasetCode string, conditions []SearchCondition) []map[string]any {
	s.mu.RLock()
	records := s.liveRecords[tenantID+":"+datasetCode]
	s.mu.RUnlock()

	var matched []map[string]any
	for _, rec := range records {
		if matchesAll(rec, conditions) {
			matched = append(matched, rec)
		}
	}
	return matched
}

func (s *Service) ExportCSV(tenantID, datasetCode string, conditions []SearchCondition) ([]byte, error) {
	rows := s.AdvancedSearch(tenantID, datasetCode, conditions)
	colSet := map[string]struct{}{}
	for _, r := range rows {
		for k := range r {
			colSet[k] = struct{}{}
		}
	}
	cols := make([]string, 0, len(colSet))
	for k := range colSet {
		cols = append(cols, k)
	}
	sort.Strings(cols)

	var buf bytes.Buffer
	w := csv.NewWriter(&buf)
	if len(cols) > 0 {
		_ = w.Write(cols)
		for _, r := range rows {
			line := make([]string, len(cols))
			for i, c := range cols {
				if v, ok := r[c]; ok && v != nil {
					line[i] = fmt.Sprint(v)
				}
			}
			_ = w.Write(line)
		}
	}
	w.Flush()
	return buf.Bytes(), w.Error()
}

func (s *Service) ListAudit(tenantID, datasetCode string) []AuditEntry {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []AuditEntry
	for _, a := range s.audit {
		if a.TenantID == tenantID && (datasetCode == "" || a.DatasetCode == datasetCode) {
			out = append(out, a)
		}
	}
	return out
}

func (s *Service) applyLocked(key string, records []map[string]any) {
	s.liveRecords[key] = append(s.liveRecords[key], records...)
}

func matchesAll(rec map[string]any, conds []SearchCondition) bool {
	for _, c := range conds {
		val, exists := rec[c.Field]
		if !exists {
			return false
		}
		strVal := fmt.Sprint(val)
		switch strings.ToLower(strings.TrimSpace(c.Operator)) {
		case "eq", "=":
			if strVal != fmt.Sprint(c.Value) {
				return false
			}
		case "contains":
			if !strings.Contains(strings.ToLower(strVal), strings.ToLower(fmt.Sprint(c.Value))) {
				return false
			}
		case "startswith":
			if !strings.HasPrefix(strings.ToLower(strVal), strings.ToLower(fmt.Sprint(c.Value))) {
				return false
			}
		case "gt":
			a, err1 := strconv.ParseFloat(strVal, 64)
			b, err2 := strconv.ParseFloat(fmt.Sprint(c.Value), 64)
			if err1 != nil || err2 != nil || !(a > b) {
				return false
			}
		case "lt":
			a, err1 := strconv.ParseFloat(strVal, 64)
			b, err2 := strconv.ParseFloat(fmt.Sprint(c.Value), 64)
			if err1 != nil || err2 != nil || !(a < b) {
				return false
			}
		default:
			return false
		}
	}
	return true
}

func newID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
