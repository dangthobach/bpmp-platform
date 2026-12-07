//! Engine HTTP observability endpoints: `/healthz`, `/readyz`, and Prometheus `/metrics`.
//!
//! Zero external HTTP framework dependencies: uses Tokio TCP listener directly so
//! it stays lightweight and compatible with offline builds.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Lock-free engine metrics snapshot exposed at `/metrics`.
#[derive(Debug, Default)]
pub struct EngineMetrics {
    pub ready: AtomicBool,
    pub commands_total: AtomicU64,
    pub raft_apply_total: AtomicU64,
    pub outbox_backlog_depth: AtomicU64,
    pub runtime_incidents_open: AtomicU64,
    pub timer_dispatch_lag_seconds: AtomicU64,
}

impl EngineMetrics {
    pub fn render_prometheus(&self) -> String {
        let mut out = String::with_capacity(512);
        let _ = writeln!(out, "# HELP bpmp_commands_total Total workflow commands processed.");
        let _ = writeln!(out, "# TYPE bpmp_commands_total counter");
        let _ = writeln!(out, "bpmp_commands_total {}", self.commands_total.load(Ordering::Relaxed));
        let _ = writeln!(out, "# HELP bpmp_raft_apply_total Total Raft state-machine entries applied.");
        let _ = writeln!(out, "# TYPE bpmp_raft_apply_total counter");
        let _ = writeln!(out, "bpmp_raft_apply_total {}", self.raft_apply_total.load(Ordering::Relaxed));
        let _ = writeln!(out, "# HELP bpmp_outbox_backlog_depth Pending outbox records awaiting publication.");
        let _ = writeln!(out, "# TYPE bpmp_outbox_backlog_depth gauge");
        let _ = writeln!(
            out,
            "bpmp_outbox_backlog_depth {}",
            self.outbox_backlog_depth.load(Ordering::Relaxed)
        );
        let _ = writeln!(out, "# HELP bpmp_runtime_incidents_open Currently open runtime incidents.");
        let _ = writeln!(out, "# TYPE bpmp_runtime_incidents_open gauge");
        let _ = writeln!(
            out,
            "bpmp_runtime_incidents_open {}",
            self.runtime_incidents_open.load(Ordering::Relaxed)
        );
        let _ = writeln!(out, "# HELP bpmp_timer_dispatch_lag_seconds Maximum timer dispatch lag in seconds.");
        let _ = writeln!(out, "# TYPE bpmp_timer_dispatch_lag_seconds gauge");
        let _ = writeln!(
            out,
            "bpmp_timer_dispatch_lag_seconds {}",
            self.timer_dispatch_lag_seconds.load(Ordering::Relaxed)
        );
        out
    }

    pub fn format_http_response(&self, request_line: &str) -> String {
        let path = request_line.split_whitespace().nth(1).unwrap_or("/");
        let (status, content_type, body) = match path {
            "/healthz" => ("200 OK", "application/json", "{\"status\":\"alive\"}\n".to_owned()),
            "/readyz" => {
                if self.ready.load(Ordering::Acquire) {
                    ("200 OK", "application/json", "{\"status\":\"ready\"}\n".to_owned())
                } else {
                    (
                        "503 Service Unavailable",
                        "application/json",
                        "{\"status\":\"not_ready\"}\n".to_owned(),
                    )
                }
            }
            "/metrics" => (
                "200 OK",
                "text/plain; version=0.0.4; charset=utf-8",
                self.render_prometheus(),
            ),
            _ => ("404 Not Found", "text/plain; charset=utf-8", "not found\n".to_owned()),
        };
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }
}

/// Serves `/healthz`, `/readyz`, and `/metrics` on the bound TCP listener.
///
/// # Errors
///
/// Returns an I/O error if accepting incoming connections fails fatally.
pub async fn serve_observability(
    listener: TcpListener,
    metrics: Arc<EngineMetrics>,
) -> std::io::Result<()> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let metrics = Arc::clone(&metrics);
        tokio::spawn(async move {
            let mut buf = [0_u8; 1024];
            if let Ok(n) = stream.read(&mut buf).await
                && n > 0
            {
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let response = metrics.format_http_response(first_line);
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_healthz_readyz_and_prometheus_metrics() {
        let metrics = EngineMetrics::default();
        metrics.commands_total.store(42, Ordering::Relaxed);
        metrics.runtime_incidents_open.store(3, Ordering::Relaxed);

        assert!(metrics.format_http_response("GET /healthz HTTP/1.1").starts_with("HTTP/1.1 200 OK"));
        assert!(metrics.format_http_response("GET /readyz HTTP/1.1").starts_with("HTTP/1.1 503"));

        metrics.ready.store(true, Ordering::Release);
        assert!(metrics.format_http_response("GET /readyz HTTP/1.1").starts_with("HTTP/1.1 200 OK"));

        let prom = metrics.format_http_response("GET /metrics HTTP/1.1");
        assert!(prom.contains("bpmp_commands_total 42"));
        assert!(prom.contains("bpmp_runtime_incidents_open 3"));
    }
}
