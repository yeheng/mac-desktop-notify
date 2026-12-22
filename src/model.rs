//! 通知数据模型：`CardPayload`（一条消息）+ `NotificationAction`（一个操作按钮）。
//!
//! 与 Swift `CardPayload.swift` / `HistoryItemDTO` 逐字段对应；wire 形状
//! （HTTP/WS/history 文件）保持扁平且 Swift/Tauri 版兼容：动作是
//! `{"label","url"|"script"|"callback","wantsComment","args"}`，callback 动作
//! 另可带 `"options"`（下拉列表：用户挑一项，挑选结果回传给发送方）。

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

/// Wire: `"low" | "normal" | "critical"`。无法识别的值回落 Normal
/// （Swift `UrgencyLevel(rawValue:) ?? .normal`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw {
            Some("low") => Self::Low,
            Some("critical") => Self::Critical,
            _ => Self::Normal,
        }
    }

    /// wire 名（`/v1/history` 的 `urgency` 字段）。
    pub fn label(self) -> &'static str {
        match self {
            Urgency::Low => "low",
            Urgency::Normal => "normal",
            Urgency::Critical => "critical",
        }
    }
}

/// push 的 `island` 字段：发送方驱动的状态行。每字段可选；全部归一为空的
/// 岛会变成 None，因此存储值总带着至少一点内容。progress 有限且钳到 0…1。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
}

/// 动作按钮的视觉语义。缺省用描边按钮，`primary` 强调主操作，`danger` 警示破坏性操作。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionStyle {
    #[default]
    Default,
    Primary,
    Danger,
}

impl ActionStyle {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("primary") => Self::Primary,
            Some("danger") | Some("destructive") => Self::Danger,
            _ => Self::Default,
        }
    }

    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }
}

/// 动作投递状态。同步动作（URL / ack）落盘即 `Done`；异步动作（callback / script）
/// 先标 `Pending`，成功转 `Done`，失败保留原因供历史展示和一键重试。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum DeliveryState {
    Done,
    Pending,
    Failed { reason: String },
}

fn default_delivery_done() -> DeliveryState {
    DeliveryState::Done
}

/// 用户的一次决策：点了第几个动作、挑了什么、写了什么批注、什么时候点的。
/// 执行、落盘、重试都传它；重试时原样再传入——发送方按
/// (notificationID, decidedAt) 认得出这是同一次决策的重发。
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub action: usize,
    pub comment: Option<String>,
    pub option: Option<ActionOption>,
    pub decided_at: f64,
}

/// 用户对一条通知做出的最终决策。落进 `CardPayload` 并随历史持久化，
/// 既让历史面板看得见“当初点了什么、送没送到”，也让失败的 callback 能原样重试。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResolution {
    pub action_index: usize,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<ActionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub decided_at: f64,
    #[serde(default = "default_delivery_done")]
    pub delivery: DeliveryState,
}

impl ActionResolution {
    /// 把一次决策连同它的投递状态记下来。
    pub fn recorded(decision: Decision, label: String, delivery: DeliveryState) -> Self {
        Self {
            action_index: decision.action,
            label,
            option: decision.option,
            comment: decision.comment,
            decided_at: decision.decided_at,
            delivery,
        }
    }

    /// 这条记录对应的决策，重试时原样交回执行。
    pub fn decision(&self) -> Decision {
        Decision {
            action: self.action_index,
            comment: self.comment.clone(),
            option: self.option.clone(),
            decided_at: self.decided_at,
        }
    }
}

/// url / script / callback / focus / reply——用枚举让互斥不可表示，而不是一条
/// 每个读者都要记住的运行时规则。
#[derive(Clone, Debug, PartialEq)]
pub enum ActionKind {
    /// `open_url` 打开；`notch-notify://ack` URL 还会写回执文件。
    Url { url: String },
    /// scripts 目录里的用户脚本（`input.args` 随行）。点了就在后台跑
    /// 脚本钩子（`src/script.rs`）。
    Script { name: String, args: Option<Value> },
    /// App 自己 POST 决策到发送方端点。
    Callback { url: String },
    /// 把来源应用切到前台（bundle id）。不是决策：没有东西要回传。
    FocusApp { bundle_id: String },
    /// 纯回答：什么都不执行，只把这次决策记下来并答复等着的 `/v1/ask`
    /// （或 WS 的 `ask`）。发起方就守在连接另一头，不需要回传通道。
    Reply,
}

