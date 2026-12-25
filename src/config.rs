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
//! 私有的；只有回执目录与 Unix socket 路径在
//! `MacDesktopNotify/` 下，那是客户端契约（见 README），不能改。

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::dwell::DwellTiming;
use crate::ingress::IngressConfig;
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToastStyle {
    #[default]
    #[serde(rename = "macOS")]
    MacOs,
    Windows11,
    Windows10,
    Legacy,
}

impl ToastStyle {
    pub fn key(self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Windows11 => "windows11",
            Self::Windows10 => "windows10",
            Self::Legacy => "legacy",
        }
    }
    pub fn index(self) -> usize {
        match self {
            Self::MacOs => 0,
            Self::Windows11 => 1,
            Self::Windows10 => 2,
            Self::Legacy => 3,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToastOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<ToastLayout>,
    pub radius: Option<f32>,
    pub font_size: Option<f32>,
    pub padding: Option<f32>,
    pub opacity: Option<f32>,
    // 背景、标题、次要文字、进度色。两种明暗模式独立保存。
    pub light: [Option<String>; 4],
    pub dark: [Option<String>; 4],
}

/// 切换风格时记住上次使用的位置和尺寸。当前风格仍使用原配置键。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastLayout {
    pub position: ToastPosition,
    pub width: f32,
    pub margin: f32,
    pub lines: usize,
    pub inset: f32,
    pub shadow: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToastBackend {
    Gpui,
    #[default]
    AppKit,
    Island,
    /// 托盘窗口：新消息以带尖角的气泡从菜单栏图标下方弹出。
    Window,
}

impl ToastBackend {
    pub fn uses_appkit(self) -> bool {
        matches!(self, Self::AppKit | Self::Island | Self::Window)
    }

    pub fn mac_layout(self) -> (f32, f32) {
        match self {
            Self::Gpui => (356., 16.),
            Self::AppKit | Self::Window => (343., 17.),
            Self::Island => (540., 8.),
        }
    }
}

/// 横幅窗口几何。栈间距不在这里：组件库的 Sonner 动画写死 14px，
/// 配成别的数只会让窗口和卡片错位。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToastSettings {
    pub backend: ToastBackend,
    pub style: ToastStyle,
    pub profiles: [ToastOverrides; 4],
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
    pub island_radius: u32,
    pub island_trigger_width: u32,
    pub island_trigger_height: u32,
    pub island_trigger_delay_ms: u32,
}

impl Default for ToastSettings {
    fn default() -> Self {
        Self {
            backend: ToastBackend::AppKit,
            style: ToastStyle::MacOs,
            profiles: Default::default(),
            width: 382.0,
            margin: 8.0,
            corner_inset: 12.0,
            shadow_pad: 16.0,
            body_max_lines: 2,
            island_radius: 32,
            island_trigger_width: 240,
            island_trigger_height: 28,
            island_trigger_delay_ms: 250,
        }
    }
}

impl ToastSettings {
    pub fn select_backend(&mut self, backend: ToastBackend) {
        if self.style == ToastStyle::MacOs && (self.width, self.margin) == self.backend.mac_layout()
        {
            (self.width, self.margin) = backend.mac_layout();
        }
        self.backend = backend;
    }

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
            width: 920.0,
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

/// 全局热键。默认**一个都不注册**：`cmd+shift+n` 在很多应用里是「新建窗口」，
/// 通知中心不该默认抢它。写法见 `hotkey::parse`（`cmd+shift+n`）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HotkeySettings {
    /// 打开历史面板。
    pub history: Option<String>,
    /// 全局静默开 / 关。
    pub silence: Option<String>,
}

/// 隐私：屏幕正在被录制 / 共享时，卡片内容不上屏（标题、正文、状态行换成
/// 一句说明；动作按钮保留，不然录屏时连「稍后」都点不了）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrivacySettings {
    pub redact_when_captured: bool,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            // 默认开：录屏 / 共享时通知里可能带着令牌、内网地址、客户名。
            redact_when_captured: true,
        }
    }
}

