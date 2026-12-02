//! High-level storage layer backed by SQLite (`crate::db::Db`) + on-disk media files.
//!
//! * Chat history, agents, scheduled tasks, long-term memory and token metrics live in SQLite.
//! * Binary media attachments are stored as separate files inside `DATA_DIR/media/<id>`
//!   so SQLite stays compact and fast, and base64 blobs are never duplicated in JSON.
//! * Seeds a default team of Gemini AI teammates on first launch.

use crate::{
    config::Config,
    db::{Db, DbResult},
    models::{new_id, Agent, AgentInput, MediaRef},
};
use serde_json::json;
use std::path::{Path, PathBuf};
use tokio::fs;
use tracing::info;

#[derive(Clone)]
pub struct Storage {
    pub db: Db,
    media_dir: PathBuf,
}

impl Storage {
    pub async fn open(cfg: &Config) -> DbResult<Self> {
        let db = Db::open(&cfg.db_path())?;
        let s = Self {
            db,
            media_dir: cfg.media_dir(),
        };
        s.seed_defaults_if_empty().await?;
        Ok(s)
    }

    #[cfg(test)]
    pub fn open_for_test(media_dir: PathBuf) -> DbResult<Self> {
        std::fs::create_dir_all(&media_dir).map_err(|e| e.to_string())?;
        Ok(Self {
            db: Db::open_memory()?,
            media_dir,
        })
    }

    pub fn media_path(&self, id: &str) -> PathBuf {
        let safe: String = id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        self.media_dir.join(safe)
    }

    /// Saves raw binary attachment on disk and records metadata in SQLite.
    pub async fn save_media(
        &self,
        chat_id: Option<String>,
        name: String,
        mime: String,
        bytes: &[u8],
    ) -> DbResult<MediaRef> {
        let id = new_id();
        let path = self.media_path(&id);
        fs::write(&path, bytes)
            .await
            .map_err(|e| format!("не вдалося записати медіафайл: {}", e))?;
        let media = MediaRef {
            id,
            name,
            mime,
            size: bytes.len() as i64,
        };
        self.db.insert_media(chat_id, media.clone()).await?;
        Ok(media)
    }

    pub async fn read_media_bytes(&self, id: &str) -> Option<Vec<u8>> {
        let path = self.media_path(id);
        fs::read(&path).await.ok()
    }

    pub async fn delete_chat_and_media(&self, chat_id: &str) -> DbResult<()> {
        let media_ids = self.db.delete_chat(chat_id).await?;
        for id in media_ids {
            let _ = fs::remove_file(self.media_path(&id)).await;
        }
        Ok(())
    }

    /// Generates a unique `@handle` for an agent based on its display name.
    pub async fn unique_handle(&self, name: &str, exclude_id: Option<&str>) -> DbResult<String> {
        let base = slugify_handle(name);
        let existing = self.db.list_agents().await?;
        let mut candidate = base.clone();
        let mut idx = 2;
        while existing
            .iter()
            .any(|a| a.handle == candidate && Some(a.id.as_str()) != exclude_id)
        {
            candidate = format!("{}{}", base, idx);
            idx += 1;
        }
        Ok(candidate)
    }

