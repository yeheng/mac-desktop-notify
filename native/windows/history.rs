use super::*;
use serde_json::Value;
use windows_sys::Win32::{
    Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject},
    UI::Input::KeyboardAndMouse::EnableWindow,
};

pub(super) struct History {
    window: HWND,
    rows: Vec<Value>,
    shown: Vec<usize>,
    filter: usize,
    selected: Value,
}
impl History {
    pub fn new(window: HWND) -> Self {
        let this = Self {
            window,
            rows: vec![],
            shown: vec![],
            filter: 0,
            selected: Value::Null,
        };
        let control = |class: &str, id: i32, label: &str, style: i32, (x, y, width, height)| unsafe {
            let child = CreateWindowExW(
                if matches!(class, "EDIT" | "LISTBOX") {
                    WS_EX_CLIENTEDGE
                } else {
                    0
                },
                wide(class).as_ptr(),
                wide(label).as_ptr(),
                WS_VISIBLE
                    | WS_CHILD
                    | style as u32
                    | if class != "STATIC" { WS_TABSTOP } else { 0 },
                x,
                y,
                width,
                height,
                window,
                id as _,
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(child, WM_SETFONT, GetStockObject(DEFAULT_GUI_FONT) as _, 1);
        };
        control("COMBOBOX", 1, "", CBS_DROPDOWNLIST, (14, 14, 288, 220));
        for name in [
            "全部通知",
            "待处理",
            "进行中",
            "失败或未送达",
            "未读",
            "已置顶",
        ] {
            this.send(1, CB_ADDSTRING, 0, wide(name).as_ptr() as _);
        }
        this.send(1, CB_SETCURSEL, 0, 0);
        control(
            "LISTBOX",
            2,
            "",
            LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | WS_VSCROLL as i32,
            (14, 48, 288, 380),
        );
        control(
            "STATIC",
            3,
            "右键托盘图标可开启静默、切换模式或退出",
            0,
            (318, 16, 450, 22),
        );
        control(
            "EDIT",
            4,
            "",
            ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | WS_VSCROLL as i32,
            (318, 48, 450, 220),
        );
        control("STATIC", 20, "操作", 0, (318, 280, 200, 20));
        control("STATIC", 21, "选项", 0, (548, 280, 210, 20));
        control(
            "COMBOBOX",
            5,
            "",
            CBS_DROPDOWNLIST | WS_VSCROLL as i32,
            (318, 303, 219, 200),
        );
        control(
            "COMBOBOX",
            6,
            "",
            CBS_DROPDOWNLIST | WS_VSCROLL as i32,
            (548, 303, 220, 200),
        );
        control("STATIC", 22, "批注", 0, (318, 340, 52, 22));
        control("EDIT", 7, "", ES_AUTOHSCROLL, (368, 336, 294, 27));
        control("BUTTON", 8, "执行…", 0, (672, 334, 96, 30));
        for (i, name) in ["标为已读", "置顶", "打开链接", "稍后提醒", "重试…", "删除…"]
            .iter()
            .enumerate()
        {
            control(
                "BUTTON",
                9 + i as i32,
                name,
                0,
                (318 + i as i32 * 76, 397, 70, 31),
            );
        }
        for (i, name) in ["全部已读", "撤销删除", "发送测试"].iter().enumerate() {
            control(
                "BUTTON",
                15 + i as i32,
                name,
                0,
                (14 + i as i32 * 98, 440, 92, 30),
            );
        }
        control("BUTTON", 18, "退出应用", 0, (672, 440, 96, 30));
        this
    }
    fn child(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.window, id) }
    }
    fn send(&self, id: i32, msg: u32, w: usize, l: isize) -> isize {
        unsafe { SendMessageW(self.child(id), msg, w, l) }
    }
    fn label(&self, id: i32, text: &str) {
        unsafe {
            SetWindowTextW(self.child(id), wide(text).as_ptr());
        }
    }
    fn enable(&self, id: i32, on: bool) {
        unsafe {
            EnableWindow(self.child(id), on.into());
        }
    }
    pub fn notice(&self, text: &str) {
        self.label(3, text)
    }
    pub fn update(&mut self, rows: Vec<Value>, undo: bool) {
        self.rows = rows;
        self.enable(16, undo);
        self.reload();
    }
    fn reload(&mut self) {
        self.send(2, WM_SETREDRAW, 0, 0);
        let top = self.send(2, LB_GETTOPINDEX, 0, 0);
        self.send(2, LB_RESETCONTENT, 0, 0);
        self.shown.clear();
        let mut selected = 0;
        for (index, row) in self.rows.iter().enumerate() {
            if !match self.filter {
                1 => row["pending"] == true,
                2 => row["state"] == "running",
                3 => {
                    row["state"] == "failed"
                        || row["undelivered"] == true
                        || row["state"] == "interrupted"
                }
                4 => row["read"] != true,
                5 => row["pinned"] == true,
                _ => true,
            } {
                continue;
            }
            let marker = if row["pinned"] == true {
                "★ "
            } else if row["read"] != true {
                "● "
            } else {
                ""
            };
            let line = format!("{marker}{}  {}", text(row, "status"), text(row, "title"));
            if self.send(2, LB_ADDSTRING, 0, wide(&line).as_ptr() as _) < 0 {
                break;
            }
            if row["id"] == self.selected["id"] {
                selected = self.shown.len()
            }
            self.shown.push(index);
        }
        self.send(2, LB_SETCURSEL, selected, 0);
        self.send(2, LB_SETTOPINDEX, top.max(0) as _, 0);
        self.send(2, WM_SETREDRAW, 1, 0);
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.child(2), null(), 1);
        }
        self.select();
    }
    fn select(&mut self) {
        let index = self.send(2, LB_GETCURSEL, 0, 0) as usize;
        let row = self
            .shown
            .get(index)
            .map(|&i| self.rows[i].clone())
            .unwrap_or_default();
        let changed = self.selected["id"] != row["id"]
            || self.selected["revision"] != row["revision"]
            || self.selected["actions"] != row["actions"];
        self.selected = row;
        let row = &self.selected;
        let valid = !row.is_null();
        let detail = ["title", "time", "detail", "markdown", "result"]
            .iter()
            .map(|k| text(row, k))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let detail = detail.replace("\r\n", "\n").replace('\n', "\r\n");
        self.label(
            4,
            if valid {
                &detail
            } else {
                "暂无匹配的通知"
            },
        );
        self.label(
            9,
            if row["read"] == true {
                "标为未读"
            } else {
                "标为已读"
            },
        );
        self.label(
            10,
            if row["pinned"] == true {
                "取消置顶"
            } else {
                "置顶"
            },
        );
        self.label(
            12,
            if row["reminder"] == true {
                "取消提醒"
            } else {
                "5 分钟后"
            },
        );
        for id in [9, 10, 14] {
            self.enable(id, valid)
        }
        self.enable(11, row["link"] == true);
        self.enable(12, row["canRemind"] == true);
        self.enable(13, row["retry"] == true);
        if changed || !valid {
            self.send(5, CB_RESETCONTENT, 0, 0);
            if let Some(actions) = row["actions"].as_array() {
                for action in actions {
                    self.send(
                        5,
                        CB_ADDSTRING,
                        0,
                        wide(text(action, "label")).as_ptr() as _,
                    );
                }
            }
            self.send(5, CB_SETCURSEL, 0, 0);
            self.options();
        }
    }
    fn current(&self) -> &Value {
        &self.selected["actions"][self.send(5, CB_GETCURSEL, 0, 0) as usize]
    }
    fn options(&self) {
        let action = self.current();
        self.enable(5, !action.is_null());
        self.enable(8, !action.is_null());
        self.label(7, "");
        self.enable(7, action["comment"] == true);
        self.send(6, CB_RESETCONTENT, 0, 0);
        self.enable(
            6,
            action["options"].as_array().is_some_and(|v| !v.is_empty()),
        );
        if let Some(options) = action["options"].as_array() {
            for opt in options {
                self.send(
                    6,
                    CB_ADDSTRING,
                    0,
                    wide(opt.as_str().unwrap_or("")).as_ptr() as _,
                );
            }
        }
    }
    fn confirm(&self, prompt: &str) -> bool {
        unsafe {
            MessageBoxW(
                self.window,
                wide(prompt).as_ptr(),
                w!("确认操作"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            ) == IDYES
        }
    }
    pub fn action(&mut self, bridge: &Bridge, command: usize) {
        let code = (command >> 16) as u32;
        let button = command & 65535;
        match button {
            1 if code == CBN_SELCHANGE => {
                self.filter = self.send(1, CB_GETCURSEL, 0, 0) as usize;
                self.reload();
                return;
            }
            2 if code == LBN_SELCHANGE => {
                self.select();
                return;
            }
            5 if code == CBN_SELCHANGE => {
                self.options();
                return;
            }
            15 => return post(bridge, UiEvent::ReadAll),
            16 => return post(bridge, UiEvent::Undo),
            17 => {
                return post(
                    bridge,
                    UiEvent::Test {
                        kind: Default::default(),
                    },
                );
            }
            18 => {
                unsafe {
                    PostMessageW(self.window, EXIT, 0, 0);
                }
                return;
            }
            _ => {}
        }
        let row = &self.selected;
        let Ok(id) = text(row, "id").parse() else {
            return;
        };
        let revision = text(row, "revision").to_owned();
        let event = match button {
            8 => {
                let action = self.current();
                let Some(index) = action["index"].as_u64() else {
                    return;
                };
                let option = usize::try_from(self.send(6, CB_GETCURSEL, 0, 0)).ok();
                if option.is_none() && action["options"].as_array().is_some_and(|v| !v.is_empty()) {
                    unsafe {
                        MessageBoxW(self.window, w!("请先选择一项"), CLASS, MB_ICONINFORMATION);
                    }
                    return;
                }
                let mut buf = [0u16; 32768];
                let len = unsafe { GetWindowTextW(self.child(7), buf.as_mut_ptr(), buf.len() as _) }
                    as usize;
                let comment = (len > 0).then(|| String::from_utf16_lossy(&buf[..len]));
                let choice = option
                    .map(|i| action["options"][i].as_str().unwrap_or(""))
                    .unwrap_or("");
                if !self.confirm(&format!(
                    "{}\n\n{}  {}\n{}",
                    text(row, "title"),
                    text(action, "label"),
                    choice,
                    comment.as_deref().unwrap_or("")
                )) {
                    return;
                }
                UiEvent::Action {
                    id,
                    revision,
                    index: index as _,
                    option,
                    comment,
                }
            }
            9 => UiEvent::Read {
                ids: vec![id],
                read: row["read"] != true,
            },
            10 => UiEvent::Pin {
                ids: vec![id],
                pinned: row["pinned"] != true,
            },
            11 => UiEvent::Tap { id },
            12 => UiEvent::Remind {
                id,
                minutes: (row["reminder"] != true).then_some(5),
            },
            13 if self.confirm("重试发送已保存的答复？") => {
                UiEvent::Retry { id, revision }
            }
            14 if self.confirm("删除选中的通知？仍在等待答复的请求会结束。") => {
                UiEvent::Remove { ids: vec![id] }
            }
            _ => return,
        };
        post(bridge, event);
    }
}
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
