//! 配置：一个结构体、一个文件。启动优先级 **默认值 → `settings.json`
//! → `NC_*` 环境变量**（环境变量最后生效）。`NC_SILENCED` 只播种运行时
//! 静默，永不持久化。主题、横幅几何和停留时长也在这个文件里；没写的字段保持默认。
//!
//! 环境变量压过文件，是为了让 `NC_HTTP=0` / `NC_SOCKET=0` 这类“出事时
//! 用环境变量关掉接口”的手柄一直有效：文件是设置面板写出来的，它会带上
//! 全部字段（包括 httpEnabled），所以「文件覆盖环境」等于让逃生阀
//! 第一次改设置就失效。
//!
//! 落盘目录 `~/Library/Application Support/GpuiNc/`——设置与历史都是本版
//! 私有的；只有脚本目录、回执目录与 Unix socket 路径在
//! `MacDesktopNotify/` 下，那是客户端契约（见 README），不能改。

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::dwell::DwellTiming;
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

    /// wire 名：设置面板的下拉项、文件里的取值都用它。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopRight => "topRight",
            Self::TopCenter => "topCenter",
            Self::TopLeft => "topLeft",
            Self::BottomRight => "bottomRight",
            Self::BottomLeft => "bottomLeft",
            Self::BottomCenter => "bottomCenter",
        }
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

    /// wire 名：设置面板的下拉项、文件里的取值都用它。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::WhenHidden => "whenHidden",
            Self::Always => "always",
        }
    }
}

/// 横幅窗口几何。栈间距不在这里：组件库的 Sonner 动画写死 14px，
/// 配成别的数只会让窗口和卡片错位。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToastSettings {
    /// 横幅窗口宽度，也是卡片宽度。
    pub width: f32,
    /// 窗口离屏幕可见区边缘的距离。
    pub margin: f32,
    /// 窗口上沿留白。实际留白不会小于圆角加 4px，否则上圆角会被裁成直角。
    pub corner_inset: f32,
    /// 卡片阴影伸出窗口下沿的余量。
    pub shadow_pad: f32,
    /// 横幅正文最多几行。
    pub body_max_lines: usize,
}

impl Default for ToastSettings {
    fn default() -> Self {
        Self {
            width: 382.0,
            margin: 8.0,
            corner_inset: 12.0,
            shadow_pad: 16.0,
            body_max_lines: 4,
        }
    }
}

impl ToastSettings {
    /// 上沿至少留出圆角曲线，否则卡片贴着窗口裁切线。
    pub fn corner_clearance(&self, radius_lg: f32) -> f32 {
        self.corner_inset.max(radius_lg + 4.0)
    }
}

/// 动作保持和 critical 计时。普通停留仍是 `dwellSeconds`。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TimingSettings {
    pub action_hold_seconds: f64,
    pub critical_idle_seconds: f64,
    pub critical_snooze_seconds: f64,
}

impl Default for TimingSettings {
    fn default() -> Self {
        Self {
            action_hold_seconds: 300.0,
            critical_idle_seconds: 300.0,
            critical_snooze_seconds: 300.0,
        }
    }
}

/// 历史面板窗口的初始大小。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryWindowSettings {
    pub width: f32,
    pub height: f32,
}

impl Default for HistoryWindowSettings {
    fn default() -> Self {
        Self {
            width: 440.0,
            height: 680.0,
        }
    }
}

/// 主题外观。`system` 跟随系统；`light` / `dark` 固定，不再被系统外观冲掉。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeAppearance {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeAppearance {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "system" => Self::System,
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => return None,
        })
    }

    /// wire 名：设置面板的下拉项、文件里的取值都用它。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn follows_system(self) -> bool {
        self == Self::System
    }
}

/// 只覆盖写了的颜色。空字符串和非法值在应用时忽略，不让整份配置失败。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThemeColors {
    pub background: Option<String>,
    pub foreground: Option<String>,
    pub primary: Option<String>,
    pub primary_foreground: Option<String>,
    pub popover: Option<String>,
    pub popover_foreground: Option<String>,
    pub muted: Option<String>,
    pub muted_foreground: Option<String>,
    pub border: Option<String>,
    pub danger: Option<String>,
    pub danger_foreground: Option<String>,
    pub info: Option<String>,
    pub info_foreground: Option<String>,
    pub success: Option<String>,
    pub success_foreground: Option<String>,
    pub warning: Option<String>,
    pub warning_foreground: Option<String>,
}

