//! 通知数据模型：`CardPayload`（一条消息）+ `NotificationAction`（一个操作按钮）。
//!
//! 与 Swift `CardPayload.swift` / `HistoryItemDTO` 逐字段对应；wire 形状
//! （HTTP/WS/history 文件）保持扁平且 Swift/Tauri 版兼容：动作是
//! `{"label","url"|"script"|"callback","wantsComment","args"}`，callback 动作
//! 另可带 `"options"`（下拉列表：用户挑一项，挑选结果回传给发送方）。

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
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

/// url / script / callback 三选一——用枚举让 XOR 不可表示，而不是一条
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
}

/// 推送去向：displayed = 上屏展示；withheld = 静默闸门拦下只入历史
/// （Swift PushOutcome）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Displayed,
    Withheld,
}

impl PushOutcome {
    /// wire 名（Swift PushOutcome.label）。
    pub fn label(self) -> &'static str {
        match self {
            PushOutcome::Displayed => "displayed",
            PushOutcome::Withheld => "withheld",
        }
    }
}

/// 卡片上的一个可点按钮。`wants_comment` 要求在点火前先要一行文字：
/// Url 来自 ack URL 解析，其余来自 `input` 标志（Swift normalizedActions）。
///
/// `options` 是这个按钮的下拉列表：用户挑一项，挑选结果跟着动作一起回传
/// 给发送方。只有 callback 动作带得动它——别的 kind 没有回传的通道。
#[derive(Clone, Debug, PartialEq)]
pub struct NotificationAction {
    pub label: String,
    pub kind: ActionKind,
    pub wants_comment: bool,
    pub options: Vec<ActionOption>,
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
            ..Default::default()
        };
        match &action.kind {
            ActionKind::Url { url } => wire.url = Some(url.clone()),
            ActionKind::Script { name, args } => {
                wire.script = Some(name.clone());
                wire.args = args.clone();
            }
            ActionKind::Callback { url } => wire.callback = Some(url.clone()),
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
        } else {
            return Err(());
        };
        // 选项只有 callback 带得回去：别的 kind 没有把选择送回去的通道，
        // 留着它们只会让用户以为挑了有用。
        let options = match &kind {
            ActionKind::Callback { .. } => wire
                .options
                .unwrap_or_default()
                .into_iter()
                .map(ActionOption::from)
                .filter(|option| !option.label.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        Ok(NotificationAction {
            label: wire.label,
            kind,
            wants_comment: wire.wants_comment,
            options,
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

/// 一条消息。`read` 与 `withheld` 都不是推送字段。
/// `read` 只服务于历史；`withheld` 由中心在静默闸门之后写入，
/// 发送方 JSON 里的同名字段会被入口清掉。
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
            tags: Vec::new(),
            read: false,
            click_url: None,
            island: None,
            script: None,
            occurrences: 1,
            native: None,
            withheld: false,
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

/// 能交给系统打开的链接：只有 http/https/mailto。
///
/// `Url::parse` 什么都能过（`file://`、`javascript:` 也是合法 URL），
/// 但 `open_url` 会把它交给默认处理器——`file:///…/某.app` 是能直接把
/// 应用启动起来的。通知中心只该打开网页和邮件。
pub fn valid_open_url(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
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
                },
                NotificationAction {
                    label: "webhook".into(),
                    kind: ActionKind::Callback {
                        url: "https://c.example".into(),
                    },
                    wants_comment: false,
                    options: Vec::new(),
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
                },
            ],
            group: Some("g".into()),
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
        };
        let bytes = serde_json::to_vec(&vec![item.clone()]).unwrap();
        let loaded: Vec<CardPayload> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded[0].actions, item.actions);
        assert_eq!(loaded[0].island, item.island);
        assert_eq!(loaded[0].urgency, Urgency::Critical);
        assert!(loaded[0].read);
        assert_eq!(loaded[0].occurrences, 2);
        assert!(loaded[0].withheld);
        assert_eq!(loaded[0].actions[2].options[0].value, "prod");

        // 宽容解码：缺字段的旧快照照常加载，kindless 按钮只丢自己。
        item.read = false;
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            br#"[{"title":"old","actions":[{"label":"dead"},{"label":"live","url":"https://x.example"}]}]"#,
        )
        .unwrap();
        assert_eq!(loaded[0].actions.len(), 1);
        assert_eq!(loaded[0].actions[0].label, "live");
        assert!(!loaded[0].withheld, "旧快照没有 withheld，不能变成未上屏");
    }

    #[test]
    fn options_survive_only_on_callback_actions() {
        // callback 动作带得动选项：选择要送回去。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            r#"[{"title":"t","actions":[
                {"label":"deploy","callback":"https://c.example","options":[
                    {"label":"预发","value":"staging"},{"label":"生产"}
                ]}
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

        // url 动作没有回传的通道，选项丢掉——留着只会骗用户。
        let loaded: Vec<CardPayload> = serde_json::from_slice(
            br#"[{"title":"t","actions":[
                {"label":"open","url":"https://u.example","options":[{"label":"x"}]}
            ]}]"#,
        )
        .unwrap();
        assert!(loaded[0].actions[0].options.is_empty());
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
