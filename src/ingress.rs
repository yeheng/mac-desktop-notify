//! 入口规则引擎 + `on_ingress.js` 钩子。
//!
//! 「入口」= 通知从外面进到中心之前的这一段。规则与钩子都跑在这��，**不在**
//! actor 里：钩子是脚本，跑起来最多十几秒；把它放在 GPUI 主线程上会把界面
//! 冻住。
//!
//! 两道闸，先规则后钩子：
//! - **规则**（`settings.json` 的 `ingressRules`）：声明式，同步。第一条命中的
//!   规则说了算——像防火墙，不像管道：两条规则都改标题时，结果不该取决于谁
//!   写在前面。能 `drop`（整条丢掉，连历史都不进）、`rewrite`（改字段）、
//!   `route`（只改分组）。
//! - **钩子**（`on_ingress.js`）：可编程，同步跑在投递线程上。能改字段，也能
//!   `{"drop": true}` 丢掉。规则先跑：垃圾邮件不该花钱去跑脚本。
//!
//! 两者都作用于**外部推送**（HTTP / WS / `notify.push` / 深链）。通知中心自己
//! 产生的卡片（诊断卡、测试卡）不受影响。

use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{CardPayload, Urgency};
use crate::script::{ScriptEngine, ScriptHost};

/// 规则与钩子的当前配置快照。actor 与桥共享同一份：设置面板改完当场生效。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IngressConfig {
    pub rules: Vec<IngressRule>,
    pub allow_script_requests: bool,
    /// 钩子脚本名。缺省 `on_ingress`——把那个文件放进脚本目录就生效；
    /// 文件不存在就安静跳过（不必每次推送都报一次「找不到脚本」）。
    pub hook: Option<String>,
}

impl Default for IngressConfig {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            allow_script_requests: true,
            hook: Some("on_ingress".into()),
        }
    }
}

impl IngressConfig {
    /// 配置里的钩子名要像个脚本名（`on_ingress` 这种）。不像就不跑。
    pub fn sanitized(mut self) -> Self {
        self.hook = self
            .hook
            .filter(|name| crate::model::valid_script(name.trim()))
            .map(|name| name.trim().to_owned());
        self
    }
}

/// 共享的配置。投递线程读，actor 写。
#[derive(Clone, Debug, Default)]
pub struct SharedConfig {
    inner: Arc<RwLock<IngressConfig>>,
}

impl SharedConfig {
    pub fn new(config: IngressConfig) -> Self {
        Self {
            inner: Arc::new(RwLock::new(config)),
        }
    }

    pub fn get(&self) -> IngressConfig {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, config: IngressConfig) {
        *self.inner.write().unwrap_or_else(|e| e.into_inner()) = config;
    }
}

/// 一条规则。`name` 只给人看，出错时说得清是哪条。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngressRule {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "match")]
    pub matcher: RuleMatch,
    #[serde(default)]
    pub action: RuleAction,
}

/// 匹配条件。字段全是可选的；空规则匹配一切。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleMatch {
    pub source: Option<String>,
    /// 分组完全相等（trim 后比）。
    pub group: Option<String>,
    /// 命中任意一个标签即可。
    pub tags: Vec<String>,
    pub urgency: Option<Urgency>,
    /// 标题包含（不区分大小写）。
    pub title_contains: Option<String>,
    /// 正文包含（不区分大小写）。
    pub body_contains: Option<String>,
}

/// 规则的动作。缺省 = 什么都不做（规则只是匹配，不动手）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum RuleAction {
    /// 丢掉这条推送：不进历史，不上屏。
    Drop,
    /// 什么都不做（只匹配不改写）。
    #[default]
    Noop,
    /// 改字段。缺席的键不动。
    Rewrite(Rewrite),
    /// 只改分组。
    Route { group: String },
}

/// rewrite 的字段。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rewrite {
    pub title: Option<String>,
    pub body: Option<String>,
    pub urgency: Option<Urgency>,
    pub group: Option<String>,
    /// 替换标签（不是追加）。
    pub tags: Option<Vec<String>>,
}

