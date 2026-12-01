//! 横幅卡片内容：挂在 gpui-component `Notification::content` 上的自定义元素。
//!
//! 组件库负责卡片外壳（圆角、阴影、关闭按钮、入退场、栈层叠），这里只画
//! 卡片**里面**的东西：来源行、标题、正文、状态行、动作按钮行、内联批注输入。
//! Markdown 不在这里富文本渲染——横幅是提醒，不是阅读器；一个极简的
//! 纯文本降级（`plain_text`）足够让 `**加粗**` 不以星号示人。

use gpui_kit::{
    component::{
        ActiveTheme as _, ElementExt as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use uuid::Uuid;

use crate::center::NotificationCenter;
use crate::model::{ActionKind, CardPayload};

/// 正文最多显示这么多行；再多就在窗口边界外了（横幅窗口按此高度定尺）。
pub const BODY_MAX_LINES: usize = 4;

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

#[derive(IntoElement)]
pub struct ToastCardContent {
    pub item: CardPayload,
    pub center: WeakEntity<NotificationCenter>,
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

impl RenderOnce for ToastCardContent {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let item = self.item.clone();
        let id_for_measure = item.id;
        let center_measure = self.center.clone();
        let comment = self
            .center
            .upgrade()
            .and_then(|center| center.read(cx).comment_input_for(item.id));

        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let danger = theme.danger;
        let source_color = if item.urgency == crate::model::Urgency::Critical {
            danger
        } else {
            muted
        };
        let source = item
            .grouping_key()
            .map(str::to_owned)
            .unwrap_or_else(|| "通知".to_owned());

        v_flex()
            .w_full()
            .relative()
            .gap_1()
            // 把内容高度报给 actor：窗口要贴合卡片栈，材质才只盖住卡片。
            .on_prepaint(move |bounds, _, cx| {
                let _ = center_measure.update(cx, |center, cx| {
                    center.card_measured(id_for_measure, f32::from(bounds.size.height), cx)
                });
            })
            // 来源行：应用名/分组 + ×N + 标签。
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .text_xs()
                    .text_color(source_color)
                    .child(source)
                    .when(item.occurrences > 1, |this| {
                        this.child(format!("×{}", item.occurrences))
                    })
                    .children(
                        item.tags
                            .iter()
                            .map(|tag| div().text_xs().text_color(muted).child(format!("#{tag}"))),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .line_clamp(2)
                    .child(item.title.clone()),
            )
            .when(!item.body_markdown.trim().is_empty(), |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(theme.foreground.opacity(0.85))
                        .line_clamp(BODY_MAX_LINES)
                        .child(plain_text(&item.body_markdown)),
                )
            })
            .when_some(item.island.clone(), |this, island| {
                this.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .text_color(muted)
                        .when_some(island.text, |this, text| this.child(text))
                        .when_some(island.progress, |this, progress| {
                            this.child(
                                div()
                                    .flex_1()
                                    .h_1()
                                    .rounded_full()
                                    .bg(theme.secondary)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(progress as f32))
                                            .rounded_full()
                                            .bg(theme.primary),
                                    ),
                            )
                        }),
                )
            })
            .when(!item.actions.is_empty(), |this| {
                this.child(h_flex().flex_wrap().gap_2().mt_1().children(
                    item.actions.iter().enumerate().map(|(index, action)| {
                        action_button(&self.center, item.id, index, &action.label)
                    }),
                ))
            })
            .when_some(comment, |this, input: Entity<InputState>| {
                let center = self.center.clone();
                let cancel_center = self.center.clone();
                let id = item.id;
                this.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .mt_1()
                        .child(div().flex_1().child(Input::new(&input)))
                        .child(
                            Button::new("comment-send")
                                .small()
                                .primary()
                                .label("发送")
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = center.update(cx, |center, cx| {
                                        center.submit_comment(id, window, cx)
                                    });
                                }),
                        )
                        .child(
                            Button::new("comment-cancel")
                                .small()
                                .ghost()
                                .label("取消")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let _ = cancel_center
                                        .update(cx, |center, cx| center.cancel_comment(cx));
                                }),
                        ),
                )
            })
    }
}

/// 一条动作的简短说明（tooltip / 历史面板辅助文本用）。
pub fn action_hint(kind: &ActionKind) -> &'static str {
    match kind {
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
}
