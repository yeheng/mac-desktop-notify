use super::ui::*;
use super::*;
use crate::config::{
    QuietHours, SystemNotificationMode, ThemeAppearance, ToastOverrides, ToastPosition,
};
use crate::native::{TestCard, UiEvent};
use serde_json::Value;
use windows_sys::Win32::{
    Graphics::Gdi::{
        BeginPaint, COLOR_BTNFACE, COLOR_GRAYTEXT, COLOR_WINDOWTEXT, DEFAULT_GUI_FONT,
        DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, DeleteObject, EndPaint,
        GetStockObject, GetSysColorBrush, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT,
    },
    System::SystemServices::SS_CENTER,
    UI::{
        Controls::{BST_CHECKED, EM_SETCUEBANNER, SetScrollInfo},
        Input::KeyboardAndMouse::SetFocus,
    },
};

const PAGES: [&str; 6] = ["通用", "通知", "布局", "显示方式", "外观", "工具"];
const FOCUS_ITEMS: [&str; 5] = ["日常", "编程", "专注", "演示", "安静"];
const FOCUS_VALUES: [&str; 5] = ["daily", "coding", "focus", "presentation", "quiet"];
const MIRROR_ITEMS: [&str; 3] = ["关闭", "仅未展示时", "始终"];
const MIRROR_VALUES: [&str; 3] = ["off", "whenHidden", "always"];
const POSITION_ITEMS: [&str; 6] = ["右上", "顶部居中", "左上", "右下", "底部居中", "左下"];
const POSITION_VALUES: [&str; 6] = [
    "topRight",
    "topCenter",
    "topLeft",
    "bottomRight",
    "bottomCenter",
    "bottomLeft",
];
const DISPLAY_ITEMS: [&str; 3] = ["横幅", "灵动岛", "托盘窗口"];
const THEME_ITEMS: [&str; 3] = ["跟随系统", "浅色", "深色"];
const THEME_VALUES: [&str; 3] = ["system", "light", "dark"];
const TEST_ITEMS: [&str; 5] = ["普通", "长文", "进度", "审批", "选项"];

#[derive(Clone, PartialEq)]
struct Draft {
    login: bool,
    follow: bool,
    redact: bool,
    focus: usize,
    mirror: usize,
    sound: bool,
    dwell: String,
    quiet: bool,
    start: String,
    end: String,
    position: usize,
    width: String,
    margin: String,
    lines: String,
    display: usize,
    island_radius: String,
    trigger_width: String,
    trigger_height: String,
    delay: String,
    theme: usize,
    font_size: String,
    radius: String,
    padding: String,
    opacity: String,
    light: [String; 4],
    dark: [String; 4],
}

#[derive(Clone, Copy)]
enum FieldKind {
    Check,
    Edit {
        placeholder: &'static str,
        width: i32,
    },
    Combo {
        items: &'static [&'static str],
        width: i32,
    },
    Button {
        label: &'static str,
        width: i32,
    },
    Label {
        text: &'static str,
    },
}

#[derive(Clone, Copy)]
struct Field {
    key: &'static str,
    kind: FieldKind,
}

struct Row {
    page: usize,
    section: &'static str,
    label: &'static str,
    note: &'static str,
    fields: Vec<Field>,
}

fn check(key: &'static str) -> Field {
    Field {
        key,
        kind: FieldKind::Check,
    }
}

fn edit(key: &'static str, placeholder: &'static str, width: i32) -> Field {
    Field {
        key,
        kind: FieldKind::Edit { placeholder, width },
    }
}