impl ActionKind {
    /// 这个动作是不是一次要回报给发送方的**决策**：callback、脚本钩子、
    /// ack 回执、纯回答都有回传通道；普通 http/mailto 链接与切应用只是
    /// 「去做一件事」。
    ///
    /// 同一个谓词管三件事：下拉选项只挂在决策上（选择得有地方送回去）、
    /// 只有决策写进历史的 `resolution`、决策送达后按钮才不再画（防重放）。
    pub fn is_decision(&self) -> bool {
        match self {
            Self::Callback { .. } | Self::Script { .. } | Self::Reply => true,
            Self::Url { url } => crate::url_ingress::parse_ack(url).is_some(),
            Self::FocusApp { .. } => false,
        }
    }
}

/// bundle id 的形状：字母数字与 `.-_`，≤ 128 字。够松（各家命名不一），
/// 也够紧（它只被交给 AppKit 查表，不会拼进别的字符串）。
pub fn valid_bundle_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// 卡片离屏的原因。`/v1/ask` 用它告诉发起方「没等到决策」，WS 的
/// `dismissed` 帧也带它。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DismissReason {
    /// 寿命到点（含 critical 老化后的倒计时走完）。
    TimedOut,
    /// 用户关掉了卡片，或点了卡片本体。
    Closed,
    /// 用户点了某个动作，卡片随动作退役。
    Action,
    /// 被同组的新通知顶替。
    Replaced,
    /// `clear`（全部或某组）清掉的。
    Cleared,
    /// 从历史里删掉了。
    Deleted,
}

impl DismissReason {
    /// wire 名。
    pub fn label(self) -> &'static str {
        match self {
            Self::TimedOut => "timeout",
            Self::Closed => "closed",
            Self::Action => "action",
            Self::Replaced => "replaced",
            Self::Cleared => "cleared",
            Self::Deleted => "deleted",
        }
    }

    /// 这次离屏算不算「用户看过了」：关掉和点动作算，其余不算。
    pub fn marks_read(self) -> bool {
        matches!(self, Self::Closed | Self::Action)
    }
}

/// 推送去向：displayed = 上屏展示；withheld = 静默闸门拦下只入历史
/// （Swift PushOutcome）；dropped = 入口规则或钩子把它丢了，连历史都没进。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Displayed,
    Withheld,
    Dropped,
}

impl PushOutcome {
    /// wire 名（Swift PushOutcome.label）。
    pub fn label(self) -> &'static str {
        match self {
            PushOutcome::Displayed => "displayed",
            PushOutcome::Withheld => "withheld",
            PushOutcome::Dropped => "dropped",
        }
    }
}

/// 卡片上的一个可点按钮。`wants_comment` 要求在点火前先要一行文字：
/// Url 来自 ack URL 解析，其余来自 `input` 标志（Swift normalizedActions）。
///
/// `options` 是这个按钮的下拉列表：用户挑一项，挑选结果跟着动作一起回传
/// 给发送方。只有决策类动作（见 [`ActionKind::is_decision`]）保留它。
#[derive(Clone, Debug, PartialEq)]
pub struct NotificationAction {
    pub label: String,
    pub kind: ActionKind,
    pub wants_comment: bool,
    pub options: Vec<ActionOption>,
    pub style: ActionStyle,
}

/// 动作下拉列表里的一项。`value` 是回传给发送方的值，缺省与 `label` 相同。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionOption {
    /// 显示给用户看的文字。
    pub label: String,
    /// 回传给发送方的值。
    #[serde(default)]
    pub value: String,
}

