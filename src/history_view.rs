//! 历史面板（通知中心）：按时间倒序列出历史，置顶的排在最前。
//! 头部有未读数、静默开关、全部已读、清除全部。列表可以搜索、按状态筛选，
//! 点行里的分组 / 标签 / 紧急度还能做精确筛选，勾选后改已读或删除。
//! 点一行仍是打开链接并标已读；行尾的箭头展开全文（代码块等宽、可一键复制）。
//! 做过决策的条目写着当时选了什么、送没送到，失败的可以原样重试。
//! 数据全部镜像自 actor（`cx.observe` 中心实体 → 重绘）。
//! 面板自己只记清空确认、搜索、筛选、勾选、展开和键盘光标。
//! 方向键移动光标，回车等于点当前行，空格展开或收起当前行，
//! Delete 删除勾选或当前行，⌘Z 撤销删除，⌘F 聚焦搜索。
//! Esc 先取消清空确认、再取消勾选。搜索框有焦点时这些键不接管。

use std::collections::HashSet;

use gpui_kit::TestSupportExt as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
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

use crate::card::{
    BodyBlock, CommentEntry, action_hint, apply_action_style, body_blocks, island_view,
    option_button, plain_text, resolution_summary,
};
use crate::center::{Command, NotificationCenter, refresh_appearance};
use crate::model::{ActionResolution, CardPayload, DeliveryState, Urgency};
use crate::timefmt::{format_timestamp, now_epoch, silence_label};

/// `occurrences` 是顶替次数，不是还能展开的堆叠。1 次没有可顶替的旧卡片。
pub fn replacement_label(occurrences: usize) -> Option<String> {
    match occurrences {
        0 | 1 => None,
        count => Some(format!("已顶替 {} 条", count - 1)),
    }
}

/// 紧急度在面板上的叫法。Normal 是缺省，行里不标。
fn urgency_label(urgency: Urgency) -> &'static str {
    match urgency {
        Urgency::Low => "低",
        Urgency::Normal => "普通",
        Urgency::Critical => "关键",
    }
}

/// 点行里的分组 / 标签 / 紧急度加进来的精确筛选。搜索框是子串匹配，
/// 搜 `ci` 会把正文里的 `circle` 也带出来；这里要的是「就是这个组」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Facet {
    Group(String),
    Tag(String),
    Urgency(Urgency),
}

/// 条件的类别。同类条件之间是「或」，不同类之间是「与」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FacetKind {
    Group,
    Tag,
    Urgency,
}

impl Facet {
    fn kind(&self) -> FacetKind {
        match self {
            Facet::Group(_) => FacetKind::Group,
            Facet::Tag(_) => FacetKind::Tag,
            Facet::Urgency(_) => FacetKind::Urgency,
        }
    }

    fn matches(&self, item: &CardPayload) -> bool {
        match self {
            Facet::Group(group) => item.grouping_key() == Some(group.as_str()),
            Facet::Tag(tag) => item.tags.iter().any(|t| t == tag),
            Facet::Urgency(urgency) => item.urgency == *urgency,
        }
    }

    fn label(&self) -> String {
        match self {
            Facet::Group(group) => format!("分组：{group}"),
            Facet::Tag(tag) => format!("#{tag}"),
            Facet::Urgency(urgency) => format!("紧急度：{}", urgency_label(*urgency)),
        }
    }
}

