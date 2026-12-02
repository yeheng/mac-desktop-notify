//! 启动装配：gpui_kit 应用 → 主题 → actor → 三通道 API → 横幅窗口 → 菜单栏托盘。
//!
//! 历史列表面板不在启动时打开。菜单栏「历史记录」才打开它。应用是菜单栏
//! Accessory：不占 Dock，否则 Dock 点击又变成第二条打开历史的路。

mod ack_store;
mod api;
mod card;
mod center;
mod config;
mod dwell;
mod history;
mod history_store;
mod history_view;
mod hub;
mod model;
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
use toast::{ToastRoot, toast_window_bounds};
use tray::{StatusTray, TrayCommand};

actions!(gpui_nc, [Quit]);

/// 托盘和深链找到 actor 与历史面板窗口的把手。
#[derive(Clone)]
struct HistoryCenter {
    center: Entity<NotificationCenter>,
    /// 面板窗口关掉后句柄就失效了——`update` 会报 Err，那时再开新的。
    history_window: Option<AnyWindowHandle>,
}

impl Global for HistoryCenter {}

impl Global for StatusTray {}

fn primary_visible_bounds(cx: &App) -> Bounds<Pixels> {
    cx.primary_display()
        .map(|display| display.visible_bounds())
        .unwrap_or_else(|| Bounds {
            origin: point(px(0.), px(0.)),
            size: size(px(1280.), px(800.)),
        })
}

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

/// 横幅窗口：透明的 PopUp 面板——macOS 上是 `NonactivatingPanel` +
/// `NSPopUpWindowLevel`，点它不抢当前应用焦点，全屏空间也可见。
fn toast_window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // 不给 titlebar：gpui 默认的 Titled|FullSizeContentView 不带任何红绿灯。
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

/// 打开或前置历史面板。Accessory 应用自己不会抢到前台，先 activate。
fn open_history_window(cx: &mut App) {
    cx.activate(true);
    let Some(mut slot) = cx.try_global::<HistoryCenter>().cloned() else {
        return;
    };
    if let Some(handle) = slot.history_window
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let center = slot.center.clone();
    let window_size = {
        let settings = slot.center.read(cx).config.history_window.clone();
        size(px(settings.width), px(settings.height))
    };
    let (handle, _) = gpui_kit::open_window(
        history_window_options(primary_visible_bounds(cx), window_size),
        cx,
        move |window, cx| cx.new(|cx| HistoryView::new(center, window, cx)),
    )
    .expect("failed to open history window");
    slot.history_window = Some(handle);
    cx.set_global(slot);
}

/// `notch-notify://` 深链的处理：只有 bundle 声明了 CFBundleURLTypes 才会被派发。
fn handle_open_urls(cx: &mut App, urls: Vec<String>) {
    let Some(center) = cx
        .try_global::<HistoryCenter>()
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
        // 菜单栏工具：窗口还能开，但不占 Dock。关掉历史面板也不退进程。
        cx.set_activation_policy(ActivationPolicy::Accessory);
        cx.set_quit_mode(QuitMode::Explicit);
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let config = Config::load();
        refresh_appearance(&config, None, cx);

        // 单 actor、单通道：API 线程、横幅、面板、时钟都从这里进。
        let hub = Arc::new(Hub::new());
        let store = history_store::NotificationHistoryStore::new(config::history_path());
        let center = cx.new(|cx| NotificationCenter::new(cx, config.clone(), hub.clone(), store));
        cx.set_global(HistoryCenter {
            center: center.clone(),
            history_window: None,
        });
        let (bridge, requests) = Bridge::channel();
        center::pump(cx, &center, requests);
        let bridge: Arc<dyn api::ApiBridge> = Arc::new(bridge);
        api::start(bridge, hub, &config);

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
                    TrayCommand::Quit => cx.quit(),
                });
            }
        })
        .detach();
    });
    api::cleanup_socket();
}
