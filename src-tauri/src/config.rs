//! 运行时配置：一个结构体、一个文件。
//!
//! 启动优先级：默认值 → `NC_*` 环境变量 → `settings.json`（文件是设置存储，
//! 覆盖环境）。`NC_SILENCED` 只播种运行时静默、永不持久化。没有子系统
//! 自行读环境——每个旋钮都挂在 `Config` 上。
//!
//! 与 Swift `AppSettings` 的呈现面子集一一对应（位置 / 材质 / 透明度 /
//! 动效 / dwell / 字号 / 紧急老化 / 勿扰档位 / 屏录 / 声音 / 触觉）。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::layout::ToastPosition;

/// 卡片的入退场动效（Swift `ToastMotion`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MotionKind {
    #[default]
    Slide,
    Fade,
    Zoom,
    Bounce,
    None,
}

impl MotionKind {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "slide" => Self::Slide,
            "fade" => Self::Fade,
            "zoom" => Self::Zoom,
            "bounce" => Self::Bounce,
            "none" => Self::None,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Slide => "slide",
            Self::Fade => "fade",
            Self::Zoom => "zoom",
            Self::Bounce => "bounce",
            Self::None => "none",
        }
    }
}

/// 用户离开机器时的行为（Swift `QuietMode`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuietMode {
    #[default]
    Off,
    HistoryOnly,
    CriticalOnly,
}

impl QuietMode {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "off" => Self::Off,
            "historyOnly" => Self::HistoryOnly,
            "criticalOnly" => Self::CriticalOnly,
            _ => return None,
        })
    }
}

/// 系统通知中心镜像档位（Swift `SystemNotificationMode` 三档）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemNotificationMode {
    /// 不用系统通知中心。
    Off,
    /// 仅当卡片不上屏（静默/锁屏/全屏压制）时补发，不重复（默认）。
    #[default]
    WhenHidden,
    /// 每条都发（可受专注模式过滤，代价是重复）。
    Always,
}

impl SystemNotificationMode {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "off" => Self::Off,
            "whenHidden" => Self::WhenHidden,
            "always" => Self::Always,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::WhenHidden => "whenHidden",
            Self::Always => "always",
        }
    }
}

/// 通知皮肤：Windows 11 通知中心复刻（wincenter 窗口），或 macOS 原生栈。
/// 两档互斥——决定哪一侧负责把通知画上屏（Rust 只按它分叉 show）。
/// 默认 Windows：本项目当前的主题就是 Windows 通知中心复刻；旧设置档
/// 缺 skin 字段时 serde default 也落在 Windows，开箱即见。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Skin {
    Macos,
    #[default]
    Windows,
}

