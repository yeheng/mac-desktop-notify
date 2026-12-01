//! macOS 平台层：Tauri 没暴露的窗口手术 + 原生材质面。
//!
//! - **非激活面板**（Spike A 已验证）：toast 窗口 `object_setClass` 换成
//!   NSPanel + `NSNonactivatingPanelMask`——点击永不把应用带到前台，
//!   键盘始终归前台 app；批注输入时临时 `makeKey`（borrow_key）。
//! - **屏录隐藏**：`sharingType = NSWindowSharingNone`。
//! - **材质面**（MaterialBackground 的对应物）：卡片玻璃是窗口内、
//!   webview 之下的 NSVisualEffectView 子视图；JS 每帧上报 `[data-surface]`
//!   元素几何（useFrameReporter），这里维护视图集合（建/挪/删）。
//! - **点击穿透**（Spike C 已验证）：全局鼠标监听 hit-test 上报帧，
//!   指针不在任何面上时整窗 `setIgnoresMouseEvents:true`——空白区域点击
//!   落到桌面；同时承担 Swift globalClickMonitor 的「点外收摞」。
//! - **窗口几何**：内容高度驱动窗口尺寸（ToastLayout::frame 钳制与锚定）。

#![cfg(target_os = "macos")]

use std::collections::HashMap;
use std::ffi::CStr;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::NSRect;
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager};

unsafe extern "C" {
    unsafe fn object_setClass(obj: *mut AnyObject, cls: *const AnyObject) -> *const AnyObject;
}

// NSWindowStyleMask::NonactivatingPanel = 1 << 7
const NS_NONACTIVATING_PANEL_MASK: isize = 1 << 7;
// NSWindow.Level.floating：浮于普通窗口之上（系统横幅/调色板同级；仍低于
// 菜单栏与 Dock，不会盖住 notch）。
const NS_FLOATING_WINDOW_LEVEL: isize = 3;
// NSWindow.CollectionBehavior：跟随当前 Space（1<<1）+ 可作全屏 App 的辅助
// 浮层同屏显示（1<<8）——通知因此能在全屏应用之上弹出。
const NS_COLLECTION_OVERLAY: isize = (1 << 1) | (1 << 8);
// NSVisualEffectMaterial：卡片背面固定的磨砂材质（Popover = 6，系统横幅档）。
// 材质选择已移除——各档视觉差异很小，统一用这一档。
const NS_VISUAL_EFFECT_MATERIAL: i64 = 6;
// NSEventMask: mouseMoved 1<<5 | leftMouseDragged 1<<6 | leftMouseDown 1<<1
const MONITOR_MASK: usize = (1 << 5) | (1 << 6) | (1 << 1);
// NSWindowSharingMode::None
const NS_WINDOW_SHARING_NONE: isize = 0;
// NSWindowSharingMode::ReadOnly（窗口默认值：允许读取、不允许写入）
const NS_WINDOW_SHARING_READABLE: isize = 1;
// NSAutoresizingMaskOptions: widthSizable 2 | heightSizable 16
const AUTO_RESIZE_FULL: usize = 2 | 16;

/// toast 窗口的 NSWindow（主线程缓存）。
static NS_WIN: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());
/// 材质容器视图（contentView 之下的承载层，webview 之上是 DOM）。
static SURFACE_HOST: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());
/// 裸指针本身 !Send；所有触碰都发生在主线程，这里显式声明。
#[derive(Clone, Copy)]
struct SurfacePtr(*mut AnyObject);
unsafe impl Send for SurfacePtr {}
impl std::panic::UnwindSafe for SurfacePtr {}
impl std::panic::RefUnwindSafe for SurfacePtr {}

/// id → NSVisualEffectView。
static SURFACES: Mutex<Option<HashMap<String, SurfacePtr>>> = Mutex::new(None);
/// 最近一帧上报（窗口局部、CSS 坐标）——点击穿透的 hit-test 输入。
static LAST_FRAMES: Mutex<Vec<SurfaceFrame>> = Mutex::new(Vec::new());
/// WKWebView 指针（setup 时经 with_webview 缓存）：容器手术失败后
/// contentView 可能被置 nil，webview 会被孤儿化——有缓存指针才能重新挂回。
static WEBVIEW: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());

// ── 系统派生值（主线程问、缓存读） ─────────────────────────────────────

/// 系统派生值（屏幕几何 + 辅助功能开关）。
///
/// 这些值只能从主线程问 AppKit，而广播发生在 tokio actor 任务上——
/// 直接问就是**跨线程摸 AppKit**（NSScreen/NSWorkspace 不是线程安全的，
/// 而广播在每次 hover 进出时都会发生）。所以：主线程问一次、缓存下来，
/// actor 读缓存。
#[derive(Clone, Copy, Debug)]
struct SystemMetrics {
    /// 栈最大高度（逻辑点）：屏幕可视区的 60%。
    max_stack_height: f64,
    /// 系统「减少动态效果」。
    reduce_motion: bool,
    /// 系统「减少透明度」。
    reduce_transparency: bool,
}

static METRICS: Mutex<SystemMetrics> = Mutex::new(SystemMetrics {
    // 首次主线程刷新之前的兜底（1080p 屏的可见高度 × 0.6）。
    max_stack_height: 540.0,
    reduce_motion: false,
    reduce_transparency: false,
});

