//! Native Windows client. Only the main thread owns Win32 controls and WinRT objects.
use crate::{
    center::{Bridge, Request},
    native::{NativeUi, UiCommand, UiEvent},
};
use std::{
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

fn file_acl() -> std::io::Result<Vec<u16>> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // TOKEN_USER followed by its variable-length SID, aligned for a pointer.
        let mut buf = [0usize;
            (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>())];
        let mut len = 0;
        let mut sid = null_mut();
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as _,
            &mut len,
        ) != 0
            && ConvertSidToStringSidA((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut sid) != 0;
        let error = std::io::Error::last_os_error();
        CloseHandle(token);
        if !ok {
            return Err(error);
        }
        let user = std::ffi::CStr::from_ptr(sid.cast()).to_string_lossy();
        let acl = wide(&format!("D:P(A;;FA;;;SY)(A;;FA;;;{user})"));
        LocalFree(sid.cast());
        Ok(acl)
    }
}

pub(crate) fn private_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    if name[..name.len() - 1].contains(&0) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    unsafe {
        let mut descriptor = null_mut();
        // Protect the file before writing even when its parent directory is shared.
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            file_acl()?.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let file = CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            &attrs,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        );
        let result = if file == INVALID_HANDLE_VALUE {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(std::fs::File::from_raw_handle(file))
        };
        LocalFree(descriptor);
        result
    }
}

const CLASS: *const u16 = w!("Yeheng.MacDesktopNotify");
const LOCK: *const u16 = w!("Local\\Yeheng.MacDesktopNotify");
pub(crate) fn instance_running() -> bool {
    unsafe {
        let handle = OpenMutexW(SYNCHRONIZE, 0, LOCK);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        CloseHandle(handle);
        true
    }
}
mod history;
mod toast;
use crate::config::FocusMode;
use history::History;
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows_registry::CURRENT_USER;

const WAKE: u32 = WM_APP + 1;
const ACTION: u32 = WM_APP + 2;
const TRAY: u32 = WM_APP + 3;
const OPEN: u32 = WM_APP + 4;
const EXIT: u32 = WM_APP + 5;
const TRAY_EVENT: u32 = WM_APP + 7;

fn taskbar_created() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

fn wide(text: &str) -> Vec<u16> {
    text.replace('\0', "�").encode_utf16().chain([0]).collect()
}

