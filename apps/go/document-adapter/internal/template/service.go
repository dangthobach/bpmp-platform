package template

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"
)

var (
	ErrNotFound     = errors.New("template or version not found")
	ErrConflict     = errors.New("template version or code conflict")
	ErrUnauthorized = errors.New("unauthorized template operation")
)

type Template struct {
	ID                 string       `json:"id"`
	TenantID           string       `json:"tenantId"`
	Code               string       `json:"code"`
	Name               string       `json:"name"`
	TemplateType       TemplateType `json:"templateType"`
	Category           string       `json:"category"`
	Description        string       `json:"description"`
	PublishedVersionID string       `json:"publishedVersionId,omitempty"`
	LatestVersionNum   int          `json:"latestVersionNum"`
	RowVersion         int64        `json:"rowVersion"`
	CreatedBy          string       `json:"createdBy"`
	CreatedAt          time.Time    `json:"createdAt"`
	UpdatedBy          string       `json:"updatedBy"`
	UpdatedAt          time.Time    `json:"updatedAt"`
	IsDeleted          bool         `json:"isDeleted"`
}

type TemplateVersion struct {
	ID             string         `json:"id"`
	TenantID       string         `json:"tenantId"`
	TemplateID     string         `json:"templateId"`
	VersionNum     int            `json:"versionNum"`
	EngineVersion  string         `json:"engineVersion"`
	FileName       string         `json:"fileName"`
	FileSizeBytes  int64          `json:"fileSizeBytes"`
	SHA256Checksum string         `json:"sha256Checksum"`
	Placeholders   []string       `json:"placeholders"`
	DataSchema     map[string]any `json:"dataSchema"`
	ChangeNote     string         `json:"changeNote"`
	Content        []byte         `json:"-"`
	CreatedBy      string         `json:"createdBy"`
	CreatedAt      time.Time      `json:"createdAt"`
}

type ReleaseRecord struct {
	ID                string    `json:"id"`
	TenantID          string    `json:"tenantId"`
	TemplateID        string    `json:"templateId"`
	ReleaseSeq        int64     `json:"releaseSeq"`
	VersionID         string    `json:"versionId"`
	Action            string    `json:"action"` // PUBLISH | ROLLBACK
	PreviousVersionID string    `json:"previousVersionId,omitempty"`
	ActorID           string    `json:"actorId"`
	Reason            string    `json:"reason,omitempty"`
	ReleasedAt        time.Time `json:"releasedAt"`
}

type UsageMetric struct {
	TenantID        string `json:"tenantId"`
	StorageProvider string `json:"storageProvider"`
	CallerService   string `json:"callerService"`
	Operation       string `json:"operation"`
	RequestCount    int64  `json:"requestCount"`
	TotalBytes      int64  `json:"totalBytes"`
	AvgLatencyMs    int64  `json:"avgLatencyMs"`
	ErrorCount      int64  `json:"errorCount"`
}

type UploadTemplateRequest struct {
	TenantID     string
	ActorID      string
	Code         string
	Name         string
	TemplateType TemplateType
	Category     string
	Description  string
	FileName     string
	ChangeNote   string
	Content      []byte
}

type GenerateResult struct {
	Content          []byte
	ContentType      string
	FileName         string
	TemplateVersion  int
	EngineVersion    string
	GenerationTimeMs int64
}

type Service struct {
	mu          sync.RWMutex
	persistence Persistence
	templates   map[string]Template          // tenantID + ":" + code -> Template
	versions    map[string][]TemplateVersion // templateID -> versions
	byVerID     map[string]TemplateVersion   // versionID -> version
	releases    map[string][]ReleaseRecord   // templateID -> releases
	rollups     map[string]*rollupBucket
	now         func() time.Time
}

func (s *Service) SetPersistence(p Persistence) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.persistence = p
}

func (s *Service) Hydrate(ctx context.Context) error {
	s.mu.RLock()
	p := s.persistence
	s.mu.RUnlock()
	if p == nil {
		return nil
	}
	tpls, vers, rels, err := p.LoadAll(ctx)
	if err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, t := range tpls {
		s.templates[t.TenantID+":"+t.Code] = t
	}
	for _, v := range vers {
		s.versions[v.TemplateID] = append(s.versions[v.TemplateID], v)
		s.byVerID[v.ID] = v
	}
	for _, r := range rels {
		s.releases[r.TemplateID] = append(s.releases[r.TemplateID], r)
	}
	return nil
}

type rollupBucket struct {
	tenantID        string
	storageProvider string
	callerService   string
	operation       string
	requestCount    int64
	totalBytes      int64
	totalLatencyMs  int64
	errorCount      int64
}

