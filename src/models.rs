use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Ts = DateTime<Utc>;

pub fn now() -> Ts {
    Utc::now()
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub prompt: i64,
    pub output: i64,
    pub thoughts: i64,
}

impl Usage {
    pub fn add(&mut self, other: &Usage) {
        self.prompt += other.prompt;
        self.output += other.output;
        self.thoughts += other.thoughts;
    }

    pub fn total(&self) -> i64 {
        self.prompt + self.output + self.thoughts
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub role: String,
    pub instructions: String,
    pub avatar: Value,
    pub mode: String,
    pub model: Option<String>,
    pub temperature: f32,
    pub tools: Vec<String>,
    pub suggestions: Vec<String>,
    pub position: i64,
    pub created_at: Ts,
    pub updated_at: Ts,
}

/// Payload for creating / updating an agent from the UI.
#[derive(Clone, Debug, Deserialize)]
pub struct AgentInput {
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub avatar: Value,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub suggestions: Vec<String>,
}

fn default_mode() -> String {
    "fast".into()
}

fn default_temperature() -> f32 {
    0.7
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    /// "direct" | "group"
    pub kind: String,
    pub title: String,
    /// "all" — all members answer in parallel, "lead" — only the first member answers and delegates
    pub reply_mode: String,
    pub agent_ids: Vec<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub preview: String,
    pub message_count: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolTrace {
    pub call_id: String,
    pub name: String,
    pub args: Value,
    pub ok: bool,
    pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaRef {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    #[serde(default)]
    pub seq: i64,
    pub chat_id: String,
    /// "user" | "agent" | "task" | "system"
    pub role: String,
    pub agent_id: Option<String>,
    pub text: String,
    pub thoughts: Option<String>,
    pub tools: Vec<ToolTrace>,
    pub attachments: Vec<MediaRef>,
    pub meta: Value,
    pub model: Option<String>,
    /// "done" | "cancelled" | "error"
    pub status: String,
    pub usage: Usage,
    pub duration_ms: i64,
    pub created_at: Ts,
}

impl Message {
    pub fn new(chat_id: &str, role: &str, agent_id: Option<String>, text: String) -> Self {
        Self {
            id: new_id(),
            seq: 0,
            chat_id: chat_id.to_string(),
            role: role.to_string(),
            agent_id,
            text,
            thoughts: None,
            tools: Vec::new(),
            attachments: Vec::new(),
            meta: Value::Object(Default::default()),
            model: None,
            status: "done".into(),
            usage: Usage::default(),
            duration_ms: 0,
            created_at: now(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub agent_id: String,
    pub chat_id: Option<String>,
    pub title: String,
    pub prompt: String,
    /// "once" | "interval" | "cron"
    pub kind: String,
    /// once: RFC3339 datetime; interval: seconds; cron: 5-field expression
    pub expr: String,
    pub enabled: bool,
    pub next_run: Option<Ts>,
    pub last_run: Option<Ts>,
    pub last_status: Option<String>,
    pub last_error: Option<String>,
    pub run_count: i64,
    pub created_at: Ts,
    pub updated_at: Ts,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TaskInput {
    pub agent_id: String,
    #[serde(default)]
    pub chat_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub expr: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryFact {
    pub id: String,
    pub fact: String,
    pub source: String,
    pub created_at: Ts,
}

/// Truncates to `max` characters (not bytes) with an ellipsis, collapsing whitespace.
pub fn snippet(s: &str, max: usize) -> String {
    let clean = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut it = clean.chars();
    let head: String = it.by_ref().take(max).collect();
    if it.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_is_char_safe() {
        assert_eq!(snippet("Привіт   світ", 20), "Привіт світ");
        assert_eq!(snippet("абвгдеж", 3), "абв…");
    }

    #[test]
    fn usage_adds_up() {
        let mut a = Usage {
            prompt: 1,
            output: 2,
            thoughts: 3,
        };
        a.add(&Usage {
            prompt: 10,
            output: 20,
            thoughts: 30,
        });
        assert_eq!(a.total(), 66);
    }
}
