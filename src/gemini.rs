//! Gemini API streaming engine with:
//! * Last-turn-only binary media injection (historical attachments summarized as lightweight text).
//! * True cancellation via `CancellationToken` (`tokio::select!`) — aborts network stream immediately.
//! * Automatic exponential backoff retries on HTTP 429 & 5xx + seamless fallback models.
//! * Exact token accounting (`promptTokenCount`, `candidatesTokenCount`, `thoughtsTokenCount`).
//! * Standalone, unit-tested SSE frame parser.

use crate::{
    config::Config,
    events::{EventHub, ServerEvent},
    models::{new_id, Agent, MemoryFact, Message, ToolTrace, Usage},
    storage::Storage,
    tools::{execute_tool, gemini_tools_for, ToolContext},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

const MAX_TOOL_ROUNDS: usize = 6;
const BACKOFF_MS: [u64; 3] = [1800, 3600, 6500];

pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .expect("ініціалізація HTTP-клієнта")
}

#[derive(Clone, Debug)]
pub struct ResolvedMode {
    pub id: String,
    pub primary_model: String,
    pub fallbacks: Vec<String>,
    pub thinking_level: Option<&'static str>,
    pub include_thoughts: bool,
}

impl ResolvedMode {
    pub fn resolve(mode_override: Option<&str>, agent: &Agent, cfg: &Config) -> Self {
        let m = mode_override
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&agent.mode)
            .to_ascii_lowercase();

        let custom = agent
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match m.as_str() {
            "think" => Self {
                id: "think".into(),
                primary_model: custom.unwrap_or(&cfg.model_fast).to_string(),
                fallbacks: cfg.fallback_models.clone(),
                thinking_level: Some("HIGH"),
                include_thoughts: true,
            },
            "expert" | "pro" => Self {
                id: "expert".into(),
                primary_model: custom.unwrap_or(&cfg.model_expert).to_string(),
                fallbacks: {
                    let mut v = vec![cfg.model_fast.clone()];
                    v.extend(cfg.fallback_models.clone());
                    v
                },
                thinking_level: Some("HIGH"),
                include_thoughts: true,
            },
            "lite" => Self {
                id: "lite".into(),
                primary_model: "gemini-flash-lite-latest".into(),
                fallbacks: vec![cfg.model_fast.clone()],
                thinking_level: None,
                include_thoughts: false,
            },
            _ => Self {
                id: "fast".into(),
                primary_model: custom.unwrap_or(&cfg.model_fast).to_string(),
                fallbacks: cfg.fallback_models.clone(),
                thinking_level: Some("LOW"),
                include_thoughts: false,
            },
        }
    }
}

/// Builds the system instruction combining agent persona, team roster, and long-term user memory.
pub fn build_system_instruction(
    agent: &Agent,
    teammates: &[Agent],
    memories: &[MemoryFact],
) -> String {
    let mut s = format!(
        "Твоє ім'я: {} (@{}).\nТвоя роль у команді: {}.\n\n{}\n",
        agent.name, agent.handle, agent.role, agent.instructions
    );

    let others: Vec<String> = teammates
        .iter()
        .filter(|t| t.id != agent.id)
        .map(|t| format!("- {} (@{}) — {}", t.name, t.handle, t.role))
        .collect();
    if !others.is_empty() {
        s.push_str("\nІнші ІІ-агенти у твоїй команді (можна передати підзадачу через інструмент delegate_to_agent):\n");
        s.push_str(&others.join("\n"));
        s.push('\n');
    }

    if !memories.is_empty() {
        s.push_str("\nДовгострокова пам'ять про користувача та проєкт:\n");
        for m in memories.iter().rev().take(30).rev() {
            s.push_str(&format!("- {}\n", m.fact));
        }
    }

    s.push_str("\nПравила форматування: використовуй охайний Markdown, блоки коду з мовою та списки. Уникай змішування різних мов в одній відповіді — пиши чистою українською (якщо користувач не попросив іншу мову).");
    s
}

