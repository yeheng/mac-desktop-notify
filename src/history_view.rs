//! 历史面板（通知中心）：按时间倒序列出历史，每行可点已读、执行动作、删除；
//! 头部有未读数、静默开关、全部已读、清除全部。数据全部镜像自 actor
//! （`cx.observe` 中心实体 → 重绘），自己不存状态。

use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        empty::{Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle},
        h_flex,
        input::{Input, InputState},
        separator::Separator,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use uuid::Uuid;

use crate::card::{action_hint, option_button, plain_text};
use crate::center::{Command, NotificationCenter, refresh_appearance};
use crate::model::CardPayload;
use crate::timefmt::{format_timestamp, now_epoch};

pub struct HistoryView {
    center: Entity<NotificationCenter>,
    _subscriptions: Vec<Subscription>,
}

impl HistoryView {
    pub fn new(
        center: Entity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&center, |_, _, cx| cx.notify());
        let appearance_center = center.clone();
        let appearance = window.observe_window_appearance(move |window, cx| {
            let config = appearance_center.read(cx).config.clone();
            refresh_appearance(&config, Some(window), cx);
        });
        Self {
            center,
            _subscriptions: vec![observe, appearance],
        }
    }

    fn send(&self, cx: &mut App, command: Command) {
        self.center
            .update(cx, |center, cx| center.handle_command(command, cx));
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let unread = self.center.read(cx).unread_count();
        let silenced = self
            .center
            .read(cx)
            .is_silenced(cx.background_executor().now());
        let center = self.center.clone();

        h_flex()
            .w_full()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_lg().font_semibold().child("通知"))
                    .when(unread > 0, |this| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_full()
                                .text_xs()
                                .font_semibold()
                                .bg(theme.primary)
                                .text_color(theme.primary_foreground)
                                .child(format!("{unread} 未读")),
                        )
                    })
                    .when(silenced, |this| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_full()
                                .text_xs()
                                .bg(theme.muted)
                                .text_color(theme.muted_foreground)
                                .child("静默中"),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("toggle-silence")
                    .small()
                    .outline()
                    .icon(IconName::Bell)
                    .label(if silenced {
                        "解除静默"
                    } else {
                        "静默 1 小时"
                    })
                    .on_click(move |_, _, cx| {
                        center.update(cx, |center, cx| {
                            center.handle_command(Command::ToggleSilence, cx)
                        });
                    }),
            )
            .child(
                Button::new("open-settings")
                    .small()
                    .ghost()
                    .icon(IconName::Settings)
                    .tooltip("设置")
                    .on_click(|_, _, cx| crate::open_settings_window(cx)),
            )
            .child(
                Button::new("mark-all-read")
                    .small()
                    .ghost()
                    .icon(IconName::Check)
                    .label("全部已读")
                    .disabled(unread == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.send(cx, Command::MarkAllRead))),
            )
            .child(
                Button::new("clear-history")
                    .small()
                    .ghost()
                    .icon(IconName::Delete)
                    .label("清除")
                    .on_click(cx.listener(|this, _, _, cx| this.send(cx, Command::ClearHistory))),
            )
    }
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let center = self.center.read(cx);
        let items: Vec<CardPayload> = center.history().to_vec();
        let read: std::collections::HashSet<Uuid> = center.read_ids().iter().copied().collect();
        let live_ids: std::collections::HashSet<Uuid> =
            center.live().iter().map(|c| c.item.id).collect();
        let now = now_epoch();

        let theme = cx.theme();
        let list = if items.is_empty() {
            v_flex().flex_1().child(
                Empty::new()
                    .header(
                        EmptyHeader::new()
                            .title(EmptyTitle::new().child("没有通知"))
                            .description(
                                EmptyDescription::new()
                                    .child("向 127.0.0.1:4770/v1/push 发一条试试，它会出现在这里。"),
                            ),
                    )
                    .content(EmptyContent::new().child(
                        div().text_xs().text_color(theme.muted_foreground).font_family(
                            theme.mono_font_family.clone(),
                        ).child(r#"curl -d '{"title":"你好"}' http://127.0.0.1:4770/v1/push"#),
                    )),
            )
            .into_any_element()
        } else {
            v_flex()
                .id("history-list")
                .flex_1()
                .overflow_y_scroll()
                .children(items.into_iter().rev().map(|item| HistoryRow {
                    item: item.clone(),
                    read: read.contains(&item.id),
                    live: live_ids.contains(&item.id),
                    now,
                    center: self.center.clone(),
                }))
                .into_any_element()
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.header(cx))
            .child(Separator::horizontal())
            .child(list)
    }
}

