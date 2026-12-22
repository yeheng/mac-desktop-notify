//! 定时探针：按计划跑用户脚本。
//!
//! 「探针」= 定时去问一句「现在怎么样了」。比如每 5 分钟查一次 CI 状态，
//! 有变化就推一条通知。脚本自己决定推不推——`notify.push` 走的是同一条
//! 投递路径，所以定时推的通知和手动推的没有区别。
//!
//! 计划写在 `settings.json` 的 `schedules` 里：
//!
//! ```json
//! [{ "name": "ci", "script": "ci-status", "everyMinutes": 5, "args": { "repo": "app" } }]
//! ```
//!
//! 两种节奏：`everyMinutes`（每隔 N 分钟）与 `at`（每天的 `HH:MM`）。
//! `at` 跨午夜也算（`23:30` 到 `00:30` 睡一小时）。

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::now_secs;

/// 计划的上限。太多计划 = 一堆定时器抢 CPU。
pub const MAX_SCHEDULES: usize = 16;
/// `everyMinutes` 的下限。一分钟一次是下限，再密就成轮询了。
pub const MIN_EVERY_MINUTES: u32 = 1;
/// `everyMinutes` 的上限（一天一次）。
pub const MAX_EVERY_MINUTES: u32 = 24 * 60;

/// 一条计划。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    /// 计划名。给人看的。
    #[serde(default)]
    pub name: String,
    /// 脚本名（脚本目录里的 `.js`）。
    pub script: String,
    /// 每隔 N 分钟跑一次。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_minutes: Option<u32>,
    /// 每天的 `HH:MM`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// 传给脚本的 `input`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    /// 脚本失败时推一条诊断通知（默认开——静默失败等于没跑）。
    #[serde(default = "default_true")]
    pub notify_on_failure: bool,
}

fn default_true() -> bool {
    true
}

/// 节奏。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    /// 每隔 N 分钟。
    Every(Duration),
    /// 每天的某个钟点。
    Daily(u32),
}

impl Schedule {
    /// 这条计划的节奏。`everyMinutes` 优先；两者都没有就是「不跑」。
    pub fn cadence(&self) -> Option<Cadence> {
        if let Some(minutes) = self.every_minutes {
            let minutes = minutes.clamp(MIN_EVERY_MINUTES, MAX_EVERY_MINUTES);
            return Some(Cadence::Every(Duration::from_secs(minutes as u64 * 60)));
        }
        if let Some(at) = &self.at {
            return parse_clock(at).map(Cadence::Daily);
        }
        None
    }

    /// 计划是否可用（脚本名得像脚本名）。
    pub fn is_valid(&self) -> bool {
        crate::model::valid_script(self.script.trim()) && self.cadence().is_some()
    }

    /// 传给脚本的 `input`。
    pub fn input(&self) -> Value {
        let mut input = serde_json::json!({
            "schedule": self.name,
            "script": self.script,
        });
        if let Some(args) = &self.args {
            input["args"] = args.clone();
        }
        input
    }
}

