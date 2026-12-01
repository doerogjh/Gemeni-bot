use crate::models::{auto_title_from_text, AgentSettings, ChatSession, Message, SessionSummary};
use chrono::Utc;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use tokio::sync::RwLock;
use tracing::{info, warn};
use uuid::Uuid;

pub struct Storage {
    root_dir: PathBuf,
    sessions_dir: PathBuf,
    settings_path: PathBuf,
    sessions: RwLock<HashMap<String, ChatSession>>,
    settings: RwLock<AgentSettings>,
    persistent: bool,
}

impl Storage {
    pub fn init(preferred_dir: PathBuf, default_prompt: String) -> Self {
        let (root_dir, persistent) = match ensure_writable_dir(&preferred_dir) {
            Ok(()) => (preferred_dir, true),
            Err(e) => {
                let fallback = PathBuf::from("/tmp/gemeni-bot-data");
                warn!(
                    "Не вдалося відкрити DATA_DIR {:?} ({}). Використовую резервну папку {:?}.",
                    preferred_dir, e, fallback
                );
                let ok = ensure_writable_dir(&fallback).is_ok();
                (fallback, ok)
            }
        };

        let sessions_dir = root_dir.join("sessions");
        let _ = fs::create_dir_all(&sessions_dir);
        let settings_path = root_dir.join("settings.json");

        let settings = load_settings(&settings_path)
            .unwrap_or_else(|| AgentSettings::default_with_prompt(default_prompt));

        let mut sessions = HashMap::new();
        if let Ok(entries) = fs::read_dir(&sessions_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    match fs::read_to_string(&path)
                        .ok()
                        .and_then(|raw| serde_json::from_str::<ChatSession>(&raw).ok())
                    {
                        Some(session) => {
                            sessions.insert(session.id.clone(), session);
                        }
                        None => {
                            warn!("Пропущено пошкоджений файл сесії: {:?}", path);
                        }
                    }
                }
            }
        }

        info!(
            "Сховище ініціалізовано: {:?} (завантажено сесій: {}, запис на диск: {})",
            root_dir,
            sessions.len(),
            persistent
        );

        Self {
            root_dir,
            sessions_dir,
            settings_path,
            sessions: RwLock::new(sessions),
            settings: RwLock::new(settings),
            persistent,
        }
    }

    pub fn storage_info(&self) -> (String, bool) {
        (self.root_dir.to_string_lossy().to_string(), self.persistent)
    }

    pub async fn get_settings(&self) -> AgentSettings {
        self.settings.read().await.clone()
    }

    pub async fn update_settings(&self, mut next: AgentSettings) -> AgentSettings {
        next.temperature = next.temperature.clamp(0.0, 2.0);
        if next.system_prompt.trim().is_empty() {
            next.system_prompt = crate::config::DEFAULT_SYSTEM_PROMPT.to_string();
        }
        {
            let mut guard = self.settings.write().await;
            *guard = next.clone();
        }
        if self.persistent {
            if let Ok(raw) = serde_json::to_string_pretty(&next) {
                let _ = atomic_write(&self.settings_path, raw.as_bytes());
            }
        }
        next
    }

    pub async fn list_sessions(&self) -> Vec<SessionSummary> {
        let guard = self.sessions.read().await;
        let mut items: Vec<SessionSummary> = guard.values().map(SessionSummary::from).collect();
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        items
    }

    pub async fn get_session(&self, id: &str) -> Option<ChatSession> {
        self.sessions.read().await.get(id).cloned()
    }

    pub async fn create_session(&self, title: Option<String>) -> ChatSession {
        let now = Utc::now();
        let session = ChatSession {
            id: Uuid::new_v4().to_string(),
            title: title
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Новий діалог".to_string()),
            created_at: now,
            updated_at: now,
            messages: Vec::new(),
        };
        {
            let mut guard = self.sessions.write().await;
            guard.insert(session.id.clone(), session.clone());
        }
        self.persist_session(&session);
        session
    }

    pub async fn ensure_session(&self, id: Option<&str>, first_message_hint: &str) -> ChatSession {
        if let Some(existing_id) = id {
            if let Some(existing) = self.get_session(existing_id).await {
                return existing;
            }
        }
        let title = auto_title_from_text(first_message_hint);
        self.create_session(Some(title)).await
    }

    pub async fn rename_session(&self, id: &str, title: String) -> Option<ChatSession> {
        let clean = title.trim().to_string();
        if clean.is_empty() {
            return None;
        }
        let updated = {
            let mut guard = self.sessions.write().await;
            let session = guard.get_mut(id)?;
            session.title = clean;
            session.updated_at = Utc::now();
            session.clone()
        };
        self.persist_session(&updated);
        Some(updated)
    }

    pub async fn delete_session(&self, id: &str) -> bool {
        let removed = {
            let mut guard = self.sessions.write().await;
            guard.remove(id).is_some()
        };
        if removed && self.persistent {
            let path = self.session_path(id);
            let _ = fs::remove_file(path);
        }
        removed
    }

    pub async fn clear_all_sessions(&self) {
        let ids: Vec<String> = {
            let mut guard = self.sessions.write().await;
            let keys = guard.keys().cloned().collect();
            guard.clear();
            keys
        };
        if self.persistent {
            for id in ids {
                let _ = fs::remove_file(self.session_path(&id));
            }
        }
    }

    pub async fn append_message(&self, session_id: &str, msg: Message) -> Option<ChatSession> {
        let updated = {
            let mut guard = self.sessions.write().await;
            let session = guard.get_mut(session_id)?;
            if session.messages.is_empty()
                && msg.role == "user"
                && (session.title == "Новий діалог" || session.title.is_empty())
            {
                session.title = auto_title_from_text(&msg.text);
            }
            session.messages.push(msg);
            session.updated_at = Utc::now();
            session.clone()
        };
        self.persist_session(&updated);
        Some(updated)
    }

    /// Removes the last assistant message (if present) so user can regenerate cleanly.
    pub async fn pop_last_model_message(&self, session_id: &str) -> Option<ChatSession> {
        let updated = {
            let mut guard = self.sessions.write().await;
            let session = guard.get_mut(session_id)?;
            if session.messages.last().map(|m| m.role.as_str()) == Some("model") {
                session.messages.pop();
                session.updated_at = Utc::now();
            }
            session.clone()
        };
        self.persist_session(&updated);
        Some(updated)
    }

    fn session_path(&self, id: &str) -> PathBuf {
        // Guard against any path traversal just in case
        let safe: String = id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        self.sessions_dir.join(format!("{}.json", safe))
    }

    fn persist_session(&self, session: &ChatSession) {
        if !self.persistent {
            return;
        }
        if let Ok(raw) = serde_json::to_string_pretty(session) {
            let path = self.session_path(&session.id);
            if let Err(e) = atomic_write(&path, raw.as_bytes()) {
                warn!("Помилка збереження сесії {}: {}", session.id, e);
            }
        }
    }
}

fn ensure_writable_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let probe = dir.join(".write_probe");
    fs::write(&probe, b"ok")?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn load_settings(path: &Path) -> Option<AgentSettings> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<AgentSettings>(&raw).ok()
}
