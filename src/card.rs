//! 横幅文案，不是卡片。
//!
//! 卡片由 gpui-kit [`Notification`](gpui_kit::component::notification::Notification)
//! 自己画：外壳、图标、标题、正文、关闭按钮、单个动作按钮、入退场和栈层叠。
//! 这里只准备它要的字符串，以及它没有的那一行批注输入（走它公开的 `content` 槽，
//! 没有草稿时不挂）。历史列表面板不是 toast，不走这个组件。

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::NotificationType,
    },
    prelude::FluentBuilder as _,
    *,
};
use uuid::Uuid;

use crate::center::{Command, NotificationCenter};
use crate::model::{
    ActionKind, ActionOption, CardPayload, NotificationAction, StatusLine, Urgency,
};

/// `Notification` 外壳：`py_3p5`（28px）+ `border_1`（2px）。
const CARD_CHROME: f32 = 30.0;
/// `text_sm` 按 20px 一行估。标题和正文都是这个字号。
const LINE_HEIGHT: f32 = 20.0;
/// 动作按钮在右侧。单行标题比按钮矮，有动作时不低于这个高度。
const ACTION_MIN_HEIGHT: f32 = 62.0;
/// 批注输入行。只在草稿打开时加上。
const COMMENT_ROW: f32 = 40.0;
/// 下拉选项行。选项按钮走 content 槽，卡片因此高一行。
pub const OPTION_ROW: f32 = 36.0;
/// critical 的「稍后」，以及有分组时的「静音此组」。两个都是系统按钮，
/// 并排占 content 槽里的同一行，不各高一次。
const LATER_ROW: f32 = 36.0;
/// 菜单项的行高（组件库 popup-menu 的实测值）。
pub const MENU_ITEM_HEIGHT: f32 = 26.0;
/// 菜单的上下内边距。
pub const MENU_PADDING: f32 = 10.0;
/// 菜单与卡片之间的余量。
pub const MENU_MARGIN: f32 = 24.0;
/// 有类型图标时，一行大约排得下的字。估少一点，窗口略高，避免裁字。
const CHARS_WITH_ACTION: usize = 14;
const CHARS_WITHOUT_ACTION: usize = 18;