/// Converts chat history into Gemini `contents`, injecting heavy base64 `inlineData` ONLY for
/// the latest message containing attachments so older images never burn tokens repeatedly.
pub async fn build_gemini_contents(
    messages: &[Message],
    current_agent_id: &str,
    agent_names: &HashMap<String, (String, String)>,
    storage: &Storage,
    max_messages: usize,
) -> Vec<Value> {
    let start = messages.len().saturating_sub(max_messages);
    let slice = &messages[start..];

    // Identify the index of the very last message that has attachments
    let last_media_idx = slice.iter().rposition(|m| !m.attachments.is_empty());

    let mut contents: Vec<Value> = Vec::with_capacity(slice.len());

    for (idx, msg) in slice.iter().enumerate() {
        if msg.status == "error" && msg.text.trim().is_empty() {
            continue;
        }

        let is_self_model =
            msg.role == "agent" && msg.agent_id.as_deref() == Some(current_agent_id);
        let gemini_role = if is_self_model { "model" } else { "user" };

        let mut parts: Vec<Value> = Vec::new();

        if !msg.attachments.is_empty() {
            if Some(idx) == last_media_idx {
                for att in &msg.attachments {
                    if let Some(bytes) = storage.read_media_bytes(&att.id).await {
                        parts.push(json!({
                            "inlineData": {
                                "mimeType": att.mime,
                                "data": B64.encode(&bytes)
                            }
                        }));
                    }
                }
            } else {
                let labels: Vec<String> = msg
                    .attachments
                    .iter()
                    .map(|a| format!("{} ({})", a.name, a.mime))
                    .collect();
                parts.push(json!({
                    "text": format!("[Раніше прикріплено медіа: {}]", labels.join(", "))
                }));
            }
        }

        let text_body = if msg.role == "agent" && !is_self_model {
            let (name, handle) = msg
                .agent_id
                .as_ref()
                .and_then(|id| agent_names.get(id))
                .cloned()
                .unwrap_or_else(|| ("Колега".into(), "bot".into()));
            format!("[Повідомлення від тімейта {} (@{})]:\n{}", name, handle, msg.text)
        } else {
            msg.text.clone()
        };

        if !text_body.trim().is_empty() {
            parts.push(json!({ "text": text_body }));
        }

        if parts.is_empty() {
            continue;
        }

        if contents.is_empty() && gemini_role != "user" {
            continue;
        }

        // Merge consecutive messages of the same Gemini role
        if let Some(last) = contents.last_mut() {
            if last.get("role").and_then(|r| r.as_str()) == Some(gemini_role) {
                if let Some(arr) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                    arr.extend(parts);
                    continue;
                }
            }
        }

        contents.push(json!({
            "role": gemini_role,
            "parts": parts
        }));
    }

    contents
}

// ---------------- Standalone SSE Frame Parser ----------------

#[derive(Default)]
pub struct SseFrameParser {
    buf: Vec<u8>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ParsedChunk {
    pub thoughts: String,
    pub text: String,
    pub calls: Vec<(String, Value, Value)>,
    pub usage: Option<Usage>,
    pub api_error: Option<String>,
}

impl SseFrameParser {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<ParsedChunk> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let raw_line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw_line);
            if let Some(parsed) = parse_sse_line(&line) {
                out.push(parsed);
            }
        }
        out
    }
}

pub fn parse_sse_line(line: &str) -> Option<ParsedChunk> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("data:")?.trim();
    if rest.is_empty() || rest == "[DONE]" {
        return None;
    }
    let val: Value = serde_json::from_str(rest).ok()?;
    Some(parse_gemini_json(&val))
}

