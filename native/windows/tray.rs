use super::ui::*;
use super::*;
use serde_json::Value;
use std::time::Instant;
use uuid::Uuid;
use windows_sys::Win32::{
    Graphics::Gdi::{
        COLOR_WINDOW, DeleteObject, GetMonitorInfoW, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MonitorFromPoint,
    },
    System::SystemServices::{SS_LEFT, SS_NOPREFIX, SS_RIGHT},
    UI::{
        Controls::{PBM_SETPOS, PBM_SETRANGE32, PBS_SMOOTH},
        Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN},
    },
};

const WIDTH: i32 = 360;
const HEADER: i32 = 150;

#[derive(Clone)]
enum Kind {
    Action(usize),
    Retry,
    Close(bool),
}

#[derive(Clone)]
struct Form {
    kind: Kind,
    option: i32,
}

struct Track {
    key: String,
    deadline: Instant,
    budget: Option<f64>,
}

impl Track {
    fn remaining(&self, now: Instant) -> f64 {
        self.deadline.saturating_duration_since(now).as_secs_f64()
    }
}

pub(super) struct TrayWindow {
    hwnd: HWND,
    main: HWND,
    bridge: Bridge,
    enabled: bool,
    items: Vec<Value>,
    count: usize,
    form: Option<Form>,
    form_initialized: bool,
    hover: bool,
    paused: bool,
    wait: Option<Track>,
    sec: Option<Track>,
    focus_request: Option<String>,
    bold: HFONT,
}

