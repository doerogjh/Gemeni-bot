//! HTTP REST & SSE routes with constant-time PIN auth, rate limiting, and true SSE abort detection.

use crate::{
    agent_runner::Orchestrator,
    config::{Config, StorageMode},
    cron::compute_next_run,
    events::{EventHub, ServerEvent},
    models::{new_id, now, snippet, AgentInput, MediaRef, Message, TaskInput, Ts},
    sandbox,
    security::{client_ip, constant_time_pin_eq, rate_limit_response, sha256_hex, RateLimiter},
    storage::Storage,
    tasks::execute_single_task,
    tools, web,
};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, patch, post, put},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{Datelike, TimeZone, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower_http::compression::CompressionLayer;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub storage: Storage,
    pub orch: Orchestrator,
    pub hub: EventHub,
    pub started_at: Ts,
    pub login_limiter: Arc<RateLimiter>,
    pub api_limiter: Arc<RateLimiter>,
}

impl AppState {
    pub fn new(config: Arc<Config>, storage: Storage, orch: Orchestrator, hub: EventHub) -> Self {
        Self {
            config,
            storage,
            orch,
            hub,
            started_at: now(),
            // 5 PIN attempts per 5 minutes per IP
            login_limiter: Arc::new(RateLimiter::new(5, Duration::from_secs(300))),
            // 180 API calls per minute per IP
            api_limiter: Arc::new(RateLimiter::new(180, Duration::from_secs(60))),
        }
    }

    async fn guard(
        &self,
        headers: &HeaderMap,
        remote: Option<SocketAddr>,
    ) -> Result<(), Response> {
        let ip = client_ip(headers, remote);
        if let Err(wait) = self.api_limiter.check(&ip) {
            return Err(rate_limit_response(wait));
        }
        if self.config.access_pin.is_none() {
            return Ok(());
        }
        let Some(token) = extract_session_token(headers) else {
            return Err(unauthorized_response());
        };
        let hash = sha256_hex(&token);
        match self.storage.db.session_valid(hash).await {
            Ok(true) => Ok(()),
            _ => Err(unauthorized_response()),
        }
    }
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "Потрібна авторизація за PIN-кодом", "auth_required": true })),
    )
        .into_response()
}

fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    if let Some(tok) = headers
        .get("x-session-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(tok.to_string());
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k.trim() == "gemeni_session" && !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

fn maybe_addr(ci: Option<ConnectInfo<SocketAddr>>) -> Option<SocketAddr> {
    ci.map(|c| c.0)
}

fn db_err(e: String) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response()
}

fn bad_req(msg: impl Into<String>) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg.into() }))).into_response()
}

/// Builds the full application router:
/// * Static assets & JSON REST endpoints pass through Gzip + Brotli `CompressionLayer`.
/// * Streaming SSE endpoints (`/api/events`, `/api/chats/:id/send`, `/api/chats/:id/regenerate`)
///   bypass compression buffering so chunks arrive instantaneously token-by-token.
pub fn build_router(state: AppState) -> Router {
    let compressed = Router::new()
        .route("/", get(web::index_handler))
        .route("/sw.js", get(web::sw_handler))
        .route("/manifest.json", get(web::manifest_handler))
        // Legacy v1 shell paths: у клиентов в кэше остался старый index.html,
        // который ссылается на /app.js и /styles.css. Отдаём одноразовый шим,
        // который чистит кэши, снимает старый Service Worker и перезагружает PWA.
        .route("/app.js", get(legacy_v1_app_js))
        .route("/styles.css", get(legacy_v1_styles))
        .route("/icon.svg", get(legacy_v1_icon))
        .route("/css/*path", get(fetch_css))
        .route("/js/*path", get(fetch_js))
        .route("/fonts/*path", get(fetch_fonts))
        .route("/icons/*path", get(fetch_icons))
        .route("/health", get(health))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/agents", get(list_agents).post(create_agent))
        .route(
            "/api/agents/:id",
            put(update_agent).delete(delete_agent),
        )
        .route("/api/chats", get(list_chats).post(create_chat))
        .route(
            "/api/chats/:id",
            get(get_chat).patch(update_chat).delete(delete_chat),
        )
        .route("/api/chats/:id/search", get(search_chat))
        .route("/api/chats/:id/stop", post(stop_chat))
        .route("/api/messages/:id", patch(edit_message))
        .route("/api/media", post(upload_media))
        .route("/api/media/:id", get(get_media))
        .route("/api/tasks", get(list_tasks).post(create_task))
        .route("/api/tasks/:id", put(update_task).delete(delete_task))
        .route("/api/tasks/:id/run", post(run_task_now))
        .route("/api/memory", get(list_memory).post(create_memory))
        .route("/api/memory/:id", delete(delete_memory))
        .route("/api/sandbox/files", get(sandbox_list))
        .route(
            "/api/sandbox/file",
            get(sandbox_read).post(sandbox_write),
        )
        .route("/api/metrics", get(get_metrics))
        .route("/api/settings", put(put_setting))
        .layer(CompressionLayer::new());

    let streaming = Router::new()
        .route("/api/events", get(events_sse))
        .route("/api/chats/:id/send", post(send_message_sse))
        .route("/api/chats/:id/regenerate", post(regenerate_sse));

    compressed
        .merge(streaming)
        .layer(axum::middleware::from_fn(
            crate::security::security_headers_middleware,
        ))
        .with_state(state)
}

