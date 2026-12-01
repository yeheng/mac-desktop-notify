//! 系统集成开关的落地层：全局热键（⌃⌥N）、登录自启、屏录隐藏。
//!
//! `config` 里的这些开关曾经「只存不用」——界面能勾、文件能写、没有
//! 任何消费者（核查 §6.3）。本模块是它们的消费者：
//! - 启动时 `sync_all` 全量同步一次；
//! - 设置变化时 `stack.rs` 的 UpdateSettings 比对旧值，只同步变化项。
//!
//! 失败不静默：热键被其他应用占用、LaunchAgent 写不进去，都会变成一条
//! 看得见的诊断卡片（Swift `panelHotkeyUnavailable` 的对应物——那边是
//! 设置页里的静态提示，这里是主动推一条通知，因为失败可能发生在设置窗
//! 关着的时候）。

use tauri::AppHandle;

use crate::config::Config;

/// Swift `SystemHotkey`（⌃⌥N，Carbon 注册）等价的 Tauri 和弦串。
pub const PANEL_HOTKEY: &str = "Control+Option+N";

/// 启动时全量同步（幂等；各自内部失败会推诊断卡）。
pub fn sync_all(app: &AppHandle, config: &Config) {
    sync_hotkey(app, config.hotkey_enabled);
    sync_autostart(app, config.autostart);
    crate::platform::set_screen_recording_exclude(app, config.screen_recording_exclude);
}

/// ⌃⌥N → 打开历史面板（Swift `togglePanel` → `openMessageCenter`）。
///
/// 先解除全部既有注册再按需重挂：本应用只有这一个热键，unregister_all
/// 即「换成关闭态」。handler 随注册一起挂（Pressed 才触发，Released 忽略）。
/// 注册失败说明和弦被别的应用占用——推诊断卡，绝不让开关读着 ON 却
/// 什么都不响应。
pub fn sync_hotkey(app: &AppHandle, enabled: bool) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
    let shortcuts = app.global_shortcut();
    let _ = shortcuts.unregister_all();
    if !enabled {
        return;
    }
    let result = shortcuts.on_shortcut(PANEL_HOTKEY, |app, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            crate::manager::open_settings(app.clone(), "history".into());
        }
    });
    if let Err(e) = result {
        diagnostic(format!("⌃⌥N 热键注册失败（可能被其他应用占用）：{e}"));
    }
}

/// 登录自启：macOS 走 LaunchAgent（Swift `SMAppService` 的现代等价物）。
/// 关闭时本就没注册的 NotFound 不算失败，静默放过。
pub fn sync_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let launcher = app.autolaunch();
    let result = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    if let Err(e) = result {
        let reason = e.to_string();
        if !enabled && reason.to_lowercase().contains("not found") {
            return;
        }
        eprintln!("[integrations] autostart({enabled}) failed: {reason}");
        diagnostic(format!("登录自启设置未生效：{reason}"));
    }
}

/// 失败路径 → 诊断卡（复用 manager 的纯函数构造 + Deliver 事件）。
fn diagnostic(message: String) {
    if let Some(card) = crate::manager::diagnostic_card(&message) {
        crate::stack::send(crate::stack::StackEvent::Deliver { item: card, reply: None });
    }
}
