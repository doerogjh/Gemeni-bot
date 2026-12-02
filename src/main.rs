mod agent_runner;
mod config;
mod cron;
mod db;
mod events;
mod gemini;
mod models;
mod routes;
mod sandbox;
mod security;
mod storage;
mod tasks;
mod tools;
mod web;

use agent_runner::Orchestrator;
use axum::extract::DefaultBodyLimit;
use config::{prepare_data_dir, Config, StorageMode};
use events::EventHub;
use routes::{build_router, AppState};
use std::{net::SocketAddr, sync::Arc};
use storage::Storage;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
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

    let cfg = Config::from_env();
    if let Err(e) = prepare_data_dir(&cfg) {
        error!("Критична помилка DATA_DIR: {}", e);
        std::process::exit(1);
    }

    if cfg.storage_mode == StorageMode::Ephemeral {
        warn!(
            "УВАГА: Сервер запущено на Railway без підключеного Volume до {:?}. Підключи Volume у налаштуваннях сервісу!",
            cfg.data_dir
        );
    }

    let cfg = Arc::new(cfg);
    let storage = match Storage::open(&cfg).await {
        Ok(s) => s,
        Err(e) => {
            error!("Не вдалося ініціалізувати SQLite базу: {}", e);
            std::process::exit(1);
        }
    };

    let hub = EventHub::new();
    let scheduler_notify = Arc::new(Notify::new());
    let orch = Orchestrator {
        config: cfg.clone(),
        storage: storage.clone(),
        http: gemini::build_http_client(),
        hub: hub.clone(),
        scheduler_notify,
    };

    let shutdown_token = CancellationToken::new();
    tasks::spawn_scheduler(orch.clone(), shutdown_token.clone());

    let state = AppState::new(cfg.clone(), storage, orch, hub);
    let app = build_router(state).layer(DefaultBodyLimit::max(24 * 1024 * 1024));

    let addr = SocketAddr::from(([0, 0, 0, 0], cfg.port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("не вдалося відкрити TCP-порт");

    info!(
        "Gemeni-bot v{} (build {}) запущено на http://{} | модель={} | сховище={:?}",
        env!("CARGO_PKG_VERSION"),
        web::build_id(),
        addr,
        cfg.model_fast,
        cfg.storage_mode
    );

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(shutdown_token))
    .await
    .expect("помилка HTTP-сервера");
}

async fn shutdown_signal(token: CancellationToken) {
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
    info!("Отримано сигнал завершення — зупиняю планувальник і сервер...");
    token.cancel();
}