fn combo(key: &'static str, items: &'static [&'static str], width: i32) -> Field {
    Field {
        key,
        kind: FieldKind::Combo { items, width },
    }
}

fn button(key: &'static str, label: &'static str, width: i32) -> Field {
    Field {
        key,
        kind: FieldKind::Button { label, width },
    }
}

fn label(text: &'static str) -> Field {
    Field {
        key: "",
        kind: FieldKind::Label { text },
    }
}

fn field_width(field: &Field) -> i32 {
    match field.kind {
        FieldKind::Check => 20,
        FieldKind::Edit { width, .. } => width,
        FieldKind::Combo { width, .. } => width,
        FieldKind::Button { width, .. } => width,
        FieldKind::Label { text } => (text.chars().count() as i32) * 14 + 6,
    }
}

fn all_rows() -> Vec<Row> {
    vec![
        Row {
            page: 0,
            section: "启动与显示",
            label: "登录时启动",
            note: "登录 Windows 后自动在托盘运行。",
            fields: vec![check("login")],
        },
        Row {
            page: 0,
            section: "启动与显示",
            label: "跟随指针所在屏幕",
            note: "新通知会出现在鼠标指针所在的显示器上（横幅/灵动岛）；托盘窗口固定贴着托盘图标。",
            fields: vec![check("follow")],
        },
        Row {
            page: 0,
            section: "隐私",
            label: "录屏时隐藏内容",
            note: "演示模式下隐藏横幅和最近通知的内容，历史记录仍可查看。",
            fields: vec![check("redact")],
        },
        Row {
            page: 1,
            section: "通知方式",
            label: "通知模式",
            note: "日常显示全部；编程、专注、演示只保留重要与待处理消息；安静模式全部静默只进历史。",
            fields: vec![combo("focus", &FOCUS_ITEMS, 150)],
        },
        Row {
            page: 1,
            section: "通知方式",
            label: "系统通知镜像",
            note: "托盘窗口模式下同时发送到 Windows 通知中心；横幅/灵动岛模式使用系统通知展示。",
            fields: vec![combo("mirror", &MIRROR_ITEMS, 150)],
        },
        Row {
            page: 1,
            section: "通知方式",
            label: "播放提示音",
            note: "",
            fields: vec![check("sound")],
        },
        Row {
            page: 1,
            section: "通知方式",
            label: "停留时间（秒）",
            note: "",
            fields: vec![edit("dwell", "5", 86)],
        },
        Row {
            page: 1,
            section: "定时静默",
            label: "启用定时静默",
            note: "",
            fields: vec![check("quiet")],
        },
        Row {
            page: 1,
            section: "定时静默",
            label: "静默时段",
            note: "使用 24 小时制，可跨午夜。",
            fields: vec![
                label("至"),
                edit("start", "22:00", 76),
                edit("end", "08:00", 76),
            ],
        },
        Row {
            page: 2,
            section: "位置与尺寸",
            label: "横幅位置",
            note: "只影响横幅；灵动岛固定在屏幕顶部中央。",
            fields: vec![combo("position", &POSITION_ITEMS, 150)],
        },
        Row {
            page: 2,
            section: "位置与尺寸",
            label: "展开宽度（pt）",
            note: "横幅与灵动岛共用；灵动岛默认展开宽度为 540 pt。",
            fields: vec![edit("width", "382", 86)],
        },
        Row {
            page: 2,
            section: "位置与尺寸",
            label: "屏幕边距（pt）",
            note: "横幅距屏幕边缘的留白。",
            fields: vec![edit("margin", "8", 86)],
        },
        Row {
            page: 2,
            section: "位置与尺寸",
            label: "正文行数",
            note: "横幅与灵动岛共用。",
            fields: vec![edit("lines", "2", 86)],
        },
        Row {
            page: 3,
            section: "显示方式",
            label: "显示方式",
            note: "横幅与灵动岛使用 Windows 系统通知；托盘窗口从托盘图标旁弹出独立卡片。",
            fields: vec![combo("display", &DISPLAY_ITEMS, 150)],
        },
        Row {
            page: 3,
            section: "显示方式",
            label: "灵动岛圆角",
            note: "0–48 pt，默认 32 pt。",
            fields: vec![
                edit("island_radius", "32", 56),
                button("reset_radius", "默认", 64),
            ],
        },
        Row {
            page: 3,
            section: "顶部悬停",
            label: "顶部悬停区域宽度（pt）",
            note: "鼠标移到屏幕顶部中央这块区域会展开最近通知（仅灵动岛）。",
            fields: vec![edit("trigger_width", "240", 86)],
        },
        Row {
            page: 3,
            section: "顶部悬停",
            label: "顶部悬停区域高度（pt）",
            note: "",
            fields: vec![edit("trigger_height", "28", 86)],
        },
        Row {
            page: 3,
            section: "顶部悬停",
            label: "展开等待时间（秒）",
            note: "默认 0.25 秒；0 表示立即展开。",
            fields: vec![edit("delay", "0.25", 86)],
        },
        Row {
            page: 4,
            section: "横幅主题（仅横幅）",
            label: "应用外观",
            note: "这里的外观与配色只影响横幅，灵动岛使用独立样式。",
            fields: vec![combo("theme", &THEME_ITEMS, 150)],
        },
        Row {
            page: 4,
            section: "横幅主题（仅横幅）",
            label: "字号（pt）",
            note: "",
            fields: vec![edit("font_size", "默认", 86)],
        },
        Row {
            page: 4,
            section: "横幅主题（仅横幅）",
            label: "横幅圆角（pt）",
            note: "",
            fields: vec![edit("radius", "默认", 86)],
        },
        Row {
            page: 4,
            section: "横幅主题（仅横幅）",
            label: "左右内边距（pt）",
            note: "",
            fields: vec![edit("padding", "默认", 86)],
        },
        Row {
            page: 4,
            section: "横幅主题（仅横幅）",
            label: "不透明度（%）",
            note: "",
            fields: vec![edit("opacity", "默认", 86)],
        },
        Row {
            page: 4,
            section: "横幅配色（仅横幅）",
            label: "浅色",
            note: "",
            fields: vec![
                label("背景"),
                edit("light0", "#RRGGBB", 60),
                label("标题"),
                edit("light1", "#RRGGBB", 60),
                label("正文"),
                edit("light2", "#RRGGBB", 60),
                label("进度"),
                edit("light3", "#RRGGBB", 60),
            ],
        },
        Row {
            page: 4,
            section: "横幅配色（仅横幅）",
            label: "深色",
            note: "",
            fields: vec![
                label("背景"),
                edit("dark0", "#RRGGBB", 60),
                label("标题"),
                edit("dark1", "#RRGGBB", 60),
                label("正文"),
                edit("dark2", "#RRGGBB", 60),
                label("进度"),
                edit("dark3", "#RRGGBB", 60),
            ],
        },
        Row {
            page: 4,
            section: "横幅配色（仅横幅）",
            label: "横幅样式",
            note: "保存后生效。",
            fields: vec![button("reset_profile", "恢复横幅默认主题", 150)],
        },
        Row {
            page: 5,
            section: "通知测试",
            label: "测试通知类型",
            note: "测试通知会写入历史记录。",
            fields: vec![
                combo("test_kind", &TEST_ITEMS, 110),
                button("send_test", "发送测试", 92),
            ],
        },
        Row {
            page: 5,
            section: "开发工具",
            label: "命令行工具",
            note: "mdn.exe 与本应用同目录随包发布。",
            fields: vec![button("copy_mdn", "复制 mdn 路径", 130)],
        },
    ]
}

fn row_keywords(row: &Row) -> String {
    let mut out = format!(
        "{}{}{}{}",
        PAGES[row.page], row.section, row.label, row.note
    );
    for field in &row.fields {
        match field.kind {
            FieldKind::Combo { items, .. } => {
                for item in items {
                    out.push(' ');
                    out.push_str(item);
                }
            }
            FieldKind::Button { label, .. } => {
                out.push(' ');
                out.push_str(label);
            }
            FieldKind::Edit { placeholder, .. } => {
                out.push(' ');
                out.push_str(placeholder);
            }
            FieldKind::Label { text } => {
                out.push(' ');
                out.push_str(text);
            }
            FieldKind::Check => {}
        }
    }
    out
}

fn index_of(items: &[&str], value: &Value) -> usize {
    value
        .as_str()
        .and_then(|raw| items.iter().position(|item| *item == raw))
        .unwrap_or(0)
}

fn fmt_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        return format!("{}", value as i64);
    }
    let mut text = format!("{value}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

fn show_number(value: &Value) -> String {
    value.as_f64().map(fmt_number).unwrap_or_default()
}

fn color_array(value: &Value) -> [String; 4] {
    let mut out: [String; 4] = Default::default();
    if let Some(items) = value.as_array() {
        for (index, slot) in out.iter_mut().enumerate() {
            *slot = items
                .get(index)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
        }
    }
    out
}

fn draft_from_data(data: &Value) -> Draft {
    let toast = &data["toast"];
    let quiet = &data["quiet"];
    let profile = &toast["profiles"][0];
    let trigger_delay = toast["islandTriggerDelayMs"]
        .as_f64()
        .map(|ms| fmt_number(ms / 1000.0))
        .unwrap_or_else(|| "0.25".into());
    Draft {
        login: data["login"] == true,
        follow: data["follow"] == true,
        redact: data["redact"] == true,
        focus: index_of(&FOCUS_VALUES, &data["focus"]),
        mirror: index_of(&MIRROR_VALUES, &data["mirror"]),
        sound: data["sound"] == true,
        dwell: show_number(&data["dwell"]),
        quiet: quiet["enabled"] == true,
        start: quiet["start"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("22:00")
            .to_owned(),
        end: quiet["end"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("08:00")
            .to_owned(),
        position: index_of(&POSITION_VALUES, &data["position"]),
        width: show_number(&toast["width"]),
        margin: show_number(&toast["margin"]),
        lines: show_number(&toast["bodyMaxLines"]),
        display: match toast["backend"].as_str() {
            Some("island") => 1,
            Some("window") => 2,
            _ => 0,
        },
        island_radius: show_number(&toast["islandRadius"]),
        trigger_width: show_number(&toast["islandTriggerWidth"]),
        trigger_height: show_number(&toast["islandTriggerHeight"]),
        delay: trigger_delay,
        theme: index_of(&THEME_VALUES, &data["theme"]),
        font_size: show_number(&profile["fontSize"]),
        radius: show_number(&profile["radius"]),
        padding: show_number(&profile["padding"]),
        opacity: show_number(&profile["opacity"]),
        light: color_array(&profile["light"]),
        dark: color_array(&profile["dark"]),
    }
}

fn parse_number(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('.') || raw.ends_with('.') {
        return None;
    }
    let mut dot = false;
    let mut digits = 0;
    for ch in raw.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if ch == '.' && !dot {
            dot = true;
        } else {
            return None;
        }
    }
    if digits == 0 {
        return None;
    }
    raw.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn valid_clock(raw: &str) -> bool {
    let raw = raw.trim();
    let Some((hour, minute)) = raw.split_once(':') else {
        return false;
    };
    if hour.is_empty() || hour.len() > 2 || minute.len() != 2 {
        return false;
    }
    if !hour
        .chars()
        .chain(minute.chars())
        .all(|ch| ch.is_ascii_digit())
    {
        return false;
    }
    let Ok(hour) = hour.parse::<u32>() else {
        return false;
    };
    let Ok(minute) = minute.parse::<u32>() else {
        return false;
    };
    hour <= 23 && minute <= 59
}

fn valid_hex(raw: &str) -> bool {
    let raw = raw.trim();
    raw.len() == 7 && raw.starts_with('#') && raw[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

const NUMBERS: [(&str, f64, f64, bool, bool); 12] = [
    ("dwell", 0.1, 60.0, false, false),
    ("width", 160.0, 1200.0, false, false),
    ("margin", 0.0, 80.0, false, false),
    ("lines", 1.0, 20.0, true, false),
    ("trigger_width", 40.0, 600.0, true, false),
    ("trigger_height", 4.0, 80.0, true, false),
    ("delay", 0.0, 1.5, false, false),
    ("island_radius", 0.0, 48.0, true, false),
    ("font_size", 10.0, 32.0, false, true),
    ("radius", 0.0, 48.0, false, true),
    ("padding", 6.0, 32.0, false, true),
    ("opacity", 60.0, 100.0, false, true),
];

fn draft_text<'a>(draft: &'a Draft, key: &str) -> &'a str {
    match key {
        "dwell" => &draft.dwell,
        "width" => &draft.width,
        "margin" => &draft.margin,
        "lines" => &draft.lines,
        "trigger_width" => &draft.trigger_width,
        "trigger_height" => &draft.trigger_height,
        "delay" => &draft.delay,
        "island_radius" => &draft.island_radius,
        "font_size" => &draft.font_size,
        "radius" => &draft.radius,
        "padding" => &draft.padding,
        "opacity" => &draft.opacity,
        "start" => &draft.start,
        "end" => &draft.end,
        "light0" => &draft.light[0],
        "light1" => &draft.light[1],
        "light2" => &draft.light[2],
        "light3" => &draft.light[3],
        "dark0" => &draft.dark[0],
        "dark1" => &draft.dark[1],
        "dark2" => &draft.dark[2],
        "dark3" => &draft.dark[3],
        _ => "",
    }
}

fn build_configure(draft: &Draft) -> Result<UiEvent, (&'static str, String)> {
    let mut numbers: std::collections::HashMap<&'static str, f64> = Default::default();
    for (key, min, max, integer, optional) in NUMBERS {
        let raw = draft_text(draft, key).trim();
        if raw.is_empty() && optional {
            continue;
        }
        let Some(value) = parse_number(raw) else {
            return Err((
                key,
                format!(
                    "请输入 {} 到 {} 之间的{}。",
                    fmt_number(min),
                    fmt_number(max),
                    if integer { "整数" } else { "数值" }
                ),
            ));
        };
        if value < min || value > max || (integer && value.fract() != 0.0) {
            return Err((
                key,
                format!(
                    "请输入 {} 到 {} 之间的{}。",
                    fmt_number(min),
                    fmt_number(max),
                    if integer { "整数" } else { "数值" }
                ),
            ));
        }
        numbers.insert(key, value);
    }
    if !valid_clock(&draft.start) {
        return Err(("start", "请使用 24 小时制，例如 22:30。".into()));
    }
    if !valid_clock(&draft.end) {
        return Err(("end", "请使用 24 小时制，例如 22:30。".into()));
    }
    for index in 0..4 {
        for (key, value) in [
            (
                ["light0", "light1", "light2", "light3"][index],
                &draft.light[index],
            ),
            (
                ["dark0", "dark1", "dark2", "dark3"][index],
                &draft.dark[index],
            ),
        ] {
            if !value.trim().is_empty() && !valid_hex(value) {
                return Err((key, "请输入 #RRGGBB 或留空。".into()));
            }
        }
    }
    let number = |key: &str| numbers.get(key).copied().unwrap_or_default();
    let optional_metric = |key: &str| {
        draft_text(draft, key)
            .trim()
            .is_empty()
            .then_some(0.0)
            .map_or_else(
                || Some(numbers.get(key).copied().unwrap_or_default() as f32),
                |_| None,
            )
    };
    let color = |value: &String| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_ascii_uppercase())
    };
    let mut light: [Option<String>; 4] = Default::default();
    let mut dark: [Option<String>; 4] = Default::default();
    for index in 0..4 {
        light[index] = color(&draft.light[index]);
        dark[index] = color(&draft.dark[index]);
    }
    let focus = FocusMode::ALL[draft.focus.min(FOCUS_VALUES.len() - 1)];
    let position =
        ToastPosition::parse(POSITION_VALUES[draft.position.min(POSITION_VALUES.len() - 1)])
            .unwrap_or_default();
    let theme = ThemeAppearance::parse(THEME_VALUES[draft.theme.min(THEME_VALUES.len() - 1)])
        .unwrap_or_default();
    let mirror =
        SystemNotificationMode::parse(MIRROR_VALUES[draft.mirror.min(MIRROR_VALUES.len() - 1)])
            .unwrap_or_default();
    Ok(UiEvent::Configure {
        island: draft.display == 1,
        window: draft.display == 2,
        dwell: number("dwell"),
        login: draft.login,
        follow: draft.follow,
        focus,
        position,
        theme,
        sound: draft.sound,
        redact: draft.redact,
        mirror,
        quiet: QuietHours {
            enabled: draft.quiet,
            start: draft.start.trim().to_owned(),
            end: draft.end.trim().to_owned(),
        },
        width: number("width") as f32,
        margin: number("margin") as f32,
        lines: number("lines").round() as usize,
        island_radius: Some(number("island_radius").round() as u32),
        trigger: [
            number("trigger_width").round() as u32,
            number("trigger_height").round() as u32,
            (number("delay") * 1000.0).round() as u32,
        ],
        profile: Some(Box::new(ToastOverrides {
            layout: None,
            radius: optional_metric("radius"),
            font_size: optional_metric("font_size"),
            padding: optional_metric("padding"),
            opacity: optional_metric("opacity"),
            light,
            dark,
        })),
    })
}

struct FormControl {
    hwnd: HWND,
    key: &'static str,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

enum PaintItem {
    Section {
        y: i32,
        text: String,
    },
    Row {
        y: i32,
        height: i32,
        label: String,
        note: String,
    },
}

pub(super) struct Settings {
    window: HWND,
    form: HWND,
    bridge: Bridge,
    data: Value,
    draft: Draft,
    baseline: Option<Draft>,
    page: usize,
    search: String,
    dirty: bool,
    saving: bool,
    saved_flash: bool,
    error_shown: bool,
    test_kind: usize,
    scroll: i32,
    content_height: i32,
    viewport: i32,
    controls: Vec<FormControl>,
    paint_items: Vec<PaintItem>,
    sidebar: HWND,
    search_edit: HWND,
    title: HWND,
    status: HWND,
    save_button: HWND,
    undo_button: HWND,
    empty: HWND,
    loading: bool,
    normal: HFONT,
    bold: HFONT,
    title_font: HFONT,
}

impl Drop for Settings {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.bold as HGDIOBJ);
            DeleteObject(self.title_font as HGDIOBJ);
        }
    }
}

