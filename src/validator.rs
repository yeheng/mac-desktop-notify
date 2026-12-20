//! 推送校验：所有入口（HTTP / WS / URL scheme）共用的归一化闸。
//!
//! 移植 Swift `PushValidator.swift`：「截断而非拒绝」的哲学——超长标题、
//! 正文、标签都截断；NaN/Inf timeout 视为未提供（它会毒化后面的每一个
//! JSONEncoder）；一个动作不合法只丢自己，推送永不因动作失败。

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::model::{
    ActionKind, ActionOption, ActionStyle, CardPayload, LivePatch, NotificationAction, StatusLine,
    Urgency, now_secs, truncate, valid_action_url, valid_bundle_id, valid_open_url, valid_script,
};
use crate::url_ingress::parse_ack;

pub const MAX_BODY_LENGTH: usize = 5000;
pub const MAX_TITLE_LENGTH: usize = 200;
pub const TIMEOUT_RANGE: (f64, f64) = (1.0, 60.0);
pub const MAX_ACTIONS: usize = 3;
pub const MAX_ACTION_LABEL_LENGTH: usize = 24;
/// 动作下拉列表最多几项。
pub const MAX_ACTION_OPTIONS: usize = 8;
/// 选项显示文字的上限（与动作 label 同量级）。
pub const MAX_OPTION_LABEL_LENGTH: usize = 24;
/// 选项回传值的上限。
pub const MAX_OPTION_VALUE_LENGTH: usize = 64;
pub const MAX_GROUP_LENGTH: usize = 64;
pub const MAX_TAGS: usize = 8;
pub const MAX_TAG_LENGTH: usize = 24;

/// 脚本推送在回填落地前的占位标题（Swift `⏳ 脚本生成中：<name>`）。
/// 发送方没给 title 时先用它上屏，脚本返回的 title 再盖掉。
pub const PENDING_PREFIX: &str = "⏳ 脚本生成中";

pub fn pending_title(script: &str) -> String {
    format!("{PENDING_PREFIX}：{script}")
}

pub fn norm_title(raw: &str) -> String {
    truncate(raw.trim(), MAX_TITLE_LENGTH)
}

pub fn norm_body(raw: &str) -> String {
    truncate(raw, MAX_BODY_LENGTH)
}

/// 非空 trim 后的组，最长 64。空白组永不折叠任何东西。
pub fn norm_group(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate(s, MAX_GROUP_LENGTH))
}

/// 非有限的 timeout 不是大数，是垃圾：当作「未提供」而非钳进模型。
pub fn norm_timeout(raw: Option<f64>) -> Option<f64> {
    raw.filter(|n| n.is_finite())
        .map(|n| n.clamp(TIMEOUT_RANGE.0, TIMEOUT_RANGE.1))
}

/// `native` 的 JSON 入口解码（Swift NativeDTO）：Bool 或 Int(≠0) 都算数，
/// 其他形状 = nil = 「跟随应用设置」，绝不因坏值整推拒绝。
pub fn norm_native(raw: Option<&Value>) -> Option<bool> {
    match raw? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|v| v != 0),
        _ => None,
    }
}

