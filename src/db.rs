//! SQLite storage: agents, chats, messages, media metadata, tasks, long-term memory,
//! settings and sessions. Media files live on disk (DATA_DIR/media), never inside the DB.

use crate::models::{
    new_id, now, Agent, AgentInput, Chat, MediaRef, MemoryFact, Message, Task, TaskInput,
    ToolTrace, Ts, Usage,
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

pub type DbResult<T> = Result<T, String>;

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS agents (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    handle TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL DEFAULT '',
    instructions TEXT NOT NULL DEFAULT '',
    avatar TEXT NOT NULL DEFAULT '{}',
    mode TEXT NOT NULL DEFAULT 'fast',
    model TEXT,
    temperature REAL NOT NULL DEFAULT 0.7,
    tools TEXT NOT NULL DEFAULT '[]',
    suggestions TEXT NOT NULL DEFAULT '[]',
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chats (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    reply_mode TEXT NOT NULL DEFAULT 'all',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_members (
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat_id, agent_id)
);
CREATE TABLE IF NOT EXISTS messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    agent_id TEXT,
    text TEXT NOT NULL DEFAULT '',
    thoughts TEXT,
    tools TEXT NOT NULL DEFAULT '[]',
    attachments TEXT NOT NULL DEFAULT '[]',
    meta TEXT NOT NULL DEFAULT '{}',
    model TEXT,
    status TEXT NOT NULL DEFAULT 'done',
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    thought_tokens INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_messages_chat ON messages(chat_id, seq);
CREATE TABLE IF NOT EXISTS media (
    id TEXT PRIMARY KEY,
    chat_id TEXT,
    name TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    chat_id TEXT,
    title TEXT NOT NULL,
    prompt TEXT NOT NULL,
    kind TEXT NOT NULL,
    expr TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    next_run TEXT,
    last_run TEXT,
    last_status TEXT,
    last_error TEXT,
    run_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_tasks_due ON tasks(enabled, next_run);
CREATE TABLE IF NOT EXISTS memory (
    id TEXT PRIMARY KEY,
    fact TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'user',
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    created_at TEXT NOT NULL,
    last_seen TEXT NOT NULL
);
"#;

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("помилка бази даних: {}", e)
}

fn ts(s: String) -> Ts {
    DateTime::parse_from_rfc3339(&s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| now())
}

fn ts_opt(s: Option<String>) -> Option<Ts> {
    s.map(ts)
}

fn json_vec<T: serde::de::DeserializeOwned>(raw: String) -> Vec<T> {
    serde_json::from_str(&raw).unwrap_or_default()
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

impl Db {
    pub fn open(path: &Path) -> DbResult<Self> {
        let conn = Connection::open(path).map_err(err)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_memory() -> DbResult<Self> {
        Self::init(Connection::open_in_memory().map_err(err)?)
    }

    fn init(conn: Connection) -> DbResult<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;",
        )
        .map_err(err)?;
        conn.execute_batch(SCHEMA).map_err(err)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(err)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Runs a blocking closure against the connection on the blocking thread pool.
    pub async fn call<T, F>(&self, f: F) -> DbResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|_| "mutex бази даних отруєний".to_string())?;
            f(&mut guard).map_err(err)
        })
        .await
        .map_err(err)?
    }

    pub async fn ping(&self) -> bool {
        self.call(|c| c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0)))
            .await
            .is_ok()
    }

    // ------------------------------------------------------------------ agents

    pub async fn list_agents(&self) -> DbResult<Vec<Agent>> {
        self.call(|c| {
            let mut st = c.prepare("SELECT * FROM agents ORDER BY position, created_at")?;
            let rows = st.query_map([], agent_from_row)?;
            rows.collect()
        })
        .await
    }

    pub async fn get_agent(&self, id: &str) -> DbResult<Option<Agent>> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row("SELECT * FROM agents WHERE id=?1", [id], agent_from_row)
                .optional()
        })
        .await
    }

    pub async fn insert_agent(&self, input: AgentInput, handle: String) -> DbResult<Agent> {
        self.call(move |c| {
            let id = new_id();
            let t = now().to_rfc3339();
            let pos: i64 =
                c.query_row("SELECT COALESCE(MAX(position)+1,0) FROM agents", [], |r| r.get(0))?;
            c.execute(
                "INSERT INTO agents (id,name,handle,role,instructions,avatar,mode,model,temperature,tools,suggestions,position,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13)",
                params![
                    id,
                    input.name,
                    handle,
                    input.role,
                    input.instructions,
                    to_json(&input.avatar),
                    input.mode,
                    input.model,
                    input.temperature,
                    to_json(&input.tools),
                    to_json(&input.suggestions),
                    pos,
                    t
                ],
            )?;
            c.query_row("SELECT * FROM agents WHERE id=?1", [id], agent_from_row)
        })
        .await
    }

    pub async fn update_agent(
        &self,
        id: &str,
        input: AgentInput,
        handle: String,
    ) -> DbResult<Option<Agent>> {
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE agents SET name=?2,handle=?3,role=?4,instructions=?5,avatar=?6,mode=?7,model=?8,temperature=?9,tools=?10,suggestions=?11,updated_at=?12 WHERE id=?1",
                params![
                    id,
                    input.name,
                    handle,
                    input.role,
                    input.instructions,
                    to_json(&input.avatar),
                    input.mode,
                    input.model,
                    input.temperature,
                    to_json(&input.tools),
                    to_json(&input.suggestions),
                    now().to_rfc3339()
                ],
            )?;
            if n == 0 {
                return Ok(None);
            }
            c.query_row("SELECT * FROM agents WHERE id=?1", [id], agent_from_row)
                .optional()
        })
        .await
    }

    pub async fn delete_agent(&self, id: &str) -> DbResult<bool> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction()?;
            let n = tx.execute("DELETE FROM agents WHERE id=?1", [&id])?;
            // Remove direct chats that lost their only agent
            tx.execute(
                "DELETE FROM chats WHERE kind='direct' AND id NOT IN (SELECT chat_id FROM chat_members)",
                [],
            )?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    // ------------------------------------------------------------------- chats

    pub async fn list_chats(&self) -> DbResult<Vec<Chat>> {
        self.call(|c| {
            let mut st = c.prepare(
                "SELECT ch.*,
                    (SELECT COUNT(*) FROM messages m WHERE m.chat_id=ch.id) AS cnt,
                    (SELECT text FROM messages m WHERE m.chat_id=ch.id AND m.role!='system' ORDER BY seq DESC LIMIT 1) AS last_text
                 FROM chats ch ORDER BY ch.updated_at DESC",
            )?;
            let mut chats: Vec<Chat> = st
                .query_map([], chat_from_row)?
                .collect::<rusqlite::Result<_>>()?;
            for chat in chats.iter_mut() {
                chat.agent_ids = members(c, &chat.id)?;
            }
            Ok(chats)
        })
        .await
    }

    pub async fn get_chat(&self, id: &str) -> DbResult<Option<Chat>> {
        let id = id.to_string();
        self.call(move |c| get_chat_sync(c, &id)).await
    }

    pub async fn insert_chat(
        &self,
        kind: String,
        title: String,
        reply_mode: String,
        agent_ids: Vec<String>,
    ) -> DbResult<Chat> {
        self.call(move |c| {
            let id = new_id();
            let t = now().to_rfc3339();
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO chats (id,kind,title,reply_mode,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?5)",
                params![id, kind, title, reply_mode, t],
            )?;
            for (i, a) in agent_ids.iter().enumerate() {
                tx.execute(
                    "INSERT OR IGNORE INTO chat_members (chat_id,agent_id,position) VALUES (?1,?2,?3)",
                    params![id, a, i as i64],
                )?;
            }
            tx.commit()?;
            get_chat_sync(c, &id).map(|o| o.expect("chat just inserted"))
        })
        .await
    }

    pub async fn update_chat(
        &self,
        id: &str,
        title: Option<String>,
        reply_mode: Option<String>,
        agent_ids: Option<Vec<String>>,
    ) -> DbResult<Option<Chat>> {
        let id = id.to_string();
        self.call(move |c| {
            let tx = c.transaction()?;
            if let Some(t) = title {
                tx.execute("UPDATE chats SET title=?2 WHERE id=?1", params![id, t])?;
            }
            if let Some(r) = reply_mode {
                tx.execute("UPDATE chats SET reply_mode=?2 WHERE id=?1", params![id, r])?;
            }
            if let Some(list) = agent_ids {
                tx.execute("DELETE FROM chat_members WHERE chat_id=?1", [&id])?;
                for (i, a) in list.iter().enumerate() {
                    tx.execute(
                        "INSERT OR IGNORE INTO chat_members (chat_id,agent_id,position) VALUES (?1,?2,?3)",
                        params![id, a, i as i64],
                    )?;
                }
            }
            tx.commit()?;
            get_chat_sync(c, &id)
        })
        .await
    }

    pub async fn delete_chat(&self, id: &str) -> DbResult<Vec<String>> {
        let id = id.to_string();
        self.call(move |c| {
            let mut st = c.prepare("SELECT id FROM media WHERE chat_id=?1")?;
            let media: Vec<String> = st
                .query_map([&id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            drop(st);
            c.execute("DELETE FROM media WHERE chat_id=?1", [&id])?;
            c.execute("DELETE FROM chats WHERE id=?1", [&id])?;
            Ok(media)
        })
        .await
    }

    pub async fn find_direct_chat(&self, agent_id: &str) -> DbResult<Option<String>> {
        let agent_id = agent_id.to_string();
        self.call(move |c| {
            c.query_row(
                "SELECT ch.id FROM chats ch JOIN chat_members m ON m.chat_id=ch.id
                 WHERE ch.kind='direct' AND m.agent_id=?1 ORDER BY ch.updated_at DESC LIMIT 1",
                [agent_id],
                |r| r.get(0),
            )
            .optional()
        })
        .await
    }

    pub async fn touch_chat(&self, id: &str) -> DbResult<()> {
        let id = id.to_string();
        self.call(move |c| {
            c.execute(
                "UPDATE chats SET updated_at=?2 WHERE id=?1",
                params![id, now().to_rfc3339()],
            )
            .map(|_| ())
        })
        .await
    }

    // ---------------------------------------------------------------- messages

    pub async fn list_messages(&self, chat_id: &str, limit: usize) -> DbResult<Vec<Message>> {
        let chat_id = chat_id.to_string();
        self.call(move |c| {
            let mut st = c.prepare(
                "SELECT * FROM (SELECT * FROM messages WHERE chat_id=?1 ORDER BY seq DESC LIMIT ?2) ORDER BY seq ASC",
            )?;
            let rows = st.query_map(params![chat_id, limit as i64], message_from_row)?;
            rows.collect()
        })
        .await
    }

    pub async fn get_message(&self, id: &str) -> DbResult<Option<Message>> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row("SELECT * FROM messages WHERE id=?1", [id], message_from_row)
                .optional()
        })
        .await
    }

    pub async fn insert_message(&self, msg: Message) -> DbResult<Message> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO messages (id,chat_id,role,agent_id,text,thoughts,tools,attachments,meta,model,status,prompt_tokens,output_tokens,thought_tokens,duration_ms,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![
                    msg.id,
                    msg.chat_id,
                    msg.role,
                    msg.agent_id,
                    msg.text,
                    msg.thoughts,
                    to_json(&msg.tools),
                    to_json(&msg.attachments),
                    to_json(&msg.meta),
                    msg.model,
                    msg.status,
                    msg.usage.prompt,
                    msg.usage.output,
                    msg.usage.thoughts,
                    msg.duration_ms,
                    msg.created_at.to_rfc3339()
                ],
            )?;
            c.execute(
                "UPDATE chats SET updated_at=?2 WHERE id=?1",
                params![msg.chat_id, now().to_rfc3339()],
            )?;
            c.query_row("SELECT * FROM messages WHERE id=?1", [&msg.id], message_from_row)
        })
        .await
    }

    pub async fn update_message_text(&self, id: &str, text: String) -> DbResult<()> {
        let id = id.to_string();
        self.call(move |c| {
            c.execute("UPDATE messages SET text=?2 WHERE id=?1", params![id, text])
                .map(|_| ())
        })
        .await
    }

    /// Deletes messages with `seq > after_seq` (or `>=` when `inclusive`).
    pub async fn truncate_messages(
        &self,
        chat_id: &str,
        seq: i64,
        inclusive: bool,
    ) -> DbResult<usize> {
        let chat_id = chat_id.to_string();
        self.call(move |c| {
            let sql = if inclusive {
                "DELETE FROM messages WHERE chat_id=?1 AND seq>=?2"
            } else {
                "DELETE FROM messages WHERE chat_id=?1 AND seq>?2"
            };
            c.execute(sql, params![chat_id, seq])
        })
        .await
    }

    pub async fn search_messages(&self, chat_id: &str, query: &str) -> DbResult<Vec<String>> {
        let chat_id = chat_id.to_string();
        let pattern = format!("%{}%", query.replace('%', "").replace('_', ""));
        self.call(move |c| {
            let mut st = c.prepare(
                "SELECT id FROM messages WHERE chat_id=?1 AND text LIKE ?2 ORDER BY seq ASC LIMIT 500",
            )?;
            let rows = st.query_map(params![chat_id, pattern], |r| r.get(0))?;
            rows.collect()
        })
        .await
    }

    // ------------------------------------------------------------------- media

    pub async fn insert_media(&self, chat_id: Option<String>, media: MediaRef) -> DbResult<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO media (id,chat_id,name,mime,size,created_at) VALUES (?1,?2,?3,?4,?5,?6)",
                params![media.id, chat_id, media.name, media.mime, media.size, now().to_rfc3339()],
            )
            .map(|_| ())
        })
        .await
    }

    pub async fn get_media(&self, id: &str) -> DbResult<Option<MediaRef>> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row(
                "SELECT id,name,mime,size FROM media WHERE id=?1",
                [id],
                |r| {
                    Ok(MediaRef {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        mime: r.get(2)?,
                        size: r.get(3)?,
                    })
                },
            )
            .optional()
        })
        .await
    }

    pub async fn attach_media_to_chat(&self, ids: Vec<String>, chat_id: &str) -> DbResult<()> {
        let chat_id = chat_id.to_string();
        self.call(move |c| {
            for id in ids {
                c.execute(
                    "UPDATE media SET chat_id=?2 WHERE id=?1",
                    params![id, chat_id],
                )?;
            }
            Ok(())
        })
        .await
    }

    // ------------------------------------------------------------------- tasks

    pub async fn list_tasks(&self) -> DbResult<Vec<Task>> {
        self.call(|c| {
            let mut st = c.prepare("SELECT * FROM tasks ORDER BY created_at DESC")?;
            let rows = st.query_map([], task_from_row)?;
            rows.collect()
        })
        .await
    }

    pub async fn get_task(&self, id: &str) -> DbResult<Option<Task>> {
        let id = id.to_string();
        self.call(move |c| {
            c.query_row("SELECT * FROM tasks WHERE id=?1", [id], task_from_row)
                .optional()
        })
        .await
    }

    pub async fn insert_task(&self, input: TaskInput, next_run: Option<Ts>) -> DbResult<Task> {
        self.call(move |c| {
            let id = new_id();
            let t = now().to_rfc3339();
            c.execute(
                "INSERT INTO tasks (id,agent_id,chat_id,title,prompt,kind,expr,enabled,next_run,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)",
                params![
                    id,
                    input.agent_id,
                    input.chat_id,
                    input.title,
                    input.prompt,
                    input.kind,
                    input.expr,
                    input.enabled,
                    next_run.map(|d| d.to_rfc3339()),
                    t
                ],
            )?;
            c.query_row("SELECT * FROM tasks WHERE id=?1", [id], task_from_row)
        })
        .await
    }

    pub async fn update_task(
        &self,
        id: &str,
        input: TaskInput,
        next_run: Option<Ts>,
    ) -> DbResult<Option<Task>> {
        let id = id.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE tasks SET agent_id=?2,chat_id=?3,title=?4,prompt=?5,kind=?6,expr=?7,enabled=?8,next_run=?9,updated_at=?10 WHERE id=?1",
                params![
                    id,
                    input.agent_id,
                    input.chat_id,
                    input.title,
                    input.prompt,
                    input.kind,
                    input.expr,
                    input.enabled,
                    next_run.map(|d| d.to_rfc3339()),
                    now().to_rfc3339()
                ],
            )?;
            if n == 0 {
                return Ok(None);
            }
            c.query_row("SELECT * FROM tasks WHERE id=?1", [id], task_from_row)
                .optional()
        })
        .await
    }

    pub async fn delete_task(&self, id: &str) -> DbResult<bool> {
        let id = id.to_string();
        self.call(move |c| c.execute("DELETE FROM tasks WHERE id=?1", [id]).map(|n| n > 0))
            .await
    }

    pub async fn due_tasks(&self, at: Ts) -> DbResult<Vec<Task>> {
        self.call(move |c| {
            let mut st = c.prepare(
                "SELECT * FROM tasks WHERE enabled=1 AND next_run IS NOT NULL AND next_run<=?1 ORDER BY next_run",
            )?;
            let rows = st.query_map([at.to_rfc3339()], task_from_row)?;
            rows.collect()
        })
        .await
    }

    pub async fn next_task_time(&self) -> DbResult<Option<Ts>> {
        self.call(|c| {
            c.query_row(
                "SELECT MIN(next_run) FROM tasks WHERE enabled=1 AND next_run IS NOT NULL",
                [],
                |r| r.get::<_, Option<String>>(0),
            )
            .map(ts_opt)
        })
        .await
    }

    pub async fn set_task_next_run(&self, id: &str, next_run: Option<Ts>, enabled: bool) -> DbResult<()> {
        let id = id.to_string();
        self.call(move |c| {
            c.execute(
                "UPDATE tasks SET next_run=?2, enabled=?3, updated_at=?4 WHERE id=?1",
                params![id, next_run.map(|d| d.to_rfc3339()), enabled, now().to_rfc3339()],
            )
            .map(|_| ())
        })
        .await
    }

    pub async fn record_task_run(
        &self,
        id: &str,
        status: &str,
        error: Option<String>,
        chat_id: Option<String>,
    ) -> DbResult<Option<Task>> {
        let id = id.to_string();
        let status = status.to_string();
        self.call(move |c| {
            c.execute(
                "UPDATE tasks SET last_run=?2, last_status=?3, last_error=?4, run_count=run_count+1,
                 chat_id=COALESCE(chat_id, ?5), updated_at=?2 WHERE id=?1",
                params![id, now().to_rfc3339(), status, error, chat_id],
            )?;
            c.query_row("SELECT * FROM tasks WHERE id=?1", [id], task_from_row)
                .optional()
        })
        .await
    }

    // ------------------------------------------------------------------ memory

    pub async fn list_memory(&self) -> DbResult<Vec<MemoryFact>> {
        self.call(|c| {
            let mut st = c.prepare("SELECT id,fact,source,created_at FROM memory ORDER BY created_at")?;
            let rows = st.query_map([], |r| {
                Ok(MemoryFact {
                    id: r.get(0)?,
                    fact: r.get(1)?,
                    source: r.get(2)?,
                    created_at: ts(r.get(3)?),
                })
            })?;
            rows.collect()
        })
        .await
    }

    pub async fn insert_memory(&self, fact: String, source: String) -> DbResult<MemoryFact> {
        self.call(move |c| {
            let m = MemoryFact {
                id: new_id(),
                fact,
                source,
                created_at: now(),
            };
            c.execute(
                "INSERT INTO memory (id,fact,source,created_at) VALUES (?1,?2,?3,?4)",
                params![m.id, m.fact, m.source, m.created_at.to_rfc3339()],
            )?;
            Ok(m)
        })
        .await
    }

    pub async fn delete_memory(&self, id: &str) -> DbResult<bool> {
        let id = id.to_string();
        self.call(move |c| c.execute("DELETE FROM memory WHERE id=?1", [id]).map(|n| n > 0))
            .await
    }

    // ---------------------------------------------------------------- settings

    pub async fn settings(&self) -> DbResult<Value> {
        self.call(|c| {
            let mut st = c.prepare("SELECT key,value FROM settings")?;
            let mut map = serde_json::Map::new();
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (k, v) = row?;
                map.insert(k, serde_json::from_str(&v).unwrap_or(Value::String(v)));
            }
            Ok(Value::Object(map))
        })
        .await
    }

    pub async fn set_setting(&self, key: &str, value: &Value) -> DbResult<()> {
        let key = key.to_string();
        let value = to_json(value);
        self.call(move |c| {
            c.execute(
                "INSERT INTO settings (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            )
            .map(|_| ())
        })
        .await
    }

    // ---------------------------------------------------------------- sessions

    pub async fn insert_session(&self, token_hash: String) -> DbResult<()> {
        self.call(move |c| {
            let t = now().to_rfc3339();
            c.execute(
                "INSERT OR REPLACE INTO sessions (token_hash,created_at,last_seen) VALUES (?1,?2,?2)",
                params![token_hash, t],
            )
            .map(|_| ())
        })
        .await
    }

    pub async fn session_valid(&self, token_hash: String) -> DbResult<bool> {
        self.call(move |c| {
            let n = c.execute(
                "UPDATE sessions SET last_seen=?2 WHERE token_hash=?1",
                params![token_hash, now().to_rfc3339()],
            )?;
            Ok(n > 0)
        })
        .await
    }

    pub async fn delete_session(&self, token_hash: String) -> DbResult<()> {
        self.call(move |c| {
            c.execute("DELETE FROM sessions WHERE token_hash=?1", [token_hash])
                .map(|_| ())
        })
        .await
    }

    // ----------------------------------------------------------------- metrics

    pub async fn metrics(&self, today_start: Ts) -> DbResult<Value> {
        self.call(move |c| {
            let totals = c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(thought_tokens),0)
                 FROM messages WHERE role='agent'",
                [],
                |r| {
                    Ok(json!({
                        "runs": r.get::<_, i64>(0)?,
                        "prompt": r.get::<_, i64>(1)?,
                        "output": r.get::<_, i64>(2)?,
                        "thoughts": r.get::<_, i64>(3)?,
                    }))
                },
            )?;
            let today = c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(prompt_tokens+output_tokens+thought_tokens),0)
                 FROM messages WHERE role='agent' AND created_at>=?1",
                [today_start.to_rfc3339()],
                |r| Ok(json!({ "runs": r.get::<_, i64>(0)?, "tokens": r.get::<_, i64>(1)? })),
            )?;
            let mut st = c.prepare(
                "SELECT agent_id, COUNT(*), COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(output_tokens),0),
                        COALESCE(SUM(thought_tokens),0), COALESCE(AVG(duration_ms),0)
                 FROM messages WHERE role='agent' AND agent_id IS NOT NULL GROUP BY agent_id",
            )?;
            let per_agent: Vec<Value> = st
                .query_map([], |r| {
                    Ok(json!({
                        "agent_id": r.get::<_, String>(0)?,
                        "runs": r.get::<_, i64>(1)?,
                        "prompt": r.get::<_, i64>(2)?,
                        "output": r.get::<_, i64>(3)?,
                        "thoughts": r.get::<_, i64>(4)?,
                        "avg_ms": r.get::<_, f64>(5)?.round() as i64,
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?;
            drop(st);
            let mut st = c.prepare(
                "SELECT ch.id, ch.title, COUNT(m.seq), COALESCE(SUM(m.prompt_tokens+m.output_tokens+m.thought_tokens),0) AS tok
                 FROM chats ch LEFT JOIN messages m ON m.chat_id=ch.id GROUP BY ch.id ORDER BY tok DESC LIMIT 10",
            )?;
            let per_chat: Vec<Value> = st
                .query_map([], |r| {
                    Ok(json!({
                        "chat_id": r.get::<_, String>(0)?,
                        "title": r.get::<_, String>(1)?,
                        "messages": r.get::<_, i64>(2)?,
                        "tokens": r.get::<_, i64>(3)?,
                    }))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(json!({ "totals": totals, "today": today, "per_agent": per_agent, "per_chat": per_chat }))
        })
        .await
    }
}

fn members(c: &Connection, chat_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut st =
        c.prepare_cached("SELECT agent_id FROM chat_members WHERE chat_id=?1 ORDER BY position")?;
    let rows = st.query_map([chat_id], |r| r.get(0))?;
    rows.collect()
}

fn get_chat_sync(c: &Connection, id: &str) -> rusqlite::Result<Option<Chat>> {
    let chat = c
        .query_row(
            "SELECT ch.*,
                (SELECT COUNT(*) FROM messages m WHERE m.chat_id=ch.id) AS cnt,
                (SELECT text FROM messages m WHERE m.chat_id=ch.id AND m.role!='system' ORDER BY seq DESC LIMIT 1) AS last_text
             FROM chats ch WHERE ch.id=?1",
            [id],
            chat_from_row,
        )
        .optional()?;
    match chat {
        Some(mut ch) => {
            ch.agent_ids = members(c, id)?;
            Ok(Some(ch))
        }
        None => Ok(None),
    }
}

fn agent_from_row(r: &Row) -> rusqlite::Result<Agent> {
    Ok(Agent {
        id: r.get("id")?,
        name: r.get("name")?,
        handle: r.get("handle")?,
        role: r.get("role")?,
        instructions: r.get("instructions")?,
        avatar: serde_json::from_str(&r.get::<_, String>("avatar")?).unwrap_or(json!({})),
        mode: r.get("mode")?,
        model: r.get("model")?,
        temperature: r.get::<_, f64>("temperature")? as f32,
        tools: json_vec(r.get("tools")?),
        suggestions: json_vec(r.get("suggestions")?),
        position: r.get("position")?,
        created_at: ts(r.get("created_at")?),
        updated_at: ts(r.get("updated_at")?),
    })
}

fn chat_from_row(r: &Row) -> rusqlite::Result<Chat> {
    let last: Option<String> = r.get("last_text")?;
    Ok(Chat {
        id: r.get("id")?,
        kind: r.get("kind")?,
        title: r.get("title")?,
        reply_mode: r.get("reply_mode")?,
        agent_ids: Vec::new(),
        created_at: ts(r.get("created_at")?),
        updated_at: ts(r.get("updated_at")?),
        preview: crate::models::snippet(&last.unwrap_or_default(), 90),
        message_count: r.get("cnt")?,
    })
}

fn message_from_row(r: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get("id")?,
        seq: r.get("seq")?,
        chat_id: r.get("chat_id")?,
        role: r.get("role")?,
        agent_id: r.get("agent_id")?,
        text: r.get("text")?,
        thoughts: r.get("thoughts")?,
        tools: json_vec::<ToolTrace>(r.get("tools")?),
        attachments: json_vec::<MediaRef>(r.get("attachments")?),
        meta: serde_json::from_str(&r.get::<_, String>("meta")?).unwrap_or(json!({})),
        model: r.get("model")?,
        status: r.get("status")?,
        usage: Usage {
            prompt: r.get("prompt_tokens")?,
            output: r.get("output_tokens")?,
            thoughts: r.get("thought_tokens")?,
        },
        duration_ms: r.get("duration_ms")?,
        created_at: ts(r.get("created_at")?),
    })
}

fn task_from_row(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get("id")?,
        agent_id: r.get("agent_id")?,
        chat_id: r.get("chat_id")?,
        title: r.get("title")?,
        prompt: r.get("prompt")?,
        kind: r.get("kind")?,
        expr: r.get("expr")?,
        enabled: r.get::<_, i64>("enabled")? != 0,
        next_run: ts_opt(r.get("next_run")?),
        last_run: ts_opt(r.get("last_run")?),
        last_status: r.get("last_status")?,
        last_error: r.get("last_error")?,
        run_count: r.get("run_count")?,
        created_at: ts(r.get("created_at")?),
        updated_at: ts(r.get("updated_at")?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent_input(name: &str) -> AgentInput {
        serde_json::from_value(json!({ "name": name, "tools": ["calculate"] })).unwrap()
    }

    #[tokio::test]
    async fn agents_chats_messages_roundtrip() {
        let db = Db::open_memory().unwrap();
        let a = db.insert_agent(agent_input("Аналітик"), "analyst".into()).await.unwrap();
        let b = db.insert_agent(agent_input("Кодер"), "coder".into()).await.unwrap();
        assert_eq!(db.list_agents().await.unwrap().len(), 2);

        let chat = db
            .insert_chat("group".into(), "Команда".into(), "all".into(), vec![a.id.clone(), b.id.clone()])
            .await
            .unwrap();
        assert_eq!(chat.agent_ids, vec![a.id.clone(), b.id.clone()]);

        let m1 = db
            .insert_message(Message::new(&chat.id, "user", None, "привіт команда".into()))
            .await
            .unwrap();
        let mut reply = Message::new(&chat.id, "agent", Some(a.id.clone()), "готово".into());
        reply.usage = Usage { prompt: 100, output: 20, thoughts: 5 };
        db.insert_message(reply).await.unwrap();

        let msgs = db.list_messages(&chat.id, 50).await.unwrap();
        assert_eq!(msgs.len(), 2);
        assert!(msgs[0].seq < msgs[1].seq);

        let found = db.search_messages(&chat.id, "команда").await.unwrap();
        assert_eq!(found, vec![m1.id.clone()]);

        // Truncate everything after the first message (edit flow)
        db.truncate_messages(&chat.id, m1.seq, false).await.unwrap();
        assert_eq!(db.list_messages(&chat.id, 50).await.unwrap().len(), 1);

        let metrics = db.metrics(now() - chrono::Duration::days(1)).await.unwrap();
        assert!(metrics["totals"]["runs"].as_i64().is_some());

        // Deleting an agent cascades membership
        assert!(db.delete_agent(&b.id).await.unwrap());
        let chat = db.get_chat(&chat.id).await.unwrap().unwrap();
        assert_eq!(chat.agent_ids, vec![a.id]);
    }

    #[tokio::test]
    async fn tasks_due_and_sessions() {
        let db = Db::open_memory().unwrap();
        let a = db.insert_agent(agent_input("Бот"), "bot".into()).await.unwrap();
        let input: TaskInput = serde_json::from_value(json!({
            "agent_id": a.id, "title": "Ранок", "prompt": "Звіт", "kind": "interval", "expr": "3600"
        }))
        .unwrap();
        let past = now() - chrono::Duration::minutes(1);
        let task = db.insert_task(input, Some(past)).await.unwrap();
        let due = db.due_tasks(now()).await.unwrap();
        assert_eq!(due.len(), 1);
        db.record_task_run(&task.id, "ok", None, None).await.unwrap();
        assert_eq!(db.get_task(&task.id).await.unwrap().unwrap().run_count, 1);

        db.insert_session("hash1".into()).await.unwrap();
        assert!(db.session_valid("hash1".into()).await.unwrap());
        assert!(!db.session_valid("nope".into()).await.unwrap());
    }
}
