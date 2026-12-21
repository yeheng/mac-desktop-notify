//! 启动装配：gpui_kit 应用 → 主题 → actor → 三通道 API → 横幅窗口 → 菜单栏托盘。
//!
//! 历史列表面板不在启动时打开。菜单栏「历史记录」才打开它。应用是菜单栏
//! Accessory：不占 Dock，否则 Dock 点击又变成第二条打开历史的路。
//!
//! 这段代码在库里（不是 `main.rs`），伴侣命令行 `mdn` 才能和它共用同一份
//! 路径与协议常量。

use std::sync::Arc;

use crate::{api, center, config, history_store, model, platform, script, url_ingress};

use gpui_kit::*;

use crate::center::{Bridge, NotificationCenter, refresh_appearance};
use crate::config::Config;
use crate::history_view::HistoryView;
use crate::hotkey::{self, HotkeyAction};
use crate::hub::Hub;
use crate::settings_view::SettingsView;
use crate::toast::{ToastRoot, primary_visible_bounds, toast_window_bounds, toast_window_options};
use crate::tray::{MAX_TRAY_GROUPS, StatusTray, TrayCommand, TrayGroup, TrayState};

actions!(gpui_nc, [Quit]);

/// 托盘和深链找到 actor 与面板窗口的把手。
#[derive(Clone)]
struct AppWindows {
    center: Entity<NotificationCenter>,
    /// 面板窗口关掉后句柄就失效了——`update` 会报 Err，那时再开新的。
    history_window: Option<AnyWindowHandle>,
    /// 窗口根视图是 `Root`，不是 `HistoryView`。再次前置要靠这个实体取消清空确认。
    history_view: Option<Entity<HistoryView>>,
    settings_window: Option<AnyWindowHandle>,
}

impl Global for AppWindows {}

impl Global for StatusTray {}

/// 历史面板（主窗口）：有标题栏、可缩放，居中打开。
/// 只由托盘「历史记录」调用，启动时不调用。
fn history_window_options(bounds: Bounds<Pixels>, window_size: Size<Pixels>) -> WindowOptions {
    let origin = point(
        bounds.origin.x + (bounds.size.width - window_size.width) / 2.0,
        bounds.origin.y + (bounds.size.height - window_size.height) / 2.0,
    );
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin,
            size: window_size,
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("通知中心".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        is_resizable: true,
        is_minimizable: true,
        focus: true,
        ..Default::default()
    }
}

/// 设置面板：macOS 系统设置的尺寸（715 宽），可缩放。尺寸不进配置——它自己就是设置的入口。
///
/// 标题栏透明：侧栏顶到红绿灯下面，页名由视图居中画在内容区上方，和系统设置
/// 一样。窗口背景用毛玻璃，只让侧栏透出来（视图把 Root 底色抹掉、内容区画实色）。
fn settings_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    let window_size = size(px(715.), px(620.));
    let origin = point(
        bounds.origin.x + (bounds.size.width - window_size.width) / 2.0,
        bounds.origin.y + (bounds.size.height - window_size.height) / 2.0,
    );
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin,
            size: window_size,
        })),
        window_min_size: Some(size(px(600.), px(440.))),
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.), px(12.))),
        }),
        kind: WindowKind::Normal,
        is_resizable: true,
        is_minimizable: true,
        focus: true,
        window_background: WindowBackgroundAppearance::Blurred,
        ..Default::default()
    }
}

fn open_island_history(filter: crate::history_view::HistoryFilter, cx: &mut App) -> bool {
    let Some(slot) = cx.try_global::<AppWindows>().cloned() else {
        return false;
    };
    if slot.center.read(cx).config.toast.backend != config::ToastBackend::Island {
        return false;
    }
    slot.center.update(cx, |c, cx| {
        c.show_island(Some(crate::appkit_toast::island::Page::history(filter)), cx)
    });
    true
}

/// 打开或前置历史面板。Accessory 应用自己不会抢到前台，先 activate。
pub(crate) fn open_history_window(cx: &mut App) {
    if open_island_history(crate::history_view::HistoryFilter::All, cx) {
        return;
    }
    open_history_manager(cx);
}

