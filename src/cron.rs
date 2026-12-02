//! Cron, interval and one-shot schedule parser & next-occurrence calculator.
//!
//! Supports:
//! * `once`: RFC3339 timestamp (`2026-12-02T09:00:00Z`) or relative offset (`+15m`, `+2h`, `+30s`, `+1d`)
//! * `interval`: seconds (`300`) or human suffix (`30s`, `15m`, `2h`, `1d`)
//! * `cron`: standard 5-field expression `minute hour day_of_month month day_of_week`
//!   supporting `*`, `*/step`, `a-b`, `a-b/step`, and comma lists `1,15,30`.

use crate::models::Ts;
use chrono::{Datelike, Duration, TimeZone, Timelike, Utc};
use chrono_tz::Tz;

/// Computes the next fire timestamp strictly after `after` for a schedule.
pub fn compute_next_run(kind: &str, expr: &str, after: Ts, tz: Tz) -> Result<Option<Ts>, String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return Err("порожній вираз розкладу".into());
    }

    match kind {
        "once" => {
            if let Some(rel) = trimmed.strip_prefix('+') {
                let secs = parse_duration_secs(rel)?;
                Ok(Some(after + Duration::seconds(secs)))
            } else {
                let dt = chrono::DateTime::parse_from_rfc3339(trimmed)
                    .map(|d| d.with_timezone(&Utc))
                    .or_else(|_| {
                        chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M")
                            .or_else(|_| {
                                chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M")
                            })
                            .map_err(|e| e.to_string())
                            .and_then(|naive| {
                                tz.from_local_datetime(&naive)
                                    .earliest()
                                    .map(|z| z.with_timezone(&Utc))
                                    .ok_or_else(|| "некоректний локальний час".to_string())
                            })
                    })
                    .map_err(|_| {
                        format!(
                            "невірна дата для разової задачі '{}' (очікується RFC3339, YYYY-MM-DDTHH:MM або +15m)",
                            trimmed
                        )
                    })?;
                if dt <= after {
                    Ok(None)
                } else {
                    Ok(Some(dt))
                }
            }
        }
        "interval" => {
            let secs = parse_duration_secs(trimmed)?;
            if secs < 10 {
                return Err("мінімальний інтервал — 10 секунд".into());
            }
            Ok(Some(after + Duration::seconds(secs)))
        }
        "cron" => {
            let spec = CronSpec::parse(trimmed)?;
            spec.next_after(after, tz).map(Some)
        }
        other => Err(format!("невідомий тип розкладу '{}'", other)),
    }
}

pub fn parse_duration_secs(raw: &str) -> Result<i64, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("порожня тривалість".into());
    }
    let (num_part, mul) = if let Some(n) = s.strip_suffix('s') {
        (n, 1_i64)
    } else if let Some(n) = s.strip_suffix('m') {
        (n, 60)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, 3600)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, 86_400)
    } else {
        (s.as_str(), 1)
    };
    let n: i64 = num_part
        .trim()
        .parse()
        .map_err(|_| format!("невірне число у тривалості '{}'", raw))?;
    if n <= 0 {
        return Err("тривалість має бути додатною".into());
    }
    n.checked_mul(mul)
        .ok_or_else(|| "переповнення тривалості".into())
}

#[derive(Clone, Debug)]
pub struct CronSpec {
    minutes: [bool; 60],
    hours: [bool; 24],
    dom: [bool; 32], // 1..=31
    months: [bool; 13], // 1..=12
    dow: [bool; 7], // 0=Sun .. 6=Sat
}

