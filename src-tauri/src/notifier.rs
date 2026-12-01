//! AppNotifier：actor 的 IO 出口——状态广播、窗口上下屏、提示音、设置生效。
//! 与状态机解耦（NullNotifier 供测试），对应 Swift 侧 presenter + 事件投影。

use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Emitter};

use crate::history::NotificationLog;
use crate::history_store::NotificationHistoryStore;
use crate::manager::{Presentation, ToastState};
use crate::model::CardPayload;
use crate::stack::{Notifier, StackState};

/// 防抖窗口内传递的不可变历史视图。
struct HistoryView {
    items: Vec<CardPayload>,
    read: std::collections::HashSet<uuid::Uuid>,
}

/// 前端随时可同步读取的状态快照（get_state 的数据源）。
pub static STATE_MIRROR: Mutex<Option<ToastState>> = Mutex::new(None);

/// 历史镜像（/v1/history 的同步数据源；保存防抖也读它）。
static HISTORY_MIRROR: Mutex<Option<(Vec<CardPayload>, Vec<uuid::Uuid>)>> = Mutex::new(None);

/// 同步读历史镜像：(全量条目, 已读 id)。
pub fn history_mirror() -> (Vec<CardPayload>, Vec<uuid::Uuid>) {
    HISTORY_MIRROR
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_default()
}

pub struct AppNotifier {
    app: AppHandle,
    /// 防抖保存的句柄（Swift Debouncer：突发变更合并为一次延迟写）。
    save_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl AppNotifier {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            save_task: Mutex::new(None),
        }
    }

    /// 防抖 1s 的历史保存；persist_history 关闭时跳过。
    fn schedule_history_save(&self, state: &StackState) {
        if !state.config.persist_history {
            return;
        }
        let log_snapshot = HistoryView {
            items: state.log.history().to_vec(),
            read: state.log.read_ids().iter().copied().collect(),
        };
        let mut guard = self.save_task.lock().unwrap();
        if let Some(old) = guard.take() {
            old.abort();
        }
        *guard = Some(tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut log = NotificationLog::default();
            log.restore(log_snapshot.items, log_snapshot.read);
            let store = NotificationHistoryStore::new(crate::config::history_path());
            if let Err(e) = store.save(&log) {
                eprintln!("[history] save failed: {e}");
            }
        }));
    }

    /// 广播载荷的构造。**这是前端唯一看到的形状**——所以它是契约，
    /// 需要能被测试直接断言（见下方 tests）。
    ///
    /// `max_stack_height` 是**参数**而不是现查：屏幕高度是主线程量出来的
    /// 缓存值，而广播发生在 actor 任务上。传进来让这个函数保持纯函数
    /// （能直接测），调用方负责取缓存。
    pub(crate) fn build_state(state: &StackState, max_stack_height: f64) -> ToastState {
        ToastState {
            presentations: state
                .cards
                .iter()
                .map(|c| {
                    let (dwell_total, dwell_remaining, dwell_held) = state.dwell_view(c.item.id);
                    Presentation {
                        item: c.item.clone(),
                        dwell_total,
                        dwell_remaining,
                        dwell_held,
                    }
                })
                .collect(),
            stack_expanded: state.stack_expanded,
            settings: crate::manager::settings_dto(&state.config),
            unread_count: state.log.unread_count(),
            // 静默状态必须和「拦下呈现」用的是同一个答案：环境播种的永久
            // 静默（NC_SILENCED）和定时静默都要让前端知道。
            silenced: state.silenced(),
            max_stack_height,
        }
    }
}

impl Notifier for AppNotifier {
    fn broadcast(&self, state: &StackState) {
        let dto = Self::build_state(state, crate::platform::max_stack_height(&self.app));
        *STATE_MIRROR.lock().unwrap() = Some(dto.clone());
        let _ = self.app.emit("toast://state", dto);
        {
            let items = state.log.history().to_vec();
            let read: Vec<uuid::Uuid> = state.log.read_ids().iter().copied().collect();
            *HISTORY_MIRROR.lock().unwrap() = Some((items, read));
        }
        crate::api::on_unread_count(state.log.unread_count());
        self.schedule_history_save(state);
    }

    fn window_visible(&self, visible: bool) {
        crate::platform::set_window_visible(&self.app, visible);
    }

    fn sound(&self, item: &CardPayload) {
        // 闸门（sound_enabled）在调用方 present 里判；这里只负责发声 + 节流。
        crate::platform::play_sound(item.urgency);
    }

    fn mirror_to_system(&self, item: &CardPayload) {
        crate::platform::post_system_notification(item);
    }

