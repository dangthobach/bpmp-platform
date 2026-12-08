//! P-02: Non-blocking group commit batcher and async store boundary primitives
//! eliminating `spawn_blocking` / `block_on` thread-pool bouncing on the hot path.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

/// Boxed async future alias for non-blocking store port traits.
pub type BoxStoreFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Configuration for coalescing concurrent commits into one Raft `client_write`.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct GroupCommitConfig {
    pub max_batch_size: usize,
    pub max_wait: Duration,
    pub channel_capacity: usize,
}

impl Default for GroupCommitConfig {
    fn default() -> Self {
        Self {
            max_batch_size: 64,
            max_wait: Duration::from_millis(2),
            channel_capacity: 4_096,
        }
    }
}

/// Handle used by callers to submit a prepared write into a group-commit window.
pub struct GroupCommitHandle<Req, Resp> {
    tx: mpsc::Sender<(Req, oneshot::Sender<Resp>)>,
}

impl<Req, Resp> Clone for GroupCommitHandle<Req, Resp> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
        }
    }
}

/// Error returned when the background group-commit worker has shut down.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct GroupCommitClosed;

impl fmt::Display for GroupCommitClosed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("group commit worker is closed")
    }
}

impl std::error::Error for GroupCommitClosed {}

impl<Req, Resp> GroupCommitHandle<Req, Resp> {
    /// Submits one request and awaits its individual response after the coalesced
    /// batch commits.
    ///
    /// # Errors
    /// Returns [`GroupCommitClosed`] if the group-commit worker has shut down.
    pub async fn submit(&self, req: Req) -> Result<Resp, GroupCommitClosed> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send((req, reply_tx))
            .await
            .map_err(|_| GroupCommitClosed)?;
        reply_rx.await.map_err(|_| GroupCommitClosed)
    }
}

/// Spawns a background group-commit coordinator that drains up to `max_batch_size`
/// items within `max_wait` and invokes `commit_batch` once per coalesced group.
pub fn spawn_group_committer<Req, Resp, F, Fut>(
    config: GroupCommitConfig,
    mut commit_batch: F,
) -> GroupCommitHandle<Req, Resp>
where
    Req: Send + 'static,
    Resp: Send + 'static,
    F: FnMut(Vec<Req>) -> Fut + Send + 'static,
    Fut: Future<Output = Vec<Resp>> + Send,
{
    let (tx, mut rx) = mpsc::channel::<(Req, oneshot::Sender<Resp>)>(config.channel_capacity.max(1));
    let max_batch = config.max_batch_size.max(1);
    let max_wait = config.max_wait;

    tokio::spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut reqs = Vec::with_capacity(max_batch);
            let mut replies = Vec::with_capacity(max_batch);
            reqs.push(first.0);
            replies.push(first.1);

            let deadline = tokio::time::Instant::now() + max_wait;
            while reqs.len() < max_batch {
                match rx.try_recv() {
                    Ok((req, reply)) => {
                        reqs.push(req);
                        replies.push(reply);
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {
                        match tokio::time::timeout_at(deadline, rx.recv()).await {
                            Ok(Some((req, reply))) => {
                                reqs.push(req);
                                replies.push(reply);
                            }
                            _ => break,
                        }
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => break,
                }
            }

            let responses = commit_batch(reqs).await;
            for (reply, resp) in replies.into_iter().zip(responses) {
                let _ = reply.send(resp);
            }
        }
    });

    GroupCommitHandle { tx }
}
