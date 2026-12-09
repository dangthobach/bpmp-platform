package postgres

import (
	"context"
	"errors"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/case-service/internal/application"
	"github.com/dangthobach/bpmp-platform/go/platform/pgtenant"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

func (s *Store) CreateOffering(ctx context.Context, offering application.ServiceOffering, initial *application.ServiceOfferingVersion, actorID string) (application.OfferingDetail, error) {
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, offering.TenantID.String(), pgx.TxOptions{})
	if err != nil {
		return application.OfferingDetail{}, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	_, err = tx.Exec(ctx, `INSERT INTO service_offerings
		(tenant_id, project_id, id, code, name, description, category_code, status, row_version, created_at, created_by, updated_at, updated_by)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1, $9, $10, $9, $10)`,
		offering.TenantID, offering.ProjectID, offering.ID, offering.Code, offering.Name, offering.Description, offering.CategoryCode,
		offering.Status, offering.CreatedAt, actorID)
	if err != nil {
		var pgErr *pgconn.PgError
		if errors.As(err, &pgErr) && pgErr.Code == "23505" {
			return application.OfferingDetail{}, application.ErrConflict
		}
		return application.OfferingDetail{}, err
	}

	versions := make([]application.ServiceOfferingVersion, 0, 1)
	if initial != nil {
		ver := *initial
		ver.VersionNumber = 1
		_, err = tx.Exec(ctx, `INSERT INTO service_offering_versions
			(tenant_id, id, offering_id, version_number, status, workflow_type, workflow_version, intake_form_key, sla_policy_ref,
			 intake_mode, mfe_remote_name, mfe_route_path, external_url, required_capabilities, icon_key, display_order, intake_config,
			 document_requirements, notification_config, mdm_metadata, created_at, created_by)
			VALUES ($1, $2, $3, 1, 'DRAFT', $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)`,
			ver.TenantID, ver.ID, ver.OfferingID, ver.WorkflowType, ver.WorkflowVersion, ver.IntakeFormKey, ver.SLAPolicyRef,
			ver.IntakeMode, ver.MFERemoteName, ver.MFERoutePath, ver.ExternalURL, nonNilSlice(ver.RequiredCapabilities), ver.IconKey, ver.DisplayOrder, ver.IntakeConfig,
			ver.DocumentRequirements, ver.NotificationConfig, ver.MDMMetadata, ver.CreatedAt, ver.CreatedBy)
		if err != nil {
			return application.OfferingDetail{}, err
		}
		versions = append(versions, ver)
	}
	if err = tx.Commit(ctx); err != nil {
		return application.OfferingDetail{}, err
	}
	return application.OfferingDetail{Offering: offering, Versions: versions}, nil
}

func (s *Store) ListOfferings(ctx context.Context, tenantID uuid.UUID, statusFilter, projectID string, limit int) ([]application.ServiceOffering, error) {
	var result []application.ServiceOffering
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT
			o.tenant_id, COALESCE(o.project_id, ''), o.id, o.code, o.name, o.description, o.category_code, o.status, o.active_version_id, o.row_version, o.created_at, o.updated_at,
			v.id, v.version_number, v.status, v.workflow_type, v.workflow_version, v.intake_form_key, v.sla_policy_ref,
			v.intake_mode, v.mfe_remote_name, v.mfe_route_path, v.external_url, v.required_capabilities, v.icon_key, v.display_order, v.intake_config,
			v.document_requirements, v.notification_config, v.mdm_metadata, v.created_at, v.created_by, v.published_at, COALESCE(v.published_by, '')
			FROM service_offerings o
			LEFT JOIN service_offering_versions v ON v.tenant_id = o.tenant_id AND v.id = o.active_version_id
			WHERE o.tenant_id = $1 AND NOT o.is_deleted AND ($2 = '' OR o.status = $2) AND ($3 = '' OR o.project_id = $3)
			ORDER BY COALESCE(v.display_order, 100) ASC, o.updated_at DESC, o.id DESC LIMIT $4`, tenantID, statusFilter, projectID, limit)
		if err != nil {
			return err
		}
		defer rows.Close()

		result = make([]application.ServiceOffering, 0, limit)
		for rows.Next() {
			var o application.ServiceOffering
			var vID *uuid.UUID
			var vNum, vDisplayOrder *int
			var vStatus, vWFType, vWFVer, vForm, vSLA, vIntakeMode, vMFERemote, vMFERoute, vExtURL, vIconKey, vCreatedBy, vPubBy *string
			var vReqCaps []string
			var vIntakeCfg, vDocs, vNotif, vMDM []byte
			var vCreatedAt, vPubAt *time.Time
			if err = rows.Scan(
				&o.TenantID, &o.ProjectID, &o.ID, &o.Code, &o.Name, &o.Description, &o.CategoryCode, &o.Status, &o.ActiveVersionID, &o.Version, &o.CreatedAt, &o.UpdatedAt,
				&vID, &vNum, &vStatus, &vWFType, &vWFVer, &vForm, &vSLA,
				&vIntakeMode, &vMFERemote, &vMFERoute, &vExtURL, &vReqCaps, &vIconKey, &vDisplayOrder, &vIntakeCfg,
				&vDocs, &vNotif, &vMDM, &vCreatedAt, &vCreatedBy, &vPubAt, &vPubBy,
			); err != nil {
				return err
			}
			if vID != nil && vNum != nil && vStatus != nil && vWFType != nil && vWFVer != nil && vCreatedAt != nil && vCreatedBy != nil {
				orderVal := 100
				if vDisplayOrder != nil {
					orderVal = *vDisplayOrder
				}
				o.ActiveVersion = &application.ServiceOfferingVersion{
					TenantID:             o.TenantID,
					ID:                   *vID,
					OfferingID:           o.ID,
					VersionNumber:        *vNum,
					Status:               *vStatus,
					WorkflowType:         *vWFType,
					WorkflowVersion:      *vWFVer,
					IntakeFormKey:        derefString(vForm),
					SLAPolicyRef:         derefString(vSLA),
					IntakeMode:           derefString(vIntakeMode),
					MFERemoteName:        derefString(vMFERemote),
					MFERoutePath:         derefString(vMFERoute),
					ExternalURL:          derefString(vExtURL),
					RequiredCapabilities: vReqCaps,
					IconKey:              derefString(vIconKey),
					DisplayOrder:         orderVal,
					IntakeConfig:         vIntakeCfg,
					DocumentRequirements: vDocs,
					NotificationConfig:   vNotif,
					MDMMetadata:          vMDM,
					CreatedAt:            *vCreatedAt,
					CreatedBy:            *vCreatedBy,
					PublishedAt:          vPubAt,
					PublishedBy:          derefString(vPubBy),
				}
			}
			result = append(result, o)
		}
		return rows.Err()
	})
	if err != nil {
		return nil, err
	}
	return result, nil
}

func (s *Store) GetOfferingDetail(ctx context.Context, tenantID, offeringID uuid.UUID) (application.OfferingDetail, error) {
	var detail application.OfferingDetail
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		var o application.ServiceOffering
		err := tx.QueryRow(ctx, `SELECT tenant_id, COALESCE(project_id, ''), id, code, name, description, category_code, status, active_version_id, row_version, created_at, updated_at
			FROM service_offerings WHERE tenant_id = $1 AND id = $2 AND NOT is_deleted`, tenantID, offeringID).Scan(
			&o.TenantID, &o.ProjectID, &o.ID, &o.Code, &o.Name, &o.Description, &o.CategoryCode, &o.Status, &o.ActiveVersionID, &o.Version, &o.CreatedAt, &o.UpdatedAt)
		if errors.Is(err, pgx.ErrNoRows) {
			return application.ErrNotFound
		}
		if err != nil {
			return err
		}
		rows, err := tx.Query(ctx, `SELECT tenant_id, id, offering_id, version_number, status, workflow_type, workflow_version,
			intake_form_key, sla_policy_ref, intake_mode, mfe_remote_name, mfe_route_path, external_url, required_capabilities, icon_key, display_order, intake_config,
			document_requirements, notification_config, mdm_metadata, created_at, created_by, published_at, COALESCE(published_by, '')
			FROM service_offering_versions WHERE tenant_id = $1 AND offering_id = $2 ORDER BY version_number DESC`, tenantID, offeringID)
		if err != nil {
			return err
		}
		defer rows.Close()
		versions := make([]application.ServiceOfferingVersion, 0)
		for rows.Next() {
			var v application.ServiceOfferingVersion
			if err = rows.Scan(&v.TenantID, &v.ID, &v.OfferingID, &v.VersionNumber, &v.Status, &v.WorkflowType, &v.WorkflowVersion,
				&v.IntakeFormKey, &v.SLAPolicyRef, &v.IntakeMode, &v.MFERemoteName, &v.MFERoutePath, &v.ExternalURL, &v.RequiredCapabilities, &v.IconKey, &v.DisplayOrder, &v.IntakeConfig,
				&v.DocumentRequirements, &v.NotificationConfig, &v.MDMMetadata,
				&v.CreatedAt, &v.CreatedBy, &v.PublishedAt, &v.PublishedBy); err != nil {
				return err
			}
			if o.ActiveVersionID != nil && *o.ActiveVersionID == v.ID {
				cp := v
				o.ActiveVersion = &cp
			}
			versions = append(versions, v)
		}
		if err = rows.Err(); err != nil {
			return err
		}
		detail = application.OfferingDetail{Offering: o, Versions: versions}
		return nil
	})
	if err != nil {
		return application.OfferingDetail{}, err
	}
	return detail, nil
}

func (s *Store) CreateOfferingVersion(ctx context.Context, version application.ServiceOfferingVersion) (application.ServiceOfferingVersion, error) {
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, version.TenantID.String(), pgx.TxOptions{})
	if err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	var exists bool
	if err = tx.QueryRow(ctx, `SELECT true FROM service_offerings WHERE tenant_id = $1 AND id = $2 AND NOT is_deleted FOR UPDATE`,
		version.TenantID, version.OfferingID).Scan(&exists); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return application.ServiceOfferingVersion{}, application.ErrNotFound
		}
		return application.ServiceOfferingVersion{}, err
	}
	var nextNum int
	if err = tx.QueryRow(ctx, `SELECT COALESCE(MAX(version_number), 0) + 1 FROM service_offering_versions WHERE tenant_id = $1 AND offering_id = $2`,
		version.TenantID, version.OfferingID).Scan(&nextNum); err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	version.VersionNumber = nextNum
	_, err = tx.Exec(ctx, `INSERT INTO service_offering_versions
		(tenant_id, id, offering_id, version_number, status, workflow_type, workflow_version, intake_form_key, sla_policy_ref,
		 intake_mode, mfe_remote_name, mfe_route_path, external_url, required_capabilities, icon_key, display_order, intake_config,
		 document_requirements, notification_config, mdm_metadata, created_at, created_by)
		VALUES ($1, $2, $3, $4, 'DRAFT', $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)`,
		version.TenantID, version.ID, version.OfferingID, version.VersionNumber, version.WorkflowType, version.WorkflowVersion,
		version.IntakeFormKey, version.SLAPolicyRef,
		version.IntakeMode, version.MFERemoteName, version.MFERoutePath, version.ExternalURL, nonNilSlice(version.RequiredCapabilities), version.IconKey, version.DisplayOrder, version.IntakeConfig,
		version.DocumentRequirements, version.NotificationConfig, version.MDMMetadata, version.CreatedAt, version.CreatedBy)
	if err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	if _, err = tx.Exec(ctx, `UPDATE service_offerings SET updated_at = $3, updated_by = $4, row_version = row_version + 1
		WHERE tenant_id = $1 AND id = $2`, version.TenantID, version.OfferingID, version.CreatedAt, version.CreatedBy); err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	return version, tx.Commit(ctx)
}

func (s *Store) PublishOfferingVersion(ctx context.Context, tenantID, offeringID, versionID uuid.UUID, actorID string, now time.Time) (application.ServiceOfferingVersion, error) {
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenantID.String(), pgx.TxOptions{})
	if err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	var status string
	if err = tx.QueryRow(ctx, `SELECT status FROM service_offering_versions WHERE tenant_id = $1 AND offering_id = $2 AND id = $3 FOR UPDATE`,
		tenantID, offeringID, versionID).Scan(&status); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return application.ServiceOfferingVersion{}, application.ErrNotFound
		}
		return application.ServiceOfferingVersion{}, err
	}
	if status == "RETIRED" {
		return application.ServiceOfferingVersion{}, application.ErrConflict
	}
	if _, err = tx.Exec(ctx, `UPDATE service_offering_versions SET status = 'RETIRED'
		WHERE tenant_id = $1 AND offering_id = $2 AND status = 'PUBLISHED' AND id <> $3`, tenantID, offeringID, versionID); err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	var v application.ServiceOfferingVersion
	err = tx.QueryRow(ctx, `UPDATE service_offering_versions
		SET status = 'PUBLISHED', published_at = $4, published_by = $5
		WHERE tenant_id = $1 AND offering_id = $2 AND id = $3
		RETURNING tenant_id, id, offering_id, version_number, status, workflow_type, workflow_version,
			intake_form_key, sla_policy_ref, intake_mode, mfe_remote_name, mfe_route_path, external_url, required_capabilities, icon_key, display_order, intake_config,
			document_requirements, notification_config, mdm_metadata,
			created_at, created_by, published_at, COALESCE(published_by, '')`,
		tenantID, offeringID, versionID, now, actorID).Scan(
		&v.TenantID, &v.ID, &v.OfferingID, &v.VersionNumber, &v.Status, &v.WorkflowType, &v.WorkflowVersion,
		&v.IntakeFormKey, &v.SLAPolicyRef, &v.IntakeMode, &v.MFERemoteName, &v.MFERoutePath, &v.ExternalURL, &v.RequiredCapabilities, &v.IconKey, &v.DisplayOrder, &v.IntakeConfig,
		&v.DocumentRequirements, &v.NotificationConfig, &v.MDMMetadata,
		&v.CreatedAt, &v.CreatedBy, &v.PublishedAt, &v.PublishedBy)
	if err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	if _, err = tx.Exec(ctx, `UPDATE service_offerings
		SET status = 'ACTIVE', active_version_id = $3, updated_at = $4, updated_by = $5, row_version = row_version + 1
		WHERE tenant_id = $1 AND id = $2`, tenantID, offeringID, versionID, now, actorID); err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	return v, tx.Commit(ctx)
}

func (s *Store) RetireOfferingVersion(ctx context.Context, tenantID, offeringID, versionID uuid.UUID, actorID string, now time.Time) (application.ServiceOfferingVersion, error) {
	tx, err := pgtenant.BeginPgxTenantTx(ctx, s.pool, tenantID.String(), pgx.TxOptions{})
	if err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	defer func() { _ = tx.Rollback(ctx) }()

	var v application.ServiceOfferingVersion
	err = tx.QueryRow(ctx, `UPDATE service_offering_versions SET status = 'RETIRED'
		WHERE tenant_id = $1 AND offering_id = $2 AND id = $3
		RETURNING tenant_id, id, offering_id, version_number, status, workflow_type, workflow_version,
			intake_form_key, sla_policy_ref, intake_mode, mfe_remote_name, mfe_route_path, external_url, required_capabilities, icon_key, display_order, intake_config,
			document_requirements, notification_config, mdm_metadata,
			created_at, created_by, published_at, COALESCE(published_by, '')`,
		tenantID, offeringID, versionID).Scan(
		&v.TenantID, &v.ID, &v.OfferingID, &v.VersionNumber, &v.Status, &v.WorkflowType, &v.WorkflowVersion,
		&v.IntakeFormKey, &v.SLAPolicyRef, &v.IntakeMode, &v.MFERemoteName, &v.MFERoutePath, &v.ExternalURL, &v.RequiredCapabilities, &v.IconKey, &v.DisplayOrder, &v.IntakeConfig,
		&v.DocumentRequirements, &v.NotificationConfig, &v.MDMMetadata,
		&v.CreatedAt, &v.CreatedBy, &v.PublishedAt, &v.PublishedBy)
	if errors.Is(err, pgx.ErrNoRows) {
		return application.ServiceOfferingVersion{}, application.ErrNotFound
	}
	if err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	if _, err = tx.Exec(ctx, `UPDATE service_offerings
		SET active_version_id = CASE WHEN active_version_id = $3 THEN NULL ELSE active_version_id END,
			status = CASE WHEN active_version_id = $3 THEN 'ARCHIVED' ELSE status END,
			updated_at = $4, updated_by = $5, row_version = row_version + 1
		WHERE tenant_id = $1 AND id = $2`, tenantID, offeringID, versionID, now, actorID); err != nil {
		return application.ServiceOfferingVersion{}, err
	}
	return v, tx.Commit(ctx)
}

func (s *Store) GetOfferingVersion(ctx context.Context, tenantID, versionID uuid.UUID) (application.ServiceOfferingVersion, error) {
	var v application.ServiceOfferingVersion
	err := pgtenant.WithPgxTenantReadTx(ctx, s.pool, tenantID.String(), func(ctx context.Context, tx pgx.Tx) error {
		return tx.QueryRow(ctx, `SELECT tenant_id, id, offering_id, version_number, status, workflow_type, workflow_version,
			intake_form_key, sla_policy_ref, intake_mode, mfe_remote_name, mfe_route_path, external_url, required_capabilities, icon_key, display_order, intake_config,
			document_requirements, notification_config, mdm_metadata,
			created_at, created_by, published_at, COALESCE(published_by, '')
			FROM service_offering_versions WHERE tenant_id = $1 AND id = $2`, tenantID, versionID).Scan(
			&v.TenantID, &v.ID, &v.OfferingID, &v.VersionNumber, &v.Status, &v.WorkflowType, &v.WorkflowVersion,
			&v.IntakeFormKey, &v.SLAPolicyRef, &v.IntakeMode, &v.MFERemoteName, &v.MFERoutePath, &v.ExternalURL, &v.RequiredCapabilities, &v.IconKey, &v.DisplayOrder, &v.IntakeConfig,
			&v.DocumentRequirements, &v.NotificationConfig, &v.MDMMetadata,
			&v.CreatedAt, &v.CreatedBy, &v.PublishedAt, &v.PublishedBy)
	})
	if errors.Is(err, pgx.ErrNoRows) {
		return application.ServiceOfferingVersion{}, application.ErrNotFound
	}
	return v, err
}

func nonNilSlice(values []string) []string {
	if values == nil {
		return []string{}
	}
	return values
}

func derefString(v *string) string {
	if v == nil {
		return ""
	}
	return *v
}