/// 同类「或」：选中 ci 和 mail，两个组的都算。跨类「与」：每一类里至少要
/// 有一个条件命中。没有条件的类别直接放行。
fn facets_match(item: &CardPayload, facets: &[Facet]) -> bool {
    [FacetKind::Group, FacetKind::Tag, FacetKind::Urgency]
        .into_iter()
        .all(|kind| {
            let mut of_kind = facets.iter().filter(|facet| facet.kind() == kind);
            match of_kind.next() {
                None => true,
                Some(first) => first.matches(item) || of_kind.any(|facet| facet.matches(item)),
            }
        })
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

/// 日志是旧的在前。列表置顶的最前、其余最新的在前，再套筛选和搜索。
fn visible_history(
    items: &[CardPayload],
    read: &HashSet<Uuid>,
    filter: HistoryFilter,
    facets: &[Facet],
    query: &str,
) -> Vec<CardPayload> {
    let mut pinned = Vec::new();
    let mut rest = Vec::new();
    for item in items.iter().rev().filter(|item| {
        let status_ok = match filter {
            HistoryFilter::All => true,
            HistoryFilter::Unread => !read.contains(&item.id),
            HistoryFilter::Withheld => item.withheld,
        };
        status_ok && facets_match(item, facets) && query_matches(item, query)
    }) {
        if item.pinned {
            pinned.push(item.clone());
        } else {
            rest.push(item.clone());
        }
    }
    pinned.extend(rest);
    pinned
}

/// 列表筛选。搜索与精确筛选是另外两层，同时生效。
#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryFilter {
    All,
    Unread,
    Withheld,
}

pub struct HistoryView {
    center: Entity<NotificationCenter>,
    query: Entity<InputState>,
    filter: HistoryFilter,
    facets: Vec<Facet>,
    selected: HashSet<Uuid>,
    /// 展开全文的行。
    expanded: HashSet<Uuid>,
    /// 第一次点「清除」只进入确认，再点才清空。
    clear_armed: bool,
    /// 可见列表里的下标，0 是列表的第一行。勾选是另一套，不跟光标走。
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
            let len = visible_history(&history, &read, this.filter, &this.facets, &query).len();
            let ids: HashSet<Uuid> = history.iter().map(|item| item.id).collect();
            this.selected.retain(|id| ids.contains(id));
            this.expanded.retain(|id| ids.contains(id));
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
            facets: Vec::new(),
            selected: HashSet::new(),
            expanded: HashSet::new(),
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

    /// 加进精确筛选，或（已经在了）移除。
    fn toggle_facet(&mut self, facet: Facet, cx: &mut Context<Self>) {
        if let Some(index) = self.facets.iter().position(|existing| *existing == facet) {
            self.facets.remove(index);
        } else {
            self.facets.push(facet);
        }
        self.cursor = 0;
        self.list_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn visible_now(&self, cx: &App) -> Vec<CardPayload> {
        let query = self.query.read(cx).value().to_string();
        let center = self.center.read(cx);
        visible_history(
            center.history(),
            center.read_ids(),
            self.filter,
            &self.facets,
            &query,
        )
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

    fn toggle_expanded(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        cx.notify();
    }

    /// 键盘交回搜索框。⌘F 用；测试也从这里聚焦。
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.query.focus_handle(cx), cx);
    }

