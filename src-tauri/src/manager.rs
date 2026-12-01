//! 命令层：前端意图 → 事件转发（薄壳）。状态机在 `stack.rs`，
//! 快照在 `notifier.rs::STATE_MIRROR`。

use uuid::Uuid;

use tauri::AppHandle;

use crate::notifier::STATE_MIRROR;
use crate::stack::{self, StackEvent};

pub use dto::{settings_dto, Presentation, ToastState};

mod dto {
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;

    use crate::config::{Config, MotionKind, QuietMode, Skin, SystemNotificationMode};
    use crate::layout::ToastPosition;
    use crate::model::CardPayload;

    /// 屏上一张卡：消息 + 交互态（Swift `Presentation`）。
    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Presentation {
        #[serde(flatten)]
        pub item: crate::model::CardPayload,
        /// dwell 总预算（秒）；`None` = 阻塞（critical），无倒计时条。
        #[serde(skip_serializing_if = "Option::is_none")]
        pub dwell_total: Option<f64>,
        /// dwell 剩余（秒，广播时刻的真实余量或暂停时的冻结值）。
        #[serde(skip_serializing_if = "Option::is_none")]
        pub dwell_remaining: Option<f64>,
        /// 倒计时是否被 hold（hover / 未回应动作 / 压制）：前端据此冻住进度条。
        pub dwell_held: bool,
    }

    /// `toast://state` 载荷（前端 `ToastState` 的镜像，camelCase）。
    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ToastState {
        pub presentations: Vec<Presentation>,
        pub stack_expanded: bool,
        pub settings: ToastSettingsDto,
        pub unread_count: usize,
        pub silenced: bool,
        pub max_stack_height: f64,
    }

