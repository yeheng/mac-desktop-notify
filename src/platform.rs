//! 平台出口：通知中心要 AppKit 做事的地方都收在这里。
//!
//! 现在两件：把某个应用切到前台（动作按钮「回到终端」），以及放一声提示音。
//! 它们都不经过 `cx.open_url`——那会把 bundle id / 声音名当 URL 解释；也不走
//! 脚本——切应用与放声音不该顺带跑一段用户代码。
//!
//! 测试构建里这些出口只记账，不碰 AppKit：actor 的状态迁移照样可断言。

/// 把 bundle id 对应的应用切到前台。已经在跑就激活它，没在跑就按 bundle id
/// 启动。返回有没有找到这个应用。
pub fn focus_app(bundle_id: &str) -> bool {
    #[cfg(test)]
    {
        test_recorder::record_focus(bundle_id);
        true
    }
    #[cfg(not(test))]
    {
        macos::focus_app(bundle_id)
    }
}

/// 放一声系统提示音（`/System/Library/Sounds/<名字>.aiff`）。名字认不出就
/// 不出声并返回 false——不存在的名字不该让一条通知推送失败。
pub fn play_sound(name: &str) -> bool {
    #[cfg(test)]
    {
        test_recorder::record_sound(name);
        true
    }
    #[cfg(not(test))]
    {
        macos::play_sound(name)
    }
}

/// 有没有屏幕正在被录制 / 共享（`NSScreen.isCaptured`，macOS 12+）。
/// 录屏时通知内容不上屏——见 `NotificationCenter` 的脱敏。
pub fn screen_is_captured() -> bool {
    #[cfg(test)]
    {
        test_recorder::captured()
    }
    #[cfg(not(test))]
    {
        macos::screen_is_captured()
    }
}

/// 开机自启：注册 / 注销当前 .app（`SMAppService.mainAppService`）。
/// 裸二进制（`cargo run`）没有 bundle，注册会失败——返回 false，不算错误。
pub fn set_launch_at_login(enabled: bool) -> bool {
    #[cfg(test)]
    {
        test_recorder::record_login_item(enabled);
        true
    }
    #[cfg(not(test))]
    {
        macos::set_launch_at_login(enabled)
    }
}

/// 用 Quartz 获取指针所在的显示器 ID，避免在 AppKit 和 GPUI 之间换算坐标。
pub fn pointer_display() -> Option<gpui_kit::DisplayId> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreate(source: *const c_void) -> *const c_void;
        fn CGEventGetLocation(event: *const c_void) -> Point;
        fn CGGetDisplaysWithPoint(
            point: Point,
            max: u32,
            displays: *mut u32,
            count: *mut u32,
        ) -> i32;
        fn CFRelease(object: *const c_void);
    }
    // SAFETY: 事件由 Create 持有，读取位置后释放。列表缓冲区只允许写入一项。
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let point = CGEventGetLocation(event);
        CFRelease(event);
        let (mut id, mut count) = (0, 0);
        let result = CGGetDisplaysWithPoint(point, 1, &mut id, &mut count);
        (result == 0 && count == 1).then(|| gpui_kit::DisplayId::new(id.into()))
    }
}

#[cfg(not(test))]
mod macos {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use std::ffi::CString;

    // SMAppService 在 ServiceManagement 框架里；不显式链接的话运行时找不到这个类。
    #[link(name = "ServiceManagement", kind = "framework")]
    unsafe extern "C" {}

    /// `NSApplicationActivateAllWindows`：把它的窗口一起前置。不带
    /// `IgnoringOtherApps`（macOS 14 起已废弃），本应用是菜单栏 accessory，
    /// 激活别人不需要越过自己。
    const ACTIVATE_ALL_WINDOWS: u64 = 1 << 0;

    pub fn focus_app(bundle_id: &str) -> bool {
        let Ok(c_bundle) = CString::new(bundle_id) else {
            return false;
        };
        // SAFETY: 全部是 AppKit 的公开消息；`sharedWorkspace` 与
        // `stringWithUTF8String:` 返回的对象由 AppKit 持有（autorelease），
        // 我们只在本次调用里用，不跨线程保存。指针为空时逐个早退。
        unsafe {
            let Some(workspace_class) = AnyClass::get(c"NSWorkspace") else {
                return false;
            };
            let Some(string_class) = AnyClass::get(c"NSString") else {
                return false;
            };
            let workspace: *mut AnyObject = msg_send![workspace_class, sharedWorkspace];
            if workspace.is_null() {
                return false;
            }
            let identifier: *mut AnyObject =
                msg_send![string_class, stringWithUTF8String: c_bundle.as_ptr()];
            if identifier.is_null() {
                return false;
            }
            let running: *mut AnyObject =
                msg_send![workspace, runningApplicationWithBundleIdentifier: identifier];
            if !running.is_null() {
                let activated: bool = msg_send![running, activateWithOptions: ACTIVATE_ALL_WINDOWS];
                return activated;
            }
            // 没在跑：让系统按 bundle id 找到它再打开（`openURL:` 仍是
            // NSWorkspace 上可用的入口，签名简单、没有 block）。
            let url: *mut AnyObject =
                msg_send![workspace, URLForApplicationWithBundleIdentifier: identifier];
            if url.is_null() {
                return false;
            }
            let opened: bool = msg_send![workspace, openURL: url];
            opened
        }
    }

