//! NC Replica — Tauri 一比一复刻 MacDesktopNotify。

mod config;
mod dwell;
mod ack_store;
mod actions;
mod api;
mod history;
mod history_store;
mod integrations;
mod layout;
#[cfg(target_os = "macos")]
mod manager;
mod notifier;
#[cfg(target_os = "macos")]
mod platform;
mod script;
mod script_host;
mod script_store;
mod stack;
mod model;
mod url_ingress;
mod validator;

use tauri::Listener;

use stack::StackEvent;

/// 单实例锁：App Support 下的 lock 文件记 PID；已有活实例则返回 false。
/// 陈旧 lock（上次异常退出的死 PID）由 kill(pid,0) 自然判死、被覆盖。
fn acquire_single_instance() -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let dir = crate::config::settings_path()
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let lock = dir.join("nc-replica.lock");
    if let Ok(bytes) = std::fs::read(&lock) {
        if let Ok(text) = String::from_utf8(bytes) {
            if let Ok(pid) = text.trim().parse::<i32>() {
                if pid != std::process::id() as i32 && unsafe { kill(pid, 0) } == 0 {
                    return false;
                }
            }
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&lock, std::process::id().to_string());
    true
}

#[cfg(target_os = "macos")]
pub fn run() {
    if !acquire_single_instance() {
        eprintln!("[nc] another instance is already running; exiting");
        std::process::exit(0);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_deep_link::init())
        // ⌃⌥N 全局热键：插件在此空注册（handler 随 integrations::sync_hotkey
        // 的 on_shortcut 一起挂，注册与否由设置驱动）。
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // 登录自启（LaunchAgent）。enable/disable 由 integrations::sync_autostart 驱动。
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler(tauri::generate_handler![
            manager::get_state,
            manager::tap_card,
            manager::close_card,
            manager::set_hovering,
            manager::set_stack_expanded,
            manager::perform_action,
            manager::drag_dismiss,
            manager::remind_later,
            manager::push_demo,
            manager::clear_all,
            manager::silence,
            manager::resume_silence,
            manager::get_settings,
            manager::update_settings,
            manager::get_history,
            manager::mark_history_read,
            manager::mark_history_unread,
            manager::delete_history,
            manager::restore_history,
            manager::mark_all_read,
            manager::clear_history,
            manager::haptic,
            manager::notify_error,
            manager::open_settings,
            manager::open_wincenter,
            platform::report_frames,
            platform::report_content_height,
            platform::borrow_key,
            platform::release_key,
            platform::open_url,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            stack::init(handle.clone());
            // 平台鼠标监听发出的「点外」事件 → 收摞。
            let _ = handle.listen("platform://outside-click", |_| {
                stack::send(StackEvent::OutsideClick);
            });

            // notch-notify:// 深链路由（push / clear；ack 在 Phase 4 接动作路径）。
            use tauri_plugin_deep_link::DeepLinkExt;
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    let raw = url.to_string();
                    if let Ok(item) = crate::url_ingress::parse_push(&raw) {
                        stack::send(StackEvent::Deliver { item, reply: None });
                    } else if let Ok(group) = crate::url_ingress::parse_clear_group(&raw) {
                        match group {
                            Some(key) => stack::send(StackEvent::ClearGroup(key)),
                            None => stack::send(StackEvent::ClearAll),
                        }
                    }
                }
            });
            platform::setup(&handle)?;
            platform::install_presence_monitor(&handle);
            platform::start_system_monitor(handle.clone());
            install_tray(app)?;
            // 系统集成开关（热键/自启/屏录隐藏）落地：启动全量同步一次，
            // 之后由 UpdateSettings 的 diff 增量同步。
            integrations::sync_all(&handle, &config::Config::load());
            // 三通道 API（HTTP/WS + Unix socket；失败进 flags，不阻断启动）。
            api::start(std::sync::Arc::new(api::ActorBridge));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                // 只回收本进程绑定的 socket 文件（Swift stop() 同款）。
                api::cleanup_socket();
            }
        });
}

/// 最小托盘（Phase 5.1 提前）：Phase 3 之前的手动推放入口。
fn install_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;
    use tauri::Manager;

    let panel = MenuItem::with_id(app, "panel", "打开面板（历史）", true, None::<&str>)?;
    let wincenter = MenuItem::with_id(app, "wincenter", "Windows 通知中心", true, None::<&str>)?;
    let push = MenuItem::with_id(app, "push", "推送演示卡片", true, None::<&str>)?;
    let clear = MenuItem::with_id(app, "clear", "清空消息", true, None::<&str>)?;
    let silence = MenuItem::with_id(app, "silence", "静默 1 小时", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume", "取消静默", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "设置…", true, None::<&str>)?;
    let devtools = MenuItem::with_id(app, "devtools", "打开 DevTools", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 NC Replica", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[&panel, &wincenter, &push, &clear, &silence, &resume, &settings, &devtools, &quit],
    )?;

    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().unwrap().clone())
        .tooltip("NC Replica")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "panel" => manager::open_settings(app.clone(), "history".into()),
            "wincenter" => manager::ensure_wincenter(app, true),
            "push" => manager::push_demo(app.clone()),
            "clear" => manager::clear_all(),
            "silence" => manager::silence(60.0),
            "resume" => manager::resume_silence(),
            "settings" => manager::open_settings(app.clone(), "general".into()),
            "devtools" => {
                if let Some(w) = app.get_webview_window("toast") {
                    w.open_devtools();
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn run() {
    // 第一期只实现 macOS 平台层；Windows/Linux 的窗口/材质/热键等价物
    // 留给后续阶段（跨平台分层已就位：platform 是独立模块）。
    unimplemented!("phase 1 targets macOS only")
}
