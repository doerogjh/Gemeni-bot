//! Autonomous 24/7 Background Task Scheduler (`tokio` worker).
//!
//! Wakes up automatically when tasks fall due (or immediately on `Notify`), executes the
//! assigned AI teammate without human intervention, writes the output into the teammate's chat,
//! and broadcasts a real-time notification event to connected PWA clients.

use crate::{
    agent_runner::Orchestrator,
    cron::compute_next_run,
    events::ServerEvent,
    models::{now, snippet, Message, Task},
};
use serde_json::json;
use std::time::Duration;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

pub fn spawn_scheduler(orch: Orchestrator, shutdown: CancellationToken) {
    tokio::spawn(async move {
        info!("Фоновий планувальник 24/7 запущено");
        loop {
            if shutdown.is_cancelled() {
                break;
            }

            if let Err(e) = process_due_tasks(&orch, &shutdown).await {
                error!("Помилка циклу планувальника: {}", e);
            }

            let wait_dur = match orch.storage.db.next_task_time().await {
                Ok(Some(next_ts)) => {
                    let diff_ms = (next_ts - now()).num_milliseconds();
                    if diff_ms <= 0 {
                        Duration::from_millis(250)
                    } else {
                        Duration::from_millis((diff_ms as u64).min(60_000))
                    }
                }
                _ => Duration::from_secs(30),
            };

            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = orch.scheduler_notify.notified() => {},
                _ = sleep(wait_dur) => {},
            }
        }
        info!("Фоновий планувальник зупинено");
    });
}

async fn process_due_tasks(orch: &Orchestrator, shutdown: &CancellationToken) -> Result<(), String> {
    let due = orch.storage.db.due_tasks(now()).await?;
    for task in due {
        if shutdown.is_cancelled() {
            break;
        }
        // Advance schedule BEFORE running so an overlapping tick never double-fires
        let next_after = now();
        let (next_run, stay_enabled) = if task.kind == "once" {
            (None, false)
        } else {
            match compute_next_run(&task.kind, &task.expr, next_after, orch.config.timezone) {
                Ok(Some(dt)) => (Some(dt), true),
                Ok(None) => (None, false),
                Err(e) => {
                    warn!("Некоректний розклад задачі {}: {}", task.id, e);
                    (None, false)
                }
            }
        };
        orch.storage
            .db
            .set_task_next_run(&task.id, next_run, stay_enabled)
            .await?;

        let orch_clone = orch.clone();
        let cancel = shutdown.child_token();
        tokio::spawn(async move {
            execute_single_task(&orch_clone, task, cancel).await;
        });
    }
    Ok(())
}

/// Runs a task immediately (used both by the scheduler loop and the manual "Run Now" API).
pub async fn execute_single_task(orch: &Orchestrator, task: Task, cancel: CancellationToken) {
    let Some(agent) = orch.storage.db.get_agent(&task.agent_id).await.ok().flatten() else {
        let _ = orch
            .storage
            .db
            .record_task_run(&task.id, "error", Some("Агента не знайдено".into()), None)
            .await;
        return;
    };

    // Resolve target chat: task's linked chat -> agent's direct chat -> create direct chat
    let chat_id = match &task.chat_id {
        Some(cid) if orch.storage.db.get_chat(cid).await.ok().flatten().is_some() => cid.clone(),
        _ => match orch.storage.db.find_direct_chat(&agent.id).await.ok().flatten() {
            Some(cid) => cid,
            None => match orch
                .storage
                .db
                .insert_chat("direct".into(), agent.name.clone(), "all".into(), vec![agent.id.clone()])
                .await
            {
                Ok(ch) => ch.id,
                Err(e) => {
                    let _ = orch
                        .storage
                        .db
                        .record_task_run(&task.id, "error", Some(e), None)
                        .await;
                    return;
                }
            },
        },
    };

    info!("Виконую автозадачу «{}» для тімейта {}", task.title, agent.name);

    let mut trigger_msg = Message::new(
        &chat_id,
        "task",
        Some(agent.id.clone()),
        format!("⏰ Автозадача «{}»:\n{}", task.title, task.prompt),
    );
    trigger_msg.meta = json!({ "task_id": task.id, "task_title": task.title });
    if let Ok(saved) = orch.storage.db.insert_message(trigger_msg).await {
        orch.hub.emit(ServerEvent::UserMessage {
            chat_id: chat_id.clone(),
            message: saved,
        });
    }

    let _ = orch
        .execute_chat_batch(&chat_id, vec![agent.clone()], None, cancel)
        .await;

    let last_preview = orch
        .storage
        .db
        .list_messages(&chat_id, 1)
        .await
        .ok()
        .and_then(|v| v.into_iter().last())
        .map(|m| snippet(&m.text, 120))
        .unwrap_or_else(|| "Виконано".into());

    if let Ok(Some(updated_task)) = orch
        .storage
        .db
        .record_task_run(&task.id, "ok", None, Some(chat_id.clone()))
        .await
    {
        orch.hub.emit(ServerEvent::TaskNotification {
            task: updated_task,
            chat_id,
            agent_name: agent.name,
            preview: last_preview,
        });
    }
}