unsafe extern "system" fn form_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Settings;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let this = &mut *ptr;
        match msg {
            WM_PAINT => {
                this.paint_form();
                0
            }
            WM_VSCROLL => {
                this.scroll_command((w & 0xffff) as i32);
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((w >> 16) & 0xffff) as i16 as i32;
                this.scroll_by(-delta * 48 / 120);
                0
            }
            WM_COMMAND => {
                this.form_command(w);
                0
            }
            WM_CTLCOLORSTATIC => GetSysColorBrush(COLOR_BTNFACE) as isize,
            WM_DESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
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
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Settings;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let this = &mut *ptr;
        match msg {
            WM_COMMAND => {
                this.command(w);
                0
            }
            WM_CLOSE => {
                this.request_close();
                0
            }
            WM_TIMER => {
                if w == 2 {
                    this.save_timeout();
                }
                0
            }
            WM_CTLCOLORSTATIC => GetSysColorBrush(COLOR_BTNFACE) as isize,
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
        for (name, proc) in [
            (
                w!("MDNSettingsWindow"),
                window_proc as unsafe extern "system" fn(HWND, u32, usize, isize) -> isize,
            ),
            (
                w!("MDNSettingsForm"),
                form_proc as unsafe extern "system" fn(HWND, u32, usize, isize) -> isize,
            ),
        ] {
            let wc = WNDCLASSW {
                hInstance: GetModuleHandleW(null()),
                lpszClassName: name,
                lpfnWndProc: Some(proc),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as _,
                ..Default::default()
            };
            RegisterClassW(&wc);
        }
    }
}