async fn fetch_css(Path(p): Path<String>, h: HeaderMap) -> Response {
    web::asset_handler(Path(format!("css/{}", p)), h).await
}
async fn fetch_js(Path(p): Path<String>, h: HeaderMap) -> Response {
    web::asset_handler(Path(format!("js/{}", p)), h).await
}
async fn fetch_fonts(Path(p): Path<String>, h: HeaderMap) -> Response {
    web::asset_handler(Path(format!("fonts/{}", p)), h).await
}
async fn fetch_icons(Path(p): Path<String>, h: HeaderMap) -> Response {
    web::asset_handler(Path(format!("icons/{}", p)), h).await
}

// ------------------------------------------------------------------ legacy v1 shell

const V1_MIGRATION_JS: &str = r#"(function () {
  var FLAG = 'gemeni-v2-migrated';
  try {
    if (sessionStorage.getItem(FLAG)) { location.replace('/'); return; }
    sessionStorage.setItem(FLAG, '1');
  } catch (e) {}
  var go = function () { location.replace('/'); };
  var jobs = [];
  try { if (window.caches) jobs.push(caches.keys().then(function (keys) {
    return Promise.all(keys.map(function (k) { return caches.delete(k); }));
  })); } catch (e) {}
  try { if (navigator.serviceWorker) jobs.push(navigator.serviceWorker.getRegistrations().then(function (rs) {
    return Promise.all(rs.map(function (r) { return r.unregister(); }));
  })); } catch (e) {}
  if (!jobs.length) { go(); return; }
  Promise.all(jobs).then(go).catch(go);
})();
"#;

async fn legacy_v1_app_js() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store, max-age=0"),
        ],
        V1_MIGRATION_JS,
    )
        .into_response()
}

async fn legacy_v1_styles() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store, max-age=0"),
        ],
        "",
    )
        .into_response()
}

async fn legacy_v1_icon() -> Response {
    (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, "/icons/logo.svg")]).into_response()
}

// ------------------------------------------------------------------ health & auth

