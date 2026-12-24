//! 全局热键：Carbon 的 `RegisterEventHotKey`。
//!
//! 不用 `CGEventTap`——那要辅助功能权限，装一次要重启，用户不会为了一个
//! 快捷键去开。Carbon 热键是系统级注册：**不需要任何权限**，也不吞别人的键
//! （注册失败就是失败，不会抢走别的应用的组合键）。
//!
//! 写法是 `cmd+shift+n` 这样的小语法，解析是纯函数（可测）；注册与回调是
//! 薄薄一层 FFI。默认**不注册**任何热键——⌘⇧N 在很多应用里是「新建窗口」，
//! 通知中心不该默认抢它。

use std::sync::Mutex;

use std::sync::mpsc::Sender;

/// 热键能触发什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    /// 打开历史面板。
    History,
    /// 全局静默开 / 关。
    ToggleSilence,
}

/// 解析好的热键：虚拟键码 + 修饰键掩码（Carbon 的 `cmdKey` 等）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub key_code: u32,
    pub modifiers: u32,
}

const CMD_KEY: u32 = 0x0100;
const SHIFT_KEY: u32 = 0x0200;
const OPTION_KEY: u32 = 0x0800;
const CONTROL_KEY: u32 = 0x1000;

/// 字母数字与常用键的 ANSI 虚拟键码（`Carbon/HIToolbox/Events.h` 的 `kVK_*`）。
/// 数字键只看主键盘那一排——小键盘的码不一样，配置里也不区分。
const KEY_CODES: [(&str, u32); 56] = [
    ("a", 0x00),
    ("s", 0x01),
    ("d", 0x02),
    ("f", 0x03),
    ("h", 0x04),
    ("g", 0x05),
    ("z", 0x06),
    ("x", 0x07),
    ("c", 0x08),
    ("v", 0x09),
    ("b", 0x0B),
    ("q", 0x0C),
    ("w", 0x0D),
    ("e", 0x0E),
    ("r", 0x0F),
    ("y", 0x10),
    ("t", 0x11),
    ("1", 0x12),
    ("2", 0x13),
    ("3", 0x14),
    ("4", 0x15),
    ("6", 0x16),
    ("5", 0x17),
    ("=", 0x18),
    ("9", 0x19),
    ("7", 0x1A),
    ("-", 0x1B),
    ("8", 0x1C),
    ("0", 0x1D),
    ("]", 0x1E),
    ("o", 0x1F),
    ("u", 0x20),
    ("[", 0x21),
    ("i", 0x22),
    ("p", 0x23),
    ("l", 0x25),
    ("j", 0x26),
    ("k", 0x28),
    (";", 0x29),
    (",", 0x2B),
    ("/", 0x2C),
    ("n", 0x2D),
    ("m", 0x2E),
    (".", 0x2F),
    ("return", 0x24),
    ("tab", 0x30),
    ("space", 0x31),
    ("delete", 0x33),
    ("escape", 0x35),
    ("f1", 0x7A),
    ("f2", 0x78),
    ("f3", 0x63),
    ("f4", 0x76),
    ("f5", 0x60),
    ("f6", 0x61),
    ("f12", 0x6F),
];

/// `cmd+shift+n` → 键码 + 修饰键。认不出的键名、没写键、或只有修饰键都返回
/// `None`——注册一个半截热键只会静悄悄地不工作。
pub fn parse(spec: &str) -> Option<Hotkey> {
    let mut modifiers = 0;
    let mut key_code = None;
    for part in spec.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        let lower = part.to_lowercase();
        match lower.as_str() {
            "cmd" | "command" | "meta" | "super" | "win" => modifiers |= CMD_KEY,
            "shift" => modifiers |= SHIFT_KEY,
            "alt" | "option" | "opt" => modifiers |= OPTION_KEY,
            "ctrl" | "control" => modifiers |= CONTROL_KEY,
            _ => {
                // 第二个键名 = 写错了，不是「两个键」。
                if key_code.is_some() {
                    return None;
                }
                key_code = KEY_CODES
                    .iter()
                    .find(|(name, _)| *name == lower)
                    .map(|(_, code)| *code);
            }
        }
    }
    Some(Hotkey {
        key_code: key_code?,
        modifiers,
    })
}

/// 一次注册分到的 id。回调里靠它认是哪个热键。
static NEXT_ID: Mutex<u32> = Mutex::new(1);