    /// 前端 `ToastSettings` 的镜像：设置窗的完整可编辑面 + 系统派生项。
    #[derive(Clone, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    pub struct ToastSettingsDto {
        pub position: String,
        pub opacity: f64,
        pub motion_enter: String,
        pub motion_exit: String,
        pub motion_enter_ms: f64,
        pub motion_exit_ms: f64,
        pub motion_damping: Option<f64>,
        pub dwell_seconds: f64,
        pub content_font_size: f64,
        pub age_out_criticals: bool,
        pub quiet_mode: String,
        /// 系统「减少动态效果」派生（只读，设置窗不编辑）。
        pub reduce_motion: bool,
        /// 系统「减少透明度」派生（只读）：开时材质退化为实色。
        pub reduce_transparency: bool,
        pub fullscreen_hide: bool,
        pub screen_recording_exclude: bool,
        pub sound_enabled: bool,
        pub haptics_enabled: bool,
        pub persist_history: bool,
        pub http_enabled: bool,
        pub http_port: u16,
        pub socket_enabled: bool,
        pub socket_path: Option<String>,
        pub system_notification_mode: String,
        /// 通知皮肤（macos | windows）。
        pub skin: String,
        pub hotkey_enabled: bool,
        pub autostart: bool,
    }

    impl Default for ToastSettingsDto {
        fn default() -> Self {
            settings_dto(&Config::default())
        }
    }

    /// config → 前端设置 DTO（actor 广播 + 设置窗读取用）。
    pub fn settings_dto(config: &Config) -> ToastSettingsDto {
        ToastSettingsDto {
            position: config.position.as_str().to_string(),
            opacity: config.toast_opacity,
            motion_enter: config.motion_enter.as_str().to_string(),
            motion_exit: config.motion_exit.as_str().to_string(),
            motion_enter_ms: config.motion_enter_ms,
            motion_exit_ms: config.motion_exit_ms,
            motion_damping: config.motion_damping,
            dwell_seconds: config.dwell_seconds,
            content_font_size: config.content_font_size,
            age_out_criticals: config.age_out_criticals,
            quiet_mode: match config.quiet_mode {
                QuietMode::Off => "off",
                QuietMode::HistoryOnly => "historyOnly",
                QuietMode::CriticalOnly => "criticalOnly",
            }
            .to_string(),
            reduce_motion: crate::platform::system_reduce_motion(),
            reduce_transparency: crate::platform::system_reduce_transparency(),
            fullscreen_hide: config.fullscreen_hide,
            screen_recording_exclude: config.screen_recording_exclude,
            sound_enabled: config.sound_enabled,
            haptics_enabled: config.haptics_enabled,
            persist_history: config.persist_history,
            http_enabled: config.http_enabled,
            http_port: config.http_port,
            socket_enabled: config.socket_enabled,
            socket_path: config.socket_path.clone(),
            system_notification_mode: config.system_notification_mode.as_str().to_string(),
            skin: config.skin.as_str().to_string(),
            hotkey_enabled: config.hotkey_enabled,
            autostart: config.autostart,
        }
    }

    /// 设置 DTO → config（设置窗保存用）。
    ///
    /// 数值逐项钳制（钳制是明确的意图，不是失败）；**枚举值非法则报错**。
    /// 以前这里是 `parse(..).unwrap_or(current)`——解析失败就悄悄保留旧值，
    /// 于是用户改了设置、界面照旧生效、没有任何提示。「保存了但没生效」
    /// 是最难查的一种失败，不能靠猜。
    ///
    /// `silenced` 是运行时态，由 actor 在收下 UpdateSettings 时保留
    /// （见 `stack.rs`），这里不需要读磁盘上的旧配置当基准。
    pub fn config_from_settings(dto: &ToastSettingsDto) -> Result<Config, String> {
        let position = ToastPosition::parse(&dto.position)
            .ok_or_else(|| format!("位置取值非法：{:?}", dto.position))?;
        let motion_enter = MotionKind::parse(&dto.motion_enter)
            .ok_or_else(|| format!("进场动效取值非法：{:?}", dto.motion_enter))?;
        let motion_exit = MotionKind::parse(&dto.motion_exit)
            .ok_or_else(|| format!("退场动效取值非法：{:?}", dto.motion_exit))?;
        let quiet_mode = QuietMode::parse(&dto.quiet_mode)
            .ok_or_else(|| format!("勿扰档位取值非法：{:?}", dto.quiet_mode))?;
        let system_notification_mode = SystemNotificationMode::parse(&dto.system_notification_mode)
            .ok_or_else(|| format!("系统通知档位取值非法：{:?}", dto.system_notification_mode))?;
        let skin = Skin::parse(&dto.skin)
            .ok_or_else(|| format!("皮肤取值非法：{:?}", dto.skin))?;
        Ok(Config {
            silenced: false,
            dwell_seconds: dto.dwell_seconds.clamp(0.1, 60.0),
            age_out_criticals: dto.age_out_criticals,
            position,
            toast_opacity: dto.opacity.clamp(0.4, 1.0),
            motion_enter,
            motion_exit,
            motion_enter_ms: dto.motion_enter_ms.clamp(0.0, 1200.0),
            motion_exit_ms: dto.motion_exit_ms.clamp(0.0, 1200.0),
            motion_damping: dto.motion_damping.map(|d| d.clamp(0.3, 1.0)),
            content_font_size: dto.content_font_size.clamp(10.0, 20.0),
            quiet_mode,
            fullscreen_hide: dto.fullscreen_hide,
            screen_recording_exclude: dto.screen_recording_exclude,
            sound_enabled: dto.sound_enabled,
            haptics_enabled: dto.haptics_enabled,
            persist_history: dto.persist_history,
            http_enabled: dto.http_enabled,
            http_port: dto.http_port,
            socket_enabled: dto.socket_enabled,
            socket_path: dto.socket_path.clone(),
            system_notification_mode,
            skin,
            hotkey_enabled: dto.hotkey_enabled,
            autostart: dto.autostart,
        })
    }

    /// 历史页数据（`get_history` 的返回）。
    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct HistoryDto {
        pub items: Vec<CardPayload>,
        pub read_ids: Vec<Uuid>,
        pub unread_count: usize,
    }
}

fn parse_id(raw: String) -> Uuid {
    Uuid::parse_str(&raw).unwrap_or_default()
}

#[tauri::command]
pub fn get_state() -> ToastState {
    STATE_MIRROR
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| ToastState {
            presentations: vec![],
            stack_expanded: false,
            settings: settings_dto(&crate::config::Config::load()),
            unread_count: 0,
            silenced: false,
            max_stack_height: 400.0,
        })
}

#[tauri::command]
pub fn get_settings() -> dto::ToastSettingsDto {
    STATE_MIRROR
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| s.settings.clone())
        .unwrap_or_else(|| dto::settings_dto(&crate::config::Config::load()))
}

