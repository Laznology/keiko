//! Strategi combo `smart` (model router memilih anggota) dan `fusion`
//! (anggota menjawab paralel, judge model menggabungkan), padanan
//! `handleFusionChat` dan smart routing di open-sse/services/combo.js.

use axum::body::Body;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde_json::{json, Value};

use keiko_core::model::{resolve, Resolved};
use keiko_core::translate::{self, Format, StreamEncoder};
use keiko_core::usage::Usage;

use crate::budget::{self, BudgetState};
use crate::logs::LogRecord;
use crate::pipeline::{attempt_all, error_response, finalize, Candidate, ReqCtx};
use crate::state::AppState;

fn last_user_text(openai_body: &Value) -> String {
    openai_body
        .get("messages")
        .and_then(|m| m.as_array())
        .and_then(|a| a.iter().rev().find(|m| m["role"] == "user"))
        .map(|m| match &m["content"] {
            Value::String(s) => s.clone(),
            Value::Array(p) => p.iter().filter_map(|x| x.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(" "),
            _ => String::new(),
        })
        .unwrap_or_default()
        .chars()
        .take(4000)
        .collect()
}

/// Panggil satu model secara non-stream dengan body OpenAI dan kembalikan respons OpenAI.
pub async fn call_openai(state: &AppState, ctx: &ReqCtx, model: &str, body: Value, budgets: &[BudgetState]) -> Result<(Value, Usage, Candidate, i64), String> {
    let rt = state.rt();
    let cands = match resolve(model, &rt.catalog, &rt.aliases, &rt.combo_names()) {
        Resolved::Direct { provider, model } => vec![Candidate { provider, model }],
        Resolved::Combo(c) => crate::pipeline::expand(&rt, state, &c, &[]).0,
    };
    let mut attempts = vec![];
    let s = attempt_all(state, ctx, model, &cands, &Format::Openai, &body, false, budgets, &mut attempts).await.map_err(|f| f.message)?;
    let v = crate::executor::parse_body(&s.resp.bytes().await.map_err(|e| e.to_string())?)?;
    let up = if s.upstream_format == Format::Ollama { Format::Openai } else { s.upstream_format.clone() };
    let usage = translate::usage_from_response(&up, &v);
    let out = translate::response_to_openai(&up, v);
    let cost = rt.pricing.cost_micros(&s.cand.provider, &s.cand.model, &usage);
    if cost > 0 {
        let _ = budget::record(&state.db, budgets, &s.cand.provider, &s.cand.model, cost).await;
    }
    Ok((out, usage, s.cand, cost))
}

/// Pilih indeks kandidat terbaik memakai model router (`config.router_model`).
pub async fn smart_pick(state: &AppState, ctx: &ReqCtx, cands: &[Candidate], cfg: &Value, client_body: &Value, budgets: &[BudgetState]) -> Option<(usize, i64)> {
    let router = cfg.get("router_model").and_then(|v| v.as_str())?;
    let oa = translate::request_to_openai(&ctx.client_format, client_body.clone()).ok()?;
    let list: String = cands.iter().enumerate().map(|(i, c)| format!("{i}: {}/{}", c.provider, c.model)).collect::<Vec<_>>().join("\n");
    let body = json!({
        "model": router,
        "max_tokens": 8,
        "temperature": 0,
        "messages": [
            {"role": "system", "content": format!("You route requests to the best model. Candidates:\n{list}\nReply with the index number only.")},
            {"role": "user", "content": last_user_text(&oa)}
        ]
    });
    let (resp, _, _, cost) = call_openai(state, ctx, router, body, budgets).await.ok()?;
    let text = resp.pointer("/choices/0/message/content").and_then(|v| v.as_str()).unwrap_or("");
    let idx: usize = text.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse().ok()?;
    Some((idx, cost))
}

/// Combo fusion: semua anggota menjawab paralel, lalu judge menggabungkan jawaban.
#[allow(clippy::too_many_arguments)]
pub async fn fusion(state: AppState, ctx: ReqCtx, mut log: LogRecord, budgets: Vec<BudgetState>, requested: String, cands: Vec<Candidate>, cfg: Value, client_body: Value, stream: bool) -> Response {
    let oa = match translate::request_to_openai(&ctx.client_format, client_body) {
        Ok(v) => v,
        Err(e) => return error_response(&ctx, 400, &e.to_string()),
    };
    let mut member_body = oa.clone();
    if let Some(o) = member_body.as_object_mut() {
        o.remove("stream");
        o.remove("stream_options");
    }
    let futs = cands.iter().map(|c| {
        let st = state.clone();
        let cx = ctx.clone();
        let b = member_body.clone();
        let bud = budgets.clone();
        let name = format!("{}/{}", c.provider, c.model);
        async move { (name.clone(), call_openai(&st, &cx, &name, b, &bud).await) }
    });
    let results = futures::future::join_all(futs).await;
    let mut usage = Usage::default();
    let mut cost = 0i64;
    let mut answers = Vec::new();
    for (name, r) in &results {
        match r {
            Ok((v, u, _, c)) => {
                usage.input_tokens += u.input_tokens;
                usage.output_tokens += u.output_tokens;
                usage.cache_read_tokens += u.cache_read_tokens;
                usage.cache_write_tokens += u.cache_write_tokens;
                usage.reasoning_tokens += u.reasoning_tokens;
                cost += c;
                answers.push((name.clone(), v.pointer("/choices/0/message/content").and_then(|x| x.as_str()).unwrap_or("").to_string()));
            }
            Err(e) => tracing::warn!(member = %name, error = %e, "anggota fusion gagal"),
        }
    }
    if answers.is_empty() {
        finalize(&state, &ctx, log, &budgets, None, usage, cost, 502, None, Some("semua anggota fusion gagal".into()), None, None).await;
        return error_response(&ctx, 502, "semua anggota fusion gagal");
    }
    let judge = cfg.get("judge_model").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| answers[0].0.clone());
    let joined: String = answers.iter().enumerate().map(|(i, (n, a))| format!("### Answer {} ({n})\n{a}", i + 1)).collect::<Vec<_>>().join("\n\n");
    let mut judge_body = member_body.clone();
    if let Some(msgs) = judge_body.get_mut("messages").and_then(|m| m.as_array_mut()) {
        msgs.push(json!({"role": "user", "content": format!("Several assistants answered the conversation above. Combine them into one best final answer for the user. Do not mention the other assistants.\n\n{joined}")}));
    }
    let final_resp = match call_openai(&state, &ctx, &judge, judge_body, &budgets).await {
        Ok((v, u, c, jc)) => {
            usage.input_tokens += u.input_tokens;
            usage.output_tokens += u.output_tokens;
            cost += jc;
            log.provider = Some(c.provider);
            log.model = Some(c.model);
            v
        }
        Err(e) => {
            finalize(&state, &ctx, log, &budgets, None, usage, cost, 502, None, Some(format!("judge gagal: {e}")), None, None).await;
            return error_response(&ctx, 502, &format!("judge fusion gagal: {e}"));
        }
    };
    let mut fr = final_resp.clone();
    fr["usage"] = usage.to_openai();
    fr["model"] = json!(requested);
    let text = fr.to_string();
    finalize(&state, &ctx, log, &budgets, None, usage, cost, 200, Some(text), None, None, None).await;
    if stream {
        let mut enc = StreamEncoder::new(&ctx.client_format, &requested);
        let mut out = Vec::new();
        for c in translate::response_to_chunks(&fr) {
            out.extend(enc.on_chunk(&c));
        }
        out.extend(enc.finish(&usage));
        let mut r = Response::new(Body::from(Bytes::from(out)));
        r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(if ctx.client_format == Format::Ollama { "application/x-ndjson" } else { "text/event-stream" }));
        return r;
    }
    axum::Json(translate::response_from_openai(&ctx.client_format, fr)).into_response()
}