pub fn parse_gemini_json(val: &Value) -> ParsedChunk {
    let mut chunk = ParsedChunk::default();

    if let Some(err) = val
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        chunk.api_error = Some(err.to_string());
        return chunk;
    }

    if let Some(u) = val.get("usageMetadata") {
        let prompt = u.get("promptTokenCount").and_then(|v| v.as_i64()).unwrap_or(0);
        let output = u
            .get("candidatesTokenCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let thoughts = u
            .get("thoughtsTokenCount")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if prompt > 0 || output > 0 || thoughts > 0 {
            chunk.usage = Some(Usage {
                prompt,
                output,
                thoughts,
            });
        }
    }

    if let Some(parts) = val
        .get("candidates")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
    {
        for part in parts {
            if let Some(fc) = part.get("functionCall") {
                if let Some(name) = fc.get("name").and_then(|n| n.as_str()) {
                    let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                    chunk.calls.push((name.to_string(), args, part.clone()));
                }
                continue;
            }
            let is_thought = part.get("thought").and_then(|b| b.as_bool()).unwrap_or(false);
            if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                if is_thought {
                    chunk.thoughts.push_str(t);
                } else {
                    chunk.text.push_str(t);
                }
            }
        }
    }

    chunk
}

// ---------------- Streaming Generation Loop ----------------

pub struct RunOutcome {
    pub text: String,
    pub thoughts: Option<String>,
    pub tools: Vec<ToolTrace>,
    pub model: String,
    pub usage: Usage,
    pub duration_ms: i64,
    pub cancelled: bool,
    pub delegations: Vec<(String, String)>,
}

pub enum RunError {
    Cancelled(RunOutcome),
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
pub async fn run_agent_stream(
    run_id: &str,
    agent: &Agent,
    mode: &ResolvedMode,
    system_instruction: &str,
    initial_contents: Vec<Value>,
    tool_ctx: &ToolContext,
    hub: &EventHub,
    cancel: &CancellationToken,
) -> Result<RunOutcome, RunError> {
    if !tool_ctx.config.has_api_key() {
        return Err(RunError::Failed(
            "На сервері не налаштовано GEMINI_API_KEY. Додай ключ у змінних середовища.".into(),
        ));
    }

    let started = Instant::now();
    let mut working_contents = initial_contents;
    let mut full_text = String::new();
    let mut full_thoughts = String::new();
    let mut traces: Vec<ToolTrace> = Vec::new();
    let mut total_usage = Usage::default();
    let mut delegations: Vec<(String, String)> = Vec::new();

    let mut candidates = vec![mode.primary_model.clone()];
    for fb in &mode.fallbacks {
        if !candidates.contains(fb) {
            candidates.push(fb.clone());
        }
    }
    let mut active_model = candidates[0].clone();
    let tools_decl = gemini_tools_for(&agent.tools);

    for round in 0..MAX_TOOL_ROUNDS {
        if cancel.is_cancelled() {
            return Err(RunError::Cancelled(partial_outcome(
                full_text,
                full_thoughts,
                traces,
                active_model,
                total_usage,
                started,
            )));
        }

        let response = open_stream_with_retry_and_fallback(
            &tool_ctx.http,
            &tool_ctx.config.gemini_api_key,
            &candidates,
            round,
            &mut active_model,
            mode,
            agent.temperature,
            system_instruction,
            &working_contents,
            tools_decl.as_ref(),
            cancel,
        )
        .await
        .map_err(|e| {
            if cancel.is_cancelled() {
                RunError::Cancelled(partial_outcome(
                    full_text.clone(),
                    full_thoughts.clone(),
                    traces.clone(),
                    active_model.clone(),
                    total_usage.clone(),
                    started,
                ))
            } else {
                RunError::Failed(e)
            }
        })?;

        let mut byte_stream = response.bytes_stream();
        let mut parser = SseFrameParser::default();
        let mut round_calls: Vec<(String, Value, Value)> = Vec::new();
        let mut round_usage = Usage::default();

        loop {
            let next_item = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    debug!("Генерацію {} перервано користувачем (SSE abort)", run_id);
                    return Err(RunError::Cancelled(partial_outcome(
                        full_text,
                        full_thoughts,
                        traces,
                        active_model,
                        total_usage,
                        started,
                    )));
                }
                item = byte_stream.next() => item,
            };

            let Some(chunk_res) = next_item else {
                break;
            };
            let bytes = chunk_res
                .map_err(|e| RunError::Failed(format!("обрив потоку від Gemini: {}", e)))?;

            for parsed in parser.push(&bytes) {
                if let Some(err) = parsed.api_error {
                    return Err(RunError::Failed(format!("помилка Gemini API: {}", err)));
                }
                if let Some(u) = parsed.usage {
                    // Gemini sends cumulative usageMetadata per request; keep latest snapshot of the round
                    round_usage = u;
                }
                if !parsed.thoughts.is_empty() {
                    full_thoughts.push_str(&parsed.thoughts);
                    hub.emit(ServerEvent::Thought {
                        run_id: run_id.to_string(),
                        chat_id: tool_ctx.chat_id.clone(),
                        agent_id: agent.id.clone(),
                        delta: parsed.thoughts,
                    });
                }
                if !parsed.text.is_empty() {
                    full_text.push_str(&parsed.text);
                    hub.emit(ServerEvent::Delta {
                        run_id: run_id.to_string(),
                        chat_id: tool_ctx.chat_id.clone(),
                        agent_id: agent.id.clone(),
                        delta: parsed.text,
                    });
                }
                round_calls.extend(parsed.calls);
            }
        }