#[tauri::command]
pub fn update_settings(app: AppHandle, settings: dto::ToastSettingsDto) -> Result<(), String> {
    // 非法枚举在这里报错（前端会把它变成一条看得见的诊断通知）；
    // 运行时静默与落盘由 actor 的 UpdateSettings 收口。
    let config = dto::config_from_settings(&settings)?;
    if config.skin != crate::config::Config::load().skin {
        apply_skin_windows(&app, config.skin);
    }
    stack::send(StackEvent::UpdateSettings(config));
    Ok(())
}

#[tauri::command]
pub fn get_history() -> dto::HistoryDto {
    let (items, read) = crate::notifier::history_mirror();
    let read_set: std::collections::HashSet<Uuid> = read.into_iter().collect();
    let unread = items.iter().filter(|m| !read_set.contains(&m.id)).count();
    dto::HistoryDto {
        items,
        read_ids: read_set.into_iter().collect(),
        unread_count: unread,
    }
}

#[tauri::command]
pub fn mark_history_read(id: String) {
    stack::send(StackEvent::MarkHistoryRead(parse_id(id)));
}

#[tauri::command]
pub fn mark_history_unread(id: String) {
    stack::send(StackEvent::MarkHistoryUnread(parse_id(id)));
}

#[tauri::command]
pub fn delete_history(id: String) {
    stack::send(StackEvent::DeleteHistory(parse_id(id)));
}

#[tauri::command]
pub fn restore_history(item: crate::model::CardPayload, read: bool) {
    stack::send(StackEvent::RestoreHistory(item, read));
}

#[tauri::command]
pub fn mark_all_read() {
    stack::send(StackEvent::MarkAllRead);
}

#[tauri::command]
pub fn clear_history() {
    stack::send(StackEvent::ClearHistory);
}

/// 前端 → Rust：把一条本地诊断通知推上屏。
///
/// 之前所有 `invoke` 都是 `void invoke(...)`：失败只变成一个无人看的
/// unhandled rejection——用户改了设置没生效、历史页加载不出来，界面上什么
/// 都看不出来。有了这个命令，失败可以变成一条**看得见**的通知。
/// 诊断卡片的构造（纯函数，可测）：一条普通紧急度的本地通知，
/// 30 秒自退，标签 `nc-diagnostic`。
pub fn diagnostic_card(message: &str) -> Option<crate::model::CardPayload> {
    let body = crate::model::truncate(message.trim(), 500);
    if body.is_empty() {
        return None;
    }
    Some(crate::model::CardPayload {
        id: uuid::Uuid::new_v4(),
        title: "操作失败".into(),
        body_markdown: body,
        urgency: crate::model::Urgency::Normal,
        timeout: Some(30.0),
        timestamp: crate::model::now_secs(),
        actions: vec![],
        group: None,
        tags: vec!["nc-diagnostic".into()],
        read: false,
        click_url: None,
        island: None,
        script: None,
        occurrences: 1,
        native: None,
    })
}

#[tauri::command]
pub fn notify_error(message: String) {
    let Some(item) = diagnostic_card(&message) else {
        return;
    };
    stack::send(StackEvent::Deliver { item, reply: None });
}

#[tauri::command]
pub fn haptic(kind: String) {
    // 触觉只在设置开启时由前端调用（hapticsEnabled 闸门在前端）。
    crate::platform::haptic(&kind);
}

/// 打开/前置设置窗（按需创建；`tab` 直达分类，如 history）。托盘与
/// ⌃⌥N 热键复用同一入口。
#[tauri::command]
pub fn open_settings(app: AppHandle, tab: String) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.set_focus();
        // 用 JSON 转义，不要拿 Rust 的 Debug 格式拼 JS：Debug 的转义规则
        // 不是 JS 的（`\u{...}` 在 JS 里根本不合法）。
        let hash = serde_json::to_string(&tab).unwrap_or_else(|_| "\"\"".into());
        let _ = window.eval(format!("location.hash = {hash}"));
        return;
    }
    let url = tauri::WebviewUrl::App(format!("settings.html#{tab}").into());
    let _ = tauri::WebviewWindowBuilder::new(&app, "settings", url)
        .title("NotchNotify 设置")
        .inner_size(940.0, 620.0)
        .min_inner_size(800.0, 520.0)
        .build();
}