/// 定时静默：每天的 `[start, end)` 不上屏。跨午夜也算（`22:00`–`08:00`）。
/// 与手动静默是**或**的关系：任何一条成立都不上屏。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QuietHours {
    pub enabled: bool,
    /// `HH:MM`，24 小时制。
    pub start: String,
    pub end: String,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self {
            enabled: false,
            start: "22:00".into(),
            end: "08:00".into(),
        }
    }
}

/// `HH:MM` → 当天的分钟数。格式不对返回 `None`（设置文件是手写的）。
fn parse_clock(raw: &str) -> Option<u32> {
    let (hour, minute) = raw.trim().split_once(':')?;
    let hour: u32 = hour.trim().parse().ok()?;
    let minute: u32 = minute.trim().parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

impl QuietHours {
    /// 这一分钟在不在静默窗口里。写坏的钟点当没开——宁可出声，别把通知吞了。
    pub fn contains(&self, minute_of_day: u32) -> bool {
        if !self.enabled {
            return false;
        }
        let (Some(start), Some(end)) = (parse_clock(&self.start), parse_clock(&self.end)) else {
            return false;
        };
        if start == end {
            return false;
        }
        if start < end {
            (start..end).contains(&minute_of_day)
        } else {
            minute_of_day >= start || minute_of_day < end
        }
    }

    /// 写坏的钟点收回缺省值，免得设置面板显示一串没人看得懂的东西。
    fn sanitized(mut self) -> Self {
        let fallback = Self::default();
        if parse_clock(&self.start).is_none() {
            self.start = fallback.start;
        }
        if parse_clock(&self.end).is_none() {
            self.end = fallback.end;
        }
        self
    }
}

/// 升级转发：critical 的通知挂了太久没人理，转发到别处（短信、值班、
/// 另一个机器上的通知中心）。
///
/// 触发条件：critical 的卡在屏上超过 `after_seconds` 仍**没有决策**。
/// 转发的地址是一个 webhook（`POST` JSON）。缺省关闭。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EscalationSettings {
    pub enabled: bool,
    /// 挂多久没人理就转发（秒）。缺省 300。
    pub after_seconds: u32,
    /// 转发到哪（`POST` JSON 的 webhook）。`None` = 不转发（等于没开）。
    pub webhook: Option<String>,
    /// webhook 要带的 `Authorization: Bearer <令牌>`。
    pub token: Option<String>,
}

impl Default for EscalationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            after_seconds: 300,
            webhook: None,
            token: None,
        }
    }
}

impl EscalationSettings {
    /// 这条通知该不该被转发出去。没配 webhook 等于没开。
    pub fn target(&self) -> Option<(&str, Option<&str>)> {
        if !self.enabled {
            return None;
        }
        let webhook = self
            .webhook
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())?;
        // 只认 http/https：`file://` 转发等于让通知中心去读本地文件。
        let parsed = url::Url::parse(webhook).ok()?;
        matches!(parsed.scheme(), "http" | "https").then_some((
            webhook,
            self.token
                .as_deref()
                .map(str::trim)
                .filter(|token| !token.is_empty()),
        ))
    }
}

/// 提示音。缺省**不出声**——通知中心默认该安静；打开后按紧急度挑一个系统
/// 声音，某一组想用别的声音就写进 `groups`。
///
/// 声音名是 `/System/Library/Sounds/<名字>.aiff` 的名字（`Ping`、`Sosumi`、
/// `Blow`、`Glass`…），认不出的名字不会出声，也不会报错。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundSettings {
    pub enabled: bool,
    pub low: Option<String>,
    pub normal: Option<String>,
    pub critical: Option<String>,
    /// 组名 → 声音名。压过紧急度那一档。
    pub groups: std::collections::BTreeMap<String, String>,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            low: None,
            normal: Some("Ping".into()),
            critical: Some("Sosumi".into()),
            groups: std::collections::BTreeMap::new(),
        }
    }
}

