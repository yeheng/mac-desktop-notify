//! 菜单栏托盘：状态化的图标 + 快捷菜单。
//!
//! 用 `tray-icon`：macOS / Windows / Linux 同一套菜单。Linux 走 `ksni`，
//! 不带 GTK。菜单回调只往通道里丢命令，窗口操作仍在 GPUI 前台任务里做。
//!
//! 菜单内容跟着通知中心的状态走（未读数、静默、按组租约），所以它不是一张
//! 静态表：`menu_rows` 是纯函数，actor 每次状态变化把 [`TrayState`] 推过来，
//! 托盘按需重建菜单、换图标与提示。

use crate::history_view::HistoryFilter;
use std::cell::RefCell;

use futures::channel::mpsc::UnboundedSender;

/// 托盘菜单能发出的命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    History,
    Filter(HistoryFilter),
    ToggleFocus,
    Settings,
    Quit,
    /// 全部标为已读。
    MarkAllRead,
    /// 全局静默：没静默就静默一小时，已经静默就解除。
    ToggleSilence,
    /// 某一组：没静默就静默一小时，已经静默就解除。
    SilenceGroup(String),
    /// 发一条测试通知。
    TestCard,
}

pub const HISTORY_ID: &str = "history";
pub const SETTINGS_ID: &str = "settings";
pub const QUIT_ID: &str = "quit";
pub const MARK_ALL_READ_ID: &str = "mark-all-read";
pub const TOGGLE_SILENCE_ID: &str = "toggle-silence";
pub const TEST_CARD_ID: &str = "test-card";
pub const SILENCE_GROUP_PREFIX: &str = "silence-group:";

/// 菜单里最多列几个分组。再多就成了一长条，菜单栏上没人翻。
pub const MAX_TRAY_GROUPS: usize = 5;

/// 托盘要显示的状态。actor 推过来，托盘不自己去读。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    pub unread: usize,
    pub pending: usize,
    pub running: usize,
    pub issues: usize,
    pub failed: usize,
    pub mode: crate::config::FocusMode,
    pub silenced: bool,
    pub manually_silenced: bool,
    pub scheduled_until: Option<String>,
    /// 已静默的组排前面（得能解除），再是最近用过的组。
    pub groups: Vec<TrayGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayGroup {
    pub name: String,
    pub silenced: bool,
}

/// 菜单的一行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayRow {
    Item {
        id: String,
        label: String,
        enabled: bool,
    },
    Separator,
}

fn item(id: &str, label: impl Into<String>, enabled: bool) -> TrayRow {
    TrayRow::Item {
        id: id.to_owned(),
        label: label.into(),
        enabled,
    }
}

/// 状态 → 菜单行。纯函数：改文案、改顺序都在这里，测试也只测这里。
pub fn menu_rows(state: &TrayState) -> Vec<TrayRow> {
    let mut rows = vec![
        item(
            HISTORY_ID,
            if state.unread == 0 {
                "通知中心".to_owned()
            } else {
                format!("通知中心 · {} 条未读", state.unread)
            },
            true,
        ),
        TrayRow::Separator,
        item(
            MARK_ALL_READ_ID,
            format!("全部标为已读（{}）", state.unread),
            state.unread > 0,
        ),
        item(
            TOGGLE_SILENCE_ID,
            if state.manually_silenced {
                "解除手动静默"
            } else {
                "静音 1 小时"
            },
            true,
        ),
    ];
    let shortcuts = [
        ("pending", "待处理", state.pending),
        ("running", "进行中", state.running),
        ("issues", "任务异常", state.issues),
        ("failed", "未送达", state.failed),
    ];
    rows.splice(
        1..1,
        shortcuts
            .into_iter()
            .filter(|(_, _, count)| *count > 0)
            .map(|(id, label, count)| item(id, format!("{label} · {count}"), true)),
    );
    rows.push(item(
        "focus",
        match state.mode {
            crate::config::FocusMode::Daily => "开启专注模式".to_owned(),
            mode => format!("{}模式 · 返回日常", mode.label()),
        },
        true,
    ));
    if let Some(until) = &state.scheduled_until {
        rows.push(item(
            "quiet-hours-status",
            format!("定时静默至 {until}"),
            false,
        ));
    }
    for group in &state.groups {
        let label = if group.silenced {
            format!("解除「{}」的静音", group.name)
        } else {
            format!("静音「{}」1 小时", group.name)
        };
        rows.push(item(
            &format!("{SILENCE_GROUP_PREFIX}{}", group.name),
            label,
            true,
        ));
    }
    rows.push(TrayRow::Separator);
    rows.push(item(TEST_CARD_ID, "发一条测试通知", true));
    rows.push(item(SETTINGS_ID, "设置", true));
    rows.push(item(QUIT_ID, "退出", true));
    rows
}