fn metrics() -> SystemMetrics {
    *METRICS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 主线程专用：向系统要一次派生值，写进缓存。
unsafe fn refresh_metrics_on_main() {
    let (_, _, _, h) = visible_frame_of_main_screen();
    let ws: *mut AnyObject = msg_send![cls(c"NSWorkspace"), sharedWorkspace];
    let (reduce_motion, reduce_transparency) = if ws.is_null() {
        (false, false)
    } else {
        let motion: bool = msg_send![ws, accessibilityDisplayShouldReduceMotion];
        let transparency: bool = msg_send![ws, accessibilityDisplayShouldReduceTransparency];
        (motion, transparency)
    };
    let mut guard = METRICS.lock().unwrap_or_else(|e| e.into_inner());
    guard.max_stack_height = h * crate::layout::ToastLayout::MAX_HEIGHT_FRACTION;
    guard.reduce_motion = reduce_motion;
    guard.reduce_transparency = reduce_transparency;
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceFrame {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub alpha: f64,
    pub radius: f64,
    pub top_only: bool,
}

// ── objc 助手 ───────────────────────────────────────────────────────────

unsafe fn cls(name: &CStr) -> *mut AnyObject {
    let c = objc2::runtime::AnyClass::get(name)
        .unwrap_or_else(|| panic!("class {} not found", name.to_string_lossy()));
    ptr::from_ref(c) as *mut AnyObject
}

/// 查不到返回 null 而非 panic——给「缺席可接受、静默降级」的类用
/// （触觉/声音这类锦上添花的能力绝不能拖垮整个进程）。
unsafe fn cls_opt(name: &CStr) -> *mut AnyObject {
    objc2::runtime::AnyClass::get(name)
        .map(|c| ptr::from_ref(c) as *mut AnyObject)
        .unwrap_or(ptr::null_mut())
}

/// toast 窗口的 NSWindow（主线程缓存）。
///
/// 拿不到就返回 null——**绝不 panic**：这段跑在主线程上，一次 panic
/// 就是整个 App 崩掉。窗口可能被销毁或重建，缓存的指针也会随之失效。
unsafe fn toast_ns_window(app: &AppHandle) -> *mut AnyObject {
    let cached = NS_WIN.load(Ordering::Acquire);
    if !cached.is_null() {
        return cached;
    }
    let Some(window) = app.get_webview_window("toast") else {
        return ptr::null_mut();
    };
    let Ok(raw) = window.ns_window() else {
        return ptr::null_mut();
    };
    let raw = raw as *mut AnyObject;
    NS_WIN.store(raw, Ordering::Release);
    raw
}

unsafe fn container_bounds() -> f64 {
    let host = SURFACE_HOST.load(Ordering::Acquire);
    if host.is_null() {
        return 0.0;
    }
    let bounds: NSRect = msg_send![host, bounds];
    bounds.size.height
}

/// CSS 上坐标 → AppKit 下坐标（窗口局部）。
unsafe fn to_appkit_y(css_y: f64, height: f64) -> f64 {
    container_bounds() - css_y - height
}

/// 从状态快照取（位置/透明度）——actor 广播后永远新鲜。材质固定为
/// NS_VISUAL_EFFECT_MATERIAL，不随设置变化。
fn layout_snapshot_from_state() -> (crate::layout::ToastPosition, f64) {
    if let Some(dto) = crate::notifier::STATE_MIRROR.lock().unwrap().clone() {
        let position = crate::layout::ToastPosition::parse(&dto.settings.position)
            .unwrap_or_default();
        return (position, dto.settings.opacity);
    }
    let config = crate::config::Config::load();
    (config.position, config.toast_opacity)
}

// ── setup ───────────────────────────────────────────────────────────────

pub fn setup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // 缓存 WKWebView：容器手术的任何半完成态都要靠它恢复。
    if let Some(window) = app.get_webview_window("toast") {
        let _ = window.with_webview(|wv| {
            let raw = wv.inner() as *mut AnyObject;
            WEBVIEW.store(raw, Ordering::Release);
        });
    }

    let handle = app.clone();
    app.run_on_main_thread(move || {
        unsafe {
            let win = toast_ns_window(&handle);
            if win.is_null() {
                eprintln!("[platform] toast window missing; panel setup skipped");
                return;
            }
            // 系统派生值（屏幕几何 + 辅助功能开关）的首次快照。
            refresh_metrics_on_main();

            // 1. NSWindow → NSPanel：非激活、按需成 key。
            object_setClass(win, cls(c"NSPanel"));
            let mask: isize = msg_send![win, styleMask];
            let _: () = msg_send![win, setStyleMask: (mask | NS_NONACTIVATING_PANEL_MASK) as i64];
            let _: () = msg_send![win, setBecomesKeyOnlyIfNeeded: true];

            // 1b. 浮层级别 + Space/全屏行为：盖在普通窗口之上、跟随当前 Space、
            //     能在全屏 App 之上同屏显示（原生通知浮层的关键手感）。
            let _: () = msg_send![win, setLevel: NS_FLOATING_WINDOW_LEVEL as i64];
            let _: () = msg_send![win, setCollectionBehavior: NS_COLLECTION_OVERLAY as i64];

            // 2. 屏录/截图隐藏（Swift excludeFromScreenRecording）。
            //    设置项驱动；NC_ALLOW_CAPTURE=1 是调试逃生门（否则
            //    screencapture 验证不了 UI），开着时永不隐藏。
            let exclude = should_exclude_from_screen_recording(
                crate::config::Config::load().screen_recording_exclude,
            );
            apply_sharing_type(win, exclude);

            // 3. 材质容器：懒挂载——等前端第一次上报帧（页面就绪）时再做
            //    contentView 手术（见 ensure_surface_host；WKWebView 的
            //    KVO observer 在启动期未注册完，过早换容器会抛
            //    NSRangeException——实测教训）。
        }
    })?;

    install_mouse_monitor(app.clone());
    reposition(app, 420.0);

    // 皮肤分叉：Windows 11 复刻壳接管上屏，macOS 栈窗口退场（两套互斥）。
    // 复刻壳自身由托盘/设置入口创建，这里只确保 skin=windows 时它已存在。
    if crate::config::Config::load().skin == crate::config::Skin::Windows {
        if let Some(window) = app.get_webview_window("toast") {
            let _ = window.hide();
        }
        // TEMP-TEST: 3 秒后模拟托盘点击（等 webview 就绪，与真实点击时机
        // 一致——boot 即 emit 会丢在 webview 加载完成前）。验完删整段。
        let test_handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            crate::manager::ensure_wincenter(&test_handle, true);
        });
        return Ok(());
    }

    // 不激活、不抢焦点地显示（Swift：面板 orderFront，应用保持后台）。
    if let Some(window) = app.get_webview_window("toast") {
        let _ = window.show();
        let _ = window.set_focus();
    }
    Ok(())
}