pub(crate) fn open_history_manager(cx: &mut App) {
    cx.activate(true);
    let Some(mut slot) = cx.try_global::<AppWindows>().cloned() else {
        return;
    };
    if let Some(handle) = slot.history_window {
        let view = slot.history_view.clone();
        let activated = handle
            .update(cx, |_, window, cx| {
                if let Some(view) = view {
                    view.update(cx, |view, cx| view.on_shown(window, cx));
                }
                window.activate_window();
            })
            .is_ok();
        if activated {
            return;
        }
    }
    let center = slot.center.clone();
    let window_size = {
        let settings = slot.center.read(cx).config.history_window.clone();
        size(px(settings.width), px(settings.height))
    };
    let (handle, view) = gpui_kit::open_window(
        history_window_options(primary_visible_bounds(cx), window_size),
        cx,
        move |window, cx| cx.new(|cx| HistoryView::new(center, window, cx)),
    )
    .expect("failed to open history window");
    slot.history_window = Some(handle);
    slot.history_view = Some(view);
    cx.set_global(slot);
}

pub(crate) fn show_notification_history(id: Option<uuid::Uuid>, window: &mut Window, cx: &mut App) {
    let open = move |cx: &mut App| {
        open_history_window(cx);
        if let Some(slot) = cx.try_global::<AppWindows>().cloned()
            && slot.center.read(cx).config.toast.backend != config::ToastBackend::Island
            && let (Some(handle), Some(view)) = (slot.history_window, slot.history_view)
        {
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |view, cx| match id {
                    Some(id) => view.reveal_notification(id, window, cx),
                    None => view.reveal_all(window, cx),
                });
            });
        }
    };
    let captured = cx
        .try_global::<AppWindows>()
        .is_some_and(|windows| windows.center.read(cx).redact_for_capture());
    if captured {
        let reply = window.prompt(
            PromptLevel::Warning,
            "通知中心包含原文",
            Some("请先确认屏幕共享范围。"),
            &["取消", "打开通知中心"],
            cx,
        );
        window
            .spawn(cx, async move |cx| {
                if reply.await == Ok(1) {
                    let _ = cx.update(|_, cx| open(cx));
                }
            })
            .detach();
    } else {
        open(cx);
    }
}

/// 打开或前置设置面板。
pub fn open_settings_window(cx: &mut App) {
    cx.activate(true);
    let Some(mut slot) = cx.try_global::<AppWindows>().cloned() else {
        return;
    };
    if let Some(handle) = slot.settings_window
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let center = slot.center.clone();
    let (handle, _) = gpui_kit::open_window(
        settings_window_options(primary_visible_bounds(cx)),
        cx,
        move |window, cx| cx.new(|cx| SettingsView::new(center, window, cx)),
    )
    .expect("failed to open settings window");
    slot.settings_window = Some(handle);
    cx.set_global(slot);
}

/// 配置改完之后，把窗口层的设置同步到已经开着的窗口（目前只有历史面板的尺寸）。
pub fn sync_window_config(cx: &mut App) {
    let Some(slot) = cx.try_global::<AppWindows>().cloned() else {
        return;
    };
    let Some(handle) = slot.history_window else {
        return;
    };
    // 只有配置里的尺寸真的变了才覆盖窗口：改别的设置不该抹掉用户拖出来的窗口大小。
    let resized = slot
        .center
        .update(cx, |center, _| center.take_history_window_resize());
    if !resized {
        return;
    }
    let config = slot.center.read(cx).config.history_window.clone();
    let window_size = size(px(config.width), px(config.height));
    let _ = handle.update(cx, |_, window, _| window.resize(window_size));
}

/// `notch-notify://` 深链的处理：只有 bundle 声明了 CFBundleURLTypes 才会被派发。
fn handle_open_urls(cx: &mut App, urls: Vec<String>) {
    let Some(slot) = cx.try_global::<AppWindows>().cloned() else {
        return;
    };
    let center = slot.center;
    for url in urls {
        match url_ingress::intent(&url) {
            // 深链推送也要过入口闸门（规则 + 钩子）：它同样是从外面进来的。
            // 闸门在投递线程上跑，所以这里放到后台线程，别把主线程占住。
            url_ingress::UrlIntent::Push(item) => {
                let bridge = center.read(cx).bridge.clone();
                if let Some(bridge) = bridge {
                    std::thread::spawn(move || {
                        let _ = bridge.deliver(*item);
                    });
                } else {
                    center.update(cx, |center, cx| {
                        center.handle_command(center::Command::Deliver(item, None), cx)
                    });
                }
            }
            url_ingress::UrlIntent::Clear(group) => {
                center.update(cx, |center, cx| {
                    center.handle_command(center::Command::Clear(group), cx)
                });
            }
            url_ingress::UrlIntent::Ignore => {}
        }
    }
}

