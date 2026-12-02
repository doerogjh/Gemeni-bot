//! Agent Tool Registry & Execution Engine.
//!
//! Provides real capabilities to every AI teammate:
//! * Time & math (`get_current_time`, `calculate`)
//! * Web & browser bridge (`fetch_webpage`, `browser_navigate`)
//! * Isolated cloud workspace (`fs_list`, `fs_read`, `fs_write`, `shell_exec`)
//! * Persistent user memory (`memory_save`, `memory_recall`)
//! * Autonomous 24/7 routine scheduling (`schedule_task`)
//! * Multi-agent collaboration handoff (`delegate_to_agent`)

use crate::{
    config::Config,
    cron::compute_next_run,
    models::{now, snippet, TaskInput},
    sandbox,
    storage::Storage,
};
use chrono::Utc;
use chrono_tz::Tz;
use serde::Serialize;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Notify;

#[derive(Clone, Debug, Serialize)]
pub struct ToolMeta {
    pub name: &'static str,
    pub label: &'static str,
    pub category: &'static str,
    pub description: &'static str,
}

pub struct ToolContext {
    pub config: Arc<Config>,
    pub storage: Storage,
    pub http: reqwest::Client,
    pub scheduler_notify: Arc<Notify>,
    pub agent_id: String,
    pub chat_id: String,
    pub workspace_dir: PathBuf,
}

pub struct ToolResult {
    pub ok: bool,
    pub summary: String,
    pub payload: Value,
    /// When the agent invokes `delegate_to_agent`, `(target_handle_or_id, task_prompt)`.
    pub delegated: Option<(String, String)>,
}

pub fn catalog() -> Vec<ToolMeta> {
    vec![
        ToolMeta {
            name: "get_current_time",
            label: "Час і дата",
            category: "Система",
            description: "Точний поточний час, дата та день тижня у вказаному часовому поясі.",
        },
        ToolMeta {
            name: "calculate",
            label: "Калькулятор",
            category: "Аналітика",
            description: "Точне обчислення математичних формул, степенів і функцій.",
        },
        ToolMeta {
            name: "fetch_webpage",
            label: "Читання сайту",
            category: "Інтернет",
            description: "Швидке завантаження та очищення тексту публічної веб-сторінки.",
        },
        ToolMeta {
            name: "browser_navigate",
            label: "Браузер (CDP)",
            category: "Інтернет",
            description: "Відкриття динамічної сторінки через Chrome DevTools / Playwright міст.",
        },
        ToolMeta {
            name: "fs_list",
            label: "Список файлів",
            category: "Пісочниця",
            description: "Перегляд файлів і папок в ізольованому робочому середовищі агента.",
        },
        ToolMeta {
            name: "fs_read",
            label: "Читання файлу",
            category: "Пісочниця",
            description: "Читання вмісту текстового файлу чи коду з робочої папки.",
        },
        ToolMeta {
            name: "fs_write",
            label: "Запис файлу",
            category: "Пісочниця",
            description: "Створення або оновлення файлу (звіту, скрипту, нотатки) в пісочниці.",
        },
        ToolMeta {
            name: "shell_exec",
            label: "Термінал",
            category: "Пісочниця",
            description: "Безпечний запуск дозволених утиліт Linux у робочій папці агента.",
        },
        ToolMeta {
            name: "memory_save",
            label: "Запам'ятати факт",
            category: "Пам'ять",
            description: "Збереження важливого факту про користувача чи проєкт у довгострокову пам'ять.",
        },
        ToolMeta {
            name: "memory_recall",
            label: "Згадати пам'ять",
            category: "Пам'ять",
            description: "Перегляд усіх збережених фактів довгострокової пам'яті.",
        },
        ToolMeta {
            name: "schedule_task",
            label: "Автозадача 24/7",
            category: "Планувальник",
            description: "Створення фонової задачі за розкладом (cron, інтервал або разова дата).",
        },
        ToolMeta {
            name: "delegate_to_agent",
            label: "Передати тімейту",
            category: "Команда",
            description: "Делегувати підзадачу іншому ІІ-агенту команди у спільному чаті.",
        },
    ]
}