/// 按锚点把窗口摆到内容高度对应的框架（ToastLayout 负责钳制与位置）。
/// 命令/回调侧用它排队到主线程；已在主线程时直接调 `apply_frame`。
pub fn reposition(app: &AppHandle, content_height: f64) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || unsafe {
        let win = toast_ns_window(&handle);
        if win.is_null() {
            return;
        }
        apply_frame(win, content_height);
    });
}

/// 无动画地把窗口摆到 (MIN_WIDTH × content_height) 在锚点下的框架。
unsafe fn apply_frame(win: *mut AnyObject, content_height: f64) {
    let visible = visible_frame_of_main_screen();
    let (position, _) = layout_snapshot_from_state();
    let rect = crate::layout::ToastLayout::frame(
        (crate::layout::ToastLayout::MIN_WIDTH, content_height),
        crate::layout::Rect {
            x: visible.0,
            y: visible.1,
            width: visible.2,
            height: visible.3,
        },
        position,
    );
    let nsrect = NSRect::new(
        objc2_foundation::NSPoint::new(rect.x, rect.y),
        objc2_foundation::NSSize::new(rect.width, rect.height),
    );
    let _: () = msg_send![win, setFrame: nsrect, display: false, animate: false];
}

/// 面板上/下屏。位置由内容高度驱动（apply_frame + report_content_height）。
/// 入场/退场动画在 webview 里做——原生搬 WKWebView 窗会掉帧，CSS transform
/// 才是合成器平滑的那条路（见 ToastStack 的整栈滑入）。
pub fn set_window_visible(app: &AppHandle, visible: bool) {
    // 皮肤门控（互斥不变量的 Rust 执行点）：Windows 皮肤下 macOS 栈窗口
    // 不参与上屏。setup 已把它藏好，这里若不拦，actor 每次栈变化的
    // orderFrontRegardless 会把藏好的 toast 再拉起来与复刻壳双弹。
    // wincenter 窗口由前端按广播自驱显隐，无需 Rust 驱动。
    if crate::config::Config::load().skin == crate::config::Skin::Windows {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || unsafe {
        let win = toast_ns_window(&handle);
        if win.is_null() {
            return;
        }
        if visible {
            let _: () = msg_send![win, orderFrontRegardless];
            apply_frame(win, 420.0);
        } else {
            let nil = ptr::null_mut::<AnyObject>();
            let _: () = msg_send![win, orderOut: nil];
        }
    });
}
/// 屏录/截图隐藏的裁决（纯函数，可测）：设置项说要藏、且调试逃生门
/// `NC_ALLOW_CAPTURE` 没开，才真的藏。
pub fn should_exclude_from_screen_recording(config_exclude: bool) -> bool {
    config_exclude && std::env::var("NC_ALLOW_CAPTURE").is_err()
}

/// 设置项变化时重设 sharingType（主线程排队）。入口统一过逃生门裁决，
/// 与 setup 的首装用同一个答案。
pub fn set_screen_recording_exclude(app: &AppHandle, config_exclude: bool) {
    let exclude = should_exclude_from_screen_recording(config_exclude);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || unsafe {
        let win = toast_ns_window(&handle);
        if !win.is_null() {
            apply_sharing_type(win, exclude);
        }
    });
}

