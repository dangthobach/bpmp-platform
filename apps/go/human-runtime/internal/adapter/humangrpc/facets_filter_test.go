package humangrpc

import (
	"context"
	"testing"
	"time"

	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/application"
	"github.com/dangthobach/bpmp-platform/apps/go/human-runtime/internal/domain"
	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	humanv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/human/v1"
)

type recordingFilteredQuery struct {
	testQuery
	gotFilter        application.WorkItemFilter
	gotIncludeDone   bool
	filteredItems    []domain.WorkItem
	filteredTotal    uint64
	facetsToReturn   application.WorkItemFacets
}

func (q *recordingFilteredQuery) ListWorkItemsFiltered(
	_ context.Context,
	_, _ string,
	_ []string,
	_ application.WorkItemListScope,
	filter application.WorkItemFilter,
	_ int,
	_ *application.PageCursor,
) ([]domain.WorkItem, *application.PageCursor, uint64, error) {
	q.gotFilter = filter
	return q.filteredItems, nil, q.filteredTotal, nil
}

func (q *recordingFilteredQuery) GetWorkItemFacets(
	_ context.Context,
	_, _ string,
	_ []string,
	includeCompleted bool,
) (application.WorkItemFacets, error) {
	q.gotIncludeDone = includeCompleted
	return q.facetsToReturn, nil
}

func TestListWorkItemsForwardsProductApplicationFiltersAndBusinessFields(t *testing.T) {
	now := time.Date(2026, 12, 3, 14, 0, 0, 0, time.UTC)
	query := &recordingFilteredQuery{
		filteredItems: []domain.WorkItem{{
			TenantID:        "tenant-a",
			ID:              "wi-101",
			InstanceID:      "inst-101",
			WorkflowType:    "nclos_sdd",
			WorkflowVersion: "v1",
			NodeID:          "ksv_duyet",
			Status:          domain.WorkItemActive,
			Assignment:      domain.Assignment{AssigneeID: "actor-1"},
			Version:         3,
			CreatedAt:       now.Add(-time.Hour),
			UpdatedAt:       now,
			RecordCode:      "12_11_2026_007_437",
			ProductCode:     "NCLOS_GROUP",
			ApplicationCode: "SDD",
			CustomerCode:    "CIF884218",
			CustomerName:    "CONG TY TNHH TM DICH VU A",
			BranchCode:      "VN0010437",
			BranchName:      "VPBANK SONG CONG",
			CreatedBy:       "ext-cmc-thanhth",
		}},
		filteredTotal: 1,
	}
	verifier := &testVerifier{
		actor: application.ActorIdentity{
			ActorID:      "actor-1",
			Groups:       map[string]struct{}{"credit_ops": {}},
			Capabilities: map[string]struct{}{"task.read": {}},
		},
	}
	svc, err := application.NewService(&testStore{}, &testEngine{}, testPolicy)
	if err != nil {
		t.Fatal(err)
	}
	server, err := New(svc, query, verifier, testPolicy, func() time.Time { return now })
	if err != nil {
		t.Fatal(err)
	}

	fromMS := uint64(now.Add(-24 * time.Hour).UnixMilli())
	toMS := uint64(now.UnixMilli())
	res, err := server.ListWorkItems(context.Background(), &humanv1.ListWorkItemsRequest{
		TenantId:         "tenant-a",
		PageSize:         20,
		Scope:            humanv1.WorkItemListScope_WORK_ITEM_LIST_SCOPE_ALL,
		ActorProof:       &authv1.ActorProof{Type: authv1.ActorProofType_ACTOR_PROOF_TYPE_ORIGINAL_JWT, SignedProof: []byte("tok")},
		ProductCode:      "NCLOS_GROUP",
		ApplicationCode:  "SDD",
		WorkflowType:     "nclos_sdd",
		NodeId:           "ksv_duyet",
		TimeType:         "created",
		FromEpochMs:      fromMS,
		ToEpochMs:        toMS,
		Keyword:          "CIF884218",
		IncludeCompleted: true,
		SortBy:           "record_code",
		SortDir:          "asc",
	})
	if err != nil {
		t.Fatalf("ListWorkItems failed: %v", err)
	}
	if query.gotFilter.ProductCode != "NCLOS_GROUP" || query.gotFilter.ApplicationCode != "SDD" ||
		query.gotFilter.WorkflowType != "nclos_sdd" || query.gotFilter.NodeID != "ksv_duyet" ||
		query.gotFilter.Keyword != "CIF884218" || !query.gotFilter.IncludeCompleted ||
		query.gotFilter.SortBy != "record_code" || query.gotFilter.SortDir != "asc" {
		t.Fatalf("unexpected filter forwarded: %+v", query.gotFilter)
	}
	if res.GetTotalCount() != 1 || len(res.GetWorkItems()) != 1 {
		t.Fatalf("expected 1 work item, got total=%d len=%d", res.GetTotalCount(), len(res.GetWorkItems()))
	}
	wi := res.GetWorkItems()[0]
	if wi.GetRecordCode() != "12_11_2026_007_437" || wi.GetProductCode() != "NCLOS_GROUP" ||
		wi.GetApplicationCode() != "SDD" || wi.GetCustomerCode() != "CIF884218" ||
		wi.GetBranchCode() != "VN0010437" || wi.GetCreatedBy() != "ext-cmc-thanhth" ||
		wi.GetCreatedAtEpochMs() == 0 {
		t.Fatalf("business summary fields were not mapped to proto: %+v", wi)
	}
}

