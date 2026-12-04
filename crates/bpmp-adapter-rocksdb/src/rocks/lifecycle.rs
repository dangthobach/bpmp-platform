use std::collections::{BTreeSet, HashSet};

use bpmp_contracts::storage::v1::{EncryptedSnapshotRecord, OutboxEntry};
use bpmp_domain_core::{InstanceId, TenantId};
use bpmp_engine::{
    LifecycleMaintenancePolicy, LifecycleMaintenancePort, LifecycleMaintenanceReport, StoreError,
};
use bpmp_payload_crypto::PayloadCryptoPort;
use prost::Message;
use rocksdb::{DB, Direction, IteratorMode, WriteBatch, WriteOptions};
use serde::{Deserialize, Serialize};

use super::keys::{
    TTL_KIND_BOUNDARY_SIGNAL, TTL_KIND_DEDUP, TTL_KIND_IDEMPOTENCY, cf, decode_outbox_cursor,
    decode_u64_value, event_storage_key, parse_stream_prefix, read_u64_value,
    sequence_from_event_key, snapshot_storage_key, split_completed_instance_index_key,
    split_lifecycle_ttl_index_key, stream_prefix, unavailable,
};
use super::{
    ARCHIVED_INSTANCE_META_CF, BOUNDARY_META_CF, BOUNDARY_PROJECTION_CHECKPOINT_KEY,
    BOUNDARY_SIGNALS_CF, BOUNDARY_SUBSCRIPTIONS_CF, CALL_ACTIVITY_CHECKPOINT_KEY,
    COMPLETED_INSTANCE_INDEX_CF, DEDUP_CF, EVENTS_CF, IDEMPOTENCY_CF, LIFECYCLE_TTL_INDEX_CF,
    LOCAL_TASK_CHECKPOINT_KEY, LOCAL_TASK_META_CF, OUTBOX_CF, OUTBOX_CHECKPOINT_KEY,
    OUTBOX_META_CF, OUTBOX_TAIL_KEY, RocksDbWorkflowStore, SIGNAL_BROADCAST_CHECKPOINT_KEY,
    SNAPSHOTS_CF, STREAM_META_CF,
};

/// Compact archival summary persisted in [`ARCHIVED_INSTANCE_META_CF`] before a
/// completed workflow instance's heavy event log and snapshot are pruned by TTL.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArchivedInstanceMeta {
    pub tenant_id: String,
    pub instance_id: String,
    pub workflow_type: String,
    pub workflow_version: String,
    pub final_sequence: u64,
    pub terminal_kind: String,
    pub completed_at_epoch_ms: u64,
    pub archived_at_epoch_ms: u64,
}