/// Builds Gemini `tools` declaration filtered by the agent's enabled tool names.
pub fn gemini_tools_for(enabled: &[String]) -> Option<Value> {
    let all = declarations();
    let filtered: Vec<Value> = all
        .into_iter()
        .filter(|d| {
            d.get("name")
                .and_then(|n| n.as_str())
                .map(|name| enabled.iter().any(|e| e == name))
                .unwrap_or(false)
        })
        .collect();

    if filtered.is_empty() {
        None
    } else {
        Some(json!([{ "function_declarations": filtered }]))
    }
}

fn declarations() -> Vec<Value> {
    vec![
        json!({
            "name": "get_current_time",
            "description": "Повертає точний поточний час, дату, день тижня та Unix timestamp для часового поясу IANA (наприклад Europe/Kyiv, UTC, America/New_York).",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "timezone": { "type": "STRING", "description": "Назва часової зони IANA, за замовчуванням Europe/Kyiv" }
                }
            }
        }),
        json!({
            "name": "calculate",
            "description": "Точно обчислює математичний вираз: +, -, *, /, %, ^, дужки, sqrt, abs, sin, cos, tan, ln, log10, exp, floor, ceil, round, pi, e.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "expression": { "type": "STRING", "description": "Математичний вираз, наприклад (18450 * 0.175) + sqrt(144)" }
                },
                "required": ["expression"]
            }
        }),
        json!({
            "name": "fetch_webpage",
            "description": "Завантажує публічну веб-сторінку за HTTP/HTTPS посиланням і витягує очищений текст.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "url": { "type": "STRING", "description": "Повний URL сторінки з https:// або http://" }
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "browser_navigate",
            "description": "Відкриває веб-сторінку через браузерний міст CDP / Playwright (з рендерингом JS, якщо підключено) та повертає заголовок і текст.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "url": { "type": "STRING", "description": "Повний URL сторінки" }
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "fs_list",
            "description": "Показує список файлів і папок у робочій пісочниці агента.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "path": { "type": "STRING", "description": "Відносний шлях підпапки або порожньо для кореня" }
                }
            }
        }),
        json!({
            "name": "fs_read",
            "description": "Читає вміст файлу з робочої пісочниці агента.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "path": { "type": "STRING", "description": "Відносний шлях до файлу, наприклад reports/summary.md" }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "fs_write",
            "description": "Записує текст або код у файл у робочій пісочниці агента.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "path": { "type": "STRING", "description": "Відносний шлях до файлу" },
                    "content": { "type": "STRING", "description": "Повний текстовий вміст файлу" }
                },
                "required": ["path", "content"]
            }
        }),
        json!({
            "name": "shell_exec",
            "description": "Виконує безпечну утиліту Linux зі списку дозволених у робочій папці пісочниці.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "program": { "type": "STRING", "description": "Назва дозволеної програми, наприклад ls, wc, grep, cat, find, date" },
                    "args": {
                        "type": "ARRAY",
                        "items": { "type": "STRING" },
                        "description": "Масив аргументів без виходу за межі робочої папки"
                    }
                },
                "required": ["program"]
            }
        }),
        json!({
            "name": "memory_save",
            "description": "Зберігає важливий факт про користувача, його преференції або проєкт у довгострокову пам'ять.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "fact": { "type": "STRING", "description": "Коротке й чітке формулювання факту" }
                },
                "required": ["fact"]
            }
        }),
        json!({
            "name": "memory_recall",
            "description": "Повертає всі факти, збережені в довгостроковій пам'яті.",
            "parameters": {
                "type": "OBJECT",
                "properties": {}
            }
        }),
        json!({
            "name": "schedule_task",
            "description": "Планує автономну 24/7 задачу для агента: kind='once' (expr='+15m' або '2026-12-02T09:00'), kind='interval' (expr='30m', '2h'), або kind='cron' (5-польний вираз '0 9 * * *').",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "title": { "type": "STRING", "description": "Коротка назва автозадачі" },
                    "prompt": { "type": "STRING", "description": "Що саме агент має виконати при спрацюванні" },
                    "kind": { "type": "STRING", "description": "once | interval | cron" },
                    "expr": { "type": "STRING", "description": "Вираз розкладу, наприклад +10m, 1h або 0 9 * * *" }
                },
                "required": ["title", "prompt", "kind", "expr"]
            }
        }),
        json!({
            "name": "delegate_to_agent",
            "description": "Передає підзадачу або запитання іншому ІІ-агенту команди за його @handle або ім'ям. Колега відповість слідом у цьому ж чаті.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "agent_handle": { "type": "STRING", "description": "Handle або ім'я тімейта, наприклад axon, lyra або nova" },
                    "task": { "type": "STRING", "description": "Чітке формулювання задачі для колеги" }
                },
                "required": ["agent_handle", "task"]
            }
        }),
    ]
}