pub async fn health(State(state): State<AppState>) -> Response {
    let db_ok = state.storage.db.ping().await;
    let code = if db_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let uptime = (now() - state.started_at).num_seconds().max(0);
    (
        code,
        Json(json!({
            "status": if db_ok { "ok" } else { "degraded" },
            "service": "gemeni-bot",
            "version": env!("CARGO_PKG_VERSION"),
            "build_id": web::build_id(),
            "uptime_seconds": uptime,
            "db_ok": db_ok,
            "api_key_configured": state.config.has_api_key(),
            "storage_mode": state.config.storage_mode,
            "data_dir": state.config.data_dir,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct LoginReq {
    pub pin: String,
}

pub async fn auth_login(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> Response {
    let Some(expected) = state.config.access_pin.as_deref() else {
        return Json(json!({ "authenticated": true, "token": "" })).into_response();
    };

    let ip = client_ip(&headers, maybe_addr(ci));
    if let Err(wait) = state.login_limiter.check(&ip) {
        return rate_limit_response(wait);
    }

    if !constant_time_pin_eq(expected, req.pin.trim()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Невірний PIN-код доступу" })),
        )
            .into_response();
    }

    let raw_token = format!("{}{}", new_id(), new_id()).replace('-', "");
    let hash = sha256_hex(&raw_token);
    if let Err(e) = state.storage.db.insert_session(hash).await {
        return db_err(e);
    }

    let cookie = format!(
        "gemeni_session={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000",
        raw_token
    );
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "authenticated": true, "token": raw_token })),
    )
        .into_response()
}

pub async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(tok) = extract_session_token(&headers) {
        let _ = state.storage.db.delete_session(sha256_hex(&tok)).await;
    }
    let clear = "gemeni_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0";
    (
        StatusCode::OK,
        [(header::SET_COOKIE, clear)],
        Json(json!({ "ok": true })),
    )
        .into_response()
}

// ------------------------------------------------------------------ bootstrap

pub async fn bootstrap(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    let auth_required = state.config.access_pin.is_some();
    let authed = if !auth_required {
        true
    } else if let Some(tok) = extract_session_token(&headers) {
        state
            .storage
            .db
            .session_valid(sha256_hex(&tok))
            .await
            .unwrap_or(false)
    } else {
        false
    };

    if !authed {
        return Json(json!({
            "auth_required": true,
            "authenticated": false,
            "version": env!("CARGO_PKG_VERSION"),
            "build_id": web::build_id(),
        }))
        .into_response();
    }

    if let Err(resp) = state.guard(&headers, maybe_addr(ci)).await {
        return resp;
    }

    let agents = state.storage.db.list_agents().await.unwrap_or_default();
    let chats = state.storage.db.list_chats().await.unwrap_or_default();
    let tasks = state.storage.db.list_tasks().await.unwrap_or_default();
    let memory = state.storage.db.list_memory().await.unwrap_or_default();
    let settings = state.storage.db.settings().await.unwrap_or_else(|_| json!({}));
    let metrics = state
        .storage
        .db
        .metrics(start_of_today_utc())
        .await
        .unwrap_or_else(|_| json!({}));

    Json(json!({
        "auth_required": auth_required,
        "authenticated": true,
        "version": env!("CARGO_PKG_VERSION"),
        "build_id": web::build_id(),
        "api_key_configured": state.config.has_api_key(),
        "storage_mode": state.config.storage_mode,
        "storage_warning": if state.config.storage_mode == StorageMode::Ephemeral {
            Some("На Railway не підключено постійний диск (Volume) до /data — після редеплою база скинеться.")
        } else {
            None
        },
        "data_dir": state.config.data_dir,
        "timezone": state.config.timezone.name(),
        "browser_cdp_configured": state.config.browser_cdp_url.is_some(),
        "shell_allowlist": state.config.shell_allowlist,
        "modes": [
            { "id": "fast", "label": "Fast", "desc": "Миттєва відповідь", "model": state.config.model_fast },
            { "id": "think", "label": "Think", "desc": "Глибокі міркування", "model": state.config.model_fast },
            { "id": "expert", "label": "Expert", "desc": "Максимум інтелекту", "model": state.config.model_expert },
            { "id": "lite", "label": "Lite", "desc": "Економія токенів", "model": "gemini-flash-lite-latest" }
        ],
        "tools_catalog": tools::catalog(),
        "agents": agents,
        "chats": chats,
        "tasks": tasks,
        "memory": memory,
        "settings": settings,
        "metrics": metrics,
    }))
    .into_response()
}

fn start_of_today_utc() -> Ts {
    let n = Utc::now();
    Utc.with_ymd_and_hms(n.year(), n.month(), n.day(), 0, 0, 0)
        .single()
        .unwrap_or(n)
}

// ------------------------------------------------------------------ agents CRUD

