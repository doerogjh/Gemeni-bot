use axum::{routing::{get, post}, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::env;

#[derive(Deserialize)]
struct ChatRequest {
    message: String,
}

#[derive(Serialize)]
struct ChatResponse {
    reply: String,
}

async fn health() -> &'static str {
    "Gemini Rust Agent is alive!"
}

async fn chat(Json(payload): Json<ChatRequest>) -> Json<ChatResponse> {
    let api_key = env::var("GEMINI_API_KEY").unwrap_or_default();
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent?key={}",
        api_key
    );

    let client = reqwest::Client::new();
    let body = json!({
        "contents": [{ "parts": [{ "text": payload.message }] }]
    });

    let reply = match client.post(&url).json(&body).send().await {
        Ok(res) => match res.json::<serde_json::Value>().await {
            Ok(json) => json["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .unwrap_or("Пустой ответ от Gemini")
                .to_string(),
            Err(e) => format!("Ошибка парсинга ответа: {}", e),
        },
        Err(e) => format!("Ошибка запроса к Gemini: {}", e),
    };

    Json(ChatResponse { reply })
}

#[tokio::main]
async fn main() {
    let port = env::var("PORT").unwrap_or_else(|_| "8080".to_string());
    let addr = format!("0.0.0.0:{}", port);

    let app = Router::new()
        .route("/", get(health))
        .route("/chat", post(chat));

    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    println!("Listening on {}", addr);
    axum::serve(listener, app).await.unwrap();
}