/// 动作的扁平 wire / history 形状。只有这个结构和两个转换 impl 知道 JSON 布局。
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ActionWire {
    #[serde(default)]
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback: Option<String>,
    #[serde(default)]
    wants_comment: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    options: Option<Vec<ActionOptionWire>>,
    #[serde(default, skip_serializing_if = "ActionStyle::is_default")]
    style: ActionStyle,
    /// 切到前台的应用：`"focus": "com.apple.Terminal"`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    focus: Option<String>,
    /// 纯回答动作：`"reply": true`。只有 true（或非零整数）才算——只有 label 的条目仍然丢掉。
    /// 读快照时宽容：类型不对只当没有，不能让整个 history.json 变成「无法解析」。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_flag"
    )]
    reply: Option<bool>,
}

/// 布尔开关的宽容解码：真/假、非零整数都认，其余（含字符串）当假。
fn lenient_flag<'de, D: Deserializer<'de>>(de: D) -> Result<Option<bool>, D::Error> {
    let value = Option::<Value>::deserialize(de)?;
    Ok(value.map(|v| {
        v.as_bool()
            .unwrap_or_else(|| v.as_i64().is_some_and(|n| n != 0))
    }))
}

/// 选项的 wire 形状：`value` 缺省时与 `label` 相同。
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ActionOptionWire {
    #[serde(default)]
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<String>,
}

impl From<ActionOption> for ActionOptionWire {
    fn from(option: ActionOption) -> Self {
        Self {
            label: option.label,
            value: Some(option.value),
        }
    }
}

impl From<ActionOptionWire> for ActionOption {
    fn from(wire: ActionOptionWire) -> Self {
        let label = wire.label;
        let value = wire
            .value
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| label.clone());
        Self { label, value }
    }
}

impl From<&NotificationAction> for ActionWire {
    fn from(action: &NotificationAction) -> Self {
        let mut wire = ActionWire {
            label: action.label.clone(),
            wants_comment: action.wants_comment,
            style: action.style,
            ..Default::default()
        };
        match &action.kind {
            ActionKind::Url { url } => wire.url = Some(url.clone()),
            ActionKind::Script { name, args } => {
                wire.script = Some(name.clone());
                wire.args = args.clone();
            }
            ActionKind::Callback { url } => wire.callback = Some(url.clone()),
            ActionKind::FocusApp { bundle_id } => wire.focus = Some(bundle_id.clone()),
            ActionKind::Reply => wire.reply = Some(true),
        }
        if !action.options.is_empty() {
            wire.options = Some(
                action
                    .options
                    .iter()
                    .cloned()
                    .map(ActionOptionWire::from)
                    .collect(),
            );
        }
        wire
    }
}

/// wire → model。没有 kind 的条目在枚举里没有表示，history 解码只丢这一个
/// 按钮，不牵连整份快照（Swift `CardPayload` 宽容解码先例）。
impl TryFrom<ActionWire> for NotificationAction {
    type Error = ();