fn checked(hwnd: HWND) -> bool {
    send(hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED as isize
}

fn set_checked(hwnd: HWND, on: bool) {
    send(
        hwnd,
        BM_SETCHECK,
        if on { BST_CHECKED as usize } else { 0 },
        0,
    );
}

fn combo_index(hwnd: HWND) -> usize {
    let value = send(hwnd, CB_GETCURSEL, 0, 0);
    if value < 0 { 0 } else { value as usize }
}

fn set_combo(hwnd: HWND, index: usize) {
    send(hwnd, CB_SETCURSEL, index, 0);
}

impl Settings {
    pub fn new(bridge: Bridge) -> Box<Self> {
        let mut this = Box::new(Self {
            window: null_mut(),
            form: null_mut(),
            bridge,
            data: Value::Null,
            draft: draft_from_data(&Value::Null),
            baseline: None,
            page: 0,
            search: String::new(),
            dirty: false,
            saving: false,
            saved_flash: false,
            error_shown: false,
            test_kind: 0,
            scroll: 0,
            content_height: 0,
            viewport: 464,
            controls: vec![],
            paint_items: vec![],
            sidebar: null_mut(),
            search_edit: null_mut(),
            title: null_mut(),
            status: null_mut(),
            save_button: null_mut(),
            undo_button: null_mut(),
            empty: null_mut(),
            loading: false,
            normal: unsafe { GetStockObject(DEFAULT_GUI_FONT) as HFONT },
            bold: bold_font(),
            title_font: make_font(-24, 700),
        });
        unsafe {
            let ptr = &mut *this as *mut Self;
            let hwnd = CreateWindowExW(
                0,
                w!("MDNSettingsWindow"),
                w!("通知设置"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                806,
                625,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                ptr as _,
            );
            this.window = hwnd;
            this.search_edit = control(
                hwnd,
                "EDIT",
                200,
                "",
                WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                (14, 14, 168, 26),
            );
            send(
                this.search_edit,
                EM_SETCUEBANNER,
                1,
                wide("搜索设置").as_ptr() as _,
            );
            this.sidebar = control(
                hwnd,
                "LISTBOX",
                201,
                "",
                WS_VISIBLE | WS_TABSTOP | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32 | WS_VSCROLL,
                (14, 48, 168, 472),
            );
            for page in PAGES {
                send(this.sidebar, LB_ADDSTRING, 0, wide(page).as_ptr() as _);
            }
            send(this.sidebar, LB_SETCURSEL, 0, 0);
            this.title = control(hwnd, "STATIC", 210, "", WS_VISIBLE, (198, 16, 580, 32));
            SendMessageW(this.title, WM_SETFONT, this.title_font as _, 1);
            this.form = CreateWindowExW(
                0,
                w!("MDNSettingsForm"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_CLIPCHILDREN,
                198,
                52,
                578,
                466,
                hwnd,
                null_mut(),
                GetModuleHandleW(null()),
                ptr as _,
            );
            this.empty = control_ex(
                this.form,
                "STATIC",
                250,
                "没有匹配的设置，请尝试其他关键词",
                SS_CENTER,
                0,
                (0, 80, 560, 40),
            );
            show(this.empty, false);
            this.undo_button = control(
                hwnd,
                "BUTTON",
                202,
                "撤销修改",
                WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                (198, 534, 110, 32),
            );
            this.status = control(hwnd, "STATIC", 211, "", WS_VISIBLE, (318, 540, 344, 22));
            this.save_button = control(
                hwnd,
                "BUTTON",
                203,
                "保存",
                WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                (684, 534, 92, 32),
            );
            let mut rect = RECT::default();
            GetClientRect(this.form, &mut rect);
            this.viewport = (rect.bottom - rect.top).max(1);
        }
        this
    }

    fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.window) != 0 }
    }

    pub fn hwnd(&self) -> HWND {
        self.window
    }

    pub fn contains(&self, hwnd: HWND) -> bool {
        hwnd == self.window || unsafe { IsChild(self.window, hwnd) != 0 }
    }

    pub fn show(&mut self) {
        if !self.is_visible() {
            self.loading = true;
            self.search.clear();
            set_text(self.search_edit, "");
            self.loading = false;
            self.load_settings();
            unsafe {
                ShowWindow(self.window, SW_SHOW);
                SetForegroundWindow(self.window);
            }
        } else {
            unsafe {
                SetForegroundWindow(self.window);
            }
        }
    }

    pub fn update_data(&mut self, data: Value) {
        self.data = data;
        if self.is_visible() {
            self.load_settings();
        }
    }

    fn load_settings(&mut self) {
        let was_saving = self.saving;
        self.saving = false;
        self.draft = draft_from_data(&self.data);
        self.baseline = Some(self.draft.clone());
        self.error_shown = false;
        self.saved_flash = was_saving;
        self.rebuild();
        self.update_dirty();
    }

    fn status(&self, text: &str) {
        set_text(self.status, text);
    }

    fn update_dirty(&mut self) {
        let dirty = self
            .baseline
            .as_ref()
            .is_some_and(|baseline| baseline != &self.draft);
        self.dirty = dirty;
        enable(self.save_button, dirty && !self.saving);
        enable(self.undo_button, dirty && !self.saving);
        if self.saving || self.error_shown {
            return;
        }
        if dirty {
            self.status("未保存修改");
        } else if self.saved_flash {
            self.status("已保存");
        } else {
            self.status("");
        }
    }

    fn command(&mut self, w: usize) {
        let id = (w & 0xffff) as i32;
        let code = (w >> 16) as u32;
        match id {
            200 if code == EN_CHANGE => {
                if self.loading {
                    return;
                }
                let next = hwnd_text(self.search_edit);
                if next == self.search {
                    return;
                }
                self.search = next;
                if self.search.trim().is_empty() {
                    send(self.sidebar, LB_SETCURSEL, self.page, 0);
                } else {
                    send(self.sidebar, LB_SETCURSEL, usize::MAX, 0);
                }
                self.rebuild();
            }
            201 if code == LBN_SELCHANGE => {
                let index = send(self.sidebar, LB_GETCURSEL, 0, 0);
                if index >= 0 && index as usize != self.page {
                    self.page = index as usize;
                    if !self.search.is_empty() {
                        self.loading = true;
                        self.search.clear();
                        set_text(self.search_edit, "");
                        self.loading = false;
                    }
                    send(self.sidebar, LB_SETCURSEL, self.page, 0);
                    self.rebuild();
                }
            }
            202 if code == BN_CLICKED => self.load_settings(),
            203 if code == BN_CLICKED => self.save(),
            _ => {}
        }
    }

    fn form_command(&mut self, w: usize) {
        if self.loading {
            return;
        }
        let id = (w & 0xffff) as i32;
        let code = (w >> 16) as u32;
        let Some(control) = id
            .checked_sub(1)
            .and_then(|i| self.controls.get(i as usize))
        else {
            return;
        };
        let key = control.key;
        let hwnd = control.hwnd;
        match key {
            "reset_radius" if code == BN_CLICKED => {
                self.draft.island_radius = "32".into();
                self.loading = true;
                self.write_controls();
                self.loading = false;
                self.update_dirty();
            }
            "reset_profile" if code == BN_CLICKED => {
                self.draft.font_size.clear();
                self.draft.radius.clear();
                self.draft.padding.clear();
                self.draft.opacity.clear();
                self.draft.light = Default::default();
                self.draft.dark = Default::default();
                self.loading = true;
                self.write_controls();
                self.loading = false;
                self.update_dirty();
            }
            "send_test" if code == BN_CLICKED => {
                let kind = match combo_index(self.test_control()) {
                    1 => TestCard::Long,
                    2 => TestCard::Progress,
                    3 => TestCard::Approval,
                    4 => TestCard::Choice,
                    _ => TestCard::Plain,
                };
                super::post(&self.bridge, UiEvent::Test { kind });
            }
            "copy_mdn" if code == BN_CLICKED => {
                let path = std::env::current_exe()
                    .map(|p| p.with_file_name("mdn.exe"))
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "mdn.exe".into());
                clipboard(&path);
                self.update_dirty();
                self.status(&format!("已复制：{path}"));
            }
            "test_kind" => {
                self.test_kind = combo_index(hwnd);
            }
            "" => {}
            _ => {
                self.read_controls();
                self.update_dirty();
            }
        }
    }

    fn test_control(&self) -> HWND {
        self.controls
            .iter()
            .find(|control| control.key == "test_kind")
            .map(|control| control.hwnd)
            .unwrap_or(null_mut())
    }

    fn read_controls(&mut self) {
        for control in &self.controls {
            let hwnd = control.hwnd;
            match control.key {
                "login" => self.draft.login = checked(hwnd),
                "follow" => self.draft.follow = checked(hwnd),
                "redact" => self.draft.redact = checked(hwnd),
                "sound" => self.draft.sound = checked(hwnd),
                "quiet" => self.draft.quiet = checked(hwnd),
                "focus" => self.draft.focus = combo_index(hwnd),
                "mirror" => self.draft.mirror = combo_index(hwnd),
                "position" => self.draft.position = combo_index(hwnd),
                "display" => self.draft.display = combo_index(hwnd),
                "theme" => self.draft.theme = combo_index(hwnd),
                "test_kind" => self.test_kind = combo_index(hwnd),
                "dwell" => self.draft.dwell = hwnd_text(hwnd),
                "start" => self.draft.start = hwnd_text(hwnd),
                "end" => self.draft.end = hwnd_text(hwnd),
                "width" => self.draft.width = hwnd_text(hwnd),
                "margin" => self.draft.margin = hwnd_text(hwnd),
                "lines" => self.draft.lines = hwnd_text(hwnd),
                "island_radius" => self.draft.island_radius = hwnd_text(hwnd),
                "trigger_width" => self.draft.trigger_width = hwnd_text(hwnd),
                "trigger_height" => self.draft.trigger_height = hwnd_text(hwnd),
                "delay" => self.draft.delay = hwnd_text(hwnd),
                "font_size" => self.draft.font_size = hwnd_text(hwnd),
                "radius" => self.draft.radius = hwnd_text(hwnd),
                "padding" => self.draft.padding = hwnd_text(hwnd),
                "opacity" => self.draft.opacity = hwnd_text(hwnd),
                key if key.len() == 6 && key.starts_with("light") => {
                    if let Ok(index) = key[5..].parse::<usize>() {
                        self.draft.light[index] = hwnd_text(hwnd);
                    }
                }
                key if key.len() == 5 && key.starts_with("dark") => {
                    if let Ok(index) = key[4..].parse::<usize>() {
                        self.draft.dark[index] = hwnd_text(hwnd);
                    }
                }
                _ => {}
            }
        }
    }

    fn write_controls(&self) {
        for control in &self.controls {
            let hwnd = control.hwnd;
            match control.key {
                "login" => set_checked(hwnd, self.draft.login),
                "follow" => set_checked(hwnd, self.draft.follow),
                "redact" => set_checked(hwnd, self.draft.redact),
                "sound" => set_checked(hwnd, self.draft.sound),
                "quiet" => set_checked(hwnd, self.draft.quiet),
                "focus" => set_combo(hwnd, self.draft.focus),
                "mirror" => set_combo(hwnd, self.draft.mirror),
                "position" => set_combo(hwnd, self.draft.position),
                "display" => set_combo(hwnd, self.draft.display),
                "theme" => set_combo(hwnd, self.draft.theme),
                "test_kind" => set_combo(hwnd, self.test_kind),
                "dwell" => set_text(hwnd, &self.draft.dwell),
                "start" => set_text(hwnd, &self.draft.start),
                "end" => set_text(hwnd, &self.draft.end),
                "width" => set_text(hwnd, &self.draft.width),
                "margin" => set_text(hwnd, &self.draft.margin),
                "lines" => set_text(hwnd, &self.draft.lines),
                "island_radius" => set_text(hwnd, &self.draft.island_radius),
                "trigger_width" => set_text(hwnd, &self.draft.trigger_width),
                "trigger_height" => set_text(hwnd, &self.draft.trigger_height),
                "delay" => set_text(hwnd, &self.draft.delay),
                "font_size" => set_text(hwnd, &self.draft.font_size),
                "radius" => set_text(hwnd, &self.draft.radius),
                "padding" => set_text(hwnd, &self.draft.padding),
                "opacity" => set_text(hwnd, &self.draft.opacity),
                key if key.len() == 6 && key.starts_with("light") => {
                    if let Ok(index) = key[5..].parse::<usize>() {
                        set_text(hwnd, &self.draft.light[index]);
                    }
                }
                key if key.len() == 5 && key.starts_with("dark") => {
                    if let Ok(index) = key[4..].parse::<usize>() {
                        set_text(hwnd, &self.draft.dark[index]);
                    }
                }
                _ => {}
            }
        }
    }

    fn rebuild(&mut self) {
        unsafe {
            for control in self.controls.drain(..) {
                DestroyWindow(control.hwnd);
            }
        }
        self.paint_items.clear();
        let query = self.search.trim().to_lowercase();
        let rows = all_rows();
        let mut matches = 0;
        let mut y = 10;
        let mut last_section = String::new();
        let right = 578 - 16;
        for row in &rows {
            let keywords = row_keywords(row);
            let group = format!("{}{}", PAGES[row.page], row.section);
            let whole = !query.is_empty() && group.to_lowercase().contains(&query);
            let shown = if query.is_empty() {
                row.page == self.page
            } else {
                whole || keywords.to_lowercase().contains(&query)
            };
            if !shown {
                continue;
            }
            matches += 1;
            let section_key = format!("{}:{}", row.page, row.section);
            if section_key != last_section {
                if !last_section.is_empty() {
                    y += 8;
                }
                let heading = if query.is_empty() {
                    row.section.to_owned()
                } else {
                    format!("{} · {}", PAGES[row.page], row.section)
                };
                self.paint_items
                    .push(PaintItem::Section { y, text: heading });
                last_section = section_key;
                y += 34;
            }
            let row_height = if row.note.is_empty() { 44 } else { 60 };
            self.paint_items.push(PaintItem::Row {
                y,
                height: row_height,
                label: row.label.to_owned(),
                note: row.note.to_owned(),
            });
            let gap = 8;
            let total: i32 = row.fields.iter().map(field_width).sum::<i32>()
                + gap * row.fields.len().saturating_sub(1) as i32;
            let mut x = (right - total).max(150);
            for field in &row.fields {
                let width = field_width(field);
                let key = field.key;
                let (height, y_offset) = match field.kind {
                    FieldKind::Check => (20, (row_height - 20) / 2),
                    FieldKind::Edit { .. } => (24, (row_height - 24) / 2),
                    FieldKind::Combo { .. } => (200, (row_height - 24) / 2),
                    FieldKind::Button { .. } => (28, (row_height - 28) / 2),
                    FieldKind::Label { .. } => (18, (row_height - 18) / 2),
                };
                let id = self.controls.len() as i32 + 1;
                let hwnd = {
                    match field.kind {
                        FieldKind::Check => control_ex(
                            self.form,
                            "BUTTON",
                            id,
                            "",
                            WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                            0,
                            (x, y + y_offset, width, height),
                        ),
                        FieldKind::Edit { placeholder, .. } => {
                            let hwnd = control_ex(
                                self.form,
                                "EDIT",
                                id,
                                "",
                                WS_VISIBLE
                                    | WS_TABSTOP
                                    | ES_AUTOHSCROLL as u32
                                    | ES_NOHIDESEL as u32,
                                0,
                                (x, y + y_offset, width, height),
                            );
                            if !placeholder.is_empty() {
                                send(
                                    hwnd,
                                    EM_SETCUEBANNER,
                                    1,
                                    wide(placeholder).as_ptr() as isize,
                                );
                            }
                            hwnd
                        }
                        FieldKind::Combo { items, .. } => {
                            let hwnd = control_ex(
                                self.form,
                                "COMBOBOX",
                                id,
                                "",
                                WS_VISIBLE | WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL,
                                0,
                                (x, y + y_offset, width, height),
                            );
                            for item in items {
                                send(hwnd, CB_ADDSTRING, 0, wide(item).as_ptr() as _);
                            }
                            hwnd
                        }
                        FieldKind::Button { label, .. } => control_ex(
                            self.form,
                            "BUTTON",
                            id,
                            label,
                            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                            0,
                            (x, y + y_offset, width, height),
                        ),
                        FieldKind::Label { text } => control_ex(
                            self.form,
                            "STATIC",
                            id,
                            text,
                            WS_VISIBLE,
                            0,
                            (x, y + y_offset, width, height),
                        ),
                    }
                };
                self.controls.push(FormControl {
                    hwnd,
                    key,
                    x,
                    y: y + y_offset,
                    width,
                    height,
                });
                x += width + gap;
            }
            y += row_height;
        }
        y += 12;
        self.content_height = y.max(self.viewport);
        self.scroll = 0;
        show(self.empty, matches == 0);
        self.set_scrollbar();
        self.layout_controls();
        self.loading = true;
        self.write_controls();
        self.loading = false;
        let title = if query.is_empty() {
            PAGES[self.page].to_owned()
        } else {
            format!("搜索结果（{matches}）")
        };
        set_text(self.title, &title);
        if query.is_empty() {
            send(self.sidebar, LB_SETCURSEL, self.page, 0);
        } else {
            send(self.sidebar, LB_SETCURSEL, usize::MAX, 0);
        }
        self.update_dirty();
    }

    fn layout_controls(&self) {
        for control in &self.controls {
            unsafe {
                SetWindowPos(
                    control.hwnd,
                    null_mut(),
                    control.x,
                    control.y - self.scroll,
                    control.width,
                    control.height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        unsafe {
            InvalidateRect(self.form, null(), 0);
        }
    }

    fn set_scrollbar(&self) {
        let max_pos = (self.content_height - self.viewport).max(0);
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: self.content_height.max(1) - 1,
            nPage: self.viewport.max(1) as u32,
            nPos: self.scroll,
            nTrackPos: 0,
        };
        unsafe {
            SetScrollInfo(self.form, SB_VERT, &info, 1);
        }
        let _ = max_pos;
    }

    fn scroll_by(&mut self, delta: i32) {
        let max_scroll = (self.content_height - self.viewport).max(0);
        let next = (self.scroll + delta).clamp(0, max_scroll);
        if next != self.scroll {
            self.scroll = next;
            self.set_scrollbar();
            self.layout_controls();
        }
    }

    fn scroll_command(&mut self, code: i32) {
        let max_scroll = (self.content_height - self.viewport).max(0);
        let next = match code {
            SB_LINEUP => self.scroll - 24,
            SB_LINEDOWN => self.scroll + 24,
            SB_PAGEUP => self.scroll - self.viewport,
            SB_PAGEDOWN => self.scroll + self.viewport,
            SB_TOP => 0,
            SB_BOTTOM => max_scroll,
            SB_THUMBTRACK | SB_THUMBPOSITION => {
                let mut info = SCROLLINFO {
                    cbSize: size_of::<SCROLLINFO>() as u32,
                    fMask: SIF_TRACKPOS,
                    nMin: 0,
                    nMax: 0,
                    nPage: 0,
                    nPos: 0,
                    nTrackPos: 0,
                };
                unsafe {
                    GetScrollInfo(self.form, SB_VERT, &mut info);
                }
                info.nTrackPos
            }
            _ => self.scroll,
        };
        let next = next.clamp(0, max_scroll);
        if next != self.scroll {
            self.scroll = next;
            self.set_scrollbar();
            self.layout_controls();
        }
    }

    fn ensure_visible(&mut self, control_index: usize) {
        let Some(control) = self.controls.get(control_index) else {
            return;
        };
        let top = control.y;
        let bottom = control.y + control.height.min(40);
        let mut scroll = self.scroll;
        if top < scroll {
            scroll = top;
        } else if bottom > scroll + self.viewport {
            scroll = bottom - self.viewport;
        }
        let max_scroll = (self.content_height - self.viewport).max(0);
        scroll = scroll.clamp(0, max_scroll);
        if scroll != self.scroll {
            self.scroll = scroll;
            self.set_scrollbar();
            self.layout_controls();
        }
    }

    fn paint_form(&mut self) {
        unsafe {
            let mut paint: PAINTSTRUCT = std::mem::zeroed();
            let mut rect = RECT::default();
            GetClientRect(self.form, &mut rect);
            let hdc = BeginPaint(self.form, &mut paint);
            fill(hdc, &rect, sys_color(COLOR_BTNFACE));
            let width = rect.right - rect.left;
            let text_color = sys_color(COLOR_WINDOWTEXT);
            let muted = sys_color(COLOR_GRAYTEXT);
            for item in &self.paint_items {
                match item {
                    PaintItem::Section { y, text } => {
                        let top = y - self.scroll;
                        if top > rect.bottom || top + 24 < 0 {
                            continue;
                        }
                        let mut area = RECT {
                            left: 16,
                            top,
                            right: width - 16,
                            bottom: top + 24,
                        };
                        draw_text(
                            hdc,
                            text,
                            &mut area,
                            self.bold,
                            text_color,
                            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
                        );
                    }
                    PaintItem::Row {
                        y,
                        height,
                        label,
                        note,
                    } => {
                        let top = y - self.scroll;
                        if top > rect.bottom || top + height < 0 {
                            continue;
                        }
                        if note.is_empty() {
                            let mut area = RECT {
                                left: 16,
                                top: top + 13,
                                right: (width / 2) + 80,
                                bottom: top + 33,
                            };
                            draw_text(
                                hdc,
                                label,
                                &mut area,
                                self.normal,
                                text_color,
                                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                        } else {
                            let mut area = RECT {
                                left: 16,
                                top: top + 29,
                                right: (width / 2) + 80,
                                bottom: top + 49,
                            };
                            draw_text(
                                hdc,
                                label,
                                &mut area,
                                self.normal,
                                text_color,
                                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                            let mut sub = RECT {
                                left: 16,
                                top: top + 9,
                                right: width - 16,
                                bottom: top + 27,
                            };
                            draw_text(
                                hdc,
                                note,
                                &mut sub,
                                self.normal,
                                muted,
                                DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );
                        }
                        let separator = RECT {
                            left: 16,
                            top: top + height - 1,
                            right: width - 16,
                            bottom: top + height,
                        };
                        fill(hdc, &separator, rgb(0xD8, 0xD8, 0xD8));
                    }
                }
            }
            EndPaint(self.form, &paint);
        }
    }

    fn invalid(&mut self, key: &'static str, hint: &str) {
        self.error_shown = true;
        let rows = all_rows();
        let page = rows
            .iter()
            .find(|row| row.fields.iter().any(|field| field.key == key))
            .map(|row| row.page)
            .unwrap_or(self.page);
        let label = rows
            .iter()
            .find_map(|row| {
                row.fields
                    .iter()
                    .any(|field| field.key == key)
                    .then_some(row.label)
            })
            .unwrap_or("设置");
        self.page = page;
        if !self.search.is_empty() {
            self.loading = true;
            self.search.clear();
            set_text(self.search_edit, "");
            self.loading = false;
        }
        self.rebuild();
        if let Some(index) = self.controls.iter().position(|control| control.key == key) {
            self.ensure_visible(index);
            let hwnd = self.controls[index].hwnd;
            unsafe {
                SetFocus(hwnd);
            }
        }
        self.update_dirty();
        self.status(&format!("请检查{label}：{hint}"));
    }

    fn save(&mut self) {
        if self.saving {
            return;
        }
        let event = match build_configure(&self.draft) {
            Ok(event) => event,
            Err((key, hint)) => {
                self.invalid(key, &hint);
                return;
            }
        };
        self.error_shown = false;
        self.saving = true;
        self.saved_flash = false;
        self.update_dirty();
        self.status("保存中…");
        super::post(&self.bridge, event);
        unsafe {
            SetTimer(self.window, 2, 1500, None);
        }
    }

    fn save_timeout(&mut self) {
        unsafe {
            KillTimer(self.window, 2);
        }
        if !self.saving {
            return;
        }
        self.saving = false;
        self.saved_flash = true;
        self.baseline = Some(self.draft.clone());
        self.error_shown = false;
        self.update_dirty();
    }

    pub fn save_error(&mut self, text: &str) {
        self.saving = false;
        self.saved_flash = false;
        self.error_shown = true;
        self.update_dirty();
        self.status("保存失败 · 请重试");
        let prompt = format!("设置保存失败：{text}\n\n重试？");
        let answer = unsafe {
            MessageBoxW(
                self.window,
                wide(&prompt).as_ptr(),
                w!("设置保存失败"),
                MB_YESNO | MB_ICONWARNING,
            )
        };
        if answer == IDYES {
            self.saving = true;
            self.error_shown = false;
            self.saved_flash = false;
            self.update_dirty();
            self.status("保存中…");
            unsafe {
                SetTimer(self.window, 2, 1500, None);
            }
            super::post(&self.bridge, UiEvent::RetrySave);
        }
    }

    fn request_close(&mut self) {
        if !self.dirty
            || unsafe {
                MessageBoxW(
                    self.window,
                    w!("关闭设置？\n\n未保存的修改会丢失。"),
                    w!("关闭设置"),
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
                )
            } == IDYES
        {
            self.dirty = false;
            unsafe {
                ShowWindow(self.window, SW_HIDE);
            }
        }
    }

    pub fn key(&mut self, key: u32, ctrl: bool) -> bool {
        if ctrl && key == 0x46 {
            unsafe {
                SetFocus(self.search_edit);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Draft {
        draft_from_data(&json!({
            "login": true, "follow": false, "redact": true,
            "focus": "focus", "mirror": "whenHidden", "sound": true, "dwell": 5.0,
            "quiet": {"enabled": true, "start": "22:00", "end": "08:00"},
            "position": "bottomLeft", "theme": "dark",
            "toast": {
                "backend": "window", "width": 382.0, "margin": 8.0, "bodyMaxLines": 2,
                "islandRadius": 32, "islandTriggerWidth": 240, "islandTriggerHeight": 28,
                "islandTriggerDelayMs": 250,
                "profiles": [{"fontSize": 14.0, "radius": 18.0, "padding": 16.0, "opacity": 100.0,
                    "light": ["#FFFFFF", null, null, null], "dark": [null, null, null, null]}]
            }
        }))
    }

    #[test]
    fn numbers_and_clock_and_colors_validate() {
        assert_eq!(parse_number("0.25"), Some(0.25));
        assert_eq!(parse_number("382"), Some(382.0));
        assert_eq!(parse_number("-1"), None);
        assert_eq!(parse_number("1."), None);
        assert_eq!(parse_number("1.2.3"), None);
        assert!(valid_clock("22:00"));
        assert!(valid_clock("8:05"));
        assert!(!valid_clock("24:00"));
        assert!(!valid_clock("8:5"));
        assert!(valid_hex("#a1B2c3"));
        assert!(!valid_hex("#12345"));
        assert!(!valid_hex("red"));
    }

    #[test]
    fn draft_round_trips_into_configure_event() {
        let draft = sample();
        assert_eq!(draft.display, 2);
        assert_eq!(draft.focus, 2);
        assert_eq!(draft.mirror, 1);
        assert_eq!(draft.position, 5);
        assert_eq!(draft.theme, 2);
        assert_eq!(draft.delay, "0.25");
        let event = build_configure(&draft).expect("valid draft");
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["type"], "configure");
        assert_eq!(value["window"], true);
        assert_eq!(value["island"], false);
        assert_eq!(value["focus"], "focus");
        assert_eq!(value["mirror"], "whenHidden");
        assert_eq!(value["position"], "bottomLeft");
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["quiet"]["start"], "22:00");
        assert_eq!(value["trigger"], json!([240, 28, 250]));
        assert_eq!(value["profile"]["fontSize"], 14.0);
        assert_eq!(value["profile"]["light"][0], "#FFFFFF");
        assert_eq!(value["profile"]["light"][1], Value::Null);
    }

    #[test]
    fn invalid_fields_report_their_key() {
        let mut draft = sample();
        draft.dwell = "0".into();
        assert_eq!(build_configure(&draft).unwrap_err().0, "dwell");
        draft = sample();
        draft.start = "24:00".into();
        assert_eq!(build_configure(&draft).unwrap_err().0, "start");
        draft = sample();
        draft.light[2] = "bad".into();
        assert_eq!(build_configure(&draft).unwrap_err().0, "light2");
        draft = sample();
        draft.font_size.clear();
        assert!(build_configure(&draft).is_ok());
    }
}