impl<C: PayloadCryptoPort> RocksDbWorkflowStore<C> {
    /// Reads the compact archival summary of a pruned completed workflow instance, if archived.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when storage cannot be read or the archived record is corrupt.
    pub fn read_archived_instance_meta(
        &self,
        tenant_id: &TenantId,
        instance_id: &InstanceId,
    ) -> Result<Option<ArchivedInstanceMeta>, StoreError> {
        let key = stream_prefix(tenant_id, instance_id);
        let Some(bytes) = self
            .db
            .get_cf(cf(&self.db, ARCHIVED_INSTANCE_META_CF)?, key)
            .map_err(unavailable)?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| StoreError::CorruptData(error.to_string()))
    }

    /// Executes one bounded state/memory lifecycle maintenance pass (snapshot pruning,
    /// completed-instance archival & TTL purge, delivered outbox pruning, TTL-indexed
    /// idempotency/dedup/boundary-signal purge, and selective RocksDB compaction).
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] when storage inspection, archival, pruning, or compaction fails.
    pub fn run_lifecycle_maintenance_pass(
        &self,
        policy: &LifecycleMaintenancePolicy,
    ) -> Result<LifecycleMaintenanceReport, StoreError> {
        let _guard = self
            .commit_lock
            .lock()
            .map_err(|error| StoreError::Unavailable(error.to_string()))?;

        let mut report = LifecycleMaintenanceReport::default();
        let mut remaining_budget = usize::try_from(policy.max_records_per_run).unwrap_or(5_000);
        if remaining_budget == 0 {
            remaining_budget = 5_000;
        }
        let mut touched_cfs: BTreeSet<&'static str> = BTreeSet::new();

        // Compute the minimum watermark across all initialized outbox consumers so we never
        // prune an event or outbox record that a lagging worker has not yet processed.
        let min_consumer_checkpoint = compute_min_consumer_checkpoint(&self.db)?;
        let pinned_events = collect_unconsumed_outbox_events(&self.db, min_consumer_checkpoint)?;

        // 1. Pre-snapshot event pruning (active & completed instances with durable snapshots).
        if policy.prune_pre_snapshot_events && remaining_budget > 0 {
            let pruned = prune_pre_snapshot_events(
                &self.db,
                policy.keep_tail_events_before_snapshot,
                &pinned_events,
                &mut remaining_budget,
            )?;
            if pruned > 0 {
                report.pruned_pre_snapshot_events = pruned;
                touched_cfs.insert(EVENTS_CF);
            }
        }

        // 2. Completed instance archival & TTL purge (never touches active instances).
        if policy.completed_instance_ttl_ms > 0 && remaining_budget > 0 {
            let cutoff = policy
                .now_epoch_ms
                .saturating_sub(policy.completed_instance_ttl_ms);
            let outcome = archive_and_prune_completed_instances(
                &self.db,
                policy.now_epoch_ms,
                cutoff,
                &pinned_events,
                &mut remaining_budget,
            )?;
            report.archived_completed_instances = outcome.archived_instances;
            report.pruned_completed_events = outcome.pruned_events;
            report.pruned_completed_snapshots = outcome.pruned_snapshots;
            if outcome.archived_instances > 0 {
                touched_cfs.insert(COMPLETED_INSTANCE_INDEX_CF);
                touched_cfs.insert(STREAM_META_CF);
            }
            if outcome.pruned_events > 0 {
                touched_cfs.insert(EVENTS_CF);
            }
            if outcome.pruned_snapshots > 0 {
                touched_cfs.insert(SNAPSHOTS_CF);
            }
        }

        // 3. Delivered outbox pruning strictly below (min_consumer_checkpoint - retain_tail).
        if let Some(min_cp) = min_consumer_checkpoint
            && remaining_budget > 0
        {
            let prune_through = min_cp.saturating_sub(policy.outbox_retain_tail_records);
            if prune_through > 0 {
                let pruned = prune_delivered_outbox(&self.db, prune_through, &mut remaining_budget)?;
                if pruned > 0 {
                    report.pruned_outbox_records = pruned;
                    touched_cfs.insert(OUTBOX_CF);
                }
            }
        }

        // 4. TTL-indexed idempotency, dedup, and terminal boundary signal pruning.
        if policy.idempotency_ttl_ms > 0 && remaining_budget > 0 {
            let cutoff = policy.now_epoch_ms.saturating_sub(policy.idempotency_ttl_ms);
            let pruned = prune_ttl_kind(
                &self.db,
                TTL_KIND_IDEMPOTENCY,
                IDEMPOTENCY_CF,
                cutoff,
                &mut remaining_budget,
            )?;
            if pruned > 0 {
                report.pruned_idempotency_records = pruned;
                touched_cfs.insert(IDEMPOTENCY_CF);
                touched_cfs.insert(LIFECYCLE_TTL_INDEX_CF);
            }
        }
        if policy.dedup_ttl_ms > 0 && remaining_budget > 0 {
            let cutoff = policy.now_epoch_ms.saturating_sub(policy.dedup_ttl_ms);
            let pruned = prune_ttl_kind(
                &self.db,
                TTL_KIND_DEDUP,
                DEDUP_CF,
                cutoff,
                &mut remaining_budget,
            )?;
            if pruned > 0 {
                report.pruned_dedup_records = pruned;
                touched_cfs.insert(DEDUP_CF);
                touched_cfs.insert(LIFECYCLE_TTL_INDEX_CF);
            }
        }
        if policy.boundary_signal_ttl_ms > 0 && remaining_budget > 0 {
            let cutoff = policy
                .now_epoch_ms
                .saturating_sub(policy.boundary_signal_ttl_ms);
            let pruned = prune_ttl_kind(
                &self.db,
                TTL_KIND_BOUNDARY_SIGNAL,
                BOUNDARY_SIGNALS_CF,
                cutoff,
                &mut remaining_budget,
            )?;
            if pruned > 0 {
                report.pruned_boundary_signals = pruned;
                touched_cfs.insert(BOUNDARY_SIGNALS_CF);
                touched_cfs.insert(LIFECYCLE_TTL_INDEX_CF);
            }
        }

        // 5. Selective compaction on CFs where tombstones were written.
        if policy.compact_after_prune {
            for cf_name in touched_cfs {
                let handle = cf(&self.db, cf_name)?;
                self.db.compact_range_cf(handle, None::<&[u8]>, None::<&[u8]>);
                report.compacted_column_families.push(cf_name.to_owned());
            }
        }

        Ok(report)
    }
}