impl SoundSettings {
    /// 这条消息该放哪个声音：组覆盖优先，其次紧急度。`None` = 不出声。
    pub fn sound_for(&self, group: Option<&str>, urgency: crate::model::Urgency) -> Option<&str> {
        if !self.enabled {
            return None;
        }
        if let Some(name) = group.and_then(|key| self.groups.get(key)) {
            return Some(name.as_str());
        }
        match urgency {
            crate::model::Urgency::Low => self.low.as_deref(),
            crate::model::Urgency::Normal => self.normal.as_deref(),
            crate::model::Urgency::Critical => self.critical.as_deref(),
        }
    }
}

/// 设置面板与文档里列的系统声音。
pub const SYSTEM_SOUNDS: [&str; 12] = [
    "Basso", "Blow", "Bottle", "Frog", "Funk", "Glass", "Hero", "Morse", "Ping", "Pop", "Purr",
    "Sosumi",
];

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

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FocusMode {
    #[default]
    Daily,
    Coding,
    Focus,
    Presentation,
    Quiet,
}

impl FocusMode {
    pub const ALL: [Self; 5] = [
        Self::Daily,
        Self::Coding,
        Self::Focus,
        Self::Presentation,
        Self::Quiet,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Daily => "日常",
            Self::Coding => "编程",
            Self::Focus => "专注",
            Self::Presentation => "演示",
            Self::Quiet => "勿扰",
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourcePolicy {
    #[default]
    Normal,
    Failures,
    History,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub focus_mode: FocusMode,
    pub source_policies: std::collections::BTreeMap<String, SourcePolicy>,
    pub history_days: u32,
    pub follow_pointer: bool,
    pub check_updates: bool,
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
    /// HTTP 监听的地址。缺省 `127.0.0.1`（只本机）。
    ///
    /// 改成别的地址 = 把接口开到网络上。**那必须有令牌**（`http_token`），
    /// 否则启动时直接拒绝——没有鉴权的远程接口等于把桌面通知送给全网。
    pub http_bind: String,
    /// 远程访问用的 Bearer 令牌。设了之后每个 HTTP 请求都要带
    /// `Authorization: Bearer <令牌>`。
    ///
    /// 只在 `http_bind` 不是回环地址时**必须**有；本机监听时可选（带了也生效）。
    pub http_token: Option<String>,
    /// 环境变量覆盖监听地址或令牌时，保留原文件里的配对，避免把临时凭据写回。
    #[serde(skip)]
    pub file_http: Option<(String, Option<String>)>,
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
    /// 提示音。缺省不出声。
    pub sound: SoundSettings,
    /// 定时静默（每天的固定时间段不上屏）。
    pub quiet_hours: QuietHours,
    /// 隐私（录屏时脱敏）。
    pub privacy: PrivacySettings,
    /// 开机自启（`SMAppService`；裸二进制注册不上，会静默失败）。
    pub launch_at_login: bool,
    /// 全局热键（默认不注册）。
    pub hotkeys: HotkeySettings,
    /// 升级转发（critical 挂太久没人理就转发出去）。
    pub escalation: EscalationSettings,
    /// 静态入口规则。
    pub ingress: IngressConfig,
    /// 额外放行的 URL scheme（`vscode`、`slack`…）。空 = 只有
    /// http/https/mailto 与 `notch-notify://ack` 能点开。`file` /
    /// `javascript` / `data` 之类永远放行不了（见 `model.rs`）。
    pub allowed_url_schemes: Vec<String>,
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
            http_bind: "127.0.0.1".into(),
            http_token: None,
            file_http: None,
            socket_enabled: true,
            system_notification_mode: SystemNotificationMode::Off,
            focus_mode: FocusMode::Daily,
            source_policies: Default::default(),
            history_days: 0,
            follow_pointer: false,
            check_updates: false,
            history_limit: 50,
            toast: ToastSettings::default(),
            timing: TimingSettings::default(),
            history_window: HistoryWindowSettings::default(),
            theme: ThemeSettings::default(),
            sound: SoundSettings::default(),
            quiet_hours: QuietHours::default(),
            privacy: PrivacySettings::default(),
            launch_at_login: false,
            hotkeys: HotkeySettings::default(),
            escalation: EscalationSettings::default(),
            ingress: IngressConfig::default(),
            allowed_url_schemes: Vec::new(),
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
    pub fn toast_position(&self) -> ToastPosition {
        if self.toast.backend == ToastBackend::Island {
            ToastPosition::TopCenter
        } else {
            self.position
        }
    }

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
        if !path.exists() {
            (config.toast.width, config.toast.margin) = config.toast.backend.mac_layout();
        } else {
            match std::fs::read(path) {
                Ok(bytes) => {
                    match serde_json::from_slice::<serde_json::Value>(&bytes).and_then(|raw| {
                        let legacy = raw.pointer("/toast/style").is_none();
                        let no_size = raw.pointer("/toast/width").is_none()
                            && raw.pointer("/toast/margin").is_none();
                        let mut loaded = serde_json::from_value::<Config>(raw)?;
                        if legacy {
                            loaded.toast.style = ToastStyle::Legacy;
                        } else if no_size && loaded.toast.style == ToastStyle::MacOs {
                            (loaded.toast.width, loaded.toast.margin) =
                                loaded.toast.backend.mac_layout();
                        }
                        Ok(loaded)
                    }) {
                        Ok(loaded) => config.apply_file(loaded),
                        Err(e) => eprintln!("[config] 设置文件解析失败，忽略：{e}"),
                    }
                }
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
        if let Some(raw) = env("NC_TOAST_BACKEND") {
            match raw.trim().to_ascii_lowercase().as_str() {
                "gpui" => self.toast.select_backend(ToastBackend::Gpui),
                "appkit" => self.toast.select_backend(ToastBackend::AppKit),
                "island" => self.toast.select_backend(ToastBackend::Island),
                "window" | "tray" => self.toast.select_backend(ToastBackend::Window),
                _ => {}
            }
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
        let bind = env("NC_HTTP_BIND");
        let token = env("NC_HTTP_TOKEN");
        if (bind.is_some() || token.is_some()) && self.file_http.is_none() {
            self.file_http = Some((self.http_bind.clone(), self.http_token.clone()));
        }
        if let Some(raw) = bind {
            let bind = raw.trim().to_owned();
            if !bind.is_empty() {
                self.http_bind = bind;
            }
        }
        if let Some(raw) = token {
            let token = raw.trim().to_owned();
            // 空串 = 显式清除：出事时用它把令牌拿掉。
            self.http_token = if token.is_empty() { None } else { Some(token) };
        }
        if let Some(raw) = env("NC_ALLOWED_URL_SCHEMES") {
            self.allowed_url_schemes = raw
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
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
        let bytes = if let Some(original) = &self.file_http {
            let mut persisted = self.clone();
            (persisted.http_bind, persisted.http_token) = original.clone();
            serde_json::to_vec_pretty(&persisted)
        } else {
            serde_json::to_vec_pretty(self)
        }
        .map_err(std::io::Error::other)?;
        if path.try_exists()? {
            let old = std::fs::read(path)?;
            if let Ok(raw) = serde_json::from_slice::<serde_json::Value>(&old)
                && (raw.get("schedules").is_some()
                    || raw.pointer("/ingress/hook").is_some()
                    || raw.pointer("/ingress/allowScriptRequests").is_some())
            {
                let backup =
                    path.with_added_extension(format!("before-{}.bak", uuid::Uuid::new_v4()));
                crate::atomic_file::write_atomic(&backup, &old)?;
                eprintln!("[config] 升级前设置已备份到 {}", backup.display());
            }
        }
        crate::atomic_file::write_atomic(path, &bytes)
    }

    /// 把越界值收回合法区间：设置文件是手写的，不能信任。
    pub fn sanitize(self) -> Self {
        let mut toast = self.toast;
        toast.width = finite_clamp(toast.width, 160.0, 1200.0, 382.0);
        toast.margin = finite_clamp(toast.margin, 0.0, 80.0, 8.0);
        toast.corner_inset = finite_clamp(toast.corner_inset, 0.0, 64.0, 12.0);
        toast.shadow_pad = finite_clamp(toast.shadow_pad, 0.0, 64.0, 16.0);
        for profile in &mut toast.profiles {
            if let Some(l) = &mut profile.layout {
                l.width = finite_clamp(l.width, 160., 1200., 356.);
                l.margin = finite_clamp(l.margin, 0., 80., 12.);
                l.lines = l.lines.clamp(1, 20);
                l.inset = finite_clamp(l.inset, 0., 64., 12.);
                l.shadow = finite_clamp(l.shadow, 0., 64., 16.);
            }
            for (field, min, max) in [
                (&mut profile.radius, 0., 48.),
                (&mut profile.font_size, 10., 32.),
                (&mut profile.padding, 6., 32.),
                (&mut profile.opacity, 60., 100.),
            ] {
                *field = field.filter(|n| n.is_finite()).map(|n| n.clamp(min, max));
            }
        }
        toast.body_max_lines = toast.body_max_lines.clamp(1, 20);
        toast.island_radius = toast.island_radius.min(48);
        toast.island_trigger_width = toast.island_trigger_width.clamp(40, 600);
        toast.island_trigger_height = toast.island_trigger_height.clamp(4, 80);
        toast.island_trigger_delay_ms = toast.island_trigger_delay_ms.min(1500);

        let mut timing = self.timing;
        timing.action_hold_seconds =
            finite_clamp_f64(timing.action_hold_seconds, 0.0, 86_400.0, 300.0);
        timing.critical_idle_seconds =
            finite_clamp_f64(timing.critical_idle_seconds, 0.0, 86_400.0, 300.0);
        timing.critical_snooze_seconds =
            finite_clamp_f64(timing.critical_snooze_seconds, 0.0, 86_400.0, 300.0);

        let mut history_window = self.history_window;
        history_window.width = finite_clamp(history_window.width, 280.0, 1600.0, 920.0);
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
            history_days: self.history_days.min(3650),
            history_limit: self.history_limit.clamp(1, 10_000),
            toast,
            timing,
            history_window,
            theme,
            quiet_hours: self.quiet_hours.sanitized(),
            // 真正的过滤（黑名单、上限）在 `model::set_extra_url_schemes`：
            // 那里是唯一的闸，配置只负责把人写的原样带过去。
            allowed_url_schemes: self
                .allowed_url_schemes
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .take(32)
                .collect(),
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

#[cfg(windows)]
pub fn app_support_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("MacDesktopNotify")
}

#[cfg(unix)]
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

    /// 放行的 scheme：文件里写、环境变量里盖，写进文件的原样保留
    /// （黑名单过滤在 `model::set_extra_url_schemes` 那道闸上）。
    #[test]
    fn allowed_url_schemes_come_from_file_and_env() {
        assert!(Config::default().allowed_url_schemes.is_empty());

        let loaded: Config =
            serde_json::from_str(r#"{"allowedUrlSchemes": [" vscode ", "", "slack"]}"#).unwrap();
        assert_eq!(loaded.allowed_url_schemes, [" vscode ", "", "slack"]);
        let sanitized = loaded.sanitize();
        assert_eq!(sanitized.allowed_url_schemes, ["vscode", "slack"]);

        let mut config = Config::default();
        config.apply_env_with(&|name| match name {
            "NC_ALLOWED_URL_SCHEMES" => Some("vscode, slack ,".to_owned()),
            "NC_HTTP_BIND" => Some(" 0.0.0.0 ".to_owned()),
            "NC_HTTP_TOKEN" => Some(" secret ".to_owned()),
            _ => None,
        });
        assert_eq!(config.allowed_url_schemes, ["vscode", "slack"]);
        assert_eq!(config.http_bind, "0.0.0.0");
        assert_eq!(config.http_token.as_deref(), Some("secret"));
        // 空串 = 显式清除。
        config.apply_env_with(&|name| (name == "NC_HTTP_TOKEN").then(String::new));
        assert_eq!(config.http_token, None);
    }

    /// 升级转发：没配 webhook 等于没开；只认 http/https。
    #[test]
    fn escalation_targets_must_be_http_webhooks() {
        use crate::model::Urgency as _Urgency;
        let _ = _Urgency::Low;

        let off = EscalationSettings::default();
        assert_eq!(off.target(), None, "缺省关闭");

        let mut on = EscalationSettings {
            enabled: true,
            webhook: Some("  https://ops.example/hook  ".into()),
            token: Some("  secret  ".into()),
            ..EscalationSettings::default()
        };
        let (webhook, token) = on.target().unwrap();
        assert_eq!(webhook, "https://ops.example/hook");
        assert_eq!(token, Some("secret"));

        on.webhook = None;
        assert_eq!(on.target(), None, "开了但没地址");
        on.webhook = Some("file:///etc/passwd".into());
        assert_eq!(on.target(), None, "file:// 不许转发");
        on.webhook = Some("   ".into());
        assert_eq!(on.target(), None, "空白地址");
    }

    /// 声音：缺省安静；打开后按紧急度挑，组覆盖压过紧急度。
    #[test]
    fn sounds_are_quiet_by_default_and_groups_override_urgency() {
        use crate::model::Urgency;

        let quiet = SoundSettings::default();
        assert!(!quiet.enabled);
        assert_eq!(
            quiet.sound_for(None, Urgency::Critical),
            None,
            "关着就不出声"
        );
        assert_eq!(quiet.sound_for(Some("ci"), Urgency::Normal), None);

        let mut sound = SoundSettings {
            enabled: true,
            ..SoundSettings::default()
        };
        assert_eq!(sound.sound_for(None, Urgency::Critical), Some("Sosumi"));
        assert_eq!(sound.sound_for(None, Urgency::Normal), Some("Ping"));
        assert_eq!(sound.sound_for(None, Urgency::Low), None, "low 缺省无声");
        assert_eq!(
            sound.sound_for(Some("ci"), Urgency::Critical),
            Some("Sosumi")
        );

        sound.groups.insert("ci".into(), "Blow".into());
        assert_eq!(sound.sound_for(Some("ci"), Urgency::Critical), Some("Blow"));
        assert_eq!(
            sound.sound_for(Some("deploy"), Urgency::Normal),
            Some("Ping")
        );
        assert_eq!(sound.sound_for(None, Urgency::Normal), Some("Ping"));

        // 文件里写的就是文件里写的：组名不做归一化，和 group 字段的 trim 规则不同。
        let loaded: Config = serde_json::from_str(
            r#"{"sound":{"enabled":true,"low":"Frog","groups":{"ci":"Blow"}}}"#,
        )
        .unwrap();
        assert!(loaded.sound.enabled);
        assert_eq!(loaded.sound.sound_for(None, Urgency::Low), Some("Frog"));
        assert_eq!(
            loaded.sound.sound_for(Some("ci"), Urgency::Low),
            Some("Blow")
        );
        assert!(SYSTEM_SOUNDS.contains(&"Blow"));
    }

    /// 定时静默：跨午夜的窗口、边界、坏钟点。
    #[test]
    fn quiet_hours_cover_midnight_and_refuse_to_swallow_on_bad_clocks() {
        let off = QuietHours::default();
        assert!(!off.enabled);
        assert!(!off.contains(23 * 60), "没开就不静默");

        let night = QuietHours {
            enabled: true,
            start: "22:00".into(),
            end: "08:00".into(),
        };
        assert!(night.contains(22 * 60), "起点算在内");
        assert!(night.contains(23 * 60 + 30));
        assert!(night.contains(0), "跨午夜");
        assert!(night.contains(7 * 60 + 59));
        assert!(!night.contains(8 * 60), "终点不算");
        assert!(!night.contains(12 * 60));

        let day = QuietHours {
            enabled: true,
            start: "09:00".into(),
            end: "18:00".into(),
        };
        assert!(day.contains(9 * 60) && day.contains(17 * 60 + 59));
        assert!(!day.contains(8 * 60 + 59) && !day.contains(18 * 60));

        // 起点等于终点 = 空窗口：一天都出声，而不是全天静默。
        let empty = QuietHours {
            enabled: true,
            start: "10:00".into(),
            end: "10:00".into(),
        };
        assert!(!empty.contains(10 * 60));

        // 写坏的钟点当没开：宁可出声，别把通知吞了。
        for (start, end) in [("25:00", "08:00"), ("22:00", "八点"), ("", "08:00")] {
            let broken = QuietHours {
                enabled: true,
                start: start.into(),
                end: end.into(),
            };
            assert!(!broken.contains(23 * 60), "{start}/{end} 不该静默");
        }

        // sanitize 把坏钟点收回缺省，面板上至少显示一对看得懂的时间。
        let fixed = QuietHours {
            enabled: true,
            start: "乱写".into(),
            end: "08:00".into(),
        }
        .sanitized();
        assert_eq!(fixed.start, "22:00");
        assert_eq!(fixed.end, "08:00");
    }

    #[test]
    fn island_preserves_preferred_position_and_custom_width() {
        let mut config = Config {
            position: ToastPosition::BottomLeft,
            ..Default::default()
        };
        config.toast.width = 420.;
        config.apply_env_with(&|key| (key == "NC_TOAST_BACKEND").then(|| "island".into()));
        assert!(config.toast.backend.uses_appkit());
        assert_eq!(config.toast_position(), ToastPosition::TopCenter);
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["toast"]["backend"], "island");
        let mut restored: Config = serde_json::from_value(saved).unwrap();
        restored.toast.select_backend(ToastBackend::AppKit);
        assert_eq!(restored.toast_position(), ToastPosition::BottomLeft);
        assert_eq!(restored.toast.width, 420.);
    }

    #[test]
    fn toast_backend_defaults_to_appkit_and_reads_legacy_values() {
        let mut config: Config = serde_json::from_str(r#"{"toast":{"width":356}}"#).unwrap();
        assert_eq!(config.toast.backend, ToastBackend::AppKit);
        config.apply_env_with(&|k| (k == "NC_TOAST_BACKEND").then(|| "gpui".into()));
        assert_eq!(config.toast.backend, ToastBackend::Gpui);
        config.apply_env_with(&|key| (key == "NC_TOAST_BACKEND").then(|| "AppKit".into()));
        assert_eq!(config.toast.backend, ToastBackend::AppKit);
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["toast"]["backend"], "appkit");
        config.apply_env_with(&|key| (key == "NC_TOAST_BACKEND").then(|| "other".into()));
        assert_eq!(config.toast.backend, ToastBackend::AppKit);
    }

    #[test]
    fn tray_window_backend_round_trips_and_keeps_banner_layout() {
        let mut config: Config =
            serde_json::from_str(r#"{"toast":{"width":343,"margin":17}}"#).unwrap();
        config.apply_env_with(&|key| (key == "NC_TOAST_BACKEND").then(|| "window".into()));
        assert_eq!(config.toast.backend, ToastBackend::Window);
        assert!(config.toast.backend.uses_appkit());
        assert_eq!(config.toast_position(), ToastPosition::TopRight);
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["toast"]["backend"], "window");
        let mut restored: Config = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.toast.backend, ToastBackend::Window);
        assert_eq!((restored.toast.width, restored.toast.margin), (343., 17.));
        restored.toast.select_backend(ToastBackend::AppKit);
        assert_eq!((restored.toast.width, restored.toast.margin), (343., 17.));
        config.apply_env_with(&|key| (key == "NC_TOAST_BACKEND").then(|| "tray".into()));
        assert_eq!(config.toast.backend, ToastBackend::Window);
    }

    #[test]
    fn old_files_preserve_custom_theme_and_new_files_start_with_mac_style() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let fresh = Config::load_with(&path, &|_| None);
        assert_eq!(fresh.toast.style, ToastStyle::MacOs);
        assert_eq!(fresh.toast.width, 343.);
        let mut native = Config::load_with(&path, &|k| {
            (k == "NC_TOAST_BACKEND").then(|| "appkit".into())
        });
        assert_eq!((native.toast.width, native.toast.margin), (343., 17.));
        native.toast.select_backend(ToastBackend::Island);
        assert_eq!((native.toast.width, native.toast.margin), (540., 8.));
        native.toast.select_backend(ToastBackend::Gpui);
        assert_eq!(native.toast.width, 356.);
        native.toast.width = 411.;
        native.toast.select_backend(ToastBackend::AppKit);
        assert_eq!((native.toast.width, native.toast.margin), (411., 16.));
        std::fs::write(
            &path,
            r##"{"toast":{"width":404},"theme":{"colors":{"popover":"#110022"}}}"##,
        )
        .unwrap();
        let old = Config::load_with(&path, &|_| None);
        assert_eq!(old.toast.style, ToastStyle::Legacy);
        assert_eq!(old.toast.width, 404.);
        assert_eq!(old.theme.colors.popover.as_deref(), Some("#110022"));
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
    fn island_trigger_settings_are_bounded_and_backward_compatible() {
        let old: ToastSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.island_radius, 32);
        assert_eq!(old.island_trigger_width, 240);
        assert_eq!(old.island_trigger_height, 28);
        assert_eq!(old.island_trigger_delay_ms, 250);
        let config = serde_json::from_str::<Config>(
            r#"{"toast":{
            "islandRadius":72,"islandTriggerWidth":10,"islandTriggerHeight":200,"islandTriggerDelayMs":3000}}"#,
        )
        .unwrap()
        .sanitize();
        assert_eq!(config.toast.island_radius, 48);
        assert_eq!(config.toast.island_trigger_width, 40);
        assert_eq!(config.toast.island_trigger_height, 80);
        assert_eq!(config.toast.island_trigger_delay_ms, 1500);
        let saved = serde_json::to_string(&config.toast).unwrap();
        assert_eq!(
            serde_json::from_str::<ToastSettings>(&saved).unwrap(),
            config.toast
        );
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

    #[test]
    fn retired_settings_are_backed_up_once_before_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let old = br#"{"schedules":[{"script":"ci"}],"ingress":{"hook":"filter","allowScriptRequests":false,"rules":[{"name":"quiet","match":{},"action":{"action":"drop"}}]}}"#;
        std::fs::write(&path, old).unwrap();
        let config = Config::load_with(&path, &|_| None);
        assert_eq!(config.ingress.rules.len(), 1);
        config.save_to(&path).unwrap();
        config.save_to(&path).unwrap();
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p != &path)
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(&backups[0]).unwrap(), old);
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(raw.get("schedules").is_none() && raw.pointer("/ingress/hook").is_none());
        assert_eq!(raw["ingress"]["rules"][0]["name"], "quiet");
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
            http_bind: "127.0.0.1".into(),
            http_token: None,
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
    fn temporary_listener_credentials_are_not_saved() {
        let path = std::env::temp_dir().join(format!("nc-token-{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&path, r#"{"httpToken":"original"}"#).unwrap();
        let config = Config::load_with(&path, &|name| match name {
            "NC_HTTP_BIND" => Some("0.0.0.0".into()),
            "NC_HTTP_TOKEN" => Some("temporary".into()),
            _ => None,
        });
        assert_eq!(config.http_token.as_deref(), Some("temporary"));
        config.save_to(&path).unwrap();
        let original = Config::load_with(&path, &|_| None);
        assert_eq!(original.http_token.as_deref(), Some("original"));
        assert_eq!(original.http_bind, "127.0.0.1");
        std::fs::remove_file(path).unwrap();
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