pub async fn list_agents(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.list_agents().await {
        Ok(a) => Json(a).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn create_agent(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(mut input): Json<AgentInput>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    input.name = input.name.trim().to_string();
    if input.name.is_empty() {
        return bad_req("Вкажи ім'я агента");
    }
    let handle = match state.storage.unique_handle(&input.name, None).await {
        Ok(h) => h,
        Err(e) => return db_err(e),
    };
    match state.storage.db.insert_agent(input, handle).await {
        Ok(agent) => {
            // Automatically create personal 1-on-1 chat for the new teammate
            let chat = state
                .storage
                .db
                .insert_chat(
                    "direct".into(),
                    agent.name.clone(),
                    "all".into(),
                    vec![agent.id.clone()],
                )
                .await
                .ok();
            (
                StatusCode::CREATED,
                Json(json!({ "agent": agent, "direct_chat": chat })),
            )
                .into_response()
        }
        Err(e) => db_err(e),
    }
}

pub async fn update_agent(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut input): Json<AgentInput>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    input.name = input.name.trim().to_string();
    if input.name.is_empty() {
        return bad_req("Ім'я агента не може бути порожнім");
    }
    let handle = match state.storage.unique_handle(&input.name, Some(&id)).await {
        Ok(h) => h,
        Err(e) => return db_err(e),
    };
    match state.storage.db.update_agent(&id, input, handle).await {
        Ok(Some(a)) => Json(a).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Агента не знайдено" }))).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn delete_agent(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let count = state.storage.db.list_agents().await.map(|v| v.len()).unwrap_or(0);
    if count <= 1 {
        return bad_req("У команді має залишатися хоча б один ІІ-агент");
    }
    match state.storage.db.delete_agent(&id).await {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Агента не знайдено" }))).into_response(),
        Err(e) => db_err(e),
    }
}

// ------------------------------------------------------------------ chats CRUD

pub async fn list_chats(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.list_chats().await {
        Ok(c) => Json(c).into_response(),
        Err(e) => db_err(e),
    }
}

#[derive(Deserialize)]
pub struct CreateChatReq {
    #[serde(default = "default_direct")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_all_mode")]
    pub reply_mode: String,
    pub agent_ids: Vec<String>,
}
fn default_direct() -> String {
    "direct".into()
}
fn default_all_mode() -> String {
    "all".into()
}

pub async fn create_chat(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<CreateChatReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    if req.agent_ids.is_empty() {
        return bad_req("Обери хоча б одного агента для чату");
    }
    let kind = if req.kind == "group" || req.agent_ids.len() > 1 {
        "group".to_string()
    } else {
        "direct".to_string()
    };
    let title = if req.title.trim().is_empty() {
        if kind == "group" {
            "Груповий чат".into()
        } else {
            state
                .storage
                .db
                .get_agent(&req.agent_ids[0])
                .await
                .ok()
                .flatten()
                .map(|a| a.name)
                .unwrap_or_else(|| "Діалог".into())
        }
    } else {
        req.title.trim().to_string()
    };
    match state
        .storage
        .db
        .insert_chat(kind, title, req.reply_mode, req.agent_ids)
        .await
    {
        Ok(ch) => (StatusCode::CREATED, Json(ch)).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn get_chat(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let Some(chat) = state.storage.db.get_chat(&id).await.ok().flatten() else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Чат не знайдено" }))).into_response();
    };
    let messages = state.storage.db.list_messages(&id, 300).await.unwrap_or_default();
    let active_runs = state.hub.active_runs_for_chat(&id);
    Json(json!({ "chat": chat, "messages": messages, "active_runs": active_runs })).into_response()
}

#[derive(Deserialize)]
pub struct UpdateChatReq {
    pub title: Option<String>,
    pub reply_mode: Option<String>,
    pub agent_ids: Option<Vec<String>>,
}

pub async fn update_chat(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateChatReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state
        .storage
        .db
        .update_chat(&id, req.title, req.reply_mode, req.agent_ids)
        .await
    {
        Ok(Some(ch)) => Json(ch).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Чат не знайдено" }))).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn delete_chat(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    state.hub.cancel_chat(&id, None);
    match state.storage.delete_chat_and_media(&id).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => db_err(e),
    }
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: String,
}

pub async fn search_chat(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<SearchQuery>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let term = q.q.trim();
    if term.is_empty() {
        return Json(json!({ "matches": [] })).into_response();
    }
    match state.storage.db.search_messages(&id, term).await {
        Ok(ids) => Json(json!({ "matches": ids })).into_response(),
        Err(e) => db_err(e),
    }
}

#[derive(Deserialize, Default)]
pub struct StopReq {
    pub run_id: Option<String>,
}

pub async fn stop_chat(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Option<Json<StopReq>>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let run_id = body.and_then(|b| b.0.run_id);
    let stopped = state.hub.cancel_chat(&id, run_id.as_deref());
    Json(json!({ "stopped": stopped })).into_response()
}

// ------------------------------------------------------------------ edit & media

#[derive(Deserialize)]
pub struct EditMessageReq {
    pub text: String,
    #[serde(default = "default_true")]
    pub truncate_after: bool,
}
fn default_true() -> bool {
    true
}

pub async fn edit_message(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<EditMessageReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return bad_req("Текст повідомлення не може бути порожнім");
    }
    let Some(msg) = state.storage.db.get_message(&id).await.ok().flatten() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Повідомлення не знайдено" })),
        )
            .into_response();
    };
    state.hub.cancel_chat(&msg.chat_id, None);
    if let Err(e) = state.storage.db.update_message_text(&id, text).await {
        return db_err(e);
    }
    if req.truncate_after {
        let _ = state
            .storage
            .db
            .truncate_messages(&msg.chat_id, msg.seq, false)
            .await;
    }
    let messages = state
        .storage
        .db
        .list_messages(&msg.chat_id, 300)
        .await
        .unwrap_or_default();
    Json(json!({ "ok": true, "chat_id": msg.chat_id, "messages": messages })).into_response()
}

