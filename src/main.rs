mod config;
mod gemini;
mod models;
mod routes;
mod skills;
mod storage;
mod web;

use axum::{
    extract::DefaultBodyLimit,
    routing::{get, post},
    Router,
};
use chrono::Utc;
use config::Config;
use routes::AppState;
use skills::SkillRegistry;
use std::sync::Arc;
use storage::Storage;
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "gemeni_bot=info,tower_http=warn".into()),
        )
        .with(tracing_subscriber::fmt::layer().compact())
        .init();

    let config = Arc::new(Config::from_env());
    let storage = Arc::new(Storage::init(
        config.data_dir.clone(),
        config.default_system_prompt.clone(),
    ));
    let skills = Arc::new(SkillRegistry::with_defaults());
    let http = gemini::build_http_client();

    let state = AppState {
        config: config.clone(),
        storage,
        skills,
        http,
        started_at: Utc::now(),
    };

    let app = Router::new()
        // Built-in PWA static assets
        .route("/", get(web::index))
        .route("/styles.css", get(web::styles))
        .route("/app.js", get(web::app_js))
        .route("/manifest.json", get(web::manifest))
        .route("/sw.js", get(web::service_worker))
        .route("/icon.svg", get(web::icon))
        // Health & API v1
        .route("/health", get(routes::health))
        .route("/api/bootstrap", get(routes::bootstrap))
        .route("/api/sessions", get(routes::list_sessions).post(routes::create_session))
        .route("/api/sessions/clear", post(routes::clear_all_sessions))
        .route(
            "/api/sessions/:id",
            get(routes::get_session)
                .patch(routes::rename_session)
                .delete(routes::delete_session),
        )
        .route(
            "/api/settings",
            get(routes::get_settings).put(routes::update_settings),
        )
        .route("/api/skills", get(routes::list_skills))
        .route("/api/chat/stream", post(routes::chat_stream))
        // Legacy compatibility
        .route("/chat", post(routes::legacy_chat))
        .route("/clear", post(routes::clear_all_sessions))
        .layer(DefaultBodyLimit::max(24 * 1024 * 1024)) // up to 24MB for multimodal image/file uploads
        .with_state(state);

    let addr = format!("0.0.0.0:{}", config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("Failed to bind TCP listener");

    info!(
        "Gemeni-bot v{} запущено на http://{} (model={}, api_key={})",
        env!("CARGO_PKG_VERSION"),
        addr,
        config.default_model,
        if config.has_api_key() { "OK" } else { "MISSING" }
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("Server error");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("Отримано сигнал зупинки — коректно завершую роботу...");
}