        total_usage.add(&round_usage);

        if !round_calls.is_empty() && tools_decl.is_some() {
            let raw_parts: Vec<Value> = round_calls.iter().map(|(_, _, p)| p.clone()).collect();
            working_contents.push(json!({
                "role": "model",
                "parts": raw_parts
            }));

            let mut resp_parts = Vec::new();
            for (name, args, _) in round_calls {
                if cancel.is_cancelled() {
                    return Err(RunError::Cancelled(partial_outcome(
                        full_text,
                        full_thoughts,
                        traces,
                        active_model,
                        total_usage,
                        started,
                    )));
                }

                let call_id = new_id();
                hub.emit(ServerEvent::ToolStart {
                    run_id: run_id.to_string(),
                    chat_id: tool_ctx.chat_id.clone(),
                    agent_id: agent.id.clone(),
                    call_id: call_id.clone(),
                    name: name.clone(),
                    args: args.clone(),
                });

                let res = execute_tool(tool_ctx, &name, &args).await;
                if let Some(del) = res.delegated {
                    delegations.push(del);
                }

                hub.emit(ServerEvent::ToolDone {
                    run_id: run_id.to_string(),
                    chat_id: tool_ctx.chat_id.clone(),
                    agent_id: agent.id.clone(),
                    call_id: call_id.clone(),
                    name: name.clone(),
                    ok: res.ok,
                    summary: res.summary.clone(),
                });

                traces.push(ToolTrace {
                    call_id,
                    name: name.clone(),
                    args,
                    ok: res.ok,
                    summary: res.summary,
                });

                resp_parts.push(json!({
                    "functionResponse": {
                        "name": name,
                        "response": { "output": res.payload }
                    }
                }));
            }

            working_contents.push(json!({
                "role": "user",
                "parts": resp_parts
            }));
            continue;
        }

        break;
    }

    if full_text.trim().is_empty() && traces.is_empty() {
        return Err(RunError::Failed(
            "Модель повернула порожню відповідь. Спробуй переформулювати запит.".into(),
        ));
    }

    Ok(RunOutcome {
        text: full_text,
        thoughts: if full_thoughts.trim().is_empty() {
            None
        } else {
            Some(full_thoughts)
        },
        tools: traces,
        model: active_model,
        usage: total_usage,
        duration_ms: started.elapsed().as_millis() as i64,
        cancelled: false,
        delegations,
    })
}