/// 主线程专用：给 toast 窗口设置 sharingType。exclude=false 恢复窗口
/// 默认的 ReadOnly（可被录制/截图，但不可被远端写入）。
unsafe fn apply_sharing_type(win: *mut AnyObject, exclude: bool) {
    let mode = if exclude {
        NS_WINDOW_SHARING_NONE
    } else {
        NS_WINDOW_SHARING_READABLE
    };
    let _: () = msg_send![win, setSharingType: mode as i64];
}

unsafe fn visible_frame_of_main_screen() -> (f64, f64, f64, f64) {
    let screen: *mut AnyObject = msg_send![cls(c"NSScreen"), mainScreen];
    if screen.is_null() {
        return (0.0, 0.0, 1440.0, 900.0);
    }
    let vf: NSRect = msg_send![screen, visibleFrame];
    (vf.origin.x, vf.origin.y, vf.size.width, vf.size.height)
}

/// 栈最大高度（逻辑点）：屏幕可视区的 60%（Swift MAX_HEIGHT_FRACTION）。
/// 读主线程缓存的快照——**不在这里问 AppKit**（调用方在 actor 线程上）。
pub fn max_stack_height(_app: &AppHandle) -> f64 {
    metrics().max_stack_height
}

/// 系统「减少动态效果」开关（Swift accessibilityDisplayShouldReduceMotion）。
/// 读主线程缓存的快照。
pub fn system_reduce_motion() -> bool {
    metrics().reduce_motion
}

/// 系统「减少透明度」开关（Swift accessibilityDisplayShouldReduceTransparency）：
/// 开时材质退化为实色（前端据此走不透明底色）。读主线程缓存的快照。
pub fn system_reduce_transparency() -> bool {
    metrics().reduce_transparency
}

// ── 声音 / 触觉 ───────────────────────────────────────────────────────

/// 提示音节流：0.6s 内只响一次（Swift AppDelegate.playSound 同款）。
static LAST_SOUND: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// 呈现提示音：Glass（普通）/ Basso（critical），0.6s 节流；low 不响。
/// 调用方需先判 `config.sound_enabled`。
pub fn play_sound(urgency: crate::model::Urgency) {
    if urgency == crate::model::Urgency::Low {
        return;
    }
    {
        let mut last = LAST_SOUND.lock().unwrap();
        let now = std::time::Instant::now();
        if let Some(prev) = *last {
            if now.duration_since(prev) < std::time::Duration::from_millis(600) {
                return;
            }
        }
        *last = Some(now);
    }
    let name = if urgency == crate::model::Urgency::Critical {
        "Basso"
    } else {
        "Glass"
    };
    let _ = std::thread::spawn(move || unsafe {
        let cname = std::ffi::CString::new(name).ok();
        let Some(cname) = cname else { return };
        let ns: *mut AnyObject = msg_send![cls(c"NSString"), stringWithUTF8String: cname.as_ptr()];
        if ns.is_null() {
            return;
        }
        let sound: *mut AnyObject = msg_send![cls(c"NSSound"), soundNamed: ns];
        if !sound.is_null() {
            let _: () = msg_send![sound, play];
        }
    });
}

/// 触觉反馈（NSHapticFeedbackPerformer）：展开/关闭/展开层叠/滑走时轻戳确认。
/// `kind`：expand / close / deck / swipe。无触控板时为 no-op。
pub fn haptic(kind: &str) {
    // NSHapticFeedbackPattern：Generic=0 / Alignment=1 / LevelChange=2 / Strong=3。
    let pattern: isize = match kind {
        "expand" | "deck" => 0,
        "close" => 2,
        "swipe" => 3,
        _ => 0,
    };
    unsafe {
        // NSHapticFeedbackPerformer 是**协议**而非类（objc_getClass 永远查不到，
        // 曾在这里 panic → 跨 FFI abort）。真正的类是 NSHapticFeedbackManager，
        // defaultPerformer 返回 id<NSHapticFeedbackPerformer>。
        let manager = cls_opt(c"NSHapticFeedbackManager");
        if manager.is_null() {
            return;
        }
        let performer: *mut AnyObject = msg_send![manager, defaultPerformer];
        if performer.is_null() {
            return;
        }
        let _: () = msg_send![performer, performFeedbackPattern: pattern as i64, performanceTime: 0i64];
    }
}

// ── 存在感（锁屏/屏保/睡眠）────────────────────────────────────────────

/// 注册离开/归来信号：锁屏/屏保/睡眠 → SetAway(true)，唤醒/活跃 → false
/// （Swift PresenceMonitor 的 AWAY 源）。block 只捕获一个 bool，经全局
/// stack::send 上行；observer 由通知中心持有，随进程存活。
/// [需真机验证：锁屏/睡眠/屏保三档确实触发。]
pub fn install_presence_monitor(app: &AppHandle) {
    let _ = app.run_on_main_thread(move || unsafe {
        let ws: *mut AnyObject = msg_send![cls(c"NSWorkspace"), sharedWorkspace];
        if ws.is_null() {
            return;
        }
        let center: *mut AnyObject = msg_send![ws, notificationCenter];
        if center.is_null() {
            return;
        }
        for name in [
            "NSWorkspaceSessionDidResignActiveNotification",
            "NSWorkspaceScreensDidSleepNotification",
            "NSWorkspaceWillSleepNotification",
        ] {
            observe_away(center, name, true);
        }
        for name in [
            "NSWorkspaceSessionDidBecomeActiveNotification",
            "NSWorkspaceScreensDidWakeNotification",
            "NSWorkspaceDidWakeNotification",
        ] {
            observe_away(center, name, false);
        }
    });
}