/// 菜单 id → 命令。分组的 id 带组名，前缀之后原样取回。
pub fn command_for_menu_id(id: &str) -> Option<TrayCommand> {
    Some(match id {
        HISTORY_ID => TrayCommand::History,
        "focus" => TrayCommand::ToggleFocus,
        "pending" => TrayCommand::Filter(HistoryFilter::Pending),
        "running" => TrayCommand::Filter(HistoryFilter::Running),
        "issues" => TrayCommand::Filter(HistoryFilter::Issues),
        "failed" => TrayCommand::Filter(HistoryFilter::Failed),
        SETTINGS_ID => TrayCommand::Settings,
        QUIT_ID => TrayCommand::Quit,
        MARK_ALL_READ_ID => TrayCommand::MarkAllRead,
        TOGGLE_SILENCE_ID => TrayCommand::ToggleSilence,
        TEST_CARD_ID => TrayCommand::TestCard,
        other => TrayCommand::SilenceGroup(other.strip_prefix(SILENCE_GROUP_PREFIX)?.to_owned()),
    })
}

/// 提示文字：未读数与静默都写在上面。
pub fn tooltip(state: &TrayState) -> String {
    let mut parts = vec!["通知中心".to_owned()];
    for (name, count) in [
        ("待处理", state.pending),
        ("进行中", state.running),
        ("任务异常", state.issues),
        ("未送达", state.failed),
    ] {
        if count > 0 {
            parts.push(format!("{name} {count}"));
        }
    }
    if state.unread > 0 {
        parts.push(format!("{} 条未读", state.unread));
    }
    if state.silenced {
        parts.push("已静默".to_owned());
    }
    parts.join(" · ")
}

pub struct StatusTray {
    icon: tray_icon::TrayIcon,
    /// 上次画上去的状态。状态没变就什么都不做——actor 通知得很勤。
    applied: RefCell<Option<TrayState>>,
}

impl StatusTray {
    /// 必须在 GPUI 已经跑起来的主线程上调用。失败时历史面板没有入口。
    pub fn install(events: UnboundedSender<TrayCommand>) -> Option<Self> {
        match build(events) {
            Ok(tray) => Some(tray),
            Err(err) => {
                eprintln!("[tray] 菜单栏图标没装上：{err}");
                None
            }
        }
    }

    /// 把状态画上去：菜单、图标、提示。状态没变就早退。
    ///
    /// 菜单是整张重建的——分组行是动态的，保留旧 `MenuItem` 句柄的账不划算。
    /// 代价是菜单正开着时状态变了会换掉它；那种时候很罕见。
    pub fn apply(&self, state: &TrayState) {
        let mut applied = self.applied.borrow_mut();
        if applied.as_ref() == Some(state) {
            return;
        }
        if let Ok(menu) = build_menu(&menu_rows(state)) {
            self.icon.set_menu(Some(Box::new(menu)));
        }
        let _ = self.icon.set_tooltip(Some(tooltip(state)));
        if let Ok(icon) = status_icon(state) {
            let _ = self.icon.set_icon(Some(icon));
        }
        *applied = Some(state.clone());
    }
}

