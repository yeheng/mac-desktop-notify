//! 历史面板（通知中心）：按时间倒序列出历史。
//! 头部有未读数、静默开关、全部已读、清除全部。列表可以搜索、按状态筛选、
//! 勾选后改已读或删除。点一行仍是打开链接并标已读。
//! 数据全部镜像自 actor（`cx.observe` 中心实体 → 重绘）。
//! 面板自己只记清空确认、搜索、筛选、勾选和键盘光标。
//! 方向键移动光标，回车等于点当前行，Delete 删除勾选或当前行，
//! Esc 先取消清空确认、再取消勾选。搜索框有焦点时这些键不接管。

use std::collections::HashSet;

use gpui_kit::TestSupportExt as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        empty::{Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyTitle},
        h_flex,
        input::{Input, InputEvent, InputState},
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
use crate::timefmt::{format_timestamp, now_epoch, silence_label};

/// `occurrences` 是顶替次数，不是还能展开的堆叠。1 次没有可顶替的旧卡片。
pub fn replacement_label(occurrences: usize) -> Option<String> {
    match occurrences {
        0 | 1 => None,
        count => Some(format!("已顶替 {} 条", count - 1)),
    }
}

/// 列表筛选。搜索是另一层，两者同时生效。
#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryFilter {
    All,
    Unread,
    Withheld,
}

/// 标题、正文（去掉 Markdown 记号）、分组、标签。空白查询不过滤。
fn query_matches(item: &CardPayload, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    let query = query.to_lowercase();
    let mut haystack = item.title.to_lowercase();
    haystack.push(' ');
    haystack.push_str(&plain_text(&item.body_markdown).to_lowercase());
    if let Some(group) = item.grouping_key() {
        haystack.push(' ');
        haystack.push_str(&group.to_lowercase());
    }
    for tag in &item.tags {
        haystack.push(' ');
        haystack.push_str(&tag.to_lowercase());
    }
    haystack.contains(&query)
}

/// 日志是旧的在前。列表最新的在前，再套筛选和搜索。
fn visible_history(
    items: &[CardPayload],
    read: &HashSet<Uuid>,
    filter: HistoryFilter,
    query: &str,
) -> Vec<CardPayload> {
    items
        .iter()
        .rev()
        .filter(|item| {
            let status_ok = match filter {
                HistoryFilter::All => true,
                HistoryFilter::Unread => !read.contains(&item.id),
                HistoryFilter::Withheld => item.withheld,
            };
            status_ok && query_matches(item, query)
        })
        .cloned()
        .collect()
}

