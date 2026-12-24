//! macOS 与 Windows 桌面通知中心，共用 HTTP 和 WebSocket，macOS 另支持 Unix socket。
//!
//! 库的形状是给两个可执行文件共用的：
//! - `gpui-nc`（`src/main.rs` → [`app::run`]）：菜单栏应用本体；
//! - `mdn`（`src/bin/mdn.rs`）：伴侣命令行，和应用共用同一套路径与协议常量。

pub mod ack_store;
pub mod api;
pub mod app;
pub mod atomic_file;
pub mod card;
pub mod center;
pub mod config;
pub mod dwell;
pub mod history;
pub mod history_store;
pub mod hotkey;
pub mod hub;
pub mod ingress;
pub mod model;
pub mod native;
#[cfg(test)]
mod platform;
pub mod timefmt;
mod trace;
pub mod url_ingress;
pub mod validator;
#[cfg(windows)]
#[path = "../native/windows/mod.rs"]
mod win;
