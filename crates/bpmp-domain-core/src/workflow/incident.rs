//! Runtime incident lifecycle and message correlation domain primitives.
//!
//! Incidents pause a failing token on its current node instead of losing state or
//! silently aborting the command, allowing operators to inspect, patch variables,
//! and resolve/retry deterministically.

use std::collections::BTreeMap;

use crate::{DomainError, WorkflowValue};

/// Classification of runtime incidents raised during workflow execution.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub enum IncidentKind {
    NoGatewayBranch,
    ExpressionError,
    RetriesExhausted,
    WorkerError,
}

/// Lifecycle state of an incident.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum IncidentStatus {
    Open,
    Resolved,
}

/// Durable record of a runtime incident attached to an active node token.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct IncidentRecord {
    pub incident_id: String,
    pub node_id: String,
    pub kind: IncidentKind,
    pub status: IncidentStatus,
    pub message: String,
    pub created_at_epoch_ms: u64,
    pub resolved_at_epoch_ms: Option<u64>,
    pub resolved_by: Option<String>,
}

impl IncidentRecord {
    pub fn raise(
        incident_id: impl Into<String>,
        node_id: impl Into<String>,
        kind: IncidentKind,
        message: impl Into<String>,
        occurred_at_epoch_ms: u64,
    ) -> Self {
        Self {
            incident_id: incident_id.into(),
            node_id: node_id.into(),
            kind,
            status: IncidentStatus::Open,
            message: message.into(),
            created_at_epoch_ms: occurred_at_epoch_ms,
            resolved_at_epoch_ms: None,
            resolved_by: None,
        }
    }

    pub fn resolve(&mut self, actor_id: impl Into<String>, occurred_at_epoch_ms: u64) -> bool {
        if self.status == IncidentStatus::Resolved {
            return false;
        }
        self.status = IncidentStatus::Resolved;
        self.resolved_at_epoch_ms = Some(occurred_at_epoch_ms);
        self.resolved_by = Some(actor_id.into());
        true
    }

    /// Translates a runtime `DomainError` into an open `IncidentRecord` when the
    /// failure is recoverable via operator intervention (e.g., missing gateway branch
    /// or expression evaluation error).
    pub fn from_domain_error(
        incident_id: impl Into<String>,
        error: &DomainError,
        fallback_node_id: &str,
        occurred_at_epoch_ms: u64,
    ) -> Option<Self> {
        match error {
            DomainError::NoGatewayBranch(node_id) => Some(Self::raise(
                incident_id,
                node_id.as_str(),
                IncidentKind::NoGatewayBranch,
                error.to_string(),
                occurred_at_epoch_ms,
            )),
            DomainError::ExpressionEvaluationFailed(detail) => Some(Self::raise(
                incident_id,
                fallback_node_id,
                IncidentKind::ExpressionError,
                detail.clone(),
                occurred_at_epoch_ms,
            )),
            _ => None,
        }
    }
}

/// Outcome of attempting to correlate an incoming message against active subscriptions.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum CorrelationOutcome {
    Correlated {
        instance_id: String,
        node_id: String,
        variables: BTreeMap<String, WorkflowValue>,
    },
    Buffered {
        message_id: String,
        expires_at_epoch_ms: u64,
    },
    DroppedZeroTtl,
}

/// Pure, deterministic in-memory router for message correlation and TTL buffering.
#[derive(Debug, Default, Clone)]
pub struct MessageCorrelationRouter {
    subscriptions: Vec<MessageCorrelationSubscription>,
    buffered: Vec<BufferedCorrelationMessage>,
}

/// Request payload for correlating an incoming message against active subscriptions.
#[derive(Debug, Clone)]
pub struct CorrelateMessageInput<'a> {
    pub message_id: &'a str,
    pub tenant_id: &'a str,
    pub message_name: &'a str,
    pub correlation_key: &'a str,
    pub variables: BTreeMap<String, WorkflowValue>,
    pub time_to_live_ms: u64,
    pub occurred_at_epoch_ms: u64,
}

impl MessageCorrelationRouter {
    /// Registers a subscription; if a non-expired buffered message already matches,
    /// consumes and returns it immediately.
    pub fn register_subscription(
        &mut self,
        subscription: MessageCorrelationSubscription,
        now_epoch_ms: u64,
    ) -> Option<BufferedCorrelationMessage> {
        self.evict_expired(now_epoch_ms);
        if let Some(pos) = self
            .buffered
            .iter()
            .position(|msg| msg.matches(&subscription, now_epoch_ms))
        {
            return Some(self.buffered.remove(pos));
        }
        self.subscriptions.push(subscription);
        None
    }