    fn try_from(wire: ActionWire) -> Result<Self, ()> {
        let kind = if let Some(name) = wire.script.filter(|s| valid_script(s)) {
            ActionKind::Script {
                name,
                args: wire.args.filter(|v| !v.is_null()),
            }
        } else if let Some(url) = wire
            .callback
            .filter(|s| url::Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https")))
        {
            ActionKind::Callback { url }
        } else if let Some(url) = wire.url.filter(|s| valid_action_url(s)) {
            ActionKind::Url { url }
        } else if let Some(bundle_id) = wire.focus.filter(|s| valid_bundle_id(s)) {
            ActionKind::FocusApp { bundle_id }
        } else if wire.reply == Some(true) {
            ActionKind::Reply
        } else {
            return Err(());
        };
        // 选项只挂在决策上（callback / script / ack URL / 纯回答）：普通网页
        // 链接带不回去，留着只会让用户以为挑了有用。
        let options = if kind.is_decision() {
            wire.options
                .unwrap_or_default()
                .into_iter()
                .map(ActionOption::from)
                .filter(|option| !option.label.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        Ok(NotificationAction {
            label: wire.label,
            kind,
            wants_comment: wire.wants_comment,
            options,
            style: wire.style,
        })
    }
}

impl Serialize for NotificationAction {
    fn serialize<S: Serializer>(&self, se: S) -> Result<S::Ok, S::Error> {
        ActionWire::from(self).serialize(se)
    }
}

fn de_actions<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<NotificationAction>, D::Error> {
    Ok(Vec::<ActionWire>::deserialize(de)?
        .into_iter()
        .filter_map(|wire| wire.try_into().ok())
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

impl TaskState {
    pub fn active(self) -> bool {
        matches!(self, Self::Running | Self::Interrupted)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "进行中",
            Self::Succeeded => "成功",
            Self::Failed => "失败",
            Self::Cancelled => "已取消",
            Self::Interrupted => "状态待确认",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardPayload {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body_markdown: String,
    #[serde(default)]
    pub urgency: Urgency,
    #[serde(default)]
    pub timeout: Option<f64>,
    #[serde(default = "now_secs")]
    pub timestamp: f64,
    #[serde(default, deserialize_with = "de_actions")]
    pub actions: Vec<NotificationAction>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_state: Option<TaskState>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<f64>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub click_url: Option<String>,
    #[serde(default)]
    pub island: Option<StatusLine>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default = "one")]
    pub occurrences: usize,
    #[serde(default)]
    pub native: Option<bool>,
    /// 静默闸门拦下、只入历史。旧快照缺这个字段时是 false。
    #[serde(default)]
    pub withheld: bool,
    /// 历史面板置顶标记，不进发送方推送协议。
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// 用户执行过某动作后的决策结果与投递状态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ActionResolution>,
    /// 这张卡是哪条决策的失败诊断（卡片上的「重试」指向它）。只由中心写入：
    /// 推送入口不认这个字段，发送方伪造不了。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<Uuid>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// `/v1/live/{group}` 的补丁：只含能在屏上原地改的字段。`None` = 不动这个字段。
///
/// 刻意不含 `urgency` / `timeout` / `group`：那些决定这张卡是谁、还能活多久，
/// 原地改会把它变成另一条通知。`island` 传 `{}` 归一后即空，等于清掉状态行。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LivePatch {
    pub task_state: Option<TaskState>,
    pub task_only: bool,
    pub title: Option<String>,
    pub body: Option<String>,
    pub island: Option<Option<StatusLine>>,
    pub actions: Option<Vec<NotificationAction>>,
}

impl LivePatch {
    pub fn is_empty(&self) -> bool {
        self.task_state.is_none()
            && self.title.is_none()
            && self.body.is_none()
            && self.island.is_none()
            && self.actions.is_none()
    }

    /// 应用内容或任务状态补丁，保留已读、置顶和决策记录。
    pub fn apply(&self, item: &mut CardPayload) {
        if let Some(state) = self.task_state {
            item.task_state = Some(state);
            if !state.active() {
                item.island = None;
                item.remind_at = None;
                item.timestamp = now_secs();
                if state == TaskState::Failed {
                    item.urgency = Urgency::Critical;
                }
            }
        }
        if let Some(title) = &self.title {
            item.title = title.clone();
        }
        if let Some(body) = &self.body {
            item.body_markdown = body.clone();
        }
        if let Some(island) = &self.island {
            item.island = island.clone();
        }
        if let Some(actions) = &self.actions {
            item.actions = actions.clone();
        }
    }
}

fn one() -> usize {
    1
}

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

impl CardPayload {
    pub fn replace_key(&self) -> Option<&str> {
        if self.task_state.is_some() || self.remind_at.is_some() {
            None
        } else {
            self.grouping_key()
        }
    }

    /// Swift `CardPayload.groupingKey`：非空 trim 后的组，空白组永不折叠。
    pub fn grouping_key(&self) -> Option<&str> {
        self.group
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
    }

    /// 测试与演示用的最小合法消息。
    pub fn minimal(title: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            body_markdown: String::new(),
            urgency: Urgency::Normal,
            timeout: None,
            timestamp: now_secs(),
            actions: Vec::new(),
            group: None,
            source: None,
            task_state: None,
            sensitive: false,
            remind_at: None,
            tags: Vec::new(),
            read: false,
            click_url: None,
            island: None,
            script: None,
            occurrences: 1,
            native: None,
            withheld: false,
            pinned: false,
            resolution: None,
            retry_of: None,
        }
    }
}

pub fn truncate(text: &str, limit: usize) -> String {
    text.graphemes(true).take(limit).collect()
}

pub fn valid_script(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// 永远不放行的 scheme：不管设置里写了什么。`file://` 能直接启动本地应用，
/// `javascript:` / `data:` 能往浏览器里灌内容，都不该由一条通知决定。
const NEVER_OPENABLE: [&str; 5] = ["file", "javascript", "data", "vbscript", "about"];

/// 额外放行的 URL scheme（`vscode`、`slack`…）。进程级策略：校验闸与历史
/// 解码必须认同一份，否则落盘的按钮读回来就没了。
static EXTRA_URL_SCHEMES: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// 写入白名单。自带过滤：小写、去尾部冒号、丢弃空项与黑名单，上限 16 个。
pub fn set_extra_url_schemes(schemes: Vec<String>) {
    let cleaned: Vec<String> = schemes
        .into_iter()
        .map(|s| s.trim().trim_end_matches(':').to_ascii_lowercase())
        .filter(|s| !s.is_empty() && !NEVER_OPENABLE.contains(&s.as_str()))
        .take(16)
        .collect();
    *EXTRA_URL_SCHEMES.write().unwrap_or_else(|e| e.into_inner()) = cleaned;
}

fn extra_scheme_ok(s: &str) -> bool {
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    let scheme = url.scheme().to_ascii_lowercase();
    EXTRA_URL_SCHEMES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&scheme)
}

/// 能交给系统打开的链接：http/https/mailto，加上用户在设置里放行的 scheme。
///
/// `Url::parse` 什么都能过（`file://`、`javascript:` 也是合法 URL），
/// 但 `open_url` 会把它交给默认处理器——`file:///…/某.app` 是能直接把
/// 应用启动起来的。默认只该打开网页和邮件；别的 scheme 得用户自己放行。
pub fn valid_open_url(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
        || extra_scheme_ok(s)
}

/// 动作上的链接：能打开的那些，加上 `notch-notify://ack`（回执按钮——
/// 点它写回执文件，不是打开链接）。
pub fn valid_action_url(s: &str) -> bool {
    if valid_open_url(s) {
        return true;
    }
    url::Url::parse(s).is_ok_and(|u| {
        u.scheme().eq_ignore_ascii_case("notch-notify")
            && u.host_str().is_some_and(|h| h.eq_ignore_ascii_case("ack"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shape_round_trips_through_history() {
        let mut item = CardPayload {
            id: Uuid::new_v4(),
            title: "x".into(),
            body_markdown: "b".into(),
            urgency: Urgency::Critical,
            timeout: Some(3.0),
            timestamp: now_secs(),
            actions: vec![
                NotificationAction {
                    label: "run".into(),
                    kind: ActionKind::Script {
                        name: "ci".into(),
                        args: Some(serde_json::json!({"env": "prod"})),
                    },
                    wants_comment: true,
                    options: Vec::new(),
                    style: ActionStyle::Danger,
                },
                NotificationAction {
                    label: "webhook".into(),
                    kind: ActionKind::Callback {
                        url: "https://c.example".into(),
                    },
                    wants_comment: false,
                    options: Vec::new(),
                    style: ActionStyle::Default,
                },
                NotificationAction {
                    label: "deploy".into(),
                    kind: ActionKind::Callback {
                        url: "https://c.example/deploy".into(),
                    },
                    wants_comment: false,
                    options: vec![ActionOption {
                        label: "生产".into(),
                        value: "prod".into(),
                    }],
                    style: ActionStyle::Primary,
                },
            ],
            group: Some("g".into()),
            source: None,
            task_state: None,
            sensitive: false,
            remind_at: None,
            tags: vec!["ci".into()],
            read: true,
            click_url: Some("https://x.example".into()),
            island: Some(StatusLine {
                text: Some("deploying".into()),
                icon: None,
                progress: Some(0.5),
            }),
            script: None,
            occurrences: 2,
            native: None,
            withheld: true,
            pinned: true,
            resolution: Some(ActionResolution {
                action_index: 2,
                label: "deploy".into(),
                option: Some(ActionOption {
                    label: "生产".into(),
                    value: "prod".into(),
                }),
                comment: Some("已回归".into()),
                decided_at: 1_700_000_000.0,
                delivery: DeliveryState::Failed {
                    reason: "HTTP 502".into(),
                },
            }),
            retry_of: Some(Uuid::nil()),
        };
        let bytes = serde_json::to_vec(&vec![item.clone()]).unwrap();
        let loaded: Vec<CardPayload> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded[0].actions, item.actions);
        assert_eq!(loaded[0].island, item.island);
        assert_eq!(loaded[0].urgency, Urgency::Critical);
        assert!(loaded[0].read);
        assert_eq!(loaded[0].occurrences, 2);
        assert!(loaded[0].withheld);
        assert!(loaded[0].pinned);
        assert_eq!(loaded[0].resolution, item.resolution);
        assert_eq!(loaded[0].actions[2].options[0].value, "prod");
        assert_eq!(loaded[0].actions[0].style, ActionStyle::Danger);
        assert_eq!(loaded[0].actions[2].style, ActionStyle::Primary);

        // wire 形状是 README 里写明的契约：投递状态是带 `state` 标签的对象，
        // 三种状态同一个形状，失败的多一个 reason。
        assert_eq!(
            serde_json::to_value(&item.resolution).unwrap(),
            serde_json::json!({
                "actionIndex": 2,
                "label": "deploy",
                "option": {"label": "生产", "value": "prod"},
                "comment": "已回归",
                "decidedAt": 1_700_000_000.0,
                "delivery": {"state": "failed", "reason": "HTTP 502"},
            })
        );
        assert_eq!(
            serde_json::to_value(DeliveryState::Done).unwrap(),
            serde_json::json!({"state": "done"})
        );
        assert_eq!(
            serde_json::to_value(DeliveryState::Pending).unwrap(),
            serde_json::json!({"state": "pending"})
        );

        // 宽容解码：缺字段的旧快照照常加载，kindless 按钮只丢自己。
        item.read = false;
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            br#"[{"title":"old","actions":[{"label":"dead"},{"label":"live","url":"https://x.example"}]}]"#,
        )
        .unwrap();
        assert_eq!(loaded[0].actions.len(), 1);
        assert_eq!(loaded[0].actions[0].label, "live");
        assert_eq!(loaded[0].actions[0].style, ActionStyle::Default);
        assert!(!loaded[0].withheld, "旧快照没有 withheld，不能变成未上屏");
        assert!(!loaded[0].pinned);
        assert!(loaded[0].resolution.is_none());
        assert!(loaded[0].retry_of.is_none());

        // 没做过决策 / 不是诊断卡的条目不写出这两个键，旧快照与新快照互不惊扰。
        let bytes = serde_json::to_vec(&CardPayload::minimal("plain")).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(
            !text.contains("resolution") && !text.contains("retryOf") && !text.contains("pinned")
        );
    }

    #[test]
    fn options_survive_only_on_returnable_actions() {
        // callback / script / ack URL 都带得动选项：选择能送回去。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            r#"[{"title":"t","actions":[
                {"label":"deploy","callback":"https://c.example","options":[
                    {"label":"预发","value":"staging"},{"label":"生产"}
                ]},
                {"label":"run","script":"ci","options":[{"label":"快速","value":"fast"}]},
                {"label":"approve","url":"notch-notify://ack?token=t1","options":[{"label":"是","value":"yes"}]}
            ]}]"#
                .as_bytes(),
        )
        .unwrap();
        let options = &loaded[0].actions[0].options;
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].label, "预发");
        assert_eq!(options[0].value, "staging");
        assert_eq!(options[1].label, "生产");
        assert_eq!(options[1].value, "生产", "value 缺省与 label 相同");
        assert_eq!(loaded[0].actions[1].options.len(), 1);
        assert_eq!(loaded[0].actions[1].options[0].value, "fast");
        assert_eq!(loaded[0].actions[2].options.len(), 1);
        assert_eq!(loaded[0].actions[2].options[0].value, "yes");

        // 普通网页 url 动作没有回传的通道，选项丢掉——留着只会骗用户。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            br#"[{"title":"t","actions":[
                {"label":"open","url":"https://u.example","options":[{"label":"x"}]}
            ]}]"#,
        )
        .unwrap();
        assert!(loaded[0].actions[0].options.is_empty());
    }

    #[test]
    fn reply_actions_round_trip_and_stay_explicit() {
        // 纯回答是决策：选项带得动，落盘再读回来还是它。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            r#"[{"title":"t","actions":[
                {"label":"批准","reply":true,"options":[{"label":"生产","value":"prod"}]}
            ]}]"#
                .as_bytes(),
        )
        .unwrap();
        let action = &loaded[0].actions[0];
        assert_eq!(action.kind, ActionKind::Reply);
        assert_eq!(action.options.len(), 1);
        assert!(action.kind.is_decision());

        let bytes = serde_json::to_vec(&loaded).unwrap();
        let again: Vec<CardPayload> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(again[0].actions, loaded[0].actions, "历史快照里原样回来");
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains(r#""reply":true"#), "wire 上写明是纯回答");

        // 只有 label、或者 reply 不是 true：照旧丢掉，不猜。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            br#"[{"title":"t","actions":[
                {"label":"a","reply":false},
                {"label":"b"},
                {"label":"c","reply":"yes"}
            ]}]"#,
        )
        .unwrap();
        assert!(loaded[0].actions.is_empty());
    }

    #[test]
    fn focus_actions_round_trip_through_history() {
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            r#"[{"title":"t","actions":[{"label":"回到终端","focus":"com.apple.Terminal"}]}]"#
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(
            loaded[0].actions[0].kind,
            ActionKind::FocusApp {
                bundle_id: "com.apple.Terminal".into()
            }
        );
        let bytes = serde_json::to_vec(&loaded).unwrap();
        let again: Vec<CardPayload> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(again[0].actions, loaded[0].actions);
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains(r#""focus":"com.apple.Terminal""#)
        );

        // 形状不对的 bundle id 只丢这一个按钮，不牵连整份快照。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            br#"[{"title":"t","actions":[{"label":"a","focus":"x; rm -rf /"},{"label":"b","focus":"com.apple.Terminal"}]}]"#,
        )
        .unwrap();
        assert_eq!(loaded[0].actions.len(), 1);
        assert_eq!(loaded[0].actions[0].label, "b");
    }

    #[test]
    fn a_live_patch_touches_only_what_it_names() {
        let mut item = CardPayload::minimal("构建中");
        item.island = Some(StatusLine {
            text: Some("30%".into()),
            icon: None,
            progress: Some(0.3),
        });
        item.actions = vec![NotificationAction {
            label: "打开".into(),
            kind: ActionKind::Url {
                url: "https://u.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }];
        item.pinned = true;

        let progress = LivePatch {
            island: Some(Some(StatusLine {
                text: Some("60%".into()),
                icon: None,
                progress: Some(0.6),
            })),
            ..LivePatch::default()
        };
        assert!(!progress.is_empty());
        progress.apply(&mut item);
        assert_eq!(item.island.as_ref().unwrap().progress, Some(0.6));
        assert_eq!(item.title, "构建中", "没点名的字段不动");
        assert_eq!(item.actions.len(), 1);
        assert!(item.pinned, "置顶这种用户标记更不能碰");

        let cleared = LivePatch {
            island: Some(None),
            ..LivePatch::default()
        };
        cleared.apply(&mut item);
        assert!(item.island.is_none(), "Some(None) = 清掉状态行");

        let text = LivePatch {
            body: Some("日志尾部".into()),
            ..LivePatch::default()
        };
        text.apply(&mut item);
        assert_eq!(item.body_markdown, "日志尾部");
        assert!(LivePatch::default().is_empty());
    }

    #[test]
    fn grouping_key_trims_and_rejects_blank() {
        let mut item = CardPayload::minimal("t");
        item.group = Some("  build  ".into());
        assert_eq!(item.grouping_key(), Some("build"));
        item.group = Some("   ".into());
        assert_eq!(item.grouping_key(), None);
    }
}
