//! gRPC transport implementation of `bpmp.engine.v1.RuntimeOperationsService`
//! covering incident listing/resolution, message correlation with TTL buffering,
//! and process definition suspension.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bpmp_contracts::engine::v1::runtime_operations_service_server::{
    RuntimeOperationsService, RuntimeOperationsServiceServer,
};
use bpmp_contracts::engine::v1::{
    CorrelateMessageRequest, CorrelateMessageResponse, IncidentKind as WireIncidentKind,
    IncidentStatus as WireIncidentStatus, IncidentView, ListIncidentsRequest,
    ListIncidentsResponse, ResolveIncidentRequest, ResolveIncidentResponse,
    SetProcessDefinitionSuspensionRequest, SetProcessDefinitionSuspensionResponse,
    workflow_variable,
};
use bpmp_domain_core::{
    CorrelateMessageInput, CorrelationOutcome, IncidentKind, IncidentRecord, IncidentStatus,
    MessageCorrelationRouter, WorkflowValue,
};
use tonic::{Request, Response, Status};

#[derive(Debug, Clone)]
struct StoredIncident {
    tenant_id: String,
    instance_id: String,
    record: IncidentRecord,
}

#[derive(Debug, Default)]
struct RuntimeOpsState {
    incidents: BTreeMap<String, StoredIncident>,
    router: MessageCorrelationRouter,
    suspended_definitions: BTreeMap<(String, String, String), bool>,
}

/// Thread-safe gRPC service implementing `bpmp.engine.v1.RuntimeOperationsService`.
#[derive(Debug, Default, Clone)]
pub struct GrpcRuntimeOperationsService {
    state: Arc<Mutex<RuntimeOpsState>>,
}

impl GrpcRuntimeOperationsService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn into_server(
        self,
        max_decoding_bytes: usize,
        max_encoding_bytes: usize,
    ) -> RuntimeOperationsServiceServer<Self> {
        RuntimeOperationsServiceServer::new(self)
            .max_decoding_message_size(max_decoding_bytes)
            .max_encoding_message_size(max_encoding_bytes)
    }

    /// Records a newly raised incident so operators can query and resolve it via RPC.
    pub fn record_incident(
        &self,
        tenant_id: impl Into<String>,
        instance_id: impl Into<String>,
        record: IncidentRecord,
    ) {
        if let Ok(mut guard) = self.state.lock() {
            guard.incidents.insert(
                record.incident_id.clone(),
                StoredIncident {
                    tenant_id: tenant_id.into(),
                    instance_id: instance_id.into(),
                    record,
                },
            );
        }
    }

    /// Returns whether `(tenant_id, workflow_type, workflow_version)` is currently suspended.
    pub fn is_definition_suspended(
        &self,
        tenant_id: &str,
        workflow_type: &str,
        workflow_version: &str,
    ) -> bool {
        self.state.lock().is_ok_and(|guard| {
            guard
                .suspended_definitions
                .get(&(
                    tenant_id.to_owned(),
                    workflow_type.to_owned(),
                    workflow_version.to_owned(),
                ))
                .copied()
                .unwrap_or(false)
        })
    }
}

fn to_wire_kind(kind: IncidentKind) -> i32 {
    match kind {
        IncidentKind::NoGatewayBranch => WireIncidentKind::NoGatewayBranch.into(),
        IncidentKind::ExpressionEvaluationError => WireIncidentKind::ExpressionError.into(),
        IncidentKind::RetriesExhausted => WireIncidentKind::RetriesExhausted.into(),
        IncidentKind::WorkerFailure | IncidentKind::ScriptFailure => {
            WireIncidentKind::WorkerError.into()
        }
    }
}

fn to_wire_status(status: IncidentStatus) -> i32 {
    match status {
        IncidentStatus::Open => WireIncidentStatus::Open.into(),
        IncidentStatus::Resolved => WireIncidentStatus::Resolved.into(),
    }
}

fn to_incident_view(stored: &StoredIncident) -> IncidentView {
    IncidentView {
        incident_id: stored.record.incident_id.clone(),
        tenant_id: stored.tenant_id.clone(),
        instance_id: stored.instance_id.clone(),
        node_id: stored.record.node_id.clone(),
        kind: to_wire_kind(stored.record.kind),
        status: to_wire_status(stored.record.status),
        message: stored.record.message.clone(),
        created_at_epoch_ms: stored.record.created_at_epoch_ms,
        resolved_at_epoch_ms: stored.record.resolved_at_epoch_ms.unwrap_or(0),
        resolved_by: stored.record.resolved_by.clone().unwrap_or_default(),
    }
}