/// id → 动作。回调里查表用；注册时写进去。
static BINDINGS: Mutex<Vec<(u32, HotkeyAction)>> = Mutex::new(Vec::new());

/// 回调不能捕获环境，所以发送端放在全局。
static SENDER: Mutex<Option<Sender<HotkeyAction>>> = Mutex::new(None);

fn action_for(id: u32, bindings: &[(u32, HotkeyAction)]) -> Option<HotkeyAction> {
    bindings
        .iter()
        .find(|(bound, _)| *bound == id)
        .map(|(_, action)| *action)
}

/// 注册一个热键。返回 false = 没注册上（组合键被别的应用占了、键名不认、
/// 或运行环境不支持）。
pub fn register(action: HotkeyAction, hotkey: Hotkey, events: Sender<HotkeyAction>) -> bool {
    let id = {
        let mut next = NEXT_ID.lock().unwrap_or_else(|e| e.into_inner());
        let id = *next;
        *next += 1;
        id
    };
    *SENDER.lock().unwrap_or_else(|e| e.into_inner()) = Some(events);
    BINDINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((id, action));
    #[cfg(target_os = "macos")]
    {
        macos::register(id, hotkey)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        let Some(&(name, _)) = KEY_CODES.iter().find(|(_, code)| *code == hotkey.key_code) else {
            return false;
        };
        let key = match name {
            "return" => VK_RETURN,
            "tab" => VK_TAB,
            "space" => VK_SPACE,
            "delete" => VK_BACK,
            "escape" => VK_ESCAPE,
            s if s.starts_with('f') && s.len() > 1 => VK_F1 + s[1..].parse::<u16>().unwrap() - 1,
            s => {
                let code = unsafe { VkKeyScanW(s.as_bytes()[0].into()) };
                if code == -1 {
                    return false;
                }
                code as u16 & 255
            }
        };
        let mut modifiers = MOD_NOREPEAT;
        for (flag, modifier) in [
            (CMD_KEY, MOD_WIN),
            (SHIFT_KEY, MOD_SHIFT),
            (CONTROL_KEY, MOD_CONTROL),
            (OPTION_KEY, MOD_ALT),
        ] {
            if hotkey.modifiers & flag != 0 {
                modifiers |= modifier
            }
        }
        unsafe { RegisterHotKey(std::ptr::null_mut(), id as i32, modifiers, key.into()) != 0 }
    }
}

