package postgres

import (
	"context"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/authoring-service/internal/application"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
)

func (s *Store) ListProjects(ctx context.Context, tenantID, search string, includeArchived bool, pageToken string, limit int) ([]application.AuthoringProject, string, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil || limit < 1 || limit > 100 {
		return nil, "", application.ErrInvalidArgument
	}
	cursor, err := decodeCursor(pageToken)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	var cursorID any
	if cursor != nil {
		cursorID = cursor.ID
	}
	var items []application.AuthoringProject
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT p.id, p.tenant_id, p.project_key, p.name, p.description, p.status, p.revision,
				(SELECT COUNT(*) FROM process_models m WHERE m.tenant_id=p.tenant_id AND m.project_id=p.id AND NOT m.is_deleted),
				(SELECT COUNT(*) FROM decision_models d WHERE d.tenant_id=p.tenant_id AND d.project_id=p.id AND NOT d.is_deleted),
				(SELECT COUNT(*) FROM form_definitions f WHERE f.tenant_id=p.tenant_id AND f.project_id=p.id AND NOT f.is_deleted),
				(SELECT COUNT(*) FROM keyword_profiles kp WHERE kp.tenant_id=p.tenant_id AND kp.project_id=p.id),
				p.created_at, p.updated_at
			FROM projects p
			WHERE p.tenant_id=$1
			  AND ($2::bool OR p.status='ACTIVE')
			  AND ($3='' OR lower(p.name) LIKE '%'||lower($3)||'%' OR lower(p.project_key) LIKE '%'||lower($3)||'%')
			  AND ($4::uuid IS NULL OR p.id>$4)
			ORDER BY p.id LIMIT $5`, tenant, includeArchived, strings.TrimSpace(search), cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		items = make([]application.AuthoringProject, 0, limit+1)
		for rows.Next() {
			item, scanErr := scanProject(rows)
			if scanErr != nil {
				return scanErr
			}
			items = append(items, item)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, "", err
	}
	if len(items) <= limit {
		return items, "", nil
	}
	items = items[:limit]
	next, err := encodeCursor(pageCursor{ID: items[len(items)-1].ID})
	return items, next, err
}

func (s *Store) GetProject(ctx context.Context, tenantID, projectID string) (application.AuthoringProject, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil {
		return application.AuthoringProject{}, application.ErrNotFound
	}
	id, err := uuid.Parse(projectID)
	if err != nil {
		return application.AuthoringProject{}, application.ErrNotFound
	}
	var project application.AuthoringProject
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		var scanErr error
		project, scanErr = scanProject(tx.QueryRow(ctx, `
			SELECT p.id, p.tenant_id, p.project_key, p.name, p.description, p.status, p.revision,
				(SELECT COUNT(*) FROM process_models m WHERE m.tenant_id=p.tenant_id AND m.project_id=p.id AND NOT m.is_deleted),
				(SELECT COUNT(*) FROM decision_models d WHERE d.tenant_id=p.tenant_id AND d.project_id=p.id AND NOT d.is_deleted),
				(SELECT COUNT(*) FROM form_definitions f WHERE f.tenant_id=p.tenant_id AND f.project_id=p.id AND NOT f.is_deleted),
				(SELECT COUNT(*) FROM keyword_profiles kp WHERE kp.tenant_id=p.tenant_id AND kp.project_id=p.id),
				p.created_at, p.updated_at
			FROM projects p
			WHERE p.tenant_id=$1 AND p.id=$2`, tenant, id))
		return scanErr
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return application.AuthoringProject{}, application.ErrNotFound
	}
	return project, err
}

func (s *Store) CreateProject(ctx context.Context, project application.AuthoringProject, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (application.AuthoringProject, bool, error) {
	tenant, actor, command, err := parseIDs(project.TenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size {
		return application.AuthoringProject{}, false, application.ErrInvalidArgument
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.AuthoringProject{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.AuthoringProject{}, false, application.ErrIdempotencyConflict
		}
		var saved application.AuthoringProject
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.AuthoringProject{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.AuthoringProject{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.AuthoringProject{}, false, err
	}
	id := uuid.New()
	project.ID, project.TenantID, project.Revision, project.Status = id.String(), tenant.String(), 1, "ACTIVE"
	_, err = tx.Exec(ctx, `INSERT INTO projects(tenant_id,id,project_key,name,description,status,revision,created_at,created_by,updated_at,updated_by) VALUES($1,$2,$3,$4,$5,'ACTIVE',1,$6,$7,$6,$7)`,
		tenant, id, project.ProjectKey, project.Name, project.Description, project.CreatedAt, actor)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	// Auto-bootstrap default Keyword Profile + PROJECT-scoped assignment for the new service/project.
	defaultProfile := application.DefaultSystemKeywordProfile(tenant.String())
	defaultItemsJSON, err := json.Marshal(defaultProfile.Items)
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	defaultProfileID := uuid.New()
	defaultProfileName := project.ProjectKey + " Default Keywords"
	_, err = tx.Exec(ctx, `INSERT INTO keyword_profiles(tenant_id,id,project_id,name,description,content_max_line,items,revision,created_at,created_by,updated_at,updated_by) VALUES($1,$2,$3,$4,$5,$6,$7::jsonb,1,$8,$9,$8,$9)`,
		tenant, defaultProfileID, id, defaultProfileName, "Auto-provisioned default keyword profile for project "+project.Name, defaultProfile.ContentMaxLine, defaultItemsJSON, project.CreatedAt, actor)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	_, err = tx.Exec(ctx, `INSERT INTO keyword_profile_assignments(tenant_id,id,profile_id,scope_type,scope_id,created_at,created_by,updated_at,updated_by) VALUES($1,$2,$3,'PROJECT',$4,$5,$6,$5,$6)`,
		tenant, uuid.New(), defaultProfileID, id.String(), project.CreatedAt, actor)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	project.KeywordProfileCount = 1
	raw, err := json.Marshal(project)
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'create_project',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, project.CreatedAt)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.AuthoringProject{}, false, err
	}
	return project, false, nil
}

func (s *Store) UpdateProject(ctx context.Context, tenantID, projectID string, expectedRevision int64, name, description, actorID, commandID, idempotencyKey, correlationID string, digest []byte, now time.Time) (application.AuthoringProject, bool, error) {
	tenant, actor, command, err := parseIDs(tenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size || expectedRevision < 1 {
		return application.AuthoringProject{}, false, application.ErrInvalidArgument
	}
	id, err := uuid.Parse(projectID)
	if err != nil {
		return application.AuthoringProject{}, false, application.ErrNotFound
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.AuthoringProject{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.AuthoringProject{}, false, application.ErrIdempotencyConflict
		}
		var saved application.AuthoringProject
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.AuthoringProject{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.AuthoringProject{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.AuthoringProject{}, false, err
	}
	tag, err := tx.Exec(ctx, `UPDATE projects SET name=$4,description=$5,revision=revision+1,updated_at=$6,updated_by=$7 WHERE tenant_id=$1 AND id=$2 AND revision=$3`,
		tenant, id, expectedRevision, name, description, now, actor)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	if tag.RowsAffected() != 1 {
		return application.AuthoringProject{}, false, application.ErrConflict
	}
	project, err := scanProject(tx.QueryRow(ctx, `
		SELECT p.id, p.tenant_id, p.project_key, p.name, p.description, p.status, p.revision,
			(SELECT COUNT(*) FROM process_models m WHERE m.tenant_id=p.tenant_id AND m.project_id=p.id AND NOT m.is_deleted),
			(SELECT COUNT(*) FROM decision_models d WHERE d.tenant_id=p.tenant_id AND d.project_id=p.id AND NOT d.is_deleted),
			(SELECT COUNT(*) FROM form_definitions f WHERE f.tenant_id=p.tenant_id AND f.project_id=p.id AND NOT f.is_deleted),
			(SELECT COUNT(*) FROM keyword_profiles kp WHERE kp.tenant_id=p.tenant_id AND kp.project_id=p.id),
			p.created_at, p.updated_at
		FROM projects p WHERE p.tenant_id=$1 AND p.id=$2`, tenant, id))
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	raw, err := json.Marshal(project)
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'update_project',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, now)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.AuthoringProject{}, false, err
	}
	return project, false, nil
}

func (s *Store) ArchiveProject(ctx context.Context, tenantID, projectID string, expectedRevision int64, actorID, commandID, idempotencyKey, correlationID string, digest []byte, now time.Time) (application.AuthoringProject, bool, error) {
	tenant, actor, command, err := parseIDs(tenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size || expectedRevision < 1 {
		return application.AuthoringProject{}, false, application.ErrInvalidArgument
	}
	id, err := uuid.Parse(projectID)
	if err != nil {
		return application.AuthoringProject{}, false, application.ErrNotFound
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.AuthoringProject{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.AuthoringProject{}, false, application.ErrIdempotencyConflict
		}
		var saved application.AuthoringProject
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.AuthoringProject{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.AuthoringProject{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.AuthoringProject{}, false, err
	}
	tag, err := tx.Exec(ctx, `UPDATE projects SET status='ARCHIVED',revision=revision+1,updated_at=$4,updated_by=$5 WHERE tenant_id=$1 AND id=$2 AND revision=$3`,
		tenant, id, expectedRevision, now, actor)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	if tag.RowsAffected() != 1 {
		return application.AuthoringProject{}, false, application.ErrConflict
	}
	project, err := scanProject(tx.QueryRow(ctx, `
		SELECT p.id, p.tenant_id, p.project_key, p.name, p.description, p.status, p.revision,
			(SELECT COUNT(*) FROM process_models m WHERE m.tenant_id=p.tenant_id AND m.project_id=p.id AND NOT m.is_deleted),
			(SELECT COUNT(*) FROM decision_models d WHERE d.tenant_id=p.tenant_id AND d.project_id=p.id AND NOT d.is_deleted),
			(SELECT COUNT(*) FROM form_definitions f WHERE f.tenant_id=p.tenant_id AND f.project_id=p.id AND NOT f.is_deleted),
			(SELECT COUNT(*) FROM keyword_profiles kp WHERE kp.tenant_id=p.tenant_id AND kp.project_id=p.id),
			p.created_at, p.updated_at
		FROM projects p WHERE p.tenant_id=$1 AND p.id=$2`, tenant, id))
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	raw, err := json.Marshal(project)
	if err != nil {
		return application.AuthoringProject{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'archive_project',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, now)
	if err != nil {
		return application.AuthoringProject{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.AuthoringProject{}, false, err
	}
	return project, false, nil
}

func (s *Store) ListModelsInProject(ctx context.Context, tenantID, projectID, search, pageToken string, limit int) ([]application.Model, string, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil || limit < 1 || limit > 100 {
		return nil, "", application.ErrInvalidArgument
	}
	projUUID, err := uuid.Parse(projectID)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	cursor, err := decodeCursor(pageToken)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	var cursorID any
	if cursor != nil {
		cursorID = cursor.ID
	}
	var models []application.Model
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id,tenant_id,COALESCE(project_id::text,''),model_key,name,category,description,status,revision,
			COALESCE(latest_version_id::text,''),COALESCE((SELECT v.source_revision FROM process_model_versions v WHERE v.tenant_id=process_models.tenant_id AND v.id=process_models.latest_version_id),0),created_at,updated_at,is_deleted
			FROM process_models WHERE tenant_id=$1 AND project_id=$2 AND NOT is_deleted
			AND ($3='' OR lower(name) LIKE '%'||lower($3)||'%' OR lower(model_key) LIKE '%'||lower($3)||'%')
			AND ($4::uuid IS NULL OR id>$4)
			ORDER BY id LIMIT $5`, tenant, projUUID, strings.TrimSpace(search), cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		models = make([]application.Model, 0, limit+1)
		for rows.Next() {
			model, scanErr := scanModel(rows)
			if scanErr != nil {
				return scanErr
			}
			models = append(models, model)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, "", err
	}
	if len(models) <= limit {
		return models, "", nil
	}
	models = models[:limit]
	next, err := encodeCursor(pageCursor{ID: models[len(models)-1].ID})
	return models, next, err
}