    pub fn play_sound(name: &str) -> bool {
        let Ok(c_name) = CString::new(name) else {
            return false;
        };
        // SAFETY: `soundNamed:` 对不存在的名字返回 nil（不是异常），`play`
        // 是同步的 BOOL。对象由 AppKit 持有，这里不保存。
        unsafe {
            let Some(sound_class) = AnyClass::get(c"NSSound") else {
                return false;
            };
            let Some(string_class) = AnyClass::get(c"NSString") else {
                return false;
            };
            let ns_name: *mut AnyObject =
                msg_send![string_class, stringWithUTF8String: c_name.as_ptr()];
            if ns_name.is_null() {
                return false;
            }
            let sound: *mut AnyObject = msg_send![sound_class, soundNamed: ns_name];
            if sound.is_null() {
                return false;
            }
            let played: bool = msg_send![sound, play];
            played
        }
    }

    pub fn screen_is_captured() -> bool {
        // SAFETY: `screens` 是 NSArray，`count` / `objectAtIndex:` 是它的公开
        // 消息；`isCaptured` 是 macOS 12 才有的属性，所以先问类认不认这个
        // 选择子——老系统上直接当作「没在录屏」，不能对着不存在的选择子发消息。
        unsafe {
            let Some(screen_class) = AnyClass::get(c"NSScreen") else {
                return false;
            };
            let captured = Sel::register(c"isCaptured");
            let responds: bool = msg_send![screen_class, instancesRespondToSelector: captured];
            if !responds {
                return false;
            }
            let screens: *mut AnyObject = msg_send![screen_class, screens];
            if screens.is_null() {
                return false;
            }
            let count: usize = msg_send![screens, count];
            (0..count).any(|index| {
                let screen: *mut AnyObject = msg_send![screens, objectAtIndex: index];
                !screen.is_null() && {
                    let captured: bool = msg_send![screen, isCaptured];
                    captured
                }
            })
        }
    }

    pub fn set_launch_at_login(enabled: bool) -> bool {
        // SAFETY: `SMAppService` 是 macOS 13+ 的类；老系统上 `AnyClass::get`
        // 返回 None，直接什么都不做。`registerAndReturnError:` /
        // `unregisterAndReturnError:` 的错误指针传 null（我们只要成败）。
        unsafe {
            let Some(service_class) = AnyClass::get(c"SMAppService") else {
                return false;
            };
            let service: *mut AnyObject = msg_send![service_class, mainAppService];
            if service.is_null() {
                return false;
            }
            let ok: bool = if enabled {
                msg_send![service, registerAndReturnError: std::ptr::null_mut::<AnyObject>()]
            } else {
                msg_send![service, unregisterAndReturnError: std::ptr::null_mut::<AnyObject>()]
            };
            ok
        }
    }
}

/// 测试里记下「切了哪个应用 / 放了哪声 / 录屏状态 / 自启开关」。线程局部：
/// actor 只在主线程跑，测试之间互不串。
#[cfg(test)]
pub mod test_recorder {
    use std::cell::{Cell, RefCell};

    thread_local! {
        static FOCUSED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static SOUNDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static LOGIN_ITEMS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
        static CAPTURED: Cell<bool> = const { Cell::new(false) };
    }

    pub fn record_focus(bundle_id: &str) {
        FOCUSED.with(|focused| focused.borrow_mut().push(bundle_id.to_owned()));
    }

    /// 取走本线程记下的调用（顺手清空）。
    pub fn take_focused() -> Vec<String> {
        FOCUSED.with(|focused| std::mem::take(&mut *focused.borrow_mut()))
    }

    pub fn record_sound(name: &str) {
        SOUNDS.with(|sounds| sounds.borrow_mut().push(name.to_owned()));
    }

    pub fn take_sounds() -> Vec<String> {
        SOUNDS.with(|sounds| std::mem::take(&mut *sounds.borrow_mut()))
    }

    pub fn record_login_item(enabled: bool) {
        LOGIN_ITEMS.with(|items| items.borrow_mut().push(enabled));
    }

    pub fn take_login_items() -> Vec<bool> {
        LOGIN_ITEMS.with(|items| std::mem::take(&mut *items.borrow_mut()))
    }

    pub fn set_captured(value: bool) {
        CAPTURED.with(|captured| captured.set(value));
    }

    pub fn captured() -> bool {
        CAPTURED.with(Cell::get)
    }
}
