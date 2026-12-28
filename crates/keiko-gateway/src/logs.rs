//! Log per request: setiap panggilan yang lewat gateway dicatat dengan token
//! input/output/cache, biaya, waktu respons, body request mentah dan body respons.
//! Penulisan dilakukan task latar secara batch agar tidak menahan request.

use serde::Serialize;
use serde_json::Value;
use sqlx::{PgPool, Postgres, QueryBuilder};
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Default)]
pub struct Attempt {
    pub provider: String,
    pub model: String,
    pub connection_id: Option<Uuid>,
    pub status: u16,
    pub error: Option<String>,
    pub latency_ms: u64,
    pub cooldown_ms: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct LogRecord {
    pub id: Uuid,
    pub trace_id: Option<String>,
    pub org_id: Option<Uuid>,
    pub key_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub team_id: Option<Uuid>,
    pub project_id: Option<Uuid>,
    pub endpoint: String,
    pub client_format: String,
    pub requested_model: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub connection_id: Option<Uuid>,
    pub combo: Option<String>,
    pub stream: bool,
    pub status_code: i32,
    pub error: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_micros: i64,
    pub latency_ms: i64,
    pub ttft_ms: Option<i64>,
    pub upstream_latency_ms: Option<i64>,
    pub attempts: Vec<Attempt>,
    pub request_headers: Value,
    pub request_body: Option<Value>,
    pub request_body_raw: Option<String>,
    pub response_body: Option<String>,
    pub response_truncated: bool,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Clone)]
pub struct LogSink {
    tx: mpsc::Sender<LogRecord>,
}

impl LogSink {
    /// Jalankan writer latar. Mengembalikan sink dan handle task.
    pub fn spawn(db: PgPool) -> (LogSink, tokio::task::JoinHandle<()>) {
        let (tx, mut rx) = mpsc::channel::<LogRecord>(20_000);
        let h = tokio::spawn(async move {
            let mut buf: Vec<LogRecord> = Vec::with_capacity(200);
            loop {
                let got = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await;
                match got {
                    Ok(Some(r)) => {
                        buf.push(r);
                        while buf.len() < 200 {
                            match rx.try_recv() {
                                Ok(r) => buf.push(r),
                                Err(_) => break,
                            }
                        }
                    }
                    Ok(None) => {
                        if !buf.is_empty() {
                            let _ = insert_batch(&db, &buf).await;
                        }
                        break;
                    }
                    Err(_) => {}
                }
                if !buf.is_empty() {
                    if let Err(e) = insert_batch(&db, &buf).await {
                        tracing::error!(error = %e, n = buf.len(), "gagal menulis request log");
                    }
                    buf.clear();
                }
            }
        });
        (LogSink { tx }, h)
    }

    pub fn send(&self, r: LogRecord) {
        if self.tx.try_send(r).is_err() {
            metrics::counter!("keiko_request_logs_dropped_total").increment(1);
        }
    }
}

/// Potong teks pada batas byte UTF-8.
pub fn truncate(s: &str, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s.to_string(), false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

/// Header request dengan nilai rahasia disamarkan.
pub fn redact_headers(h: &axum::http::HeaderMap) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in h.iter() {
        let name = k.as_str().to_lowercase();
        let val = if matches!(name.as_str(), "authorization" | "x-api-key" | "x-goog-api-key" | "cookie" | "proxy-authorization") {
            "[redacted]".to_string()
        } else {
            v.to_str().unwrap_or("").to_string()
        };
        m.insert(name, Value::String(val));
    }
    Value::Object(m)
}

pub async fn insert_batch(db: &PgPool, rows: &[LogRecord]) -> Result<(), sqlx::Error> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new(
        "INSERT INTO request_logs (id, trace_id, org_id, key_id, user_id, team_id, project_id, endpoint, client_format, requested_model, provider, model, connection_id, combo, stream, status_code, error, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, cost_micros, latency_ms, ttft_ms, upstream_latency_ms, attempts, request_headers, request_body, request_body_raw, response_body, response_truncated, client_ip, user_agent) ",
    );
    qb.push_values(rows, |mut b, r| {
        b.push_bind(r.id)
            .push_bind(&r.trace_id)
            .push_bind(r.org_id)
            .push_bind(r.key_id)
            .push_bind(r.user_id)
            .push_bind(r.team_id)
            .push_bind(r.project_id)
            .push_bind(&r.endpoint)
            .push_bind(&r.client_format)
            .push_bind(&r.requested_model)
            .push_bind(&r.provider)
            .push_bind(&r.model)
            .push_bind(r.connection_id)
            .push_bind(&r.combo)
            .push_bind(r.stream)
            .push_bind(r.status_code)
            .push_bind(&r.error)
            .push_bind(r.input_tokens)
            .push_bind(r.output_tokens)
            .push_bind(r.cache_read_tokens)
            .push_bind(r.cache_write_tokens)
            .push_bind(r.reasoning_tokens)
            .push_bind(r.cost_micros)
            .push_bind(r.latency_ms)
            .push_bind(r.ttft_ms)
            .push_bind(r.upstream_latency_ms)
            .push_bind(serde_json::to_value(&r.attempts).unwrap_or(Value::Array(vec![])))
            .push_bind(&r.request_headers)
            .push_bind(&r.request_body)
            .push_bind(&r.request_body_raw)
            .push_bind(&r.response_body)
            .push_bind(r.response_truncated)
            .push_bind(&r.client_ip)
            .push_bind(&r.user_agent);
    });
    qb.build().execute(db).await?;
    Ok(())
}

/// Hapus log yang lebih tua dari retensi.
pub async fn purge_old(db: &PgPool, days: i64) -> Result<u64, sqlx::Error> {
    let r = sqlx::query("DELETE FROM request_logs WHERE created_at < now() - make_interval(days => $1)").bind(days as i32).execute(db).await?;
    sqlx::query("DELETE FROM mcp_call_logs WHERE created_at < now() - make_interval(days => $1)").bind(days as i32).execute(db).await?;
    Ok(r.rows_affected())
}
