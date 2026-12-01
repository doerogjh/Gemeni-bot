use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub mime_type: String,
    /// Base64-encoded binary content (without data:...;base64, prefix)
    pub data: String,
    #[serde(default)]
    pub size: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkillTrace {
    pub name: String,
    pub args: Value,
    pub summary: String,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    /// "user" or "model"
    pub role: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thoughts: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SkillTrace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatSession {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub messages: Vec<Message>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub message_count: usize,
    pub preview: String,
}

impl From<&ChatSession> for SessionSummary {
    fn from(s: &ChatSession) -> Self {
        let preview = s
            .messages
            .last()
            .map(|m| truncate_chars(&m.text, 80))
            .unwrap_or_default();
        Self {
            id: s.id.clone(),
            title: s.title.clone(),
            created_at: s.created_at,
            updated_at: s.updated_at,
            message_count: s.messages.len(),
            preview,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentSettings {
    pub system_prompt: String,
    pub default_mode: String,
    pub custom_model: Option<String>,
    pub temperature: f32,
    pub skills_enabled: bool,
}

impl AgentSettings {
    pub fn default_with_prompt(prompt: String) -> Self {
        Self {
            system_prompt: prompt,
            default_mode: "flash".to_string(),
            custom_model: None,
            temperature: 0.7,
            skills_enabled: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedMode {
    pub id: String,
    pub model: String,
    pub fallback_models: Vec<String>,
    pub thinking_level: Option<String>,
    pub include_thoughts: bool,
}

impl ResolvedMode {
    pub fn resolve(mode: Option<&str>, settings: &AgentSettings, env_default_model: &str) -> Self {
        let mode_id = mode
            .map(|m| m.trim().to_lowercase())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| settings.default_mode.clone());

        match mode_id.as_str() {
            "think" => Self {
                id: "think".to_string(),
                model: "gemini-3-flash-preview".to_string(),
                fallback_models: vec![
                    "gemini-flash-latest".to_string(),
                    "gemini-flash-lite-latest".to_string(),
                ],
                thinking_level: Some("HIGH".to_string()),
                include_thoughts: true,
            },
            "pro" => Self {
                id: "pro".to_string(),
                model: "gemini-pro-latest".to_string(),
                fallback_models: vec![
                    "gemini-3-flash-preview".to_string(),
                    "gemini-flash-lite-latest".to_string(),
                ],
                thinking_level: Some("HIGH".to_string()),
                include_thoughts: true,
            },
            "lite" => Self {
                id: "lite".to_string(),
                model: "gemini-flash-lite-latest".to_string(),
                fallback_models: vec!["gemini-3-flash-preview".to_string()],
                thinking_level: None,
                include_thoughts: false,
            },
            "custom" => {
                let m = settings
                    .custom_model
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| env_default_model.to_string());
                Self {
                    id: "custom".to_string(),
                    model: m,
                    fallback_models: Vec::new(),
                    thinking_level: None,
                    include_thoughts: false,
                }
            }
            _ => Self {
                id: "flash".to_string(),
                model: env_default_model.to_string(),
                fallback_models: vec![
                    "gemini-flash-latest".to_string(),
                    "gemini-flash-lite-latest".to_string(),
                ],
                thinking_level: Some("LOW".to_string()),
                include_thoughts: false,
            },
        }
    }
}

/// SSE events pushed from backend to frontend during generation
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Session {
        session_id: String,
        title: String,
    },
    Thought {
        text: String,
    },
    Delta {
        text: String,
    },
    SkillStart {
        name: String,
        args: Value,
    },
    SkillResult {
        name: String,
        summary: String,
        ok: bool,
    },
    Done {
        session_id: String,
        message_id: String,
        model: String,
        duration_ms: u64,
    },
    Error {
        message: String,
    },
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let clean: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", collected.trim_end())
    } else {
        collected
    }
}

pub fn auto_title_from_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "Новий діалог".to_string();
    }
    truncate_chars(trimmed, 44)
}
