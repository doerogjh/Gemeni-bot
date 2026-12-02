//! Agent Sandbox ("Cloud Computer"):
//! * Isolated filesystem workspace inside `DATA_DIR/workspaces` with strict path-traversal guards.
//! * Allowlisted non-shell process execution (`tokio::process::Command`, cleared env, 10s timeout).
//! * Chrome DevTools Protocol (CDP / Playwright) WebSocket bridge with SSRF protection and HTTP fallback.

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    net::IpAddr,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{fs, net::lookup_host, process::Command, time::timeout};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};

const MAX_FILE_READ_BYTES: usize = 128 * 1024;
const MAX_SHELL_OUTPUT: usize = 32 * 1024;
const MAX_WEB_BYTES: usize = 256 * 1024;
const MAX_WEB_CHARS: usize = 12_000;

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// Resolves a relative path safely inside `workspace_root`, rejecting `..`, absolute paths,
/// or symlink escapes.
pub fn resolve_sandbox_path(workspace_root: &Path, rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim().trim_start_matches('/');
    let rel_path = if trimmed.is_empty() || trimmed == "." {
        PathBuf::new()
    } else {
        PathBuf::from(trimmed)
    };

    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => {
                return Err(format!(
                    "недозволений шлях '{}': вихід за межі пісочниці заборонено",
                    rel
                ))
            }
        }
    }

    let root_canon = std::fs::canonicalize(workspace_root)
        .map_err(|e| format!("не вдалося відкрити корінь пісочниці: {}", e))?;
    let joined = root_canon.join(&rel_path);

    // Verify existing ancestor stays inside canonical workspace root
    let mut probe = joined.as_path();
    while !probe.exists() {
        if let Some(parent) = probe.parent() {
            probe = parent;
        } else {
            break;
        }
    }
    if probe.exists() {
        let canon_probe = std::fs::canonicalize(probe)
            .map_err(|e| format!("помилка перевірки шляху: {}", e))?;
        if !canon_probe.starts_with(&root_canon) {
            return Err("виявлено спробу виходу за межі робочої папки".into());
        }
    }

    Ok(joined)
}

pub async fn fs_list(workspace_root: &Path, rel: &str) -> Result<Vec<WorkspaceEntry>, String> {
    let dir = resolve_sandbox_path(workspace_root, rel)?;
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let root_canon = std::fs::canonicalize(workspace_root).map_err(|e| e.to_string())?;
    let mut rd = fs::read_dir(&dir)
        .await
        .map_err(|e| format!("не вдалося прочитати каталог: {}", e))?;
    let mut items = Vec::new();
    while let Ok(Some(entry)) = rd.next_entry().await {
        let path = entry.path();
        let meta = match entry.metadata().await {
            Ok(m) => m,
            Err(_) => continue,
        };
        let rel_str = path
            .strip_prefix(&root_canon)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        items.push(WorkspaceEntry {
            path: rel_str,
            is_dir: meta.is_dir(),
            size: meta.len(),
        });
    }
    items.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.path.cmp(&b.path)));
    Ok(items)
}

pub async fn fs_read(workspace_root: &Path, rel: &str) -> Result<String, String> {
    if rel.trim().is_empty() {
        return Err("вкажи відносний шлях до файлу".into());
    }
    let path = resolve_sandbox_path(workspace_root, rel)?;
    let bytes = fs::read(&path)
        .await
        .map_err(|e| format!("не вдалося прочитати файл '{}': {}", rel, e))?;
    let slice = if bytes.len() > MAX_FILE_READ_BYTES {
        &bytes[..MAX_FILE_READ_BYTES]
    } else {
        &bytes[..]
    };
    Ok(String::from_utf8_lossy(slice).to_string())
}

pub async fn fs_write(workspace_root: &Path, rel: &str, content: &str) -> Result<usize, String> {
    if rel.trim().is_empty() {
        return Err("вкажи відносний шлях до файлу".into());
    }
    if content.len() > 1024 * 1024 {
        return Err("файл занадто великий (максимум 1 МБ)".into());
    }
    let path = resolve_sandbox_path(workspace_root, rel)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("не вдалося створити підпапку: {}", e))?;
    }
    fs::write(&path, content.as_bytes())
        .await
        .map_err(|e| format!("не вдалося записати файл '{}': {}", rel, e))?;
    Ok(content.len())
}

