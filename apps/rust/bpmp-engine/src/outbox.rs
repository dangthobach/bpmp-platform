use std::sync::Arc;

use bpmp_domain_core::{DomainEvent, HistoryLevel};
use thiserror::Error;

use crate::EventCodec;

/// Determines whether a committed domain event should be published to downstream
/// history/analytics projections under the configured [`HistoryLevel`].
#[must_use]
pub const fn should_publish_for_history_level(level: HistoryLevel, event: &DomainEvent) -> bool {
    match level {
        HistoryLevel::None => false,
        HistoryLevel::Full => true,
        HistoryLevel::Instance => matches!(
            event,
            DomainEvent::WorkflowStarted { .. }
                | DomainEvent::WorkflowCompleted { .. }
                | DomainEvent::WorkflowCancelled { .. }
                | DomainEvent::WorkflowSuspended { .. }
                | DomainEvent::WorkflowResumed { .. }
                | DomainEvent::WorkflowTerminatedForCompliance { .. }
                | DomainEvent::ProcessInstanceMigrated { .. }
                | DomainEvent::CaseActivated { .. }
                | DomainEvent::CaseCompleted { .. }
        ),
        HistoryLevel::Activity => !matches!(
            event,
            DomainEvent::VariablesUpdated { .. }
                | DomainEvent::DecisionTaskEvaluated { .. }
                | DomainEvent::LifecycleListenerTriggered { .. }
        ),
        HistoryLevel::Audit => !matches!(event, DomainEvent::LifecycleListenerTriggered { .. }),
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OutboxRecord {
    pub cursor: u64,
    pub tenant_id: String,
    pub instance_id: String,
    pub event_id: String,
    pub correlation_id: String,
    pub causation_command_id: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublishAcknowledgement {
    pub event_id: String,
}

#[allow(clippy::missing_errors_doc)]
pub trait OutboxStorePort: Send + Sync {
    /// Reads the durable publisher checkpoint used for crash recovery.
    fn publisher_checkpoint(&self) -> Result<u64, OutboxError>;

    /// Returns records strictly after `cursor`, ordered by ascending cursor.
    ///
    /// # Errors
    ///
    /// Returns [`OutboxError`] when durable outbox state cannot be read.
    fn read_after(&self, cursor: u64, limit: usize) -> Result<Vec<OutboxRecord>, OutboxError>;

    /// Advances the durable publisher checkpoint using compare-and-swap.
    ///
    /// # Errors
    ///
    /// Returns [`OutboxError::CheckpointConflict`] when another publisher has
    /// advanced the cursor, or another storage error on failure.
    fn checkpoint(&self, expected: u64, committed: u64) -> Result<(), OutboxError>;
}

impl<T: OutboxStorePort + ?Sized> OutboxStorePort for Arc<T> {
    fn publisher_checkpoint(&self) -> Result<u64, OutboxError> {
        (**self).publisher_checkpoint()
    }

    fn read_after(&self, cursor: u64, limit: usize) -> Result<Vec<OutboxRecord>, OutboxError> {
        (**self).read_after(cursor, limit)
    }

    fn checkpoint(&self, expected: u64, committed: u64) -> Result<(), OutboxError> {
        (**self).checkpoint(expected, committed)
    }
}

pub trait IntegrationEventPublisherPort: Send + Sync {
    /// Publishes one committed event and returns only after broker acknowledgement.
    ///
    /// # Errors
    ///
    /// Returns [`OutboxError`] when publication is rejected or unavailable.
    fn publish(&self, record: &OutboxRecord) -> Result<PublishAcknowledgement, OutboxError>;
}

pub trait RetryDelayPort: Send + Sync {
    fn wait(&self, delay_ms: u64);
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct OutboxPublisherConfig {
    batch_size: usize,
    max_publish_attempts: u32,
    initial_retry_delay_ms: u64,
    max_retry_delay_ms: u64,
    retry_multiplier_millis: u32,
    history_level: HistoryLevel,
}

impl OutboxPublisherConfig {
    /// Creates bounded publisher settings from deployment configuration.
    ///
    /// # Errors
    ///
    /// Rejects zero values, an invalid delay range, or a multiplier below 1.0.
    pub const fn new(
        batch_size: usize,
        max_publish_attempts: u32,
        initial_retry_delay_ms: u64,
        max_retry_delay_ms: u64,
        retry_multiplier_millis: u32,
    ) -> Result<Self, OutboxError> {
        if batch_size == 0
            || max_publish_attempts == 0
            || initial_retry_delay_ms == 0
            || max_retry_delay_ms < initial_retry_delay_ms
            || retry_multiplier_millis < 1_000
        {
            return Err(OutboxError::InvalidConfiguration);
        }
        Ok(Self {
            batch_size,
            max_publish_attempts,
            initial_retry_delay_ms,
            max_retry_delay_ms,
            retry_multiplier_millis,
            history_level: HistoryLevel::Full,
        })
    }

    /// Configures the history granularity filter applied before outbox publication.
    #[must_use]
    pub const fn with_history_level(mut self, history_level: HistoryLevel) -> Self {
        self.history_level = history_level;
        self
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct PublishBatchOutcome {
    pub published: usize,
    pub checkpoint: u64,
}

pub struct OutboxPublisher<S, P, D> {
    store: S,
    publisher: P,
    delay: D,
    config: OutboxPublisherConfig,
}

impl<S, P, D> OutboxPublisher<S, P, D>
where
    S: OutboxStorePort,
    P: IntegrationEventPublisherPort,
    D: RetryDelayPort,
{
    pub const fn new(store: S, publisher: P, delay: D, config: OutboxPublisherConfig) -> Self {
        Self {
            store,
            publisher,
            delay,
            config,
        }
    }

    /// Publishes at most one configured batch from a durable checkpoint.
    ///
    /// Broker acknowledgement always precedes checkpoint advancement. A crash
    /// between those operations republishes the same event on recovery.
    ///
    /// # Errors
    ///
    /// Fails on malformed ordering, oversized adapter output, exhausted
    /// publish retries, acknowledgement mismatch, or checkpoint failure.
    pub fn run_once(&self, initial_checkpoint: u64) -> Result<PublishBatchOutcome, OutboxError> {
        self.run_once_with_config(initial_checkpoint, self.config)
    }

    /// Publishes one batch using a policy snapshot captured by the caller at a
    /// worker safe point.
    ///
    /// # Errors
    ///
    /// Returns a typed ordering, storage, publishing, acknowledgement, retry,
    /// or checkpoint error.
    pub fn run_once_with_config(
        &self,
        initial_checkpoint: u64,
        config: OutboxPublisherConfig,
    ) -> Result<PublishBatchOutcome, OutboxError> {
        let records = self
            .store
            .read_after(initial_checkpoint, config.batch_size)?;
        validate_batch(&records, initial_checkpoint, config.batch_size)?;
        let mut checkpoint = initial_checkpoint;
        let mut published = 0_usize;
        for record in &records {
            let should_publish = match config.history_level {
                HistoryLevel::Full => true,
                HistoryLevel::None => false,
                level => EventCodec::decode(&record.payload)
                    .map_or(true, |envelope| should_publish_for_history_level(level, &envelope.event)),
            };
            if should_publish {
                self.publish_with_retry(record, config)?;
                published += 1;
            }
            self.store.checkpoint(checkpoint, record.cursor)?;
            checkpoint = record.cursor;
        }
        Ok(PublishBatchOutcome {
            published,
            checkpoint,
        })
    }

    fn publish_with_retry(
        &self,
        record: &OutboxRecord,
        config: OutboxPublisherConfig,
    ) -> Result<(), OutboxError> {
        let mut delay_ms = config.initial_retry_delay_ms;
        for attempt in 1..=config.max_publish_attempts {
            match self.publisher.publish(record) {
                Ok(ack) if ack.event_id == record.event_id => return Ok(()),
                Ok(_) => return Err(OutboxError::AcknowledgementMismatch),
                Err(error) if attempt == config.max_publish_attempts => return Err(error),
                Err(_) => {
                    self.delay.wait(delay_ms);
                    delay_ms = next_delay(delay_ms, config);
                }
            }
        }
        Err(OutboxError::PublishAttemptsExhausted)
    }
}

fn validate_batch(
    records: &[OutboxRecord],
    checkpoint: u64,
    configured_limit: usize,
) -> Result<(), OutboxError> {
    if records.len() > configured_limit {
        return Err(OutboxError::BatchLimitExceeded);
    }
    let mut previous = checkpoint;
    for record in records {
        if record.cursor <= previous || record.event_id.is_empty() || record.payload.is_empty() {
            return Err(OutboxError::InvalidRecordOrder);
        }
        previous = record.cursor;
    }
    Ok(())
}

fn next_delay(current: u64, config: OutboxPublisherConfig) -> u64 {
    current
        .saturating_mul(u64::from(config.retry_multiplier_millis))
        .saturating_div(1_000)
        .min(config.max_retry_delay_ms)
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum OutboxError {
    #[error("outbox publisher configuration is invalid")]
    InvalidConfiguration,
    #[error("outbox adapter returned more than the configured batch limit")]
    BatchLimitExceeded,
    #[error("outbox records are empty, malformed, duplicated, or out of order")]
    InvalidRecordOrder,
    #[error("broker acknowledgement does not match the published event")]
    AcknowledgementMismatch,
    #[error("publish attempts were exhausted")]
    PublishAttemptsExhausted,
    #[error("outbox checkpoint compare-and-swap conflict")]
    CheckpointConflict,
    #[error("outbox storage is unavailable: {0}")]
    StoreUnavailable(String),
    #[error("integration broker is unavailable: {0}")]
    BrokerUnavailable(String),
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use proptest::prelude::*;

    use super::*;

    struct Store {
        records: Vec<OutboxRecord>,
        checkpoint: Mutex<u64>,
        fail_checkpoint_once: AtomicBool,
    }

    impl OutboxStorePort for Store {
        fn publisher_checkpoint(&self) -> Result<u64, OutboxError> {
            Ok(*self.checkpoint.lock().unwrap())
        }

        fn read_after(&self, cursor: u64, limit: usize) -> Result<Vec<OutboxRecord>, OutboxError> {
            Ok(self
                .records
                .iter()
                .filter(|record| record.cursor > cursor)
                .take(limit)
                .cloned()
                .collect())
        }

        fn checkpoint(&self, expected: u64, committed: u64) -> Result<(), OutboxError> {
            if self.fail_checkpoint_once.swap(false, Ordering::AcqRel) {
                return Err(OutboxError::StoreUnavailable("injected crash".into()));
            }
            let mut checkpoint = self.checkpoint.lock().unwrap();
            if *checkpoint != expected {
                return Err(OutboxError::CheckpointConflict);
            }
            *checkpoint = committed;
            Ok(())
        }
    }

    #[derive(Default)]
    struct Publisher {
        published: Mutex<Vec<String>>,
        failures_remaining: AtomicU32,
    }

    impl IntegrationEventPublisherPort for Publisher {
        fn publish(&self, record: &OutboxRecord) -> Result<PublishAcknowledgement, OutboxError> {
            if self
                .failures_remaining
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                    remaining.checked_sub(1)
                })
                .is_ok()
            {
                return Err(OutboxError::BrokerUnavailable("retry".into()));
            }
            self.published.lock().unwrap().push(record.event_id.clone());
            Ok(PublishAcknowledgement {
                event_id: record.event_id.clone(),
            })
        }
    }

    #[derive(Default)]
    struct Delay(Mutex<Vec<u64>>);

    impl RetryDelayPort for Delay {
        fn wait(&self, delay_ms: u64) {
            self.0.lock().unwrap().push(delay_ms);
        }
    }

    fn record(cursor: u64) -> OutboxRecord {
        OutboxRecord {
            cursor,
            tenant_id: "tenant-a".into(),
            instance_id: "instance-1".into(),
            event_id: format!("event-{cursor}"),
            correlation_id: "correlation-1".into(),
            causation_command_id: "command-1".into(),
            payload: vec![1],
        }
    }

    fn config() -> OutboxPublisherConfig {
        OutboxPublisherConfig::new(10, 3, 10, 100, 2_000).unwrap()
    }

    #[test]
    fn publishes_in_order_and_checkpoints_after_ack() {
        let runtime = OutboxPublisher::new(
            Store {
                records: vec![record(1), record(2)],
                checkpoint: Mutex::new(0),
                fail_checkpoint_once: AtomicBool::new(false),
            },
            Publisher::default(),
            Delay::default(),
            config(),
        );
        assert_eq!(
            runtime.run_once(0).unwrap(),
            PublishBatchOutcome {
                published: 2,
                checkpoint: 2
            }
        );
        assert_eq!(
            &*runtime.publisher.published.lock().unwrap(),
            &["event-1".to_owned(), "event-2".to_owned()]
        );
    }

    #[test]
    fn retries_with_bounded_backoff() {
        let publisher = Publisher::default();
        publisher.failures_remaining.store(2, Ordering::Release);
        let runtime = OutboxPublisher::new(
            Store {
                records: vec![record(1)],
                checkpoint: Mutex::new(0),
                fail_checkpoint_once: AtomicBool::new(false),
            },
            publisher,
            Delay::default(),
            config(),
        );
        runtime.run_once(0).unwrap();
        assert_eq!(&*runtime.delay.0.lock().unwrap(), &[10, 20]);
    }

    #[test]
    fn crash_after_ack_republishes_without_losing_event() {
        let runtime = OutboxPublisher::new(
            Store {
                records: vec![record(1)],
                checkpoint: Mutex::new(0),
                fail_checkpoint_once: AtomicBool::new(true),
            },
            Publisher::default(),
            Delay::default(),
            config(),
        );
        assert!(matches!(
            runtime.run_once(0),
            Err(OutboxError::StoreUnavailable(_))
        ));
        assert_eq!(*runtime.store.checkpoint.lock().unwrap(), 0);
        runtime.run_once(0).unwrap();
        assert_eq!(
            &*runtime.publisher.published.lock().unwrap(),
            &["event-1".to_owned(), "event-1".to_owned()]
        );
        assert_eq!(*runtime.store.checkpoint.lock().unwrap(), 1);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        // Feature: rust-bpm-platform, Property 37: outbox working set stays batch-bounded
        #[test]
        fn publisher_never_reads_or_publishes_beyond_the_configured_batch(
            record_count in 0_usize..256,
            batch_size in 1_usize..32,
        ) {
            let records = (1..=u64::try_from(record_count).unwrap())
                .map(record)
                .collect::<Vec<_>>();
            let runtime = OutboxPublisher::new(
                Store {
                    records,
                    checkpoint: Mutex::new(0),
                    fail_checkpoint_once: AtomicBool::new(false),
                },
                Publisher::default(),
                Delay::default(),
                OutboxPublisherConfig::new(batch_size, 3, 10, 100, 2_000).unwrap(),
            );

            let outcome = runtime.run_once(0).unwrap();
            let expected = record_count.min(batch_size);
            prop_assert_eq!(outcome.published, expected);
            prop_assert!(outcome.published <= batch_size);
            prop_assert_eq!(runtime.publisher.published.lock().unwrap().len(), expected);
            prop_assert_eq!(
                *runtime.store.checkpoint.lock().unwrap(),
                u64::try_from(expected).unwrap()
            );
        }
    }

    #[test]
    fn history_level_filters_non_instance_events_while_advancing_checkpoint() {
        use std::collections::BTreeMap;
        use bpmp_domain_core::{
            ActorId, CommandId, ConfigVersion, CorrelationId, InstanceId, KeyScope, ListenerEvent,
            PolicyVersion, TenantId, WorkflowType, WorkflowVersion,
        };
        let mk_env = |seq: u64, event: DomainEvent| crate::EventEnvelope {
            metadata: crate::EventMetadata {
                event_id: format!("ev-{seq}"),
                tenant_id: TenantId::new("tenant-a").unwrap(),
                instance_id: InstanceId::new("inst-1").unwrap(),
                sequence: seq,
                schema_version: crate::EVENT_SCHEMA_VERSION,
                correlation_id: CorrelationId::new("corr-1").unwrap(),
                causation_command_id: CommandId::new("cmd-1").unwrap(),
                occurred_at_epoch_ms: 100 + seq,
                config_version: ConfigVersion::new("cfg-1").unwrap(),
                policy_version: PolicyVersion::new("pol-1").unwrap(),
                actor_id: ActorId::new("actor-1").unwrap(),
                encryption_key_scope: KeyScope::new("tenant-a/op").unwrap(),
                workflow_type: WorkflowType::new("wf").unwrap(),
                workflow_version: WorkflowVersion::new("1").unwrap(),
                project_id: None,
            },
            event,
        };
        let records = vec![
            OutboxRecord {
                cursor: 1,
                tenant_id: "tenant-a".into(),
                instance_id: "inst-1".into(),
                event_id: "ev-1".into(),
                correlation_id: "corr-1".into(),
                causation_command_id: "cmd-1".into(),
                payload: EventCodec::encode(&mk_env(
                    1,
                    DomainEvent::WorkflowCompleted {
                        occurred_at_epoch_ms: 101,
                    },
                )),
            },
            OutboxRecord {
                cursor: 2,
                tenant_id: "tenant-a".into(),
                instance_id: "inst-1".into(),
                event_id: "ev-2".into(),
                correlation_id: "corr-1".into(),
                causation_command_id: "cmd-1".into(),
                payload: EventCodec::encode(&mk_env(
                    2,
                    DomainEvent::VariablesUpdated {
                        scope_instance_id: None,
                        variables: BTreeMap::new(),
                        local: false,
                        occurred_at_epoch_ms: 102,
                    },
                )),
            },
            OutboxRecord {
                cursor: 3,
                tenant_id: "tenant-a".into(),
                instance_id: "inst-1".into(),
                event_id: "ev-3".into(),
                correlation_id: "corr-1".into(),
                causation_command_id: "cmd-1".into(),
                payload: EventCodec::encode(&mk_env(
                    3,
                    DomainEvent::LifecycleListenerTriggered {
                        node_id: None,
                        event_kind: ListenerEvent::ProcessEnd,
                        listener_ref: "audit".into(),
                        implementation_version: "1".into(),
                        occurred_at_epoch_ms: 103,
                    },
                )),
            },
        ];
        let runtime = OutboxPublisher::new(
            Store {
                records,
                checkpoint: Mutex::new(0),
                fail_checkpoint_once: AtomicBool::new(false),
            },
            Publisher::default(),
            Delay::default(),
            OutboxPublisherConfig::new(16, 3, 10, 100, 2_000)
                .unwrap()
                .with_history_level(HistoryLevel::Instance),
        );
        let outcome = runtime.run_once(0).unwrap();
        assert_eq!(outcome.published, 1);
        assert_eq!(outcome.checkpoint, 3);
        assert_eq!(
            &*runtime.publisher.published.lock().unwrap(),
            &["ev-1".to_owned()]
        );
    }
}