func TestGetWorkItemFacetsReturnsProductAndApplicationCounts(t *testing.T) {
	now := time.Date(2026, 12, 3, 14, 0, 0, 0, time.UTC)
	query := &recordingFilteredQuery{
		facetsToReturn: application.WorkItemFacets{
			MyCount:    5,
			TotalCount: 10,
			ByProduct: []application.ProductFacetCount{
				{ProductCode: "NCLOS_GROUP", Count: 3},
				{ProductCode: "BGTEE", Count: 1},
			},
			ByApplication: []application.ApplicationFacetCount{
				{ProductCode: "NCLOS_GROUP", ApplicationCode: "SDD", Count: 2},
				{ProductCode: "NCLOS_GROUP", ApplicationCode: "NCLOS", Count: 1},
			},
		},
	}
	verifier := &testVerifier{
		actor: application.ActorIdentity{
			ActorID:      "actor-1",
			Groups:       map[string]struct{}{"credit_ops": {}},
			Capabilities: map[string]struct{}{"task.read": {}},
		},
	}
	svc, err := application.NewService(&testStore{}, &testEngine{}, testPolicy)
	if err != nil {
		t.Fatal(err)
	}
	server, err := New(svc, query, verifier, testPolicy, func() time.Time { return now })
	if err != nil {
		t.Fatal(err)
	}

	res, err := server.GetWorkItemFacets(context.Background(), &humanv1.GetWorkItemFacetsRequest{
		TenantId:         "tenant-a",
		IncludeCompleted: true,
		ActorProof:       &authv1.ActorProof{Type: authv1.ActorProofType_ACTOR_PROOF_TYPE_ORIGINAL_JWT, SignedProof: []byte("tok")},
	})
	if err != nil {
		t.Fatalf("GetWorkItemFacets failed: %v", err)
	}
	if !query.gotIncludeDone || res.GetMyCount() != 5 || res.GetTotalCount() != 10 {
		t.Fatalf("unexpected facets response: %+v", res)
	}
	if len(res.GetByProduct()) != 2 || len(res.GetByApplication()) != 2 {
		t.Fatalf("expected 2 product facets and 2 application facets, got %d / %d", len(res.GetByProduct()), len(res.GetByApplication()))
	}
}