/// 原始 JSON 动作 → model。label trim/截断且非空；kind 按
/// script → callback → url → reply 优先级取第一个有效值；Url 按钮的批注意图来自
/// ack URL，其余来自 `input` 标志；最多 3 个存活。推送永不因动作失败。
pub fn norm_actions(raw: &[Value]) -> Vec<NotificationAction> {
    raw.iter()
        .filter_map(|a| {
            let label = truncate(a["label"].as_str()?.trim(), MAX_ACTION_LABEL_LENGTH);
            if label.is_empty() {
                return None;
            }
            let kind = a["script"]
                .as_str()
                .filter(|s| valid_script(s))
                .map(|name| ActionKind::Script {
                    name: name.to_owned(),
                    args: (!a["args"].is_null()).then(|| a["args"].clone()),
                })
                .or_else(|| {
                    a["callback"]
                        .as_str()
                        .filter(|s| {
                            url::Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
                        })
                        .map(|url| ActionKind::Callback {
                            url: url.to_owned(),
                        })
                })
                .or_else(|| {
                    a["url"]
                        .as_str()
                        .filter(|s| valid_action_url(s))
                        .map(|url| ActionKind::Url {
                            url: url.to_owned(),
                        })
                })
                .or_else(|| {
                    a["focus"]
                        .as_str()
                        .filter(|s| valid_bundle_id(s))
                        .map(|bundle_id| ActionKind::FocusApp {
                            bundle_id: bundle_id.to_owned(),
                        })
                })
                // 纯回答要显式声明：只有 label 的条目照旧丢掉。
                .or_else(|| truthy(&a["reply"]).then_some(ActionKind::Reply))?;
            let wants_comment = match &kind {
                ActionKind::Url { url } => parse_ack(url).is_some_and(|(_, _, wants)| wants),
                // 切应用没有回传通道，批注没处送。
                ActionKind::FocusApp { .. } => false,
                _ => truthy(&a["input"]),
            };
            // 选项只挂在决策上（callback / script / ack URL / 纯回答）；
            // 普通网页链接带不回去，丢掉。
            let options = if kind.is_decision() {
                norm_options(a.get("options"))
            } else {
                Vec::new()
            };
            let style = ActionStyle::parse(a["style"].as_str());
            Some(NotificationAction {
                label,
                kind,
                wants_comment,
                options,
                style,
            })
        })
        .take(MAX_ACTIONS)
        .collect()
}

/// JSON 里的开关：`true` 或非零整数算真，其余（缺席、字符串、0）算假。
fn truthy(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| value.as_i64().is_some_and(|n| n != 0))
}

/// 动作的下拉列表。label 非空才算一项；`value` 缺省与 label 相同。
/// 坏项只丢自己，列表整体为空就当没有选项。
pub fn norm_options(raw: Option<&Value>) -> Vec<ActionOption> {
    let Some(Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let label = truncate(item["label"].as_str()?.trim(), MAX_OPTION_LABEL_LENGTH);
            if label.is_empty() {
                return None;
            }
            let value = item["value"]
                .as_str()
                .map(|v| truncate(v.trim(), MAX_OPTION_VALUE_LENGTH))
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| label.clone());
            Some(ActionOption { label, value })
        })
        .take(MAX_ACTION_OPTIONS)
        .collect()
}

fn norm_tags(raw: Vec<Value>) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for entry in raw {
        if let Some(entry) = entry.as_str() {
            let entry = truncate(entry.trim(), MAX_TAG_LENGTH);
            if !entry.is_empty()
                && !tags
                    .iter()
                    .any(|existing: &String| existing.to_lowercase() == entry.to_lowercase())
            {
                tags.push(entry);
            }
        }
        if tags.len() == MAX_TAGS {
            break;
        }
    }
    tags
}

/// 标签列表的对外归一化：trim、截断、去重（大小写不敏感）、上限 `MAX_TAGS`。
/// 入口规则改标签时也走这一条——同一个词只有一种写法。
pub fn norm_tag_list(raw: impl IntoIterator<Item = Value>) -> Vec<String> {
    norm_tags(raw.into_iter().collect())
}