impl CronSpec {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(format!(
                "cron-вираз має містити 5 полів (хв год день місяць день_тижня), отримано {}",
                parts.len()
            ));
        }

        let mut minutes = [false; 60];
        let mut hours = [false; 24];
        let mut dom = [false; 32];
        let mut months = [false; 13];
        let mut dow = [false; 7];

        fill_field(parts[0], 0, 59, false, &mut minutes)?;
        fill_field(parts[1], 0, 23, false, &mut hours)?;
        fill_field(parts[2], 1, 31, false, &mut dom)?;
        fill_field(parts[3], 1, 12, false, &mut months)?;
        fill_field(parts[4], 0, 7, true, &mut dow)?;

        Ok(Self {
            minutes,
            hours,
            dom,
            months,
            dow,
        })
    }

    pub fn next_after(&self, after: Ts, tz: Tz) -> Result<Ts, String> {
        // Start from the next whole minute
        let start_utc = after
            .with_second(0)
            .and_then(|d| d.with_nanosecond(0))
            .unwrap_or(after)
            + Duration::minutes(1);

        let mut cur = start_utc.with_timezone(&tz);
        // Search up to 366 days ahead (max ~527,040 iterations, typically < 1000)
        for _ in 0..(366 * 24 * 60) {
            let m = cur.month() as usize;
            if !self.months[m] {
                // Jump to next month day 1 00:00
                let (ny, nm) = if m == 12 {
                    (cur.year() + 1, 1)
                } else {
                    (cur.year(), (m + 1) as u32)
                };
                if let Some(next_m) = chrono::NaiveDate::from_ymd_opt(ny, nm, 1)
                    .and_then(|d| d.and_hms_opt(0, 0, 0))
                    .and_then(|nd| tz.from_local_datetime(&nd).earliest())
                {
                    cur = next_m;
                    continue;
                }
            }

            let d = cur.day() as usize;
            let w = cur.weekday().num_days_from_sunday() as usize;
            if !self.dom[d] || !self.dow[w] {
                let next_day = (cur + Duration::days(1))
                    .date_naive()
                    .and_hms_opt(0, 0, 0)
                    .and_then(|nd| tz.from_local_datetime(&nd).earliest());
                if let Some(nd) = next_day {
                    cur = nd;
                    continue;
                }
            }

            let h = cur.hour() as usize;
            if !self.hours[h] {
                cur = (cur + Duration::hours(1))
                    .with_minute(0)
                    .unwrap_or(cur + Duration::hours(1));
                continue;
            }

            let min = cur.minute() as usize;
            if self.minutes[min] {
                return Ok(cur.with_timezone(&Utc));
            }
            cur += Duration::minutes(1);
        }

        Err("не вдалося знайти наступну дату для cron-виразу в межах року".into())
    }
}

fn fill_field(
    raw: &str,
    min: usize,
    max: usize,
    sunday_7: bool,
    out: &mut [bool],
) -> Result<(), String> {
    for item in raw.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err("порожній елемент у cron-полі".into());
        }
        let (range_part, step) = if let Some((r, st)) = item.split_once('/') {
            let step: usize = st
                .parse()
                .map_err(|_| format!("невірний крок '{}' у cron", st))?;
            if step == 0 {
                return Err("крок у cron не може дорівнювати 0".into());
            }
            (r, step)
        } else {
            (item, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let s: usize = a
                .parse()
                .map_err(|_| format!("невірне число '{}' у cron", a))?;
            let e: usize = b
                .parse()
                .map_err(|_| format!("невірне число '{}' у cron", b))?;
            if s < min || e > max || s > e {
                return Err(format!("діапазон {}-{} виходить за межі {}..={}", s, e, min, max));
            }
            (s, e)
        } else {
            let v: usize = range_part
                .parse()
                .map_err(|_| format!("невірне значення '{}' у cron", range_part))?;
            if v < min || v > max {
                return Err(format!("значення {} виходить за межі {}..={}", v, min, max));
            }
            if item.contains('/') {
                (v, max)
            } else {
                (v, v)
            }
        };

        let mut cur = start;
        while cur <= end {
            let idx = if sunday_7 && cur == 7 { 0 } else { cur };
            if idx < out.len() {
                out[idx] = true;
            }
            cur += step;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cron_every_15_minutes() {
        let base = Utc.with_ymd_and_hms(2026, 12, 1, 10, 7, 30).unwrap();
        let next = compute_next_run("cron", "*/15 * * * *", base, chrono_tz::UTC)
            .unwrap()
            .unwrap();
        assert_eq!(next, Utc.with_ymd_and_hms(2026, 12, 1, 10, 15, 0).unwrap());
    }

    #[test]
    fn cron_daily_morning_kyiv() {
        // 2026-12-01 in Kyiv is UTC+2 -> 09:00 Kyiv == 07:00 UTC
        let base = Utc.with_ymd_and_hms(2026, 12, 1, 6, 30, 0).unwrap();
        let next = compute_next_run("cron", "0 9 * * *", base, chrono_tz::Europe::Kyiv)
            .unwrap()
            .unwrap();
        assert_eq!(next, Utc.with_ymd_and_hms(2026, 12, 1, 7, 0, 0).unwrap());
    }

    #[test]
    fn interval_and_once_parsing() {
        let base = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let next_i = compute_next_run("interval", "5m", base, chrono_tz::UTC)
            .unwrap()
            .unwrap();
        assert_eq!(next_i, base + Duration::minutes(5));

        let next_once = compute_next_run("once", "+2h", base, chrono_tz::UTC)
            .unwrap()
            .unwrap();
        assert_eq!(next_once, base + Duration::hours(2));

        assert!(compute_next_run("interval", "3s", base, chrono_tz::UTC).is_err());
        assert!(CronSpec::parse("bad cron").is_err());
    }
}