func NewService() *Service {
	return &Service{
		templates: map[string]Template{},
		versions:  map[string][]TemplateVersion{},
		byVerID:   map[string]TemplateVersion{},
		releases:  map[string][]ReleaseRecord{},
		rollups:   map[string]*rollupBucket{},
		now:       func() time.Time { return time.Now().UTC() },
	}
}

func (s *Service) UploadTemplate(_ context.Context, req UploadTemplateRequest) (Template, TemplateVersion, error) {
	if strings.TrimSpace(req.TenantID) == "" || strings.TrimSpace(req.Code) == "" || strings.TrimSpace(req.Name) == "" {
		return Template{}, TemplateVersion{}, fmt.Errorf("%w: tenantId, code, and name are required", ErrInvalidTemplate)
	}
	val := ValidateAndExtract(req.TemplateType, req.Content)
	if !val.Valid {
		return Template{}, TemplateVersion{}, fmt.Errorf("%w: %s", ErrInvalidTemplate, strings.Join(val.Errors, "; "))
	}
	sum := sha256.Sum256(req.Content)
	checksum := hex.EncodeToString(sum[:])
	engineVer := "go-docx-v1"
	if req.TemplateType == TypeHTMLPDF {
		engineVer = "go-html-v1"
	}

	s.mu.Lock()
	key := req.TenantID + ":" + req.Code
	now := s.now()
	tpl, exists := s.templates[key]
	if !exists || tpl.IsDeleted {
		tpl = Template{
			ID:           newID(),
			TenantID:     req.TenantID,
			Code:         req.Code,
			Name:         req.Name,
			TemplateType: req.TemplateType,
			Category:     req.Category,
			Description:  req.Description,
			RowVersion:   1,
			CreatedBy:    req.ActorID,
			CreatedAt:    now,
			UpdatedBy:    req.ActorID,
			UpdatedAt:    now,
		}
	} else {
		tpl.Name = req.Name
		if req.Description != "" {
			tpl.Description = req.Description
		}
		tpl.UpdatedBy = req.ActorID
		tpl.UpdatedAt = now
		tpl.RowVersion++
	}
	tpl.LatestVersionNum++
	ver := TemplateVersion{
		ID:             newID(),
		TenantID:       req.TenantID,
		TemplateID:     tpl.ID,
		VersionNum:     tpl.LatestVersionNum,
		EngineVersion:  engineVer,
		FileName:       req.FileName,
		FileSizeBytes:  int64(len(req.Content)),
		SHA256Checksum: checksum,
		Placeholders:   val.Placeholders,
		DataSchema:     val.DataSchema,
		ChangeNote:     req.ChangeNote,
		Content:        append([]byte(nil), req.Content...),
		CreatedBy:      req.ActorID,
		CreatedAt:      now,
	}
	s.templates[key] = tpl
	s.versions[tpl.ID] = append(s.versions[tpl.ID], ver)
	s.byVerID[ver.ID] = ver
	p := s.persistence
	s.mu.Unlock()
	if p != nil {
		if err := p.SaveTemplateAndVersion(context.Background(), tpl, ver); err != nil {
			return Template{}, TemplateVersion{}, err
		}
	}
	return tpl, ver, nil
}

func (s *Service) ListTemplates(_ context.Context, tenantID string) []Template {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []Template
	for _, t := range s.templates {
		if t.TenantID == tenantID && !t.IsDeleted {
			out = append(out, t)
		}
	}
	return out
}

func (s *Service) GetTemplate(_ context.Context, tenantID, code string) (Template, []TemplateVersion, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	t, ok := s.templates[tenantID+":"+code]
	if !ok || t.IsDeleted {
		return Template{}, nil, ErrNotFound
	}
	return t, append([]TemplateVersion(nil), s.versions[t.ID]...), nil
}