impl<C: PayloadCryptoPort> LifecycleMaintenancePort for RocksDbWorkflowStore<C> {
    fn run_lifecycle_maintenance(
        &self,
        policy: &LifecycleMaintenancePolicy,
    ) -> Result<LifecycleMaintenanceReport, StoreError> {
        self.run_lifecycle_maintenance_pass(policy)
    }
}

/// Computes the minimum checkpoint across all initialized outbox consumers.
/// Returns `None` if no consumer checkpoint has been written yet.
fn compute_min_consumer_checkpoint(db: &DB) -> Result<Option<u64>, StoreError> {
    let candidates = [
        (OUTBOX_META_CF, OUTBOX_CHECKPOINT_KEY),
        (BOUNDARY_META_CF, BOUNDARY_PROJECTION_CHECKPOINT_KEY),
        (LOCAL_TASK_META_CF, LOCAL_TASK_CHECKPOINT_KEY),
        (LOCAL_TASK_META_CF, CALL_ACTIVITY_CHECKPOINT_KEY),
        (LOCAL_TASK_META_CF, SIGNAL_BROADCAST_CHECKPOINT_KEY),
    ];
    let mut min_checkpoint: Option<u64> = None;
    for (family_name, key) in candidates {
        let Some(bytes) = db
            .get_cf(cf(db, family_name)?, key)
            .map_err(unavailable)?
        else {
            continue;
        };
        let value = decode_u64_value(Some(bytes.as_slice())).map_err(StoreError::CorruptData)?;
        min_checkpoint = Some(min_checkpoint.map_or(value, |current| current.min(value)));
    }
    Ok(min_checkpoint)
}

/// Collects `(tenant_id, instance_id, sequence)` tuples referenced by outbox entries
/// that have not yet been acknowledged by all active consumers.
fn collect_unconsumed_outbox_events(
    db: &DB,
    min_consumer_checkpoint: Option<u64>,
) -> Result<HashSet<(String, String, u64)>, StoreError> {
    let outbox_tail = read_u64_value(db, OUTBOX_META_CF, OUTBOX_TAIL_KEY)?;
    let start_cursor = min_consumer_checkpoint.unwrap_or(0);
    let mut pinned = HashSet::new();
    if outbox_tail == 0 || start_cursor >= outbox_tail {
        return Ok(pinned);
    }
    let seek_key = start_cursor.saturating_add(1).to_be_bytes();
    for item in db.iterator_cf(
        cf(db, OUTBOX_CF)?,
        IteratorMode::From(&seek_key, Direction::Forward),
    ) {
        let (_, value) = item.map_err(unavailable)?;
        let entry = OutboxEntry::decode(value.as_ref())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        pinned.insert((entry.tenant_id, entry.instance_id, entry.sequence));
    }
    Ok(pinned)
}