    /// 搜索框有焦点时什么都不做，所有键留给输入（包括 ⌘Z、⌘F）。
    /// 回车只在列表自己持有焦点时等于点当前行：焦点在按钮上时，回车是那个按钮。
    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.query.focus_handle(cx).is_focused(window) {
            return;
        }
        if let Some(handled) = self.command_key(event, window, cx) {
            if handled {
                cx.stop_propagation();
            }
            return;
        }
        if event.keystroke.modifiers.modified() {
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
            // 回车点当前行、空格展开或收起当前行。两个键都只在列表自己持有
            // 焦点时才算数：焦点在某个按钮上时，它们属于那个按钮。
            "enter" | "space" if self.list_focus.is_focused(window) => {
                let Some(item) = visible.get(self.cursor) else {
                    return;
                };
                cx.stop_propagation();
                if key == "space" {
                    self.toggle_expanded(item.id, cx);
                } else {
                    self.send(cx, Command::Tap(item.id));
                }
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

    /// 带修饰键的列表键：⌘Z 撤销删除、⌘F 聚焦搜索。返回 `Some(handled)`；
    /// 别的修饰键组合原样放行（`None`），交给上面的层。
    fn command_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let keystroke = &event.keystroke;
        let modifiers = &keystroke.modifiers;
        // 只认单独的 ⌘：⌘⇧、⌃⌘ 之类的组合留给系统和输入法。
        if !(modifiers.platform
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.shift
            && !modifiers.function)
        {
            return None;
        }
        match keystroke.key.as_str() {
            "z" => {
                if self.center.read(cx).undo_available() {
                    self.send(cx, Command::UndoRemoveHistory);
                    Some(true)
                } else {
                    Some(false)
                }
            }
            "f" => {
                self.focus_search(window, cx);
                Some(true)
            }
            _ => None,
        }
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
        let theme = cx.theme().clone();
        let muted_foreground = theme.muted_foreground;
        let muted = theme.muted;
        let radius = theme.radius;
        let undo_available = self.center.read(cx).undo_available();
        // 行内按钮要回调到这个视图：筛选条和撤销条都从这里拿句柄。
        let view = cx.entity();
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
            .when(!self.facets.is_empty(), |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded(radius)
                        .bg(muted)
                        .children(
                            self.facets
                                .iter()
                                .cloned()
                                .enumerate()
                                .map(|(index, facet)| {
                                    let view = view.clone();
                                    Button::new(SharedString::from(format!("facet-{index}")))
                                        .xsmall()
                                        .outline()
                                        .label(format!("{} ×", facet.label()))
                                        .tooltip("移除这个筛选")
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            view.update(cx, |view, cx| {
                                                // 按值移除：两次重绘之间连点两下，下标已经不对了。
                                                view.facets.retain(|existing| existing != &facet);
                                                view.cursor = 0;
                                                view.list_scroll.scroll_to_item(0);
                                                cx.notify();
                                            });
                                        })
                                }),
                        )
                        .child(div().flex_1())
                        .child({
                            let view = view.clone();
                            Button::new("facets-clear")
                                .xsmall()
                                .ghost()
                                .label("清除筛选")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    view.update(cx, |view, cx| {
                                        view.facets.clear();
                                        view.cursor = 0;
                                        view.list_scroll.scroll_to_item(0);
                                        cx.notify();
                                    });
                                })
                        }),
                )
            })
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
            .when(undo_available, |this| {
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
                                .text_color(muted_foreground)
                                .child("删除了一条或几条历史。"),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("undo-delete")
                                .xsmall()
                                .outline()
                                .icon(IconName::Undo2)
                                .label("撤销删除")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    view.update(cx, |view, cx| {
                                        view.send(cx, Command::UndoRemoveHistory)
                                    });
                                }),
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
                    .on_click(|_, _, cx| crate::app::open_settings_window(cx)),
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
                        expanded: self.expanded.contains(&item.id),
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

/// 展开后的正文：代码块等宽、带底色，其余是去掉记号的全文；上面一行能复制原文。
fn expanded_body(item: &CardPayload, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let copy_text = item.body_markdown.clone();
    v_flex()
        .w_full()
        .gap_2()
        .mt_1()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("全文"),
                )
                .child(div().flex_1())
                .child(
                    Button::new(SharedString::from(format!("history-copy-{}", item.id)))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Copy)
                        .label("复制原文")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        }),
                ),
        )
        .children(body_blocks(&item.body_markdown).into_iter().map(|block| {
            match block {
                BodyBlock::Code(lines) => div()
                    .w_full()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .px_2()
                    .py_1()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .child(lines.join("\n"))
                    .into_any_element(),
                BodyBlock::Text(lines) => div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(lines.join("\n"))
                    .into_any_element(),
            }
        }))
        .into_any_element()
}

