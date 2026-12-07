//! S-02: Production Vault lease renewal and outage circuit-breaker state machine.

use std::time::{Duration, Instant};

/// Tracks Vault authentication token lease TTL and outage backoff state.
#[derive(Debug, Clone)]
pub struct VaultLeaseManager {
    lease_duration: Duration,
    acquired_at: Instant,
    consecutive_failures: u32,
    circuit_open_until: Option<Instant>,
}

impl VaultLeaseManager {
    pub fn new(lease_duration: Duration, now: Instant) -> Self {
        Self {
            lease_duration,
            acquired_at: now,
            consecutive_failures: 0,
            circuit_open_until: None,
        }
    }

    /// Returns true once 75% of the lease TTL has elapsed so the caller can
    /// proactively renew the Vault token before expiry.
    pub fn needs_renewal(&self, now: Instant) -> bool {
        let renew_threshold = self.lease_duration.mul_f64(0.75);
        now.saturating_duration_since(self.acquired_at) >= renew_threshold
    }

    /// Returns true when the Vault outage circuit breaker is currently open.
    pub fn is_circuit_open(&self, now: Instant) -> bool {
        self.circuit_open_until.is_some_and(|until| now < until)
    }

    /// Records a successful Vault renewal and closes the circuit breaker.
    pub fn record_renewed(&mut self, next_lease_duration: Duration, now: Instant) {
        self.lease_duration = next_lease_duration;
        self.acquired_at = now;
        self.consecutive_failures = 0;
        self.circuit_open_until = None;
    }

    /// Records a Vault outage failure and opens the circuit breaker with bounded
    /// exponential backoff (capped at 60s) so cached DEK lookups remain fast.
    pub fn record_outage(&mut self, now: Instant) -> Duration {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let shift = self.consecutive_failures.saturating_sub(1).min(6);
        let backoff = Duration::from_secs(1_u64 << shift).min(Duration::from_secs(60));
        self.circuit_open_until = Some(now + backoff);
        backoff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renews_at_75_percent_and_opens_circuit_on_outage() {
        let start = Instant::now();
        let mut mgr = VaultLeaseManager::new(Duration::from_secs(100), start);
        assert!(!mgr.needs_renewal(start + Duration::from_secs(50)));
        assert!(mgr.needs_renewal(start + Duration::from_secs(75)));

        let backoff1 = mgr.record_outage(start + Duration::from_secs(75));
        assert_eq!(backoff1, Duration::from_secs(1));
        assert!(mgr.is_circuit_open(start + Duration::from_secs(75)));

        mgr.record_renewed(Duration::from_secs(200), start + Duration::from_secs(80));
        assert!(!mgr.is_circuit_open(start + Duration::from_secs(80)));
        assert!(!mgr.needs_renewal(start + Duration::from_secs(150)));
    }
}
