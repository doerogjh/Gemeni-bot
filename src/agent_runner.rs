//! Multi-agent orchestrator:
//! * Selects responding teammates (`@handle` mentions, explicit targets, `all` parallel vs `lead`).
//! * Runs multiple teammates concurrently in group chats (`tokio::task::JoinSet`).
//! * Executes inter-agent delegations (`delegate_to_agent`) so bots actually collaborate in chat.

use crate::{
    config::Config,
    events::{EventHub, ServerEvent},
    gemini::{build_gemini_contents, build_system_instruction, run_agent_stream, ResolvedMode, RunError},
    models::{new_id, Agent, Chat, Message, Usage},
    storage::Storage,
    tools::ToolContext,
};
use serde_json::json;
use std::{collections::HashMap, sync::Arc};
use tokio::{sync::Notify, task::JoinSet};
use tokio_util::sync::CancellationToken;

const MAX_DELEGATION_DEPTH: usize = 3;

#[derive(Clone)]
pub struct Orchestrator {
    pub config: Arc<Config>,
    pub storage: Storage,
    pub http: reqwest::Client,
    pub hub: EventHub,
    pub scheduler_notify: Arc<Notify>,
}

impl Orchestrator {
    /// Determines which agents in `chat` should respond to `user_text`.
    pub fn select_responders(
        chat: &Chat,
        all_agents: &[Agent],
        user_text: &str,
        explicit_ids: &[String],
    ) -> Vec<Agent> {
        let members: Vec<Agent> = chat
            .agent_ids
            .iter()
            .filter_map(|id| all_agents.iter().find(|a| &a.id == id).cloned())
            .collect();

        if !explicit_ids.is_empty() {
            let picked: Vec<Agent> = explicit_ids
                .iter()
                .filter_map(|id| all_agents.iter().find(|a| &a.id == id).cloned())
                .collect();
            if !picked.is_empty() {
                return picked;
            }
        }

        // Check `@handle` or `@Name` mentions inside the user's message
        let lower = user_text.to_lowercase();
        let mentioned: Vec<Agent> = members
            .iter()
            .filter(|a| {
                lower.contains(&format!("@{}", a.handle.to_lowercase()))
                    || lower.contains(&format!("@{}", a.name.to_lowercase()))
            })
            .cloned()
            .collect();
        if !mentioned.is_empty() {
            return mentioned;
        }

        if chat.kind == "group" && chat.reply_mode == "lead" {
            return members.into_iter().take(1).collect();
        }

        if !members.is_empty() {
            return members;
        }

        all_agents.iter().take(1).cloned().collect()
    }