#[derive(IntoElement)]
struct HistoryRow {
    item: CardPayload,
    read: bool,
    live: bool,
    selected: bool,
    expanded: bool,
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
        let center_row = self.center.clone();
        // 决策已送出（或正在送）的条目不再画决策类按钮。
        let decided =
            self.item.resolution.as_ref().is_some_and(|resolution| {
                !matches!(resolution.delivery, DeliveryState::Failed { .. })
            });
        let has_actions = self
            .item
            .actions
            .iter()
            .any(|action| !(decided && action.kind.is_decision()));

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
                    .child(self.meta_line(cx))
                    .child(
                        div()
                            .text_sm()
                            .when(!self.read, |this| this.font_semibold())
                            .line_clamp(2)
                            .child(self.item.title.clone()),
                    )
                    .when(!self.item.body_markdown.trim().is_empty(), |this| {
                        if self.expanded {
                            this.child(expanded_body(&self.item, cx))
                        } else {
                            this.child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .line_clamp(3)
                                    .child(plain_text(&self.item.body_markdown)),
                            )
                        }
                    })
                    .when_some(self.item.island.clone(), |this, island| {
                        this.child(island_view(&island, theme))
                    })
                    .when(!self.item.tags.is_empty(), |this| {
                        let view = self.view.clone();
                        this.child(h_flex().flex_wrap().gap_1().text_xs().children(
                            self.item.tags.iter().cloned().map(|tag| {
                                let view = view.clone();
                                Button::new(SharedString::from(format!("history-tag-{id}-{tag}")))
                                    .xsmall()
                                    .ghost()
                                    .label(format!("#{tag}"))
                                    .tooltip("只看带这个标签的")
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        view.update(cx, |view, cx| {
                                            view.toggle_facet(Facet::Tag(tag.clone()), cx)
                                        });
                                    })
                            }),
                        ))
                    })
                    .when(has_actions, |this| this.child(self.actions_row(decided)))
                    .when_some(self.item.resolution.as_ref(), |this, resolution| {
                        this.child(self.resolution_line(resolution, cx))
                    })
                    .when_some(comment, |this, input: Entity<InputState>| {
                        this.child(CommentEntry {
                            card: id,
                            input,
                            option: self.center.read(cx).comment_option_for(id).cloned(),
                            center: self.center.downgrade(),
                        })
                    }),
            )
            .child(self.row_actions())
    }
}