#[derive(Clone)]
pub(crate) struct Ui {
    window: usize,
    tx: mpsc::Sender<UiCommand>,
}
impl NativeUi for Ui {
    fn dispatch(&self, command: UiCommand) -> Result<(), String> {
        self.tx.send(command).map_err(|e| e.to_string())?;
        if unsafe { PostMessageW(self.window as HWND, WAKE, 0, 0) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}

pub(crate) struct Desktop {
    window: HWND,
    lock: HANDLE,
    rx: mpsc::Receiver<UiCommand>,
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe {
        match msg {
            m if m >= 0xc000 && m == taskbar_created() => {
                PostMessageW(hwnd, WM_APP + 6, 0, 0);
            }
            WM_CLOSE => {
                ShowWindow(hwnd, SW_HIDE);
                PostMessageW(hwnd, ACTION, 0, 0);
            }
            WM_COMMAND => {
                PostMessageW(hwnd, ACTION, w, 0);
            }
            WM_ENDSESSION if w != 0 => {
                PostQuitMessage(0);
            }
            // 托盘回调由系统直接发给窗口过程，转发到消息循环里处理。
            TRAY => {
                PostMessageW(hwnd, TRAY_EVENT, w, l);
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
    }
    0
}

pub(crate) fn prepare() -> Option<(Ui, Desktop)> {
    unsafe {
        let lock = CreateMutexW(null(), 0, LOCK);
        if lock.is_null() {
            MessageBoxW(null_mut(), w!("无法创建实例锁"), CLASS, MB_ICONERROR);
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(lock);
            let window = FindWindowW(CLASS, null());
            if !window.is_null() {
                PostMessageW(window, OPEN, 0, 0);
            }
            return None;
        }
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(window_proc),
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (windows_sys::Win32::Graphics::Gdi::COLOR_BTNFACE + 1) as _,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            0,
            CLASS,
            w!("桌面通知中心"),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            804,
            534,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            CloseHandle(lock);
            MessageBoxW(null_mut(), w!("无法创建通知中心窗口"), CLASS, MB_ICONERROR);
            return None;
        }
        let (tx, rx) = mpsc::channel();
        Some((
            Ui {
                window: window as _,
                tx,
            },
            Desktop { window, lock, rx },
        ))
    }
}

fn post(bridge: &Bridge, event: UiEvent) {
    let _ = bridge
        .tx
        .send(Request::Work(Box::new(move |c, cx| cx.event(c, event))));
}
fn login(enabled: bool) -> windows::core::Result<()> {
    let key = CURRENT_USER.create(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    if enabled {
        let path = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
        key.set_string(
            "MacDesktopNotify",
            format!(r#""{}" --tray"#, path.display()),
        )?;
    } else if key.get_type("MacDesktopNotify").is_ok() {
        key.remove_value("MacDesktopNotify")?;
    }
    Ok(())
}

fn popup(hwnd: HWND, silenced: bool, focus: FocusMode, autostart: bool, sound: bool) -> u32 {
    unsafe {
        let menu = CreatePopupMenu();
        let add = |id, label: &str, checked| {
            AppendMenuW(
                menu,
                if checked { MF_CHECKED } else { MF_STRING },
                id,
                wide(label).as_ptr(),
            );
        };
        add(1, "打开通知中心", false);
        add(
            2,
            if silenced {
                "解除手动静默"
            } else {
                "静默一小时"
            },
            false,
        );
        add(3, "全部标为已读", false);
        add(4, "发送测试通知", false);
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        for (i, mode) in FocusMode::ALL.iter().enumerate() {
            add(10 + i, mode.label(), *mode == focus)
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        add(5, "登录时启动", autostart);
        add(6, "提示音", sound);
        add(7, "系统通知设置", false);
        add(8, "退出", false);
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        id as u32
    }
}

fn open(hwnd: HWND, url: &str) {
    unsafe {
        if ShellExecuteW(
            hwnd,
            w!("open"),
            wide(url).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as usize
            <= 32
        {
            MessageBoxW(hwnd, w!("无法打开链接"), CLASS, MB_ICONWARNING);
        }
    }
}

impl Desktop {
    pub fn run(&self, bridge: &Bridge) {
        unsafe {
            let hwnd = self.window;
            let mut history = History::new(hwnd);
            let initialized = RoInitialize(RO_INIT_SINGLETHREADED).is_ok();
            SetCurrentProcessExplicitAppUserModelID(CLASS);
            let notifier = toast::register().ok();
            let notify_status = || match notifier.as_ref().map(|n| n.Setting()) {
                Some(Ok(windows::UI::Notifications::NotificationSetting::Enabled))
                | Some(Err(_)) => "右键托盘图标可开启静默、切换模式或退出",
                Some(Ok(_)) => "系统通知已关闭，可从托盘菜单打开系统通知设置",
                None => "系统通知不可用，仍可在此查看通知和处理审批",
            };
            history.notice(notify_status());
            let mut toasts = toast::Toasts::default();
            let mut icon = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as _,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: TRAY,
                hIcon: LoadIconW(null_mut(), IDI_INFORMATION),
                ..Default::default()
            };
            let _ = taskbar_created();
            let mut tray = Shell_NotifyIconW(NIM_ADD, &icon) != 0;
            let (mut silenced, mut focus, mut autostart, mut sound) =
                (false, FocusMode::Daily, false, false);
            let show = || {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
                post(
                    bridge,
                    UiEvent::History {
                        visible: true,
                        stack: false,
                    },
                );
            };
            if !tray
                || std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--tray"))
            {
                show()
            }
            let mut msg = MSG::default();
            loop {
                while let Ok(command) = self.rx.try_recv() {
                    match command {
                        UiCommand::Notifications { items, .. } => {
                            if let Some(n) = &notifier {
                                // 首次调用偶发失败，稍等重试一次再报错；成功后把提示还原成当前状态。
                                let sent = toasts.sync(n, &items).or_else(|_| {
                                    thread::sleep(Duration::from_millis(100));
                                    toasts.sync(n, &items)
                                });
                                if sent.is_ok() {
                                    history.notice(notify_status())
                                } else {
                                    history.notice("系统通知发送失败，请检查通知设置")
                                }
                            }
                        }
                        UiCommand::History { items, undo } => {
                            if IsWindowVisible(hwnd) != 0 {
                                history.update(items, undo)
                            }
                        }
                        UiCommand::Tray {
                            unread,
                            silenced: quiet,
                            pending,
                            running,
                        } => {
                            silenced = quiet;
                            let title = format!(
                                "通知中心    未读 {unread}    待处理 {pending}    进行中 {running}{}",
                                if quiet { "    已静默" } else { "" }
                            );
                            SetWindowTextW(hwnd, wide(&title).as_ptr());
                            for (out, ch) in icon.szTip.iter_mut().zip(wide(&title)) {
                                *out = ch
                            }
                            Shell_NotifyIconW(NIM_MODIFY, &icon);
                        }
                        UiCommand::Settings { data } => {
                            focus =
                                serde_json::from_value(data["focus"].clone()).unwrap_or_default();
                            autostart = data["login"] == true;
                            sound = data["sound"] == true;
                        }
                        UiCommand::Window { .. } => show(),
                        UiCommand::Login { enabled } => {
                            if login(enabled).is_ok() {
                                history.notice(notify_status())
                            } else {
                                history.notice("无法更新登录启动项")
                            }
                        }
                        UiCommand::Mirror { title, body } => {
                            if let Some(n) = &notifier {
                                if toast::Toasts::mirror(n, title, body).is_ok() {
                                    history.notice(notify_status())
                                } else {
                                    history.notice("系统通知发送失败")
                                }
                            }
                        }
                        UiCommand::OpenUrl { url } => {
                            if crate::model::valid_open_url(&url)
                                && let Ok(url) = url::Url::parse(&url)
                                && url.scheme().len() > 1
                            {
                                open(hwnd, url.as_str());
                            }
                        }
                        UiCommand::Message { text } | UiCommand::SaveError { text } => {
                            MessageBoxW(hwnd, wide(&text).as_ptr(), CLASS, MB_ICONWARNING);
                        }
                        UiCommand::Sound { .. } => {
                            windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(MB_OK);
                        }
                        UiCommand::Focus { .. } | UiCommand::Recent { .. } => {}
                    }
                }
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                    break;
                }
                match msg.message {
                    WAKE => {}
                    WM_HOTKEY => crate::hotkey::dispatch(msg.wParam as u32),
                    OPEN => {
                        history.notice(notify_status());
                        show()
                    }
                    EXIT => break,
                    ACTION if msg.wParam == 0 => {
                        if !tray {
                            break;
                        }
                        post(
                            bridge,
                            UiEvent::History {
                                visible: false,
                                stack: false,
                            },
                        );
                        history.update(vec![], false);
                    }
                    ACTION => history.action(bridge, msg.wParam),
                    TRAY_EVENT if msg.lParam as u32 == WM_LBUTTONUP => {
                        history.notice(notify_status());
                        show()
                    }
                    TRAY_EVENT if matches!(msg.lParam as u32, WM_RBUTTONUP | WM_CONTEXTMENU) => {
                        match popup(hwnd, silenced, focus, autostart, sound) {
                            1 => show(),
                            2 => post(bridge, UiEvent::Silence),
                            3 => post(bridge, UiEvent::ReadAll),
                            4 => post(
                                bridge,
                                UiEvent::Test {
                                    kind: Default::default(),
                                },
                            ),
                            id @ (5 | 6 | 10..=14) => {
                                let _ = bridge.tx.send(Request::Work(Box::new(move |c, cx| {
                                    let mut cfg = c.config.clone();
                                    match id {
                                        5 => cfg.launch_at_login = !cfg.launch_at_login,
                                        6 => cfg.sound.enabled = !cfg.sound.enabled,
                                        _ => cfg.focus_mode = FocusMode::ALL[id as usize - 10],
                                    }
                                    c.set_config(cfg, cx);
                                })));
                            }
                            7 => open(hwnd, "ms-settings:notifications"),
                            8 => break,
                            _ => {}
                        }
                    }
                    m if m == WM_APP + 6 => {
                        tray = Shell_NotifyIconW(NIM_ADD, &icon) != 0;
                        if !tray {
                            show()
                        }
                    }
                    _ => {
                        if IsDialogMessageW(hwnd, &msg) == 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
            }
            Shell_NotifyIconW(NIM_DELETE, &icon);
            drop(notifier);
            if initialized {
                RoUninitialize()
            }
            DestroyWindow(hwnd);
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.lock);
        }
    }
}