impl Skin {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "macos" => Self::Macos,
            "windows" => Self::Windows,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Windows => "windows",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// NC_SILENCED=1：只记录历史，永不显示。运行时状态，不持久化。
    /// 生效点在 `stack.rs::StackState::silenced()`——环境播种的永久静默
    /// 与菜单/API 的定时静默在这里汇成同一个答案。
    #[serde(skip)]
    pub silenced: bool,
    /// 发送方 timeout 缺席时的兜底秒数（Swift messageDwellSeconds）。
    pub dwell_seconds: f64,
    /// NC_AGE_OUT_CRITICALS=0：critical 永远等待处理。
    pub age_out_criticals: bool,
    /// 卡片位置（Swift toastPosition，默认右上）。
    pub position: ToastPosition,
    /// 卡片整体不透明度（Swift toastOpacity）。
    pub toast_opacity: f64,
    /// 入退场动效与时长（Swift toastMotionEnter/Exit + ms + damping）。
    pub motion_enter: MotionKind,
    pub motion_exit: MotionKind,
    pub motion_enter_ms: f64,
    pub motion_exit_ms: f64,
    pub motion_damping: Option<f64>,
    /// 内容字号（Swift contentFontSize，10…20pt）。
    pub content_font_size: f64,
    /// 用户离开时的行为（Swift quietMode）。
    pub quiet_mode: QuietMode,
    /// 前台全屏应用占用屏幕时只入历史（Swift hideInFullscreen）。
    pub fullscreen_hide: bool,
    /// 屏录隐藏（Swift excludeFromScreenRecording）。
    pub screen_recording_exclude: bool,
    /// 声音 / 触觉（Swift soundEnabled / enableHaptics）。
    pub sound_enabled: bool,
    pub haptics_enabled: bool,
    /// 历史持久化总开关（Swift persistHistory）。
    pub persist_history: bool,
    /// NC_HTTP=0 / NC_HTTP_PORT（0 = 自动分配）/ NC_SOCKET=0。
    pub http_enabled: bool,
    pub http_port: u16,
    pub socket_enabled: bool,
    /// Unix socket 路径（None = 默认 api.sock；客户端契约路径）。
    pub socket_path: Option<String>,
    /// 系统通知中心镜像档位（Swift systemNotificationMode）。
    pub system_notification_mode: SystemNotificationMode,
    /// 通知皮肤（macOS 原生栈 / Windows 11 复刻壳）。
    pub skin: Skin,
    /// ⌃⌥N 全局热键开关（Swift globalHotkeyEnabled，默认开）。
    pub hotkey_enabled: bool,
    /// 登录时启动（Swift launchAtLogin；由 tauri-plugin-autostart 落地）。
    pub autostart: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            silenced: false,
            dwell_seconds: 5.0,
            age_out_criticals: true,
            position: ToastPosition::TopRight,
            toast_opacity: 1.0,
            motion_enter: MotionKind::Slide,
            motion_exit: MotionKind::Slide,
            motion_enter_ms: 420.0,
            motion_exit_ms: 260.0,
            motion_damping: None,
            content_font_size: 13.0,
            quiet_mode: QuietMode::Off,
            fullscreen_hide: true,
            screen_recording_exclude: true,
            sound_enabled: true,
            haptics_enabled: true,
            persist_history: true,
            http_enabled: true,
            http_port: 4770,
            socket_enabled: true,
            socket_path: None,
            system_notification_mode: SystemNotificationMode::WhenHidden,
            // 与 Skin 枚举的 #[default] 保持一致：本项目当前主题是 Windows
            // 通知中心复刻，旧设置档缺 skin 字段时 serde 也落在这里。
            skin: Skin::Windows,
            hotkey_enabled: true,
            autostart: false,
        }
    }
}

fn env_flag(name: &str) -> Option<bool> {
    match std::env::var(name).as_deref() {
        Ok("1") => Some(true),
        Ok("0") => Some(false),
        _ => None,
    }
}

