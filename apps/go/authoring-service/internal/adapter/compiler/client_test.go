package compiler

import (
	"context"
	"testing"

	compilerv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/compiler/v1"
	"google.golang.org/grpc"
)

type stubCompilerRPC struct {
	validateResp *compilerv1.ValidateBpmnResponse
}

func (s stubCompilerRPC) CompileBpmn(context.Context, *compilerv1.CompileBpmnRequest, ...grpc.CallOption) (*compilerv1.CompileBpmnResponse, error) {
	return nil, nil
}
func (s stubCompilerRPC) GetWIRArtifact(context.Context, *compilerv1.GetWIRArtifactRequest, ...grpc.CallOption) (*compilerv1.GetWIRArtifactResponse, error) {
	return nil, nil
}
func (s stubCompilerRPC) ValidateBpmn(context.Context, *compilerv1.ValidateBpmnRequest, ...grpc.CallOption) (*compilerv1.ValidateBpmnResponse, error) {
	return s.validateResp, nil
}
func (s stubCompilerRPC) ValidateDmn(context.Context, *compilerv1.ValidateDmnRequest, ...grpc.CallOption) (*compilerv1.ValidateDmnResponse, error) {
	return nil, nil
}

func TestValidateBPMNAllowsWarningsAndInfoOnValidModel(t *testing.T) {
	client, err := New(stubCompilerRPC{
		validateResp: &compilerv1.ValidateBpmnResponse{
			Valid: true,
			Diagnostics: []*compilerv1.Diagnostic{
				{Code: "BPMN_W001", Severity: "WARNING", Message: "Missing SLA", ElementId: "task_1", Line: 10, Column: 4},
				{Code: "BPMN_I001", Severity: "INFO", Message: "Using Standard profile", ElementId: "proc_1", Line: 2, Column: 1},
			},
		},
	})
	if err != nil {
		t.Fatalf("new client: %v", err)
	}
	diags, err := client.ValidateBPMN(context.Background(), "tenant-1", "model-1", 1, "<bpmn:definitions/>")
	if err != nil {
		t.Fatalf("expected valid model with WARNING/INFO to succeed, got error: %v", err)
	}
	if len(diags) != 2 || diags[0].Severity != "WARNING" || diags[1].Severity != "INFO" {
		t.Fatalf("unexpected diagnostics: %+v", diags)
	}
}

func TestValidateBPMNRejectsErrorDiagnosticOnValidModel(t *testing.T) {
	client, err := New(stubCompilerRPC{
		validateResp: &compilerv1.ValidateBpmnResponse{
			Valid: true,
			Diagnostics: []*compilerv1.Diagnostic{
				{Code: "BPMN_E001", Severity: "ERROR", Message: "Invalid gateway"},
			},
		},
	})
	if err != nil {
		t.Fatalf("new client: %v", err)
	}
	if _, err := client.ValidateBPMN(context.Background(), "tenant-1", "model-1", 1, "<bpmn:definitions/>"); err == nil {
		t.Fatal("expected valid=true with ERROR diagnostic to fail closed")
	}
}
