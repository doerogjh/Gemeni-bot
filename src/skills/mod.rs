pub mod math;
pub mod time;
pub mod web_fetch;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, Serialize)]
pub struct SkillInfo {
    pub name: String,
    pub label: String,
    pub description: String,
    pub category: String,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct SkillOutput {
    pub payload: Value,
    pub summary: String,
    pub ok: bool,
}

#[async_trait]
pub trait Skill: Send + Sync {
    fn name(&self) -> &'static str;
    fn label(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn category(&self) -> &'static str;
    fn parameters_schema(&self) -> Value;
    async fn execute(&self, args: Value, http: &reqwest::Client) -> SkillOutput;
}

pub struct SkillRegistry {
    order: Vec<String>,
    skills: HashMap<String, Arc<dyn Skill>>,
}

impl SkillRegistry {
    pub fn with_defaults() -> Self {
        let mut reg = Self {
            order: Vec::new(),
            skills: HashMap::new(),
        };
        reg.register(Arc::new(time::CurrentTimeSkill));
        reg.register(Arc::new(math::CalculatorSkill));
        reg.register(Arc::new(web_fetch::WebFetchSkill));
        reg
    }

    pub fn register(&mut self, skill: Arc<dyn Skill>) {
        let key = skill.name().to_string();
        if !self.skills.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.skills.insert(key, skill);
    }

    pub fn list_info(&self, enabled: bool) -> Vec<SkillInfo> {
        self.order
            .iter()
            .filter_map(|k| self.skills.get(k))
            .map(|s| SkillInfo {
                name: s.name().to_string(),
                label: s.label().to_string(),
                description: s.description().to_string(),
                category: s.category().to_string(),
                enabled,
            })
            .collect()
    }

    pub fn gemini_tools_json(&self) -> Value {
        let declarations: Vec<Value> = self
            .order
            .iter()
            .filter_map(|k| self.skills.get(k))
            .map(|s| {
                json!({
                    "name": s.name(),
                    "description": s.description(),
                    "parameters": s.parameters_schema()
                })
            })
            .collect();

        json!([{
            "function_declarations": declarations
        }])
    }

    pub async fn execute(&self, name: &str, args: Value, http: &reqwest::Client) -> SkillOutput {
        match self.skills.get(name) {
            Some(skill) => skill.execute(args, http).await,
            None => SkillOutput {
                payload: json!({ "error": format!("Невідомий скіл: {}", name) }),
                summary: format!("Скіл '{}' не знайдено", name),
                ok: false,
            },
        }
    }
}
