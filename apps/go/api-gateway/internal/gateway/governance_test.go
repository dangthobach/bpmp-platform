package gateway

import (
	"context"
	"testing"

	governancev1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/governance/v1"
	"google.golang.org/grpc"
)

type stubGovernanceClient struct {
	lastCreate *governancev1.CreateApprovalRequest
	lastGet    *governancev1.GetApprovalRequest
}

func (s *stubGovernanceClient) CreateApproval(_ context.Context, in *governancev1.CreateApprovalRequest, _ ...grpc.CallOption) (*governancev1.CreateApprovalResponse, error) {
	s.lastCreate = in
	return &governancev1.CreateApprovalResponse{Approval: &governancev1.ApprovalRequestView{RequestId: in.RequestId, Status: governancev1.ApprovalRequestStatus_APPROVAL_REQUEST_STATUS_PENDING}}, nil
}
func (s *stubGovernanceClient) RecordApproval(_ context.Context, in *governancev1.RecordApprovalRequest, _ ...grpc.CallOption) (*governancev1.RecordApprovalResponse, error) {
	return &governancev1.RecordApprovalResponse{Approval: &governancev1.ApprovalRequestView{RequestId: in.RequestId, Status: governancev1.ApprovalRequestStatus_APPROVAL_REQUEST_STATUS_APPROVED}}, nil
}
func (s *stubGovernanceClient) SubmitApproval(_ context.Context, in *governancev1.SubmitApprovalRequest, _ ...grpc.CallOption) (*governancev1.SubmitApprovalResponse, error) {
	return &governancev1.SubmitApprovalResponse{Approval: &governancev1.ApprovalRequestView{RequestId: in.RequestId, Status: governancev1.ApprovalRequestStatus_APPROVAL_REQUEST_STATUS_COMMITTED}}, nil
}
func (s *stubGovernanceClient) GetApproval(_ context.Context, in *governancev1.GetApprovalRequest, _ ...grpc.CallOption) (*governancev1.GetApprovalResponse, error) {
	s.lastGet = in
	return &governancev1.GetApprovalResponse{Approval: &governancev1.ApprovalRequestView{RequestId: in.RequestId, Status: governancev1.ApprovalRequestStatus_APPROVAL_REQUEST_STATUS_PENDING}}, nil
}

func TestWithGovernanceApprovalOptionValidation(t *testing.T) {
	if err := WithGovernanceApproval(nil)(&Handler{}); err == nil {
		t.Fatalf("expected error on nil governance client")
	}
	h := &Handler{}
	if err := WithGovernanceApproval(&stubGovernanceClient{})(h); err != nil || h.governance == nil {
		t.Fatalf("expected valid governance client option, got err=%v", err)
	}
}
