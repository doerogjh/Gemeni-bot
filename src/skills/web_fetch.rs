use crate::skills::{Skill, SkillOutput};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::{net::IpAddr, time::Duration};
use tokio::net::lookup_host;

pub struct WebFetchSkill;

const MAX_BYTES: usize = 256 * 1024;
const MAX_TEXT_CHARS: usize = 12_000;

#[async_trait]
impl Skill for WebFetchSkill {
    fn name(&self) -> &'static str {
        "fetch_webpage"
    }

    fn label(&self) -> &'static str {
        "Читання веб-сторінок"
    }

    fn description(&self) -> &'static str {
        "Завантажує публічну веб-сторінку за HTTP/HTTPS посиланням та витягує її текстовий вміст для аналізу, резюмування або перевірки фактів."
    }

    fn category(&self) -> &'static str {
        "Інтернет"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "OBJECT",
            "properties": {
                "url": {
                    "type": "STRING",
                    "description": "Повний публічний URL сторінки, починаючи з https:// або http://"
                }
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, args: Value, http: &reqwest::Client) -> SkillOutput {
        let raw_url = args
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();

        let parsed = match reqwest::Url::parse(raw_url) {
            Ok(u) if u.scheme() == "http" || u.scheme() == "https" => u,
            _ => {
                return SkillOutput {
                    payload: json!({ "error": "URL має починатися з http:// або https://" }),
                    summary: "Невірний формат URL".to_string(),
                    ok: false,
                }
            }
        };

        let host = match parsed.host_str() {
            Some(h) if !h.is_empty() => h,
            _ => {
                return SkillOutput {
                    payload: json!({ "error": "URL не містить хоста" }),
                    summary: "URL без хоста".to_string(),
                    ok: false,
                }
            }
        };

        // SSRF protection: forbid private/loopback/link-local hosts
        if is_blocked_hostname(host) {
            return SkillOutput {
                payload: json!({ "error": "Доступ до внутрішніх адрес заборонено" }),
                summary: format!("Заблоковано локальний хост {}", host),
                ok: false,
            };
        }

        let port = parsed.port_or_known_default().unwrap_or(443);
        if let Ok(addrs) = lookup_host((host, port)).await {
            for addr in addrs {
                if is_private_ip(addr.ip()) {
                    return SkillOutput {
                        payload: json!({ "error": "Доступ до приватних IP-мереж заборонено" }),
                        summary: format!("Заблоковано приватну адресу для {}", host),
                        ok: false,
                    };
                }
            }
        }

        let resp = match http
            .get(parsed.clone())
            .timeout(Duration::from_secs(15))
            .header("User-Agent", "Gemeni-bot/1.0 (+https://github.com/doerogjh/Gemeni-bot)")
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return SkillOutput {
                    payload: json!({ "url": raw_url, "error": format!("Помилка запиту: {}", e) }),
                    summary: format!("Не вдалося відкрити {}", host),
                    ok: false,
                }
            }
        };

        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();

        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                return SkillOutput {
                    payload: json!({ "url": raw_url, "status": status, "error": e.to_string() }),
                    summary: format!("Помилка читання {}", host),
                    ok: false,
                }
            }
        };

        let slice = if bytes.len() > MAX_BYTES {
            &bytes[..MAX_BYTES]
        } else {
            &bytes[..]
        };

        let body_str = String::from_utf8_lossy(slice);
        let text = if content_type.contains("html") || body_str.contains("<html") || body_str.contains("<body") {
            html_to_text(&body_str)
        } else {
            body_str.to_string()
        };

        let clipped: String = text.chars().take(MAX_TEXT_CHARS).collect();
        let char_count = clipped.chars().count();

        SkillOutput {
            payload: json!({
                "url": raw_url,
                "status": status,
                "content_type": content_type,
                "text": clipped,
                "truncated": text.chars().count() > MAX_TEXT_CHARS
            }),
            summary: format!("{} · HTTP {} · {} симв.", host, status, char_count),
            ok: (200..400).contains(&status),
        }
    }
}

fn is_blocked_hostname(host: &str) -> bool {
    let h = host.to_lowercase();
    h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h == "metadata.google.internal"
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

fn html_to_text(html: &str) -> String {
    // Strip <script>...</script> and <style>...</style> blocks (ASCII lowercase keeps exact byte indices!)
    let lower = html.to_ascii_lowercase();
    let mut cleaned = String::with_capacity(html.len());
    let mut idx = 0;
    let bytes = html.as_bytes();

    while idx < bytes.len() {
        if lower[idx..].starts_with("<script") {
            if let Some(end) = lower[idx..].find("</script>") {
                idx += end + "</script>".len();
                continue;
            }
        }
        if lower[idx..].starts_with("<style") {
            if let Some(end) = lower[idx..].find("</style>") {
                idx += end + "</style>".len();
                continue;
            }
        }
        if lower[idx..].starts_with("<noscript") {
            if let Some(end) = lower[idx..].find("</noscript>") {
                idx += end + "</noscript>".len();
                continue;
            }
        }
        let ch = html[idx..].chars().next().unwrap();
        cleaned.push(ch);
        idx += ch.len_utf8();
    }

    // Remove remaining HTML tags, inserting line breaks on block elements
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
                let t = tag_buf.trim().to_lowercase();
                if t.starts_with("p")
                    || t.starts_with("/p")
                    || t.starts_with("br")
                    || t.starts_with("div")
                    || t.starts_with("/div")
                    || t.starts_with("li")
                    || t.starts_with("h1")
                    || t.starts_with("h2")
                    || t.starts_with("h3")
                    || t.starts_with("tr")
                {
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

    // Collapse noisy whitespace while keeping paragraphs
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let compact: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !compact.is_empty() {
            lines.push(compact);
        }
    }
    lines.join("\n")
}