fn build(events: UnboundedSender<TrayCommand>) -> Result<StatusTray, String> {
    use tray_icon::TrayIconBuilder;
    use tray_icon::menu::MenuEvent;

    let state = TrayState::default();
    let menu = build_menu(&menu_rows(&state))?;
    let icon = bell_icon(false, false).map_err(|err| err.to_string())?;
    let icon = TrayIconBuilder::new()
        .with_id("gpui-nc")
        .with_tooltip(tooltip(&state))
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .build()
        .map_err(|err| err.to_string())?;

    // 有 handler 时事件不进 receiver。GPUI 不是 winit，用通道把点击送进前台任务。
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
        let Some(command) = command_for_menu_id(event.id.as_ref()) else {
            return;
        };
        let _ = events.unbounded_send(command);
    })));

    Ok(StatusTray {
        icon,
        applied: RefCell::new(Some(state)),
    })
}

fn build_menu(rows: &[TrayRow]) -> Result<tray_icon::menu::Menu, String> {
    use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};

    let mut items: Vec<Box<dyn tray_icon::menu::IsMenuItem>> = Vec::new();
    for row in rows {
        match row {
            TrayRow::Separator => items.push(Box::new(PredefinedMenuItem::separator())),
            TrayRow::Item { id, label, enabled } => {
                items.push(Box::new(MenuItem::with_id(id, label, *enabled, None)));
            }
        }
    }
    let refs: Vec<&dyn tray_icon::menu::IsMenuItem> =
        items.iter().map(|item| item.as_ref()).collect();
    Menu::with_items(&refs).map_err(|err| err.to_string())
}

/// 32×32 的铃铛，按 2x 画，菜单栏上大约 16pt。颜色在三端都看得见。
/// `unread` 在铃铛右上角点一个红点，`muted` 画一道斜杠。
fn status_icon(state: &TrayState) -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    let dot = if state.failed + state.issues > 0 {
        Some((229, 72, 77))
    } else if state.pending > 0 {
        Some((245, 155, 30))
    } else if state.running > 0 {
        Some((37, 99, 235))
    } else if state.unread > 0 {
        Some((123, 129, 139))
    } else {
        None
    };
    draw_icon(dot, state.silenced)
}

fn bell_icon(unread: bool, muted: bool) -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    draw_icon(unread.then_some((229, 72, 77)), muted)
}