/// Runs a single command directly (no `sh -c`) if its binary name is in `allowlist`.
/// Secrets are never inherited because `env_clear()` is enforced.
pub async fn shell_exec(
    workspace_root: &Path,
    allowlist: &[String],
    program: &str,
    args: &[String],
) -> Result<(i32, String, String), String> {
    let prog = program.trim();
    if prog.is_empty() || prog.contains('/') || prog.contains('\\') {
        return Err("вкажи лише назву дозволеної програми без шляху".into());
    }
    if !allowlist.iter().any(|a| a == prog) {
        return Err(format!(
            "команду '{}' не включено до списку дозволених ({})",
            prog,
            allowlist.join(", ")
        ));
    }
    for arg in args {
        if arg.contains("..") || arg.starts_with('/') || arg.starts_with('~') {
            return Err(format!(
                "аргумент '{}' містить заборонений вихід за межі робочої папки",
                arg
            ));
        }
    }

    let mut cmd = Command::new(prog);
    cmd.args(args)
        .current_dir(workspace_root)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "перевищено ліміт часу виконання команди (10 с)".to_string())?
        .map_err(|e| format!("не вдалося запустити '{}': {}", prog, e))?;

    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(
        &output.stdout[..output.stdout.len().min(MAX_SHELL_OUTPUT)],
    )
    .to_string();
    let stderr = String::from_utf8_lossy(
        &output.stderr[..output.stderr.len().min(MAX_SHELL_OUTPUT)],
    )
    .to_string();
    Ok((code, stdout, stderr))
}

/// Validates a public HTTP(S) URL and blocks loopback/private/link-local addresses (SSRF guard).
pub async fn validate_public_url(raw_url: &str) -> Result<(reqwest::Url, String), String> {
    let parsed = match reqwest::Url::parse(raw_url.trim()) {
        Ok(u) if u.scheme() == "http" || u.scheme() == "https" => u,
        _ => return Err("URL має починатися з http:// або https://".into()),
    };
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "URL не містить хоста".to_string())?
        .to_string();

    let h = host.to_ascii_lowercase();
    if h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h == "metadata.google.internal"
    {
        return Err("доступ до внутрішніх хостів заборонено".into());
    }

    let port = parsed.port_or_known_default().unwrap_or(443);
    if let Ok(addrs) = lookup_host((host.as_str(), port)).await {
        for addr in addrs {
            if is_private_ip(addr.ip()) {
                return Err("доступ до приватних IP-мереж заборонено".into());
            }
        }
    }
    Ok((parsed, host))
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Fetches a webpage via HTTP and extracts readable text.
pub async fn http_fetch_page(
    http: &reqwest::Client,
    raw_url: &str,
) -> Result<(u16, String, String), String> {
    let (parsed, host) = validate_public_url(raw_url).await?;
    let resp = http
        .get(parsed)
        .timeout(Duration::from_secs(15))
        .header(
            "User-Agent",
            "Gemeni-bot/2.0 (+https://github.com/doerogjh/Gemeni-bot)",
        )
        .send()
        .await
        .map_err(|e| format!("помилка запиту до {}: {}", host, e))?;

    let status = resp.status().as_u16();
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("помилка читання відповіді {}: {}", host, e))?;
    let slice = &bytes[..bytes.len().min(MAX_WEB_BYTES)];
    let raw = String::from_utf8_lossy(slice);
    let text = if ctype.contains("html") || raw.contains("<html") || raw.contains("<body") {
        html_to_text(&raw)
    } else {
        raw.to_string()
    };
    let clipped: String = text.chars().take(MAX_WEB_CHARS).collect();
    Ok((status, host, clipped))
}

/// Navigates to a URL via a Chrome DevTools Protocol (CDP / Playwright) endpoint if configured,
/// falling back to clean HTTP extraction when no headless browser is attached.
pub async fn browser_navigate(
    http: &reqwest::Client,
    cdp_endpoint: Option<&str>,
    raw_url: &str,
) -> Result<Value, String> {
    let (parsed, host) = validate_public_url(raw_url).await?;

    if let Some(endpoint) = cdp_endpoint.filter(|s| !s.trim().is_empty()) {
        match cdp_extract(http, endpoint.trim(), parsed.as_str()).await {
            Ok((title, content)) => {
                let clipped: String = content.chars().take(MAX_WEB_CHARS).collect();
                return Ok(json!({
                    "engine": "cdp",
                    "url": parsed.as_str(),
                    "host": host,
                    "title": title,
                    "text": clipped
                }));
            }
            Err(cdp_err) => {
                let (status, _, text) = http_fetch_page(http, raw_url).await?;
                return Ok(json!({
                    "engine": "http_fallback",
                    "cdp_notice": cdp_err,
                    "status": status,
                    "url": parsed.as_str(),
                    "host": host,
                    "text": text
                }));
            }
        }
    }

    let (status, _, text) = http_fetch_page(http, raw_url).await?;
    Ok(json!({
        "engine": "http_light",
        "status": status,
        "url": parsed.as_str(),
        "host": host,
        "text": text
    }))
}