#[derive(IntoElement)]
struct HistoryRow {
    item: CardPayload,
    read: bool,
    live: bool,
    now: i64,
    center: Entity<NotificationCenter>,
}

impl RenderOnce for HistoryRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let id = self.item.id;
        let comment = self.center.read(cx).comment_input_for(id);
        let center = self.center.clone();
        let center_row = self.center.clone();

        h_flex()
            .id(ElementId::Uuid(id))
            .group("")
            .w_full()
            .items_start()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(theme.border.opacity(0.5))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                center_row.update(cx, |center, cx| center.handle_command(Command::Tap(id), cx));
            })
            .child(
                div()
                    .size_2()
                    .mt_1p5()
                    .rounded_full()
                    .bg(theme.primary)
                    .when(self.read, |this| this.invisible()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.item.grouping_key().unwrap_or("通知").to_owned())
                            .when(self.item.occurrences > 1, |this| {
                                this.child(format!("×{}", self.item.occurrences))
                            })
                            .when(self.live, |this| this.child("· 屏上"))
                            .child(div().flex_1())
                            .child(format_timestamp(self.item.timestamp, self.now)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .when(!self.read, |this| this.font_semibold())
                            .line_clamp(2)
                            .child(self.item.title.clone()),
                    )
                    .when(!self.item.body_markdown.trim().is_empty(), |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .line_clamp(3)
                                .child(plain_text(&self.item.body_markdown)),
                        )
                    })
                    .when(!self.item.tags.is_empty(), |this| {
                        this.child(
                            h_flex()
                                .gap_1p5()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .children(self.item.tags.iter().map(|tag| format!("#{tag}"))),
                        )
                    })
                    .when(!self.item.actions.is_empty(), |this| {
                        this.child(h_flex().flex_wrap().gap_2().mt_1().children(
                            self.item.actions.iter().enumerate().map(|(index, action)| {
                                let center = self.center.clone();
                                if action.options.is_empty() {
                                    Button::new(ElementId::NamedInteger(
                                        "history-action".into(),
                                        index as u64,
                                    ))
                                    .label(action.label.clone())
                                    .small()
                                    .outline()
                                    .tooltip(action_hint(action))
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        center.update(cx, |center, cx| {
                                            center.action_clicked(id, index, window, cx)
                                        });
                                    })
                                    .into_any_element()
                                } else {
                                    // 带选项的动作是下拉：挑一项才执行。
                                    option_button(
                                        &center.downgrade(),
                                        id,
                                        index,
                                        &action.label,
                                        &action.options,
                                        Anchor::TopRight,
                                    )
                                }
                            }),
                        ))
                    })
                    .when_some(comment, |this, input: Entity<InputState>| {
                        let center = self.center.clone();
                        let cancel_center = self.center.clone();
                        this.child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .mt_1()
                                .child(div().flex_1().child(Input::new(&input)))
                                .child(
                                    Button::new("history-comment-send")
                                        .small()
                                        .primary()
                                        .label("发送")
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            center.update(cx, |center, cx| {
                                                center.submit_comment(id, window, cx)
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("history-comment-cancel")
                                        .small()
                                        .ghost()
                                        .label("取消")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            cancel_center
                                                .update(cx, |center, cx| center.cancel_comment(cx));
                                        }),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .invisible()
                    .group_hover("", |this| this.visible())
                    .child(
                        Button::new("history-delete")
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .tooltip("删除")
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                center.update(cx, |center, cx| {
                                    center.handle_command(Command::RemoveHistory(id), cx)
                                });
                            }),
                    ),
            )
    }
}