func (s *Service) PublishOrRollback(_ context.Context, tenantID, versionID, action, actorID, reason string) (ReleaseRecord, error) {
	if action != "PUBLISH" && action != "ROLLBACK" {
		return ReleaseRecord{}, fmt.Errorf("%w: action must be PUBLISH or ROLLBACK", ErrInvalidTemplate)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	ver, ok := s.byVerID[versionID]
	if !ok || ver.TenantID != tenantID {
		return ReleaseRecord{}, ErrNotFound
	}
	var targetKey string
	var tpl Template
	for k, t := range s.templates {
		if t.ID == ver.TemplateID && !t.IsDeleted {
			targetKey = k
			tpl = t
			break
		}
	}
	if targetKey == "" {
		return ReleaseRecord{}, ErrNotFound
	}
	prev := tpl.PublishedVersionID
	tpl.PublishedVersionID = ver.ID
	tpl.RowVersion++
	tpl.UpdatedBy = actorID
	tpl.UpdatedAt = s.now()
	s.templates[targetKey] = tpl

	seq := int64(len(s.releases[tpl.ID]) + 1)
	rec := ReleaseRecord{
		ID:                newID(),
		TenantID:          tenantID,
		TemplateID:        tpl.ID,
		ReleaseSeq:        seq,
		VersionID:         ver.ID,
		Action:            action,
		PreviousVersionID: prev,
		ActorID:           actorID,
		Reason:            reason,
		ReleasedAt:        s.now(),
	}
	s.releases[tpl.ID] = append(s.releases[tpl.ID], rec)
	return rec, nil
}

func (s *Service) CompareVersions(_ context.Context, tenantID, code string, fromVer, toVer int) (VersionDiff, error) {
	s.mu.RLock()
	defer s.mu.RUnlock()
	t, ok := s.templates[tenantID+":"+code]
	if !ok || t.IsDeleted {
		return VersionDiff{}, ErrNotFound
	}
	var v1, v2 *TemplateVersion
	for i := range s.versions[t.ID] {
		v := &s.versions[t.ID][i]
		if v.VersionNum == fromVer {
			v1 = v
		}
		if v.VersionNum == toVer {
			v2 = v
		}
	}
	if v1 == nil || v2 == nil {
		return VersionDiff{}, ErrNotFound
	}
	return ComparePlaceholders(v1.Placeholders, v2.Placeholders), nil
}

func (s *Service) Generate(_ context.Context, tenantID, code, callerApp string, data map[string]any) (GenerateResult, error) {
	start := time.Now()
	s.mu.RLock()
	t, ok := s.templates[tenantID+":"+code]
	if !ok || t.IsDeleted {
		s.mu.RUnlock()
		return GenerateResult{}, ErrNotFound
	}
	verID := t.PublishedVersionID
	if verID == "" {
		s.mu.RUnlock()
		return GenerateResult{}, fmt.Errorf("%w: no published version for template %s", ErrNotFound, code)
	}
	ver := s.byVerID[verID]
	s.mu.RUnlock()

	var (
		rendered    []byte
		contentType string
		ext         string
		err         error
	)
	switch t.TemplateType {
	case TypeDOCX:
		rendered, err = RenderDOCX(ver.Content, data)
		contentType = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
		ext = ".docx"
	case TypeHTMLPDF:
		rendered, err = RenderHTML(ver.Content, data)
		contentType = "text/html; charset=utf-8"
		ext = ".html"
	default:
		err = ErrInvalidTemplate
	}
	elapsed := time.Since(start).Milliseconds()
	s.RecordUsage(tenantID, "CSP", callerApp, "GENERATE", int64(len(rendered)), elapsed, err != nil)
	if err != nil {
		return GenerateResult{}, err
	}
	return GenerateResult{
		Content:          rendered,
		ContentType:      contentType,
		FileName:         fmt.Sprintf("%s_v%d%s", t.Code, ver.VersionNum, ext),
		TemplateVersion:  ver.VersionNum,
		EngineVersion:    ver.EngineVersion,
		GenerationTimeMs: elapsed,
	}, nil
}

func (s *Service) RecordUsage(tenantID, provider, callerService, operation string, bytesCount, latencyMs int64, isErr bool) {
	if provider == "" {
		provider = "CSP"
	}
	if callerService == "" {
		callerService = "unknown"
	}
	key := tenantID + "|" + provider + "|" + callerService + "|" + operation
	s.mu.Lock()
	defer s.mu.Unlock()
	b, ok := s.rollups[key]
	if !ok {
		b = &rollupBucket{
			tenantID:        tenantID,
			storageProvider: provider,
			callerService:   callerService,
			operation:       operation,
		}
		s.rollups[key] = b
	}
	b.requestCount++
	b.totalBytes += bytesCount
	b.totalLatencyMs += latencyMs
	if isErr {
		b.errorCount++
	}
}

func (s *Service) GetUsageAnalytics(_ context.Context, tenantID string) []UsageMetric {
	s.mu.RLock()
	defer s.mu.RUnlock()
	var out []UsageMetric
	for _, b := range s.rollups {
		if b.tenantID != tenantID {
			continue
		}
		var avg int64
		if b.requestCount > 0 {
			avg = b.totalLatencyMs / b.requestCount
		}
		out = append(out, UsageMetric{
			TenantID:        b.tenantID,
			StorageProvider: b.storageProvider,
			CallerService:   b.callerService,
			Operation:       b.operation,
			RequestCount:    b.requestCount,
			TotalBytes:      b.totalBytes,
			AvgLatencyMs:    avg,
			ErrorCount:      b.errorCount,
		})
	}
	return out
}

func newID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
