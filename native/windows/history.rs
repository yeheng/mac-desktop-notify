use super::ui::*;
use super::*;
use serde_json::Value;
use uuid::Uuid;
use windows_sys::Win32::{
    Graphics::Gdi::{
        COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
        DEFAULT_GUI_FONT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP,
        DeleteObject, GetStockObject, HFONT, HGDIOBJ, InvalidateRect, RestoreDC, SaveDC,
    },
    System::SystemServices::SS_CENTER,
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_SETCUEBANNER, ODS_SELECTED, PBM_SETPOS, PBM_SETRANGE32, PBS_SMOOTH,
        },
        Input::KeyboardAndMouse::{
            GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_F, VK_J,
            VK_RETURN, VK_SHIFT, VK_Z,
        },
    },
};

const FILTERS: [(&str, usize); 9] = [
    ("全部通知", 0),
    ("待处理", 1),
    ("进行中", 2),
    ("未读", 3),
    ("失败或中断", 4),
    ("已完成或取消", 5),
    ("未送达", 6),
    ("未展示", 7),
    ("正在显示", 8),
];
const EMPTY_MESSAGES: [&str; 9] = [
    "暂无通知",
    "暂无待处理请求",
    "当前没有进行中的任务",
    "已全部阅读",
    "没有失败或中断的任务",
    "没有已完成或取消的任务",
    "没有未送达的决定",
    "没有未展示的通知",
    "当前没有正在显示的通知",
];
const ROW_HEIGHT: i32 = 58;
const ACCENT: u32 = rgb(0x00, 0x78, 0xD7);
const WARNING: u32 = rgb(0xC2, 0x5A, 0x00);

pub(super) struct History {
    window: HWND,
    bridge: Bridge,
    rows: Vec<Value>,
    live: Vec<Value>,
    shown: Vec<usize>,
    filter: usize,
    group: String,
    groups: Vec<String>,
    search: String,
    undo: bool,
    selected: Value,
    action_key: String,
    global_search: bool,
    saved: Option<(usize, String, String)>,
    focus_id: Option<String>,
    force_first: bool,
    normal: HFONT,
    bold: HFONT,
}

impl Drop for History {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.bold as HGDIOBJ);
        }
    }
}

