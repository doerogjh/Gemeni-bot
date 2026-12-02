//! Real-time event bus and active-run cancellation registry.

use crate::models::{Message, Task, Usage};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    UserMessage {
        chat_id: String,
        message: Message,
    },
    RunStart {
        run_id: String,
        chat_id: String,
        agent_id: String,
        agent_name: String,
        mode: String,
    },
    Thought {
        run_id: String,
        chat_id: String,
        agent_id: String,
        delta: String,
    },
    Delta {
        run_id: String,
        chat_id: String,
        agent_id: String,
        delta: String,
    },
    ToolStart {
        run_id: String,
        chat_id: String,
        agent_id: String,
        call_id: String,
        name: String,
        args: Value,
    },
    ToolDone {
        run_id: String,
        chat_id: String,
        agent_id: String,
        call_id: String,
        name: String,
        ok: bool,
        summary: String,
    },
    RunDone {
        run_id: String,
        chat_id: String,
        agent_id: String,
        message: Message,
    },
    RunError {
        run_id: String,
        chat_id: String,
        agent_id: String,
        error: String,
    },
    TaskNotification {
        task: Task,
        chat_id: String,
        agent_name: String,
        preview: String,
    },
    BatchComplete {
        chat_id: String,
        usage: Usage,
    },
}

#[derive(Clone)]
pub struct EventHub {
    tx: broadcast::Sender<ServerEvent>,
    runs: Arc<Mutex<HashMap<String, (String, CancellationToken)>>>,
}

impl EventHub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(512);
        Self {
            tx,
            runs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.tx.subscribe()
    }

    pub fn emit(&self, ev: ServerEvent) {
        let _ = self.tx.send(ev);
    }

    pub fn register_run(&self, run_id: &str, chat_id: &str, token: CancellationToken) {
        let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(run_id.to_string(), (chat_id.to_string(), token));
    }

    pub fn finish_run(&self, run_id: &str) {
        let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(run_id);
    }

    /// Cancels all active runs in a given chat (or a specific run_id). Returns number of cancelled runs.
    pub fn cancel_chat(&self, chat_id: &str, run_id: Option<&str>) -> usize {
        let guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let mut count = 0;
        for (rid, (cid, tok)) in guard.iter() {
            let matched = match run_id {
                Some(target) => rid == target,
                None => cid == chat_id,
            };
            if matched && !tok.is_cancelled() {
                tok.cancel();
                count += 1;
            }
        }
        count
    }

    pub fn active_runs_for_chat(&self, chat_id: &str) -> usize {
        let guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().filter(|(cid, _)| cid == chat_id).count()
    }
}