    /// Runs a turn in `chat_id` for the chosen agents (in parallel) and processes any inter-agent
    /// delegations up to `MAX_DELEGATION_DEPTH` rounds.
    pub async fn execute_chat_batch(
        &self,
        chat_id: &str,
        initial_agents: Vec<Agent>,
        mode_override: Option<String>,
        parent_cancel: CancellationToken,
    ) -> Usage {
        let mut total_usage = Usage::default();
        let mut queue: Vec<(Agent, Option<String>)> =
            initial_agents.into_iter().map(|a| (a, None)).collect();

        for _depth in 0..=MAX_DELEGATION_DEPTH {
            if queue.is_empty() || parent_cancel.is_cancelled() {
                break;
            }

            let all_agents = self.storage.db.list_agents().await.unwrap_or_default();
            let memories = self.storage.db.list_memory().await.unwrap_or_default();
            let agent_names: HashMap<String, (String, String)> = all_agents
                .iter()
                .map(|a| (a.id.clone(), (a.name.clone(), a.handle.clone())))
                .collect();

            let mut set = JoinSet::new();
            for (agent, delegated_note) in std::mem::take(&mut queue) {
                let orch = self.clone();
                let cid = chat_id.to_string();
                let mode_ov = mode_override.clone();
                let teammates = all_agents.clone();
                let mems = memories.clone();
                let names = agent_names.clone();
                let child_cancel = parent_cancel.child_token();

                set.spawn(async move {
                    orch.run_single_agent(
                        &cid,
                        agent,
                        mode_ov.as_deref(),
                        delegated_note,
                        &teammates,
                        &mems,
                        &names,
                        child_cancel,
                    )
                    .await
                });
            }

            let mut next_delegations: Vec<(String, String, String)> = Vec::new();
            while let Some(joined) = set.join_next().await {
                if let Ok((usage, from_name, delegs)) = joined {
                    total_usage.add(&usage);
                    for (target_ref, task_text) in delegs {
                        next_delegations.push((from_name.clone(), target_ref, task_text));
                    }
                }
            }

            if next_delegations.is_empty() || parent_cancel.is_cancelled() {
                break;
            }

            // Resolve delegated teammates for the follow-up collaboration round
            for (from_name, target_ref, task_text) in next_delegations {
                let key = target_ref.trim().trim_start_matches('@').to_lowercase();
                if let Some(target_agent) = all_agents.iter().find(|a| {
                    a.handle.to_lowercase() == key
                        || a.name.to_lowercase() == key
                        || a.id == target_ref
                }) {
                    let note = format!(
                        "[Підзадача від тімейта {}]: {}",
                        from_name, task_text
                    );
                    queue.push((target_agent.clone(), Some(note)));
                }
            }
        }

        self.hub.emit(ServerEvent::BatchComplete {
            chat_id: chat_id.to_string(),
            usage: total_usage.clone(),
        });
        total_usage
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_single_agent(
        &self,
        chat_id: &str,
        agent: Agent,
        mode_override: Option<&str>,
        delegated_prompt: Option<String>,
        teammates: &[Agent],
        memories: &[crate::models::MemoryFact],
        agent_names: &HashMap<String, (String, String)>,
        cancel: CancellationToken,
    ) -> (Usage, String, Vec<(String, String)>) {
        let run_id = new_id();
        let mode = ResolvedMode::resolve(mode_override, &agent, &self.config);

        self.hub.register_run(&run_id, chat_id, cancel.clone());
        self.hub.emit(ServerEvent::RunStart {
            run_id: run_id.clone(),
            chat_id: chat_id.to_string(),
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            mode: mode.id.clone(),
        });

        let history = self
            .storage
            .db
            .list_messages(chat_id, self.config.max_history_messages)
            .await
            .unwrap_or_default();

        let mut contents = build_gemini_contents(
            &history,
            &agent.id,
            agent_names,
            &self.storage,
            self.config.max_history_messages,
        )
        .await;

        if let Some(extra) = delegated_prompt {
            contents.push(json!({
                "role": "user",
                "parts": [{ "text": extra }]
            }));
        }

        if contents.is_empty() {
            contents.push(json!({
                "role": "user",
                "parts": [{ "text": "Привіт!" }]
            }));
        }

        let shared_ws = self.config.workspaces_dir().join("shared");
        let _ = std::fs::create_dir_all(&shared_ws);

        let tool_ctx = ToolContext {
            config: self.config.clone(),
            storage: self.storage.clone(),
            http: self.http.clone(),
            scheduler_notify: self.scheduler_notify.clone(),
            agent_id: agent.id.clone(),
            chat_id: chat_id.to_string(),
            workspace_dir: shared_ws,
        };

        let sys = build_system_instruction(&agent, teammates, memories);

        let res = run_agent_stream(
            &run_id,
            &agent,
            &mode,
            &sys,
            contents,
            &tool_ctx,
            &self.hub,
            &cancel,
        )
        .await;

        self.hub.finish_run(&run_id);

        match res {
            Ok(out) => {
                let mut msg =
                    Message::new(chat_id, "agent", Some(agent.id.clone()), out.text.clone());
                msg.thoughts = out.thoughts;
                msg.tools = out.tools;
                msg.model = Some(out.model);
                msg.status = "done".into();
                msg.usage = out.usage.clone();
                msg.duration_ms = out.duration_ms;

                if let Ok(saved) = self.storage.db.insert_message(msg).await {
                    self.hub.emit(ServerEvent::RunDone {
                        run_id,
                        chat_id: chat_id.to_string(),
                        agent_id: agent.id.clone(),
                        message: saved,
                    });
                }
                (out.usage, agent.name, out.delegations)
            }
            Err(RunError::Cancelled(partial)) => {
                let text = if partial.text.trim().is_empty() {
                    "_Генерацію зупинено користувачем._".to_string()
                } else {
                    partial.text
                };
                let mut msg = Message::new(chat_id, "agent", Some(agent.id.clone()), text);
                msg.thoughts = partial.thoughts;
                msg.tools = partial.tools;
                msg.model = Some(partial.model);
                msg.status = "cancelled".into();
                msg.usage = partial.usage.clone();
                msg.duration_ms = partial.duration_ms;

                if let Ok(saved) = self.storage.db.insert_message(msg).await {
                    self.hub.emit(ServerEvent::RunDone {
                        run_id,
                        chat_id: chat_id.to_string(),
                        agent_id: agent.id.clone(),
                        message: saved,
                    });
                }
                (partial.usage, agent.name, Vec::new())
            }
            Err(RunError::Failed(err_msg)) => {
                self.hub.emit(ServerEvent::RunError {
                    run_id,
                    chat_id: chat_id.to_string(),
                    agent_id: agent.id.clone(),
                    error: err_msg.clone(),
                });
                let mut msg = Message::new(chat_id, "agent", Some(agent.id.clone()), err_msg);
                msg.status = "error".into();
                let _ = self.storage.db.insert_message(msg).await;
                (Usage::default(), agent.name, Vec::new())
            }
        }
    }
}
