//! 启动装配：gpui_kit 应用 → 主题 → actor → 三通道 API → 横幅窗口 → 菜单栏托盘。
//!
//! 历史列表面板不在启动时打开。菜单栏「历史记录」才打开它。应用是菜单栏
//! Accessory：不占 Dock，否则 Dock 点击又变成第二条打开历史的路。

mod ack_store;
mod api;
mod atomic_file;
mod card;
mod center;
mod config;
mod dwell;
mod history;
mod history_store;
mod history_view;
mod hub;
mod model;
mod script;
mod settings_view;
mod timefmt;
mod toast;
mod tray;
mod url_ingress;
mod validator;

use std::sync::Arc;

use gpui_kit::*;

use center::{Bridge, NotificationCenter, refresh_appearance};
use config::Config;
use history_view::HistoryView;
use hub::Hub;
use settings_view::SettingsView;
use toast::{ToastRoot, primary_visible_bounds, toast_window_bounds, toast_window_options};
use tray::{StatusTray, TrayCommand};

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

/// 设置面板：普通窗口，可缩放。尺寸固定，不进配置——它自己就是设置的入口。
fn settings_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    let window_size = size(px(760.), px(620.));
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
            title: Some("设置".into()),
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

/// 打开或前置历史面板。Accessory 应用自己不会抢到前台，先 activate。
fn open_history_window(cx: &mut App) {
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
    let Some(center) = cx
        .try_global::<AppWindows>()
        .map(|slot| slot.center.clone())
    else {
        return;
    };
    for url in urls {
        let command = match url_ingress::intent(&url) {
            url_ingress::UrlIntent::Push(item) => Some(center::Command::Deliver(item, None)),
            url_ingress::UrlIntent::Clear(group) => Some(center::Command::Clear(group)),
            url_ingress::UrlIntent::Ignore => None,
        };
        if let Some(command) = command {
            center.update(cx, |center, cx| center.handle_command(command, cx));
        }
    }
}

fn main() {
    let config = Config::load();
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
        let scripts = Arc::new(script::ScriptEngine::new(script::scripts_dir()));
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
        let bounds =
            toast_window_bounds(config.position, primary_visible_bounds(cx), &config.toast);
        let weak = center.downgrade();
        let (toast_handle, _) =
            gpui_kit::open_window(toast_window_options(bounds), cx, move |window, cx| {
                cx.new(|cx| ToastRoot::new(weak, window, cx))
            })
            .expect("failed to open toast window");
        center.update(cx, |center, cx| {
            center.attach_toast_window(toast_handle, cx)
        });

        // 历史面板不在这里开。托盘「历史记录」才开。
        let (tray_tx, mut tray_rx) = futures::channel::mpsc::unbounded();
        if let Some(tray) = StatusTray::install(tray_tx) {
            cx.set_global(tray);
        } else {
            eprintln!("[tray] 菜单栏图标没装上，历史面板没有入口");
        }
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(command) = tray_rx.next().await {
                cx.update(|cx| match command {
                    TrayCommand::History => open_history_window(cx),
                    TrayCommand::Settings => open_settings_window(cx),
                    TrayCommand::Quit => cx.quit(),
                });
            }
        })
        .detach();
    });
    api::cleanup_socket();
}