async fn cdp_extract(
    http: &reqwest::Client,
    endpoint: &str,
    target_url: &str,
) -> Result<(String, String), String> {
    // Accept either ws://.../devtools/... directly or http://host:9222 (discover /json/version)
    let ws_url = if endpoint.starts_with("ws://") || endpoint.starts_with("wss://") {
        endpoint.to_string()
    } else {
        let ver_url = format!("{}/json/new?{}", endpoint.trim_end_matches('/'), target_url);
        let info: Value = http
            .put(&ver_url)
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .map_err(|e| format!("CDP недоступний: {}", e))?
            .json()
            .await
            .map_err(|e| format!("помилка JSON від CDP: {}", e))?;
        info.get("webSocketDebuggerUrl")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "CDP не повернув webSocketDebuggerUrl".to_string())?
            .to_string()
    };

    let (mut ws, _) = timeout(Duration::from_secs(10), connect_async(&ws_url))
        .await
        .map_err(|_| "таймаут підключення до CDP WebSocket".to_string())?
        .map_err(|e| format!("помилка CDP WebSocket: {}", e))?;

    let nav_cmd = json!({
        "id": 1,
        "method": "Page.navigate",
        "params": { "url": target_url }
    });
    ws.send(WsMessage::Text(nav_cmd.to_string()))
        .await
        .map_err(|e| e.to_string())?;

    // Give dynamic JS a moment to settle
    tokio::time::sleep(Duration::from_millis(1200)).await;

    let eval_cmd = json!({
        "id": 2,
        "method": "Runtime.evaluate",
        "params": {
            "expression": "JSON.stringify({ title: document.title || '', text: document.body ? document.body.innerText : '' })",
            "returnByValue": true
        }
    });
    ws.send(WsMessage::Text(eval_cmd.to_string()))
        .await
        .map_err(|e| e.to_string())?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let next = timeout(Duration::from_secs(4), ws.next()).await;
        let Some(Ok(WsMessage::Text(txt))) = next.ok().flatten() else {
            break;
        };
        let v: Value = serde_json::from_str(&txt).unwrap_or_default();
        if v.get("id").and_then(|i| i.as_i64()) == Some(2) {
            let raw_val = v["result"]["result"]["value"].as_str().unwrap_or("{}");
            let parsed: Value = serde_json::from_str(raw_val).unwrap_or_default();
            let title = parsed["title"].as_str().unwrap_or("").to_string();
            let text = parsed["text"].as_str().unwrap_or("").to_string();
            let _ = ws.close(None).await;
            return Ok((title, text));
        }
    }

    Err("CDP не повернув результат Runtime.evaluate".into())
}

pub fn html_to_text(html: &str) -> String {
    // ASCII lowercase guarantees identical byte offsets for UTF-8 slicing
    let lower = html.to_ascii_lowercase();
    let mut cleaned = String::with_capacity(html.len());
    let mut idx = 0;
    let bytes = html.as_bytes();

    while idx < bytes.len() {
        let mut skipped = false;
        for tag in ["script", "style", "noscript", "svg"] {
            let open = format!("<{}", tag);
            let close = format!("</{}>", tag);
            if lower[idx..].starts_with(&open) {
                if let Some(end) = lower[idx..].find(&close) {
                    idx += end + close.len();
                    skipped = true;
                    break;
                }
            }
        }
        if skipped {
            continue;
        }
        let ch = html[idx..].chars().next().unwrap_or(' ');
        cleaned.push(ch);
        idx += ch.len_utf8();
    }

    let mut out = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();
    for ch in cleaned.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let t = tag_buf.trim().to_ascii_lowercase();
                if matches!(
                    t.split_whitespace().next().unwrap_or(""),
                    "p" | "/p" | "br" | "br/" | "div" | "/div" | "li" | "h1" | "h2" | "h3" | "tr"
                ) {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            _ if in_tag => {
                if tag_buf.len() < 16 {
                    tag_buf.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }

    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");

    decoded
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sandbox_blocks_path_traversal_and_writes_cleanly() {
        let tmp = std::env::temp_dir().join(format!("gemeni_sbx_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        assert!(resolve_sandbox_path(&tmp, "../etc/passwd").is_err());
        assert!(resolve_sandbox_path(&tmp, "a/../../secret").is_err());

        fs_write(&tmp, "notes/report.md", "# Привіт").await.unwrap();
        let read = fs_read(&tmp, "notes/report.md").await.unwrap();
        assert_eq!(read, "# Привіт");

        let list = fs_list(&tmp, "notes").await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, "notes/report.md");

        let allow = vec!["echo".to_string(), "ls".to_string()];
        let (code, out, _) = shell_exec(&tmp, &allow, "echo", &["ok".into()])
            .await
            .unwrap();
        assert_eq!(code, 0);
        assert_eq!(out.trim(), "ok");

        assert!(shell_exec(&tmp, &allow, "rm", &["-rf".into()]).await.is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