fn norm_island(raw: Option<Value>) -> Option<StatusLine> {
    let value = raw?;
    if !value.is_object() {
        return None;
    }
    let status = StatusLine {
        text: norm_group(value["text"].as_str()),
        icon: norm_group(value["icon"].as_str()),
        progress: value["progress"]
            .as_f64()
            .filter(|p| p.is_finite())
            .map(|p| p.clamp(0.0, 1.0)),
    };
    (status.text.is_some() || status.icon.is_some() || status.progress.is_some()).then_some(status)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Push {
    source: Option<String>,
    task_state: Option<crate::model::TaskState>,
    sensitive: Option<bool>,
    title: Option<String>,
    body: Option<String>,
    urgency: Option<String>,
    timeout: Option<f64>,
    group: Option<String>,
    actions: Option<Vec<Value>>,
    blocks: Option<Vec<Value>>,
    tags: Option<Vec<Value>>,
    click_url: Option<String>,
    island: Option<Value>,
    script: Option<String>,
    native: Option<Value>,
}

/// Swift 的 ActionDTO 严格解码：非字符串动作字段让整个请求作为非法 JSON
/// 失败。一次形状检查让类型化的 `norm_actions` 免于错误管道。
fn actions_shape_ok(actions: &[Value]) -> bool {
    actions.iter().all(|a| {
        a.is_object()
            && !["label", "url", "script", "callback"]
                .iter()
                .any(|key| a.get(key).is_some_and(|v| !v.is_null() && !v.is_string()))
    })
}

/// 推送入口。`Err` 时携带 (状态码, 错误 JSON)（对应 Swift PushRejection
/// 的 field 提示）。
pub fn validate(body: &[u8]) -> Result<CardPayload, (u16, Value)> {
    let push: Push =
        serde_json::from_slice(body).map_err(|_| error(400, "请求体不是合法 JSON", None))?;
    if push.actions.as_deref().is_some_and(|actions| !actions_shape_ok(actions))
        || push.island.as_ref().is_some_and(|v| !v.is_object() && !v.is_null())
        // Swift 把 blocks 解成 [BlockDTO]：非对象条目让整个解码失败。块内
        // 字段写错仍然宽容（后面丢），一个坏字段杀不死推送。
        || push.blocks.as_ref().is_some_and(|blocks| blocks.iter().any(|b| !b.is_object()))
    {
        return Err(error(400, "请求体不是合法 JSON", None));
    }
    if push.script.as_deref().is_some_and(|s| !valid_script(s)) {
        return Err(error(
            400,
            "script 名非法（仅字母数字与 -_，最长 64）",
            Some("script"),
        ));
    }
    let mut title = norm_title(&push.title.unwrap_or_default());
    if title.is_empty() {
        match &push.script {
            // §2.1：脚本推送的 title 可以为空——脚本会回填；占位标题让消息
            // 立即落地。
            Some(script) => title = pending_title(script),
            None => return Err(error(400, "title 参数缺失或为空", Some("title"))),
        }
    }
    // blocks 只是入口糖：脱糖成规范 Markdown 正文，模型只保留一种正文表示
    // （Swift BlockDTO）。类型 trim 后小写匹配，code 变围栏且去掉尾部换行，
    // 未知类型丢弃，全空结果让位给 body 字段。
    let body = match push.blocks.filter(|b| !b.is_empty()).map(|blocks| {
        let parts: Vec<String> = blocks
            .iter()
            .filter_map(|b| {
                let text = b["text"].as_str().unwrap_or_default();
                match b["type"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase()
                    .as_str()
                {
                    "text" if !text.trim().is_empty() => Some(text.to_owned()),
                    "code" if !text.trim().is_empty() => {
                        Some(format!("```\n{}\n```", text.trim_end_matches('\n')))
                    }
                    "heading" if !text.trim().is_empty() => Some(format!(
                        "{} {text}",
                        "#".repeat(b["level"].as_u64().unwrap_or(1).clamp(1, 6) as usize)
                    )),
                    "list" => {
                        let items = b["items"].as_array()?;
                        let list: Vec<_> = items
                            .iter()
                            .filter_map(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .enumerate()
                            .map(|(i, s)| {
                                if b["ordered"].as_bool().unwrap_or(false) {
                                    format!("{}. {s}", i + 1)
                                } else {
                                    format!("- {s}")
                                }
                            })
                            .collect();
                        (!list.is_empty()).then(|| list.join("\n"))
                    }
                    _ => None,
                }
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }) {
        Some(Some(markdown)) => markdown,
        _ => push.body.unwrap_or_default(),
    };
    if push.task_state == Some(crate::model::TaskState::Interrupted) {
        return Err(error(400, "interrupted 仅用于本机恢复", Some("taskState")));
    }
    Ok(CardPayload {
        source: norm_group(push.source.as_deref()),
        task_state: push.task_state,
        sensitive: push.sensitive.unwrap_or(false),
        remind_at: None,
        id: Uuid::new_v4(),
        title,
        body_markdown: norm_body(&body),
        urgency: Urgency::parse(push.urgency.as_deref()),
        timeout: norm_timeout(push.timeout),
        timestamp: now_secs(),
        actions: norm_actions(push.actions.as_deref().unwrap_or_default()),
        group: norm_group(push.group.as_deref()),
        tags: norm_tags(push.tags.unwrap_or_default()),
        read: false,
        click_url: push.click_url.filter(|s| valid_open_url(s)),
        island: norm_island(push.island),
        script: push.script,
        occurrences: 1,
        native: norm_native(push.native.as_ref()),
        withheld: false,
        pinned: false,
        resolution: None,
        retry_of: None,
    })
}

/// `/v1/live/{group}` 的补丁体。只认能在屏上原地改的四个字段。
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct LivePatchDto {
    task_state: Option<crate::model::TaskState>,
    title: Option<String>,
    body: Option<String>,
    island: Option<Value>,
    actions: Option<Vec<Value>>,
}

/// 补丁入口。认不出的字段忽略（与推送同款宽容），但一个可更新字段都没有
/// 是 `400`——拼错字段名不能静悄悄地什么都不做。
///
/// `island` 传 `{}` 归一后即空，等于清掉状态行；`null` 则是「别动它」。
pub fn validate_patch(body: &[u8]) -> Result<LivePatch, (u16, Value)> {
    validate_patch_inner(body).map(|(patch, _)| patch)
}

fn validate_patch_inner(body: &[u8]) -> Result<(LivePatch, Vec<String>), (u16, Value)> {
    let dto: LivePatchDto =
        serde_json::from_slice(body).map_err(|_| error(400, "请求体不是合法 JSON", None))?;
    if dto
        .actions
        .as_deref()
        .is_some_and(|actions| !actions_shape_ok(actions))
        || dto
            .island
            .as_ref()
            .is_some_and(|v| !v.is_object() && !v.is_null())
    {
        return Err(error(400, "请求体不是合法 JSON", None));
    }
    let mut patch = LivePatch::default();
    let mut keys: Vec<String> = Vec::new();
    if let Some(state) = dto.task_state {
        if state == crate::model::TaskState::Interrupted {
            return Err(error(400, "interrupted 仅用于本机恢复", Some("taskState")));
        }
        patch.task_state = Some(state);
        keys.push("taskState".into());
    }
    if let Some(title) = dto.title {
        let title = norm_title(&title);
        if title.is_empty() {
            return Err(error(400, "title 不能改成空", Some("title")));
        }
        patch.title = Some(title);
        keys.push("title".into());
    }
    if let Some(body) = dto.body {
        patch.body = Some(norm_body(&body));
        keys.push("body".into());
    }
    if let Some(island) = dto.island.filter(|v| !v.is_null()) {
        patch.island = Some(norm_island(Some(island)));
        keys.push("island".into());
    }
    if let Some(actions) = dto.actions {
        patch.actions = Some(norm_actions(&actions));
        keys.push("actions".into());
    }
    if patch.is_empty() {
        return Err(error(
            400,
            "补丁里没有可更新的字段（title / body / island / actions）",
            None,
        ));
    }
    Ok((patch, keys))
}

pub fn error(status: u16, reason: &str, field: Option<&str>) -> (u16, Value) {
    let mut value = json!({"error": reason});
    if let Some(field) = field {
        value["field"] = field.into();
    }
    (status, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate_json(value: Value) -> Result<CardPayload, (u16, Value)> {
        validate(&serde_json::to_vec(&value).unwrap())
    }

    #[test]
    fn normalization_matches_swift() {
        let item = validate_json(json!({
            "title":" Test ","urgency":"oops","timeout":100,"group":" build ",
            "tags":["a",3,"a"," b "],"blocks":[{"type":"heading","text":"Hi","level":9}]
        }))
        .unwrap();
        assert_eq!(item.title, "Test");
        assert_eq!(item.urgency, Urgency::Normal);
        assert_eq!(item.timeout, Some(60.0));
        assert_eq!(item.group.as_deref(), Some("build"));
        assert_eq!(item.tags, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(item.body_markdown, "###### Hi");
    }

    #[test]
    fn withheld_on_the_push_body_is_ignored() {
        let item = validate_json(json!({"title":"t","withheld":true})).unwrap();
        assert!(!item.withheld);
    }

    #[test]
    fn blocks_match_swift_desugaring_rules() {
        let item = validate_json(json!({"title":"t","blocks":[{"type":"code","text":"ls -la\n"}]}))
            .unwrap();
        assert_eq!(item.body_markdown, "```\nls -la\n```");
        let item = validate_json(
            json!({"title":"t","body":"hi","blocks":[{"type":" Paragraph ","text":"x"}]}),
        )
        .unwrap();
        assert_eq!(item.body_markdown, "hi");
        let item = validate_json(json!({"title":"t","body":"hi","blocks":[{"type":"unknown"},{"type":"text","text":"  "}]})).unwrap();
        assert_eq!(item.body_markdown, "hi");
        let item = validate_json(
            json!({"title":"t","blocks":[{"type":"text","text":3},{"type":"TEXT","text":"ok"}]}),
        )
        .unwrap();
        assert_eq!(item.body_markdown, "ok");
        assert!(validate_json(json!({"title":"t","blocks":[123]})).is_err());
        assert!(validate_json(json!({"title":"t","blocks":["x"]})).is_err());
    }

    #[test]
    fn truncation_preserves_grapheme_boundaries() {
        let emoji = "👨‍👩‍👧‍👦";
        let item =
            validate_json(json!({"title": emoji.repeat(201), "tags": ["CI", "ci"]})).unwrap();
        assert_eq!(item.title, emoji.repeat(200));
        assert_eq!(item.tags, vec!["CI"]);
    }

    #[test]
    fn invalid_payloads_do_not_deliver() {
        for body in [
            json!([]),
            json!({"title": 12}),
            json!({"title": " "}),
            json!({"script": "../oops"}),
        ] {
            assert!(validate_json(body).is_err());
        }
    }

    #[test]
    fn script_push_without_title_gets_the_placeholder() {
        let item = validate_json(json!({"script": "ci"})).unwrap();
        assert_eq!(item.title, pending_title("ci"));
    }

    fn patch_json(value: Value) -> Result<LivePatch, (u16, Value)> {
        validate_patch(value.to_string().as_bytes())
    }

    #[test]
    fn a_patch_normalizes_what_it_names_and_refuses_to_do_nothing() {
        let progress = patch_json(json!({"island": {"text": " 60% ", "progress": 1.7}})).unwrap();
        let island = progress.island.clone().unwrap().unwrap();
        assert_eq!(island.text.as_deref(), Some("60%"));
        assert_eq!(island.progress, Some(1.0), "进度钳到 0…1");
        assert!(progress.title.is_none() && progress.body.is_none());

        // `{}` 归一后即空 = 清掉状态行；`null` 是「别动它」。
        let cleared = patch_json(json!({"island": {}})).unwrap();
        assert_eq!(cleared.island, Some(None));
        assert!(patch_json(json!({"island": null})).is_err());

        let full = patch_json(json!({
            "title": "  部署完成  ",
            "body": "b",
            "actions": [{"label": "批准", "reply": true}]
        }))
        .unwrap();
        assert_eq!(full.title.as_deref(), Some("部署完成"));
        assert_eq!(full.body.as_deref(), Some("b"));
        assert_eq!(full.actions.as_ref().unwrap()[0].kind, ActionKind::Reply);

        // 一个可更新字段都没有 = 400：拼错字段名不能静悄悄地什么都不做。
        for body in [
            json!({}),
            json!({"unknown": 1}),
            json!({"urgency": "critical"}),
            json!({"group": "ci"}),
        ] {
            assert!(patch_json(body.clone()).is_err(), "{body} 不该被当成补丁");
        }
        // 类型与形状照推送的规矩：空标题、坏动作都拒绝。
        let (status, error) = patch_json(json!({"title": "   "})).unwrap_err();
        assert_eq!(status, 400);
        assert_eq!(error["field"], "title");
        assert!(patch_json(json!({"actions": [{"label": 5}]})).is_err());
        assert!(patch_json(json!({"island": 5})).is_err());
    }

    #[test]
    fn action_xor_is_structural_and_resolves_by_precedence() {
        let item = validate_json(json!({"title":"x","actions":[
            {"label":"a","script":"ok","callback":"https://c.example","url":"https://u.example"},
            {"label":"b","callback":"file:///etc/passwd"},
            {"label":"c","url":"https://u.example","input":1}
        ]}))
        .unwrap();
        assert!(matches!(
            item.actions[0].kind,
            ActionKind::Script { ref name, .. } if name == "ok"
        ));
        assert_eq!(item.actions.len(), 2);
        assert!(matches!(
            item.actions[1].kind,
            ActionKind::Url { ref url } if url == "https://u.example"
        ));
        // URL 按钮的批注意图来自 ack URL，不是 input。
        assert!(!item.actions[1].wants_comment);
    }

    #[test]
    fn ack_url_button_wants_comment() {
        let item = validate_json(json!({"title":"x","actions":[
            {"label":"approve","url":"notch-notify://ack?token=build-42&input=1"}
        ]}))
        .unwrap();
        assert!(item.actions[0].wants_comment);
    }

    /// 纯回答要显式声明 `reply`：只有 label 的条目照旧丢掉，别的出口优先。
    #[test]
    fn reply_actions_must_be_declared_and_keep_their_options() {
        let item = validate_json(json!({"title":"x","actions":[
            {"label":"批准","reply":true,"options":[{"label":"生产","value":"prod"}]},
            {"label":"再想想","reply":1,"input":true},
            {"label":"没有出口"},
            {"label":"有出口","reply":false},
            {"label":"链接优先","reply":true,"url":"https://u.example"},
            {"label":"乱写","reply":"yes"}
        ]}))
        .unwrap();
        assert_eq!(item.actions.len(), 3, "只留有出口的动作");
        assert_eq!(item.actions[0].kind, ActionKind::Reply);
        assert_eq!(item.actions[0].options.len(), 1);
        assert_eq!(item.actions[0].options[0].value, "prod");
        assert_eq!(item.actions[1].kind, ActionKind::Reply, "1 也算真");
        assert!(item.actions[1].wants_comment, "纯回答照样能要批注");
        assert!(
            matches!(item.actions[2].kind, ActionKind::Url { .. }),
            "reply 只是最后一条退路"
        );
    }

    #[test]
    fn action_options_normalize_and_survive_on_returnable_actions() {
        let item = validate_json(json!({"title":"x","actions":[
            {"label":"deploy","callback":"https://c.example","style":"primary","options":[
                {"label":"  预发  ","value":" staging "},
                {"label":"生产"},
                {"label":"  "},
                {"value":"no-label"}
            ]},
            {"label":"run","script":"ci","style":"danger","options":[{"label":"快跑","value":"fast"}]},
            {"label":"open","url":"https://u.example","options":[{"label":"x"}]}
        ]}))
        .unwrap();
        let options = &item.actions[0].options;
        assert_eq!(options.len(), 2, "空 label 与没 label 的项都丢掉");
        assert_eq!(options[0].label, "预发");
        assert_eq!(options[0].value, "staging");
        assert_eq!(options[1].value, "生产", "value 缺省与 label 相同");
        assert_eq!(item.actions[0].style, ActionStyle::Primary);
        assert_eq!(item.actions[1].style, ActionStyle::Danger);
        assert_eq!(item.actions[1].options.len(), 1);
        assert_eq!(item.actions[1].options[0].value, "fast");
        assert!(
            item.actions[2].options.is_empty(),
            "普通网页 url 动作带不回选择，选项丢掉"
        );
        assert_eq!(item.actions[2].style, ActionStyle::Default);

        let ack = validate_json(json!({"title":"x","actions":[
            {"label":"approve","url":"notch-notify://ack?token=t1","options":[{"label":"是","value":"yes"}]}
        ]}))
        .unwrap();
        assert_eq!(ack.actions[0].options.len(), 1);
        assert_eq!(ack.actions[0].options[0].value, "yes");

        // 样式：认 destructive 这个常见叫法；认不出、给错类型都回落成缺省，不拒绝推送。
        let styled = validate_json(json!({"title":"x","actions":[
            {"label":"a","url":"https://u.example","style":" Destructive "},
            {"label":"b","url":"https://u.example","style":"neon"},
            {"label":"c","url":"https://u.example","style":5}
        ]}))
        .unwrap();
        assert_eq!(styled.actions[0].style, ActionStyle::Danger);
        assert_eq!(styled.actions[1].style, ActionStyle::Default);
        assert_eq!(styled.actions[2].style, ActionStyle::Default);
    }

    #[test]
    fn action_options_are_capped_and_truncated() {
        let many: Vec<Value> = (0..12)
            .map(|i| json!({"label": format!("o{i}"), "value": "v"}))
            .collect();
        let item = validate_json(json!({
            "title":"x",
            "actions":[{"label":"a","callback":"https://c.example","options":many}]
        }))
        .unwrap();
        assert_eq!(item.actions[0].options.len(), MAX_ACTION_OPTIONS);

        let long = "x".repeat(100);
        let item = validate_json(json!({
            "title":"x",
            "actions":[{"label":"a","callback":"https://c.example","options":[
                {"label": long, "value": long}
            ]}]
        }))
        .unwrap();
        assert_eq!(
            item.actions[0].options[0].label.len(),
            MAX_OPTION_LABEL_LENGTH
        );
        assert_eq!(
            item.actions[0].options[0].value.len(),
            MAX_OPTION_VALUE_LENGTH
        );
    }

    /// 只有能交给系统打开的链接算数：`file://` / `javascript:` 能过
    /// `Url::parse`，但点下去会把本地文件打开（`.app` 还会直接启动）。
    /// 回执链接是例外——它写文件，不打开。
    #[test]
    fn only_openable_schemes_survive() {
        let item = validate_json(json!({
            "title": "x",
            "clickUrl": "file:///Applications/Calculator.app",
            "actions": [
                {"label": "app", "url": "file:///Applications/Calculator.app"},
                {"label": "js", "url": "javascript:alert(1)"},
                {"label": "web", "url": "https://u.example"},
                {"label": "mail", "url": "mailto:a@example.com"},
                {"label": "ack", "url": "notch-notify://ack?token=t-1&input=1"}
            ]
        }))
        .unwrap();
        assert!(item.click_url.is_none(), "file:// 不能当点击链接");
        let labels: Vec<&str> = item.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["web", "mail", "ack"]);
        // 回执链接仍然要批注。
        assert!(item.actions[2].wants_comment);
    }

    /// 用户放行的 scheme 才打得开；黑名单里的永远不行。
    #[test]
    fn extra_schemes_are_opt_in_and_the_blacklist_holds() {
        crate::model::set_extra_url_schemes(vec![
            " VSCode: ".into(),
            "slack".into(),
            "file".into(),
            "javascript".into(),
            "".into(),
        ]);
        let item = validate_json(json!({
            "title": "x",
            "clickUrl": "vscode://file/README.md",
            "actions": [
                {"label": "code", "url": "vscode://file/README.md"},
                {"label": "chat", "url": "slack://channel?team=T"},
                {"label": "app", "url": "file:///Applications/Calculator.app"},
                {"label": "js", "url": "javascript:alert(1)"},
                {"label": "web", "url": "https://u.example"}
            ]
        }))
        .unwrap();
        assert_eq!(item.click_url.as_deref(), Some("vscode://file/README.md"));
        let labels: Vec<&str> = item.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["code", "chat", "web"], "file/javascript 放行不了");
        // 放行的 scheme 照旧不是决策：没有回传通道，选项与批注都丢掉。
        assert!(item.actions[0].options.is_empty());
        assert!(!item.actions[0].wants_comment);
        // 收工：别把白名单留给后面并行跑的测试。
        crate::model::set_extra_url_schemes(Vec::new());
    }

    /// `focus` 动作：切应用，不是决策。
    #[test]
    fn focus_actions_carry_a_bundle_id_and_nothing_else() {
        let item = validate_json(json!({"title": "x", "actions": [
            {"label": "回到终端", "focus": "com.apple.Terminal", "input": 1,
             "options": [{"label": "生产"}]},
            {"label": "乱写", "focus": "com.apple.Terminal; rm -rf /"},
            {"label": "空的", "focus": ""},
            {"label": "有链接", "focus": "com.apple.Terminal", "url": "https://u.example"}
        ]}))
        .unwrap();
        assert_eq!(item.actions.len(), 2);
        assert_eq!(
            item.actions[0].kind,
            ActionKind::FocusApp {
                bundle_id: "com.apple.Terminal".into()
            }
        );
        assert!(!item.actions[0].wants_comment, "切应用没有回传通道");
        assert!(item.actions[0].options.is_empty(), "选项也带不回去");
        assert!(!item.actions[0].kind.is_decision());
        assert!(matches!(item.actions[1].kind, ActionKind::Url { .. }));
    }

    #[test]
    fn island_normalizes_to_none_when_all_fields_vanish() {
        let item =
            validate_json(json!({"title":"x","island":{"text":"  ","progress":null,"icon":""}}))
                .unwrap();
        assert_eq!(item.island, None);
        let item =
            validate_json(json!({"title":"x","island":{"text":"deploy","progress":5}})).unwrap();
        let island = item.island.unwrap();
        assert_eq!(island.text.as_deref(), Some("deploy"));
        assert_eq!(island.progress, Some(1.0));
    }
}