impl Config {
    /// 默认值，然后是 README 记录的每个 `NC_*`。
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Some(v) = env_flag("NC_SILENCED") {
            config.silenced = v;
        }
        if let Some(v) = env_flag("NC_AGE_OUT_CRITICALS") {
            config.age_out_criticals = v;
        }
        if let Some(v) = env_flag("NC_FULLSCREEN_HIDE") {
            config.fullscreen_hide = v;
        }
        if let Some(v) = env_flag("NC_EXCLUDE_SCREEN_RECORDING") {
            config.screen_recording_exclude = v;
        }
        if let Some(v) = env_flag("NC_SOUND") {
            config.sound_enabled = v;
        }
        if let Some(v) = env_flag("NC_HAPTICS") {
            config.haptics_enabled = v;
        }
        if let Some(v) = env_flag("NC_HTTP") {
            config.http_enabled = v;
        }
        if let Some(v) = env_flag("NC_SOCKET") {
            config.socket_enabled = v;
        }
        if let Ok(port) = std::env::var("NC_HTTP_PORT") {
            if let Ok(port) = port.parse::<u16>() {
                config.http_port = port;
            }
        }
        if let Ok(raw) = std::env::var("NC_POSITION") {
            if let Some(position) = ToastPosition::parse(&raw) {
                config.position = position;
            }
        }
        if let Ok(raw) = std::env::var("NC_MOTION_ENTER") {
            if let Some(motion) = MotionKind::parse(&raw) {
                config.motion_enter = motion;
            }
        }
        if let Ok(raw) = std::env::var("NC_MOTION_EXIT") {
            if let Some(motion) = MotionKind::parse(&raw) {
                config.motion_exit = motion;
            }
        }
        if let Ok(raw) = std::env::var("NC_AWAY") {
            if let Some(mode) = QuietMode::parse(&raw) {
                config.quiet_mode = mode;
            }
        }
        if let Ok(raw) = std::env::var("NC_OPACITY") {
            if let Ok(value) = raw.parse::<f64>() {
                config.toast_opacity = value.clamp(0.4, 1.0);
            }
        }
        if let Ok(raw) = std::env::var("NC_DWELL") {
            if let Ok(value) = raw.parse::<f64>() {
                config.dwell_seconds = value.max(0.1);
            }
        }
        if let Ok(raw) = std::env::var("NC_SYSTEM_NOTIFICATION") {
            if let Some(mode) = SystemNotificationMode::parse(&raw) {
                config.system_notification_mode = mode;
            }
        }
        if let Ok(raw) = std::env::var("NC_SKIN") {
            if let Some(skin) = Skin::parse(&raw) {
                config.skin = skin;
            }
        }
        if let Some(v) = env_flag("NC_HOTKEY") {
            config.hotkey_enabled = v;
        }
        if let Some(v) = env_flag("NC_AUTOSTART") {
            config.autostart = v;
        }
        config
    }

    /// 启动加载：环境播种，然后持久化设置覆盖在上。
    pub fn load() -> Self {
        Self::load_at(settings_path())
    }

    fn load_at(path: PathBuf) -> Self {
        let mut config = Self::from_env();
        if let Ok(bytes) = std::fs::read(&path) {
            match serde_json::from_slice::<Self>(&bytes) {
                Ok(saved) => {
                    // 文件是设置存储；只有运行时静默跨覆盖存活。
                    let silenced = config.silenced;
                    config = saved;
                    config.silenced = silenced;
                }
                // 读不动的设置不许被毁掉：本次会话保留环境视图，文件留着排查。
                Err(e) => eprintln!("Settings are unreadable: {e}"),
            }
        }
        config
    }

    /// 原子落盘到 settings.json（设置 UI 保存时触发）。
    pub fn save(&self) {
        self.save_at(settings_path());
    }

    /// temp 文件 + rename 原子落盘。
    fn save_at(&self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        if std::fs::write(&temp, bytes)
            .and_then(|_| std::fs::rename(&temp, &path))
            .is_err()
        {
            let _ = std::fs::remove_file(&temp);
            eprintln!("Unable to persist settings: {}", path.display());
        }
    }
}

pub fn settings_path() -> PathBuf {
    std::env::var("NC_SETTINGS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join("Library/Application Support/NcReplica/settings.json")
        })
}

/// history 文件路径（Swift 用 MacDesktopNotify 目录；本复刻用自己的
/// NcReplica 目录，互不改写对方格式）。
pub fn history_path() -> PathBuf {
    std::env::var("NC_HISTORY_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join("Library/Application Support/NcReplica/history.json")
        })
}

/// 脚本目录：与 Swift 版共用（`MacDesktopNotify/scripts`），现有脚本直接
/// 复用（设计 D2）。NC_SCRIPTS_DIR 供测试改道。
pub fn scripts_dir() -> PathBuf {
    std::env::var("NC_SCRIPTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join("Library/Application Support/MacDesktopNotify/scripts")
        })
}

/// bun 宿主文件（host.js / bridge_worker.js）的安装目录：本复刻自己的
/// NcReplica 目录（宿主是引擎内部件，不是用户脚本）。NC_SCRIPT_HOST_DIR
/// 供测试改道。
pub fn script_host_dir() -> PathBuf {
    std::env::var("NC_SCRIPT_HOST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default())
                .join("Library/Application Support/NcReplica/script-host")
        })
}