func (s *Store) ListDecisionModelsInProject(ctx context.Context, tenantID, projectID, search, pageToken string, limit int) ([]application.DecisionModel, string, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil || limit < 1 || limit > 100 {
		return nil, "", application.ErrInvalidArgument
	}
	projUUID, err := uuid.Parse(projectID)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	cursor, err := decodeCursor(pageToken)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	var cursorID any
	if cursor != nil {
		cursorID = cursor.ID
	}
	var models []application.DecisionModel
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id,tenant_id,COALESCE(project_id::text,''),model_key,name,description,status,revision,COALESCE((SELECT v.source_revision FROM decision_model_versions v WHERE v.tenant_id=decision_models.tenant_id AND v.id=decision_models.latest_version_id),0),created_at,updated_at FROM decision_models WHERE tenant_id=$1 AND project_id=$2 AND NOT is_deleted AND ($3='' OR lower(name) LIKE '%'||lower($3)||'%' OR lower(model_key) LIKE '%'||lower($3)||'%') AND ($4::uuid IS NULL OR id>$4) ORDER BY id LIMIT $5`, tenant, projUUID, strings.TrimSpace(search), cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		models = make([]application.DecisionModel, 0, limit+1)
		for rows.Next() {
			m, scanErr := scanDecisionModel(rows)
			if scanErr != nil {
				return scanErr
			}
			models = append(models, m)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, "", err
	}
	if len(models) <= limit {
		return models, "", nil
	}
	models = models[:limit]
	next, err := encodeCursor(pageCursor{ID: models[len(models)-1].ID})
	return models, next, err
}

func (s *Store) ListFormsInProject(ctx context.Context, tenantID, projectID, search, pageToken string, limit int) ([]application.FormDefinition, string, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil || limit < 1 || limit > 100 {
		return nil, "", application.ErrInvalidArgument
	}
	projUUID, err := uuid.Parse(projectID)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	cursor, err := decodeCursor(pageToken)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	var cursorID any
	if cursor != nil {
		cursorID = cursor.ID
	}
	var items []application.FormDefinition
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id,tenant_id,COALESCE(project_id::text,''),form_key,name,status,revision,COALESCE(latest_version_id::text,''),updated_at FROM form_definitions WHERE tenant_id=$1 AND project_id=$2 AND NOT is_deleted AND ($3='' OR lower(name) LIKE '%'||lower($3)||'%' OR lower(form_key) LIKE '%'||lower($3)||'%') AND ($4::uuid IS NULL OR id>$4) ORDER BY id LIMIT $5`, tenant, projUUID, strings.TrimSpace(search), cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		items = make([]application.FormDefinition, 0, limit+1)
		for rows.Next() {
			var f application.FormDefinition
			var id, tid uuid.UUID
			if err = rows.Scan(&id, &tid, &f.ProjectID, &f.FormKey, &f.Name, &f.Status, &f.Revision, &f.LatestVersionID, &f.UpdatedAt); err != nil {
				return err
			}
			f.ID, f.TenantID = id.String(), tid.String()
			items = append(items, f)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, "", err
	}
	if len(items) <= limit {
		return items, "", nil
	}
	items = items[:limit]
	next, err := encodeCursor(pageCursor{ID: items[len(items)-1].ID})
	return items, next, err
}