    /// Correlates an incoming message against an active subscription, or buffers it
    /// until `occurred_at_epoch_ms + time_to_live_ms`.
    pub fn correlate_message(&mut self, input: CorrelateMessageInput<'_>) -> CorrelationOutcome {
        self.evict_expired(input.occurred_at_epoch_ms);
        if let Some(pos) = self.subscriptions.iter().position(|sub| {
            sub.tenant_id == input.tenant_id
                && sub.message_name == input.message_name
                && sub.correlation_key == input.correlation_key
        }) {
            let matched = self.subscriptions.remove(pos);
            return CorrelationOutcome::Correlated {
                instance_id: matched.instance_id,
                node_id: matched.node_id,
                variables: input.variables,
            };
        }
        if input.time_to_live_ms == 0 {
            return CorrelationOutcome::DroppedZeroTtl;
        }
        let id = input.message_id.to_owned();
        let expires_at_epoch_ms = input
            .occurred_at_epoch_ms
            .saturating_add(input.time_to_live_ms);
        self.buffered.push(BufferedCorrelationMessage {
            message_id: id.clone(),
            tenant_id: input.tenant_id.to_owned(),
            message_name: input.message_name.to_owned(),
            correlation_key: input.correlation_key.to_owned(),
            variables: input.variables,
            expires_at_epoch_ms,
        });
        CorrelationOutcome::Buffered {
            message_id: id,
            expires_at_epoch_ms,
        }
    }

    pub fn evict_expired(&mut self, now_epoch_ms: u64) {
        self.buffered.retain(|msg| !msg.is_expired(now_epoch_ms));
    }
}

/// Active subscription keyed by `(tenant_id, message_name, correlation_key)`.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MessageCorrelationSubscription {
    pub tenant_id: String,
    pub instance_id: String,
    pub node_id: String,
    pub message_name: String,
    pub correlation_key: String,
}

/// Incoming message buffered within its TTL when no matching subscription exists yet.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BufferedCorrelationMessage {
    pub message_id: String,
    pub tenant_id: String,
    pub message_name: String,
    pub correlation_key: String,
    pub variables: BTreeMap<String, WorkflowValue>,
    pub expires_at_epoch_ms: u64,
}

impl BufferedCorrelationMessage {
    pub fn is_expired(&self, now_epoch_ms: u64) -> bool {
        now_epoch_ms >= self.expires_at_epoch_ms
    }

    pub fn matches(&self, subscription: &MessageCorrelationSubscription, now_epoch_ms: u64) -> bool {
        !self.is_expired(now_epoch_ms)
            && self.tenant_id == subscription.tenant_id
            && self.message_name == subscription.message_name
            && self.correlation_key == subscription.correlation_key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incident_raises_open_and_resolves_idempotently() {
        let mut incident = IncidentRecord::raise(
            "inc-1",
            "Gw_Status",
            IncidentKind::NoGatewayBranch,
            "no outgoing sequence flow condition matched",
            1_700_000_000_000,
        );
        assert_eq!(incident.status, IncidentStatus::Open);
        assert!(incident.resolve("ops-user", 1_700_000_005_000));
        assert_eq!(incident.status, IncidentStatus::Resolved);
        assert_eq!(incident.resolved_by.as_deref(), Some("ops-user"));
        assert!(!incident.resolve("ops-user", 1_700_000_006_000));
    }

    #[test]
    fn buffered_message_matches_within_ttl_and_expires_after() {
        let sub = MessageCorrelationSubscription {
            tenant_id: "t1".into(),
            instance_id: "inst-42".into(),
            node_id: "Task_WaitCallback".into(),
            message_name: "core_callback".into(),
            correlation_key: "REQ-99".into(),
        };
        let msg = BufferedCorrelationMessage {
            message_id: "m1".into(),
            tenant_id: "t1".into(),
            message_name: "core_callback".into(),
            correlation_key: "REQ-99".into(),
            variables: BTreeMap::from([(
                "request_status".into(),
                WorkflowValue::String("SUCCESS".into()),
            )]),
            expires_at_epoch_ms: 2_000,
        };
        assert!(msg.matches(&sub, 1_500));
        assert!(!msg.matches(&sub, 2_000));
    }
}