pub struct HistoryView {
    center: Entity<NotificationCenter>,
    query: Entity<InputState>,
    filter: HistoryFilter,
    selected: HashSet<Uuid>,
    /// 第一次点「清除」只进入确认，再点才清空。
    clear_armed: bool,
    /// 可见列表里的下标，0 是最新的一行。勾选是另一套，不跟光标走。
    cursor: usize,
    /// 列表容器的焦点。键只在它或它的子节点上才到得了这里。
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl HistoryView {
    pub fn new(
        center: Entity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&center, |this, center, cx| {
            let history = center.read(cx).history().to_vec();
            let read = center.read(cx).read_ids().clone();
            let query = this.query.read(cx).value().to_string();
            let len = visible_history(&history, &read, this.filter, &query).len();
            let ids: HashSet<Uuid> = history.iter().map(|item| item.id).collect();
            this.selected.retain(|id| ids.contains(id));
            let before = this.cursor;
            this.clamp_cursor(len);
            if this.cursor != before {
                this.list_scroll.scroll_to_item(this.cursor);
            }
            cx.notify();
        });
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索标题、正文、分组或标签"));
        let query_events = cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.cursor = 0;
                this.list_scroll.scroll_to_item(0);
                cx.notify();
            }
        });
        let appearance_center = center.clone();
        let appearance = window.observe_window_appearance(move |window, cx| {
            let config = appearance_center.read(cx).config.clone();
            refresh_appearance(&config, Some(window), cx);
        });
        let list_focus = cx.focus_handle();
        // 没人持有焦点时，键只发给窗口根，列表上的监听器收不到。
        // 打开面板就把焦点放在列表上，搜索框自己被点中之后会把焦点拿走。
        window.focus(&list_focus, cx);
        Self {
            center,
            query,
            filter: HistoryFilter::All,
            selected: HashSet::new(),
            clear_armed: false,
            cursor: 0,
            list_focus,
            list_scroll: ScrollHandle::new(),
            _subscriptions: vec![observe, query_events, appearance],
        }
    }

    /// 再次前置面板：取消还没确认的清空，并把键盘交回列表。
    /// 搜索框正在输入时不抢焦点。
    pub fn on_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.disarm_clear(cx);
        if self.query.focus_handle(cx).is_focused(window) {
            return;
        }
        window.focus(&self.list_focus, cx);
    }

    /// 再次前置面板时取消还没确认的清空。
    pub fn disarm_clear(&mut self, cx: &mut Context<Self>) {
        if !self.clear_armed {
            return;
        }
        self.clear_armed = false;
        cx.notify();
    }

    fn send(&self, cx: &mut App, command: Command) {
        self.center
            .update(cx, |center, cx| center.handle_command(command, cx));
    }

    fn set_filter(&mut self, filter: HistoryFilter, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.cursor = 0;
        self.list_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn visible_now(&self, cx: &App) -> Vec<CardPayload> {
        let query = self.query.read(cx).value().to_string();
        let center = self.center.read(cx);
        visible_history(center.history(), center.read_ids(), self.filter, &query)
    }

    fn clamp_cursor(&mut self, len: usize) {
        if len == 0 {
            self.cursor = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    fn set_cursor(&mut self, cursor: usize, cx: &mut Context<Self>) {
        self.cursor = cursor;
        self.list_scroll.scroll_to_item(cursor);
        cx.notify();
    }

    /// 搜索框有焦点时什么都不做，方向键留给输入。
    /// 回车只在列表自己持有焦点时等于点当前行：焦点在按钮上时，回车是那个按钮。
    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        if self.query.focus_handle(cx).is_focused(window) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let visible = self.visible_now(cx);
        self.clamp_cursor(visible.len());
        match key {
            "up" => {
                cx.stop_propagation();
                self.set_cursor(self.cursor.saturating_sub(1), cx);
            }
            "down" => {
                cx.stop_propagation();
                let next = if visible.is_empty() {
                    0
                } else {
                    (self.cursor + 1).min(visible.len() - 1)
                };
                self.set_cursor(next, cx);
            }
            "home" => {
                cx.stop_propagation();
                self.set_cursor(0, cx);
            }
            "end" => {
                cx.stop_propagation();
                self.set_cursor(visible.len().saturating_sub(1), cx);
            }
            "enter" => {
                if !self.list_focus.is_focused(window) {
                    return;
                }
                let Some(item) = visible.get(self.cursor) else {
                    return;
                };
                cx.stop_propagation();
                self.send(cx, Command::Tap(item.id));
            }
            "backspace" | "delete" => {
                let ids = if !self.selected.is_empty() {
                    self.selected.iter().copied().collect::<Vec<_>>()
                } else if let Some(item) = visible.get(self.cursor) {
                    vec![item.id]
                } else {
                    return;
                };
                cx.stop_propagation();
                self.send(cx, Command::RemoveHistory(ids));
            }
            "escape" => {
                if self.clear_armed {
                    cx.stop_propagation();
                    self.disarm_clear(cx);
                } else if !self.selected.is_empty() {
                    cx.stop_propagation();
                    self.selected.clear();
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.query.focus_handle(cx), cx);
    }

    fn toggle_visible(&mut self, visible: &[Uuid], cx: &mut Context<Self>) {
        if visible.is_empty() {
            return;
        }
        let all_selected = visible.iter().all(|id| self.selected.contains(id));
        if all_selected {
            for id in visible {
                self.selected.remove(id);
            }
        } else {
            self.selected.extend(visible.iter().copied());
        }
        cx.notify();
    }

    fn filter_button(
        &self,
        id: &'static str,
        label: &'static str,
        filter: HistoryFilter,
        cx: &mut Context<Self>,
    ) -> Button {
        let button = Button::new(id).small().label(label);
        let button = if self.filter == filter {
            button.primary()
        } else {
            button.ghost()
        };
        button.on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
    }

    fn toolbar(
        &self,
        visible: &[CardPayload],
        total: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted_foreground = cx.theme().muted_foreground;
        let muted = cx.theme().muted;
        let radius = cx.theme().radius;
        let visible_ids: Vec<Uuid> = visible.iter().map(|item| item.id).collect();
        let selected_visible = visible_ids
            .iter()
            .filter(|id| self.selected.contains(id))
            .count();
        let all_visible = !visible_ids.is_empty() && selected_visible == visible_ids.len();
        let some_visible = selected_visible > 0 && !all_visible;
        let ids_for_toggle = visible_ids.clone();
        let selected: Vec<Uuid> = self.selected.iter().copied().collect();

        v_flex()
            .w_full()
            .gap_2()
            .px_4()
            .pb_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        Checkbox::new("select-visible")
                            .small()
                            .checked(all_visible)
                            .indeterminate(some_visible)
                            .disabled(visible_ids.is_empty())
                            .accessibility_label("选择当前列表")
                            .on_change(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_visible(&ids_for_toggle, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(Input::new(&self.query)),
                    )
                    .child(self.filter_button("filter-all", "全部", HistoryFilter::All, cx))
                    .child(self.filter_button("filter-unread", "未读", HistoryFilter::Unread, cx))
                    .child(self.filter_button(
                        "filter-withheld",
                        "未上屏",
                        HistoryFilter::Withheld,
                        cx,
                    ))
                    .child(div().text_xs().text_color(muted_foreground).child(format!(
                        "显示 {} / {}",
                        visible.len(),
                        total
                    ))),
            )
            .when(!self.selected.is_empty(), |this| {
                let mark_read = selected.clone();
                let mark_unread = selected.clone();
                let remove = selected.clone();
                this.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(radius)
                        .bg(muted)
                        .child(
                            div()
                                .text_xs()
                                .child(format!("已选 {} 条", self.selected.len())),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("mark-read-selected")
                                .xsmall()
                                .ghost()
                                .label("标为已读")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.send(cx, Command::MarkRead(mark_read.clone()));
                                })),
                        )
                        .child(
                            Button::new("mark-unread-selected")
                                .xsmall()
                                .ghost()
                                .label("标为未读")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.send(cx, Command::MarkUnread(mark_unread.clone()));
                                })),
                        )
                        .child(
                            Button::new("delete-selected")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Delete)
                                .label("删除所选")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.send(cx, Command::RemoveHistory(remove.clone()));
                                })),
                        )
                        .child(
                            Button::new("clear-selection")
                                .xsmall()
                                .ghost()
                                .label("取消选择")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected.clear();
                                    cx.notify();
                                })),
                        ),
                )
            })
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let unread = self.center.read(cx).unread_count();
        let now = cx.background_executor().now();
        let silenced = self.center.read(cx).is_silenced(now);
        let silence_text = silence_label(self.center.read(cx).silenced_until_epoch(now));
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
                                .child(silence_text),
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
            .children(if self.clear_armed {
                vec![
                    Button::new("confirm-clear")
                        .small()
                        .primary()
                        .icon(IconName::Delete)
                        .label("确认清空")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_armed = false;
                            this.send(cx, Command::ClearHistory);
                        }))
                        .into_any_element(),
                    Button::new("cancel-clear")
                        .small()
                        .ghost()
                        .label("取消")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_armed = false;
                            cx.notify();
                        }))
                        .into_any_element(),
                ]
            } else {
                vec![
                    Button::new("clear-history")
                        .small()
                        .ghost()
                        .icon(IconName::Delete)
                        .label("清除")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_armed = true;
                            cx.notify();
                        }))
                        .into_any_element(),
                ]
            })
    }
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (items, read, live_ids) = {
            let center = self.center.read(cx);
            let items = center.history().to_vec();
            let read: HashSet<Uuid> = center.read_ids().iter().copied().collect();
            let live_ids: HashSet<Uuid> = center.live().iter().map(|c| c.item.id).collect();
            (items, read, live_ids)
        };
        let visible = self.visible_now(cx);
        self.clamp_cursor(visible.len());
        let now = now_epoch();
        let view = cx.entity();
        let muted_foreground = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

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
                        div().text_xs().text_color(muted_foreground).font_family(
                            mono,
                        ).child(r#"curl -d '{"title":"你好"}' http://127.0.0.1:4770/v1/push"#),
                    )),
            )
            .into_any_element()
        } else {
            let rows = if visible.is_empty() {
                v_flex()
                    .flex_1()
                    .child(
                        Empty::new().header(
                            EmptyHeader::new()
                                .title(EmptyTitle::new().child("没有匹配的通知"))
                                .description(
                                    EmptyDescription::new().child("换个筛选，或把搜索清掉。"),
                                ),
                        ),
                    )
                    .into_any_element()
            } else {
                v_flex()
                    .id("history-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .children(visible.iter().enumerate().map(|(index, item)| HistoryRow {
                        item: item.clone(),
                        read: read.contains(&item.id),
                        live: live_ids.contains(&item.id),
                        selected: self.selected.contains(&item.id),
                        current: index == self.cursor,
                        now,
                        center: self.center.clone(),
                        view: view.clone(),
                    }))
                    .into_any_element()
            };
            v_flex()
                .flex_1()
                .child(self.toolbar(&visible, items.len(), cx))
                .child(Separator::horizontal())
                .child(rows)
                .into_any_element()
        };

        let theme = cx.theme();
        v_flex()
            .id("history-panel")
            .track_focus(&self.list_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_list_key(event, window, cx);
            }))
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
    selected: bool,
    current: bool,
    now: i64,
    center: Entity<NotificationCenter>,
    view: Entity<HistoryView>,
}

