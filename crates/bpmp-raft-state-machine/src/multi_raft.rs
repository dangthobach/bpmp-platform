//! P-01 & E-11: Multi-Raft shard routing by `(TenantId, StreamId)`, per-group
//! admission control, and linearizable read-index consistency modes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::RwLock;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Identifier for a single Raft consensus group (shard).
pub type RaftGroupId = u32;

/// Read consistency mode for workflow queries (`E-11`).
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ReadConsistency {
    /// Verifies quorum leadership via Raft read-index before reading local state.
    Linearizable,
    /// Reads directly from local RocksDB replica (may lag behind leader).
    StaleLocal,
}

/// Deterministic FNV-1a 64-bit hash mapping `(tenant_id, stream_id)` to a Raft group.
pub fn shard_for_stream(tenant_id: &str, stream_id: &str, group_count: u32) -> RaftGroupId {
    if group_count <= 1 {
        return 0;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in tenant_id.as_bytes().iter().chain(&[0x1f]).chain(stream_id.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    #[allow(clippy::cast_possible_truncation)]
    let shard = (hash % u64::from(group_count)) as u32;
    shard
}

/// Per-group routing & admission control table replacing a single global semaphore.
pub struct MultiRaftRouter {
    group_count: u32,
    permits: Vec<Arc<Semaphore>>,
    leaders: RwLock<BTreeMap<RaftGroupId, u64>>,
}

impl MultiRaftRouter {
    pub fn new(group_count: u32, max_in_flight_per_group: usize) -> Self {
        let count = group_count.max(1);
        let permits = (0..count)
            .map(|_| Arc::new(Semaphore::new(max_in_flight_per_group.max(1))))
            .collect();
        Self {
            group_count: count,
            permits,
            leaders: RwLock::new(BTreeMap::new()),
        }
    }

    pub fn group_for(&self, tenant_id: &str, stream_id: &str) -> RaftGroupId {
        shard_for_stream(tenant_id, stream_id, self.group_count)
    }

    /// Acquires a non-blocking admission permit scoped strictly to the target shard.
    pub fn try_admit(&self, group: RaftGroupId) -> Option<OwnedSemaphorePermit> {
        self.permits
            .get(usize::try_from(group).ok()?)?
            .clone()
            .try_acquire_owned()
            .ok()
    }

    pub fn update_leader(&self, group: RaftGroupId, leader_node_id: u64) {
        if let Ok(mut guard) = self.leaders.write() {
            guard.insert(group, leader_node_id);
        }
    }

    pub fn leader_for(&self, group: RaftGroupId) -> Option<u64> {
        self.leaders.read().ok()?.get(&group).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_streams_deterministically_with_per_group_permits() {
        let router = MultiRaftRouter::new(16, 2);
        let g1 = router.group_for("tenant-a", "inst-1");
        assert_eq!(g1, router.group_for("tenant-a", "inst-1"));
        assert!(g1 < 16);

        let _p1 = router.try_admit(g1).expect("permit 1");
        let _p2 = router.try_admit(g1).expect("permit 2");
        assert!(router.try_admit(g1).is_none());

        // Another shard remains completely unaffected (no global semaphore contention)
        let other = (g1 + 1) % 16;
        assert!(router.try_admit(other).is_some());

        router.update_leader(g1, 3);
        assert_eq!(router.leader_for(g1), Some(3));
    }
}