fn draw_icon(
    dot: Option<(u8, u8, u8)>,
    muted: bool,
) -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let Some((r, g, b)) = bell_color(x, y, dot, muted) else {
                continue;
            };
            let i = ((y * SIZE + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    tray_icon::Icon::from_rgba_with_scale(rgba, SIZE, SIZE, 2.0)
}

/// 一个像素的颜色；`None` = 透明。红点压过斜杠，斜杠压过铃铛。
fn bell_color(x: u32, y: u32, dot: Option<(u8, u8, u8)>, muted: bool) -> Option<(u8, u8, u8)> {
    const BELL: (u8, u8, u8) = (0x25, 0x63, 0xeb);

    const SLASH: (u8, u8, u8) = (0x6b, 0x72, 0x80);

    if dot.is_some() && unread_dot(x, y) {
        return dot;
    }
    if muted && slash_pixel(x, y) {
        return Some(SLASH);
    }
    bell_pixel(x, y).then_some(BELL)
}

fn bell_pixel(x: u32, y: u32) -> bool {
    const BELL: [&str; 16] = [
        "................",
        "......##........",
        ".....####.......",
        "....######......",
        "...########.....",
        "...########.....",
        "..##########....",
        "..##########....",
        ".############...",
        ".############...",
        "################",
        "######..######..",
        "................",
        "......##........",
        ".....####.......",
        "................",
    ];
    let Some(row) = BELL.get((y / 2) as usize) else {
        return false;
    };
    row.as_bytes().get((x / 2) as usize) == Some(&b'#')
}

/// 右上角的红点：圆心 (25, 7)，半径 4。
fn unread_dot(x: u32, y: u32) -> bool {
    let (dx, dy) = (x as i32 - 25, y as i32 - 7);
    dx * dx + dy * dy <= 16
}

/// 从左上到右下的一道斜杠。
fn slash_pixel(x: u32, y: u32) -> bool {
    let (x, y) = (x as i32, y as i32);
    (x - y).abs() <= 2 && (3..=28).contains(&x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(unread: usize, silenced: bool, groups: &[(&str, bool)]) -> TrayState {
        TrayState {
            unread,
            silenced,
            manually_silenced: silenced,
            scheduled_until: None,
            groups: groups
                .iter()
                .map(|(name, silenced)| TrayGroup {
                    name: (*name).to_owned(),
                    silenced: *silenced,
                })
                .collect(),
            ..Default::default()
        }
    }

    fn labels(rows: &[TrayRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                TrayRow::Item { label, .. } => Some(label.as_str()),
                TrayRow::Separator => None,
            })
            .collect()
    }

    #[test]
    fn history_is_opened_only_by_its_menu_item() {
        assert_eq!(command_for_menu_id(HISTORY_ID), Some(TrayCommand::History));
        assert_eq!(
            command_for_menu_id(SETTINGS_ID),
            Some(TrayCommand::Settings)
        );
        assert_eq!(command_for_menu_id(QUIT_ID), Some(TrayCommand::Quit));
        assert_eq!(command_for_menu_id("other"), None);
    }

    #[test]
    fn the_menu_follows_the_state() {
        let idle = menu_rows(&state(0, false, &[]));
        assert!(labels(&idle).contains(&"静音 1 小时"));
        let read_all = idle
            .iter()
            .find(|row| matches!(row, TrayRow::Item { id, .. } if id == MARK_ALL_READ_ID))
            .unwrap();
        assert!(
            matches!(read_all, TrayRow::Item { enabled: false, .. }),
            "没有未读时「全部标为已读」点不动"
        );

        let busy = menu_rows(&state(3, true, &[("ci", true), ("deploy", false)]));
        assert!(labels(&busy).contains(&"全部标为已读（3）"));
        assert!(labels(&busy).contains(&"解除手动静默"));
        assert!(labels(&busy).contains(&"解除「ci」的静音"));
        assert!(labels(&busy).contains(&"静音「deploy」1 小时"));
    }

    #[test]
    fn group_ids_carry_the_name_back() {
        let rows = menu_rows(&state(0, false, &[("ci", false)]));
        let id = rows
            .iter()
            .find_map(|row| match row {
                TrayRow::Item { id, label, .. } if label.contains("ci") => Some(id.clone()),
                _ => None,
            })
            .expect("分组行");
        assert_eq!(
            command_for_menu_id(&id),
            Some(TrayCommand::SilenceGroup("ci".into()))
        );
        // 组名里带冒号也不会被截断——前缀之后原样取回。
        assert_eq!(
            command_for_menu_id(&format!("{SILENCE_GROUP_PREFIX}a:b")),
            Some(TrayCommand::SilenceGroup("a:b".into()))
        );
    }

    #[test]
    fn the_tooltip_says_what_matters() {
        assert_eq!(tooltip(&state(0, false, &[])), "通知中心");
        assert_eq!(tooltip(&state(2, false, &[])), "通知中心 · 2 条未读");
        assert_eq!(tooltip(&state(0, true, &[])), "通知中心 · 已静默");
        assert_eq!(
            tooltip(&state(2, true, &[])),
            "通知中心 · 2 条未读 · 已静默"
        );
    }

    #[test]
    fn bell_icon_builds_in_every_combination() {
        for unread in [false, true] {
            for muted in [false, true] {
                assert!(bell_icon(unread, muted).is_ok());
            }
        }
        // 红点与斜杠真的画上去了，铃铛本体还在。
        assert!(unread_dot(25, 7) && !unread_dot(2, 2));
        assert!(slash_pixel(10, 10) && !slash_pixel(28, 4));
        assert!(bell_pixel(8, 8));
        assert_eq!(
            bell_color(25, 7, Some((229, 72, 77)), false),
            Some((0xe5, 0x48, 0x4d))
        );
        assert!(bell_color(2, 2, None, false).is_none(), "空白处仍透明");
    }
}