/// 回调里取到热键 id 之后：查表并把动作送出去。抽出来是为了能单测。
pub(crate) fn dispatch(id: u32) {
    let action = {
        let bindings = BINDINGS.lock().unwrap_or_else(|e| e.into_inner());
        action_for(id, &bindings)
    };
    let Some(action) = action else {
        return;
    };
    let sender = SENDER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sender) = sender.as_ref() {
        let _ = sender.send(action);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{Hotkey, dispatch};
    use std::ffi::c_void;

    #[repr(C)]
    struct EventHotKeyID {
        signature: u32,
        id: u32,
    }

    #[repr(C)]
    struct EventTypeSpec {
        event_class: u32,
        event_kind: u32,
    }

    type EventHotKeyRef = *mut c_void;
    type EventHandlerRef = *mut c_void;
    type EventTargetRef = *mut c_void;
    type EventHandlerCallRef = *mut c_void;
    type EventRef = *mut c_void;
    type OSStatus = i32;
    type EventHandlerUPP =
        unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

    /// `'keyb'` / `'hkid'` / `'----'` 这些四字符码按大端存成 u32。
    const fn fourcc(bytes: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*bytes)
    }

    const EVENT_CLASS_KEYBOARD: u32 = fourcc(b"keyb");
    const EVENT_HOT_KEY_PRESSED: u32 = 6;
    const EVENT_PARAM_DIRECT_OBJECT: u32 = fourcc(b"----");
    const TYPE_EVENT_HOT_KEY_ID: u32 = fourcc(b"hkid");
    /// 我们自己的签名，认错事件时不至于把别人的热键当成自己的。
    const SIGNATURE: u32 = fourcc(b"gpnc");

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> EventTargetRef;
        fn InstallEventHandler(
            target: EventTargetRef,
            handler: EventHandlerUPP,
            num_types: u32,
            type_list: *const EventTypeSpec,
            user_data: *mut c_void,
            out_ref: *mut EventHandlerRef,
        ) -> OSStatus;
        fn RegisterEventHotKey(
            key_code: u32,
            modifiers: u32,
            hot_key_id: EventHotKeyID,
            target: EventTargetRef,
            options: u32,
            out_ref: *mut EventHotKeyRef,
        ) -> OSStatus;
        fn GetEventParameter(
            event: EventRef,
            param_name: u32,
            param_type: u32,
            out_actual_type: *mut u32,
            buffer_size: u32,
            out_actual_size: *mut u32,
            out_data: *mut c_void,
        ) -> OSStatus;
    }

    /// Carbon 的热键回调。`user_data` 不用；动作从事件里的 id 查表。
    unsafe extern "C" fn on_hot_key(
        _call: EventHandlerCallRef,
        event: EventRef,
        _user_data: *mut c_void,
    ) -> OSStatus {
        let mut id = EventHotKeyID {
            signature: 0,
            id: 0,
        };
        let status = unsafe {
            GetEventParameter(
                event,
                EVENT_PARAM_DIRECT_OBJECT,
                TYPE_EVENT_HOT_KEY_ID,
                std::ptr::null_mut(),
                std::mem::size_of::<EventHotKeyID>() as u32,
                std::ptr::null_mut(),
                &mut id as *mut EventHotKeyID as *mut c_void,
            )
        };
        if status != 0 || id.signature != SIGNATURE {
            return status;
        }
        dispatch(id.id);
        0
    }

    pub fn register(id: u32, hotkey: Hotkey) -> bool {
        // SAFETY: 全部是 Carbon 的公开 C 接口；结构体按头文件布局 `#[repr(C)]`。
        // 句柄（EventHandlerRef / EventHotKeyRef）故意不保存：进程活着它们就
        // 活着，我们也不打算注销。
        unsafe {
            let target = GetApplicationEventTarget();
            let spec = EventTypeSpec {
                event_class: EVENT_CLASS_KEYBOARD,
                event_kind: EVENT_HOT_KEY_PRESSED,
            };
            let mut handler: EventHandlerRef = std::ptr::null_mut();
            let status = InstallEventHandler(
                target,
                on_hot_key,
                1,
                &spec,
                std::ptr::null_mut(),
                &mut handler,
            );
            if status != 0 {
                eprintln!("[hotkey] 装不上热键回调（OSStatus {status}）");
                return false;
            }
            let mut reference: EventHotKeyRef = std::ptr::null_mut();
            let status = RegisterEventHotKey(
                hotkey.key_code,
                hotkey.modifiers,
                EventHotKeyID {
                    signature: SIGNATURE,
                    id,
                },
                target,
                0,
                &mut reference,
            );
            if status != 0 {
                // eventHotKeyExistsErr = -9878：组合键已经被别的应用注册了。
                eprintln!("[hotkey] 热键注册失败（OSStatus {status}，可能已被别的应用占用）");
                return false;
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_modifiers_and_the_key() {
        assert_eq!(
            parse("cmd+shift+n"),
            Some(Hotkey {
                key_code: 0x2D,
                modifiers: CMD_KEY | SHIFT_KEY
            })
        );
        assert_eq!(
            parse("CMD + N"),
            Some(Hotkey {
                key_code: 0x2D,
                modifiers: CMD_KEY
            }),
            "大小写与空格都无所谓"
        );
        assert_eq!(
            parse("ctrl+alt+space"),
            Some(Hotkey {
                key_code: 0x31,
                modifiers: CONTROL_KEY | OPTION_KEY
            })
        );
        assert_eq!(parse("f12").unwrap().modifiers, 0, "单键也行");
    }

    #[test]
    fn parse_refuses_half_a_hotkey() {
        for spec in ["", "cmd", "cmd+shift", "cmd+n+m", "cmd+不存在的键", "cmd+"] {
            assert_eq!(parse(spec), None, "{spec} 不该注册");
        }
    }

    #[test]
    fn ids_map_back_to_actions() {
        let bindings = [(7, HotkeyAction::History), (9, HotkeyAction::ToggleSilence)];
        assert_eq!(action_for(7, &bindings), Some(HotkeyAction::History));
        assert_eq!(action_for(9, &bindings), Some(HotkeyAction::ToggleSilence));
        assert_eq!(action_for(8, &bindings), None, "不认识的 id 什么都不做");
    }
}