#[derive(Deserialize)]
pub struct UploadMediaReq {
    pub chat_id: Option<String>,
    pub name: String,
    pub mime: String,
    pub data_base64: String,
}

pub async fn upload_media(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<UploadMediaReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let bytes = match B64.decode(req.data_base64.trim()) {
        Ok(b) => b,
        Err(_) => return bad_req("Некоректні дані base64 медіафайлу"),
    };
    if bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
        return bad_req("Розмір медіафайлу має бути до 16 МБ");
    }
    match state
        .storage
        .save_media(req.chat_id, req.name, req.mime, &bytes)
        .await
    {
        Ok(media) => (StatusCode::CREATED, Json(media)).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn get_media(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let Some(meta) = state.storage.db.get_media(&id).await.ok().flatten() else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let Some(bytes) = state.storage.read_media_bytes(&id).await else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, meta.mime),
            (header::CACHE_CONTROL, "private, max-age=86400".to_string()),
        ],
        Bytes::from(bytes),
    )
        .into_response()
}

// ------------------------------------------------------------------ streaming SSE

#[derive(Deserialize)]
pub struct SendChatReq {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub media_ids: Vec<String>,
    pub mode: Option<String>,
    #[serde(default)]
    pub target_agent_ids: Vec<String>,
}

pub async fn send_message_sse(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(chat_id): Path<String>,
    Json(req): Json<SendChatReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let Some(chat) = state.storage.db.get_chat(&chat_id).await.ok().flatten() else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Чат не знайдено" }))).into_response();
    };

    let clean_text = req.text.trim().to_string();
    if clean_text.is_empty() && req.media_ids.is_empty() {
        return bad_req("Повідомлення порожнє");
    }

    let mut attachments: Vec<MediaRef> = Vec::new();
    for mid in &req.media_ids {
        if let Ok(Some(m)) = state.storage.db.get_media(mid).await {
            attachments.push(m);
        }
    }
    if !req.media_ids.is_empty() {
        let _ = state
            .storage
            .db
            .attach_media_to_chat(req.media_ids.clone(), &chat_id)
            .await;
    }

    // Auto-title direct chat if it still only has the agent's default name and 0 messages
    if chat.kind == "direct" && chat.message_count == 0 && !clean_text.is_empty() {
        let _ = state.storage.db.touch_chat(&chat_id).await;
    }

    let mut user_msg = Message::new(&chat_id, "user", None, clean_text.clone());
    user_msg.attachments = attachments;
    let saved_user = match state.storage.db.insert_message(user_msg).await {
        Ok(m) => m,
        Err(e) => return db_err(e),
    };

    state.hub.emit(ServerEvent::UserMessage {
        chat_id: chat_id.clone(),
        message: saved_user.clone(),
    });

    let all_agents = state.storage.db.list_agents().await.unwrap_or_default();
    let responders =
        Orchestrator::select_responders(&chat, &all_agents, &clean_text, &req.target_agent_ids);

    stream_batch_response(state, chat_id, Some(saved_user), responders, req.mode)
}