/// Markdown → 纯文本的最小降级：围栏、标题井号、强调符号、链接语法。
/// 列表符号保留（它承载语义），代码块保留原文。
pub fn plain_text(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut in_fence = false;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let mut line = if in_fence {
            line.to_owned()
        } else {
            let stripped = trimmed.trim_start_matches('#').trim_start();
            stripped
                .replace("**", "")
                .replace("__", "")
                .replace('`', "")
                .replace("~~", "")
        };
        if line.len() > 240 && !in_fence {
            // 一行超长（无空格的日志/URL）会把卡片撑成一条竖线。
            line = format!("{}…", line.chars().take(240).collect::<String>());
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// 交给 `Notification::title` / `message` / `with_type` 的那一份。
#[derive(Clone, Debug)]
pub struct ToastCopy {
    pub title: String,
    pub message: Option<String>,
    pub kind: NotificationType,
}

pub fn toast_copy(item: &CardPayload, body_max_lines: usize) -> ToastCopy {
    let mut title = if !item.title.trim().is_empty() {
        item.title.trim().to_owned()
    } else if let Some(key) = item.grouping_key() {
        key.to_owned()
    } else {
        "通知".to_owned()
    };
    if item.occurrences > 1 {
        title.push_str(&format!(" ×{}", item.occurrences));
    }

    let mut parts = Vec::new();
    // 分组只在没被拿去当标题时出现。组件没有单独的来源行。
    if !item.title.trim().is_empty()
        && let Some(key) = item.grouping_key()
    {
        parts.push(key.to_owned());
    }
    let body = plain_text(&item.body_markdown);
    if !body.is_empty() {
        parts.push(clamp_lines(&body, body_max_lines));
    }
    if let Some(island) = item.island.as_ref().and_then(island_line) {
        parts.push(island);
    }
    if !item.tags.is_empty() {
        parts.push(
            item.tags
                .iter()
                .map(|tag| format!("#{tag}"))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    // 组件只有一个动作槽，横幅挂第一个。其余留在历史面板，这里只报个数。
    if item.actions.len() > 1 {
        parts.push(format!("另有 {} 个动作", item.actions.len() - 1));
    }

    ToastCopy {
        title,
        message: if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        },
        kind: match item.urgency {
            Urgency::Critical => NotificationType::Error,
            Urgency::Low | Urgency::Normal => NotificationType::Info,
        },
    }
}

/// 组件库卡片的估算高度。没有自绘内容可以实测，窗口按这个贴合。
pub fn toast_card_height(
    copy: &ToastCopy,
    has_action: bool,
    commenting: bool,
    has_options: bool,
    later: bool,
    group_silence: bool,
) -> f32 {
    let width = if has_action {
        CHARS_WITH_ACTION
    } else {
        CHARS_WITHOUT_ACTION
    };
    let mut lines = wrapped_lines(&copy.title, width).max(1);
    if let Some(message) = &copy.message {
        lines += wrapped_lines(message, width);
    }
    let mut height = CARD_CHROME + lines as f32 * LINE_HEIGHT + 4.0;
    if has_action {
        height = height.max(ACTION_MIN_HEIGHT);
    }
    if commenting {
        height += COMMENT_ROW;
    }
    if has_options {
        height += OPTION_ROW;
    }
    // 「稍后」和「静音此组」并排，有其中一个就多这一行，两个都有也不再加。
    if later || group_silence {
        height += LATER_ROW;
    }
    height
}

fn wrapped_lines(text: &str, chars_per_line: usize) -> usize {
    let width = chars_per_line.max(1);
    text.lines()
        .map(|line| line.chars().count().max(1).div_ceil(width))
        .sum()
}

fn clamp_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if max == 0 || lines.len() <= max {
        return text.to_owned();
    }
    let mut kept = lines[..max - 1].join("\n");
    if !kept.is_empty() {
        kept.push('\n');
    }
    kept.push('…');
    kept
}

fn island_line(island: &StatusLine) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(text) = island
        .text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        parts.push(text.to_owned());
    }
    if let Some(progress) = island.progress {
        parts.push(format!(
            "{}%",
            (progress.clamp(0.0, 1.0) * 100.0).round() as i32
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

/// 横幅上的分组静音。和历史行的按钮是同一条命令：60 分钟租约，再点解除。
/// 不写入设置，也不把这张还在屏上的卡片收掉。
pub fn group_silence_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    group: &str,
    silenced: bool,
) -> Button {
    let center = center.clone();
    let group = group.to_owned();
    let minutes = if silenced { None } else { Some(60.0) };
    Button::new(SharedString::from(format!("toast-silence-{card}")))
        .label(if silenced {
            "解除此组"
        } else {
            "静音此组"
        })
        .small()
        .ghost()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.handle_command(
                    Command::SilenceGroup {
                        group: group.clone(),
                        minutes,
                    },
                    cx,
                );
            });
        })
}

/// 阻塞中的 critical 才有的系统按钮。点了立刻结束阻塞，改跑稍后倒计时。
/// 不进入发送方的 `actions`，也不冒泡成一次「点卡片」。
pub fn later_button(center: &WeakEntity<NotificationCenter>, card: Uuid) -> Button {
    let center = center.clone();
    Button::new(ElementId::NamedInteger("later".into(), 0))
        .label("稍后")
        .small()
        .ghost()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.handle_command(Command::Snooze(card), cx)
            });
        })
}

/// 动作按钮：点了先截断冒泡（卡片本体的 on_click 是「点了就读/关闭」），
/// 再交给 actor 决定要不要先要批注。
pub fn action_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    index: usize,
    label: &str,
) -> Button {
    let center = center.clone();
    let id = card;
    Button::new(ElementId::NamedInteger("action".into(), index as u64))
        .label(label.to_owned())
        .small()
        .outline()
        .on_click(move |_, window, cx| {
            // 卡片本体的 on_click 是「点了就读/打开并关闭」；按钮是另一个
            // 意图，不能让它冒泡成一次 tap。
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.action_clicked(id, index, window, cx)
            });
        })
}