func (s *Store) ListKeywordProfiles(ctx context.Context, tenantID, projectID, processModelID, search, pageToken string, limit int) ([]application.KeywordProfile, string, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil || limit < 1 || limit > 100 {
		return nil, "", application.ErrInvalidArgument
	}
	cursor, err := decodeCursor(pageToken)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	var cursorID any
	if cursor != nil {
		cursorID = cursor.ID
	}
	var projFilter, modelFilter any
	if projectID != "" {
		parsed, parseErr := uuid.Parse(projectID)
		if parseErr != nil {
			return nil, "", application.ErrInvalidArgument
		}
		projFilter = parsed
	}
	if processModelID != "" {
		parsed, parseErr := uuid.Parse(processModelID)
		if parseErr != nil {
			return nil, "", application.ErrInvalidArgument
		}
		modelFilter = parsed
	}
	var items []application.KeywordProfile
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT id,tenant_id,COALESCE(project_id::text,''),COALESCE(process_model_id::text,''),name,description,content_max_line,items,revision,created_at,updated_at
			FROM keyword_profiles
			WHERE tenant_id=$1
			  AND ($2::uuid IS NULL OR project_id=$2)
			  AND ($3::uuid IS NULL OR process_model_id=$3)
			  AND ($4='' OR lower(name) LIKE '%'||lower($4)||'%' OR lower(description) LIKE '%'||lower($4)||'%')
			  AND ($5::uuid IS NULL OR id>$5)
			ORDER BY id LIMIT $6`, tenant, projFilter, modelFilter, strings.TrimSpace(search), cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		items = make([]application.KeywordProfile, 0, limit+1)
		for rows.Next() {
			p, scanErr := scanKeywordProfile(rows)
			if scanErr != nil {
				return scanErr
			}
			items = append(items, p)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, "", err
	}
	if len(items) <= limit {
		return items, "", nil
	}
	items = items[:limit]
	next, err := encodeCursor(pageCursor{ID: items[len(items)-1].ID})
	return items, next, err
}

func (s *Store) GetKeywordProfile(ctx context.Context, tenantID, profileID string) (application.KeywordProfile, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil {
		return application.KeywordProfile{}, application.ErrNotFound
	}
	id, err := uuid.Parse(profileID)
	if err != nil {
		return application.KeywordProfile{}, application.ErrNotFound
	}
	var p application.KeywordProfile
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		var scanErr error
		p, scanErr = scanKeywordProfile(tx.QueryRow(ctx, `
			SELECT id,tenant_id,COALESCE(project_id::text,''),COALESCE(process_model_id::text,''),name,description,content_max_line,items,revision,created_at,updated_at
			FROM keyword_profiles WHERE tenant_id=$1 AND id=$2`, tenant, id))
		return scanErr
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return application.KeywordProfile{}, application.ErrNotFound
	}
	return p, err
}

func (s *Store) CreateKeywordProfile(ctx context.Context, profile application.KeywordProfile, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (application.KeywordProfile, bool, error) {
	tenant, actor, command, err := parseIDs(profile.TenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size {
		return application.KeywordProfile{}, false, application.ErrInvalidArgument
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.KeywordProfile{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.KeywordProfile{}, false, application.ErrIdempotencyConflict
		}
		var saved application.KeywordProfile
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.KeywordProfile{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.KeywordProfile{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.KeywordProfile{}, false, err
	}
	itemsJSON, err := json.Marshal(profile.Items)
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	id := uuid.New()
	profile.ID, profile.TenantID, profile.Revision = id.String(), tenant.String(), 1
	_, err = tx.Exec(ctx, `
		INSERT INTO keyword_profiles(tenant_id,id,project_id,process_model_id,name,description,content_max_line,items,revision,created_at,created_by,updated_at,updated_by)
		VALUES($1,$2,NULLIF($3,'')::uuid,NULLIF($4,'')::uuid,$5,$6,$7,$8::jsonb,1,$9,$10,$9,$10)`,
		tenant, id, profile.ProjectID, profile.ProcessModelID, profile.Name, profile.Description, profile.ContentMaxLine, itemsJSON, profile.CreatedAt, actor)
	if err != nil {
		return application.KeywordProfile{}, false, mapConflict(err)
	}
	raw, err := json.Marshal(profile)
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'create_keyword_profile',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, profile.CreatedAt)
	if err != nil {
		return application.KeywordProfile{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.KeywordProfile{}, false, err
	}
	return profile, false, nil
}

func (s *Store) UpdateKeywordProfile(ctx context.Context, profile application.KeywordProfile, expectedRevision int64, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (application.KeywordProfile, bool, error) {
	tenant, actor, command, err := parseIDs(profile.TenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size || expectedRevision < 1 {
		return application.KeywordProfile{}, false, application.ErrInvalidArgument
	}
	id, err := uuid.Parse(profile.ID)
	if err != nil {
		return application.KeywordProfile{}, false, application.ErrNotFound
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.KeywordProfile{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.KeywordProfile{}, false, application.ErrIdempotencyConflict
		}
		var saved application.KeywordProfile
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.KeywordProfile{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.KeywordProfile{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.KeywordProfile{}, false, err
	}
	itemsJSON, err := json.Marshal(profile.Items)
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	tag, err := tx.Exec(ctx, `
		UPDATE keyword_profiles
		SET project_id=NULLIF($4,'')::uuid, process_model_id=NULLIF($5,'')::uuid, name=$6, description=$7, content_max_line=$8, items=$9::jsonb, revision=revision+1, updated_at=$10, updated_by=$11
		WHERE tenant_id=$1 AND id=$2 AND revision=$3`,
		tenant, id, expectedRevision, profile.ProjectID, profile.ProcessModelID, profile.Name, profile.Description, profile.ContentMaxLine, itemsJSON, profile.UpdatedAt, actor)
	if err != nil {
		return application.KeywordProfile{}, false, mapConflict(err)
	}
	if tag.RowsAffected() != 1 {
		return application.KeywordProfile{}, false, application.ErrConflict
	}
	updated, err := scanKeywordProfile(tx.QueryRow(ctx, `
		SELECT id,tenant_id,COALESCE(project_id::text,''),COALESCE(process_model_id::text,''),name,description,content_max_line,items,revision,created_at,updated_at
		FROM keyword_profiles WHERE tenant_id=$1 AND id=$2`, tenant, id))
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	raw, err := json.Marshal(updated)
	if err != nil {
		return application.KeywordProfile{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'update_keyword_profile',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, profile.UpdatedAt)
	if err != nil {
		return application.KeywordProfile{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.KeywordProfile{}, false, err
	}
	return updated, false, nil
}

func (s *Store) DeleteKeywordProfile(ctx context.Context, tenantID, profileID, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (bool, bool, error) {
	tenant, _, command, err := parseIDs(tenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size {
		return false, false, application.ErrInvalidArgument
	}
	id, err := uuid.Parse(profileID)
	if err != nil {
		return false, false, application.ErrNotFound
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return false, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return false, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return false, false, application.ErrIdempotencyConflict
		}
		return true, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return false, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return false, false, err
	}
	tag, err := tx.Exec(ctx, `DELETE FROM keyword_profiles WHERE tenant_id=$1 AND id=$2`, tenant, id)
	if err != nil {
		return false, false, mapConflict(err)
	}
	if tag.RowsAffected() != 1 {
		return false, false, application.ErrNotFound
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'delete_keyword_profile',$4,'{"deleted":true}'::jsonb,now())`,
		tenant, idempotencyKey, command, digest)
	if err != nil {
		return false, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return false, false, err
	}
	return true, false, nil
}

