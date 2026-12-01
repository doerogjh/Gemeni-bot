use std::{env, path::PathBuf};

pub const DEFAULT_MODEL: &str = "gemini-3-flash-preview";
pub const DEFAULT_SYSTEM_PROMPT: &str = "Ти — автономний персональний ІИ-агент Gemeni-bot, що працює 24/7. \
Відповідай чітко, по суті, структуровано й мовою користувача. \
Використовуй Markdown для форматування коду, списків і таблиць. \
Якщо для точної відповіді потрібен поточний час, обчислення або вміст веб-сторінки — використовуй доступні скіли (інструменти).";

#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub gemini_api_key: String,
    pub default_model: String,
    pub data_dir: PathBuf,
    pub access_pin: Option<String>,
    pub default_system_prompt: String,
    pub max_history_messages: usize,
}

impl Config {
    pub fn from_env() -> Self {
        let port = env::var("PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(8080);

        let gemini_api_key = env::var("GEMINI_API_KEY")
            .unwrap_or_default()
            .trim()
            .to_string();

        let default_model = env::var("GEMINI_MODEL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());

        let data_dir = env::var("DATA_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./data"));

        let access_pin = env::var("ACCESS_PIN")
            .or_else(|_| env::var("AUTH_TOKEN"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let default_system_prompt = env::var("SYSTEM_PROMPT")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_SYSTEM_PROMPT.to_string());

        let max_history_messages = env::var("MAX_HISTORY_MESSAGES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n >= 4 && n <= 200)
            .unwrap_or(40);

        Self {
            port,
            gemini_api_key,
            default_model,
            data_dir,
            access_pin,
            default_system_prompt,
            max_history_messages,
        }
    }

    pub fn has_api_key(&self) -> bool {
        !self.gemini_api_key.is_empty()
    }
}
