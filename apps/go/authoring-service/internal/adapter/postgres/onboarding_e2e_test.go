package postgres

import (
	"context"
	"crypto/sha256"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/authoring-service/internal/application"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

func TestServiceOnboardingAndCrossProjectIsolationE2E(t *testing.T) {
	dsn := os.Getenv("AUTHORING_POSTGRES_DSN")
	if dsn == "" {
		t.Skip("AUTHORING_POSTGRES_DSN is not configured")
	}
	ctx := context.Background()
	admin, err := pgxpool.New(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	schema := "authoring_e2e_" + uuid.NewString()[:8]
	if _, err = admin.Exec(ctx, "CREATE SCHEMA "+schema); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = admin.Exec(ctx, "DROP SCHEMA "+schema+" CASCADE") }()

	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.RuntimeParams["search_path"] = schema
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()

	_, thisFile, _, _ := runtime.Caller(0)
	migrationDir := filepath.Join(filepath.Dir(thisFile), "..", "..", "..", "..", "..", "..", "db", "authoring-service", "migrations")
	migrations, err := filepath.Glob(filepath.Join(migrationDir, "*.sql"))
	if err != nil {
		t.Fatal(err)
	}
	sort.Strings(migrations)
	for _, migration := range migrations {
		sqlBytes, readErr := os.ReadFile(migration)
		if readErr != nil {
			t.Fatal(readErr)
		}
		if _, err = pool.Exec(ctx, string(sqlBytes)); err != nil {
			t.Fatalf("apply %s: %v", filepath.Base(migration), err)
		}
	}

	store, err := New(pool)
	if err != nil {
		t.Fatal(err)
	}

	tenantID := uuid.NewString()
	actorID := uuid.NewString()
	now := time.Now().UTC().Truncate(time.Microsecond)
	digestA := sha256.Sum256([]byte("create-sme"))
	digestB := sha256.Sum256([]byte("create-retail"))

	// 1. Onboard 2 distinct services (projects) within the same tenant.
	smeProj, dup, err := store.CreateProject(ctx, application.AuthoringProject{
		ID: uuid.NewString(), TenantID: tenantID, ProjectKey: "SME", Name: "SME Lending",
		Description: "SME Loan Service", Status: "ACTIVE", CreatedAt: now, UpdatedAt: now,
	}, actorID, uuid.NewString(), "idem-sme", "corr-1", digestA[:])
	if err != nil || dup {
		t.Fatalf("create SME project: dup=%v err=%v", dup, err)
	}
	retailProj, dup, err := store.CreateProject(ctx, application.AuthoringProject{
		ID: uuid.NewString(), TenantID: tenantID, ProjectKey: "RETAIL", Name: "Retail Card",
		Description: "Retail Card Service", Status: "ACTIVE", CreatedAt: now, UpdatedAt: now,
	}, actorID, uuid.NewString(), "idem-retail", "corr-2", digestB[:])
	if err != nil || dup {
		t.Fatalf("create Retail project: dup=%v err=%v", dup, err)
	}

	// 2. Verify atomic onboarding provisioned default KeywordProfile + PROJECT assignment for each service.
	resolvedSME, found, err := store.ResolveKeywordProfile(ctx, tenantID, smeProj.ID, "", "", actorID, nil)
	if err != nil || !found {
		t.Fatalf("resolve SME default keyword profile: found=%v err=%v", found, err)
	}
	if resolvedSME.Profile.ProjectID != smeProj.ID || resolvedSME.MatchedScopeType != "PROJECT" {
		t.Fatalf("unexpected SME resolved profile: %+v", resolvedSME)
	}
	resolvedRetail, found, err := store.ResolveKeywordProfile(ctx, tenantID, retailProj.ID, "", "", actorID, nil)
	if err != nil || !found {
		t.Fatalf("resolve Retail default keyword profile: found=%v err=%v", found, err)
	}
	if resolvedRetail.Profile.ProjectID != retailProj.ID || resolvedRetail.Profile.ID == resolvedSME.Profile.ID {
		t.Fatalf("expected isolated keyword profiles per project: sme=%s retail=%s", resolvedSME.Profile.ID, resolvedRetail.Profile.ID)
	}

	// 3. Create one ProcessModel + Version under each project and verify GetProcessModelVersion returns ProjectID.
	smeModelID, smeVerID := uuid.NewString(), uuid.NewString()
	retailModelID, retailVerID := uuid.NewString(), uuid.NewString()
	_, err = pool.Exec(ctx, `INSERT INTO process_models(tenant_id,id,project_id,model_key,name,created_by,updated_by) VALUES($1,$2,$3,'sme-disbursement','SME Disbursement',$4,$4)`,
		tenantID, smeModelID, smeProj.ID, actorID)
	if err != nil {
		t.Fatal(err)
	}
	_, err = pool.Exec(ctx, `INSERT INTO process_models(tenant_id,id,project_id,model_key,name,created_by,updated_by) VALUES($1,$2,$3,'retail-card-issue','Retail Card Issue',$4,$4)`,
		tenantID, retailModelID, retailProj.ID, actorID)
	if err != nil {
		t.Fatal(err)
	}
	_, err = pool.Exec(ctx, `INSERT INTO process_model_versions(tenant_id,id,process_model_id,version_num,source_revision,bpmn_xml,content_hash,created_by,created_at,version_tag,summary) VALUES($1,$2,$3,1,1,'<definitions/>',$4,$5,$6,'v1','init')`,
		tenantID, smeVerID, smeModelID, make([]byte, 32), actorID, now)
	if err != nil {
		t.Fatal(err)
	}
	_, err = pool.Exec(ctx, `INSERT INTO process_model_versions(tenant_id,id,process_model_id,version_num,source_revision,bpmn_xml,content_hash,created_by,created_at,version_tag,summary) VALUES($1,$2,$3,1,1,'<definitions/>',$4,$5,$6,'v1','init')`,
		tenantID, retailVerID, retailModelID, make([]byte, 32), actorID, now)
	if err != nil {
		t.Fatal(err)
	}

	ver, err := store.GetProcessModelVersion(ctx, tenantID, smeModelID, smeVerID)
	if err != nil {
		t.Fatal(err)
	}
	if ver.ProjectID != smeProj.ID {
		t.Fatalf("expected version.ProjectID=%s, got %q", smeProj.ID, ver.ProjectID)
	}

	// 4. Verify ListModelsInProject strictly isolates models by project_id.
	smeModels, _, err := store.ListModelsInProject(ctx, tenantID, smeProj.ID, "", "", 50)
	if err != nil {
		t.Fatal(err)
	}
	if len(smeModels) != 1 || smeModels[0].ID != smeModelID {
		t.Fatalf("expected exactly 1 SME model, got %+v", smeModels)
	}
	retailModels, _, err := store.ListModelsInProject(ctx, tenantID, retailProj.ID, "", "", 50)
	if err != nil {
		t.Fatal(err)
	}
	if len(retailModels) != 1 || retailModels[0].ID != retailModelID {
		t.Fatalf("expected exactly 1 Retail model, got %+v", retailModels)
	}
}