fn release_version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.trim_start_matches('v').split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

fn check_release(center: Entity<NotificationCenter>, cx: &mut App) {
    use std::io::Read;
    let task = cx.background_spawn(async {
        let response =
            ureq::get("https://api.github.com/repos/yeheng/mac-desktop-notify/releases/latest")
                .set("User-Agent", "MacDesktopNotify")
                .timeout(std::time::Duration::from_secs(10))
                .call()
                .ok()?;
        let info: serde_json::Value =
            serde_json::from_reader(response.into_reader().take(256 * 1024)).ok()?;
        let tag = info["tag_name"].as_str()?;
        let latest = release_version(tag)?;
        let current = release_version(option_env!("VERSION").unwrap_or(env!("CARGO_PKG_VERSION")))?;
        (latest > current).then(|| tag.to_owned())
    });
    cx.spawn(async move |cx| {
        if let Some(version) = task.await {
            let mut note = model::CardPayload::minimal(format!("通知中心 {version} 可用"));
            note.group = Some("mdn-release".into());
            note.click_url =
                Some("https://github.com/yeheng/mac-desktop-notify/releases/latest".into());
            note.body_markdown = "查看版本说明与下载".into();
            center.update(cx, |center, cx| {
                center.handle_command(center::Command::Deliver(Box::new(note), None), cx)
            });
        }
    })
    .detach();
}