/// 确保 Windows 复刻壳窗口（wincenter）存在并前置。`open_panel` 走 hash
/// 直达面板形态——首建时前端未就绪，事件会丢，hash 是启动即可读的约定。
/// 后续 toggle（窗口已就绪）用全局 `wincenter://toggle` 事件。
pub fn ensure_wincenter(app: &AppHandle, open_panel: bool) {
    use tauri::{Emitter, Manager};
    // TEMP-TEST 日志：面板路径排障，验完删。
    eprintln!("[wincenter-test] ensure_wincenter open_panel={open_panel}");
    if let Some(window) = app.get_webview_window("wincenter") {
        let shown = window.show();
        eprintln!("[wincenter-test] window exists, show -> {shown:?}");
        if open_panel {
            let emitted = app.emit("wincenter://toggle", true);
            eprintln!("[wincenter-test] emit toggle -> {emitted:?}");
        }
        return;
    }
    let mut url = "win11.html".to_string();
    if open_panel {
        url.push_str("#center");
    }
    let _ = tauri::WebviewWindowBuilder::new(app, "wincenter", tauri::WebviewUrl::App(url.into()))
        .title("Windows 通知中心")
        .inner_size(378.0, 480.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        // 首建不出屏：前端 ready 后自驱 show（避免透明窗口闪白）。
        .visible(false)
        .build();
}

/// 关闭 Windows 复刻壳（皮肤切回 macOS 时收口）。
pub fn close_wincenter(app: &AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("wincenter") {
        let _ = window.close();
    }
}

/// 皮肤切换的窗口副作用：两档互斥，切走的一方必须退场，防止双份 toast。
/// actor 只管状态与广播；窗口显隐在命令层直接落地。
fn apply_skin_windows(app: &AppHandle, skin: crate::config::Skin) {
    use tauri::Manager;
    match skin {
        crate::config::Skin::Windows => {
            if let Some(window) = app.get_webview_window("toast") {
                let _ = window.hide();
            }
            ensure_wincenter(app, false);
        }
        crate::config::Skin::Macos => {
            close_wincenter(app);
            if let Some(window) = app.get_webview_window("toast") {
                let _ = window.show();
            }
        }
    }
}

/// 打开/前置 Windows 通知中心面板（托盘入口；皮肤无关，复刻壳本身常驻可开）。
#[tauri::command]
pub fn open_wincenter(app: AppHandle) {
    ensure_wincenter(&app, true);
}

#[tauri::command]
pub fn tap_card(id: String) {
    stack::send(StackEvent::Tap(parse_id(id)));
}

#[tauri::command]
pub fn close_card(id: String) {
    stack::send(StackEvent::Close(parse_id(id)));
}

#[tauri::command]
pub fn set_hovering(id: String, hovering: bool) {
    stack::send(StackEvent::Hover(parse_id(id), hovering));
}

#[tauri::command]
pub fn set_stack_expanded(expanded: bool) {
    stack::send(StackEvent::SetStackExpanded(expanded));
}

#[tauri::command]
pub fn perform_action(card_id: String, action: serde_json::Value, comment: Option<String>) {
    // 前端传完整 wire 对象；反解成模型动作（非法条目直接忽略）。
    let Some(act) = crate::model::action_from_value(action) else {
        return;
    };
    stack::send(StackEvent::PerformAction {
        card: parse_id(card_id),
        action: act,
        comment,
    });
}

#[tauri::command]
pub fn drag_dismiss(id: String) {
    stack::send(StackEvent::DragDismiss(parse_id(id)));
}

#[tauri::command]
pub fn remind_later(card_id: String, seconds: f64) {
    stack::send(StackEvent::RemindLater {
        id: parse_id(card_id),
        seconds,
    });
}

#[tauri::command]
pub fn clear_all() {
    stack::send(StackEvent::ClearAll);
}

#[tauri::command]
pub fn silence(minutes: f64) {
    stack::send(StackEvent::Silence(Some(minutes)));
}

#[tauri::command]
pub fn resume_silence() {
    stack::send(StackEvent::Silence(None));
}

#[tauri::command]
pub fn push_demo(_app: AppHandle) {
    stack::send(StackEvent::PushDemo);
}


#[cfg(test)]
mod tests {
    use super::dto::{config_from_settings, settings_dto, ToastSettingsDto};
    use crate::config::{Config, MotionKind, QuietMode, Skin, SystemNotificationMode};
    use crate::layout::ToastPosition;

    fn defaults() -> ToastSettingsDto {
        ToastSettingsDto::default()
    }

    /// 非法枚举必须**报错**，不能悄悄保留旧值——「保存了但没生效」是最难
    /// 查的一种失败。
    #[test]
    fn invalid_enum_values_are_rejected_not_silently_kept() {
        for mutate in [
            (|d: &mut ToastSettingsDto| d.position = "nowhere".into()) as fn(&mut ToastSettingsDto),
            |d: &mut ToastSettingsDto| d.motion_enter = "spin".into(),
            |d: &mut ToastSettingsDto| d.motion_exit = "spin".into(),
            |d: &mut ToastSettingsDto| d.quiet_mode = "loud".into(),
            |d: &mut ToastSettingsDto| d.system_notification_mode = "sometimes".into(),
            |d: &mut ToastSettingsDto| d.skin = "win95".into(),
        ] {
            let mut dto = defaults();
            mutate(&mut dto);
            let err = config_from_settings(&dto).expect_err("非法枚举必须被拒绝");
            assert!(!err.is_empty(), "错误必须带原因");
        }
    }

    /// 合法设置原样落地；数值超界按钳制处理（钳制是明确的意图）。
    #[test]
    fn valid_settings_round_trip_and_clamps_numbers() {
        let mut dto = defaults();
        dto.position = "bottomLeft".into();
        dto.motion_enter = "fade".into();
        dto.quiet_mode = "criticalOnly".into();
        dto.system_notification_mode = "always".into();
        dto.skin = "windows".into();
        dto.opacity = 9.0;
        dto.dwell_seconds = 999.0;
        dto.content_font_size = 1.0;

        let config = config_from_settings(&dto).expect("合法设置应当通过");
        assert_eq!(config.position, ToastPosition::BottomLeft);
        assert_eq!(config.motion_enter, MotionKind::Fade);
        assert_eq!(config.quiet_mode, QuietMode::CriticalOnly);
        assert_eq!(
            config.system_notification_mode,
            SystemNotificationMode::Always
        );
        assert_eq!(config.toast_opacity, 1.0);
        assert_eq!(config.dwell_seconds, 60.0);
        assert_eq!(config.content_font_size, 10.0);
    }

    /// 诊断卡：正文 trim + 500 字封顶，空白不产卡。
    #[test]
    fn diagnostic_card_is_bounded_and_skips_blank() {
        let card = super::diagnostic_card("  保存失败：权限不足  ").expect("非空诊断");
        assert_eq!(card.title, "操作失败");
        assert_eq!(card.body_markdown, "保存失败：权限不足");
        assert_eq!(card.tags, vec!["nc-diagnostic".to_string()]);
        assert_eq!(card.timeout, Some(30.0));
        assert!(super::diagnostic_card("   ").is_none());
        let long = super::diagnostic_card(&"x".repeat(900)).unwrap();
        assert_eq!(long.body_markdown.chars().count(), 500);
    }

    /// config → DTO → config 必须是恒等（否则设置窗保存一次就漂移一点）。
    #[test]
    fn settings_dto_round_trip_is_identity() {
        let original = Config {
            position: ToastPosition::TopCenter,
            motion_enter: MotionKind::Bounce,
            motion_exit: MotionKind::Zoom,
            quiet_mode: QuietMode::HistoryOnly,
            system_notification_mode: SystemNotificationMode::Off,
            skin: Skin::Windows,
            dwell_seconds: 7.0,
            content_font_size: 15.0,
            ..Config::default()
        };
        let dto = settings_dto(&original);
        let back = config_from_settings(&dto).expect("自己下发的 DTO 必须能被自己收回");
        assert_eq!(back.position, original.position);
        assert_eq!(back.motion_enter, original.motion_enter);
        assert_eq!(back.motion_exit, original.motion_exit);
        assert_eq!(back.quiet_mode, original.quiet_mode);
        assert_eq!(
            back.system_notification_mode,
            original.system_notification_mode
        );
        assert_eq!(back.skin, original.skin);
        assert_eq!(back.dwell_seconds, original.dwell_seconds);
        assert_eq!(back.content_font_size, original.content_font_size);
    }
}