unsafe fn observe_away(center: *mut AnyObject, name: &str, away: bool) {
    let Ok(cname) = std::ffi::CString::new(name) else {
        return;
    };
    let ns_name: *mut AnyObject = msg_send![cls(c"NSString"), stringWithUTF8String: cname.as_ptr()];
    if ns_name.is_null() {
        return;
    }
    let block = block2::RcBlock::new(move |_note: *mut AnyObject| {
        crate::stack::send(crate::stack::StackEvent::SetAway(away));
    });
    let block_ptr = block2::RcBlock::into_raw(block) as *mut AnyObject;
    let nil = ptr::null_mut::<AnyObject>();
    let _observer: *mut AnyObject =
        msg_send![center, addObserverForName: ns_name, object: nil, queue: nil, usingBlock: block_ptr];
}

// ── 全屏探测 ──────────────────────────────────────────────────────────

unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut AnyObject;
    fn CGRectMakeWithDictionaryRepresentation(bounds: *const AnyObject, out: *mut NSRect) -> bool;
    fn CFRelease(obj: *const AnyObject);
}

/// 前台是否有铺满主屏的全屏应用（CGWindowList：layer 0 窗口 bounds ≈ 主屏）。
/// [需真机验证：进入/退出全屏 App 时确实翻转。]
pub fn fullscreen_app_active() -> bool {
    unsafe {
        let screen: *mut AnyObject = msg_send![cls(c"NSScreen"), mainScreen];
        if screen.is_null() {
            return false;
        }
        let sframe: NSRect = msg_send![screen, frame];
        // .optionOnScreenOnly = 1<<0；relativeTo = kCGNullWindowID = 0。
        let arr = CGWindowListCopyWindowInfo(1, 0);
        if arr.is_null() {
            return false;
        }
        let count: usize = msg_send![arr, count];
        let layer_key = nsstring("kCGWindowLayer");
        let bounds_key = nsstring("kCGWindowBounds");
        let mut found = false;
        let mut i = 0;
        while i < count {
            let dict: *mut AnyObject = msg_send![arr, objectAtIndex: i];
            let layer_num: *mut AnyObject = msg_send![dict, objectForKey: layer_key];
            let layer: i64 = if layer_num.is_null() { -1 } else { msg_send![layer_num, integerValue] };
            if layer == 0 {
                let bounds_val: *mut AnyObject = msg_send![dict, objectForKey: bounds_key];
                if !bounds_val.is_null() {
                    let mut rect =
                        NSRect::new(objc2_foundation::NSPoint::new(0.0, 0.0), objc2_foundation::NSSize::new(0.0, 0.0));
                    if CGRectMakeWithDictionaryRepresentation(bounds_val as *const AnyObject, &mut rect)
                        && (rect.size.width - sframe.size.width).abs() < 2.0
                        && (rect.size.height - sframe.size.height).abs() < 2.0
                    {
                        found = true;
                        break;
                    }
                }
            }
            i += 1;
        }
        CFRelease(arr as *const AnyObject);
        found
    }
}

unsafe fn nsstring(s: &str) -> *mut AnyObject {
    let Ok(c) = std::ffi::CString::new(s) else {
        return ptr::null_mut();
    };
    msg_send![cls(c"NSString"), stringWithUTF8String: c.as_ptr()]
}

/// 系统监视：每 2s 探一次全屏 + 刷新一次系统派生值。
///
/// 全屏探测走 CoreGraphics（线程安全）；派生值刷新必须回主线程问
/// AppKit——这两件事共用一个节拍、一个线程。
pub fn start_system_monitor(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last = fullscreen_app_active();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let fs = fullscreen_app_active();
            if fs != last {
                last = fs;
                crate::stack::send(crate::stack::StackEvent::SetFullscreen(fs));
            }
            let _ = app.run_on_main_thread(move || unsafe {
                refresh_metrics_on_main();
            });
        }
    });
}

// ── 系统通知中心镜像 ────────────────────────────────────────────────────