/// bun 可执行文件：NC_BUN_PATH → ~/.bun/bin/bun（官方安装位，.app 从
/// Finder 启动时 PATH 里没有它）→ PATH 里的 bun。
pub fn bun_path() -> PathBuf {
    if let Ok(path) = std::env::var("NC_BUN_PATH") {
        return PathBuf::from(path);
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let local = PathBuf::from(home).join(".bun/bin/bun");
    if local.is_file() {
        return local;
    }
    PathBuf::from("bun")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 环境变量是**进程全局**的，而测试是**并行**的。任何碰 `NC_*` 的测试
    /// 都必须持这把锁，否则「A 设了 NC_SILENCED=1、B 正在断言 !silenced」
    /// 会随机挂——而随机挂的测试比不写更糟。
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 环境变量现场守卫：析构时**原样恢复**（包括 panic 展开时）。
    struct EnvGuard {
        saved: Vec<(String, Option<String>)>,
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (key, value) in &self.saved {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    /// 在指定的环境变量下跑闭包，结束后恢复现场。
    fn with_env(vars: &[(&str, &str)], body: impl FnOnce()) {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved: Vec<(String, Option<String>)> = vars
            .iter()
            .map(|(k, _)| (k.to_string(), std::env::var(k).ok()))
            .collect();
        for (k, v) in vars {
            std::env::set_var(k, v);
        }
        body();
        drop(EnvGuard { saved });
    }

    #[test]
    fn settings_round_trip_keeps_every_field() {
        let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let directory = std::env::temp_dir().join(format!("nc-config-{}", uuid::Uuid::new_v4()));
        let path = directory.join("settings.json");

        let config = Config {
            http_port: 5000,
            motion_enter: MotionKind::Fade,
            position: ToastPosition::BottomLeft,
            quiet_mode: QuietMode::CriticalOnly,
            dwell_seconds: 10.0,
            ..Config::default()
        };
        config.save_at(path.clone());

        let loaded = Config::load_at(path.clone());
        assert_eq!(loaded, config);
        // 运行时静默永不经过文件。
        assert!(!loaded.silenced);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn unreadable_settings_keep_the_env_view() {
        let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let directory = std::env::temp_dir().join(format!("nc-config-{}", uuid::Uuid::new_v4()));
        let path = directory.join("settings.json");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(&path, b"broken").unwrap();

        let loaded = Config::load_at(path.clone());
        assert_eq!(loaded.http_port, Config::default().http_port);
        assert!(path.exists(), "坏文件留着排查，永不销毁");
        let _ = std::fs::remove_dir_all(directory);
    }

    /// 每个布尔开关环境变量都必须真的被读到——曾经 NC_SILENCED 被读进来
    /// 却从来没人看（文档说有、代码没做）。
    #[test]
    fn boolean_env_flags_are_all_wired() {
        with_env(
            &[
                ("NC_SILENCED", "1"),
                ("NC_AGE_OUT_CRITICALS", "0"),
                ("NC_FULLSCREEN_HIDE", "0"),
                ("NC_EXCLUDE_SCREEN_RECORDING", "0"),
                ("NC_SOUND", "0"),
                ("NC_HAPTICS", "0"),
                ("NC_HTTP", "0"),
                ("NC_SOCKET", "0"),
                ("NC_HOTKEY", "0"),
                ("NC_AUTOSTART", "1"),
            ],
            || {
                let c = Config::from_env();
                assert!(c.silenced);
                assert!(!c.age_out_criticals);
                assert!(!c.fullscreen_hide);
                assert!(!c.screen_recording_exclude);
                assert!(!c.sound_enabled);
                assert!(!c.haptics_enabled);
                assert!(!c.http_enabled);
                assert!(!c.socket_enabled);
                assert!(!c.hotkey_enabled);
                assert!(c.autostart);
            },
        );
    }

    /// 「0」必须能把开关**关掉**（不只是「1」能开）。
    #[test]
    fn zero_turns_a_flag_off() {
        with_env(&[("NC_SOUND", "0"), ("NC_SILENCED", "0")], || {
            let c = Config::from_env();
            assert!(!c.sound_enabled);
            assert!(!c.silenced);
        });
    }

    /// 枚举/数字环境变量：合法值生效，非法值**退回默认**而不是崩溃或写坏。
    #[test]
    fn enum_and_number_env_values_are_applied_or_ignored() {
        with_env(
            &[
                ("NC_POSITION", "bottomLeft"),
                ("NC_MOTION_ENTER", "fade"),
                ("NC_MOTION_EXIT", "zoom"),
                ("NC_AWAY", "criticalOnly"),
                ("NC_SYSTEM_NOTIFICATION", "always"),
                ("NC_SKIN", "windows"),
                ("NC_HTTP_PORT", "5123"),
            ],
            || {
                let c = Config::from_env();
                assert_eq!(c.position, ToastPosition::BottomLeft);
                assert_eq!(c.motion_enter, MotionKind::Fade);
                assert_eq!(c.motion_exit, MotionKind::Zoom);
                assert_eq!(c.quiet_mode, QuietMode::CriticalOnly);
                assert_eq!(c.system_notification_mode, SystemNotificationMode::Always);
                assert_eq!(c.skin, Skin::Windows);
                assert_eq!(c.http_port, 5123);
            },
        );

        // 非法值：退回默认，绝不 panic、绝不接受垃圾。
        with_env(
            &[
                ("NC_POSITION", "nowhere"),
                ("NC_MOTION_ENTER", "spin"),
                ("NC_AWAY", "loud"),
                ("NC_SYSTEM_NOTIFICATION", "sometimes"),
                ("NC_SKIN", "win95"),
                ("NC_HTTP_PORT", "not-a-port"),
            ],
            || {
                let c = Config::from_env();
                assert_eq!(c.position, Config::default().position);
                assert_eq!(c.motion_enter, Config::default().motion_enter);
                assert_eq!(c.quiet_mode, Config::default().quiet_mode);
                assert_eq!(
                    c.system_notification_mode,
                    Config::default().system_notification_mode
                );
                assert_eq!(c.skin, Config::default().skin);
                assert_eq!(c.http_port, Config::default().http_port);
            },
        );
    }

    /// 数值环境变量按文档钳制：透明度 0.4…1.0、dwell ≥ 0.1。
    #[test]
    fn numeric_env_values_are_clamped() {
        with_env(&[("NC_OPACITY", "5.0"), ("NC_DWELL", "0")], || {
            let c = Config::from_env();
            assert_eq!(c.toast_opacity, 1.0, "透明度上限 1.0");
            assert_eq!(c.dwell_seconds, 0.1, "dwell 下限 0.1");
        });
        with_env(&[("NC_OPACITY", "0.0"), ("NC_DWELL", "12.5")], || {
            let c = Config::from_env();
            assert_eq!(c.toast_opacity, 0.4, "透明度下限 0.4");
            assert_eq!(c.dwell_seconds, 12.5);
        });
    }

    /// 启动优先级：默认 → 环境 → settings.json（文件覆盖环境），
    /// **只有运行时静默跨覆盖存活**。
    #[test]
    fn settings_file_overrides_env_but_silenced_survives() {
        let directory = std::env::temp_dir().join(format!("nc-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.json");
        std::fs::write(&path, br#"{"httpPort": 5555, "dwellSeconds": 9.0}"#).unwrap();

        with_env(&[("NC_HTTP_PORT", "1234"), ("NC_SILENCED", "1")], || {
            let loaded = Config::load_at(path.clone());
            assert_eq!(loaded.http_port, 5555, "文件是设置存储，覆盖环境");
            assert_eq!(loaded.dwell_seconds, 9.0);
            assert!(loaded.silenced, "运行时静默永不经过文件");
        });

        let _ = std::fs::remove_dir_all(directory);
    }
}