impl History {
    pub fn new(window: HWND, bridge: Bridge) -> Self {
        let filter = control(
            window,
            "COMBOBOX",
            1,
            "",
            (WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST as u32) | WS_VSCROLL,
            (12, 10, 136, 220),
        );
        let group = control(
            window,
            "COMBOBOX",
            19,
            "",
            (WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST as u32) | WS_VSCROLL,
            (154, 10, 112, 220),
        );
        let search = control(
            window,
            "EDIT",
            20,
            "",
            WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            (272, 12, 292, 24),
        );
        send(
            search,
            EM_SETCUEBANNER,
            1,
            wide("搜索标题、正文、来源与分组").as_ptr() as _,
        );
        control(
            window,
            "BUTTON",
            21,
            "设置",
            WS_VISIBLE | WS_TABSTOP | (BS_PUSHBUTTON as u32),
            (572, 10, 96, 26),
        );
        control(
            window,
            "BUTTON",
            22,
            "快捷键",
            WS_VISIBLE | WS_TABSTOP | (BS_PUSHBUTTON as u32),
            (674, 10, 102, 26),
        );
        control(
            window,
            "STATIC",
            3,
            "右键托盘图标可开启静默、切换模式或退出",
            WS_VISIBLE,
            (308, 42, 468, 20),
        );
        let list = control(
            window,
            "LISTBOX",
            2,
            "",
            WS_VISIBLE
                | WS_TABSTOP
                | (LBS_NOTIFY
                    | LBS_OWNERDRAWFIXED
                    | LBS_HASSTRINGS
                    | LBS_EXTENDEDSEL
                    | LBS_NOINTEGRALHEIGHT) as u32
                | WS_VSCROLL,
            (12, 42, 280, 348),
        );
        send(list, LB_SETITEMHEIGHT, 0, ROW_HEIGHT as isize);
        control(
            window,
            "EDIT",
            4,
            "",
            WS_VISIBLE
                | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_NOHIDESEL) as u32
                | WS_VSCROLL,
            (308, 66, 468, 166),
        );
        let progress = control(
            window,
            "msctls_progress32",
            23,
            "",
            WS_VISIBLE | PBS_SMOOTH,
            (308, 238, 468, 8),
        );
        send(progress, PBM_SETRANGE32, 0, 1000);
        show(progress, false);
        for (id, label, x, w) in [
            (25, "操作", 308, 100),
            (26, "选项", 452, 100),
            (27, "批注", 592, 70),
        ] {
            control(window, "STATIC", id, label, WS_VISIBLE, (x, 252, w, 16));
        }
        control(
            window,
            "COMBOBOX",
            5,
            "",
            (WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST as u32) | WS_VSCROLL,
            (308, 270, 140, 200),
        );
        control(
            window,
            "COMBOBOX",
            6,
            "",
            (WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST as u32) | WS_VSCROLL,
            (452, 270, 136, 200),
        );
        control(
            window,
            "EDIT",
            7,
            "",
            WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            (592, 272, 104, 24),
        );
        control(
            window,
            "BUTTON",
            8,
            "执行…",
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            (700, 268, 76, 28),
        );
        for (id, label, x, w) in [
            (30, "复制原文", 308, 86),
            (11, "打开原文", 398, 86),
            (12, "5 分钟后提醒", 488, 96),
            (33, "静音此组", 588, 96),
            (13, "重试…", 688, 88),
        ] {
            control(
                window,
                "BUTTON",
                id,
                label,
                WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                (x, 304, w, 28),
            );
        }
        for (id, label, x, w) in [
            (9, "标为已读", 12, 64),
            (10, "置顶", 80, 54),
            (14, "删除…", 138, 58),
            (16, "撤销删除", 200, 70),
        ] {
            control(
                window,
                "BUTTON",
                id,
                label,
                WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                (x, 398, w, 30),
            );
        }
        for (id, label, x, w) in [(15, "全部已读", 12, 78), (17, "发送测试", 94, 78)] {
            control(
                window,
                "BUTTON",
                id,
                label,
                WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                (x, 434, w, 30),
            );
        }
        control(
            window,
            "BUTTON",
            18,
            "退出应用",
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            (700, 434, 76, 30),
        );
        control(
            window,
            "STATIC",
            24,
            "",
            WS_VISIBLE | SS_CENTER,
            (320, 150, 444, 60),
        );
        control(
            window,
            "BUTTON",
            34,
            "发送测试通知",
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            (532, 220, 120, 30),
        );
        show(unsafe { GetDlgItem(window, 24) }, false);
        show(unsafe { GetDlgItem(window, 34) }, false);
        for (name, _) in FILTERS {
            send(filter, CB_ADDSTRING, 0, wide(name).as_ptr() as _);
        }
        for (index, (_, tag)) in FILTERS.iter().enumerate() {
            send(filter, CB_SETITEMDATA, index, *tag as isize);
        }
        send(filter, CB_SETCURSEL, 0, 0);
        send(group, CB_ADDSTRING, 0, wide("全部分组").as_ptr() as _);
        send(group, CB_SETCURSEL, 0, 0);
        Self {
            window,
            bridge,
            rows: vec![],
            live: vec![],
            shown: vec![],
            filter: 0,
            group: String::new(),
            groups: vec![],
            search: String::new(),
            undo: false,
            selected: Value::Null,
            action_key: String::new(),
            global_search: false,
            saved: None,
            focus_id: None,
            force_first: false,
            normal: unsafe { GetStockObject(DEFAULT_GUI_FONT) as HFONT },
            bold: bold_font(),
        }
    }

    fn child(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.window, id) }
    }

    fn send(&self, id: i32, msg: u32, w: usize, l: isize) -> isize {
        send(self.child(id), msg, w, l)
    }

    fn label(&self, id: i32, text: &str) {
        set_text(self.child(id), text);
    }

    fn enable(&self, id: i32, on: bool) {
        enable(self.child(id), on);
    }

    fn visible(&self, id: i32, on: bool) {
        show(self.child(id), on);
    }

    pub fn notice(&self, text: &str) {
        self.label(3, text)
    }

    fn subscribe(&self, visible: bool) {
        super::post(
            &self.bridge,
            UiEvent::History {
                visible,
                stack: visible && self.filter == 8,
            },
        );
    }

    fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.window) != 0 }
    }

    pub fn open(&mut self, filter: usize) {
        self.global_search = false;
        self.saved = None;
        self.group.clear();
        self.search.clear();
        self.action_key.clear();
        self.force_first = true;
        self.filter = filter;
        self.set_filter_ui(filter);
        send(self.child(19), CB_SETCURSEL, 0, 0);
        self.set_search_ui("");
        self.subscribe(true);
        self.reload();
    }

    pub fn focus_item(&mut self, id: String) {
        self.focus_id = Some(id);
    }

    pub fn closed(&mut self) {
        self.global_search = false;
        self.saved = None;
        self.focus_id = None;
        self.rows.clear();
        self.live.clear();
        self.undo = false;
        self.action_key.clear();
        self.reload();
    }

    pub fn update(&mut self, rows: Vec<Value>, undo: bool) {
        self.rows = rows;
        self.undo = undo;
        self.enable(16, undo);
        if self.is_visible() {
            self.reload();
        }
    }

    pub fn set_live(&mut self, items: Vec<Value>) {
        self.live = items;
        if self.filter == 8 && self.is_visible() {
            self.reload();
        }
    }

    fn set_filter_ui(&self, tag: usize) {
        if let Some(index) = FILTERS.iter().position(|(_, t)| *t == tag) {
            send(self.child(1), CB_SETCURSEL, index, 0);
        }
    }

    fn set_search_ui(&self, text: &str) {
        set_text(self.child(20), text);
    }

    fn set_group_ui(&self, group: &str) {
        let index = if group.is_empty() {
            0
        } else {
            self.groups
                .iter()
                .position(|g| g == group)
                .map_or(0, |i| i + 1)
        };
        send(self.child(19), CB_SETCURSEL, index, 0);
    }

    fn source(&self) -> Vec<Value> {
        if self.filter == 8 {
            self.live.clone()
        } else {
            self.rows.clone()
        }
    }

    fn matches_filter(&self, row: &Value) -> bool {
        match self.filter {
            1 => row["pending"] == true,
            2 => row["state"] == "running",
            3 => row["read"] != true,
            4 => row["state"] == "failed" || row["state"] == "interrupted",
            5 => row["state"] == "succeeded" || row["state"] == "cancelled",
            6 => row["undelivered"] == true || row["retry"] == true,
            7 => row["withheld"] == true,
            _ => true,
        }
    }

    fn matches_search(&self, row: &Value) -> bool {
        let query = self.search.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let tags = row["tags"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let haystack = format!(
            "{} {} {} {} {}",
            text(row, "title"),
            text(row, "markdown"),
            text(row, "source"),
            text(row, "group"),
            tags
        )
        .to_lowercase();
        haystack.contains(&query)
    }

    fn selected_rows(&self) -> Vec<Value> {
        let source = self.source();
        let count = self.send(2, LB_GETSELCOUNT, 0, 0).max(0) as usize;
        let mut indices = vec![0i32; count];
        let mut out = Vec::new();
        if count > 0 {
            let n = self
                .send(2, LB_GETSELITEMS, count, indices.as_mut_ptr() as _)
                .max(0) as usize;
            for &index in &indices[..n] {
                if let Some(&source_index) = self.shown.get(index as usize)
                    && let Some(row) = source.get(source_index)
                {
                    out.push(row.clone());
                }
            }
        }
        if out.is_empty() {
            // LB_SETCURSEL 在扩展选择列表框里只移动光标，不改变选择状态。
            let cursor = self.send(2, LB_GETCURSEL, 0, 0);
            if cursor >= 0
                && let Some(&source_index) = self.shown.get(cursor as usize)
                && let Some(row) = source.get(source_index)
            {
                out.push(row.clone());
            }
        }
        out
    }

    fn reset_filters(&mut self) {
        self.global_search = false;
        self.saved = None;
        self.filter = 0;
        self.group.clear();
        self.search.clear();
        self.set_filter_ui(0);
        self.set_group_ui("");
        self.set_search_ui("");
        self.subscribe(true);
        self.reload();
    }

    fn reload(&mut self) {
        let source = self.source();
        let selected_ids: Vec<String> = self
            .selected_rows()
            .iter()
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect();
        let mut names: Vec<String> = Vec::new();
        for row in &source {
            let name = text(row, "group");
            if !name.is_empty() && !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        }
        let names_changed = names != self.groups;
        self.groups = names;
        if names_changed || self.group.is_empty() {
            send(self.child(19), CB_RESETCONTENT, 0, 0);
            send(
                self.child(19),
                CB_ADDSTRING,
                0,
                wide("全部分组").as_ptr() as _,
            );
            for name in &self.groups {
                send(self.child(19), CB_ADDSTRING, 0, wide(name).as_ptr() as _);
            }
        }
        if !self.group.is_empty() && !self.groups.iter().any(|g| g == &self.group) {
            self.group.clear();
        }
        self.set_group_ui(&self.group);
        let group = self.group.clone();
        self.send(2, WM_SETREDRAW, 0, 0);
        let top = self.send(2, LB_GETTOPINDEX, 0, 0);
        self.send(2, LB_RESETCONTENT, 0, 0);
        self.shown.clear();
        let mut select: Vec<usize> = Vec::new();
        let mut focused = false;
        for (index, row) in source.iter().enumerate() {
            if !self.matches_filter(row) {
                continue;
            }
            if !group.is_empty() && text(row, "group") != group {
                continue;
            }
            if !self.matches_search(row) {
                continue;
            }
            let marker = if row["pinned"] == true {
                "★ "
            } else if row["read"] != true {
                "● "
            } else {
                ""
            };
            let line = format!(
                "{marker}{}  {}  {}",
                text(row, "title"),
                summary(row),
                text(row, "time")
            );
            if self.send(2, LB_ADDSTRING, 0, wide(&line).as_ptr() as _) < 0 {
                break;
            }
            let position = self.shown.len();
            self.shown.push(index);
            let id = text(row, "id");
            let focus = self.focus_id.as_deref() == Some(id) && !id.is_empty();
            if (!selected_ids.is_empty() && selected_ids.iter().any(|s| s == id)) || focus {
                select.push(position);
            }
            if focus {
                focused = true;
                self.focus_id = None;
            }
        }
        if !focused && (self.force_first || select.is_empty()) && !self.shown.is_empty() {
            select = vec![0];
        }
        self.force_first = false;
        for &index in &select {
            self.send(2, LB_SETSEL, 1, index as isize);
        }
        if let Some(&first) = select.first() {
            self.send(2, LB_SETCURSEL, first, 0);
            self.send(2, LB_SETTOPINDEX, first, 0);
        } else {
            self.send(2, LB_SETCURSEL, usize::MAX, 0);
            self.send(2, LB_SETTOPINDEX, top.max(0) as _, 0);
        }
        self.send(2, WM_SETREDRAW, 1, 0);
        unsafe {
            InvalidateRect(self.child(2), null(), 1);
        }
        let unread = self
            .shown
            .iter()
            .filter(|&&i| source[i]["read"] != true)
            .count();
        let active = FILTERS
            .iter()
            .find(|(_, tag)| *tag == self.filter)
            .map(|(name, _)| *name)
            .unwrap_or("全部通知");
        let title = format!(
            "通知中心 — {} · {} 条通知 · {} 条未读",
            active,
            self.shown.len(),
            unread
        );
        unsafe {
            SetWindowTextW(self.window, wide(&title).as_ptr());
        }
        self.refresh();
    }

    fn empty_query(&self) -> bool {
        !self.search.trim().is_empty() || !self.group.is_empty()
    }

    fn placeholder_for_empty(&self) -> (&'static str, &'static str) {
        if self.empty_query() {
            ("没有找到匹配的通知", "清除筛选")
        } else if self.filter != 0 {
            (EMPTY_MESSAGES[self.filter], "查看全部")
        } else {
            (EMPTY_MESSAGES[0], "发送测试通知")
        }
    }

    fn refresh(&mut self) {
        let selected = self.selected_rows();
        let count = selected.len();
        let rows_empty = self.shown.is_empty();
        let has_unread = selected.iter().any(|row| row["read"] != true);
        let unpinned = selected.iter().any(|row| row["pinned"] != true);
        self.label(
            9,
            if has_unread {
                "标为已读"
            } else {
                "标为未读"
            },
        );
        self.label(10, if unpinned { "置顶" } else { "取消置顶" });
        self.enable(9, count > 0);
        self.enable(10, count > 0);
        self.enable(14, count > 0);
        self.enable(16, self.undo);
        if rows_empty {
            self.selected = Value::Null;
            self.action_key.clear();
            self.set_empty(true);
            let (message, reset) = self.placeholder_for_empty();
            self.label(24, message);
            self.label(34, reset);
            self.visible(2, false);
            return;
        }
        self.visible(2, true);
        if count != 1 {
            self.selected = Value::Null;
            self.action_key.clear();
            self.set_empty(false);
            self.set_single(false);
            self.visible(24, true);
            self.visible(34, false);
            self.label(
                24,
                &if count > 1 {
                    format!("已选择 {count} 条通知")
                } else {
                    "选择一条通知查看详情".into()
                },
            );
            return;
        }
        let row = selected[0].clone();
        self.selected = row.clone();
        self.set_empty(false);
        self.set_single(true);
        let detail = detail_text(&row).replace('\n', "\r\n");
        set_text(self.child(4), &detail);
        self.label(30, "复制原文");
        self.enable(30, !text(&row, "markdown").is_empty());
        self.enable(11, row["link"] == true);
        self.label(
            12,
            if row["reminder"] == true {
                "取消提醒"
            } else {
                "5 分钟后提醒"
            },
        );
        self.enable(12, row["canRemind"] == true);
        let group = text(&row, "group");
        self.label(
            33,
            if row["muted"] == true {
                "解除静音"
            } else {
                "静音此组"
            },
        );
        self.enable(33, !group.is_empty());
        let retry = row["retry"] == true;
        self.visible(13, retry);
        self.enable(13, retry);
        let progress = self.child(23);
        if let Some(value) = row["progress"].as_f64() {
            let value = (value.clamp(0.0, 1.0) * 1000.0).round() as isize;
            send(progress, PBM_SETRANGE32, 0, 1000);
            send(progress, PBM_SETPOS, value.max(0) as usize, 0);
            show(progress, true);
        } else {
            show(progress, false);
        }
        let key = format!(
            "{}\u{1}{}\u{1}{}",
            text(&row, "id"),
            text(&row, "revision"),
            row["actions"]
        );
        if key != self.action_key {
            self.action_key = key;
            set_text(self.child(7), "");
            let actions = row["actions"].as_array().cloned().unwrap_or_default();
            send(self.child(5), CB_RESETCONTENT, 0, 0);
            for action in &actions {
                send(
                    self.child(5),
                    CB_ADDSTRING,
                    0,
                    wide(text(action, "label")).as_ptr() as _,
                );
            }
            send(
                self.child(5),
                CB_SETCURSEL,
                if actions.is_empty() { usize::MAX } else { 0 },
                0,
            );
            self.populate_options();
        }
    }

    fn set_empty(&self, empty: bool) {
        self.visible(24, empty);
        self.visible(34, empty);
        if empty {
            self.set_single(false);
        }
    }

    fn set_single(&self, single: bool) {
        for id in [4, 5, 6, 7, 8, 25, 26, 27, 30, 11, 12, 33] {
            self.visible(id, single);
        }
        if !single {
            self.visible(13, false);
            self.visible(23, false);
            self.enable(8, false);
        }
        if single {
            self.visible(13, true);
            self.visible(23, true);
        }
    }

    fn current_action(&self) -> Option<Value> {
        let index = self.send(5, CB_GETCURSEL, 0, 0);
        if index < 0 {
            return None;
        }
        self.selected["actions"].get(index as usize).cloned()
    }

    fn populate_options(&self) {
        let action = self.current_action();
        let exists = action.is_some();
        self.enable(5, exists);
        self.enable(8, exists);
        let action = action.unwrap_or(Value::Null);
        let comment = action["comment"] == true;
        self.enable(7, comment);
        if !comment {
            set_text(self.child(7), "");
        }
        self.send(6, CB_RESETCONTENT, 0, 0);
        let options = action["options"].as_array().cloned().unwrap_or_default();
        self.enable(6, exists && !options.is_empty());
        for opt in &options {
            self.send(
                6,
                CB_ADDSTRING,
                0,
                wide(opt.as_str().unwrap_or("")).as_ptr() as _,
            );
        }
        self.send(
            6,
            CB_SETCURSEL,
            if options.is_empty() { usize::MAX } else { 0 },
            0,
        );
    }

    fn confirm(&self, title: &str, detail: &str) -> bool {
        let prompt = if detail.is_empty() {
            title.to_owned()
        } else {
            format!("{title}\n\n{detail}")
        };
        unsafe {
            MessageBoxW(
                self.window,
                wide(&prompt).as_ptr(),
                w!("确认操作"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            ) == IDYES
        }
    }

    fn open_selected(&self) {
        let selected = self.selected_rows();
        if selected.len() == 1
            && selected[0]["link"] == true
            && let Ok(id) = text(&selected[0], "id").parse::<Uuid>()
        {
            super::post(&self.bridge, UiEvent::Tap { id });
        }
    }

    fn delete_selection(&mut self) {
        let selected = self.selected_rows();
        let ids: Vec<Uuid> = selected
            .iter()
            .filter_map(|row| text(row, "id").parse().ok())
            .collect();
        if ids.is_empty() {
            return;
        }
        let waiting = selected.iter().filter(|row| row["pending"] == true).count();
        let detail = if waiting > 0 {
            format!("所选通知中有 {waiting} 条仍在等待答复，删除后这些请求会结束。可立即撤销删除。")
        } else {
            "删除后可在底部点「撤销删除」恢复（Ctrl+Z）。".into()
        };
        if self.confirm("删除选中的通知？", &detail) {
            super::post(&self.bridge, UiEvent::Remove { ids });
        }
    }

    fn empty_action(&mut self) {
        let rows_empty = self.shown.is_empty();
        if rows_empty && self.filter == 0 && !self.empty_query() {
            super::post(
                &self.bridge,
                UiEvent::Test {
                    kind: Default::default(),
                },
            );
        } else {
            self.reset_filters();
        }
    }

    fn begin_global_search(&mut self) {
        if !self.global_search {
            self.saved = Some((self.filter, self.group.clone(), self.search.clone()));
            self.global_search = true;
        }
        if self.filter == 8 {
            self.filter = 0;
            self.set_filter_ui(0);
            self.subscribe(true);
        } else {
            self.filter = 0;
            self.set_filter_ui(0);
        }
        self.group.clear();
        self.set_group_ui("");
        self.search.clear();
        self.set_search_ui("");
        self.reload();
    }

    fn end_global_search(&mut self) {
        self.global_search = false;
        if let Some((filter, group, search)) = self.saved.take() {
            self.filter = filter;
            self.set_filter_ui(filter);
            self.group = group;
            self.set_group_ui(&self.group);
            self.search = search;
            self.set_search_ui(&self.search);
            self.subscribe(true);
            self.reload();
        }
    }

    pub fn show_shortcuts(&self) {
        let text = "Ctrl+F  搜索当前范围\nCtrl+J  跨全部搜索（Esc 恢复之前的筛选）\n↑ ↓  移动选择\n回车 / 双击  打开所选通知的链接\nDelete  删除所选通知\nCtrl+Z  撤销最近一次删除\nEsc  取消搜索 / 退出筛选 / 关闭在屏列表";
        unsafe {
            MessageBoxW(
                self.window,
                wide(text).as_ptr(),
                w!("通知中心快捷键"),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }

    pub fn key(&mut self, key: u32, ctrl: bool) -> bool {
        match key {
            k if ctrl && k == VK_F as u32 => {
                unsafe {
                    SetFocus(self.child(20));
                }
                true
            }
            k if ctrl && k == VK_J as u32 => {
                unsafe {
                    SetFocus(self.child(20));
                }
                self.begin_global_search();
                true
            }
            k if k == VK_ESCAPE as u32 => {
                let focus = unsafe { GetFocus() };
                if self.global_search {
                    self.end_global_search();
                } else if self.filter == 8 {
                    unsafe {
                        PostMessageW(self.window, WM_CLOSE, 0, 0);
                    }
                } else if focus == self.child(20) {
                    if !self.search.is_empty() {
                        self.search.clear();
                        self.set_search_ui("");
                        self.reload();
                    } else {
                        unsafe {
                            SetFocus(self.child(2));
                        }
                    }
                } else if self.filter != 0 || !self.group.is_empty() {
                    self.reset_filters();
                } else {
                    unsafe {
                        SetFocus(self.child(2));
                    }
                }
                true
            }
            k if k == VK_RETURN as u32 => {
                let focus = unsafe { GetFocus() };
                if focus == self.child(2) {
                    self.open_selected();
                    true
                } else {
                    false
                }
            }
            k if k == VK_DELETE as u32 => {
                let focus = unsafe { GetFocus() };
                if focus == self.child(2) {
                    self.delete_selection();
                    true
                } else {
                    false
                }
            }
            k if ctrl && k == VK_Z as u32 => {
                let focus = unsafe { GetFocus() };
                if focus == self.child(2) && self.undo {
                    super::post(&self.bridge, UiEvent::Undo);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    pub fn action(&mut self, command: usize) {
        let code = (command >> 16) as u32;
        let button = (command & 65535) as i32;
        match (button, code) {
            (1, code) if code == CBN_SELCHANGE => {
                let index = self.send(1, CB_GETCURSEL, 0, 0);
                if index >= 0 {
                    let tag = self.send(1, CB_GETITEMDATA, index as usize, 0);
                    self.filter = tag.max(0) as usize;
                }
                self.focus_id = None;
                self.subscribe(true);
                self.reload();
                return;
            }
            (19, code) if code == CBN_SELCHANGE => {
                let index = self.send(19, CB_GETCURSEL, 0, 0);
                self.group = if index > 0 {
                    self.groups
                        .get(index as usize - 1)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                self.reload();
                return;
            }
            (20, code) if code == EN_CHANGE => {
                let next = hwnd_text(self.child(20));
                if next != self.search {
                    self.search = next;
                    self.reload();
                }
                return;
            }
            (2, code) if code == LBN_SELCHANGE => {
                // LB_SETCURSEL 在扩展选择列表里只移动光标；Ctrl/Shift 交互保持多选，其余同步成单选。
                let cursor = self.send(2, LB_GETCURSEL, 0, 0);
                let modified = unsafe {
                    let down = |key: u16| (GetKeyState(key as i32) as u16 & 0x8000) != 0;
                    down(VK_CONTROL) || down(VK_SHIFT)
                };
                if cursor >= 0 && !modified && self.send(2, LB_GETSEL, cursor as usize, 0) == 0 {
                    self.send(2, LB_SETSEL, 0, -1);
                    self.send(2, LB_SETSEL, 1, cursor);
                }
                self.refresh();
                return;
            }
            (2, code) if code == LBN_DBLCLK => {
                self.open_selected();
                return;
            }
            (5, code) if code == CBN_SELCHANGE => {
                set_text(self.child(7), "");
                self.populate_options();
                return;
            }
            _ if code != BN_CLICKED => return,
            (15, _) => {
                super::post(&self.bridge, UiEvent::ReadAll);
                return;
            }
            (16, _) => {
                super::post(&self.bridge, UiEvent::Undo);
                return;
            }
            (17, _) => {
                super::post(
                    &self.bridge,
                    UiEvent::Test {
                        kind: Default::default(),
                    },
                );
                return;
            }
            (18, _) => {
                unsafe {
                    PostMessageW(self.window, super::EXIT, 0, 0);
                }
                return;
            }
            (34, _) => {
                self.empty_action();
                return;
            }
            _ => {}
        }
        let selected = self.selected_rows();
        let ids: Vec<Uuid> = selected
            .iter()
            .filter_map(|row| text(row, "id").parse().ok())
            .collect();
        if ids.is_empty() {
            return;
        }
        match button {
            9 => {
                let read = selected.iter().any(|row| row["read"] != true);
                super::post(&self.bridge, UiEvent::Read { ids, read });
            }
            10 => {
                let pinned = selected.iter().any(|row| row["pinned"] != true);
                super::post(&self.bridge, UiEvent::Pin { ids, pinned });
            }
            14 => self.delete_selection(),
            _ => {
                if selected.len() != 1 {
                    return;
                }
                let row = &selected[0];
                let id = ids[0];
                let revision = text(row, "revision").to_owned();
                let event = match button {
                    8 => {
                        let Some(action) = self.current_action() else {
                            return;
                        };
                        let Some(index) = action["index"].as_u64() else {
                            return;
                        };
                        let option = match self.send(6, CB_GETCURSEL, 0, 0) {
                            index if index >= 0 => Some(index as usize),
                            _ => None,
                        };
                        let has_options = action["options"]
                            .as_array()
                            .is_some_and(|items| !items.is_empty());
                        if option.is_none() && has_options {
                            unsafe {
                                MessageBoxW(
                                    self.window,
                                    w!("请先选择一项"),
                                    CLASS,
                                    MB_ICONINFORMATION,
                                );
                            }
                            return;
                        }
                        let comment = (action["comment"] == true).then(|| hwnd_text(self.child(7)));
                        let choice = option
                            .and_then(|i| action["options"].get(i))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let needs_confirm =
                            action["confirm"] == true || has_options || comment.is_some();
                        if needs_confirm
                            && !self.confirm(
                                &format!("确认{}：{}", text(&action, "label"), text(row, "title")),
                                &format!(
                                    "{}\n{}",
                                    if comment.is_some() {
                                        "可填写批注；确认后发送给请求方。"
                                    } else {
                                        "确认后结果会发送给请求方。"
                                    },
                                    if choice.is_empty() {
                                        String::new()
                                    } else {
                                        format!(
                                            "已选：{} {}",
                                            choice,
                                            comment.as_deref().unwrap_or("")
                                        )
                                    }
                                ),
                            )
                        {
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
                    11 => {
                        if row["link"] != true {
                            return;
                        }
                        UiEvent::Tap { id }
                    }
                    12 => UiEvent::Remind {
                        id,
                        minutes: (row["reminder"] != true).then_some(5),
                    },
                    13 => {
                        if !self.confirm("重试原决定？", text(row, "title")) {
                            return;
                        }
                        UiEvent::Retry { id, revision }
                    }
                    30 => {
                        clipboard(text(row, "markdown"));
                        return;
                    }
                    33 => {
                        let group = text(row, "group");
                        if group.is_empty() {
                            return;
                        }
                        UiEvent::Mute {
                            group: group.to_owned(),
                            enabled: row["muted"] != true,
                        }
                    }
                    _ => return,
                };
                super::post(&self.bridge, event);
            }
        }
    }

    pub(super) fn draw_item(&self, dis: &DRAWITEMSTRUCT) {
        let index = dis.itemID;
        if index as usize >= self.shown.len() {
            return;
        }
        let source = self.source();
        let Some(row) = self.shown.get(index as usize).and_then(|&i| source.get(i)) else {
            return;
        };
        unsafe {
            let hdc = dis.hDC;
            let rect = dis.rcItem;
            let selected = (dis.itemState & ODS_SELECTED) != 0;
            SaveDC(hdc);
            let background = if selected {
                sys_color(COLOR_HIGHLIGHT)
            } else {
                sys_color(COLOR_WINDOW)
            };
            let foreground = if selected {
                sys_color(COLOR_HIGHLIGHTTEXT)
            } else {
                sys_color(COLOR_WINDOWTEXT)
            };
            let muted = if selected {
                foreground
            } else {
                sys_color(COLOR_GRAYTEXT)
            };
            fill(hdc, &rect, background);
            let unread = row["read"] != true;
            let failed = row["undelivered"] == true
                || row["retry"] == true
                || row["state"] == "failed"
                || row["state"] == "interrupted";
            let pending = row["pending"] == true;
            let pinned = row["pinned"] == true;
            let marker = if pinned {
                "★"
            } else if failed {
                "!"
            } else if pending || unread {
                "●"
            } else {
                ""
            };
            if !marker.is_empty() {
                let color = if failed { WARNING } else { ACCENT };
                let mut marker_rect = RECT {
                    left: rect.left + 8,
                    top: rect.top + 8,
                    right: rect.left + 28,
                    bottom: rect.top + 30,
                };
                draw_text(
                    hdc,
                    marker,
                    &mut marker_rect,
                    self.bold,
                    color,
                    DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
            let mut title_rect = RECT {
                left: rect.left + 30,
                top: rect.top + 7,
                right: rect.right - 84,
                bottom: rect.top + 29,
            };
            draw_text(
                hdc,
                text(row, "title"),
                &mut title_rect,
                if unread { self.bold } else { self.normal },
                foreground,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let mut time_rect = RECT {
                left: rect.right - 84,
                top: rect.top + 9,
                right: rect.right - 10,
                bottom: rect.top + 27,
            };
            draw_text(
                hdc,
                text(row, "time"),
                &mut time_rect,
                self.normal,
                muted,
                DT_RIGHT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let mut summary_rect = RECT {
                left: rect.left + 30,
                top: rect.top + 29,
                right: rect.right - 10,
                bottom: rect.top + 47,
            };
            let line = summary(row);
            draw_text(
                hdc,
                &line,
                &mut summary_rect,
                self.normal,
                muted,
                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            if let Some(progress) = row["progress"].as_f64() {
                let track = RECT {
                    left: rect.left + 30,
                    top: rect.top + 49,
                    right: rect.right - 10,
                    bottom: rect.top + 53,
                };
                fill(hdc, &track, rgb(0xD0, 0xD0, 0xD0));
                let width = ((track.right - track.left) as f64 * progress.clamp(0.0, 1.0)) as i32;
                if width > 0 {
                    let filled = RECT {
                        right: track.left + width,
                        ..track
                    };
                    fill(hdc, &filled, if selected { foreground } else { ACCENT });
                }
            }
            RestoreDC(hdc, -1);
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn summary(row: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let status = text(row, "status");
    if !status.is_empty() {
        parts.push(status.to_owned());
    }
    if let Some(progress) = row["progress"].as_f64() {
        parts.push(format!("{:.0}%", progress * 100.0));
    }
    let source = text(row, "source");
    let group = text(row, "group");
    let source = if !source.is_empty() { source } else { group };
    if !source.is_empty() && source != "通知" {
        parts.push(source.to_owned());
    }
    if parts.is_empty() {
        let detail = text(row, "detail");
        if !detail.is_empty() {
            parts.push(detail.to_owned());
        }
    }
    parts.join(" · ")
}

fn detail_text(item: &Value) -> String {
    let mut out = String::new();
    out.push_str(text(item, "title"));
    let mut meta: Vec<String> = Vec::new();
    let add = |meta: &mut Vec<String>, value: &str| {
        for part in value.split(" · ") {
            if !part.is_empty() && !meta.iter().any(|existing| existing == part) {
                meta.push(part.to_owned());
            }
        }
    };
    add(&mut meta, &summary(item));
    add(&mut meta, text(item, "detail"));
    if text(item, "urgency") == "critical" {
        let urgent = "紧急".to_owned();
        if !meta.iter().any(|m| m == &urgent) {
            meta.insert(0, urgent);
        }
    } else if text(item, "urgency") == "low" {
        let low = "低优先级".to_owned();
        if !meta.iter().any(|m| m == &low) {
            meta.push(low);
        }
    }
    if let Some(tags) = item["tags"].as_array() {
        for tag in tags
            .iter()
            .filter_map(Value::as_str)
            .filter(|t| !t.is_empty())
        {
            let piece = format!("#{tag}");
            if !meta.contains(&piece) {
                meta.push(piece);
            }
        }
    }
    let time = text(item, "time");
    if !time.is_empty() && !meta.iter().any(|m| m == time) {
        meta.push(time.to_owned());
    }
    if !meta.is_empty() {
        out.push('\n');
        out.push_str(&meta.join(" · "));
    }
    if let Some(blocks) = item["blocks"].as_array() {
        for block in blocks {
            out.push_str(
                "

",
            );
            if block["code"] == true {
                out.push_str(
                    "代码：
",
                );
            }
            out.push_str(text(block, "text"));
        }
    } else {
        let markdown = text(item, "markdown");
        if !markdown.is_empty() {
            out.push_str(
                "

",
            );
            out.push_str(markdown);
        }
    }
    let result = text(item, "result");
    if !result.is_empty() {
        out.push_str(
            "

",
        );
        out.push_str(result);
    }
    out
}
