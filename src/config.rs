use chrono_tz::Tz;
use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub const DEFAULT_MODEL: &str = "gemini-3-flash-preview";
pub const DEFAULT_EXPERT_MODEL: &str = "gemini-pro-latest";
pub const DEFAULT_FALLBACKS: &str = "gemini-flash-latest,gemini-flash-lite-latest";
pub const DEFAULT_SHELL_ALLOWLIST: &str =
    "ls,cat,head,tail,wc,grep,sort,uniq,echo,date,pwd,mkdir,touch,cp,mv,find,diff,sed,awk,cut,tr";

/// Where persistent data lives and whether it survives redeploys.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    /// Data directory is on a persistent disk (Railway Volume, Docker volume, Oracle VM disk).
    Persistent,
    /// Running on Railway without a Volume: data is lost on every redeploy.
    Ephemeral,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub port: u16,
    pub gemini_api_key: String,
    pub model_fast: String,
    pub model_expert: String,
    pub fallback_models: Vec<String>,
    pub data_dir: PathBuf,
    pub storage_mode: StorageMode,
    pub access_pin: Option<String>,
    pub timezone: Tz,
    pub shell_allowlist: Vec<String>,
    pub browser_cdp_url: Option<String>,
    pub max_history_messages: usize,
}

fn env_str(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

impl Config {
    pub fn from_env() -> Self {
        let port = env_str("PORT")
            .and_then(|v| v.parse().ok())
            .unwrap_or(8080);
        let data_dir = PathBuf::from(env_str("DATA_DIR").unwrap_or_else(|| "./data".into()));
        let storage_mode = detect_storage_mode(
            &data_dir,
            env_str("RAILWAY_ENVIRONMENT").is_some() || env_str("RAILWAY_PROJECT_ID").is_some(),
            env_str("RAILWAY_VOLUME_MOUNT_PATH").as_deref(),
        );
        let timezone = env_str("TIMEZONE")
            .and_then(|t| t.parse::<Tz>().ok())
            .unwrap_or(chrono_tz::Europe::Kyiv);

        Self {
            port,
            gemini_api_key: env_str("GEMINI_API_KEY").unwrap_or_default(),
            model_fast: env_str("GEMINI_MODEL").unwrap_or_else(|| DEFAULT_MODEL.into()),
            model_expert: env_str("GEMINI_MODEL_EXPERT")
                .unwrap_or_else(|| DEFAULT_EXPERT_MODEL.into()),
            fallback_models: csv(
                &env_str("GEMINI_FALLBACK_MODELS").unwrap_or_else(|| DEFAULT_FALLBACKS.into()),
            ),
            data_dir,
            storage_mode,
            access_pin: env_str("ACCESS_PIN").or_else(|| env_str("AUTH_TOKEN")),
            timezone,
            shell_allowlist: csv(
                &env_str("SHELL_ALLOWLIST").unwrap_or_else(|| DEFAULT_SHELL_ALLOWLIST.into()),
            ),
            browser_cdp_url: env_str("BROWSER_CDP_URL"),
            max_history_messages: env_str("MAX_HISTORY_MESSAGES")
                .and_then(|v| v.parse().ok())
                .filter(|n: &usize| (4..=200).contains(n))
                .unwrap_or(40),
        }
    }

    pub fn has_api_key(&self) -> bool {
        !self.gemini_api_key.is_empty()
    }

    pub fn media_dir(&self) -> PathBuf {
        self.data_dir.join("media")
    }

    pub fn workspaces_dir(&self) -> PathBuf {
        self.data_dir.join("workspaces")
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("gemeni.db")
    }
}

/// On Railway the container filesystem is wiped on each deploy unless a Volume is mounted.
pub fn detect_storage_mode(
    data_dir: &Path,
    on_railway: bool,
    volume_mount: Option<&str>,
) -> StorageMode {
    if !on_railway {
        return StorageMode::Persistent;
    }
    match volume_mount {
        Some(mount) if data_dir.starts_with(mount) => StorageMode::Persistent,
        _ => StorageMode::Ephemeral,
    }
}

/// Creates and verifies the data directory. There is deliberately NO fallback to /tmp:
/// if DATA_DIR is not writable the server refuses to start with a clear error.
pub fn prepare_data_dir(cfg: &Config) -> Result<(), String> {
    for dir in [cfg.data_dir.clone(), cfg.media_dir(), cfg.workspaces_dir()] {
        fs::create_dir_all(&dir)
            .map_err(|e| format!("не вдалося створити каталог {:?}: {}", dir, e))?;
    }
    let probe = cfg.data_dir.join(".write_probe");
    fs::write(&probe, b"ok").map_err(|e| {
        format!(
            "каталог DATA_DIR {:?} недоступний для запису: {}",
            cfg.data_dir, e
        )
    })?;
    let _ = fs::remove_file(probe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_mode_detection() {
        let dir = Path::new("/data");
        assert_eq!(
            detect_storage_mode(dir, false, None),
            StorageMode::Persistent
        );
        assert_eq!(detect_storage_mode(dir, true, None), StorageMode::Ephemeral);
        assert_eq!(
            detect_storage_mode(dir, true, Some("/data")),
            StorageMode::Persistent
        );
        assert_eq!(
            detect_storage_mode(dir, true, Some("/mnt/vol")),
            StorageMode::Ephemeral
        );
    }

    #[test]
    fn csv_parsing() {
        assert_eq!(csv(" a, b ,,c"), vec!["a", "b", "c"]);
    }
}