pub fn run() {
    let config = Config::load();
    // 额外放行的 URL scheme 是进程级策略：校验闸与历史解码共用一份。
    model::set_extra_url_schemes(config.allowed_url_schemes.clone());
    // 开机自启：配置里开着就注册一次。关着什么都不做——用户在系统设置里
    // 手动开的自启不该被我们每次启动都关掉。
    if config.launch_at_login {
        platform::set_launch_at_login(true);
    }
    // 共享 socket 是客户端契约路径：它活着就说明已经有一个通知中心在服务
    // （本应用的另一个实例，或 Swift / Tauri 版）。再开一个只会得到一个
    // 没有 API 的菜单栏僵尸——所以直接退出，不装托盘、不开窗口。
    if config.socket_enabled && api::shared_socket_is_taken() {
        eprintln!(
            "[startup] {} 已被另一个通知中心占用，本实例不启动",
            api::default_socket_path()
        );
        std::process::exit(0);
    }

    // `on_open_urls` 的回调拿不到 App，先把 `run` 里拿到的 AsyncApp 存进去。
    let url_sink: std::rc::Rc<std::cell::RefCell<Option<AsyncApp>>> = Default::default();
    let app = gpui_kit::application()
        // 全量 Lucide 图标目录：历史面板与横幅按语义挑图标，不受默认 106 个的限制。
        .with_assets(gpui_kit::assets::AllAssets);
    app.on_open_urls({
        let sink = url_sink.clone();
        move |urls| {
            if let Some(cx) = sink.borrow().as_ref() {
                cx.update(|cx| handle_open_urls(cx, urls));
            }
        }
    });

    app.run(move |cx| {
        *url_sink.borrow_mut() = Some(cx.to_async());

        gpui_kit::init(cx);
        // 组件库自带的文案（设置面板的搜索框等）跟着应用语言走中文。
        gpui_kit::component::set_locale("zh-CN");
        // 菜单栏工具：窗口还能开，但不占 Dock。关掉历史面板也不退进程。
        cx.set_activation_policy(ActivationPolicy::Accessory);
        cx.set_quit_mode(QuitMode::Explicit);
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        refresh_appearance(&config, None, cx);

        // 单 actor、单通道：API 线程、横幅、面板、时钟都从这里进。
        let hub = Arc::new(Hub::new());
        // kv 放在脚本目录的旁边（`MacDesktopNotify/kv.json`）：脚本目录是
        // 客户端契约，别往里塞不是脚本的文件。
        let scripts_dir = script::scripts_dir();
        let scripts = Arc::new(script::ScriptEngine::with_kv_path(
            scripts_dir.clone(),
            script::kv_path(&scripts_dir),
        ));
        let store = history_store::NotificationHistoryStore::new(config::history_path());
        let center = cx.new(|cx| {
            NotificationCenter::new(
                cx,
                config.clone(),
                hub.clone(),
                store,
                config::settings_path(),
                scripts.clone(),
            )
        });
        cx.set_global(AppWindows {
            center: center.clone(),
            history_window: None,
            history_view: None,
            settings_window: None,
        });
        let (bridge, requests) = Bridge::channel(scripts);
        center.update(cx, |center, _| center.attach_bridge(bridge.clone()));
        // 定时探针：启动时排上计划。
        center.update(cx, |center, cx| center.sync_schedules(cx));
        center::pump(cx, &center, requests);
        let bridge: Arc<dyn api::ApiBridge> = Arc::new(bridge);
        api::start(bridge, hub, &config);

        // 监听器没按配置就位（端口被占、socket 让给了别人、路径被迫改道）——
        // 客户端会打错门，必须出声。横幅窗口还没建，卡先活在 actor 里，
        // 窗口 attach 时会补推。
        let problems = api::listener_problems();
        if !problems.is_empty() {
            for problem in &problems {
                eprintln!("[api] {problem}");
            }
            let card = model::CardPayload {
                body_markdown: problems.join("\n\n"),
                ..model::CardPayload::minimal("本地接口异常")
            };
            center.update(cx, |center, cx| {
                center.handle_command(center::Command::Deliver(Box::new(card), None), cx)
            });
        }

        // 横幅窗口（先建：面板里的按钮可能立刻推卡）。
        let bounds = toast_window_bounds(
            config.toast_position(),
            primary_visible_bounds(cx),
            &config.toast,
        );
        let weak = center.downgrade();
        let (toast_handle, _) =
            gpui_kit::open_window(toast_window_options(bounds), cx, move |window, cx| {
                cx.new(|cx| ToastRoot::new(weak, window, cx))
            })
            .expect("failed to open toast window");
        center.update(cx, |center, cx| {
            center.attach_toast_window(toast_handle, cx)
        });

        if config.check_updates {
            check_release(center.clone(), cx);
        }

        // 开发用：`NC_OPEN_SETTINGS=1` 启动时直接打开设置面板，实机验证和截图
        // 不用去点托盘。应用包首次启动时自动展示快速接入。
        let first_launch = std::env::current_exe().is_ok_and(|path| {
            path.ends_with("MacDesktopNotify.app/Contents/MacOS/MacDesktopNotify")
        }) && !config::settings_path().exists()
            && !config::history_path().exists();
        if first_launch || std::env::var_os("NC_OPEN_SETTINGS").is_some() {
            open_settings_window(cx);
        }

        // 历史面板不在这里开。托盘「历史记录」才开。
        let (tray_tx, mut tray_rx) = futures::channel::mpsc::unbounded();
        if let Some(tray) = StatusTray::install(tray_tx) {
            tray.apply(&tray_state(center.read(cx), cx));
            cx.set_global(tray);
        } else {
            eprintln!("[tray] 菜单栏图标没装上，历史面板没有入口");
        }
        // 托盘菜单跟着 actor 的状态走：未读数、静默、按组租约。
        cx.observe(&center, |center, cx| {
            let state = tray_state(center.read(cx), cx);
            if let Some(tray) = cx.try_global::<StatusTray>() {
                tray.apply(&state);
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(command) = tray_rx.next().await {
                cx.update(|cx| handle_tray_command(command, cx));
            }
        })
        .detach();

        // 全局热键：配置里写了才注册（默认一个都不注册）。
        let (hotkey_tx, mut hotkey_rx) = futures::channel::mpsc::unbounded();
        for (spec, action) in [
            (config.hotkeys.history.as_deref(), HotkeyAction::History),
            (
                config.hotkeys.silence.as_deref(),
                HotkeyAction::ToggleSilence,
            ),
        ] {
            let Some(spec) = spec else { continue };
            match hotkey::parse(spec) {
                Some(hotkey) => {
                    if !hotkey::register(action, hotkey, hotkey_tx.clone()) {
                        eprintln!("[hotkey] `{spec}` 没注册上");
                    }
                }
                None => eprintln!("[hotkey] 看不懂 `{spec}`（写法：cmd+shift+n）"),
            }
        }
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(action) = hotkey_rx.next().await {
                cx.update(|cx| match action {
                    HotkeyAction::History => open_history_window(cx),
                    HotkeyAction::ToggleSilence => {
                        handle_tray_command(TrayCommand::ToggleSilence, cx)
                    }
                });
            }
        })
        .detach();
    });
    api::cleanup_socket();
}