func (s *Store) ListKeywordProfileAssignments(ctx context.Context, tenantID, profileID, scopeType, searchScopeID, pageToken string, limit int) ([]application.KeywordProfileAssignment, string, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil || limit < 1 || limit > 100 {
		return nil, "", application.ErrInvalidArgument
	}
	cursor, err := decodeCursor(pageToken)
	if err != nil {
		return nil, "", application.ErrInvalidArgument
	}
	var cursorID any
	if cursor != nil {
		cursorID = cursor.ID
	}
	var profFilter any
	if profileID != "" {
		parsed, parseErr := uuid.Parse(profileID)
		if parseErr != nil {
			return nil, "", application.ErrInvalidArgument
		}
		profFilter = parsed
	}
	var items []application.KeywordProfileAssignment
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `
			SELECT a.id, a.tenant_id, a.profile_id, p.name, a.scope_type, a.scope_id, a.created_at, a.updated_at
			FROM keyword_profile_assignments a
			JOIN keyword_profiles p ON p.tenant_id=a.tenant_id AND p.id=a.profile_id
			WHERE a.tenant_id=$1
			  AND ($2::uuid IS NULL OR a.profile_id=$2)
			  AND ($3='' OR a.scope_type=$3)
			  AND ($4='' OR lower(a.scope_id) LIKE '%'||lower($4)||'%' OR lower(p.name) LIKE '%'||lower($4)||'%')
			  AND ($5::uuid IS NULL OR a.id>$5)
			ORDER BY a.id LIMIT $6`, tenant, profFilter, scopeType, strings.TrimSpace(searchScopeID), cursorID, limit+1)
		if err != nil {
			return err
		}
		defer rows.Close()
		items = make([]application.KeywordProfileAssignment, 0, limit+1)
		for rows.Next() {
			item, scanErr := scanKeywordProfileAssignment(rows)
			if scanErr != nil {
				return scanErr
			}
			items = append(items, item)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, "", err
	}
	if len(items) <= limit {
		return items, "", nil
	}
	items = items[:limit]
	next, err := encodeCursor(pageCursor{ID: items[len(items)-1].ID})
	return items, next, err
}

