//! 配置：一个结构体、一个文件。启动优先级 **默认值 → `NC_*` 环境变量 →
//! `settings.json`**（文件是设置存储，覆盖环境）。`NC_SILENCED` 只播种运行时
//! 静默，永不持久化。
//!
//! 落盘目录 `~/Library/Application Support/GpuiNc/`——与 Tauri 版的
//! `NcReplica/`、Swift 版的 `MacDesktopNotify/` 都不同，三版互不覆盖对方的
//! 历史与设置；只有 Unix socket 路径是共享契约（`MacDesktopNotify/api.sock`）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::validator::norm_timeout;

/// 卡片锚点（Swift toastPosition）。wire 名与 Tauri 版一致。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToastPosition {
    #[default]
    TopRight,
    TopCenter,
    TopLeft,
    BottomRight,
    BottomLeft,
    BottomCenter,
}

impl ToastPosition {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "topright" => Self::TopRight,
            "topcenter" => Self::TopCenter,
            "topleft" => Self::TopLeft,
            "bottomright" => Self::BottomRight,
            "bottomleft" => Self::BottomLeft,
            "bottomcenter" => Self::BottomCenter,
            _ => return None,
        })
    }

    /// 屏幕上的归一化位置：右上 = (1, 0)。
    pub fn normalized(self) -> (f32, f32) {
        match self {
            ToastPosition::TopRight => (1.0, 0.0),
            ToastPosition::TopCenter => (0.5, 0.0),
            ToastPosition::TopLeft => (0.0, 0.0),
            ToastPosition::BottomRight => (1.0, 1.0),
            ToastPosition::BottomLeft => (0.0, 1.0),
            ToastPosition::BottomCenter => (0.5, 1.0),
        }
    }

    pub fn is_bottom(self) -> bool {
        matches!(
            self,
            ToastPosition::BottomRight | ToastPosition::BottomLeft | ToastPosition::BottomCenter
        )
    }
}

/// 系统通知中心镜像档位（Swift systemNotificationMode）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemNotificationMode {
    /// 从不镜像。
    #[default]
    Off,
    /// 卡片没上屏（静默）时才补发一条系统通知。
    WhenHidden,
    /// 每条都同时发系统通知。
    Always,
}

impl SystemNotificationMode {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Self::Off,
            "whenhidden" => Self::WhenHidden,
            "always" => Self::Always,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// `NC_SILENCED=1`：只记录历史，永不显示。运行时状态，不持久化。
    #[serde(skip)]
    pub silenced: bool,
    /// 发送方 timeout 缺席时的兜底秒数（Swift messageDwellSeconds）。
    pub dwell_seconds: f64,
    /// `NC_AGE_OUT_CRITICALS=0`：critical 永远等待处理。
    pub age_out_criticals: bool,
    /// 卡片位置（默认右上）。
    pub position: ToastPosition,
    /// 同时上屏的卡片上限。已不再用来挤掉旧卡，只为旧 settings.json 还能解码。
    pub visible_card_limit: usize,
    /// `NC_HTTP=0` / `NC_HTTP_PORT`（0 = 自动分配）。
    pub http_enabled: bool,
    pub http_port: u16,
    /// `NC_SOCKET=0`。
    pub socket_enabled: bool,
    /// 系统通知中心镜像档位。
    pub system_notification_mode: SystemNotificationMode,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            silenced: false,
            dwell_seconds: 5.0,
            age_out_criticals: true,
            position: ToastPosition::TopRight,
            visible_card_limit: 3,
            http_enabled: true,
            http_port: 4770,
            socket_enabled: true,
            system_notification_mode: SystemNotificationMode::Off,
        }
    }
}

fn env_flag(name: &str) -> Option<bool> {
    let raw = std::env::var(name).ok()?;
    Some(matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ))
}

impl Config {
    /// 默认值 → 环境变量 → 文件。读不动的设置文件归档而不是覆盖。
    pub fn load() -> Self {
        let mut config = Self::default();
        config.apply_env();
        let path = settings_path();
        if path.exists() {
            match std::fs::read(&path) {
                Ok(bytes) => match serde_json::from_slice::<Config>(&bytes) {
                    Ok(loaded) => config.apply_file(loaded),
                    Err(e) => eprintln!("[config] 设置文件解析失败，忽略：{e}"),
                },
                Err(e) => eprintln!("[config] 设置文件读取失败，忽略：{e}"),
            }
        }
        config.sanitize()
    }