/// 托盘要显示什么：未读数、静默、按组租约。
///
/// 已静默的组排前面（得能解除），再是历史里最近用过的组；去重后截到
/// `MAX_TRAY_GROUPS` 个。
fn tray_state(center: &NotificationCenter, cx: &App) -> TrayState {
    let now = cx.background_executor().now();
    let mut groups: Vec<TrayGroup> = Vec::new();
    let mut push = |name: &str| {
        if groups.len() >= MAX_TRAY_GROUPS || groups.iter().any(|g| g.name == name) {
            return;
        }
        groups.push(TrayGroup {
            name: name.to_owned(),
            silenced: center.is_group_silenced(name, now),
        });
    };
    for lease in center.group_silence_snapshot(now) {
        push(&lease.group);
    }
    for card in center.history().iter().rev() {
        if let Some(key) = card.grouping_key() {
            push(key);
        }
    }
    use crate::history_view::HistoryFilter;
    let count = |filter: HistoryFilter| {
        center
            .history()
            .iter()
            .filter(|item| filter.matches(item, center))
            .count()
    };
    TrayState {
        mode: center.config.focus_mode,
        pending: count(HistoryFilter::Pending),
        running: count(HistoryFilter::Running),
        issues: count(HistoryFilter::Issues),
        failed: count(HistoryFilter::Failed),
        unread: center.unread_count(),
        silenced: center.is_silenced(now),
        manually_silenced: center.is_manually_silenced(now),
        scheduled_until: center
            .quiet_hours_active()
            .then(|| center.config.quiet_hours.end.clone()),
        groups,
    }
}

fn handle_tray_command(command: TrayCommand, cx: &mut App) {
    let Some(slot) = cx.try_global::<AppWindows>().cloned() else {
        return;
    };
    let center = slot.center;
    match command {
        TrayCommand::History => open_history_window(cx),
        TrayCommand::Filter(filter) => {
            if open_island_history(filter, cx) {
                return;
            }
            open_history_window(cx);
            let windows = cx.global::<AppWindows>().clone();
            if let (Some(handle), Some(view)) = (windows.history_window, windows.history_view) {
                let _ = handle.update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.reveal_all(window, cx);
                        view.set_filter(filter, cx);
                    })
                });
            }
        }
        TrayCommand::ToggleFocus => center.update(cx, |actor, cx| {
            use crate::config::FocusMode;
            let mut config = actor.config.clone();
            config.focus_mode = if config.focus_mode == FocusMode::Daily {
                FocusMode::Focus
            } else {
                FocusMode::Daily
            };
            actor.set_config(config, cx)
        }),
        TrayCommand::Settings => open_settings_window(cx),
        TrayCommand::Quit => cx.quit(),
        TrayCommand::MarkAllRead => {
            center.update(cx, |center, cx| {
                center.handle_command(center::Command::MarkAllRead, cx)
            });
        }
        TrayCommand::ToggleSilence => {
            center.update(cx, |center, cx| {
                center.handle_command(center::Command::ToggleSilence, cx)
            });
        }
        TrayCommand::SilenceGroup(group) => {
            let now = cx.background_executor().now();
            let silenced = center.read(cx).is_group_silenced(&group, now);
            center.update(cx, |center, cx| {
                center.handle_command(
                    center::Command::SilenceGroup {
                        group,
                        minutes: if silenced { None } else { Some(60.0) },
                    },
                    cx,
                )
            });
        }
        TrayCommand::TestCard => send_test_notification(&center, cx),
    }
}

pub(crate) fn send_test_notification(center: &Entity<NotificationCenter>, cx: &mut App) {
    let card = model::CardPayload {
        body_markdown: "这条测试通知的横幅将在 8 秒后收起。".into(),
        timeout: Some(8.0),
        ..model::CardPayload::minimal("测试通知")
    };
    center.update(cx, |center, cx| {
        center.handle_command(center::Command::Deliver(Box::new(card), None), cx)
    });
}
#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn compare_stable_versions() {
        use super::release_version;
        assert!(release_version("v0.10.0") > release_version("0.9.5"));
        assert_eq!(release_version("1.0.0-preview"), None);
        assert_eq!(release_version("1.0.0.1"), None);
    }
}