/// 镜像一条到系统通知中心（Swift NativeNotifier）：identifier = 消息 id
/// （同 id 原地更新，不堆叠）、thread = group、正文 = 拍平摘要、low 无声。
/// 授权即时请求（首次补发时弹一次）。路由（何时发）在 stack 的
/// should_mirror_to_system。
/// [需真机验证：授权弹窗 / 原地更新 / 线程分组 / 声音只响一次。]
pub fn post_system_notification(item: &crate::model::CardPayload) {
    // 首次补发时即时请求授权（之后由系统记住；Swift 同款 just-in-time）。
    static AUTH_REQUESTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if AUTH_REQUESTED.set(()).is_ok() {
        request_notification_authorization();
    }
    let title = item.title.clone();
    let flat = item.body_markdown.replace(['\n', '\r'], " ");
    let body = crate::model::truncate(flat.replace(['#', '*', '`', '~'], "").trim(), 200);
    let id = item.id.to_string();
    let group = item.group.clone();
    let low = item.urgency == crate::model::Urgency::Low;
    std::thread::spawn(move || unsafe {
        let center: *mut AnyObject =
            msg_send![cls(c"UNUserNotificationCenter"), currentNotificationCenter];
        if center.is_null() {
            return;
        }
        let content: *mut AnyObject = msg_send![cls(c"UNMutableNotificationContent"), new];
        if content.is_null() {
            return;
        }
        let _: () = msg_send![content, setTitle: nsstring(&title)];
        let _: () = msg_send![content, setBody: nsstring(&body)];
        if let Some(g) = &group {
            let _: () = msg_send![content, setThreadIdentifier: nsstring(g)];
        }
        if !low {
            let sound: *mut AnyObject = msg_send![cls(c"UNNotificationSound"), defaultSound];
            let _: () = msg_send![content, setSound: sound];
        }
        let nil = ptr::null_mut::<AnyObject>();
        let request: *mut AnyObject = msg_send![cls(c"UNNotificationRequest"), requestWithIdentifier: nsstring(&id), content: content, trigger: nil];
        if request.is_null() {
            return;
        }
        let done = block2::RcBlock::new(|_err: *mut AnyObject| {});
        let done = block2::RcBlock::into_raw(done) as *mut AnyObject;
        let _: () = msg_send![center, addNotificationRequest: request, withCompletionHandler: done];
    });
}

/// 请求系统通知授权（即时：首次补发时由前端/入口触发一次）。badge|sound|alert。
/// [需真机验证：授权对话框在首次补发时弹出。]
pub fn request_notification_authorization() {
    std::thread::spawn(|| unsafe {
        let center: *mut AnyObject =
            msg_send![cls(c"UNUserNotificationCenter"), currentNotificationCenter];
        if center.is_null() {
            return;
        }
        let opts: u64 = (1 << 0) | (1 << 1) | (1 << 2);
        let granted = block2::RcBlock::new(|_ok: objc2::runtime::Bool, _err: *mut AnyObject| {});
        let granted = block2::RcBlock::into_raw(granted) as *mut AnyObject;
        let _: () = msg_send![center, requestAuthorizationWithOptions: opts, completionHandler: granted];
    });
}

/// 首次需要材质面时执行容器手术：contentView(webview) 挪进 NSView 容器，
/// 效果视图插在 webview 之下。页面已就绪时 WKWebView 的 window observer
/// 已完成注册，搬迁不再触发 NSRangeException。
unsafe fn ensure_surface_host() -> bool {
    let existing = SURFACE_HOST.load(Ordering::Acquire);
    if !existing.is_null() {
        return true;
    }
    let win = NS_WIN.load(Ordering::Acquire);
    let webview = WEBVIEW.load(Ordering::Acquire);
    if win.is_null() || webview.is_null() {
        return false;
    }

    let win_addr = win as usize;
    let wv_addr = webview as usize;
    let result = objc2::exception::catch(move || {
        let win = win_addr as *mut AnyObject;
        let webview = wv_addr as *mut AnyObject;
        // 手术的半完成态收敛表（首次失败的 setContentView 可能中途抛异常）：
        //   a) contentView == webview     → 正常首次：腾挪进新容器
        //   b) contentView == nil         → webview 被孤儿化：新容器 + 挂回
        //   c) contentView 是旧 host      → 复用它，只把 webview 挂回
        let current: *mut AnyObject = msg_send![win, contentView];
        let host: *mut AnyObject = if current.is_null() {
            let frame: NSRect = msg_send![win, frame];
            let host: *mut AnyObject = msg_send![cls(c"NSView"), alloc];
            let host: *mut AnyObject = msg_send![host, initWithFrame: frame];
            let _: () = msg_send![host, setAutoresizingMask: AUTO_RESIZE_FULL as u64];
            let _: () = msg_send![win, setContentView: host];
            host
        } else if current == webview {
            let frame: NSRect = msg_send![win, frame];
            let host: *mut AnyObject = msg_send![cls(c"NSView"), alloc];
            let host: *mut AnyObject = msg_send![host, initWithFrame: frame];
            let _: () = msg_send![host, setAutoresizingMask: AUTO_RESIZE_FULL as u64];
            let _: () = msg_send![webview, retain];
            let _: () = msg_send![win, setContentView: host];
            let _: () = msg_send![host, addSubview: webview];
            let _: () = msg_send![webview, release];
            host
        } else {
            current // 旧 host：复用
        };
        let _: () = msg_send![webview, setAutoresizingMask: AUTO_RESIZE_FULL as u64];
        if webview != current {
            let _: () = msg_send![host, addSubview: webview];
        }
        SURFACE_HOST.store(host, Ordering::Release);
    });
    match result {
        Ok(()) => {
            eprintln!("[platform] surface host attached");
            true
        }
        Err(e) => {
            eprintln!("[platform] surface host attach FAILED: {e:?}");
            false
        }
    }
}

// ── 材质面 ──────────────────────────────────────────────────────────────