fn partial_outcome(
    text: String,
    thoughts: String,
    tools: Vec<ToolTrace>,
    model: String,
    usage: Usage,
    started: Instant,
) -> RunOutcome {
    RunOutcome {
        text,
        thoughts: if thoughts.trim().is_empty() {
            None
        } else {
            Some(thoughts)
        },
        tools,
        model,
        usage,
        duration_ms: started.elapsed().as_millis() as i64,
        cancelled: true,
        delegations: Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_stream_with_retry_and_fallback(
    http: &reqwest::Client,
    api_key: &str,
    candidates: &[String],
    round: usize,
    active_model: &mut String,
    mode: &ResolvedMode,
    temperature: f32,
    system_instruction: &str,
    contents: &[Value],
    tools_decl: Option<&Value>,
    cancel: &CancellationToken,
) -> Result<reqwest::Response, String> {
    let order: Vec<String> = if round == 0 {
        candidates.to_vec()
    } else {
        let mut v = vec![active_model.clone()];
        for c in candidates {
            if !v.contains(c) {
                v.push(c.clone());
            }
        }
        v
    };

    let mut last_err = String::from("не вдалося звернутися до Gemini API");

    for (model_idx, model_name) in order.iter().enumerate() {
        let mut body = json!({
            "system_instruction": { "parts": [{ "text": system_instruction }] },
            "contents": contents,
            "generationConfig": build_generation_config(model_name, mode, temperature),
        });
        if let Some(t) = tools_decl {
            body["tools"] = t.clone();
        }

        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:streamGenerateContent?alt=sse",
            model_name
        );

        // Up to 2 retries with exponential backoff on transient 429 / 5xx before moving to fallback model
        let max_attempts = if model_idx == 0 { 3 } else { 2 };
        for attempt in 0..max_attempts {
            let send_fut = http
                .post(&url)
                .header("x-goog-api-key", api_key)
                .header("content-type", "application/json")
                .json(&body)
                .send();

            let resp_res = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("скасовано".into()),
                r = send_fut => r,
            };

            let resp = match resp_res {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("помилка мережі при зверненні до Gemini: {}", e);
                    if attempt + 1 < max_attempts {
                        sleep_or_cancel(BACKOFF_MS[attempt], cancel).await?;
                        continue;
                    }
                    break;
                }
            };

            let status = resp.status();
            if status.is_success() {
                *active_model = model_name.clone();
                return Ok(resp);
            }

            let code = status.as_u16();
            let raw = resp.text().await.unwrap_or_default();
            last_err = format_api_error(code, &raw, model_name);

            if matches!(code, 429 | 500 | 502 | 503 | 504) {
                if attempt + 1 < max_attempts {
                    let delay = BACKOFF_MS[attempt.min(BACKOFF_MS.len() - 1)];
                    warn!(
                        "Gemini модель {} повернула HTTP {} (спроба {}/{}), очікую {} мс...",
                        model_name,
                        code,
                        attempt + 1,
                        max_attempts,
                        delay
                    );
                    sleep_or_cancel(delay, cancel).await?;
                    continue;
                }
                warn!(
                    "Перехід з {} на резервну модель після HTTP {}",
                    model_name, code
                );
                break;
            } else if code == 404 {
                warn!("Модель {} недоступна (404), переходжу на резервну", model_name);
                break;
            } else {
                return Err(last_err);
            }
        }
    }

    Err(last_err)
}

async fn sleep_or_cancel(ms: u64, cancel: &CancellationToken) -> Result<(), String> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("скасовано".into()),
        _ = tokio::time::sleep(Duration::from_millis(ms)) => Ok(()),
    }
}