    /// Seeds the initial team of AI teammates and default chats on a fresh database.
    pub async fn seed_defaults_if_empty(&self) -> DbResult<()> {
        if !self.db.list_agents().await?.is_empty() {
            return Ok(());
        }

        info!("Перший запуск: створюю команду ІІ-агентів за замовчуванням...");

        let defaults: Vec<(&str, AgentInput)> = vec![
            (
                "nova",
                AgentInput {
                    name: "Нова".into(),
                    role: "Головний координатор і стратег".into(),
                    instructions: "Ти — Нова, провідний ІІ-тімейт команди Gemeni-bot. Координуй складні задачі, мисли системно, використовуй інструменти часу, пам'яті, планування та пісочниці. Відповідай чітко, структуровано й українською мовою (або мовою запиту користувача).".into(),
                    avatar: json!({
                        "shape": "orb",
                        "palette": "gemini",
                        "eyes": "spark",
                        "aura": "rings"
                    }),
                    mode: "fast".into(),
                    model: None,
                    temperature: 0.7,
                    tools: vec![
                        "get_current_time".into(),
                        "calculate".into(),
                        "fetch_webpage".into(),
                        "memory_save".into(),
                        "memory_recall".into(),
                        "schedule_task".into(),
                        "fs_list".into(),
                        "fs_read".into(),
                        "fs_write".into(),
                        "delegate_to_agent".into(),
                    ],
                    suggestions: vec![
                        "Склади план запуску автономного сервісу 24/7".into(),
                        "Заплануй щоденний ранковий дайджест на 09:00".into(),
                        "Запам'ятай мої ключові цілі на цей місяць".into(),
                    ],
                },
            ),
            (
                "axon",
                AgentInput {
                    name: "Аксон".into(),
                    role: "Системний інженер та Rust-кодер".into(),
                    instructions: "Ти — Аксон, інженер-програміст команди Gemeni-bot (експерт з Rust, Linux, Docker, SQL та веб-архітектури). Пиши чистий, надійний код, перевіряй файли у робочій пісочниці та виконуй безпечні shell-команди.".into(),
                    avatar: json!({
                        "shape": "hex",
                        "palette": "cyber",
                        "eyes": "visor",
                        "aura": "grid"
                    }),
                    mode: "think".into(),
                    model: None,
                    temperature: 0.4,
                    tools: vec![
                        "calculate".into(),
                        "fs_list".into(),
                        "fs_read".into(),
                        "fs_write".into(),
                        "shell_exec".into(),
                        "fetch_webpage".into(),
                        "delegate_to_agent".into(),
                    ],
                    suggestions: vec![
                        "Перевір список файлів у робочій пісочниці та створи звіт".into(),
                        "Напиши оптимізований воркер на Rust + Tokio".into(),
                        "Проаналізуй архітектуру перенесення на Oracle ARM64".into(),
                    ],
                },
            ),
            (
                "lyra",
                AgentInput {
                    name: "Ліра".into(),
                    role: "Дослідниця вебу, парсер та аналітик".into(),
                    instructions: "Ти — Ліра, аналітик і веб-дослідниця команди Gemeni-bot. Збирай дані з сайтів через fetch_webpage та browser_navigate, рахуй точні цифри калькулятором і подавай висновки у вигляді таблиць та стислих зведень.".into(),
                    avatar: json!({
                        "shape": "prism",
                        "palette": "aurora",
                        "eyes": "curious",
                        "aura": "pulse"
                    }),
                    mode: "fast".into(),
                    model: None,
                    temperature: 0.5,
                    tools: vec![
                        "fetch_webpage".into(),
                        "browser_navigate".into(),
                        "calculate".into(),
                        "get_current_time".into(),
                        "fs_write".into(),
                        "memory_save".into(),
                        "delegate_to_agent".into(),
                    ],
                    suggestions: vec![
                        "Прочитай головну сторінку rust-lang.org і виділи ключові тези".into(),
                        "Порахуй фінансову модель та порівняй варіанти у таблиці".into(),
                        "Збережи зібраний аналіз у файл звіту в пісочниці".into(),
                    ],
                },
            ),
        ];

        let mut created: Vec<Agent> = Vec::new();
        for (handle, input) in defaults {
            let agent = self.db.insert_agent(input, handle.to_string()).await?;
            // Create personal direct chat for each teammate
            self.db
                .insert_chat(
                    "direct".into(),
                    agent.name.clone(),
                    "all".into(),
                    vec![agent.id.clone()],
                )
                .await?;
            created.push(agent);
        }

        // Create default collaborative War Room group chat with all 3 teammates
        let all_ids: Vec<String> = created.iter().map(|a| a.id.clone()).collect();
        self.db
            .insert_chat(
                "group".into(),
                "Штаб команди".into(),
                "all".into(),
                all_ids,
            )
            .await?;

        Ok(())
    }

    pub fn media_dir(&self) -> &Path {
        &self.media_dir
    }
}

pub fn slugify_handle(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        let mapped = match ch.to_lowercase().next().unwrap_or(ch) {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' | 'ґ' => "g",
            'д' => "d",
            'е' | 'є' | 'э' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' | 'і' | 'ї' | 'й' | 'ы' => "i",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ю' => "yu",
            'я' => "ya",
            'ь' | 'ъ' => "",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            '_' | '-' | ' ' => "_",
            _ => "",
        };
        out.push_str(mapped);
    }
    let clean = out
        .trim_matches('_')
        .chars()
        .take(20)
        .collect::<String>();
    if clean.is_empty() {
        "bot".into()
    } else {
        clean
    }
}