/// 自定义主题。没写的字段保持组件库当前值，避免缺省 `mode=light` 把系统暗色整表换掉。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThemeSettings {
    pub mode: ThemeAppearance,
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
    pub radius: Option<f32>,
    /// 通知卡片圆角。窗口上沿留白会跟着抬，避免圆角被裁掉。
    pub radius_lg: Option<f32>,
    pub colors: ThemeColors,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            mode: ThemeAppearance::System,
            font_family: None,
            font_size: None,
            radius: None,
            radius_lg: None,
            colors: ThemeColors::default(),
        }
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
    /// 历史记录最多保留多少条。屏上的卡片不按这个数截。
    pub history_limit: usize,
    /// 横幅窗口几何和正文行数。
    pub toast: ToastSettings,
    /// 动作保持和 critical 计时。
    pub timing: TimingSettings,
    /// 历史面板窗口大小。
    pub history_window: HistoryWindowSettings,
    /// 自定义主题。缺省跟随系统，不覆盖组件库颜色。
    pub theme: ThemeSettings,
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
            history_limit: 50,
            toast: ToastSettings::default(),
            timing: TimingSettings::default(),
            history_window: HistoryWindowSettings::default(),
            theme: ThemeSettings::default(),
        }
    }
}

/// 同 [`env_flag`]，但取值由调用方给。
fn env_flag_from(name: &str, env: &impl Fn(&str) -> Option<String>) -> Option<bool> {
    let raw = env(name)?;
    Some(matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ))
}

impl Config {
    /// 默认值 → 文件 → 环境变量。读不动的设置文件忽略而不是覆盖。
    pub fn load() -> Self {
        Self::load_from(&settings_path())
    }

    /// 同 [`Config::load`]，但文件路径由调用方给（测试与便携模式）。
    pub fn load_from(path: &std::path::Path) -> Self {
        Self::load_with(path, &|name| std::env::var(name).ok())
    }

    /// 同 [`Config::load_from`]，但环境变量由调用方给。
    ///
    /// 取值做成参数是为了可测：并行测试里改进程的环境变量是危险事
    /// （别的线程可能正在读它）。
    pub fn load_with(path: &std::path::Path, env: &impl Fn(&str) -> Option<String>) -> Self {
        let mut config = Self::default();
        if path.exists() {
            match std::fs::read(path) {
                Ok(bytes) => match serde_json::from_slice::<Config>(&bytes) {
                    Ok(loaded) => config.apply_file(loaded),
                    Err(e) => eprintln!("[config] 设置文件解析失败，忽略：{e}"),
                },
                Err(e) => eprintln!("[config] 设置文件读取失败，忽略：{e}"),
            }
        }
        // 环境变量最后生效：`NC_HTTP=0` 这类手柄得一直有效，不能被
        // 设置文件（设置面板写出来的，带全部字段）吃掉。
        config.apply_env_with(env);
        config.sanitize()
    }

    /// 环境变量盖到配置上。没设的变量不动当前值。
    pub fn apply_env_with(&mut self, env: &impl Fn(&str) -> Option<String>) {
        if let Some(v) = env_flag_from("NC_SILENCED", env) {
            self.silenced = v;
        }
        if let Some(v) = env_flag_from("NC_AGE_OUT_CRITICALS", env) {
            self.age_out_criticals = v;
        }
        if let Some(v) = env_flag_from("NC_HTTP", env) {
            self.http_enabled = v;
        }
        if let Some(v) = env_flag_from("NC_SOCKET", env) {
            self.socket_enabled = v;
        }
        if let Some(raw) = env("NC_HTTP_PORT")
            && let Ok(port) = raw.trim().parse::<u16>()
        {
            self.http_port = port;
        }
        if let Some(raw) = env("NC_POSITION")
            && let Some(position) = ToastPosition::parse(&raw)
        {
            self.position = position;
        }
        if let Some(raw) = env("NC_SYSTEM_NOTIFICATION")
            && let Some(mode) = SystemNotificationMode::parse(&raw)
        {
            self.system_notification_mode = mode;
        }
        if let Some(raw) = env("NC_DWELL")
            && let Some(dwell) = norm_timeout(raw.trim().parse::<f64>().ok())
        {
            self.dwell_seconds = dwell;
        }
    }

    /// 文件只覆盖它写出来的字段；`silenced` 永不从文件来。
    pub fn apply_file(&mut self, loaded: Config) {
        let silenced = self.silenced;
        *self = loaded;
        self.silenced = silenced;
    }

    pub fn dwell_timing(&self) -> DwellTiming {
        DwellTiming {
            dwell: seconds(self.dwell_seconds, 5.0),
            action_hold_idle: seconds(self.timing.action_hold_seconds, 300.0),
            critical_idle: seconds(self.timing.critical_idle_seconds, 300.0),
            critical_snooze: seconds(self.timing.critical_snooze_seconds, 300.0),
        }
    }

