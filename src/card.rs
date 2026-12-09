//! 横幅文案与卡片交互组件。
//!
//! 卡片外壳由 gpui-kit [`Notification`](gpui_kit::component::notification::Notification)
//! 负责（入退场、关闭按钮、折叠栈）；动作按钮行、状态进度条（`island`）、批注输入、
//! 「稍后」「静音此组」和「重试」全部走它公开的 `content` 槽，这样：
//! 1. 1~3 个动作都能在横幅上直接点到，不再藏进历史面板；
//! 2. `content` 闭包现读 actor 状态，`window.refresh()` 即可原地刷新进度条和按钮状态。

use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, Theme,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::NotificationType,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use uuid::Uuid;

use crate::center::{Command, NotificationCenter};
use crate::model::{
    ActionKind, ActionOption, ActionResolution, ActionStyle, CardPayload, DeliveryState,
    NotificationAction, StatusLine, Urgency,
};

/// `Notification` 外壳：`py_3p5`（28px）+ `border_1`（2px）。
const CARD_CHROME: f32 = 30.0;
/// `text_sm` 按 20px 一行估。标题和正文都是这个字号。
const LINE_HEIGHT: f32 = 20.0;
/// 批注输入行。只在草稿打开时加上。
const COMMENT_ROW: f32 = 40.0;
/// 动作按钮行（1~3 个按钮横排，全部走 content 槽）。
pub const ACTION_ROW: f32 = 36.0;
/// `island` 状态行 + 进度条。
pub const ISLAND_ROW: f32 = 28.0;
/// critical 的「稍后」、分组静音、失败诊断卡的「重试」共用一行系统按钮。
const SYSTEM_ROW: f32 = 34.0;
/// 菜单项的行高（组件库 popup-menu 的实测值）。
pub const MENU_ITEM_HEIGHT: f32 = 26.0;
/// 菜单的上下内边距。
pub const MENU_PADDING: f32 = 10.0;
/// 菜单与卡片之间的余量。
pub const MENU_MARGIN: f32 = 24.0;
/// 有类型图标时，一行大约排得下的字。动作统一放 content 槽后正文总占满宽。
const CHARS_PER_LINE: usize = 18;

/// 正文的一块：围栏代码块（各行原样），或去掉 Markdown 记号的文字（一行一项）。
/// 代码块按行存而不是拼成一个字符串：空行、末尾换行在 join/split 之间会走样。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyBlock {
    Code(Vec<String>),
    Text(Vec<String>),
}

/// 把 Markdown 正文切成块：围栏代码块原样成块（围栏行自己和语言标注不进
/// 内容）；其余行去掉标题井号和强调符号，列表符号保留（它承载语义）。
/// 横幅的 [`plain_text`] 和历史面板的展开视图共用这一份解析。
pub fn body_blocks(markdown: &str) -> Vec<BodyBlock> {
    let mut blocks: Vec<BodyBlock> = Vec::new();
    let mut text: Vec<String> = Vec::new();
    let mut code: Option<Vec<String>> = None;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            if let Some(lines) = code.take() {
                blocks.push(BodyBlock::Code(lines));
            } else {
                flush_text(&mut text, &mut blocks);
                code = Some(Vec::new());
            }
            continue;
        }
        match &mut code {
            Some(lines) => lines.push(line.to_owned()),
            None => text.push(plain_line(line)),
        }
    }
    if let Some(lines) = code {
        blocks.push(BodyBlock::Code(lines));
    }
    flush_text(&mut text, &mut blocks);
    blocks
}

fn flush_text(text: &mut Vec<String>, blocks: &mut Vec<BodyBlock>) {
    if !text.is_empty() {
        blocks.push(BodyBlock::Text(std::mem::take(text)));
    }
}

fn plain_line(line: &str) -> String {
    line.trim_start()
        .trim_start_matches('#')
        .trim_start()
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .replace("~~", "")
}