    fn open_url(&self, url: &str) {
        if let Some(handle) = crate::stack::app_handle() {
            let url = url.to_string();
            let _ = handle.clone().run_on_main_thread(move || {
                crate::platform::open_url_direct(&url);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::dwell::{DwellPolicy, DwellTiming};
    use crate::model::{now_secs, CardPayload, Urgency};
    use crate::stack::LiveCard;

    fn item(title: &str, urgency: Urgency) -> CardPayload {
        CardPayload {
            id: uuid::Uuid::new_v4(),
            title: title.to_string(),
            body_markdown: "正文".to_string(),
            urgency,
            timeout: None,
            timestamp: now_secs(),
            actions: vec![],
            group: None,
            tags: vec!["tag-a".to_string()],
            read: false,
            click_url: None,
            island: None,
            script: None,
            occurrences: 1,
            native: None,
        }
    }

    fn state_with_card(item: CardPayload, policy: DwellPolicy) -> StackState {
        let mut state = StackState::new(Config::default());
        let remaining = policy.budget;
        state.cards.push(LiveCard {
            item,
            remaining,
            actions_hold_released: false,
            policy,
        });
        state
    }

    /// 广播载荷是前端唯一能看到的东西：**线形状**（键名/大小写/嵌套）一旦
    /// 变了，前端就在静默地读 `undefined`。所以线形状必须被测试钉住。
    #[test]
    fn broadcast_payload_uses_camel_case_and_flattens_the_card() {
        let policy = DwellPolicy::resolve(Urgency::Normal, false, Some(20.0), 5.0, true, DwellTiming::default());
        let state = state_with_card(item("标题", Urgency::Normal), policy);

        let dto = AppNotifier::build_state(&state, 540.0);
        let json = serde_json::to_value(&dto).expect("DTO 必须可序列化");

        // 顶层键：camelCase。
        for key in [
            "presentations",
            "stackExpanded",
            "settings",
            "unreadCount",
            "silenced",
            "maxStackHeight",
        ] {
            assert!(json.get(key).is_some(), "缺顶层键 {key}");
        }
        assert_eq!(json["maxStackHeight"], 540.0);

        // 卡片字段是**扁平**的（不是 item.xxx）。
        let p = &json["presentations"][0];
        assert_eq!(p["title"], "标题");
        assert_eq!(p["bodyMarkdown"], "正文");
        assert!(p.get("id").is_some());
        assert!(p.get("item").is_none(), "卡片字段不该嵌在 item 里");

        // dwell 三元组：总数 / 剩余 / 是否暂停。
        assert_eq!(p["dwellTotal"], 20.0);
        assert_eq!(p["dwellRemaining"], 20.0);
        assert_eq!(p["dwellHeld"], false);

        // 设置是嵌套对象，键名同样 camelCase。
        assert!(json["settings"].get("quietMode").is_some());
        assert!(json["settings"].get("systemNotificationMode").is_some());
    }

    /// critical 阻塞卡**没有**倒计时：不能广播 dwellTotal=0 假装在倒计时。
    #[test]
    fn blocked_critical_card_has_no_countdown_fields() {
        let policy = DwellPolicy::resolve(Urgency::Critical, true, None, 5.0, true, DwellTiming::default());
        let state = state_with_card(item("阻塞卡", Urgency::Critical), policy);

        let dto = AppNotifier::build_state(&state, 540.0);
        let json = serde_json::to_value(&dto).unwrap();
        let p = &json["presentations"][0];
        assert!(p.get("dwellTotal").is_none(), "阻塞卡不该有倒计时");
        assert!(p.get("dwellRemaining").is_none());
        assert_eq!(p["dwellHeld"], false);
    }

    /// 静默状态只有一个答案：环境播种的永久静默也必须让前端知道
    /// （否则「后端不弹卡、前端说没静默」）。
    #[test]
    fn silenced_flag_covers_both_sources() {
        let mut state = StackState::new(Config::default());
        assert!(!AppNotifier::build_state(&state, 540.0).silenced);

        state.config.silenced = true;
        assert!(
            AppNotifier::build_state(&state, 540.0).silenced,
            "NC_SILENCED 播种的永久静默必须体现在广播里"
        );

        state.config.silenced = false;
        state.silenced_until =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(60));
        assert!(AppNotifier::build_state(&state, 540.0).silenced);
    }

    /// 未读数来自历史日志，和屏上卡片数**无关**。
    #[test]
    fn unread_count_comes_from_history_not_from_the_stack() {
        let mut state = StackState::new(Config::default());
        state.log.record(item("归档件", Urgency::Normal));
        let dto = AppNotifier::build_state(&state, 540.0);
        assert_eq!(dto.unread_count, 1);
        assert!(dto.presentations.is_empty(), "历史条不该出现在屏上");

        state.log.mark_all_read();
        assert_eq!(AppNotifier::build_state(&state, 540.0).unread_count, 0);
    }
}