pub async fn execute_tool(ctx: &ToolContext, name: &str, args: &Value) -> ToolResult {
    match name {
        "get_current_time" => {
            let tz: Tz = args
                .get("timezone")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<Tz>().ok())
                .unwrap_or(ctx.config.timezone);
            let now_utc = Utc::now();
            let local = now_utc.with_timezone(&tz);
            let formatted = local.format("%Y-%m-%d %H:%M:%S").to_string();
            ToolResult {
                ok: true,
                summary: format!("{} ({})", formatted, tz.name()),
                payload: json!({
                    "datetime": formatted,
                    "iso8601": local.to_rfc3339(),
                    "weekday": local.format("%A").to_string(),
                    "timezone": tz.name(),
                    "unix_timestamp": now_utc.timestamp()
                }),
                delegated: None,
            }
        }

        "calculate" => {
            let expr = args
                .get("expression")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            match eval_math(expr) {
                Ok(val) => {
                    let fmt = format_num(val);
                    ToolResult {
                        ok: true,
                        summary: format!("{} = {}", snippet(expr, 36), fmt),
                        payload: json!({ "expression": expr, "result": val, "formatted": fmt }),
                        delegated: None,
                    }
                }
                Err(e) => ToolResult {
                    ok: false,
                    summary: format!("помилка: {}", e),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "fetch_webpage" => {
            let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            match sandbox::http_fetch_page(&ctx.http, url).await {
                Ok((status, host, text)) => ToolResult {
                    ok: (200..400).contains(&status),
                    summary: format!("{} · HTTP {} · {} симв.", host, status, text.chars().count()),
                    payload: json!({ "url": url, "status": status, "text": text }),
                    delegated: None,
                },
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "browser_navigate" => {
            let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            match sandbox::browser_navigate(
                &ctx.http,
                ctx.config.browser_cdp_url.as_deref(),
                url,
            )
            .await
            {
                Ok(val) => {
                    let host = val["host"].as_str().unwrap_or("сайт");
                    let eng = val["engine"].as_str().unwrap_or("browser");
                    ToolResult {
                        ok: true,
                        summary: format!("{} ({})", host, eng),
                        payload: val,
                        delegated: None,
                    }
                }
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "fs_list" => {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match sandbox::fs_list(&ctx.workspace_dir, rel).await {
                Ok(entries) => ToolResult {
                    ok: true,
                    summary: format!("об'єктів: {}", entries.len()),
                    payload: json!({ "entries": entries }),
                    delegated: None,
                },
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "fs_read" => {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match sandbox::fs_read(&ctx.workspace_dir, rel).await {
                Ok(content) => ToolResult {
                    ok: true,
                    summary: format!("{} ({} байт)", rel, content.len()),
                    payload: json!({ "path": rel, "content": content }),
                    delegated: None,
                },
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "fs_write" => {
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match sandbox::fs_write(&ctx.workspace_dir, rel, content).await {
                Ok(bytes) => ToolResult {
                    ok: true,
                    summary: format!("записано {} ({} байт)", rel, bytes),
                    payload: json!({ "path": rel, "bytes": bytes }),
                    delegated: None,
                },
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "shell_exec" => {
            let prog = args.get("program").and_then(|v| v.as_str()).unwrap_or("");
            let arg_list: Vec<String> = args
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            match sandbox::shell_exec(&ctx.workspace_dir, &ctx.config.shell_allowlist, prog, &arg_list).await {
                Ok((code, stdout, stderr)) => ToolResult {
                    ok: code == 0,
                    summary: format!("{} → код {}", prog, code),
                    payload: json!({ "exit_code": code, "stdout": stdout, "stderr": stderr }),
                    delegated: None,
                },
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "memory_save" => {
            let fact = args
                .get("fact")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if fact.is_empty() {
                return ToolResult {
                    ok: false,
                    summary: "порожній факт".into(),
                    payload: json!({ "error": "порожній факт" }),
                    delegated: None,
                };
            }
            match ctx
                .storage
                .db
                .insert_memory(fact.to_string(), format!("agent:{}", ctx.agent_id))
                .await
            {
                Ok(m) => ToolResult {
                    ok: true,
                    summary: snippet(&m.fact, 48),
                    payload: json!({ "saved": m }),
                    delegated: None,
                },
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "memory_recall" => match ctx.storage.db.list_memory().await {
            Ok(items) => ToolResult {
                ok: true,
                summary: format!("фактів у пам'яті: {}", items.len()),
                payload: json!({ "facts": items }),
                delegated: None,
            },
            Err(e) => ToolResult {
                ok: false,
                summary: e.clone(),
                payload: json!({ "error": e }),
                delegated: None,
            },
        },

        "schedule_task" => {
            let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
            let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim();
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("once").trim();
            let expr = args.get("expr").and_then(|v| v.as_str()).unwrap_or("").trim();

            if title.is_empty() || prompt.is_empty() || expr.is_empty() {
                return ToolResult {
                    ok: false,
                    summary: "не заповнені обов'язкові поля задачі".into(),
                    payload: json!({ "error": "вкажи title, prompt, kind та expr" }),
                    delegated: None,
                };
            }

            let next_run = match compute_next_run(kind, expr, now(), ctx.config.timezone) {
                Ok(Some(dt)) => Some(dt),
                Ok(None) => {
                    return ToolResult {
                        ok: false,
                        summary: "час разової задачі вже в минулому".into(),
                        payload: json!({ "error": "вказана дата вже минула" }),
                        delegated: None,
                    }
                }
                Err(e) => {
                    return ToolResult {
                        ok: false,
                        summary: e.clone(),
                        payload: json!({ "error": e }),
                        delegated: None,
                    }
                }
            };

            let input = TaskInput {
                agent_id: ctx.agent_id.clone(),
                chat_id: Some(ctx.chat_id.clone()),
                title: title.to_string(),
                prompt: prompt.to_string(),
                kind: kind.to_string(),
                expr: expr.to_string(),
                enabled: true,
            };

            match ctx.storage.db.insert_task(input, next_run).await {
                Ok(task) => {
                    ctx.scheduler_notify.notify_one();
                    ToolResult {
                        ok: true,
                        summary: format!("заплановано «{}» ({})", task.title, task.expr),
                        payload: json!({ "task": task }),
                        delegated: None,
                    }
                }
                Err(e) => ToolResult {
                    ok: false,
                    summary: e.clone(),
                    payload: json!({ "error": e }),
                    delegated: None,
                },
            }
        }

        "delegate_to_agent" => {
            let handle = args
                .get("agent_handle")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .trim_start_matches('@')
                .to_string();
            let task = args
                .get("task")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();

            if handle.is_empty() || task.is_empty() {
                return ToolResult {
                    ok: false,
                    summary: "не вказано отримувача або текст задачі".into(),
                    payload: json!({ "error": "вкажи agent_handle і task" }),
                    delegated: None,
                };
            }

            ToolResult {
                ok: true,
                summary: format!("передано @{}: {}", handle, snippet(&task, 36)),
                payload: json!({
                    "status": "queued_for_teammate",
                    "target": handle,
                    "note": "Колега виконає підзадачу одразу після твоєї відповіді в цьому чаті."
                }),
                delegated: Some((handle, task)),
            }
        }

        other => ToolResult {
            ok: false,
            summary: format!("невідомий інструмент '{}'", other),
            payload: json!({ "error": format!("невідомий інструмент '{}'", other) }),
            delegated: None,
        },
    }
}

// ---------------- Pure Rust expression evaluator ----------------

fn format_num(v: f64) -> String {
    if v.fract().abs() < 1e-12 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.10}", v)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

#[derive(Clone)]
enum Tok {
    Num(f64),
    Id(String),
    Op(char),
}

pub fn eval_math(input: &str) -> Result<f64, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '.' {
            let start = i;
            let mut dot = c == '.';
            i += 1;
            while i < chars.len() {
                if chars[i].is_ascii_digit() {
                    i += 1;
                } else if chars[i] == '.' && !dot {
                    dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            let s: String = chars[start..i].iter().collect();
            let n: f64 = s.parse().map_err(|_| format!("невірне число '{}'", s))?;
            toks.push(Tok::Num(n));
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let id: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
            toks.push(Tok::Id(id));
            continue;
        }
        if "+-*/%^()".contains(c) {
            toks.push(Tok::Op(c));
            i += 1;
            continue;
        }
        return Err(format!("недопустимий символ '{}'", c));
    }
    if toks.is_empty() {
        return Err("порожній вираз".into());
    }
    let mut p = MathParser { toks, pos: 0 };
    let v = p.expr()?;
    if p.pos < p.toks.len() {
        return Err("зайві символи у виразі".into());
    }
    if !v.is_finite() {
        return Err("результат не є скінченним числом".into());
    }
    Ok(v)
}

struct MathParser {
    toks: Vec<Tok>,
    pos: usize,
}

impl MathParser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }
    fn expr(&mut self) -> Result<f64, String> {
        let mut l = self.term()?;
        while let Some(Tok::Op(op @ ('+' | '-'))) = self.peek().cloned() {
            self.next();
            let r = self.term()?;
            if op == '+' {
                l += r;
            } else {
                l -= r;
            }
        }
        Ok(l)
    }
    fn term(&mut self) -> Result<f64, String> {
        let mut l = self.power()?;
        while let Some(Tok::Op(op @ ('*' | '/' | '%'))) = self.peek().cloned() {
            self.next();
            let r = self.power()?;
            if (op == '/' || op == '%') && r == 0.0 {
                return Err("ділення на нуль".into());
            }
            match op {
                '*' => l *= r,
                '/' => l /= r,
                _ => l %= r,
            }
        }
        Ok(l)
    }
    fn power(&mut self) -> Result<f64, String> {
        let b = self.unary()?;
        if matches!(self.peek(), Some(Tok::Op('^'))) {
            self.next();
            return Ok(b.powf(self.power()?));
        }
        Ok(b)
    }
    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Tok::Op('+')) => {
                self.next();
                self.unary()
            }
            Some(Tok::Op('-')) => {
                self.next();
                Ok(-self.unary()?)
            }
            _ => self.primary(),
        }
    }
    fn primary(&mut self) -> Result<f64, String> {
        match self.next() {
            Some(Tok::Num(n)) => Ok(n),
            Some(Tok::Op('(')) => {
                let v = self.expr()?;
                match self.next() {
                    Some(Tok::Op(')')) => Ok(v),
                    _ => Err("очікувалась ')'".into()),
                }
            }
            Some(Tok::Id(name)) => {
                if matches!(self.peek(), Some(Tok::Op('('))) {
                    self.next();
                    let a = self.expr()?;
                    if !matches!(self.next(), Some(Tok::Op(')'))) {
                        return Err("очікувалась ')'".into());
                    }
                    let r = match name.as_str() {
                        "sqrt" => a.sqrt(),
                        "abs" => a.abs(),
                        "sin" => a.sin(),
                        "cos" => a.cos(),
                        "tan" => a.tan(),
                        "ln" => a.ln(),
                        "log10" | "log" => a.log10(),
                        "exp" => a.exp(),
                        "floor" => a.floor(),
                        "ceil" => a.ceil(),
                        "round" => a.round(),
                        _ => return Err(format!("невідома функція '{}'", name)),
                    };
                    Ok(r)
                } else {
                    match name.as_str() {
                        "pi" => Ok(std::f64::consts::PI),
                        "e" => Ok(std::f64::consts::E),
                        _ => Err(format!("невідома константа '{}'", name)),
                    }
                }
            }
            _ => Err("неочікуваний кінець виразу".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_evaluator() {
        assert!((eval_math("(10 + 5) * 2 + sqrt(144) - 2^3").unwrap() - 34.0).abs() < 1e-9);
        assert!(eval_math("10 / 0").is_err());
    }
}