fn prune_pre_snapshot_events(
    db: &DB,
    keep_tail_events_before_snapshot: u64,
    pinned_events: &HashSet<(String, String, u64)>,
    remaining_budget: &mut usize,
) -> Result<u64, StoreError> {
    let snapshots_cf = cf(db, SNAPSHOTS_CF)?;
    let events_cf = cf(db, EVENTS_CF)?;
    let mut batch = WriteBatch::default();
    let mut pruned: u64 = 0;

    for item in db.iterator_cf(snapshots_cf, IteratorMode::Start) {
        if *remaining_budget == 0 {
            break;
        }
        let (snapshot_key, snapshot_bytes) = item.map_err(unavailable)?;
        let Some(prefix) = snapshot_key.strip_prefix(b"snapshot\0") else {
            continue;
        };
        let record = EncryptedSnapshotRecord::decode(snapshot_bytes.as_ref())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        let prune_through = record
            .snapshot_sequence
            .saturating_sub(keep_tail_events_before_snapshot);
        if prune_through == 0 {
            continue;
        }
        let (tenant_str, instance_str) = parse_stream_prefix(prefix)?;
        for ev_item in db.iterator_cf(events_cf, IteratorMode::From(prefix, Direction::Forward)) {
            if *remaining_budget == 0 {
                break;
            }
            let (ev_key, _) = ev_item.map_err(unavailable)?;
            if !ev_key.starts_with(prefix) {
                break;
            }
            let sequence = sequence_from_event_key(prefix, ev_key.as_ref())?;
            if sequence > prune_through {
                break;
            }
            if pinned_events.contains(&(tenant_str.clone(), instance_str.clone(), sequence)) {
                continue;
            }
            batch.delete_cf(events_cf, ev_key.as_ref());
            pruned += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
        }
    }

    if pruned > 0 {
        write_sync(db, batch)?;
    }
    Ok(pruned)
}

#[derive(Default)]
struct ArchiveOutcome {
    archived_instances: u64,
    pruned_events: u64,
    pruned_snapshots: u64,
}

fn archive_and_prune_completed_instances(
    db: &DB,
    now_epoch_ms: u64,
    cutoff_epoch_ms: u64,
    pinned_events: &HashSet<(String, String, u64)>,
    remaining_budget: &mut usize,
) -> Result<ArchiveOutcome, StoreError> {
    let completed_cf = cf(db, COMPLETED_INSTANCE_INDEX_CF)?;
    let archive_cf = cf(db, ARCHIVED_INSTANCE_META_CF)?;
    let events_cf = cf(db, EVENTS_CF)?;
    let snapshots_cf = cf(db, SNAPSHOTS_CF)?;
    let stream_meta_cf = cf(db, STREAM_META_CF)?;
    let boundary_subs_cf = cf(db, BOUNDARY_SUBSCRIPTIONS_CF)?;

    let mut outcome = ArchiveOutcome::default();
    let mut batch = WriteBatch::default();

    for item in db.iterator_cf(completed_cf, IteratorMode::Start) {
        if *remaining_budget == 0 {
            break;
        }
        let (index_key, meta_bytes) = item.map_err(unavailable)?;
        let (completed_at, prefix) = split_completed_instance_index_key(index_key.as_ref())?;
        if completed_at > cutoff_epoch_ms {
            break;
        }
        let mut meta: ArchivedInstanceMeta = serde_json::from_slice(meta_bytes.as_ref())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        // Skip this instance if any of its events are still pinned by unconsumed outbox entries.
        let has_pinned = pinned_events
            .iter()
            .any(|(t, i, _)| t == &meta.tenant_id && i == &meta.instance_id);
        if has_pinned {
            continue;
        }

        meta.archived_at_epoch_ms = now_epoch_ms;
        let archived_bytes =
            serde_json::to_vec(&meta).map_err(|error| StoreError::Unavailable(error.to_string()))?;
        batch.put_cf(archive_cf, prefix, archived_bytes);

        let tenant_id = TenantId::new(meta.tenant_id.clone())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        let instance_id = InstanceId::new(meta.instance_id.clone())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;

        // Delete all events belonging to this completed instance.
        let ev_start = event_storage_key(&tenant_id, &instance_id, 0);
        for ev_item in db.iterator_cf(events_cf, IteratorMode::From(&ev_start, Direction::Forward))
        {
            let (ev_key, _) = ev_item.map_err(unavailable)?;
            if !ev_key.starts_with(prefix) {
                break;
            }
            batch.delete_cf(events_cf, ev_key.as_ref());
            outcome.pruned_events += 1;
            *remaining_budget = remaining_budget.saturating_sub(1);
        }

        // Delete snapshot if present.
        let snap_key = snapshot_storage_key(&tenant_id, &instance_id);
        if db
            .get_cf(snapshots_cf, &snap_key)
            .map_err(unavailable)?
            .is_some()
        {
            batch.delete_cf(snapshots_cf, &snap_key);
            outcome.pruned_snapshots += 1;
        }

        // Delete stream_meta and any residual boundary subscriptions for this instance.
        batch.delete_cf(stream_meta_cf, prefix);
        for sub_item in
            db.iterator_cf(boundary_subs_cf, IteratorMode::From(prefix, Direction::Forward))
        {
            let (sub_key, _) = sub_item.map_err(unavailable)?;
            if !sub_key.starts_with(prefix) {
                break;
            }
            batch.delete_cf(boundary_subs_cf, sub_key.as_ref());
        }

        batch.delete_cf(completed_cf, index_key.as_ref());
        outcome.archived_instances += 1;
        *remaining_budget = remaining_budget.saturating_sub(1);
    }

    if outcome.archived_instances > 0 {
        write_sync(db, batch)?;
    }
    Ok(outcome)
}