    pub fn apply_env(&mut self) {
        if let Some(v) = env_flag("NC_SILENCED") {
            self.silenced = v;
        }
        if let Some(v) = env_flag("NC_AGE_OUT_CRITICALS") {
            self.age_out_criticals = v;
        }
        if let Some(v) = env_flag("NC_HTTP") {
            self.http_enabled = v;
        }
        if let Some(v) = env_flag("NC_SOCKET") {
            self.socket_enabled = v;
        }
        if let Ok(raw) = std::env::var("NC_HTTP_PORT")
            && let Ok(port) = raw.trim().parse::<u16>()
        {
            self.http_port = port;
        }
        if let Ok(raw) = std::env::var("NC_POSITION")
            && let Some(position) = ToastPosition::parse(&raw)
        {
            self.position = position;
        }
        if let Ok(raw) = std::env::var("NC_SYSTEM_NOTIFICATION")
            && let Some(mode) = SystemNotificationMode::parse(&raw)
        {
            self.system_notification_mode = mode;
        }
        if let Ok(raw) = std::env::var("NC_DWELL")
            && let Some(dwell) = norm_timeout(raw.trim().parse::<f64>().ok())
        {
            self.dwell_seconds = dwell;
        }
    }

    /// 文件只覆盖它写出来的字段；`silenced` 永不从文件来。
    pub fn apply_file(&mut self, loaded: Config) {
        self.dwell_seconds = loaded.dwell_seconds;
        self.age_out_criticals = loaded.age_out_criticals;
        self.position = loaded.position;
        self.visible_card_limit = loaded.visible_card_limit;
        self.http_enabled = loaded.http_enabled;
        self.http_port = loaded.http_port;
        self.socket_enabled = loaded.socket_enabled;
        self.system_notification_mode = loaded.system_notification_mode;
    }

    /// 把越界值收回合法区间：设置文件是手写的，不能信任。
    pub fn sanitize(self) -> Self {
        Self {
            dwell_seconds: norm_timeout(Some(self.dwell_seconds)).unwrap_or(5.0),
            visible_card_limit: self.visible_card_limit.clamp(1, 10),
            ..self
        }
    }
}

/// `NC_SETTINGS_PATH`：测试缝与便携模式的改道口。
pub fn settings_path() -> PathBuf {
    if let Ok(path) = std::env::var("NC_SETTINGS_PATH") {
        return PathBuf::from(path);
    }
    app_support_dir().join("settings.json")
}

/// `NC_HISTORY_PATH`：同上。
pub fn history_path() -> PathBuf {
    if let Ok(path) = std::env::var("NC_HISTORY_PATH") {
        return PathBuf::from(path);
    }
    app_support_dir().join("history.json")
}

pub fn app_support_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/GpuiNc")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        assert_eq!(config.dwell_seconds, 5.0);
        assert_eq!(config.http_port, 4770);
        assert_eq!(config.position, ToastPosition::TopRight);
        assert!(config.http_enabled && config.socket_enabled);
        assert!(!config.silenced);
    }

    #[test]
    fn position_round_trip_and_parse() {
        for position in [
            ToastPosition::TopRight,
            ToastPosition::TopCenter,
            ToastPosition::BottomLeft,
        ] {
            let json = serde_json::to_string(&position).unwrap();
            let back: ToastPosition = serde_json::from_str(&json).unwrap();
            assert_eq!(back, position);
            let name = json.trim_matches('"');
            assert_eq!(ToastPosition::parse(name), Some(position));
        }
        assert_eq!(ToastPosition::parse("nowhere"), None);
        assert_eq!(ToastPosition::TopRight.normalized(), (1.0, 0.0));
        assert!(ToastPosition::BottomCenter.is_bottom());
    }

    #[test]
    fn sanitize_clamps() {
        let config = Config {
            dwell_seconds: 0.0,
            visible_card_limit: 99,
            ..Config::default()
        }
        .sanitize();
        assert_eq!(config.dwell_seconds, crate::validator::TIMEOUT_RANGE.0);
        assert_eq!(config.visible_card_limit, 10);
    }

    #[test]
    fn file_overlay_keeps_env_silenced() {
        let mut config = Config {
            silenced: true,
            ..Config::default()
        };
        config.apply_file(Config {
            dwell_seconds: 9.0,
            http_enabled: false,
            silenced: false,
            ..Config::default()
        });
        assert!(config.silenced, "NC_SILENCED 永不被文件覆盖");
        assert_eq!(config.dwell_seconds, 9.0);
        assert!(!config.http_enabled);
    }

    #[test]
    fn settings_wire_skips_silenced() {
        let config = Config {
            silenced: true,
            dwell_seconds: 12.0,
            ..Config::default()
        };
        let bytes = serde_json::to_vec(&config).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("silenced"));
        let loaded: Config = serde_json::from_slice(&bytes).unwrap();
        assert!(!loaded.silenced);
        assert_eq!(loaded.dwell_seconds, 12.0);
    }
}