impl Drop for TrayWindow {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.bold as HGDIOBJ);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayWindow;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let this = &mut *ptr;
        match msg {
            WM_COMMAND => {
                this.command(w);
                0
            }
            WM_TIMER => {
                if w == 1 {
                    this.tick();
                }
                0
            }
            WM_CLOSE => {
                this.close_requested();
                0
            }
            WM_DESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

pub(super) fn register() {
    unsafe {
        let wc = WNDCLASSW {
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("MDNTrayWindow"),
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_WINDOW + 1) as _,
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

impl TrayWindow {
    pub fn new(main: HWND, bridge: Bridge) -> Box<Self> {
        let mut this = Box::new(Self {
            hwnd: null_mut(),
            main,
            bridge,
            enabled: false,
            items: vec![],
            count: 0,
            form: None,
            form_initialized: false,
            hover: false,
            paused: false,
            wait: None,
            sec: None,
            focus_request: None,
            bold: bold_font(),
        });
        unsafe {
            let ptr = &mut *this as *mut Self;
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("MDNTrayWindow"),
                w!("桌面通知中心"),
                WS_POPUP | WS_BORDER,
                0,
                0,
                WIDTH,
                200,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                ptr as _,
            );
            this.hwnd = hwnd;
        }
        this.create_controls();
        this
    }

    fn create_controls(&self) {
        let window = self.hwnd;
        let static_style = 0;
        control(window, "STATIC", 1, "", static_style, (16, 12, 210, 18));
        control(
            window,
            "STATIC",
            2,
            "",
            static_style | SS_RIGHT,
            (230, 12, 114, 18),
        );
        let title = control(window, "STATIC", 3, "", static_style, (16, 34, 328, 24));
        unsafe {
            SendMessageW(title, WM_SETFONT, self.bold as _, 1);
        }
        control(
            window,
            "STATIC",
            4,
            "",
            static_style | SS_LEFT | SS_NOPREFIX,
            (16, 62, 328, 54),
        );
        control(window, "STATIC", 5, "", static_style, (16, 120, 328, 18));
        let progress = control(
            window,
            "msctls_progress32",
            6,
            "",
            PBS_SMOOTH,
            (16, 142, 328, 6),
        );
        send(progress, PBM_SETRANGE32, 0, 1000);
        for (id, label, rect) in [
            (10, "", (16, 104, 80, 30)),
            (11, "", (100, 104, 80, 30)),
            (12, "", (184, 104, 80, 30)),
            (13, "重试…", (268, 104, 76, 30)),
        ] {
            control(
                window,
                "BUTTON",
                id,
                label,
                WS_TABSTOP | BS_PUSHBUTTON as u32,
                rect,
            );
        }
        for (id, label, rect) in [
            (16, "查看全文", (16, 104, 172, 28)),
            (14, "更多", (196, 104, 68, 28)),
            (15, "关闭", (270, 104, 74, 28)),
        ] {
            control(
                window,
                "BUTTON",
                id,
                label,
                WS_TABSTOP | BS_PUSHBUTTON as u32,
                rect,
            );
        }
        control(
            window,
            "COMBOBOX",
            20,
            "",
            CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
            (16, 104, 328, 200),
        );
        control(
            window,
            "EDIT",
            21,
            "",
            WS_TABSTOP | ES_AUTOHSCROLL as u32,
            (16, 104, 328, 24),
        );
        control(
            window,
            "BUTTON",
            22,
            "确认",
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            (16, 104, 156, 30),
        );
        control(
            window,
            "BUTTON",
            23,
            "取消",
            WS_TABSTOP | BS_PUSHBUTTON as u32,
            (180, 104, 156, 30),
        );
    }

    fn child(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.hwnd, id) }
    }

    fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }

    fn set_pause(&mut self, active: bool) {
        if self.paused == active {
            return;
        }
        self.paused = active;
        super::post(&self.bridge, UiEvent::Pause { active });
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.items.clear();
            self.form = None;
            self.form_initialized = false;
            self.hide();
        }
    }

    pub fn update(&mut self, items: Vec<Value>, count: usize) {
        if !self.enabled {
            return;
        }
        let previous = self
            .items
            .first()
            .and_then(|item| item["id"].as_str())
            .map(str::to_owned);
        let next = items
            .first()
            .and_then(|item| item["id"].as_str())
            .map(str::to_owned);
        self.items = items;
        self.count = count;
        if self.items.is_empty() {
            self.form = None;
            self.form_initialized = false;
            self.wait = None;
            self.sec = None;
            self.hide();
            return;
        }
        if previous != next {
            self.form = None;
            self.form_initialized = false;
            self.wait = None;
            self.sec = None;
            self.set_pause(false);
        }
        let front = self.items[0].clone();
        let key = format!(
            "{}:{}",
            front["id"].as_str().unwrap_or(""),
            front["revision"].as_str().unwrap_or("")
        );
        let now = Instant::now();
        self.wait = match front["wait"].as_u64() {
            Some(seconds) => Some(
                self.wait
                    .take()
                    .filter(|track| track.key == key && track.remaining(now) > 0.0)
                    .unwrap_or(Track {
                        key: key.clone(),
                        deadline: now + std::time::Duration::from_secs(seconds),
                        budget: None,
                    }),
            ),
            None => None,
        };
        self.sec = match front["seconds"].as_f64() {
            Some(seconds) => {
                let fraction = front["fraction"].as_f64();
                let budget = (seconds > 0.0 && fraction.is_some_and(|f| f > 0.0))
                    .then(|| seconds / fraction.unwrap_or(1.0));
                Some(
                    self.sec
                        .take()
                        .filter(|track| track.key == key && track.remaining(now) > 0.0)
                        .unwrap_or(Track {
                            key,
                            deadline: now
                                + std::time::Duration::try_from_secs_f64(seconds.max(0.0))
                                    .unwrap_or_default(),
                            budget,
                        }),
                )
            }
            None => None,
        };
        self.render();
    }

    fn hide(&mut self) {
        if self.visible() {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
                KillTimer(self.hwnd, 1);
            }
        }
        self.set_pause(false);
        self.hover = false;
        self.focus_request = None;
    }

    fn detail(&self, front: &Value, now: Instant) -> String {
        if front["hidden"] == true {
            return "内容已隐藏".into();
        }
        let mut detail = if let Some(wait) = &self.wait {
            let seconds = wait.remaining(now).ceil() as u64;
            let status = front["status"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("等待答复");
            format!("{status} · {seconds} 秒")
        } else {
            text(front, "detail").to_owned()
        };
        if let Some(sec) = &self.sec {
            let seconds = sec.remaining(now).ceil() as u64;
            if !detail.is_empty() {
                detail.push_str(" · ");
            }
            detail.push_str(&format!("{seconds} 秒"));
        }
        detail
    }

    fn progress_ratio(&self, front: &Value, now: Instant) -> Option<f64> {
        if let Some(progress) = front["progress"].as_f64() {
            return Some(progress.clamp(0.0, 1.0));
        }
        if let Some(sec) = &self.sec
            && let Some(budget) = sec.budget
            && budget > 0.0
        {
            return Some((sec.remaining(now) / budget).clamp(0.0, 1.0));
        }
        front["fraction"].as_f64().map(|f| f.clamp(0.0, 1.0))
    }

    fn update_progress(&self, front: &Value) {
        let progress = self.child(6);
        match self.progress_ratio(front, Instant::now()) {
            Some(ratio) => {
                send(progress, PBM_SETRANGE32, 0, 1000);
                send(
                    progress,
                    PBM_SETPOS,
                    (ratio * 1000.0).round().max(0.0) as usize,
                    0,
                );
                show(progress, true);
            }
            None => show(progress, false),
        }
    }

    fn place(&self, client_width: i32, client_height: i32) -> (i32, i32, i32, i32) {
        unsafe {
            let style = WS_POPUP | WS_BORDER;
            let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: client_width,
                bottom: client_height,
            };
            AdjustWindowRectEx(&mut frame, style, 0, ex_style);
            let width = frame.right - frame.left;
            let height = frame.bottom - frame.top;
            let mut tray = RECT::default();
            let identifier = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: self.main,
                uID: 1,
                ..Default::default()
            };
            let found = Shell_NotifyIconGetRect(&identifier, &mut tray) == 0;
            let mut fallback = RECT::default();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut fallback as *mut RECT).cast(), 0);
            if !found {
                tray = RECT {
                    left: fallback.right - 80,
                    top: fallback.bottom - 40,
                    right: fallback.right,
                    bottom: fallback.bottom,
                };
            }
            let point = POINT {
                x: (tray.left + tray.right) / 2,
                y: (tray.top + tray.bottom) / 2,
            };
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            let work = if GetMonitorInfoW(monitor, &mut info) != 0 {
                info.rcWork
            } else {
                fallback
            };
            let below = tray.top > (work.top + work.bottom) / 2;
            let x = (tray.right + 8 - width).clamp(work.left, (work.right - width).max(work.left));
            let y = if below {
                tray.top - height - 8
            } else {
                tray.bottom + 8
            };
            let y = y.clamp(work.top, (work.bottom - height).max(work.top));
            (x, y, width, height)
        }
    }

    fn form_label(&self, front: &Value, form: &Form) -> String {
        match &form.kind {
            Kind::Action(index) => {
                let Some(action) = front["actions"].get(*index) else {
                    return "确认".into();
                };
                let mut label = text(action, "label").to_owned();
                if form.option >= 0
                    && let Some(option) = action["options"]
                        .get(form.option as usize)
                        .and_then(Value::as_str)
                {
                    label = format!("{label} · {option}");
                }
                label
            }
            Kind::Retry => "重试".into(),
            Kind::Close(_) => "结束等待".into(),
        }
    }

    fn update_form_label(&self) {
        let Some(form) = &self.form else {
            return;
        };
        let Some(front) = self.items.first() else {
            return;
        };
        set_text(self.child(22), &self.form_label(front, form));
    }

    fn render(&mut self) {
        if !self.enabled || self.items.is_empty() {
            self.hide();
            return;
        }
        let front = self.items[0].clone();
        let hidden = front["hidden"] == true;
        let actions: Vec<Value> = if hidden {
            vec![]
        } else {
            front["actions"].as_array().cloned().unwrap_or_default()
        };
        let retry = !hidden && front["retry"] == true;
        let source = text(&front, "source");
        set_text(
            self.child(1),
            if hidden || source.is_empty() {
                "通知中心"
            } else {
                source
            },
        );
        set_text(self.child(2), text(&front, "time"));
        set_text(
            self.child(3),
            if hidden {
                "通知（内容已隐藏）"
            } else {
                text(&front, "title")
            },
        );
        set_text(
            self.child(4),
            if hidden { "" } else { text(&front, "body") },
        );
        set_text(self.child(5), &self.detail(&front, Instant::now()));
        let has_progress = self.progress_ratio(&front, Instant::now()).is_some();
        self.update_progress(&front);
        for id in [10, 11, 12, 13, 14, 15, 16, 20, 21, 22, 23] {
            show(self.child(id), false);
        }
        let mut y = if has_progress { HEADER } else { 138 };
        if let Some(form) = self.form.clone()
            && let Kind::Action(index) = &form.kind
            && let Some(action) = actions.get(*index)
        {
            let options: Vec<String> = action["options"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if !options.is_empty() {
                let combo = self.child(20);
                if !self.form_initialized {
                    send(combo, CB_RESETCONTENT, 0, 0);
                    for option in &options {
                        send(combo, CB_ADDSTRING, 0, wide(option).as_ptr() as _);
                    }
                    send(
                        combo,
                        CB_SETCURSEL,
                        if form.option >= 0 {
                            form.option as usize
                        } else {
                            usize::MAX
                        },
                        0,
                    );
                }
                unsafe {
                    SetWindowPos(
                        combo,
                        null_mut(),
                        16,
                        y,
                        328,
                        200,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                show(combo, true);
                y += 30;
            }
            if action["comment"] == true {
                let edit = self.child(21);
                unsafe {
                    SetWindowPos(
                        edit,
                        null_mut(),
                        16,
                        y,
                        328,
                        24,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                show(edit, true);
                y += 30;
            }
            let confirm = self.child(22);
            set_text(confirm, &self.form_label(&front, &form));
            let cancel = self.child(23);
            unsafe {
                SetWindowPos(
                    confirm,
                    null_mut(),
                    16,
                    y,
                    160,
                    30,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                SetWindowPos(
                    cancel,
                    null_mut(),
                    184,
                    y,
                    160,
                    30,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            show(confirm, true);
            show(cancel, true);
            y += 38;
            self.form_initialized = true;
        } else {
            let mut buttons: Vec<(i32, String)> = actions
                .iter()
                .enumerate()
                .map(|(index, action)| (10 + index as i32, action_label(action)))
                .collect();
            if retry {
                buttons.push((13, "重试…".into()));
            }
            if !buttons.is_empty() {
                let gap = 6;
                let count = buttons.len() as i32;
                let width = (328 - gap * (count - 1)) / count;
                let mut x = 16;
                for (id, label) in &buttons {
                    let button = self.child(*id);
                    set_text(button, label);
                    unsafe {
                        SetWindowPos(
                            button,
                            null_mut(),
                            x,
                            y,
                            width,
                            30,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    show(button, true);
                    x += width + gap;
                }
                y += 36;
            }
            if hidden {
                let close = self.child(15);
                unsafe {
                    SetWindowPos(
                        close,
                        null_mut(),
                        270,
                        y,
                        74,
                        28,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                show(close, true);
            } else {
                let expand = self.child(16);
                set_text(
                    expand,
                    &if self.count > 1 {
                        format!("还有 {} 条", self.count - 1)
                    } else {
                        "查看全文".into()
                    },
                );
                let more = self.child(14);
                let close = self.child(15);
                unsafe {
                    SetWindowPos(
                        expand,
                        null_mut(),
                        16,
                        y,
                        172,
                        28,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        more,
                        null_mut(),
                        196,
                        y,
                        68,
                        28,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    SetWindowPos(
                        close,
                        null_mut(),
                        270,
                        y,
                        74,
                        28,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                show(expand, true);
                show(more, true);
                show(close, true);
            }
            y += 36;
        }
        let height = y + 8;
        let (x, y, width, window_height) = self.place(WIDTH, height);
        let was_visible = self.visible();
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                window_height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            if !was_visible {
                SetTimer(self.hwnd, 1, 200, None);
            }
        }
    }

    fn start_form(&mut self, kind: Kind) {
        self.form = Some(Form { kind, option: -1 });
        self.form_initialized = false;
        set_text(self.child(21), "");
        self.set_pause(true);
        self.render();
        let target = unsafe {
            if IsWindowVisible(self.child(20)) != 0 {
                self.child(20)
            } else if IsWindowVisible(self.child(21)) != 0 {
                self.child(21)
            } else {
                self.child(22)
            }
        };
        unsafe {
            SetForegroundWindow(self.hwnd);
            SetFocus(target);
        }
    }

    fn cancel_form(&mut self) {
        self.form = None;
        self.form_initialized = false;
        self.set_pause(self.hover);
        self.render();
    }

    fn submit_form(&mut self) {
        let Some(form) = self.form.clone() else {
            return;
        };
        let Some(front) = self.items.first().cloned() else {
            return;
        };
        let Ok(id) = text(&front, "id").parse::<Uuid>() else {
            return;
        };
        let revision = text(&front, "revision").to_owned();
        let event = match &form.kind {
            Kind::Action(index) => {
                let Some(action) = front["actions"].get(*index) else {
                    self.cancel_form();
                    return;
                };
                let has_options = action["options"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty());
                if has_options && form.option < 0 {
                    return;
                }
                let Some(index) = action["index"].as_u64() else {
                    self.cancel_form();
                    return;
                };
                let option = has_options.then_some(form.option as usize);
                let comment = (action["comment"] == true).then(|| hwnd_text(self.child(21)));
                UiEvent::Action {
                    id,
                    revision,
                    index: index as usize,
                    option,
                    comment,
                }
            }
            Kind::Retry => UiEvent::Retry { id, revision },
            Kind::Close(unread) => UiEvent::Close {
                id,
                unread: *unread,
            },
        };
        self.form = None;
        self.form_initialized = false;
        self.set_pause(self.hover);
        super::post(&self.bridge, event);
        self.render();
    }

    fn on_action(&mut self, index: usize) {
        let Some(front) = self.items.first().cloned() else {
            return;
        };
        if front["hidden"] == true {
            return;
        }
        let Some(action) = front["actions"].get(index) else {
            return;
        };
        let needs_form = action["confirm"] == true
            || action["options"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            || action["comment"] == true;
        if needs_form {
            self.start_form(Kind::Action(index));
            return;
        }
        let Some(index) = action["index"].as_u64() else {
            return;
        };
        let Ok(id) = text(&front, "id").parse::<Uuid>() else {
            return;
        };
        super::post(
            &self.bridge,
            UiEvent::Action {
                id,
                revision: text(&front, "revision").to_owned(),
                index: index as usize,
                option: None,
                comment: None,
            },
        );
    }

    fn close_card(&mut self) {
        let Some(front) = self.items.first().cloned() else {
            return;
        };
        let unread = front["hidden"] == true;
        if front["wait"].is_number() {
            self.start_form(Kind::Close(unread));
            return;
        }
        let Ok(id) = text(&front, "id").parse::<Uuid>() else {
            return;
        };
        super::post(&self.bridge, UiEvent::Close { id, unread });
    }

    fn close_requested(&mut self) {
        if self.form.is_some() {
            self.cancel_form();
        } else {
            self.close_card();
        }
    }

    fn open_history(&mut self) {
        if let Some(front) = self.items.first()
            && let Some(id) = front["id"].as_str()
        {
            self.focus_request = Some(id.to_owned());
            unsafe {
                PostMessageW(self.main, super::HISTORY, 8, 0);
            }
        }
    }

    pub fn take_focus_request(&mut self) -> Option<String> {
        self.focus_request.take()
    }

    fn popup_menu(&mut self) {
        let Some(front) = self.items.first().cloned() else {
            return;
        };
        let hidden = front["hidden"] == true;
        unsafe {
            let menu = CreatePopupMenu();
            let add = |id: usize, label: &str| {
                AppendMenuW(menu, MF_STRING, id, wide(label).as_ptr());
            };
            add(1, "保留未读");
            if !hidden {
                let group = text(&front, "group");
                let muted = front["muted"] == true;
                if !group.is_empty() {
                    add(
                        2,
                        if muted {
                            "解除静音"
                        } else {
                            "静音一小时"
                        },
                    );
                }
                if front["canRemind"] == true {
                    add(3, "5 分钟后");
                    add(4, "15 分钟后");
                    add(5, "1 小时后");
                }
                if front["blocking"] == true {
                    add(6, "倒计时收起");
                }
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                add(7, "查看全部通知");
            }
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            SetForegroundWindow(self.hwnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            match choice {
                1 => {
                    if let Ok(id) = text(&front, "id").parse::<Uuid>() {
                        super::post(&self.bridge, UiEvent::Close { id, unread: true });
                    }
                }
                2 => {
                    let group = text(&front, "group");
                    if !group.is_empty() {
                        super::post(
                            &self.bridge,
                            UiEvent::Mute {
                                group: group.to_owned(),
                                enabled: front["muted"] != true,
                            },
                        );
                    }
                }
                id @ 3..=5 => {
                    if let Ok(card) = text(&front, "id").parse::<Uuid>() {
                        let minutes = match id {
                            3 => 5,
                            4 => 15,
                            _ => 60,
                        };
                        super::post(
                            &self.bridge,
                            UiEvent::Remind {
                                id: card,
                                minutes: Some(minutes),
                            },
                        );
                    }
                }
                6 => {
                    if let Ok(card) = text(&front, "id").parse::<Uuid>() {
                        super::post(&self.bridge, UiEvent::Snooze { id: card });
                    }
                }
                7 => self.open_history(),
                _ => {}
            }
        }
    }

    fn command(&mut self, w: usize) {
        let id = (w & 0xffff) as i32;
        let code = (w >> 16) as u32;
        match (id, code) {
            (10..=12, c) if c == BN_CLICKED => self.on_action((id - 10) as usize),
            (13, c) if c == BN_CLICKED => self.start_form(Kind::Retry),
            (14, c) if c == BN_CLICKED => self.popup_menu(),
            (15, c) if c == BN_CLICKED => self.close_requested(),
            (16, c) if c == BN_CLICKED => self.open_history(),
            (20, c) if c == CBN_SELCHANGE => {
                let index = unsafe { SendMessageW(self.child(20), CB_GETCURSEL, 0, 0) } as i32;
                if let Some(form) = &mut self.form {
                    form.option = index;
                }
                self.update_form_label();
            }
            (22, c) if c == BN_CLICKED => self.submit_form(),
            (23, c) if c == BN_CLICKED => self.cancel_form(),
            _ => {}
        }
    }

    fn tick(&mut self) {
        if !self.visible() {
            return;
        }
        let hover = unsafe {
            let mut point = POINT::default();
            if GetCursorPos(&mut point) == 0 {
                false
            } else {
                let mut rect = RECT::default();
                GetWindowRect(self.hwnd, &mut rect);
                point.x >= rect.left
                    && point.x < rect.right
                    && point.y >= rect.top
                    && point.y < rect.bottom
            }
        };
        if hover != self.hover {
            self.hover = hover;
            self.set_pause(hover || self.form.is_some());
        }
        if let Some(front) = self.items.first().cloned() {
            set_text(self.child(5), &self.detail(&front, Instant::now()));
            self.update_progress(&front);
        }
    }

    pub fn key(&mut self, key: u32, _ctrl: bool) -> bool {
        match key {
            k if k == VK_ESCAPE as u32 => {
                if self.form.is_some() {
                    self.cancel_form();
                } else if self.visible() {
                    self.close_card();
                }
                true
            }
            k if k == VK_RETURN as u32 && self.form.is_some() => {
                self.submit_form();
                true
            }
            _ => false,
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn contains(&self, hwnd: HWND) -> bool {
        hwnd == self.hwnd || unsafe { IsChild(self.hwnd, hwnd) != 0 }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn action_label(action: &Value) -> String {
    let label = text(action, "label");
    if action["confirm"] == true
        || action["options"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        || action["comment"] == true
    {
        format!("{label}…")
    } else {
        label.to_owned()
    }
}
