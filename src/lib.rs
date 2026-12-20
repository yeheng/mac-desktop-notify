//! macOS 桌面通知中心：屏上 toast 卡片栈 + 历史浏览 + HTTP / WebSocket /
//! Unix socket 三通道 API + 进程内 QuickJS 脚本。
//!
//! 库的形状是给两个可执行文件共用的：
//! - `gpui-nc`（`src/main.rs` → [`app::run`]）：菜单栏应用本体；
//! - `mdn`（`src/bin/mdn.rs`）：伴侣命令行，和应用共用同一套路径与协议常量。

pub mod ack_store;
pub mod api;
pub mod app;
mod appkit_toast;
pub mod atomic_file;
pub mod card;
pub mod center;
pub mod config;
pub mod dwell;
pub mod history;
pub mod history_store;
pub mod history_view;
pub mod hotkey;
pub mod hub;
pub mod ingress;
pub mod kv;
pub mod model;
pub mod platform;
pub mod schedule;
pub mod script;
pub mod settings_view;
pub mod timefmt;
pub mod toast;
mod trace;
pub mod tray;
pub mod url_ingress;
pub mod validator;
pub mod workshop;
pub mod workshop_view;