/// 带下拉列表的动作按钮：点开是一列选项，挑一项就把选择送回发送方。
///
/// 组件的 action 槽只收 `Button`，装不下带菜单的按钮——所以这个走 content 槽，
/// 横幅窗口也因此多出一行（见 [`OPTION_ROW`]）。
pub fn option_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    index: usize,
    label: &str,
    options: &[ActionOption],
    anchor: Anchor,
) -> AnyElement {
    let center = center.clone();
    let items: Vec<ActionOption> = options.to_vec();
    let id = card;
    let menu_center = center.clone();
    Button::new(ElementId::NamedInteger("option".into(), index as u64))
        .label(label.to_owned())
        .small()
        .outline()
        .dropdown_caret(true)
        // 卡片本体的 on_click 是「点了就读/关闭」：按钮是另一个意图，
        // 不能让它冒泡成一次 tap（否则菜单刚开就被卡片关掉）。
        .on_click(|_, _, cx| cx.stop_propagation())
        .dropdown_menu_with_anchor(anchor, move |menu, _, _| {
            items.iter().fold(menu, |menu, option| {
                let center = menu_center.clone();
                let option = option.clone();
                menu.item(PopupMenuItem::new(option.label.clone()).on_click(
                    move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = center.update(cx, |center, cx| {
                            center.select_option(id, index, option.clone(), window, cx)
                        });
                    },
                ))
            })
        })
        .on_open_change(move |open, _, cx| {
            let _ = center.update(cx, |center, cx| center.set_option_menu_open(id, *open, cx));
        })
        .into_any_element()
}

/// 批注输入。只在组件的 `content` 槽里出现，不替代卡片本身。
///
/// `option` 是用户在下拉列表里挑的那一项——写批注时也看得见挑了什么。
#[derive(IntoElement)]
pub struct CommentEntry {
    pub card: Uuid,
    pub input: Entity<InputState>,
    pub option: Option<ActionOption>,
    pub center: WeakEntity<NotificationCenter>,
}

impl RenderOnce for CommentEntry {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.card;
        let center = self.center.clone();
        let cancel_center = self.center.clone();
        let theme = cx.theme().clone();
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .mt_1()
            .when_some(self.option.clone(), |this, option| {
                this.child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme.primary)
                        .text_color(theme.primary_foreground)
                        .text_xs()
                        .child(option.label),
                )
            })
            .child(div().flex_1().child(Input::new(&self.input)))
            .child(
                Button::new("comment-send")
                    .small()
                    .primary()
                    .label("发送")
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ =
                            center.update(cx, |center, cx| center.submit_comment(id, window, cx));
                    }),
            )
            .child(
                Button::new("comment-cancel")
                    .small()
                    .ghost()
                    .label("取消")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = cancel_center.update(cx, |center, cx| center.cancel_comment(cx));
                    }),
            )
    }
}

