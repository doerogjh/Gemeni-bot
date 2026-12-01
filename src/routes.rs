use crate::{
    config::Config,
    gemini::{build_gemini_contents, stream_generate},
    models::{AgentSettings, Attachment, Message, ResolvedMode, StreamEvent},
    skills::SkillRegistry,
    storage::Storage,
};
use async_stream::stream;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tracing::{error, info};
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub storage: Arc<Storage>,
    pub skills: Arc<SkillRegistry>,
    pub http: reqwest::Client,
    pub started_at: chrono::DateTime<Utc>,
}

impl AppState {
    fn check_auth(&self, headers: &HeaderMap) -> Result<(), Response> {
        let Some(expected) = &self.config.access_pin else {
            return Ok(());
        };
        let provided = headers
            .get("x-access-token")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim())
            .unwrap_or("");
        if provided == expected {
            Ok(())
        } else {
            Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Потрібен PIN-код доступу", "auth_required": true })),
            )
                .into_response())
        }
    }
}

pub async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let (data_dir, persistent) = state.storage.storage_info();
    let uptime_secs = (Utc::now() - state.started_at).num_seconds().max(0);
    Json(json!({
        "status": "ok",
        "service": "gemeni-bot",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_seconds": uptime_secs,
        "api_key_configured": state.config.has_api_key(),
        "default_model": state.config.default_model,
        "storage_dir": data_dir,
        "storage_persistent": persistent
    }))
}

pub async fn bootstrap(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let auth_required = state.config.access_pin.is_some();
    let authenticated = state.check_auth(&headers).is_ok();

    if !authenticated {
        return Json(json!({
            "auth_required": true,
            "authenticated": false,
            "version": env!("CARGO_PKG_VERSION")
        }))
        .into_response();
    }

    let settings = state.storage.get_settings().await;
    let sessions = state.storage.list_sessions().await;
    let skills = state.skills.list_info(settings.skills_enabled);
    let (_, persistent) = state.storage.storage_info();

    Json(json!({
        "auth_required": auth_required,
        "authenticated": true,
        "version": env!("CARGO_PKG_VERSION"),
        "api_key_configured": state.config.has_api_key(),
        "storage_persistent": persistent,
        "default_model": state.config.default_model,
        "modes": [
            { "id": "flash", "label": "Flash", "desc": "Швидкий і розумний", "model": state.config.default_model },
            { "id": "think", "label": "Think", "desc": "Глибокі міркування", "model": "gemini-3-flash-preview" },
            { "id": "pro", "label": "Pro", "desc": "Складний код та аналіз", "model": "gemini-pro-latest" },
            { "id": "lite", "label": "Lite", "desc": "Надшвидкий і легкий", "model": "gemini-flash-lite-latest" }
        ],
        "settings": settings,
        "sessions": sessions,
        "skills": skills
    }))
    .into_response()
}

pub async fn list_sessions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    Json(state.storage.list_sessions().await).into_response()
}

#[derive(Deserialize)]
pub struct CreateSessionReq {
    pub title: Option<String>,
}

pub async fn create_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateSessionReq>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    let session = state.storage.create_session(payload.title).await;
    (StatusCode::CREATED, Json(session)).into_response()
}

pub async fn get_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    match state.storage.get_session(&id).await {
        Some(s) => Json(s).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Діалог не знайдено" })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub struct RenameSessionReq {
    pub title: String,
}

pub async fn rename_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(payload): Json<RenameSessionReq>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    match state.storage.rename_session(&id, payload.title).await {
        Some(s) => Json(s).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Діалог не знайдено або порожня назва" })),
        )
            .into_response(),
    }
}

pub async fn delete_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    if state.storage.delete_session(&id).await {
        Json(json!({ "ok": true })).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Діалог не знайдено" })),
        )
            .into_response()
    }
}

pub async fn clear_all_sessions(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    state.storage.clear_all_sessions().await;
    Json(json!({ "ok": true })).into_response()
}

pub async fn get_settings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    Json(state.storage.get_settings().await).into_response()
}

pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<AgentSettings>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    let updated = state.storage.update_settings(payload).await;
    Json(updated).into_response()
}

pub async fn list_skills(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }
    let settings = state.storage.get_settings().await;
    Json(state.skills.list_info(settings.skills_enabled)).into_response()
}

#[derive(Deserialize)]
pub struct StreamChatReq {
    pub session_id: Option<String>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub mode: Option<String>,
    pub skills_enabled: Option<bool>,
    #[serde(default)]
    pub regenerate: bool,
}