func (s *Store) CreateKeywordProfileAssignment(ctx context.Context, assignment application.KeywordProfileAssignment, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (application.KeywordProfileAssignment, bool, error) {
	tenant, actor, command, err := parseIDs(assignment.TenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size {
		return application.KeywordProfileAssignment{}, false, application.ErrInvalidArgument
	}
	profileUUID, err := uuid.Parse(assignment.ProfileID)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, application.ErrInvalidArgument
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.KeywordProfileAssignment{}, false, application.ErrIdempotencyConflict
		}
		var saved application.KeywordProfileAssignment
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.KeywordProfileAssignment{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.KeywordProfileAssignment{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	var profileName string
	err = tx.QueryRow(ctx, `SELECT name FROM keyword_profiles WHERE tenant_id=$1 AND id=$2`, tenant, profileUUID).Scan(&profileName)
	if errors.Is(err, pgx.ErrNoRows) {
		return application.KeywordProfileAssignment{}, false, application.ErrNotFound
	}
	if err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	id := uuid.New()
	assignment.ID, assignment.TenantID, assignment.ProfileName = id.String(), tenant.String(), profileName
	_, err = tx.Exec(ctx, `
		INSERT INTO keyword_profile_assignments(tenant_id,id,profile_id,scope_type,scope_id,created_at,created_by,updated_at,updated_by)
		VALUES($1,$2,$3,$4,$5,$6,$7,$6,$7)`,
		tenant, id, profileUUID, assignment.ScopeType, assignment.ScopeID, assignment.CreatedAt, actor)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, mapConflict(err)
	}
	raw, err := json.Marshal(assignment)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'create_keyword_profile_assignment',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, assignment.CreatedAt)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	return assignment, false, nil
}

func (s *Store) UpdateKeywordProfileAssignment(ctx context.Context, assignment application.KeywordProfileAssignment, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (application.KeywordProfileAssignment, bool, error) {
	tenant, actor, command, err := parseIDs(assignment.TenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size {
		return application.KeywordProfileAssignment{}, false, application.ErrInvalidArgument
	}
	id, err := uuid.Parse(assignment.ID)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, application.ErrNotFound
	}
	profileUUID, err := uuid.Parse(assignment.ProfileID)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, application.ErrInvalidArgument
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return application.KeywordProfileAssignment{}, false, application.ErrIdempotencyConflict
		}
		var saved application.KeywordProfileAssignment
		if err = json.Unmarshal(priorResponse, &saved); err != nil {
			return application.KeywordProfileAssignment{}, false, err
		}
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return application.KeywordProfileAssignment{}, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	tag, err := tx.Exec(ctx, `UPDATE keyword_profile_assignments SET profile_id=$3,scope_type=$4,scope_id=$5,updated_at=$6,updated_by=$7 WHERE tenant_id=$1 AND id=$2`,
		tenant, id, profileUUID, assignment.ScopeType, assignment.ScopeID, assignment.UpdatedAt, actor)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, mapConflict(err)
	}
	if tag.RowsAffected() != 1 {
		return application.KeywordProfileAssignment{}, false, application.ErrNotFound
	}
	updated, err := scanKeywordProfileAssignment(tx.QueryRow(ctx, `
		SELECT a.id, a.tenant_id, a.profile_id, p.name, a.scope_type, a.scope_id, a.created_at, a.updated_at
		FROM keyword_profile_assignments a
		JOIN keyword_profiles p ON p.tenant_id=a.tenant_id AND p.id=a.profile_id
		WHERE a.tenant_id=$1 AND a.id=$2`, tenant, id))
	if err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	raw, err := json.Marshal(updated)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'update_keyword_profile_assignment',$4,$5,$6)`,
		tenant, idempotencyKey, command, digest, raw, assignment.UpdatedAt)
	if err != nil {
		return application.KeywordProfileAssignment{}, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.KeywordProfileAssignment{}, false, err
	}
	return updated, false, nil
}

func (s *Store) DeleteKeywordProfileAssignment(ctx context.Context, tenantID, assignmentID, actorID, commandID, idempotencyKey, correlationID string, digest []byte) (bool, bool, error) {
	tenant, _, command, err := parseIDs(tenantID, actorID, commandID)
	if err != nil || len(digest) != sha256.Size {
		return false, false, application.ErrInvalidArgument
	}
	id, err := uuid.Parse(assignmentID)
	if err != nil {
		return false, false, application.ErrNotFound
	}
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenant.String(), pgx.TxOptions{IsoLevel: pgx.Serializable})
	if err != nil {
		return false, false, err
	}
	defer func() { _ = tx.Rollback(ctx) }()
	if err = lockIdempotency(ctx, tx, tenant, idempotencyKey); err != nil {
		return false, false, err
	}
	var priorDigest, priorResponse []byte
	err = tx.QueryRow(ctx, `SELECT request_digest,response FROM authoring_command_dedup WHERE tenant_id=$1 AND idempotency_key=$2`, tenant, idempotencyKey).Scan(&priorDigest, &priorResponse)
	if err == nil {
		if subtle.ConstantTimeCompare(priorDigest, digest) != 1 {
			return false, false, application.ErrIdempotencyConflict
		}
		return true, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) {
		return false, false, err
	}
	if err = rejectCommandReuse(ctx, tx, tenant, command); err != nil {
		return false, false, err
	}
	tag, err := tx.Exec(ctx, `DELETE FROM keyword_profile_assignments WHERE tenant_id=$1 AND id=$2`, tenant, id)
	if err != nil {
		return false, false, mapConflict(err)
	}
	if tag.RowsAffected() != 1 {
		return false, false, application.ErrNotFound
	}
	_, err = tx.Exec(ctx, `INSERT INTO authoring_command_dedup(tenant_id,idempotency_key,command_id,operation,request_digest,response,created_at) VALUES($1,$2,$3,'delete_keyword_profile_assignment',$4,'{"deleted":true}'::jsonb,now())`,
		tenant, idempotencyKey, command, digest)
	if err != nil {
		return false, false, mapConflict(err)
	}
	if err = tx.Commit(ctx); err != nil {
		return false, false, err
	}
	return true, false, nil
}

func (s *Store) ResolveKeywordProfile(ctx context.Context, tenantID, projectID, processModelID, workflowType, userID string, groupIDs []string) (application.ResolvedKeywordProfile, bool, error) {
	tenant, err := uuid.Parse(tenantID)
	if err != nil {
		return application.ResolvedKeywordProfile{}, false, application.ErrInvalidArgument
	}
	var resolved application.ResolvedKeywordProfile
	var matched bool
	err = pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenant.String(), func(ctx context.Context, tx pgx.Tx) error {
		lookup := func(scopeType string, scopeIDs []string) (application.ResolvedKeywordProfile, bool, error) {
			filtered := make([]string, 0, len(scopeIDs))
			for _, id := range scopeIDs {
				trimmed := strings.TrimSpace(id)
				if trimmed != "" {
					filtered = append(filtered, trimmed)
				}
			}
			if len(filtered) == 0 {
				return application.ResolvedKeywordProfile{}, false, nil
			}
			var matchedScopeID string
			var p application.KeywordProfile
			var pid, tid uuid.UUID
			var itemsRaw []byte
			err := tx.QueryRow(ctx, `
				SELECT a.scope_id, p.id, p.tenant_id, COALESCE(p.project_id::text,''), COALESCE(p.process_model_id::text,''), p.name, p.description, p.content_max_line, p.items, p.revision, p.created_at, p.updated_at
				FROM keyword_profile_assignments a
				JOIN keyword_profiles p ON p.tenant_id=a.tenant_id AND p.id=a.profile_id
				WHERE a.tenant_id=$1 AND a.scope_type=$2 AND a.scope_id = ANY($3)
				ORDER BY a.updated_at DESC, a.id DESC
				LIMIT 1`, tenant, scopeType, filtered).Scan(
				&matchedScopeID, &pid, &tid, &p.ProjectID, &p.ProcessModelID, &p.Name, &p.Description, &p.ContentMaxLine, &itemsRaw, &p.Revision, &p.CreatedAt, &p.UpdatedAt)
			if errors.Is(err, pgx.ErrNoRows) {
				return application.ResolvedKeywordProfile{}, false, nil
			}
			if err != nil {
				return application.ResolvedKeywordProfile{}, false, err
			}
			p.ID, p.TenantID = pid.String(), tid.String()
			if len(itemsRaw) > 0 {
				if err = json.Unmarshal(itemsRaw, &p.Items); err != nil {
					return application.ResolvedKeywordProfile{}, false, err
				}
			}
			return application.ResolvedKeywordProfile{Profile: p, MatchedScopeType: scopeType, MatchedScopeID: matchedScopeID}, true, nil
		}

		// Deterministic precedence: USER > GROUP > PROCESS > PROJECT > TENANT
		if userID != "" {
			res, ok, err := lookup("USER", []string{userID})
			if err != nil || ok {
				resolved, matched = res, ok
				return err
			}
		}
		if len(groupIDs) > 0 {
			res, ok, err := lookup("GROUP", groupIDs)
			if err != nil || ok {
				resolved, matched = res, ok
				return err
			}
		}
		processScopes := make([]string, 0, 2)
		if workflowType != "" {
			processScopes = append(processScopes, workflowType)
		}
		if processModelID != "" {
			processScopes = append(processScopes, processModelID)
		}
		if len(processScopes) > 0 {
			res, ok, err := lookup("PROCESS", processScopes)
			if err != nil || ok {
				resolved, matched = res, ok
				return err
			}
		}
		if projectID != "" {
			res, ok, err := lookup("PROJECT", []string{projectID})
			if err != nil || ok {
				resolved, matched = res, ok
				return err
			}
		}
		res, ok, err := lookup("TENANT", []string{tenantID, "default"})
		if err != nil || ok {
			resolved, matched = res, ok
			return err
		}
		return nil
	})
	if err != nil {
		return application.ResolvedKeywordProfile{}, false, err
	}
	return resolved, matched, nil
}

func scanProject(row rowScanner) (application.AuthoringProject, error) {
	var p application.AuthoringProject
	var id, tenant uuid.UUID
	err := row.Scan(&id, &tenant, &p.ProjectKey, &p.Name, &p.Description, &p.Status, &p.Revision,
		&p.ProcessModelCount, &p.DecisionModelCount, &p.FormCount, &p.KeywordProfileCount, &p.CreatedAt, &p.UpdatedAt)
	p.ID, p.TenantID = id.String(), tenant.String()
	return p, err
}

func scanKeywordProfile(row rowScanner) (application.KeywordProfile, error) {
	var p application.KeywordProfile
	var id, tenant uuid.UUID
	var itemsRaw []byte
	err := row.Scan(&id, &tenant, &p.ProjectID, &p.ProcessModelID, &p.Name, &p.Description, &p.ContentMaxLine, &itemsRaw, &p.Revision, &p.CreatedAt, &p.UpdatedAt)
	if err != nil {
		return application.KeywordProfile{}, err
	}
	p.ID, p.TenantID = id.String(), tenant.String()
	if len(itemsRaw) > 0 {
		if err = json.Unmarshal(itemsRaw, &p.Items); err != nil {
			return application.KeywordProfile{}, err
		}
	}
	return p, nil
}

func scanKeywordProfileAssignment(row rowScanner) (application.KeywordProfileAssignment, error) {
	var a application.KeywordProfileAssignment
	var id, tenant, profile uuid.UUID
	err := row.Scan(&id, &tenant, &profile, &a.ProfileName, &a.ScopeType, &a.ScopeID, &a.CreatedAt, &a.UpdatedAt)
	a.ID, a.TenantID, a.ProfileID = id.String(), tenant.String(), profile.String()
	return a, err
}
