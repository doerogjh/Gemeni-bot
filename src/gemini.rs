use crate::{
    models::{AgentSettings, Message, ResolvedMode, SkillTrace, StreamEvent},
    skills::SkillRegistry,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{debug, warn};

const MAX_TOOL_ROUNDS: usize = 5;

pub struct GeminiResult {
    pub text: String,
    pub thoughts: Option<String>,
    pub skills: Vec<SkillTrace>,
    pub model: String,
    pub duration_ms: u64,
}

pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .expect("Failed to build HTTP client")
}

/// Converts stored session messages into normalized Gemini `contents` array.
/// Ensures strictly alternating user/model turns and caps history length.
pub fn build_gemini_contents(messages: &[Message], max_messages: usize) -> Vec<Value> {
    let start = messages.len().saturating_sub(max_messages);
    let slice = &messages[start..];

    let mut contents: Vec<Value> = Vec::with_capacity(slice.len());

    for msg in slice {
        let role = if msg.role == "model" { "model" } else { "user" };
        let mut parts: Vec<Value> = Vec::new();

        for att in &msg.attachments {
            if !att.data.is_empty() && !att.mime_type.is_empty() {
                parts.push(json!({
                    "inlineData": {
                        "mimeType": att.mime_type,
                        "data": att.data
                    }
                }));
            }
        }

        if !msg.text.trim().is_empty() {
            parts.push(json!({ "text": msg.text }));
        }

        if parts.is_empty() {
            continue;
        }

        // Gemini expects conversation to begin with a user turn
        if contents.is_empty() && role != "user" {
            continue;
        }

        // Merge consecutive messages with the same role so Gemini never rejects alternating roles
        if let Some(last) = contents.last_mut() {
            if last.get("role").and_then(|r| r.as_str()) == Some(role) {
                if let Some(arr) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                    arr.extend(parts);
                    continue;
                }
            }
        }

        contents.push(json!({
            "role": role,
            "parts": parts
        }));
    }

    contents
}