pub async fn chat_stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<StreamChatReq>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }

    let message_text = payload.message.trim().to_string();
    if !payload.regenerate && message_text.is_empty() && payload.attachments.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Порожнє повідомлення" })),
        )
            .into_response();
    }

    let hint = if !message_text.is_empty() {
        message_text.as_str()
    } else if let Some(first) = payload.attachments.first() {
        first.name.as_str()
    } else {
        "Новий діалог"
    };

    let mut session = state
        .storage
        .ensure_session(payload.session_id.as_deref(), hint)
        .await;

    if payload.regenerate {
        if let Some(updated) = state.storage.pop_last_model_message(&session.id).await {
            session = updated;
        }
        if session.messages.is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "Немає повідомлення для повторної генерації" })),
            )
                .into_response();
        }
    } else {
        let user_msg = Message {
            id: Uuid::new_v4().to_string(),
            role: "user".to_string(),
            text: message_text,
            thoughts: None,
            attachments: payload.attachments,
            skills: Vec::new(),
            model: None,
            duration_ms: None,
            created_at: Utc::now(),
        };
        if let Some(updated) = state.storage.append_message(&session.id, user_msg).await {
            session = updated;
        }
    }

    let settings = state.storage.get_settings().await;
    let skills_enabled = payload.skills_enabled.unwrap_or(settings.skills_enabled);
    let resolved_mode = ResolvedMode::resolve(
        payload.mode.as_deref(),
        &settings,
        &state.config.default_model,
    );

    let contents = build_gemini_contents(&session.messages, state.config.max_history_messages);
    let session_id = session.id.clone();
    let session_title = session.title.clone();

    let (tx, mut rx) = mpsc::channel::<StreamEvent>(64);
    let state_bg = state.clone();

    tokio::spawn(async move {
        let _ = tx
            .send(StreamEvent::Session {
                session_id: session_id.clone(),
                title: session_title,
            })
            .await;

        info!(
            "Старт генерації: session={}, mode={} ({}), skills={}",
            session_id, resolved_mode.id, resolved_mode.model, skills_enabled
        );

        match stream_generate(
            &state_bg.http,
            &state_bg.config.gemini_api_key,
            &resolved_mode,
            &settings,
            &state_bg.skills,
            skills_enabled,
            contents,
            &tx,
        )
        .await
        {
            Ok(res) => {
                let model_msg_id = Uuid::new_v4().to_string();
                let model_msg = Message {
                    id: model_msg_id.clone(),
                    role: "model".to_string(),
                    text: res.text,
                    thoughts: res.thoughts,
                    attachments: Vec::new(),
                    skills: res.skills,
                    model: Some(res.model.clone()),
                    duration_ms: Some(res.duration_ms),
                    created_at: Utc::now(),
                };
                state_bg
                    .storage
                    .append_message(&session_id, model_msg)
                    .await;

                let _ = tx
                    .send(StreamEvent::Done {
                        session_id,
                        message_id: model_msg_id,
                        model: res.model,
                        duration_ms: res.duration_ms,
                    })
                    .await;
            }
            Err(err_msg) => {
                error!("Помилка генерації: {}", err_msg);
                let _ = tx.send(StreamEvent::Error { message: err_msg }).await;
            }
        }
    });

    let sse_stream = stream! {
        while let Some(ev) = rx.recv().await {
            if let Ok(data) = serde_json::to_string(&ev) {
                yield Ok::<Event, Infallible>(Event::default().data(data));
            }
        }
    };

    Sse::new(sse_stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(12)).text("ping"))
        .into_response()
}

/// Legacy compatibility endpoint POST /chat
#[derive(Deserialize)]
pub struct LegacyChatReq {
    pub message: String,
}

#[derive(Serialize)]
pub struct LegacyChatResp {
    pub reply: String,
}

pub async fn legacy_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LegacyChatReq>,
) -> Response {
    if let Err(resp) = state.check_auth(&headers) {
        return resp;
    }

    let settings = state.storage.get_settings().await;
    let mode = ResolvedMode::resolve(None, &settings, &state.config.default_model);
    let session = state.storage.ensure_session(None, &payload.message).await;

    let user_msg = Message {
        id: Uuid::new_v4().to_string(),
        role: "user".to_string(),
        text: payload.message,
        thoughts: None,
        attachments: Vec::new(),
        skills: Vec::new(),
        model: None,
        duration_ms: None,
        created_at: Utc::now(),
    };
    let updated = state
        .storage
        .append_message(&session.id, user_msg)
        .await
        .unwrap_or(session);
    let contents = build_gemini_contents(&updated.messages, state.config.max_history_messages);
    let (tx, _rx) = mpsc::channel(64);

    let reply = match stream_generate(
        &state.http,
        &state.config.gemini_api_key,
        &mode,
        &settings,
        &state.skills,
        settings.skills_enabled,
        contents,
        &tx,
    )
    .await
    {
        Ok(r) => {
            let model_msg = Message {
                id: Uuid::new_v4().to_string(),
                role: "model".to_string(),
                text: r.text.clone(),
                thoughts: r.thoughts,
                attachments: Vec::new(),
                skills: r.skills,
                model: Some(r.model),
                duration_ms: Some(r.duration_ms),
                created_at: Utc::now(),
            };
            state.storage.append_message(&updated.id, model_msg).await;
            r.text
        }
        Err(e) => e,
    };

    Json(LegacyChatResp { reply }).into_response()
}