impl HistoryRow {
    /// 元信息行：置顶标记、紧急度、分组、顶替次数、屏上 / 未上屏、组静音、时间。
    /// 分组和紧急度能点：点了加进精确筛选。
    fn meta_line(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let id = self.item.id;
        let group_key = self.item.grouping_key().map(str::to_owned);
        let group_silenced = group_key.as_deref().is_some_and(|key| {
            self.center
                .read(cx)
                .is_group_silenced(key, cx.background_executor().now())
        });
        let urgency = (self.item.urgency != Urgency::Normal).then_some(self.item.urgency);
        let urgency_color = match self.item.urgency {
            Urgency::Critical => theme.danger,
            _ => theme.muted_foreground,
        };
        let mut line = h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .when(self.item.pinned, |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(Icon::new(IconName::Pin).xsmall())
                        .child("已置顶"),
                )
            })
            .when_some(urgency, |this, urgency| {
                let view = self.view.clone();
                // 和分组、标签一样是个真按钮：有可访问角色，键盘也到得了。
                this.child(
                    Button::new(SharedString::from(format!("history-urgency-{id}")))
                        .xsmall()
                        .ghost()
                        .label(urgency_label(urgency))
                        .text_color(urgency_color)
                        .tooltip("只看这个紧急度")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            view.update(cx, |view, cx| {
                                view.toggle_facet(Facet::Urgency(urgency), cx)
                            });
                        }),
                )
            });
        line = match group_key.clone() {
            Some(key) => {
                let view = self.view.clone();
                line.child(
                    Button::new(SharedString::from(format!("history-group-{id}")))
                        .xsmall()
                        .ghost()
                        .label(key.clone())
                        .tooltip("只看这个分组")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            view.update(cx, |view, cx| {
                                view.toggle_facet(Facet::Group(key.clone()), cx)
                            });
                        }),
                )
            }
            None => line.child("通知"),
        };
        line = line
            .when_some(replacement_label(self.item.occurrences), |this, label| {
                this.child(label)
            })
            .when(self.live, |this| this.child("· 屏上"))
            .when(self.item.withheld, |this| this.child("· 未上屏"))
            .child(div().flex_1());
        if let Some(key) = group_key {
            let center = self.center.clone();
            line = line.child(
                Button::new(SharedString::from(format!(
                    "group-silence-{}",
                    self.item.id
                )))
                .xsmall()
                .ghost()
                .label(if group_silenced {
                    "解除此组"
                } else {
                    "静音此组"
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let minutes = if group_silenced { None } else { Some(60.0) };
                    center.update(cx, |center, cx| {
                        center.handle_command(
                            Command::SilenceGroup {
                                group: key.clone(),
                                minutes,
                            },
                            cx,
                        );
                    });
                }),
            );
        }
        line.child(format_timestamp(self.item.timestamp, self.now))
            .into_any_element()
    }

    /// 行里的动作按钮。`decided` = 决策已经送出（或正在送）：这时决策类按钮
    /// 不再画——再点一次等于把同一次批准重发。普通链接不受影响。
    /// 下标仍是动作在原列表里的位置（执行时按它取动作）。
    fn actions_row(&self, decided: bool) -> AnyElement {
        let id = self.item.id;
        let buttons: Vec<AnyElement> = self
            .item
            .actions
            .iter()
            .enumerate()
            .filter(|(_, action)| !(decided && action.kind.is_decision()))
            .map(|(index, action)| {
                let center = self.center.clone();
                if action.options.is_empty() {
                    apply_action_style(
                        Button::new(SharedString::from(format!("history-action-{id}-{index}")))
                            .label(action.label.clone())
                            .small(),
                        action.style,
                    )
                    .tooltip(action_hint(action))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        center.update(cx, |center, cx| {
                            center.action_clicked(id, index, window, cx)
                        });
                    })
                    .into_any_element()
                } else {
                    option_button(
                        &center.downgrade(),
                        id,
                        index,
                        &action.label,
                        action.style,
                        &action.options,
                        Anchor::TopRight,
                    )
                }
            })
            .collect();
        h_flex()
            .flex_wrap()
            .gap_2()
            .mt_1()
            .children(buttons)
            .into_any_element()
    }

    /// 这条通知当初的决策：选了什么、带没带批注、送没送到。失败的原样重试。
    fn resolution_line(&self, resolution: &ActionResolution, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let id = self.item.id;
        let failed = matches!(resolution.delivery, DeliveryState::Failed { .. });
        let color = if failed {
            theme.danger
        } else {
            theme.muted_foreground
        };
        let center = self.center.clone();
        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_2()
            .mt_1()
            .child(
                div()
                    .text_xs()
                    .text_color(color)
                    .child(resolution_summary(resolution)),
            )
            .when(failed, |this| {
                this.child(
                    Button::new(SharedString::from(format!("history-retry-{id}")))
                        .xsmall()
                        .primary()
                        .icon(IconName::RotateCcw)
                        .label("重试")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            center.update(cx, |center, cx| {
                                center.handle_command(Command::RetryAction(id), cx)
                            });
                        }),
                )
            })
            .into_any_element()
    }

    /// 行尾的竖排小按钮：展开全文、置顶、标已读 / 未读、删除。
    fn row_actions(&self) -> AnyElement {
        let id = self.item.id;

        let view = self.view.clone();
        let expanded = self.expanded;
        let view_pin = self.view.clone();
        let pinned = self.item.pinned;
        v_flex()
            .gap_1()
            .child(
                Button::new(SharedString::from(format!("history-expand-{id}")))
                    .icon(if expanded {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .ghost()
                    .xsmall()
                    .tooltip(if expanded { "收起" } else { "展开全文" })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        view.update(cx, |view, cx| view.toggle_expanded(id, cx));
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("history-pin-{id}")))
                    .icon(if pinned {
                        IconName::PinOff
                    } else {
                        IconName::Pin
                    })
                    .ghost()
                    .xsmall()
                    .tooltip(if pinned { "取消置顶" } else { "置顶" })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        view_pin.update(cx, |view, cx| {
                            view.send(cx, Command::SetPinned(vec![id], !pinned))
                        });
                    }),
            )
            .child({
                let center = self.center.clone();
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
            .child({
                let center = self.center.clone();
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
                    })
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Facet, HistoryFilter, facets_match, replacement_label, visible_history};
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
        let none: Vec<Facet> = Vec::new();

        let all = visible_history(&items, &read, HistoryFilter::All, &none, "  ");
        assert_eq!(all[0].id, newer.id, "最新的在前");
        assert_eq!(all[1].id, older.id);

        let unread = visible_history(&items, &read, HistoryFilter::Unread, &none, "");
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].id, newer.id);

        let withheld = visible_history(&items, &read, HistoryFilter::Withheld, &none, "");
        assert_eq!(withheld.len(), 1);
        assert_eq!(withheld[0].id, newer.id);

        let by_body = visible_history(&items, &HashSet::new(), HistoryFilter::All, &none, "红了");
        assert_eq!(by_body.len(), 1);
        assert_eq!(by_body[0].id, older.id, "搜的是去掉记号的正文");

        let by_group = visible_history(&items, &HashSet::new(), HistoryFilter::All, &none, "CI");
        assert_eq!(by_group.len(), 1);
        assert_eq!(by_group[0].id, older.id);

        let by_tag = visible_history(&items, &HashSet::new(), HistoryFilter::All, &none, "inbox");
        assert_eq!(by_tag.len(), 1);

        let missed = visible_history(&items, &read, HistoryFilter::Unread, &none, "构建");
        assert!(missed.is_empty(), "未读筛选和搜索同时生效");
    }

    #[test]
    fn facets_match_exactly_and_combine_or_within_a_kind() {
        let mut ci = CardPayload::minimal("ci");
        ci.group = Some("ci".into());
        ci.tags = vec!["prod".into()];
        ci.urgency = crate::model::Urgency::Critical;
        let mut circle = CardPayload::minimal("circle");
        circle.group = Some("circle".into());
        circle.body_markdown = "a circle in ci".into();

        // 搜索是子串，精确筛选不是：group:ci 只留 ci 那一条。
        assert!(facets_match(&ci, &[Facet::Group("ci".into())]));
        assert!(!facets_match(&circle, &[Facet::Group("ci".into())]));

        // 同类之间是「或」。
        let both = [Facet::Group("ci".into()), Facet::Group("circle".into())];
        assert!(facets_match(&ci, &both) && facets_match(&circle, &both));

        // 跨类之间是「与」。
        assert!(facets_match(
            &ci,
            &[Facet::Group("ci".into()), Facet::Tag("prod".into())]
        ));
        assert!(!facets_match(
            &circle,
            &[Facet::Group("circle".into()), Facet::Tag("prod".into())]
        ));
        assert!(facets_match(
            &ci,
            &[Facet::Urgency(crate::model::Urgency::Critical)]
        ));
        assert!(!facets_match(
            &circle,
            &[Facet::Urgency(crate::model::Urgency::Critical)]
        ));
    }

    #[test]
    fn pinned_rows_sort_first_and_the_rest_keep_time_order() {
        let mut older = CardPayload::minimal("older");
        older.timestamp = 100.0;
        let mut middle = CardPayload::minimal("middle");
        middle.timestamp = 200.0;
        middle.pinned = true;
        let mut newer = CardPayload::minimal("newer");
        newer.timestamp = 300.0;
        let items = vec![older, middle, newer];

        let rows = visible_history(&items, &HashSet::new(), HistoryFilter::All, &[], "");
        let titles: Vec<&str> = rows.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(
            titles,
            ["middle", "newer", "older"],
            "置顶的排最前，其余仍是新的在前"
        );
    }
}