/// JS 每帧上报 `[data-surface]` 几何：建/挪/删 NSVisualEffectView。
///
/// **面账本（`SURFACES`）是 Rust 侧的唯一真源，且必须独立于 ObjC 调用
/// 的成败。** 旧实现在一个 `catch` 闭包里把整张表 `.take()` 走，然后
/// 在闭包里做 ObjC 调用、最后才写回——中途一旦抛 ObjC 异常，表就永远
/// 回不去：原生面全部孤儿化（还在视图层级里、永远不被释放），下一帧又
/// 按 id 重建一批 → 双重毛玻璃 + 内存泄漏。代码里明明已经给宿主视图
/// 写过一份「半完成态收敛表」，却漏了面账本这一半。
///
/// 现在的顺序：**先算清谁活着谁死了 → 把账本落定 → 再做 ObjC 的活**。
/// 任何一次 ObjC 调用抛异常都只影响它自己，账本永远一致。
#[tauri::command]
pub fn report_frames(app: AppHandle, frames: Vec<SurfaceFrame>) -> Result<(), String> {
    *LAST_FRAMES.lock().unwrap() = frames.clone();
    let (_, opacity) = layout_snapshot_from_state();

    let _ = app.run_on_main_thread(move || unsafe {
        if !ensure_surface_host() {
            return;
        }
        let host = SURFACE_HOST.load(Ordering::Acquire);
        if host.is_null() {
            return;
        }

        // 1) 取出现有账本：新面在这里被创建，复用的面原样拿回。
        let mut existing: HashMap<String, SurfacePtr> = {
            let mut guard = SURFACES.lock().unwrap_or_else(|e| e.into_inner());
            guard.take().unwrap_or_default()
        };

        let mut alive: Vec<(String, SurfacePtr)> = Vec::with_capacity(frames.len());
        for frame in &frames {
            let id = frame.id.clone();
            let view = match existing.remove(&id) {
                Some(v) => Some(v.0),
                None => {
                    // 分配可能抛（ObjC 异常）：这一张跳过，不影响其它面。
                    let host_addr = host as usize;
                    match objc2::exception::catch(move || {
                        let host = host_addr as *mut AnyObject;
                        let v: *mut AnyObject = msg_send![cls(c"NSVisualEffectView"), alloc];
                        let v: *mut AnyObject = msg_send![v, initWithFrame: NSRect::new(objc2_foundation::NSPoint::new(0.0, 0.0), objc2_foundation::NSSize::new(0.0, 0.0))];
                        let _: () = msg_send![v, setWantsLayer: true];
                        let _: () = msg_send![v, setState: 1i64]; // NSVisualEffectStateActive
                        let _: () = msg_send![v, setBlendingMode: 1i64]; // behindWindow
                        let _: () = msg_send![host, addSubview: v];
                        v
                    }) {
                        Ok(v) if !v.is_null() => Some(v),
                        Ok(_) => None,
                        Err(e) => {
                            eprintln!("[platform] surface alloc FAILED: {e:?}");
                            None
                        }
                    }
                }
            };
            if let Some(v) = view {
                alive.push((id, SurfacePtr(v)));
            }
        }

        // 2) 账本落定：活着的全部登记；existing 里剩下的是消失的面。
        let dead: Vec<SurfacePtr> = existing.into_values().collect();
        let views: HashMap<String, SurfacePtr> = alive.into_iter().collect();
        *SURFACES.lock().unwrap_or_else(|e| e.into_inner()) = Some(views.clone());

        // 3) 几何 / alpha / 圆角。逐张设置：一张抛异常只影响它自己，
        //    账本已经落定，不会留下孤儿面。
        for frame in &frames {
            let Some(entry) = views.get(&frame.id).copied() else {
                continue;
            };
            let view = entry.0;
            // 几何（CSS 上坐标 → AppKit 下坐标）。
            let rect = NSRect::new(
                objc2_foundation::NSPoint::new(frame.x, to_appkit_y(frame.y, frame.height)),
                objc2_foundation::NSSize::new(frame.width, frame.height),
            );
            let _: () = msg_send![view, setFrame: rect];
            // 材质固定（Popover），透明度：卡片/边缘乘设置值，关闭圆盘保持原样。
            let _: () = msg_send![view, setMaterial: NS_VISUAL_EFFECT_MATERIAL];
            let final_alpha = if frame.id.starts_with("close-") {
                frame.alpha
            } else {
                frame.alpha * opacity
            };
            let _: () = msg_send![view, setAlphaValue: final_alpha];
            // 圆角：topOnly 时只圆上两角（AppKit 的 MinXMaxY/MaxXMaxY）。
            let layer: *mut AnyObject = msg_send![view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: frame.radius];
                let mask: u64 = if frame.top_only { 0x4 | 0x8 } else { 0xF };
                let _: () = msg_send![layer, setMaskedCorners: mask];
                let _: () = msg_send![layer, setMasksToBounds: true];
            }
        }

        // 4) 释放消失的面：移出层级并释放。
        for view in dead {
            let view = view.0;
            let _: () = msg_send![view, removeFromSuperview];
            let _: () = msg_send![view, release];
        }
    });
    Ok(())
}

/// 内容高度变化 → 窗口随内容伸缩（Swift StackHostingView.onLayout 对应物）。
#[tauri::command]
pub fn report_content_height(app: AppHandle, height: f64) -> Result<(), String> {
    reposition(&app, height);
    Ok(())
}