impl RenderOnce for HistoryRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let id = self.item.id;
        let comment = self.center.read(cx).comment_input_for(id);
        let center = self.center.clone();
        let center_row = self.center.clone();

        let view = self.view.clone();
        let selected = self.selected;
        let current = self.current;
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
            .when(current, |this| this.bg(theme.primary.opacity(0.12)))
            .cursor_pointer()
            .child({
                if current {
                    div()
                        .w(px(3.))
                        .h(px(16.))
                        .mt_1()
                        .rounded_full()
                        .bg(theme.primary)
                        .id(SharedString::from(format!("history-cursor-{id}")))
                        .test_support()
                        .into_any_element()
                } else {
                    div()
                        .w(px(3.))
                        .h(px(16.))
                        .mt_1()
                        .rounded_full()
                        .into_any_element()
                }
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                center_row.update(cx, |center, cx| center.handle_command(Command::Tap(id), cx));
            })
            .child(
                Checkbox::new(SharedString::from(format!("select-{id}")))
                    .small()
                    .checked(selected)
                    .accessibility_label(format!("选择 {}", self.item.title))
                    .on_change(move |checked, _, cx| {
                        cx.stop_propagation();
                        view.update(cx, |this, cx| {
                            if *checked {
                                this.selected.insert(id);
                            } else {
                                this.selected.remove(&id);
                            }
                            cx.notify();
                        });
                    }),
            )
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
                            .when_some(replacement_label(self.item.occurrences), |this, label| {
                                this.child(label)
                            })
                            .when(self.live, |this| this.child("· 屏上"))
                            .when(self.item.withheld, |this| this.child("· 未上屏"))
                            .child(div().flex_1())
                            .when_some(self.item.grouping_key().map(str::to_string), |this, key| {
                                let center = self.center.clone();
                                let now = cx.background_executor().now();
                                let silenced = center.read(cx).is_group_silenced(&key, now);
                                let command_key = key.clone();
                                this.child(
                                    Button::new(SharedString::from(format!(
                                        "group-silence-{}",
                                        self.item.id
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .label(if silenced {
                                        "解除此组"
                                    } else {
                                        "静音此组"
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.stop_propagation();
                                            let minutes = if silenced { None } else { Some(60.0) };
                                            center.update(cx, |center, cx| {
                                                center.handle_command(
                                                    Command::SilenceGroup {
                                                        group: command_key.clone(),
                                                        minutes,
                                                    },
                                                    cx,
                                                );
                                            });
                                        },
                                    ),
                                )
                            })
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
                                    Button::new(SharedString::from(format!(
                                        "history-action-{id}-{index}"
                                    )))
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
                v_flex()
                    .gap_1()
                    .child({
                        let center = center.clone();
                        let label = if self.read {
                            "标为未读"
                        } else {
                            "标为已读"
                        };
                        let button_id = if self.read {
                            format!("mark-unread-{id}")
                        } else {
                            format!("mark-read-{id}")
                        };
                        let read = self.read;
                        Button::new(SharedString::from(button_id))
                            .xsmall()
                            .ghost()
                            .label(label)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let command = if read {
                                    Command::MarkUnread(vec![id])
                                } else {
                                    Command::MarkRead(vec![id])
                                };
                                center.update(cx, |center, cx| center.handle_command(command, cx));
                            })
                    })
                    .child(
                        Button::new(SharedString::from(format!("history-delete-{id}")))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .tooltip("删除")
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                center.update(cx, |center, cx| {
                                    center.handle_command(Command::RemoveHistory(vec![id]), cx)
                                });
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{HistoryFilter, replacement_label, visible_history};
    use crate::model::CardPayload;

    #[test]
    fn replacement_label_counts_cards_that_were_replaced() {
        assert_eq!(replacement_label(0), None);
        assert_eq!(replacement_label(1), None);
        assert_eq!(replacement_label(2).as_deref(), Some("已顶替 1 条"));
        assert_eq!(replacement_label(4).as_deref(), Some("已顶替 3 条"));
    }

    #[test]
    fn visible_history_filters_search_and_keeps_newest_first() {
        let mut older = CardPayload::minimal("构建失败");
        older.group = Some("ci".into());
        older.body_markdown = "main **红了**".into();
        older.tags = vec!["build".into()];
        let mut newer = CardPayload::minimal("邮件");
        newer.withheld = true;
        newer.tags = vec!["inbox".into()];
        let items = vec![older.clone(), newer.clone()];
        let read = HashSet::from([older.id]);

        let all = visible_history(&items, &read, HistoryFilter::All, "  ");
        assert_eq!(all[0].id, newer.id, "最新的在前");
        assert_eq!(all[1].id, older.id);

        let unread = visible_history(&items, &read, HistoryFilter::Unread, "");
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].id, newer.id);

        let withheld = visible_history(&items, &read, HistoryFilter::Withheld, "");
        assert_eq!(withheld.len(), 1);
        assert_eq!(withheld[0].id, newer.id);

        let by_body = visible_history(&items, &HashSet::new(), HistoryFilter::All, "红了");
        assert_eq!(by_body.len(), 1);
        assert_eq!(by_body[0].id, older.id, "搜的是去掉记号的正文");

        let by_group = visible_history(&items, &HashSet::new(), HistoryFilter::All, "CI");
        assert_eq!(by_group.len(), 1);
        assert_eq!(by_group[0].id, older.id);

        let by_tag = visible_history(&items, &HashSet::new(), HistoryFilter::All, "inbox");
        assert_eq!(by_tag.len(), 1);

        let missed = visible_history(&items, &read, HistoryFilter::Unread, "构建");
        assert!(missed.is_empty(), "未读筛选和搜索同时生效");
    }
}