#[derive(Deserialize, Default)]
pub struct RegenerateReq {
    pub mode: Option<String>,
    #[serde(default)]
    pub target_agent_ids: Vec<String>,
}

pub async fn regenerate_sse(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(chat_id): Path<String>,
    body: Option<Json<RegenerateReq>>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let req = body.map(|b| b.0).unwrap_or_default();
    let Some(chat) = state.storage.db.get_chat(&chat_id).await.ok().flatten() else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Чат не знайдено" }))).into_response();
    };

    state.hub.cancel_chat(&chat_id, None);

    // Find the latest user message and remove agent responses after it
    let msgs = state.storage.db.list_messages(&chat_id, 200).await.unwrap_or_default();
    let Some(last_user) = msgs.iter().rev().find(|m| m.role == "user").cloned() else {
        return bad_req("У чаті немає повідомлень користувача для повторної генерації");
    };
    let _ = state
        .storage
        .db
        .truncate_messages(&chat_id, last_user.seq, false)
        .await;

    let all_agents = state.storage.db.list_agents().await.unwrap_or_default();
    let responders = Orchestrator::select_responders(
        &chat,
        &all_agents,
        &last_user.text,
        &req.target_agent_ids,
    );

    stream_batch_response(state, chat_id, None, responders, req.mode)
}