// ── 点击穿透 + 点外收摞 ────────────────────────────────────────────────

unsafe fn hit_test(mouse_x: f64, mouse_y: f64) -> bool {
    let host_h = container_bounds();
    if host_h <= 0.0 {
        return false;
    }
    let frames = LAST_FRAMES.lock().unwrap().clone();
    frames.iter().any(|f| {
        let y = host_h - f.y - f.height;
        mouse_x >= f.x
            && mouse_x <= f.x + f.width
            && mouse_y >= y
            && mouse_y <= y + f.height
    })
}

unsafe fn set_ignores_cursor_events(ignore: bool) {
    let win = NS_WIN.load(Ordering::Acquire);
    if win.is_null() {
        return;
    }
    let _: () = msg_send![win, setIgnoresMouseEvents: ignore];
}

fn install_mouse_monitor(app: AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        unsafe {
            let block = block2::RcBlock::new(move |_evt: *mut AnyObject| {
                let mouse: objc2_foundation::NSPoint =
                    msg_send![cls(c"NSEvent"), mouseLocation];
                // 全局坐标 → 窗口局部（AppKit 下坐标）。
                let win = NS_WIN.load(Ordering::Acquire);
                if win.is_null() {
                    return;
                }
                let frame: NSRect = msg_send![win, frame];
                let local_x = mouse.x - frame.origin.x;
                let local_y = mouse.y - frame.origin.y;
                if local_x < 0.0 || local_y < 0.0 || local_x > frame.size.width || local_y > frame.size.height {
                    // 指针在窗外：点外收摞（Swift globalClickMonitor 语义）。
                    set_ignores_cursor_events(true);
                    let _ = handle.emit("platform://outside-click", ());
                    return;
                }
                let inside = hit_test(local_x, local_y);
                set_ignores_cursor_events(!inside);
            });
            let raw = block2::RcBlock::into_raw(block) as *mut AnyObject;
            let nsevent = cls(c"NSEvent");
            let _token: *mut AnyObject = msg_send![
                nsevent,
                addGlobalMonitorForEventsMatchingMask: MONITOR_MASK as u64,
                handler: raw
            ];
        }
    });
}

// ── key 借还 / URL ──────────────────────────────────────────────────────

/// 批注输入需要键盘：面板临时成为 key 窗口（不激活应用）。
#[tauri::command]
pub fn borrow_key(app: AppHandle) -> Result<(), String> {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || unsafe {
        let win = toast_ns_window(&handle);
        if win.is_null() {
            return;
        }
        let _: () = msg_send![win, makeKeyAndOrderFront: ptr::null_mut::<AnyObject>()];
    });
    Ok(())
}

#[tauri::command]
pub fn release_key(app: AppHandle) -> Result<(), String> {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || unsafe {
        let win = toast_ns_window(&handle);
        if win.is_null() {
            return;
        }
        let _: () = msg_send![win, resignKeyWindow];
    });
    Ok(())
}

/// 直接打开（performAction 路径用，不经命令层）。
pub fn open_url_direct(url: &str) {
    unsafe { open_url_inner(url) };
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    open_url_direct(&url);
    Ok(())
}

unsafe fn open_url_inner(url: &str) {
    let parsed = match url::Url::parse(url) {
        Ok(p) => p,
        Err(_) => return,
    };
    let s: *mut AnyObject = msg_send![cls(c"NSString"), stringWithUTF8String: parsed.as_str().as_ptr() as *const std::os::raw::c_char];
    let nsurl: *mut AnyObject = msg_send![cls(c"NSURL"), URLWithString: s];
    let ws: *mut AnyObject = msg_send![cls(c"NSWorkspace"), sharedWorkspace];
    let _: () = msg_send![ws, openURL: nsurl];
}

#[cfg(test)]
mod tests {
    use super::*;

    // 强制链接 AppKit，保证类在测试进程里已注册。
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    /// 回归：NSHapticFeedbackPerformer 是协议不是类——曾用 cls() 查它，
    /// 查不到直接 panic 并 abort 整个 app。
    #[test]
    fn haptic_performer_is_protocol_not_class() {
        assert!(objc2::runtime::AnyClass::get(c"NSHapticFeedbackPerformer").is_none());
        assert!(objc2::runtime::AnyClass::get(c"NSHapticFeedbackManager").is_some());
    }

    #[test]
    fn haptic_never_panics() {
        for kind in ["expand", "close", "deck", "swipe", "bogus"] {
            haptic(kind);
        }
    }

    /// 屏录隐藏的裁决：设置项开 → 藏；NC_ALLOW_CAPTURE=1 逃生门压过一切；
    /// 设置项关 → 不藏。测试进程里没有别的用例依赖这个变量。
    #[test]
    fn sharing_decision_honors_config_and_escape_hatch() {
        std::env::set_var("NC_ALLOW_CAPTURE", "1");
        assert!(
            !should_exclude_from_screen_recording(true),
            "逃生门开着时即使设置项要藏也不藏"
        );
        std::env::remove_var("NC_ALLOW_CAPTURE");
        assert!(should_exclude_from_screen_recording(true));
        assert!(!should_exclude_from_screen_recording(false));
    }
}

