//! Playground dashboard: panggil model lewat pipeline yang sama dengan `/v1/*`, tetapi
//! dengan sesi dashboard sebagai pengganti virtual key. Budget organisasi dan pengguna
//! tetap berlaku, dan request tercatat di log atas nama pengguna itu.

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use std::net::SocketAddr;

use keiko_core::translate::Format;

use crate::auth::{Admin, Role};
use crate::pipeline::{Actor, ReqCtx};
use crate::routes_v1::{base_ctx, chat_with, passthrough_with};
use crate::state::AppState;

/// User agent yang dicatat untuk request playground, supaya bisa dipisahkan di log.
pub const USER_AGENT: &str = "keiko-playground";

fn ctx_for(a: &Admin, headers: &HeaderMap, peer: &SocketAddr, endpoint: &str, fmt: Format, raw: Bytes, op: &str) -> ReqCtx {
    let mut ctx = base_ctx(headers, peer, endpoint, fmt, raw, op);
    ctx.actor = Some(Actor { user_id: a.user_id, org_id: a.org_id });
    ctx.user_agent = Some(USER_AGENT.into());
    ctx.client_ip = a.ip.clone().or(ctx.client_ip);
    ctx
}

pub async fn chat(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    if let Err(e) = a.require(Role::Member) {
        return e.into_response();
    }
    chat_with(s, ctx_for(&a, &headers, &peer, "/v1/chat/completions", Format::Openai, raw, "chat"), None, None).await
}

pub async fn messages(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    if let Err(e) = a.require(Role::Member) {
        return e.into_response();
    }
    chat_with(s, ctx_for(&a, &headers, &peer, "/v1/messages", Format::Claude, raw, "chat"), None, None).await
}

async fn pass(s: AppState, a: Admin, peer: SocketAddr, headers: HeaderMap, raw: Bytes, path: &str) -> Response {
    if let Err(e) = a.require(Role::Member) {
        return e.into_response();
    }
    let op = path.split('/').next().unwrap_or("call");
    passthrough_with(s.clone(), ctx_for(&a, &headers, &peer, &format!("/v1/{path}"), Format::Openai, raw, op), path).await
}

pub async fn embeddings(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    pass(s, a, peer, headers, raw, "embeddings").await
}

pub async fn images(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    pass(s, a, peer, headers, raw, "images/generations").await
}

pub async fn speech(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    pass(s, a, peer, headers, raw, "audio/speech").await
}

pub async fn moderations(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    pass(s, a, peer, headers, raw, "moderations").await
}

pub async fn systemone(State(s): State<AppState>, a: Admin, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, raw: Bytes) -> Response {
    pass(s, a, peer, headers, raw, crate::systemone::PATH).await
}