/// Spawns the multi-agent batch AND watches `tx.closed().await` so disconnecting the SSE stream
/// (pressing Stop or closing the browser tab) immediately cancels every Gemini HTTP stream!
fn stream_batch_response(
    state: AppState,
    chat_id: String,
    initial_user_msg: Option<Message>,
    responders: Vec<crate::models::Agent>,
    mode: Option<String>,
) -> Response {
    let (tx, mut rx) = mpsc::channel::<ServerEvent>(128);
    let mut bus_rx = state.hub.subscribe();
    let batch_cancel = CancellationToken::new();

    // Forward matching chat events into this request's SSE channel AND abort on client disconnect
    let cancel_on_drop = batch_cancel.clone();
    let cid_filter = chat_id.clone();
    tokio::spawn(async move {
        if let Some(um) = initial_user_msg {
            let _ = tx
                .send(ServerEvent::UserMessage {
                    chat_id: cid_filter.clone(),
                    message: um,
                })
                .await;
        }

        loop {
            tokio::select! {
                biased;
                // TRUE ABORT: fires the instant the HTTP client disconnects / aborts fetch!
                _ = tx.closed() => {
                    cancel_on_drop.cancel();
                    break;
                }
                ev = bus_rx.recv() => {
                    match ev {
                        Ok(event) => {
                            if event_chat_id(&event) == Some(cid_filter.as_str()) {
                                let is_end = matches!(event, ServerEvent::BatchComplete { .. });
                                if tx.send(event).await.is_err() {
                                    cancel_on_drop.cancel();
                                    break;
                                }
                                if is_end {
                                    break;
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let orch = state.orch.clone();
    tokio::spawn(async move {
        orch.execute_chat_batch(&chat_id, responders, mode, batch_cancel)
            .await;
    });

    let sse = async_stream::stream! {
        while let Some(ev) = rx.recv().await {
            if let Ok(json_str) = serde_json::to_string(&ev) {
                yield Ok::<Event, Infallible>(Event::default().data(json_str));
            }
        }
    };

    Sse::new(sse)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))
        .into_response()
}

/// Global live SSE stream for background scheduler notifications and multi-tab sync.
pub async fn events_sse(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let mut rx = state.hub.subscribe();
    let sse = async_stream::stream! {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Ok(s) = serde_json::to_string(&ev) {
                        yield Ok::<Event, Infallible>(Event::default().data(s));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Sse::new(sse)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("ping"))
        .into_response()
}

fn event_chat_id(ev: &ServerEvent) -> Option<&str> {
    match ev {
        ServerEvent::UserMessage { chat_id, .. }
        | ServerEvent::RunStart { chat_id, .. }
        | ServerEvent::Thought { chat_id, .. }
        | ServerEvent::Delta { chat_id, .. }
        | ServerEvent::ToolStart { chat_id, .. }
        | ServerEvent::ToolDone { chat_id, .. }
        | ServerEvent::RunDone { chat_id, .. }
        | ServerEvent::RunError { chat_id, .. }
        | ServerEvent::TaskNotification { chat_id, .. }
        | ServerEvent::BatchComplete { chat_id, .. } => Some(chat_id),
    }
}

// ------------------------------------------------------------------ tasks, memory, sandbox, metrics

pub async fn list_tasks(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.list_tasks().await {
        Ok(t) => Json(t).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn create_task(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(input): Json<TaskInput>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    if input.title.trim().is_empty() || input.prompt.trim().is_empty() {
        return bad_req("Заповни назву та інструкцію автозадачі");
    }
    let next_run = if input.enabled {
        match compute_next_run(&input.kind, &input.expr, now(), state.config.timezone) {
            Ok(Some(dt)) => Some(dt),
            Ok(None) => return bad_req("Час разової задачі вже минув"),
            Err(e) => return bad_req(e),
        }
    } else {
        None
    };
    match state.storage.db.insert_task(input, next_run).await {
        Ok(task) => {
            state.orch.scheduler_notify.notify_one();
            (StatusCode::CREATED, Json(task)).into_response()
        }
        Err(e) => db_err(e),
    }
}

pub async fn update_task(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<TaskInput>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let next_run = if input.enabled {
        match compute_next_run(&input.kind, &input.expr, now(), state.config.timezone) {
            Ok(dt) => dt,
            Err(e) => return bad_req(e),
        }
    } else {
        None
    };
    match state.storage.db.update_task(&id, input, next_run).await {
        Ok(Some(t)) => {
            state.orch.scheduler_notify.notify_one();
            Json(t).into_response()
        }
        Ok(None) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Задачу не знайдено" }))).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn delete_task(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.delete_task(&id).await {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Задачу не знайдено" }))).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn run_task_now(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let Some(task) = state.storage.db.get_task(&id).await.ok().flatten() else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "Задачу не знайдено" }))).into_response();
    };
    let orch = state.orch.clone();
    tokio::spawn(async move {
        execute_single_task(&orch, task, CancellationToken::new()).await;
    });
    Json(json!({ "started": true })).into_response()
}

pub async fn list_memory(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.list_memory().await {
        Ok(m) => Json(m).into_response(),
        Err(e) => db_err(e),
    }
}

#[derive(Deserialize)]
pub struct MemoryReq {
    pub fact: String,
}

pub async fn create_memory(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<MemoryReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let fact = req.fact.trim().to_string();
    if fact.is_empty() {
        return bad_req("Факт не може бути порожнім");
    }
    match state.storage.db.insert_memory(fact, "user".into()).await {
        Ok(m) => (StatusCode::CREATED, Json(m)).into_response(),
        Err(e) => db_err(e),
    }
}

pub async fn delete_memory(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.delete_memory(&id).await {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({ "error": "Запис не знайдено" }))).into_response(),
        Err(e) => db_err(e),
    }
}

#[derive(Deserialize, Default)]
pub struct SandboxPathQuery {
    #[serde(default)]
    pub path: String,
}

pub async fn sandbox_list(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Query(q): Query<SandboxPathQuery>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let ws = state.config.workspaces_dir().join("shared");
    let _ = std::fs::create_dir_all(&ws);
    match sandbox::fs_list(&ws, &q.path).await {
        Ok(entries) => Json(json!({ "entries": entries, "snippet": snippet(&q.path, 60) })).into_response(),
        Err(e) => bad_req(e),
    }
}

pub async fn sandbox_read(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Query(q): Query<SandboxPathQuery>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let ws = state.config.workspaces_dir().join("shared");
    let _ = std::fs::create_dir_all(&ws);
    match sandbox::fs_read(&ws, &q.path).await {
        Ok(content) => Json(json!({ "path": q.path, "content": content })).into_response(),
        Err(e) => bad_req(e),
    }
}

#[derive(Deserialize)]
pub struct SandboxWriteReq {
    pub path: String,
    pub content: String,
}

pub async fn sandbox_write(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<SandboxWriteReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    let ws = state.config.workspaces_dir().join("shared");
    let _ = std::fs::create_dir_all(&ws);
    match sandbox::fs_write(&ws, &req.path, &req.content).await {
        Ok(bytes) => Json(json!({ "ok": true, "bytes": bytes })).into_response(),
        Err(e) => bad_req(e),
    }
}

pub async fn get_metrics(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.metrics(start_of_today_utc()).await {
        Ok(m) => Json(m).into_response(),
        Err(e) => db_err(e),
    }
}

#[derive(Deserialize)]
pub struct PutSettingReq {
    pub key: String,
    pub value: Value,
}

pub async fn put_setting(
    State(state): State<AppState>,
    ci: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<PutSettingReq>,
) -> Response {
    if let Err(r) = state.guard(&headers, maybe_addr(ci)).await {
        return r;
    }
    match state.storage.db.set_setting(&req.key, &req.value).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => db_err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tokio::sync::Notify;
    use tower::ServiceExt;

    async fn test_app(pin: Option<&str>) -> (Router, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gemeni_rt_{}", uuid::Uuid::new_v4()));
        let mut cfg = Config::from_env();
        cfg.data_dir = dir.clone();
        cfg.access_pin = pin.map(String::from);
        crate::config::prepare_data_dir(&cfg).unwrap();
        let cfg = Arc::new(cfg);
        let storage = Storage::open(&cfg).await.unwrap();
        let hub = EventHub::new();
        let orch = Orchestrator {
            config: cfg.clone(),
            storage: storage.clone(),
            http: crate::gemini::build_http_client(),
            hub: hub.clone(),
            scheduler_notify: Arc::new(Notify::new()),
        };
        let state = AppState::new(cfg, storage, orch, hub);
        (build_router(state), dir)
    }

    #[tokio::test]
    async fn health_and_security_headers_present() {
        let (app, dir) = test_app(None).await;
        let resp = app
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get("x-frame-options").unwrap(),
            "DENY"
        );
        assert_eq!(
            resp.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        assert!(resp.headers().get("content-security-policy").is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn pin_auth_and_bruteforce_rate_limit() {
        let (app, dir) = test_app(Some("918273")).await;

        // Unauthenticated API call returns 401
        let r = app
            .clone()
            .oneshot(Request::builder().uri("/api/agents").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

        // 5 wrong PIN attempts -> 401, 6th -> 429 rate-limited
        for _ in 0..5 {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/auth/login")
                        .header("content-type", "application/json")
                        .header("x-forwarded-for", "203.0.113.10")
                        .body(Body::from(r#"{"pin":"000000"}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        }
        let r6 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.10")
                    .body(Body::from(r#"{"pin":"918273"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r6.status(), StatusCode::TOO_MANY_REQUESTS);

        // Another IP with right PIN logs in cleanly
        let ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.99")
                    .body(Body::from(r#"{"pin":"918273"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let bytes = ok.into_body().collect().await.unwrap().to_bytes();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let tok = v["token"].as_str().unwrap();

        let authed = app
            .oneshot(
                Request::builder()
                    .uri("/api/agents")
                    .header("x-session-token", tok)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authed.status(), StatusCode::OK);
        let _ = std::fs::remove_dir_all(dir);
    }
}
