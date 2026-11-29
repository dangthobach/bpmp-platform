package application

import (
	"context"
	"time"
)

type Persistence interface {
	LoadAll(ctx context.Context) ([]UploadSession, []Document, error)
	UpsertUploadSession(ctx context.Context, session UploadSession) error
	UpsertDocument(ctx context.Context, doc Document) error
	AppendAudit(ctx context.Context, rec AuditRecord) error
}

func (s *Service) SetPersistence(p Persistence) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.persistence = p
}

func (s *Service) Hydrate(ctx context.Context) error {
	s.mu.Lock()
	p := s.persistence
	s.mu.Unlock()
	if p == nil {
		return nil
	}
	uploads, docs, err := p.LoadAll(ctx)
	if err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range uploads {
		u := uploads[i]
		cp := u
		s.uploads[u.ID] = &cp
	}
	for i := range docs {
		d := docs[i]
		cp := d
		s.documents[d.ID] = &cp
	}
	if int64(len(uploads)+len(docs)) >= s.seq {
		s.seq = int64(len(uploads)+len(docs)) + 100
	}
	return nil
}

func (s *Service) persistUpload(ctx context.Context, session UploadSession) error {
	if s.persistence == nil {
		return nil
	}
	return s.persistence.UpsertUploadSession(ctx, session)
}

func (s *Service) persistDocument(ctx context.Context, doc Document) error {
	if s.persistence == nil {
		return nil
	}
	return s.persistence.UpsertDocument(ctx, doc)
}

func (s *Service) persistAudit(rec AuditRecord) {
	if s.persistence == nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	_ = s.persistence.AppendAudit(ctx, rec)
	cancel()
}
