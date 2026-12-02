//! 菜单栏托盘。历史列表面板不在启动时打开，只由「历史记录」这一项打开。
//!
//! 用 `tray-icon`：macOS / Windows / Linux 同一套菜单。Linux 走 `ksni`，
//! 不带 GTK。菜单回调只往通道里丢命令，窗口操作仍在 GPUI 前台任务里做。

use futures::channel::mpsc::UnboundedSender;

/// 托盘菜单能发出的命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    History,
    Settings,
    Quit,
}

pub const HISTORY_ID: &str = "history";
pub const SETTINGS_ID: &str = "settings";
pub const QUIT_ID: &str = "quit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEntry {
    Item(&'static str, &'static str, TrayCommand),
    Separator,
}

pub const TRAY_MENU: &[TrayEntry] = &[
    TrayEntry::Item("历史记录", HISTORY_ID, TrayCommand::History),
    TrayEntry::Item("设置", SETTINGS_ID, TrayCommand::Settings),
    TrayEntry::Separator,
    TrayEntry::Item("退出", QUIT_ID, TrayCommand::Quit),
];

pub fn command_for_menu_id(id: &str) -> Option<TrayCommand> {
    TRAY_MENU.iter().find_map(|entry| match entry {
        TrayEntry::Item(_, item_id, command) if *item_id == id => Some(*command),
        _ => None,
    })
}

pub struct StatusTray {
    _icon: tray_icon::TrayIcon,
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
}

fn build(events: UnboundedSender<TrayCommand>) -> Result<StatusTray, String> {
    use tray_icon::TrayIconBuilder;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};

    let mut items: Vec<Box<dyn tray_icon::menu::IsMenuItem>> = Vec::new();
    for entry in TRAY_MENU {
        match *entry {
            TrayEntry::Separator => items.push(Box::new(PredefinedMenuItem::separator())),
            TrayEntry::Item(label, id, _) => {
                items.push(Box::new(MenuItem::with_id(id, label, true, None)));
            }
        }
    }
    let refs: Vec<&dyn tray_icon::menu::IsMenuItem> =
        items.iter().map(|item| item.as_ref()).collect();
    let menu = Menu::with_items(&refs).map_err(|err| err.to_string())?;
    let icon = bell_icon().map_err(|err| err.to_string())?;
    let icon = TrayIconBuilder::new()
        .with_id("gpui-nc")
        .with_tooltip("通知中心")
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

    Ok(StatusTray { _icon: icon })
}

/// 32×32 的铃铛，按 2x 画，菜单栏上大约 16pt。颜色在三端都看得见。
fn bell_icon() -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            if bell_pixel(x, y) {
                let i = ((y * SIZE + x) * 4) as usize;
                rgba[i] = 0x25;
                rgba[i + 1] = 0x63;
                rgba[i + 2] = 0xeb;
                rgba[i + 3] = 255;
            }
        }
    }
    tray_icon::Icon::from_rgba_with_scale(rgba, SIZE, SIZE, 2.0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_opened_only_by_its_menu_item() {
        assert_eq!(command_for_menu_id(HISTORY_ID), Some(TrayCommand::History));
        assert_eq!(
            command_for_menu_id(SETTINGS_ID),
            Some(TrayCommand::Settings)
        );
        assert_eq!(command_for_menu_id(QUIT_ID), Some(TrayCommand::Quit));
        assert_eq!(command_for_menu_id("other"), None);
        assert!(TRAY_MENU.iter().any(|entry| matches!(
            entry,
            TrayEntry::Item("历史记录", HISTORY_ID, TrayCommand::History)
        )));
        assert!(TRAY_MENU.iter().any(|entry| matches!(
            entry,
            TrayEntry::Item("设置", SETTINGS_ID, TrayCommand::Settings)
        )));
    }

    #[test]
    fn bell_icon_builds() {
        assert!(bell_icon().is_ok());
    }
}