/// Markdown → 纯文本的最小降级：各块按行拼起来，代码块保留原文。
pub fn plain_text(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    for block in body_blocks(markdown) {
        match block {
            BodyBlock::Code(lines) => {
                for line in lines {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            BodyBlock::Text(lines) => {
                for line in lines {
                    let mut line = line;
                    if line.len() > 240 {
                        // 一行超长（无空格的日志/URL）会把卡片撑成一条竖线。
                        line = format!("{}…", line.chars().take(240).collect::<String>());
                    }
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
    }
    out.trim_end().to_owned()
}

/// 交给 `Notification::title` / `message` / `with_type` 的那一份。
/// `kind` 为 `None` 表示 `Urgency::Low`（横幅改挂低调灰铃铛，与 `Normal` 拉开层次）。
#[derive(Clone, Debug)]
pub struct ToastCopy {
    pub title: String,
    pub message: Option<String>,
    pub kind: Option<NotificationType>,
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
    if !item.tags.is_empty() {
        parts.push(
            item.tags
                .iter()
                .map(|tag| format!("#{tag}"))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }

    ToastCopy {
        title,
        message: if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        },
        kind: match item.urgency {
            Urgency::Critical => Some(NotificationType::Error),
            Urgency::Normal => Some(NotificationType::Info),
            Urgency::Low => None,
        },
    }
}

/// 组件库卡片的估算高度。没有自绘内容可以实测，窗口按这个贴合。
/// `action_rows` 是动作按钮折成的行数（见 [`action_row_count`]）。
pub fn toast_card_height(
    copy: &ToastCopy,
    action_rows: usize,
    commenting: bool,
    has_island: bool,
    has_system_row: bool,
) -> f32 {
    let mut lines = wrapped_lines(&copy.title, CHARS_PER_LINE).max(1);
    if let Some(message) = &copy.message {
        lines += wrapped_lines(message, CHARS_PER_LINE);
    }
    let mut height = CARD_CHROME + lines as f32 * LINE_HEIGHT + 4.0;
    if has_island {
        height += ISLAND_ROW;
    }
    if commenting {
        height += COMMENT_ROW;
    } else {
        height += action_rows as f32 * ACTION_ROW;
    }
    if has_system_row {
        height += SYSTEM_ROW;
    }
    height
}

/// 动作按钮行能用的宽度：卡片宽度减去左右内边距（`px_4`）、边框，以及
/// 图标后面留给正文的左边距（`ps_6`）。再窄也要按 80px 估，免得估出 0 行。
pub fn action_row_width(card_width: f32) -> f32 {
    (card_width - 58.0).max(80.0)
}

/// 按钮之间的间距（`gap_1`）。
const BUTTON_GAP: f32 = 4.0;
/// small 按钮的左右内边距加边框（`px_2` × 2 + `border` × 2）。
const BUTTON_PADDING: f32 = 18.0;
/// 带下拉的按钮多一个箭头（图标 + 间距）。
const CARET_WIDTH: f32 = 20.0;
/// `text_sm`（14px）下一个拉丁字符与一个 CJK 字符的大致宽度。
const NARROW_CHAR: f32 = 7.5;
const WIDE_CHAR: f32 = 14.0;

/// small 动作按钮的估算宽度。
fn button_width(action: &NotificationAction) -> f32 {
    let text: f32 = action
        .label
        .chars()
        .map(|c| if c.is_ascii() { NARROW_CHAR } else { WIDE_CHAR })
        .sum();
    let caret = if action.options.is_empty() {
        0.0
    } else {
        CARET_WIDTH
    };
    text + BUTTON_PADDING + caret
}

/// 1~3 个动作按钮在这个行宽下折成几行。逐个往当前行里放，放不下就另起一行，
/// 与 `flex_wrap` 的排法一致。窗口高度按它算，估少了按钮会被窗口裁掉。
pub fn action_row_count(actions: &[NotificationAction], row_width: f32) -> usize {
    let mut rows = 0;
    let mut line = 0.0;
    let mut line_open = false;
    for action in actions {
        let width = button_width(action);
        let fits = line_open && line + BUTTON_GAP + width <= row_width;
        if fits {
            line += BUTTON_GAP + width;
        } else {
            rows += 1;
            line = width;
            line_open = true;
        }
    }
    rows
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

/// 把 `island.icon` 语义名映射到 Lucide 图标；未知名字当作 emoji / 短文本直接展示。
pub fn island_icon_name(raw: &str) -> Option<IconName> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "check" | "done" | "success" => Some(IconName::CircleCheck),
        "alert" | "warning" | "warn" => Some(IconName::TriangleAlert),
        "error" | "fail" | "x" => Some(IconName::CircleX),
        "info" => Some(IconName::Info),
        "bell" | "notify" => Some(IconName::Bell),
        "clock" | "timer" | "wait" => Some(IconName::Timer),
        "terminal" | "shell" | "cli" => Some(IconName::Terminal),
        "git" | "branch" | "git-branch" => Some(IconName::GitBranch),
        "loader" | "sync" | "refresh" => Some(IconName::Loader),
        "rocket" | "deploy" => Some(IconName::Rocket),
        "sparkles" | "ai" | "agent" => Some(IconName::Sparkles),
        "download" => Some(IconName::Download),
        "upload" => Some(IconName::Upload),
        _ => None,
    }
}

/// 渲染 `island` 状态行 + 真实进度条（横幅和历史面板共用）。
pub fn island_view(island: &StatusLine, theme: &Theme) -> AnyElement {
    let pct = island
        .progress
        .map(|p| (p.clamp(0.0, 1.0) * 100.0).round() as i32);
    let text = island
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let icon_raw = island
        .icon
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut header = h_flex()
        .w_full()
        .items_center()
        .gap_1p5()
        .text_xs()
        .text_color(theme.muted_foreground);

    if let Some(raw) = icon_raw {
        if let Some(name) = island_icon_name(&raw) {
            header = header.child(Icon::new(name).xsmall().text_color(theme.primary));
        } else {
            header = header.child(div().child(raw));
        }
    }
    if let Some(text) = text {
        header = header.child(div().flex_1().min_w_0().truncate().child(text));
    } else if pct.is_some() {
        header = header.child(div().flex_1());
    }
    if let Some(pct) = pct {
        header = header.child(div().flex_shrink_0().font_medium().child(format!("{pct}%")));
    }

    let mut box_el = v_flex().w_full().gap_1().mt_1().child(header);
    if let Some(progress) = island.progress {
        let fraction = progress.clamp(0.0, 1.0) as f32;
        box_el = box_el.child(
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(theme.muted)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .rounded_full()
                        .bg(theme.primary),
                ),
        );
    }
    box_el.into_any_element()
}

/// 统一按动作的视觉语义着色（横幅与历史共用）。
pub fn apply_action_style(button: Button, style: ActionStyle) -> Button {
    match style {
        ActionStyle::Primary => button.primary(),
        ActionStyle::Danger => button.danger(),
        ActionStyle::Default => button.outline(),
    }
}

/// 决策摘要文案：历史面板直接展示用户当初点了什么、选了哪一项、批注与送达状态。
pub fn resolution_summary(resolution: &ActionResolution) -> String {
    let mut head = format!("已选：{}", resolution.label);
    if let Some(option) = &resolution.option {
        head.push_str(&format!(" → {}", option.label));
    }
    if let Some(comment) = &resolution.comment {
        head.push_str(&format!("（「{comment}」）"));
    }
    match &resolution.delivery {
        DeliveryState::Done => head,
        DeliveryState::Pending => format!("{head} · 发送中…"),
        DeliveryState::Failed { reason } => format!("{head} · 失败：{reason}"),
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

/// 失败诊断卡上的一键重试按钮：带原选项和原批注重发失败的回调或脚本，并收掉诊断卡。
pub fn retry_button(
    center: &WeakEntity<NotificationCenter>,
    diagnostic_card: Uuid,
    original_card: Uuid,
) -> Button {
    let center = center.clone();
    Button::new(SharedString::from(format!("toast-retry-{diagnostic_card}")))
        .label("重试")
        .small()
        .primary()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = center.update(cx, |center, cx| {
                center.handle_command(Command::RetryAction(original_card), cx);
                center.handle_command(Command::RemoveHistory(vec![diagnostic_card]), cx);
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
    style: ActionStyle,
) -> Button {
    let center = center.clone();
    let id = card;
    apply_action_style(
        Button::new(ElementId::NamedInteger("action".into(), index as u64))
            .label(label.to_owned())
            .small(),
        style,
    )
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
pub fn option_button(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    index: usize,
    label: &str,
    style: ActionStyle,
    options: &[ActionOption],
    anchor: Anchor,
) -> AnyElement {
    let center = center.clone();
    let items: Vec<ActionOption> = options.to_vec();
    let id = card;
    let menu_center = center.clone();
    apply_action_style(
        Button::new(ElementId::NamedInteger("option".into(), index as u64))
            .label(label.to_owned())
            .small(),
        style,
    )
    .dropdown_caret(true)
    // 卡片本体的 on_click 是「点了就读/关闭」：按钮是另一个意图，
    // 不能让它冒泡成一次 tap（否则菜单刚开就被卡片关掉）。
    .on_click(|_, _, cx| cx.stop_propagation())
    .dropdown_menu_with_anchor(anchor, move |menu, _, _| {
        items.iter().fold(menu, |menu, option| {
            let center = menu_center.clone();
            let option = option.clone();
            menu.item(
                PopupMenuItem::new(option.label.clone()).on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = center.update(cx, |center, cx| {
                        center.select_option(id, index, option.clone(), window, cx)
                    });
                }),
            )
        })
    })
    .on_open_change(move |open, _, cx| {
        let _ = center.update(cx, |center, cx| {
            center.set_option_menu_open(id, index, *open, cx)
        });
    })
    .into_any_element()
}

/// 渲染横幅上的全部动作按钮行（普通按钮与下拉选项按钮可自由混排）。
pub fn action_buttons_row(
    center: &WeakEntity<NotificationCenter>,
    card: Uuid,
    actions: &[NotificationAction],
    anchor: Anchor,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap_1()
        .mt_1()
        .children(actions.iter().enumerate().map(|(index, action)| {
            if action.options.is_empty() {
                action_button(center, card, index, &action.label, action.style).into_any_element()
            } else {
                option_button(
                    center,
                    card,
                    index,
                    &action.label,
                    action.style,
                    &action.options,
                    anchor,
                )
            }
        }))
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
        return match &action.kind {
            ActionKind::Callback { .. } => "挑一项后回调发送方",
            ActionKind::Script { .. } => "挑一项后运行脚本",
            ActionKind::Url { .. } => "挑一项后写回执",
            ActionKind::FocusApp { .. } => "挑一项后切到该应用",
            ActionKind::Reply => "挑一项后回传发起方",
        };
    }
    match &action.kind {
        ActionKind::Url { .. } => "打开链接",
        ActionKind::Script { .. } => "运行脚本",
        ActionKind::Callback { .. } => "回调发送方",
        ActionKind::FocusApp { .. } => "切到该应用",
        ActionKind::Reply => "把选择回传给发起方",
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
        // 代码块里的长行不截：日志要原样可读。
        assert_eq!(
            plain_text(&format!("```\n{long}\n```")).chars().count(),
            500
        );
    }

    #[::core::prelude::v1::test]
    fn body_blocks_split_code_from_text_and_keep_lines_verbatim() {
        use BodyBlock::{Code, Text};
        let blocks = body_blocks("## 标题\n正文 `code`\n```rust\nfn main() {\n\n}\n```\n- a");
        assert_eq!(
            blocks,
            vec![
                Text(vec!["标题".into(), "正文 code".into()]),
                Code(vec!["fn main() {".into(), "".into(), "}".into()]),
                Text(vec!["- a".into()]),
            ],
            "围栏行和语言标注不进内容，代码里的空行原样保留"
        );
        // 没闭合的围栏：后面全是代码。
        assert_eq!(
            body_blocks("a\n```\nb\nc"),
            vec![Text(vec!["a".into()]), Code(vec!["b".into(), "c".into()])]
        );
        // 空代码块也成块，展开视图才知道这里有一段（空的）代码。
        assert_eq!(body_blocks("```\n```"), vec![Code(vec![])]);
        assert!(body_blocks("").is_empty());
    }

    fn action(label: &str) -> crate::model::NotificationAction {
        crate::model::NotificationAction {
            label: label.into(),
            kind: ActionKind::Url {
                url: "https://x.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }
    }

    #[::core::prelude::v1::test]
    fn toast_copy_distinguishes_urgency_and_delegates_island_and_actions_to_content() {
        let mut item = CardPayload::minimal("  构建失败  ");
        item.body_markdown = "**main** 未通过".into();
        item.group = Some("ci".into());
        item.tags = vec!["rust".into()];
        item.occurrences = 2;
        item.urgency = Urgency::Critical;
        item.island = Some(StatusLine {
            text: Some("deploying".into()),
            icon: Some("rocket".into()),
            progress: Some(0.4),
        });
        item.actions = vec![action("通过"), action("拒绝")];

        let copy = toast_copy(&item, 4);
        assert_eq!(copy.title, "构建失败 ×2");
        // island 和全部动作都改走 content 槽可视化组件，正文不再拼降级文本。
        assert_eq!(copy.message.as_deref(), Some("ci\nmain 未通过\n#rust"));
        assert!(matches!(copy.kind, Some(NotificationType::Error)));

        let mut low = CardPayload::minimal("后台同步");
        low.urgency = Urgency::Low;
        assert!(toast_copy(&low, 4).kind.is_none(), "Low 与 Normal 视觉分层");
    }

    #[::core::prelude::v1::test]
    fn empty_title_falls_back_without_repeating_the_group() {
        let mut item = CardPayload::minimal("   ");
        item.group = Some("mail".into());
        let copy = toast_copy(&item, 4);
        assert_eq!(copy.title, "mail");
        assert_eq!(copy.message, None);
        assert!(matches!(copy.kind, Some(NotificationType::Info)));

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
    fn resolution_summary_formats_option_comment_and_delivery_state() {
        let res = ActionResolution {
            action_index: 0,
            label: "部署".into(),
            option: Some(ActionOption {
                label: "生产".into(),
                value: "prod".into(),
            }),
            comment: Some("紧急修复".into()),
            decided_at: 1.0,
            delivery: DeliveryState::Failed {
                reason: "HTTP 500".into(),
            },
        };
        assert_eq!(
            resolution_summary(&res),
            "已选：部署 → 生产（「紧急修复」） · 失败：HTTP 500"
        );
    }

    #[::core::prelude::v1::test]
    fn height_grows_with_text_actions_island_comment_and_system_row() {
        let short = ToastCopy {
            title: "hi".into(),
            message: None,
            kind: Some(NotificationType::Info),
        };
        let tall = ToastCopy {
            title: "hi".into(),
            message: Some("one\ntwo".into()),
            kind: Some(NotificationType::Info),
        };
        let base = toast_card_height(&short, 0, false, false, false);
        assert!(toast_card_height(&tall, 0, false, false, false) > base);
        assert_eq!(
            toast_card_height(&short, 1, false, false, false),
            base + ACTION_ROW
        );
        assert_eq!(
            toast_card_height(&short, 2, false, false, false),
            base + ACTION_ROW * 2.0,
            "按钮折成两行就多一行的高度"
        );
        assert_eq!(
            toast_card_height(&short, 1, true, false, false),
            base + COMMENT_ROW,
            "批注草稿开着时动作按钮让位给输入行"
        );
        assert_eq!(
            toast_card_height(&short, 0, false, true, false),
            base + ISLAND_ROW
        );
        assert_eq!(
            toast_card_height(&short, 0, false, false, true),
            base + SYSTEM_ROW
        );
    }

    #[::core::prelude::v1::test]
    fn action_rows_follow_the_available_width() {
        // 默认 382px 宽的卡片：382 - 32（内边距）- 2（边框）- 24（图标后的左边距）。
        assert_eq!(action_row_width(382.0), 324.0);
        assert_eq!(action_row_width(20.0), 80.0, "再窄也按 80px 估");

        let short = [action("允许"), action("驳回")];
        assert_eq!(action_row_count(&short, 324.0), 1);

        // 没有动作就没有行。
        assert_eq!(action_row_count(&[], 324.0), 0);

        // 三个 24 字的长按钮各占一行：每个 24×14 + 18 = 354 > 324。
        let long_label = "长".repeat(24);
        let long = [
            action(&long_label),
            action(&long_label),
            action(&long_label),
        ];
        assert_eq!(action_row_count(&long, 324.0), 3);

        // 短的挨着长的放得下：46 + 4 + 242 = 292 ≤ 324。
        let mixed = [action("部署"), action("部署到生产环境并通知所有相关人员")];
        assert_eq!(action_row_count(&mixed, 324.0), 1);
        // 行宽不够就折行。
        assert_eq!(action_row_count(&mixed, 200.0), 2);

        // 带下拉的按钮多一个箭头：46 + 20 = 66。三个加起来 66 + 4 + 46 + 4 + 46 = 166。
        let mut dropdown = action("部署");
        dropdown.options.push(ActionOption {
            label: "生产".into(),
            value: "prod".into(),
        });
        let three = [dropdown, action("取消"), action("重试")];
        assert_eq!(action_row_count(&three, 166.0), 1);
        assert_eq!(action_row_count(&three, 160.0), 2);
    }

    #[::core::prelude::v1::test]
    fn island_icon_names_map_to_lucide_and_unknown_names_render_as_text() {
        assert!(matches!(
            island_icon_name(" Rocket "),
            Some(IconName::Rocket)
        ));
        assert!(matches!(island_icon_name("FAIL"), Some(IconName::CircleX)));
        assert!(island_icon_name("🚀").is_none());
        assert!(island_icon_name("").is_none());
    }
}
