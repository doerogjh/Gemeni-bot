use crate::skills::{Skill, SkillOutput};
use async_trait::async_trait;
use chrono::{FixedOffset, Utc};
use serde_json::{json, Value};

pub struct CurrentTimeSkill;

#[async_trait]
impl Skill for CurrentTimeSkill {
    fn name(&self) -> &'static str {
        "get_current_time"
    }

    fn label(&self) -> &'static str {
        "Час і дата"
    }

    fn description(&self) -> &'static str {
        "Повертає точний поточний час, дату, день тижня та Unix timestamp. Можна вказати зсув часового поясу в годинах (наприклад 2 для Києва/зими або 3 для літа, -5 для Нью-Йорка) або 0 для UTC."
    }

    fn category(&self) -> &'static str {
        "Система"
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "OBJECT",
            "properties": {
                "utc_offset_hours": {
                    "type": "NUMBER",
                    "description": "Зсув від UTC у годинах, наприклад 2, 3, -5, 0 (за замовчуванням 0 — UTC)"
                },
                "timezone_label": {
                    "type": "STRING",
                    "description": "Необов'язкова назва часової зони для підпису (наприклад Europe/Kyiv)"
                }
            }
        })
    }

    async fn execute(&self, args: Value, _http: &reqwest::Client) -> SkillOutput {
        let offset_hours = args
            .get("utc_offset_hours")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .clamp(-12.0, 14.0);

        let offset_secs = (offset_hours * 3600.0).round() as i32;
        let tz_label = args
            .get("timezone_label")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if offset_secs == 0 {
                    "UTC".to_string()
                } else {
                    format!("UTC{:+.1}", offset_hours)
                        .trim_end_matches(".0")
                        .to_string()
                }
            });

        let now_utc = Utc::now();
        let fixed = FixedOffset::east_opt(offset_secs)
            .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
        let local = now_utc.with_timezone(&fixed);

        let formatted = local.format("%Y-%m-%d %H:%M:%S").to_string();
        let weekday = local.format("%A").to_string();

        SkillOutput {
            payload: json!({
                "datetime": formatted,
                "iso8601": local.to_rfc3339(),
                "weekday": weekday,
                "timezone": tz_label,
                "unix_timestamp": now_utc.timestamp()
            }),
            summary: format!("{} ({})", formatted, tz_label),
            ok: true,
        }
    }
}