/// `HH:MM` → 当天的分钟数。写坏了返回 `None`。
pub fn parse_clock(raw: &str) -> Option<u32> {
    let (hour, minute) = raw.trim().split_once(':')?;
    let hour: u32 = hour.trim().parse().ok()?;
    let minute: u32 = minute.trim().parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// 下一次「每天 HH:MM」离现在还有多少秒。
///
/// 现在 10:00、目标是 09:00 → 已经过了，要等明天（约 23 小时）。
/// 现在 10:00、目标是 11:00 → 约 1 小时。
pub fn seconds_until_daily(target_minute: u32, now_minute: u32) -> Duration {
    let target = target_minute.min(24 * 60 - 1);
    let now = now_minute.min(24 * 60 - 1);
    let delta = if target > now {
        // 今天还没到。
        target - now
    } else {
        // 今天已经过了（或者就是这一分钟）：等下一个同样的钟点。
        24 * 60 - now + target
    };
    Duration::from_secs(delta as u64 * 60)
}

/// 计划表的运行时状态：每条计划的下次触发时刻。
#[derive(Clone, Debug, Default)]
pub struct Scheduler {
    next: Vec<(String, std::time::Instant)>,
}

impl Scheduler {
    /// 把配置里的计划装进来。已有的（同名）保留原来的下次触发时刻——
    /// 改配置不该让所有计划立刻重跑一遍。
    pub fn sync(&mut self, schedules: &[Schedule], now: std::time::Instant, local_minute: u32) {
        let mut next = Vec::new();
        for schedule in schedules.iter().take(MAX_SCHEDULES) {
            if !schedule.is_valid() {
                continue;
            }
            // 同名的沿用旧时刻。
            if let Some((_, at)) = self.next.iter().find(|(name, _)| name == &schedule.name) {
                next.push((schedule.name.clone(), *at));
                continue;
            }
            let delay = match schedule.cadence() {
                Some(Cadence::Every(interval)) => interval,
                Some(Cadence::Daily(minute)) => seconds_until_daily(minute, local_minute),
                None => continue,
            };
            next.push((schedule.name.clone(), now + delay));
        }
        self.next = next;
    }

    /// 到点的计划（按顺序）。跑完由 [`Scheduler::reschedule`] 重新排。
    pub fn due(&self, now: std::time::Instant) -> Vec<String> {
        self.next
            .iter()
            .filter(|(_, at)| *at <= now)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// 跑完之后重新排下一次。
    pub fn reschedule(&mut self, name: &str, now: std::time::Instant, local_minute: u32) {
        let Some((_, at)) = self.next.iter_mut().find(|(key, _)| key == name) else {
            return;
        };
        *at = now + Duration::from_secs(60);
        let _ = local_minute;
    }

    /// 排下一次（隔 N 分钟或下一个钟点）。
    pub fn schedule_next(
        &mut self,
        name: &str,
        schedule: &Schedule,
        now: std::time::Instant,
        local_minute: u32,
    ) {
        let delay = match schedule.cadence() {
            Some(Cadence::Every(interval)) => interval,
            Some(Cadence::Daily(minute)) => seconds_until_daily(minute, local_minute),
            None => return,
        };
        match self.next.iter_mut().find(|(key, _)| key == name) {
            Some((_, at)) => *at = now + delay,
            None => self.next.push((name.to_owned(), now + delay)),
        }
    }

    /// 有没有排着的计划（时钟要不要继续跑）。
    pub fn is_active(&self) -> bool {
        !self.next.is_empty()
    }

    /// 计划名与下次触发时刻（面板显示用）。
    pub fn entries(&self) -> Vec<(String, std::time::Instant)> {
        self.next.clone()
    }
}

/// 现在这一分钟在一天里的位置（本地时间）。
pub fn local_minute() -> u32 {
    crate::timefmt::local_minute_of_day()
}

/// 计划表的默认输入（给脚本）。
pub fn default_input(schedule: &Schedule) -> Value {
    schedule.input()
}

/// Unix 秒（诊断卡上写「上次跑过」用）。
pub fn now_epoch() -> f64 {
    now_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_prefers_every_minutes() {
        let schedule = Schedule {
            name: "s".into(),
            script: "ci".into(),
            every_minutes: Some(5),
            at: Some("10:00".into()),
            args: None,
            notify_on_failure: true,
        };
        assert_eq!(
            schedule.cadence(),
            Some(Cadence::Every(Duration::from_secs(300)))
        );
        assert!(schedule.is_valid());
    }

    #[test]
    fn daily_cadence_needs_a_well_formed_clock() {
        let mut schedule = Schedule {
            name: "s".into(),
            script: "ci".into(),
            every_minutes: None,
            at: Some("09:30".into()),
            args: None,
            notify_on_failure: true,
        };
        assert_eq!(schedule.cadence(), Some(Cadence::Daily(9 * 60 + 30)));
        schedule.at = Some("九点半".into());
        assert_eq!(schedule.cadence(), None);
        assert!(!schedule.is_valid());
    }

    #[test]
    fn every_minutes_is_clamped() {
        let mut schedule = Schedule {
            name: "s".into(),
            script: "ci".into(),
            every_minutes: Some(0),
            at: None,
            args: None,
            notify_on_failure: true,
        };
        assert_eq!(
            schedule.cadence(),
            Some(Cadence::Every(Duration::from_secs(60))),
            "0 分钟按 1 分钟算"
        );
        schedule.every_minutes = Some(100_000);
        assert_eq!(
            schedule.cadence(),
            Some(Cadence::Every(Duration::from_secs(
                MAX_EVERY_MINUTES as u64 * 60
            )))
        );
    }

    #[test]
    fn daily_seconds_wrap_to_tomorrow() {
        // 现在 10:00（600 分钟），目标 09:00（540）→ 已经过了，等明天。
        assert_eq!(
            seconds_until_daily(540, 600),
            Duration::from_secs(23 * 3600),
            "差 23 小时"
        );
        // 目标 11:00（660）→ 还有 1 小时。
        assert_eq!(seconds_until_daily(660, 600), Duration::from_secs(3600));
        // 目标就是这一分钟 → 24 小时后。
        assert_eq!(
            seconds_until_daily(600, 600),
            Duration::from_secs(24 * 3600)
        );
    }

    #[test]
    fn the_scheduler_fires_and_reschedules() {
        let now = std::time::Instant::now();
        let mut scheduler = Scheduler::default();
        let schedule = Schedule {
            name: "ci".into(),
            script: "ci-status".into(),
            every_minutes: Some(1),
            at: None,
            args: Some(serde_json::json!({"repo": "app"})),
            notify_on_failure: true,
        };
        scheduler.sync(std::slice::from_ref(&schedule), now, 600);
        assert!(scheduler.is_active());
        assert!(scheduler.due(now).is_empty(), "还没到点");

        let later = now + Duration::from_secs(61);
        assert_eq!(scheduler.due(later), ["ci"]);
        scheduler.schedule_next("ci", &schedule, later, 601);
        assert!(scheduler.due(later).is_empty(), "排过下一次就不该再到期");
    }

    #[test]
    fn syncing_keeps_the_next_run_of_untouched_schedules() {
        let now = std::time::Instant::now();
        let mut scheduler = Scheduler::default();
        let schedule = Schedule {
            name: "ci".into(),
            script: "ci-status".into(),
            every_minutes: Some(10),
            at: None,
            args: None,
            notify_on_failure: true,
        };
        scheduler.sync(std::slice::from_ref(&schedule), now, 600);
        let first = scheduler.entries()[0].1;

        // 同名同配置：时刻不变（改配置不该让计划立刻重跑）。
        scheduler.sync(&[schedule], now + Duration::from_secs(5), 600);
        assert_eq!(scheduler.entries()[0].1, first);
    }

    #[test]
    fn invalid_schedules_are_not_scheduled() {
        let now = std::time::Instant::now();
        let mut scheduler = Scheduler::default();
        scheduler.sync(
            &[
                Schedule {
                    name: "bad script".into(),
                    script: "../evil".into(),
                    every_minutes: Some(1),
                    at: None,
                    args: None,
                    notify_on_failure: true,
                },
                Schedule {
                    name: "no cadence".into(),
                    script: "ci".into(),
                    every_minutes: None,
                    at: None,
                    args: None,
                    notify_on_failure: true,
                },
            ],
            now,
            600,
        );
        assert!(!scheduler.is_active(), "两条都不该排上");
    }

    #[test]
    fn the_input_carries_the_name_and_the_args() {
        let schedule = Schedule {
            name: "ci".into(),
            script: "ci-status".into(),
            every_minutes: Some(5),
            at: None,
            args: Some(serde_json::json!({"repo": "app"})),
            notify_on_failure: true,
        };
        let input = schedule.input();
        assert_eq!(input["schedule"], "ci");
        assert_eq!(input["script"], "ci-status");
        assert_eq!(input["args"]["repo"], "app");
    }
}