impl RuleMatch {
    /// 这条推送命中吗。
    pub fn matches(&self, item: &CardPayload) -> bool {
        if let Some(source) = &self.source
            && item.source.as_deref() != Some(source.trim())
        {
            return false;
        }
        if let Some(group) = &self.group {
            let group = group.trim();
            if item.group.as_deref().map(str::trim) != Some(group) {
                return false;
            }
        }
        if !self.tags.is_empty() {
            // 发送方的标签大小写不敏感去重过，这里也比小写。
            let hit = self.tags.iter().any(|wanted| {
                let wanted = wanted.trim().to_lowercase();
                item.tags.iter().any(|tag| tag.to_lowercase() == wanted)
            });
            if !hit {
                return false;
            }
        }
        if let Some(urgency) = self.urgency
            && item.urgency != urgency
        {
            return false;
        }
        if let Some(needle) = &self.title_contains
            && !contains_ignore_case(&item.title, needle)
        {
            return false;
        }
        if let Some(needle) = &self.body_contains
            && !contains_ignore_case(&item.body_markdown, needle)
        {
            return false;
        }
        true
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// 规则的结果。
#[derive(Clone, Debug, PartialEq)]
pub enum RuleOutcome {
    /// 没命中，或命中但不改变任何东西。
    Pass,
    /// 丢掉这条推送。
    Drop,
    /// 规则改了字段（改了什么都报出来，调试时要看）。
    Rewritten { changed: Vec<String> },
}

/// 跑一遍规则。第一条命中的说了算。
pub fn apply_rules(rules: &[IngressRule], item: &mut CardPayload) -> RuleOutcome {
    for rule in rules {
        if !rule.matcher.matches(item) {
            continue;
        }
        match &rule.action {
            RuleAction::Drop => return RuleOutcome::Drop,
            RuleAction::Route { group } => {
                let changed = rewrite_item(
                    item,
                    &Rewrite {
                        group: Some(group.clone()),
                        ..Rewrite::default()
                    },
                );
                return RuleOutcome::Rewritten { changed };
            }
            RuleAction::Rewrite(rewrite) => {
                let changed = rewrite_item(item, rewrite);
                return RuleOutcome::Rewritten { changed };
            }
            // 只匹配不改写：这条规则到此为止，后面的规则继续看。
            RuleAction::Noop => continue,
        }
    }
    RuleOutcome::Pass
}

/// 改字段。返回改了哪些键。
fn rewrite_item(item: &mut CardPayload, rewrite: &Rewrite) -> Vec<String> {
    let mut changed = Vec::new();
    if let Some(title) = &rewrite.title {
        let title = crate::validator::norm_title(title);
        if title != item.title {
            item.title = title;
            changed.push("title".into());
        }
    }
    if let Some(body) = &rewrite.body {
        let body = crate::validator::norm_body(body);
        if body != item.body_markdown {
            item.body_markdown = body;
            changed.push("body".into());
        }
    }
    if let Some(urgency) = rewrite.urgency
        && urgency != item.urgency
    {
        item.urgency = urgency;
        changed.push("urgency".into());
    }
    if let Some(group) = &rewrite.group
        && let Some(group) = crate::validator::norm_group(Some(group))
        && item.group.as_deref() != Some(group.as_str())
    {
        item.group = Some(group);
        changed.push("group".into());
    }
    if let Some(tags) = &rewrite.tags {
        let tags = crate::validator::norm_tag_list(tags.iter().map(|t| Value::String(t.clone())));
        if tags != item.tags {
            item.tags = tags;
            changed.push("tags".into());
        }
    }
    changed
}

/// 钩子的结果。
#[derive(Clone, Debug)]
pub enum HookOutcome {
    /// 照旧推送（可能是改了字段的）。
    Keep(CardPayload),
    /// 钩子要求丢弃。
    Drop,
    /// 钩子自己抛错了。按「照旧推送」处理，并把原因报给用户——
    /// 一个写坏的钩子不该让所有通知都消失。
    Failed { item: CardPayload, error: String },
}

/// 钩子的入参：推送本身的字段。
pub fn hook_input(item: &CardPayload) -> Value {
    let mut input = serde_json::json!({
        "title": item.title,
        "body": item.body_markdown,
        "source":item.source, "taskState":item.task_state,
        "urgency": item.urgency.label(),
    });
    if let Some(timeout) = item.timeout {
        input["timeout"] = serde_json::Number::from_f64(timeout)
            .map(Value::Number)
            .unwrap_or(Value::Null);
    }
    if let Some(group) = &item.group {
        input["group"] = group.clone().into();
    }
    if !item.tags.is_empty() {
        input["tags"] = serde_json::to_value(&item.tags).unwrap_or(Value::Null);
    }
    if !item.actions.is_empty() {
        input["actions"] = serde_json::to_value(&item.actions).unwrap_or(Value::Null);
    }
    if let Some(url) = &item.click_url {
        input["clickUrl"] = url.clone().into();
    }
    input
}

/// 钩子的返回值 → 结论。
///
/// 返回 `{"drop": true}` 丢掉这条推送；返回带字段的对象就照那些字段改；
/// 返回别的（`null`、字符串、数组）就照旧推送。
pub fn apply_hook(original: &CardPayload, returned: &Value) -> HookOutcome {
    let Some(obj) = returned.as_object() else {
        return HookOutcome::Keep(original.clone());
    };
    if obj.get("drop").and_then(Value::as_bool) == Some(true) {
        return HookOutcome::Drop;
    }
    let mut overlay = serde_json::Map::new();
    for key in [
        "title", "body", "urgency", "group", "tags", "timeout", "actions", "clickUrl", "island",
    ] {
        if let Some(value) = obj.get(key) {
            overlay.insert(key.to_owned(), value.clone());
        }
    }
    if overlay.is_empty() {
        return HookOutcome::Keep(original.clone());
    }
    let overlay = Value::Object(overlay);
    match crate::script::apply_overlay(original, &overlay, true) {
        Ok(item) => HookOutcome::Keep(item),
        Err(error) => HookOutcome::Failed {
            item: original.clone(),
            error,
        },
    }
}

// 钩子执行中的重入标记。
//
// 钩子里可以 `notify.push`；那条推送若又去跑钩子，就是无限递归。标记是
// 线程局部的：钩子跑在哪条线程，就只挡住那条线程上的嵌套推送。
thread_local! {
    static IN_HOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 当前线程是不是正在跑钩子。
pub fn in_hook() -> bool {
    IN_HOOK.with(|flag| flag.get())
}

/// 钩子跑完（或放弃）后清标记。
pub struct HookGuard;

impl HookGuard {
    pub fn enter() -> Self {
        IN_HOOK.with(|flag| flag.set(true));
        Self
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        IN_HOOK.with(|flag| flag.set(false));
    }
}

/// 入口闸门：规则 + 钩子。跑在**投递线程**上（不是 GPUI 主线程）——
/// 钩子是脚本，可能跑十几秒；把它放在主线程上会把界面冻住。
pub struct Gate {
    config: Arc<SharedConfig>,
    scripts: Arc<ScriptEngine>,
}

/// 闸门的结论。
#[derive(Clone, Debug)]
pub enum GateOutcome {
    /// 放行（可能改过字段）。
    Pass(Box<CardPayload>),
    /// 丢掉：连历史都不进。
    Drop,
}

impl Gate {
    pub fn new(config: Arc<SharedConfig>, scripts: Arc<ScriptEngine>) -> Self {
        Self { config, scripts }
    }

    /// 换一份配置（设置面板改完立即生效）。
    pub fn set_config(&self, config: IngressConfig) {
        self.config.set(config);
    }

    pub fn allows_scripts(&self) -> bool {
        self.config
            .inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .allow_script_requests
    }

    /// 跑一遍入口闸门。
    ///
    /// 顺序：规则 → 钩子。规则是纯数据，微秒级；钩子是脚本，可能慢。
    /// 规则先跑，垃圾邮件就不必花钱去跑脚本。
    pub fn run(&self, item: CardPayload, host: &mut dyn ScriptHost) -> GateOutcome {
        let config = self.config.get();
        let mut item = item;
        if !config.allow_script_requests && item.script.is_some() {
            return GateOutcome::Drop;
        }
        if apply_rules(&config.rules, &mut item) == RuleOutcome::Drop {
            return GateOutcome::Drop;
        }
        let Some(hook) = config.hook.as_deref() else {
            return GateOutcome::Pass(Box::new(item));
        };
        // 钩子文件不在就安静跳过：默认钩子名是 `on_ingress`，大多数人没有这个
        // 文件，不该每次推送都抱怨一次。
        if !self.scripts.exists(hook) {
            return GateOutcome::Pass(Box::new(item));
        }
        // 钩子里再推送就是递归：那条推送不再过钩子（规则照跑）。
        if in_hook() {
            return GateOutcome::Pass(Box::new(item));
        }
        let _guard = HookGuard::enter();
        let output =
            self.scripts
                .execute(hook, hook_input(&item), crate::script::JOB_TIMEOUT, host);
        if !output.ok {
            // 钩子写坏了不该让所有通知都消失：照旧推送，把原因报出来。
            eprintln!(
                "[ingress] 钩子 `{hook}` 失败：{}",
                output.error.as_deref().unwrap_or("未知错误")
            );
            return GateOutcome::Pass(Box::new(item));
        }
        match apply_hook(&item, &output.value) {
            HookOutcome::Keep(next) => GateOutcome::Pass(Box::new(next)),
            HookOutcome::Drop => GateOutcome::Drop,
            HookOutcome::Failed { item, error } => {
                eprintln!("[ingress] 钩子 `{hook}` 的返回值不合法：{error}");
                GateOutcome::Pass(Box::new(item))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn item(title: &str) -> CardPayload {
        CardPayload::minimal(title)
    }

    fn rule(matcher: RuleMatch, action: RuleAction) -> IngressRule {
        IngressRule {
            name: "r".into(),
            matcher,
            action,
        }
    }

    #[test]
    fn overlay_preserves_task_identity_and_privacy() {
        let mut original = item("build");
        original.source = Some("Terminal".into());
        original.task_state = Some(crate::model::TaskState::Running);
        original.sensitive = true;
        let HookOutcome::Keep(updated) = apply_hook(
            &original,
            &serde_json::json!({"title":"new","sensitive":false}),
        ) else {
            panic!("hook")
        };
        assert_eq!(updated.source, original.source);
        assert_eq!(updated.task_state, original.task_state);
        assert!(updated.sensitive);
        assert!(
            RuleMatch {
                source: Some("Terminal".into()),
                ..Default::default()
            }
            .matches(&updated)
        );
    }

    #[test]
    fn the_first_matching_rule_wins() {
        let mut card = item("构建完成");
        card.group = Some("ci".into());
        card.tags = vec!["nightly".into()];
        let rules = vec![
            rule(
                RuleMatch {
                    group: Some("ci".into()),
                    ..RuleMatch::default()
                },
                RuleAction::Rewrite(Rewrite {
                    title: Some("第一条".into()),
                    ..Rewrite::default()
                }),
            ),
            rule(
                RuleMatch {
                    group: Some("ci".into()),
                    ..RuleMatch::default()
                },
                RuleAction::Rewrite(Rewrite {
                    title: Some("第二条".into()),
                    ..Rewrite::default()
                }),
            ),
        ];
        let outcome = apply_rules(&rules, &mut card);
        assert_eq!(
            outcome,
            RuleOutcome::Rewritten {
                changed: vec!["title".to_owned()]
            }
        );
        assert_eq!(card.title, "第一条", "第一条说了算，不看谁写在前面");
    }

    #[test]
    fn matchers_are_and_across_fields_and_or_within_tags() {
        let mut card = item("部署到生产");
        card.group = Some("ci".into());
        card.tags = vec!["prod".into(), "urgent".into()];
        card.urgency = Urgency::Critical;

        let both = RuleMatch {
            group: Some("ci".into()),
            tags: vec!["prod".into()],
            urgency: Some(Urgency::Critical),
            title_contains: Some("生产".into()),
            ..RuleMatch::default()
        };
        assert!(both.matches(&card));

        // 组对了、标签不对 → 不命中。
        let wrong_tag = RuleMatch {
            group: Some("ci".into()),
            tags: vec!["nope".into()],
            ..RuleMatch::default()
        };
        assert!(!wrong_tag.matches(&card));

        // 多个标签命中一个就行。
        let one_of = RuleMatch {
            tags: vec!["nope".into(), "urgent".into()],
            ..RuleMatch::default()
        };
        assert!(one_of.matches(&card));

        // 大小写不敏感。
        let case = RuleMatch {
            title_contains: Some("部署到生产".into()),
            ..RuleMatch::default()
        };
        assert!(case.matches(&card));
        assert!(
            !RuleMatch {
                group: Some("CI".into()),
                ..RuleMatch::default()
            }
            .matches(&card),
            "分组是精确匹配，不吃大小写"
        );
    }

    #[test]
    fn drop_stops_everything() {
        let mut card = item("垃圾");
        card.group = Some("ci".into());
        let rules = vec![rule(
            RuleMatch {
                group: Some("ci".into()),
                ..RuleMatch::default()
            },
            RuleAction::Drop,
        )];
        assert_eq!(apply_rules(&rules, &mut card), RuleOutcome::Drop);
    }

    #[test]
    fn rewrite_reports_what_it_changed() {
        let mut card = item("旧标题");
        card.tags = vec!["a".into()];
        let rules = vec![rule(
            RuleMatch::default(),
            RuleAction::Rewrite(Rewrite {
                title: Some("  新标题  ".into()),
                urgency: Some(Urgency::Critical),
                group: Some("  prod ".into()),
                tags: Some(vec!["b".into()]),
                body: None,
            }),
        )];
        let outcome = apply_rules(&rules, &mut card);
        let RuleOutcome::Rewritten { changed } = outcome else {
            panic!("应当改写");
        };
        assert_eq!(card.title, "新标题");
        assert_eq!(card.urgency, Urgency::Critical);
        assert_eq!(card.group.as_deref(), Some("prod"));
        assert_eq!(card.tags, ["b"]);
        assert!(changed.contains(&"title".to_owned()));
        assert!(!changed.contains(&"body".to_owned()), "没改的键不报");
    }

    #[test]
    fn route_only_moves_the_group() {
        let mut card = item("标题");
        let rules = vec![rule(
            RuleMatch::default(),
            RuleAction::Route {
                group: "ops".into(),
            },
        )];
        let RuleOutcome::Rewritten { changed } = apply_rules(&rules, &mut card) else {
            panic!("应当改写");
        };
        assert_eq!(changed, ["group"]);
        assert_eq!(card.group.as_deref(), Some("ops"));
        assert_eq!(card.title, "标题");
    }

    #[test]
    fn the_hook_can_rewrite_or_drop() {
        let mut card = item("原标题");
        card.group = Some("ci".into());

        let kept = apply_hook(
            &card,
            &serde_json::json!({"title": "钩子改的", "tags": ["x"]}),
        );
        let HookOutcome::Keep(item) = kept else {
            panic!("应当保留");
        };
        assert_eq!(item.title, "钩子改的");
        assert_eq!(item.tags, ["x"]);
        assert_eq!(item.group.as_deref(), Some("ci"), "没提到的键不动");

        assert!(matches!(
            apply_hook(&card, &serde_json::json!({"drop": true})),
            HookOutcome::Drop
        ));
        assert!(matches!(
            apply_hook(&card, &Value::Null),
            HookOutcome::Keep(_)
        ));
        assert!(matches!(
            apply_hook(&card, &serde_json::json!("随便")),
            HookOutcome::Keep(_)
        ));
    }

    #[test]
    fn a_broken_hook_keeps_the_original_and_says_why() {
        let card = item("原标题");
        // 空标题会被归一化闸拒绝。
        let outcome = apply_hook(&card, &serde_json::json!({"title": "   "}));
        let HookOutcome::Failed { item, error } = outcome else {
            panic!("应当报错但保留原推送");
        };
        assert_eq!(item.title, "原标题");
        assert!(!error.is_empty());
    }

    #[test]
    fn the_hook_guard_is_per_thread() {
        assert!(!in_hook());
        {
            let _guard = HookGuard::enter();
            assert!(in_hook());
        }
        assert!(!in_hook());
    }

    #[test]
    fn rules_round_trip_through_the_settings_file() {
        let raw = r#"[
            {"name":"丢垃圾","match":{"group":"ci","tags":["nightly"]},"action":{"action":"drop"}},
            {"name":"改标题","match":{"urgency":"critical"},"action":{"action":"rewrite","title":"严重"}}
        ]"#;
        let rules: Vec<IngressRule> = serde_json::from_str(raw).unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].action, RuleAction::Drop);
        assert_eq!(rules[0].matcher.tags, ["nightly"]);
        assert_eq!(
            rules[1].action,
            RuleAction::Rewrite(Rewrite {
                title: Some("严重".into()),
                ..Rewrite::default()
            })
        );
        assert_eq!(rules[1].matcher.urgency, Some(Urgency::Critical));
    }

    #[test]
    fn the_shared_config_can_be_swapped_at_runtime() {
        let shared = SharedConfig::default();
        assert!(shared.get().rules.is_empty());
        shared.set(IngressConfig {
            rules: vec![rule(
                RuleMatch::default(),
                RuleAction::Rewrite(Rewrite {
                    title: Some("x".into()),
                    ..Rewrite::default()
                }),
            )],
            hook: Some("on_ingress".into()),
            ..Default::default()
        });
        assert_eq!(shared.get().rules.len(), 1);
        assert_eq!(shared.get().hook.as_deref(), Some("on_ingress"));
    }

    /// 只记推送、不做别的假宿主。
    struct NoopHost;

    impl ScriptHost for NoopHost {
        fn push(&mut self, _fields: Value) -> String {
            "displayed".into()
        }
        fn clear(&mut self, _group: Option<String>) {}
    }

    fn gate_with(rules: Vec<IngressRule>, hook: Option<String>) -> (Gate, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-ingress-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let scripts = Arc::new(ScriptEngine::new(dir.clone()));
        let config = SharedConfig::new(IngressConfig {
            rules,
            hook,
            ..Default::default()
        });
        (Gate::new(Arc::new(config), scripts), dir)
    }

    #[test]
    fn the_gate_drops_what_the_rules_reject() {
        let (gate, _dir) = gate_with(
            vec![rule(
                RuleMatch {
                    group: Some("spam".into()),
                    ..RuleMatch::default()
                },
                RuleAction::Drop,
            )],
            None,
        );
        let mut host = NoopHost;
        let mut spam = item("广告");
        spam.group = Some("spam".into());
        assert!(matches!(gate.run(spam, &mut host), GateOutcome::Drop));

        let mut fine = item("正常");
        fine.group = Some("ci".into());
        assert!(matches!(gate.run(fine, &mut host), GateOutcome::Pass(_)));
    }

    #[test]
    fn the_gate_rewrites_before_the_actor_sees_it() {
        let (gate, _dir) = gate_with(
            vec![rule(
                RuleMatch::default(),
                RuleAction::Rewrite(Rewrite {
                    title: Some("改过的标题".into()),
                    ..Rewrite::default()
                }),
            )],
            None,
        );
        let mut host = NoopHost;
        let GateOutcome::Pass(passed) = gate.run(item("原标题"), &mut host) else {
            panic!("应当放行");
        };
        assert_eq!(passed.title, "改过的标题");
    }

    #[test]
    fn the_gate_runs_the_hook_and_honours_its_drop() {
        let (gate, dir) = gate_with(Vec::new(), Some("on_ingress".into()));
        std::fs::write(
            dir.join("on_ingress.js"),
            r#"
            if (input.title === "不要") { return { drop: true }; }
            return { title: "钩子改的", group: "hooked" };
            "#,
        )
        .unwrap();
        let mut host = NoopHost;
        assert!(matches!(
            gate.run(item("不要"), &mut host),
            GateOutcome::Drop
        ));
        let GateOutcome::Pass(passed) = gate.run(item("要的"), &mut host) else {
            panic!("应当放行");
        };
        assert_eq!(passed.title, "钩子改的");
        assert_eq!(passed.group.as_deref(), Some("hooked"));
    }

    #[test]
    fn a_missing_hook_file_is_skipped_quietly() {
        let (gate, _dir) = gate_with(Vec::new(), Some("on_ingress".into()));
        let mut host = NoopHost;
        let GateOutcome::Pass(passed) = gate.run(item("普通"), &mut host) else {
            panic!("应当放行");
        };
        assert_eq!(passed.title, "普通");
    }

    #[test]
    fn a_broken_hook_lets_the_push_through() {
        let (gate, dir) = gate_with(Vec::new(), Some("on_ingress".into()));
        std::fs::write(dir.join("on_ingress.js"), "this is not javascript {{{").unwrap();
        let mut host = NoopHost;
        let GateOutcome::Pass(passed) = gate.run(item("普通"), &mut host) else {
            panic!("钩子坏了不该让通知消失");
        };
        assert_eq!(passed.title, "普通");
    }
}
