//! 外部通知的静态入口规则。
//! - **规则**（`settings.json` 的 `ingress.rules`）：声明式，同步。第一条命中的
//!   规则说了算——像防火墙，不像管道：两条规则都改标题时，结果不该取决于谁
//!   写在前面。能 `drop`（整条丢掉，连历史都不进）、`rewrite`（改字段）、
//!   `route`（只改分组）。

use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use crate::model::{CardPayload, Urgency};

/// 入口配置。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IngressConfig {
    pub rules: Vec<IngressRule>,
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
        let tags = crate::validator::norm_tag_list(
            tags.iter().map(|t| serde_json::Value::String(t.clone())),
        );
        if tags != item.tags {
            item.tags = tags;
            changed.push("tags".into());
        }
    }
    changed
}

/// 闸门的结论。
#[derive(Clone, Debug)]
pub enum GateOutcome {
    /// 放行（可能改过字段）。
    Pass(Box<CardPayload>),
    /// 丢掉：连历史都不进。
    Drop,
}

impl SharedConfig {
    pub fn run(&self, mut item: CardPayload) -> GateOutcome {
        let config = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if apply_rules(&config.rules, &mut item) == RuleOutcome::Drop {
            return GateOutcome::Drop;
        }
        GateOutcome::Pass(Box::new(item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn rewrite_preserves_task_identity_and_privacy() {
        let mut original = item("build");
        original.source = Some("Terminal".into());
        original.task_state = Some(crate::model::TaskState::Running);
        original.sensitive = true;
        let mut updated = original.clone();
        apply_rules(
            &[rule(
                RuleMatch::default(),
                RuleAction::Rewrite(Rewrite {
                    title: Some("new".into()),
                    ..Default::default()
                }),
            )],
            &mut updated,
        );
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
        });
        assert_eq!(shared.get().rules.len(), 1);
    }

    #[test]
    fn the_gate_drops_what_the_rules_reject() {
        let gate = SharedConfig::new(IngressConfig {
            rules: vec![rule(
                RuleMatch {
                    group: Some("spam".into()),
                    ..RuleMatch::default()
                },
                RuleAction::Drop,
            )],
        });
        let mut spam = item("广告");
        spam.group = Some("spam".into());
        assert!(matches!(gate.run(spam), GateOutcome::Drop));

        let mut fine = item("正常");
        fine.group = Some("ci".into());
        assert!(matches!(gate.run(fine), GateOutcome::Pass(_)));
    }

    #[test]
    fn the_gate_rewrites_before_the_actor_sees_it() {
        let gate = SharedConfig::new(IngressConfig {
            rules: vec![rule(
                RuleMatch::default(),
                RuleAction::Rewrite(Rewrite {
                    title: Some("改过的标题".into()),
                    ..Rewrite::default()
                }),
            )],
        });
        let GateOutcome::Pass(passed) = gate.run(item("原标题")) else {
            panic!("应当放行");
        };
        assert_eq!(passed.title, "改过的标题");
    }
}