    /// 写到指定路径。原子写（tmp + rename）：崩溃不留半档。
    /// `silenced` 是运行时状态，`serde` 跳过它，永不落盘。
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        // 缩进写：这个文件是要给人手改的。
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        crate::atomic_file::write_atomic(path, &bytes)
    }

    /// 把越界值收回合法区间：设置文件是手写的，不能信任。
    pub fn sanitize(self) -> Self {
        let mut toast = self.toast;
        toast.width = finite_clamp(toast.width, 160.0, 1200.0, 382.0);
        toast.margin = finite_clamp(toast.margin, 0.0, 80.0, 8.0);
        toast.corner_inset = finite_clamp(toast.corner_inset, 0.0, 64.0, 12.0);
        toast.shadow_pad = finite_clamp(toast.shadow_pad, 0.0, 64.0, 16.0);
        toast.body_max_lines = toast.body_max_lines.clamp(1, 20);

        let mut timing = self.timing;
        timing.action_hold_seconds =
            finite_clamp_f64(timing.action_hold_seconds, 0.0, 86_400.0, 300.0);
        timing.critical_idle_seconds =
            finite_clamp_f64(timing.critical_idle_seconds, 0.0, 86_400.0, 300.0);
        timing.critical_snooze_seconds =
            finite_clamp_f64(timing.critical_snooze_seconds, 0.0, 86_400.0, 300.0);

        let mut history_window = self.history_window;
        history_window.width = finite_clamp(history_window.width, 280.0, 1600.0, 440.0);
        history_window.height = finite_clamp(history_window.height, 240.0, 1600.0, 680.0);

        let mut theme = self.theme;
        if let Some(size) = theme.font_size {
            theme.font_size = Some(finite_clamp(size, 10.0, 32.0, 16.0));
        }
        if let Some(radius) = theme.radius {
            theme.radius = Some(finite_clamp(radius, 0.0, 32.0, 6.0));
        }
        if let Some(radius_lg) = theme.radius_lg {
            theme.radius_lg = Some(finite_clamp(radius_lg, 0.0, 48.0, 8.0));
        }
        if let Some(family) = theme.font_family {
            let family = family.trim().to_owned();
            theme.font_family = if family.is_empty() {
                None
            } else {
                Some(family)
            };
        }

        Self {
            dwell_seconds: norm_timeout(Some(self.dwell_seconds)).unwrap_or(5.0),
            visible_card_limit: self.visible_card_limit.clamp(1, 10),
            history_limit: self.history_limit.clamp(1, 10_000),
            toast,
            timing,
            history_window,
            theme,
            ..self
        }
    }
}

fn finite_clamp(raw: f32, min: f32, max: f32, default: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(min, max)
    } else {
        default
    }
}

fn finite_clamp_f64(raw: f64, min: f64, max: f64, default: f64) -> f64 {
    if raw.is_finite() {
        raw.clamp(min, max)
    } else {
        default
    }
}