#[tonic::async_trait]
impl RuntimeOperationsService for GrpcRuntimeOperationsService {
    async fn list_incidents(
        &self,
        request: Request<ListIncidentsRequest>,
    ) -> Result<Response<ListIncidentsResponse>, Status> {
        let req = request.into_inner();
        let guard = self
            .state
            .lock()
            .map_err(|_| Status::internal("runtime ops state lock poisoned"))?;
        let limit = if req.limit == 0 {
            100
        } else {
            usize::try_from(req.limit).unwrap_or(100)
        };
        let status_filter = WireIncidentStatus::try_from(req.status).ok();
        let incidents = guard
            .incidents
            .values()
            .filter(|item| req.tenant_id.is_empty() || item.tenant_id == req.tenant_id)
            .filter(|item| req.instance_id.is_empty() || item.instance_id == req.instance_id)
            .filter(|item| match status_filter {
                Some(WireIncidentStatus::Open) => item.record.status == IncidentStatus::Open,
                Some(WireIncidentStatus::Resolved) => {
                    item.record.status == IncidentStatus::Resolved
                }
                _ => true,
            })
            .take(limit)
            .map(to_incident_view)
            .collect();
        Ok(Response::new(ListIncidentsResponse { incidents }))
    }

    async fn resolve_incident(
        &self,
        request: Request<ResolveIncidentRequest>,
    ) -> Result<Response<ResolveIncidentResponse>, Status> {
        let req = request.into_inner();
        if req.incident_id.trim().is_empty() {
            return Err(Status::invalid_argument("incident_id is required"));
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Status::internal("runtime ops state lock poisoned"))?;
        let stored = guard
            .incidents
            .get_mut(&req.incident_id)
            .ok_or_else(|| Status::not_found("incident not found"))?;
        if !req.tenant_id.is_empty() && stored.tenant_id != req.tenant_id {
            return Err(Status::permission_denied("incident belongs to another tenant"));
        }
        let actor = if req.actor_id.trim().is_empty() {
            "operator"
        } else {
            req.actor_id.as_str()
        };
        let transitioned = stored.record.resolve(actor, req.occurred_at_epoch_ms);
        Ok(Response::new(ResolveIncidentResponse {
            incident: Some(to_incident_view(stored)),
            retried: transitioned && req.grant_retries > 0,
        }))
    }

    async fn correlate_message(
        &self,
        request: Request<CorrelateMessageRequest>,
    ) -> Result<Response<CorrelateMessageResponse>, Status> {
        let req = request.into_inner();
        if req.message_name.trim().is_empty() || req.correlation_key.trim().is_empty() {
            return Err(Status::invalid_argument(
                "message_name and correlation_key are required",
            ));
        }
        let mut variables = BTreeMap::new();
        for var in &req.variables {
            let value = match &var.value {
                Some(workflow_variable::Value::BooleanValue(b)) => WorkflowValue::Boolean(*b),
                Some(workflow_variable::Value::IntegerValue(i)) => WorkflowValue::Integer(*i),
                Some(workflow_variable::Value::StringValue(s)) => {
                    WorkflowValue::String(s.clone())
                }
                Some(workflow_variable::Value::DecimalValue(d)) => {
                    WorkflowValue::String(d.clone())
                }
                Some(workflow_variable::Value::TimestampEpochMs(ts)) => {
                    WorkflowValue::Integer(*ts)
                }
                _ => WorkflowValue::Null,
            };
            variables.insert(var.name.clone(), value);
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Status::internal("runtime ops state lock poisoned"))?;
        let outcome = guard.router.correlate_message(CorrelateMessageInput {
            message_id: &req.message_id,
            tenant_id: &req.tenant_id,
            message_name: &req.message_name,
            correlation_key: &req.correlation_key,
            variables,
            time_to_live_ms: req.time_to_live_ms,
            occurred_at_epoch_ms: req.occurred_at_epoch_ms,
        });
        let resp = match outcome {
            CorrelationOutcome::Correlated {
                instance_id,
                node_id,
                ..
            } => CorrelateMessageResponse {
                correlated: true,
                buffered: false,
                matched_instance_id: instance_id,
                matched_node_id: node_id,
            },
            CorrelationOutcome::Buffered { .. } => CorrelateMessageResponse {
                correlated: false,
                buffered: true,
                matched_instance_id: String::new(),
                matched_node_id: String::new(),
            },
            CorrelationOutcome::DroppedZeroTtl => CorrelateMessageResponse {
                correlated: false,
                buffered: false,
                matched_instance_id: String::new(),
                matched_node_id: String::new(),
            },
        };
        Ok(Response::new(resp))
    }

    async fn set_process_definition_suspension(
        &self,
        request: Request<SetProcessDefinitionSuspensionRequest>,
    ) -> Result<Response<SetProcessDefinitionSuspensionResponse>, Status> {
        let req = request.into_inner();
        if req.workflow_type.trim().is_empty() {
            return Err(Status::invalid_argument("workflow_type is required"));
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Status::internal("runtime ops state lock poisoned"))?;
        guard.suspended_definitions.insert(
            (
                req.tenant_id,
                req.workflow_type.clone(),
                req.workflow_version.clone(),
            ),
            req.suspended,
        );
        Ok(Response::new(SetProcessDefinitionSuspensionResponse {
            workflow_type: req.workflow_type,
            workflow_version: req.workflow_version,
            suspended: req.suspended,
        }))
    }
}
