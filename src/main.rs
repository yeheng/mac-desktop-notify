#![cfg_attr(windows, windows_subsystem = "windows")]
//! 通知中心的可执行入口。装配都在库里（`gpui_nc::app`），这里只负责调起来。

fn main() {
    gpui_nc::app::run();
}