fn seconds(raw: f64, default: f64) -> Duration {
    Duration::try_from_secs_f64(raw)
        .unwrap_or_else(|_| Duration::try_from_secs_f64(default).unwrap_or(Duration::from_secs(1)))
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
    fn old_settings_file_keeps_new_defaults() {
        let loaded: Config = serde_json::from_str(
            r#"{"dwellSeconds": 8, "position": "bottomLeft", "visibleCardLimit": 3}"#,
        )
        .unwrap();
        assert_eq!(loaded.dwell_seconds, 8.0);
        assert_eq!(loaded.position, ToastPosition::BottomLeft);
        assert_eq!(loaded.toast, ToastSettings::default());
        assert_eq!(loaded.history_limit, 50);
        assert_eq!(loaded.timing.action_hold_seconds, 300.0);
        assert_eq!(loaded.theme.mode, ThemeAppearance::System);
        assert!(loaded.theme.colors.popover.is_none());
    }

    #[test]
    fn theme_and_toast_round_trip_and_clamp() {
        let raw = r##"{
            "historyLimit": 200,
            "toast": {"width": 20, "bodyMaxLines": 0, "cornerInset": 4},
            "timing": {"actionHoldSeconds": 12, "criticalIdleSeconds": 1e99},
            "historyWindow": {"width": 500, "height": 10},
            "theme": {
                "mode": "dark",
                "fontFamily": "  PingFang SC  ",
                "fontSize": 15,
                "radiusLg": 14,
                "colors": {"popover": "#112233", "danger": "not-a-color"}
            }
        }"##;
        let config = serde_json::from_str::<Config>(raw).unwrap().sanitize();
        assert_eq!(config.history_limit, 200);
        assert_eq!(config.toast.width, 160.0);
        assert_eq!(config.toast.body_max_lines, 1);
        assert_eq!(config.toast.corner_inset, 4.0);
        assert_eq!(config.toast.margin, 8.0);
        assert_eq!(config.timing.action_hold_seconds, 12.0);
        assert_eq!(config.timing.critical_idle_seconds, 86_400.0);
        assert_eq!(config.history_window.width, 500.0);
        assert_eq!(config.history_window.height, 240.0);
        assert_eq!(config.theme.mode, ThemeAppearance::Dark);
        assert_eq!(config.theme.font_family.as_deref(), Some("PingFang SC"));
        assert_eq!(config.theme.font_size, Some(15.0));
        assert_eq!(config.theme.radius_lg, Some(14.0));
        assert_eq!(config.theme.colors.popover.as_deref(), Some("#112233"));
        assert_eq!(config.theme.colors.danger.as_deref(), Some("not-a-color"));
        assert_eq!(config.toast.corner_clearance(14.0), 18.0);
        assert_eq!(config.toast.corner_clearance(0.0), 4.0);

        let back: Config = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(back.theme.mode, ThemeAppearance::Dark);
        assert_eq!(back.toast.width, 160.0);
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

    /// 优先级：默认值 → 文件 → 环境变量。
    ///
    /// 环境变量压过文件，是为了让 `NC_HTTP=0` / `NC_SOCKET=0` 这类
    /// “出事时用环境变量关掉接口”的手柄一直有效——设置面板写出来的
    /// 文件带着全部字段（包括 httpEnabled），文件优先等于第一次改
    /// 设置就把逃生阀弄失效。
    #[test]
    fn env_overrides_the_settings_file() {
        let dir = std::env::temp_dir().join(format!("nc-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let seed = Config {
            http_enabled: true,
            http_port: 4770,
            socket_enabled: true,
            dwell_seconds: 5.0,
            ..Config::default()
        };
        seed.save_to(&path).unwrap();

        // 文件压过默认值。
        let config = Config::load_with(&path, &|_| None);
        assert!(config.http_enabled);
        assert_eq!(config.http_port, 4770);

        // 环境变量压过文件：关接口、换端口。
        let config = Config::load_with(&path, &|name| match name {
            "NC_HTTP" => Some("0".into()),
            "NC_SOCKET" => Some("0".into()),
            "NC_HTTP_PORT" => Some("14770".into()),
            "NC_DWELL" => Some("9".into()),
            _ => None,
        });
        assert!(!config.http_enabled, "NC_HTTP=0 必须赢过文件里的 true");
        assert!(!config.socket_enabled, "NC_SOCKET=0 必须赢过文件里的 true");
        assert_eq!(config.http_port, 14770);
        assert_eq!(config.dwell_seconds, 9.0);

        std::fs::remove_dir_all(dir).ok();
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

    #[test]
    fn save_round_trips_through_the_file() {
        let dir = std::env::temp_dir().join(format!("nc-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        let mut config = Config {
            silenced: true,
            dwell_seconds: 12.0,
            position: ToastPosition::BottomLeft,
            ..Config::default()
        };
        config.system_notification_mode = SystemNotificationMode::WhenHidden;
        config.theme.mode = ThemeAppearance::Dark;
        config.theme.font_size = Some(15.0);
        config.theme.colors.popover = Some("#112233".into());
        config.save_to(&path).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let loaded: Config = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded.dwell_seconds, 12.0);
        assert_eq!(loaded.position, ToastPosition::BottomLeft);
        assert_eq!(
            loaded.system_notification_mode,
            SystemNotificationMode::WhenHidden
        );
        assert_eq!(loaded.theme.mode, ThemeAppearance::Dark);
        assert_eq!(loaded.theme.font_size, Some(15.0));
        assert_eq!(loaded.theme.colors.popover.as_deref(), Some("#112233"));
        assert!(!loaded.silenced, "运行时静默不落盘");
        assert!(
            !path.with_extension("json.tmp").exists(),
            "临时文件不能留在盘上"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn enum_wire_names_round_trip() {
        for position in [
            ToastPosition::TopRight,
            ToastPosition::TopCenter,
            ToastPosition::TopLeft,
            ToastPosition::BottomRight,
            ToastPosition::BottomLeft,
            ToastPosition::BottomCenter,
        ] {
            assert_eq!(ToastPosition::parse(position.as_str()), Some(position));
        }
        for mode in [
            SystemNotificationMode::Off,
            SystemNotificationMode::WhenHidden,
            SystemNotificationMode::Always,
        ] {
            assert_eq!(SystemNotificationMode::parse(mode.as_str()), Some(mode));
        }
        for appearance in [
            ThemeAppearance::System,
            ThemeAppearance::Light,
            ThemeAppearance::Dark,
        ] {
            assert_eq!(
                ThemeAppearance::parse(appearance.as_str()),
                Some(appearance)
            );
        }
        assert_eq!(ThemeAppearance::parse("neon"), None);
        assert_eq!(SystemNotificationMode::parse("sometimes"), None);
    }
}
