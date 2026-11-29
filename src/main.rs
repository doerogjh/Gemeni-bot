use axum::{
    extract::State,
    response::Html,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{env, sync::Arc};
use tokio::sync::Mutex;

type History = Arc<Mutex<Vec<Value>>>;

#[derive(Deserialize)]
struct ChatRequest {
    message: String,
}

#[derive(Serialize)]
struct ChatResponse {
    reply: String,
}

async fn index() -> Html<&'static str> {
    Html(HTML_UI)
}

async fn clear_history(State(history): State<History>) -> &'static str {
    let mut hist = history.lock().await;
    hist.clear();
    "ok"
}

async fn chat(
    State(history): State<History>,
    Json(payload): Json<ChatRequest>,
) -> Json<ChatResponse> {
    let api_key = env::var("GEMINI_API_KEY").unwrap_or_default();
    if api_key.is_empty() {
        return Json(ChatResponse {
            reply: "Ошибка: не задана переменная GEMINI_API_KEY в Railway.".to_string(),
        });
    }

    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent?key={}",
        api_key
    );

    let mut contents = {
        let mut hist = history.lock().await;
        hist.push(json!({
            "role": "user",
            "parts": [{ "text": payload.message }]
        }));
        hist.clone()
    };

    // Ограничиваем историю последними 30 сообщениями, чтобы не перегружать контекст
    if contents.len() > 30 {
        contents = contents.split_off(contents.len() - 30);
    }

    let client = reqwest::Client::new();
    let body = json!({
        "system_instruction": {
            "parts": [{ "text": "Ты — персональный ИИ-агент Gemeni-bot. Отвечай чётко, по делу и на языке пользователя." }]
        },
        "contents": contents
    });

    let reply = match client.post(&url).json(&body).send().await {
        Ok(res) => match res.json::<Value>().await {
            Ok(json) => {
                if let Some(text) = json["candidates"][0]["content"]["parts"][0]["text"].as_str() {
                    let mut hist = history.lock().await;
                    hist.push(json!({
                        "role": "model",
                        "parts": [{ "text": text }]
                    }));
                    text.to_string()
                } else {
                    format!("Ответ API без текста: {}", json)
                }
            }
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

    let history: History = Arc::new(Mutex::new(Vec::new()));

    let app = Router::new()
        .route("/", get(index))
        .route("/chat", post(chat))
        .route("/clear", post(clear_history))
        .with_state(history);

    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    println!("Listening on {}", addr);
    axum::serve(listener, app).await.unwrap();
}

const HTML_UI: &str = r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
<meta name="theme-color" content="#0f0f12">
<title>Gemeni-bot</title>
<style>
  * { box-sizing: border-box; margin: 0; padding: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
  body { background: #0f0f12; color: #e4e4e7; display: flex; flex-direction: column; height: 100dvh; }
  header { padding: 14px 16px; background: #18181b; border-bottom: 1px solid #27272a; display: flex; justify-content: space-between; align-items: center; }
  header h1 { font-size: 17px; font-weight: 600; color: #fff; }
  header button { background: #27272a; color: #a1a1aa; border: none; padding: 6px 12px; border-radius: 8px; font-size: 13px; cursor: pointer; }
  #chat { flex: 1; overflow-y: auto; padding: 16px; display: flex; flex-direction: column; gap: 12px; }
  .msg { max-width: 85%; padding: 10px 14px; border-radius: 14px; line-height: 1.45; font-size: 15px; white-space: pre-wrap; word-wrap: break-word; }
  .user { align-self: flex-end; background: #2563eb; color: #fff; border-bottom-right-radius: 4px; }
  .bot { align-self: flex-start; background: #1e1e24; color: #e4e4e7; border-bottom-left-radius: 4px; border: 1px solid #27272a; }
  #input-bar { padding: 10px 12px; background: #18181b; border-top: 1px solid #27272a; display: flex; gap: 8px; }
  #msg { flex: 1; background: #0f0f12; color: #fff; border: 1px solid #3f3f46; border-radius: 12px; padding: 10px 14px; font-size: 15px; outline: none; }
  #send { background: #2563eb; color: #fff; border: none; border-radius: 12px; padding: 0 18px; font-size: 15px; font-weight: 600; cursor: pointer; }
  #send:disabled { opacity: 0.5; }
</style>
</head>
<body>
  <header>
    <h1>Gemeni-bot</h1>
    <button onclick="clearChat()">Очистить</button>
  </header>
  <div id="chat">
    <div class="msg bot">Готов к работе. Пиши задачу.</div>
  </div>
  <div id="input-bar">
    <input id="msg" type="text" placeholder="Напиши сообщение..." autocomplete="off">
    <button id="send" onclick="sendMsg()">→</button>
  </div>
<script>
  const chat = document.getElementById('chat');
  const input = document.getElementById('msg');
  const btn = document.getElementById('send');

  function addMsg(text, cls) {
    const div = document.createElement('div');
    div.className = 'msg ' + cls;
    div.textContent = text;
    chat.appendChild(div);
    chat.scrollTop = chat.scrollHeight;
    return div;
  }

  async function sendMsg() {
    const text = input.value.trim();
    if (!text) return;
    addMsg(text, 'user');
    input.value = '';
    btn.disabled = true;
    const loading = addMsg('Думаю...', 'bot');
    try {
      const res = await fetch('/chat', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ message: text })
      });
      const data = await res.json();
      loading.textContent = data.reply;
    } catch (e) {
      loading.textContent = 'Ошибка соединения с сервером.';
    }
    btn.disabled = false;
    chat.scrollTop = chat.scrollHeight;
  }

  async function clearChat() {
    await fetch('/clear', { method: 'POST' });
    chat.innerHTML = '<div class="msg bot">Память очищена.</div>';
  }

  input.addEventListener('keydown', e => { if (e.key === 'Enter') sendMsg(); });
</script>
</body>
</html>"#;