/// 一条动作的简短说明（tooltip / 历史面板辅助文本用）。
pub fn action_hint(action: &NotificationAction) -> &'static str {
    if !action.options.is_empty() {
        return "挑一项后回调发送方";
    }
    match &action.kind {
        ActionKind::Url { .. } => "打开链接",
        ActionKind::Script { .. } => "运行脚本",
        ActionKind::Callback { .. } => "回调发送方",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn plain_text_strips_markdown_noise() {
        assert_eq!(plain_text("**main** 已通过检查"), "main 已通过检查");
        assert_eq!(plain_text("## 标题\n- a\n- b"), "标题\n- a\n- b");
        assert_eq!(plain_text("```\nls -la\n```"), "ls -la");
        assert_eq!(plain_text("`code` and ~~gone~~"), "code and gone");
        assert_eq!(plain_text("   "), "");
    }

    #[::core::prelude::v1::test]
    fn plain_text_truncates_runaway_lines() {
        let long = "x".repeat(500);
        let out = plain_text(&long);
        assert_eq!(out.chars().count(), 241);
        assert!(out.ends_with('…'));
    }

    fn action(label: &str) -> crate::model::NotificationAction {
        crate::model::NotificationAction {
            label: label.into(),
            kind: ActionKind::Url {
                url: "https://x.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
        }
    }

    #[::core::prelude::v1::test]
    fn toast_copy_uses_component_fields_not_a_drawn_card() {
        let mut item = CardPayload::minimal("  构建失败  ");
        item.body_markdown = "**main** 未通过".into();
        item.group = Some("ci".into());
        item.tags = vec!["rust".into()];
        item.occurrences = 2;
        item.urgency = Urgency::Critical;
        item.island = Some(StatusLine {
            text: Some("deploying".into()),
            icon: None,
            progress: Some(0.4),
        });
        item.actions = vec![action("通过"), action("拒绝")];

        let copy = toast_copy(&item, 4);
        assert_eq!(copy.title, "构建失败 ×2");
        assert_eq!(
            copy.message.as_deref(),
            Some("ci\nmain 未通过\ndeploying 40%\n#rust\n另有 1 个动作")
        );
        assert!(matches!(copy.kind, NotificationType::Error));
    }

    #[::core::prelude::v1::test]
    fn empty_title_falls_back_without_repeating_the_group() {
        let mut item = CardPayload::minimal("   ");
        item.group = Some("mail".into());
        let copy = toast_copy(&item, 4);
        assert_eq!(copy.title, "mail");
        assert_eq!(copy.message, None);
        assert!(matches!(copy.kind, NotificationType::Info));

        let bare = toast_copy(&CardPayload::minimal(""), 4);
        assert_eq!(bare.title, "通知");
    }

    #[::core::prelude::v1::test]
    fn long_body_is_clamped_before_it_reaches_the_component() {
        let mut item = CardPayload::minimal("t");
        item.body_markdown = "a\nb\nc\nd\ne".into();
        let copy = toast_copy(&item, 4);
        assert_eq!(copy.message.as_deref(), Some("a\nb\nc\n…"));
        let shorter = toast_copy(&item, 2);
        assert_eq!(shorter.message.as_deref(), Some("a\n…"));
    }

    #[::core::prelude::v1::test]
    fn height_grows_with_text_action_and_comment() {
        let short = ToastCopy {
            title: "hi".into(),
            message: None,
            kind: NotificationType::Info,
        };
        let tall = ToastCopy {
            title: "hi".into(),
            message: Some("one\ntwo".into()),
            kind: NotificationType::Info,
        };
        assert!(
            toast_card_height(&tall, false, false, false, false, false)
                > toast_card_height(&short, false, false, false, false, false)
        );
        assert!(toast_card_height(&short, true, false, false, false, false) >= ACTION_MIN_HEIGHT);
        assert!(
            toast_card_height(&short, true, true, false, false, false)
                >= toast_card_height(&short, true, false, false, false, false) + COMMENT_ROW
        );
        assert!(
            toast_card_height(&short, false, false, true, false, false)
                >= toast_card_height(&short, false, false, false, false, false) + OPTION_ROW,
            "带选项的卡片要多一行"
        );
        assert!(
            toast_card_height(&short, false, false, false, true, false)
                >= toast_card_height(&short, false, false, false, false, false) + LATER_ROW,
            "稍后按钮要多一行"
        );
        assert!(
            toast_card_height(&short, false, false, false, false, true)
                >= toast_card_height(&short, false, false, false, false, false) + LATER_ROW,
            "分组静音要多一行"
        );
        assert_eq!(
            toast_card_height(&short, false, false, false, true, true),
            toast_card_height(&short, false, false, false, true, false),
            "稍后和静音并排，不再多一行"
        );
    }
}