fn build_generation_config(model_name: &str, mode: &ResolvedMode, temperature: f32) -> Value {
    let mut cfg = json!({ "temperature": temperature.clamp(0.0, 2.0) });
    let lower = model_name.to_ascii_lowercase();
    if lower.contains("lite") {
        return cfg;
    }
    if let Some(level) = mode.thinking_level {
        if lower.starts_with("gemini-2.5") {
            let budget = if level == "HIGH" { 8192 } else { 0 };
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

fn format_api_error(code: u16, raw: &str, model: &str) -> String {
    let detail = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(String::from)
        })
        .unwrap_or_else(|| raw.chars().take(200).collect());

    match code {
        400 => format!("Некоректний запит до моделі {} (400): {}", model, detail),
        401 | 403 => format!(
            "Відмовлено в доступі до Gemini API ({}). Перевір GEMINI_API_KEY.",
            code
        ),
        404 => format!("Модель '{}' не знайдена (404).", model),
        429 => format!(
            "Перевищено ліміт запитів Gemini API (429) після повторних спроб: {}",
            detail
        ),
        500..=599 => format!(
            "Сервери Google Gemini тимчасово перевантажені ({}). Спробуй за кілька секунд.",
            code
        ),
        _ => format!("Помилка Gemini API (HTTP {}): {}", code, detail),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MediaRef;

    #[test]
    fn sse_parser_handles_split_frames_thoughts_tools_and_usage() {
        let mut p = SseFrameParser::default();
        let part1 = r#"data: {"candidates":[{"content":{"parts":[{"thought":true,"text":"Поміркуємо..."}]}}]}"#;
        let part2 = "\n\ndata: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Готово!\"},{\"functionCall\":{\"name\":\"calculate\",\"args\":{\"expression\":\"2+2\"}}}]}}],\"usageMetadata\":{\"promptTokenCount\":42,\"candidatesTokenCount\":11,\"thoughtsTokenCount\":7}}\n\n".as_bytes();

        // Push half of first line
        assert!(p.push(&part1.as_bytes()[..20]).is_empty());
        let mut items = p.push(&part1.as_bytes()[20..]);
        items.extend(p.push(part2));

        assert_eq!(items.len(), 2);
        assert_eq!(items[0].thoughts, "Поміркуємо...");
        assert_eq!(items[1].text, "Готово!");
        assert_eq!(items[1].calls.len(), 1);
        assert_eq!(items[1].calls[0].0, "calculate");
        assert_eq!(
            items[1].usage,
            Some(Usage {
                prompt: 42,
                output: 11,
                thoughts: 7
            })
        );
    }

    #[tokio::test]
    async fn context_builder_sends_binary_media_only_for_latest_attachment_message() {
        let tmp = std::env::temp_dir().join(format!("gemeni_ctx_{}", uuid::Uuid::new_v4()));
        let storage = Storage::open_for_test(tmp.clone()).unwrap();

        let old_media = storage
            .save_media(None, "old.png".into(), "image/png".into(), &[1, 2, 3])
            .await
            .unwrap();
        let new_media = storage
            .save_media(None, "new.png".into(), "image/png".into(), &[9, 8, 7])
            .await
            .unwrap();

        let mut m1 = Message::new("c1", "user", None, "перше фото".into());
        m1.attachments = vec![MediaRef { ..old_media }];
        let m2 = Message::new("c1", "agent", Some("a1".into()), "бачу перше".into());
        let mut m3 = Message::new("c1", "user", None, "друге фото".into());
        m3.attachments = vec![MediaRef { ..new_media }];

        let contents =
            build_gemini_contents(&[m1, m2, m3], "a1", &HashMap::new(), &storage, 40).await;

        assert_eq!(contents.len(), 3);
        // First user turn must NOT contain inlineData, only text placeholder
        let first_str = contents[0].to_string();
        assert!(!first_str.contains("inlineData"));
        assert!(first_str.contains("old.png"));

        // Latest user turn MUST contain inlineData
        let last_str = contents[2].to_string();
        assert!(last_str.contains("inlineData"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