fn prune_delivered_outbox(
    db: &DB,
    prune_through_cursor: u64,
    remaining_budget: &mut usize,
) -> Result<u64, StoreError> {
    let outbox_cf = cf(db, OUTBOX_CF)?;
    let mut batch = WriteBatch::default();
    let mut pruned: u64 = 0;

    for item in db.iterator_cf(outbox_cf, IteratorMode::Start) {
        if *remaining_budget == 0 {
            break;
        }
        let (key, _) = item.map_err(unavailable)?;
        let cursor = decode_outbox_cursor(key.as_ref())
            .map_err(|error| StoreError::CorruptData(error.to_string()))?;
        if cursor > prune_through_cursor {
            break;
        }
        batch.delete_cf(outbox_cf, key.as_ref());
        pruned += 1;
        *remaining_budget = remaining_budget.saturating_sub(1);
    }

    if pruned > 0 {
        write_sync(db, batch)?;
    }
    Ok(pruned)
}

fn prune_ttl_kind(
    db: &DB,
    kind: u8,
    target_cf_name: &str,
    cutoff_epoch_ms: u64,
    remaining_budget: &mut usize,
) -> Result<u64, StoreError> {
    let ttl_cf = cf(db, LIFECYCLE_TTL_INDEX_CF)?;
    let target_cf = cf(db, target_cf_name)?;
    let kind_prefix = [kind];
    let mut batch = WriteBatch::default();
    let mut pruned: u64 = 0;

    for item in db.iterator_cf(
        ttl_cf,
        IteratorMode::From(&kind_prefix, Direction::Forward),
    ) {
        if *remaining_budget == 0 {
            break;
        }
        let (index_key, _) = item.map_err(unavailable)?;
        let (entry_kind, recorded_at, target_key) =
            split_lifecycle_ttl_index_key(index_key.as_ref())?;
        if entry_kind != kind || recorded_at > cutoff_epoch_ms {
            break;
        }
        batch.delete_cf(target_cf, target_key);
        batch.delete_cf(ttl_cf, index_key.as_ref());
        pruned += 1;
        *remaining_budget = remaining_budget.saturating_sub(1);
    }

    if pruned > 0 {
        write_sync(db, batch)?;
    }
    Ok(pruned)
}

fn write_sync(db: &DB, batch: WriteBatch) -> Result<(), StoreError> {
    let mut options = WriteOptions::default();
    options.set_sync(true);
    db.write_opt(batch, &options).map_err(unavailable)
}
