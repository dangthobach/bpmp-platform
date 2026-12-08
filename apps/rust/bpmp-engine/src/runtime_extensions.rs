//! E-03, E-04, E-06, E-07 & P-03: Runtime extensions for async continuation jobs,
//! bounded JSON/bytes/file variables, dead-letter audit log, worker/WASM lifecycle
//! listeners, and zero-copy hot-path byte slices.

use std::borrow::Cow;

pub const MAX_EXTENDED_VARIABLE_BYTES: usize = 1024 * 1024;

/// E-03: Async continuation configuration (before/after/exclusive).
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct AsyncContinuationConfig {
    pub before: bool,
    pub after: bool,
    pub exclusive: bool,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum AsyncJobStatus {
    Pending,
    Running,
    Completed,
    IncidentRaised,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct AsyncJobRecord {
    pub job_id: String,
    pub instance_id: String,
    pub node_id: String,
    pub exclusive: bool,
    pub retries_remaining: u32,
    pub status: AsyncJobStatus,
    pub last_error: Option<String>,
}

impl AsyncJobRecord {
    pub fn record_failure(&mut self, error: impl Into<String>) {
        self.last_error = Some(error.into());
        if self.retries_remaining > 0 {
            self.retries_remaining -= 1;
            self.status = AsyncJobStatus::Pending;
        } else {
            self.status = AsyncJobStatus::IncidentRaised;
        }
    }
}

/// E-04: Extended variable types (JSON, raw bytes, document-adapter file reference).
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ExtendedVariableValue {
    Json(String),
    Bytes(Vec<u8>),
    FileRef {
        document_id: String,
        sha256_hex: String,
        size_bytes: u64,
    },
}

impl ExtendedVariableValue {
    /// Validates payload size against the 1 MiB inline variable bound.
    ///
    /// # Errors
    /// Returns an error when an inline JSON/bytes payload exceeds `MAX_EXTENDED_VARIABLE_BYTES`.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Json(raw) if raw.len() > MAX_EXTENDED_VARIABLE_BYTES => {
                Err("JSON variable exceeds 1 MiB inline limit".into())
            }
            Self::Bytes(raw) if raw.len() > MAX_EXTENDED_VARIABLE_BYTES => {
                Err("bytes variable exceeds 1 MiB inline limit; store via document-adapter FileRef".into())
            }
            Self::FileRef { document_id, .. } if document_id.trim().is_empty() => {
                Err("FileRef document_id must not be empty".into())
            }
            _ => Ok(()),
        }
    }
}

/// E-06: Immutable audit record for dead-lettered jobs and operator replays.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DeadLetterAuditRecord {
    pub dead_letter_id: String,
    pub tenant_id: String,
    pub instance_id: String,
    pub node_id: String,
    pub failure_reason: String,
    pub dead_lettered_at_epoch_ms: u64,
    pub replayed_by: Option<String>,
    pub replayed_at_epoch_ms: Option<u64>,
}

/// E-07: Synchronous lifecycle listener target (external worker or WASM module).
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ListenerInvocationTarget {
    RemoteWorker { task_type: String },
    WasmModule { module_ref: String, version: String },
}

/// P-03: Zero-copy borrowed-or-owned byte slice for hot-path event codec framing.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct HotPathFrame<'a> {
    pub schema_version: u32,
    pub payload: Cow<'a, [u8]>,
}

impl<'a> HotPathFrame<'a> {
    pub const fn borrowed(schema_version: u32, payload: &'a [u8]) -> Self {
        Self {
            schema_version,
            payload: Cow::Borrowed(payload),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn async_job_raises_incident_when_retries_exhausted() {
        let mut job = AsyncJobRecord {
            job_id: "j1".into(),
            instance_id: "inst-1".into(),
            node_id: "Task_A".into(),
            exclusive: true,
            retries_remaining: 2,
            status: AsyncJobStatus::Running,
            last_error: None,
        };
        job.record_failure("transient timeout");
        assert_eq!(job.status, AsyncJobStatus::Pending);
        assert_eq!(job.retries_remaining, 1);

        job.record_failure("second timeout");
        assert_eq!(job.status, AsyncJobStatus::Pending);
        assert_eq!(job.retries_remaining, 0);

        job.record_failure("persistent error");
        assert_eq!(job.status, AsyncJobStatus::IncidentRaised);
        assert_eq!(job.retries_remaining, 0);
    }

    #[test]
    fn extended_variable_enforces_size_limit() {
        let ok_ref = ExtendedVariableValue::FileRef {
            document_id: "doc-123".into(),
            sha256_hex: "deadbeef".into(),
            size_bytes: 50_000_000,
        };
        assert!(ok_ref.validate().is_ok());

        let too_big = ExtendedVariableValue::Bytes(vec![0_u8; MAX_EXTENDED_VARIABLE_BYTES + 1]);
        assert!(too_big.validate().is_err());
    }
}