pub async fn stream_generate(
    http: &reqwest::Client,
    api_key: &str,
    mode: &ResolvedMode,
    settings: &AgentSettings,
    skills: &SkillRegistry,
    skills_enabled: bool,
    base_contents: Vec<Value>,
    tx: &mpsc::Sender<StreamEvent>,
) -> Result<GeminiResult, String> {
    if api_key.is_empty() {
        return Err(
            "Не задано змінну середовища GEMINI_API_KEY. Додай її в налаштуваннях Railway або .env."
                .to_string(),
        );
    }

    let started = Instant::now();
    let mut working_contents = base_contents;
    let mut final_text = String::new();
    let mut all_thoughts = String::new();
    let mut skill_traces: Vec<SkillTrace> = Vec::new();

    // Candidate models in priority order: primary + fallbacks (deduplicated)
    let mut candidate_models: Vec<String> = vec![mode.model.clone()];
    for fb in &mode.fallback_models {
        if !candidate_models.contains(fb) {
            candidate_models.push(fb.clone());
        }
    }
    let mut active_model = candidate_models[0].clone();

    for round in 0..MAX_TOOL_ROUNDS {
        let mut response_opt = None;
        let mut last_err = String::new();

        // Try current active model first, falling back seamlessly on 404/429/503
        let try_order: Vec<String> = if round == 0 {
            candidate_models.clone()
        } else {
            let mut v = vec![active_model.clone()];
            for m in &candidate_models {
                if !v.contains(m) {
                    v.push(m.clone());
                }
            }
            v
        };

        for model_name in &try_order {
            let mut body = json!({
                "system_instruction": {
                    "parts": [{ "text": settings.system_prompt }]
                },
                "contents": working_contents,
                "generationConfig": build_generation_config(model_name, mode, settings)
            });

            if skills_enabled {
                body["tools"] = skills.gemini_tools_json();
            }

            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:streamGenerateContent?alt=sse",
                model_name
            );

            let resp = match http
                .post(&url)
                .header("x-goog-api-key", api_key)
                .header("content-type", "application/json")
                .json(&body)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Помилка з'єднання з Gemini API: {}", e);
                    continue;
                }
            };

            let status = resp.status();
            if status.is_success() {
                active_model = model_name.clone();
                response_opt = Some(resp);
                break;
            }

            let code = status.as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            last_err = format_api_error(code, &err_body, model_name);

            // Auto-fallback on unavailable / overloaded / quota-limited model
            if matches!(code, 404 | 429 | 500 | 502 | 503 | 504) {
                warn!("Модель {} повернула HTTP {} — пробую резервну модель", model_name, code);
                continue;
            } else {
                return Err(last_err);
            }
        }

        let response = match response_opt {
            Some(r) => r,
            None => return Err(last_err),
        };

        let mut byte_stream = response.bytes_stream();
        let mut line_buf: Vec<u8> = Vec::new();
        let mut pending_calls: Vec<(String, Value)> = Vec::new();
        let mut raw_model_parts_for_calls: Vec<Value> = Vec::new();

        while let Some(chunk_res) = byte_stream.next().await {
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(e) => return Err(format!("Обрив потоку від Gemini: {}", e)),
            };
            line_buf.extend_from_slice(&chunk);

            while let Some(nl_pos) = line_buf.iter().position(|&b| b == b'\n') {
                let raw_line: Vec<u8> = line_buf.drain(..=nl_pos).collect();
                let line = String::from_utf8_lossy(&raw_line);
                let trimmed = line.trim();
                if trimmed.is_empty() || !trimmed.starts_with("data:") {
                    continue;
                }
                let data_str = trimmed.trim_start_matches("data:").trim();
                if data_str == "[DONE]" {
                    continue;
                }

                let parsed: Value = match serde_json::from_str(data_str) {
                    Ok(v) => v,
                    Err(e) => {
                        debug!("Не вдалося розпарсити SSE-чанк: {}", e);
                        continue;
                    }
                };

                if let Some(err_msg) = parsed
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                {
                    return Err(format!("Gemini API помилка: {}", err_msg));
                }

                let Some(parts) = parsed
                    .get("candidates")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.as_array())
                else {
                    continue;
                };

                for part in parts {
                    if let Some(fc) = part.get("functionCall") {
                        let name = fc
                            .get("name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("")
                            .to_string();
                        let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                        if !name.is_empty() {
                            pending_calls.push((name, args));
                            raw_model_parts_for_calls.push(part.clone());
                        }
                        continue;
                    }

                    let is_thought = part
                        .get("thought")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false);

                    if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                        if text.is_empty() {
                            continue;
                        }
                        if is_thought {
                            all_thoughts.push_str(text);
                            let _ = tx
                                .send(StreamEvent::Thought {
                                    text: text.to_string(),
                                })
                                .await;
                        } else {
                            final_text.push_str(text);
                            let _ = tx
                                .send(StreamEvent::Delta {
                                    text: text.to_string(),
                                })
                                .await;
                        }
                    }
                }
            }
        }

        // If Gemini requested tool/skill calls, execute them and loop for next round
        if !pending_calls.is_empty() && skills_enabled {
            working_contents.push(json!({
                "role": "model",
                "parts": raw_model_parts_for_calls
            }));

            let mut response_parts: Vec<Value> = Vec::new();
            for (name, args) in pending_calls {
                let _ = tx
                    .send(StreamEvent::SkillStart {
                        name: name.clone(),
                        args: args.clone(),
                    })
                    .await;

                let output = skills.execute(&name, args.clone(), http).await;

                let _ = tx
                    .send(StreamEvent::SkillResult {
                        name: name.clone(),
                        summary: output.summary.clone(),
                        ok: output.ok,
                    })
                    .await;

                skill_traces.push(SkillTrace {
                    name: name.clone(),
                    args,
                    summary: output.summary,
                    ok: output.ok,
                });

                response_parts.push(json!({
                    "functionResponse": {
                        "name": name,
                        "response": {
                            "output": output.payload
                        }
                    }
                }));
            }

            working_contents.push(json!({
                "role": "user",
                "parts": response_parts
            }));

            debug!("Виконано раунд скілів #{}, запитую фінальну відповідь", round + 1);
            continue;
        }

        break;
    }

    if final_text.trim().is_empty() && skill_traces.is_empty() {
        warn!("Gemini повернув порожню відповідь для моделі {}", active_model);
        return Err("Модель повернула порожню відповідь. Спробуй переформулювати запит або змінити режим.".to_string());
    }

    Ok(GeminiResult {
        text: final_text,
        thoughts: if all_thoughts.trim().is_empty() {
            None
        } else {
            Some(all_thoughts)
        },
        skills: skill_traces,
        model: active_model,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

fn build_generation_config(model_name: &str, mode: &ResolvedMode, settings: &AgentSettings) -> Value {
    let mut cfg = json!({
        "temperature": settings.temperature
    });

    let lower = model_name.to_lowercase();
    if lower.contains("lite") {
        return cfg;
    }

    if let Some(level) = &mode.thinking_level {
        if lower.starts_with("gemini-2.5") {
            let budget = match level.as_str() {
                "HIGH" => 8192,
                "MEDIUM" => 4096,
                _ => 0,
            };
            if !(lower.contains("pro") && budget == 0) {
                cfg["thinkingConfig"] = json!({
                    "thinkingBudget": budget,
                    "includeThoughts": mode.include_thoughts
                });
            }
        } else if lower.starts_with("gemini-3")
            || lower.starts_with("gemini-4")
            || lower.ends_with("-latest")
        {
            cfg["thinkingConfig"] = json!({
                "thinkingLevel": level,
                "includeThoughts": mode.include_thoughts
            });
        }
    }

    cfg
}

fn format_api_error(status: u16, raw: &str, model: &str) -> String {
    let extracted = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| raw.chars().take(240).collect());

    match status {
        400 => format!("Помилка запиту до моделі {} (400): {}", model, extracted),
        401 | 403 => format!(
            "Помилка доступу до Gemini API ({}). Перевір GEMINI_API_KEY: {}",
            status, extracted
        ),
        404 => format!(
            "Модель '{}' не знайдена (404). Спробуй режим Flash або перевір назву моделі.",
            model
        ),
        429 => format!(
            "Перевищено ліміт запитів Gemini API (429). Зачекай кілька секунд або перемкнись на Flash/Lite. Деталі: {}",
            extracted
        ),
        500..=599 => format!(
            "Тимчасовий збій на стороні серверів Google Gemini ({}). Спробуй ще раз.",
            status
        ),
        _ => format!("Gemini API повернув HTTP {}: {}", status, extracted),
    }
}
