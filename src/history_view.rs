//! 历史面板（通知中心）：按时间倒序列出历史，置顶的排在最前。
//! 头部有未读数、静默开关、全部已读、清除全部。列表可以搜索、按状态筛选，
//! 点行里的分组 / 标签 / 紧急度还能做精确筛选，勾选后改已读或删除。
//! 单击展开全文，打开原文和已读状态由单独的按钮控制。
//! 做过决策的条目写着当时选了什么、送没送到，失败的可以原样重试。
//! 数据全部镜像自 actor（`cx.observe` 中心实体 → 重绘）。
//! 面板自己只记清空确认、搜索、筛选、勾选、展开和键盘光标。
//! 方向键移动光标，回车打开原文，空格展开或收起当前行，
//! Delete 删除勾选或当前行，⌘Z 撤销删除，⌘F 聚焦搜索。
//! Esc 逐层退出确认、选择、搜索与详情。编辑时，输入框保留编辑快捷键。

use std::collections::HashSet;

use gpui_kit::TestSupportExt as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        empty::{Empty, EmptyContent, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        separator::Separator,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use uuid::Uuid;

use crate::card::{
    BodyBlock, CommentEntry, action_button, action_hint, body_blocks, island_view, option_button,
    plain_text, resolution_summary,
};
use crate::center::{Command, NotificationCenter, refresh_appearance};
use crate::model::{ActionResolution, CardPayload, DeliveryState, Urgency};
use crate::timefmt::{format_timestamp, history_day, now_epoch, silence_label};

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

fn icon_button(id: impl Into<ElementId>, icon: IconName, label: &'static str) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
}

/// 点行里的分组 / 标签 / 紧急度加进来的精确筛选。搜索框是子串匹配，
/// 搜 `ci` 会把正文里的 `circle` 也带出来；这里要的是「就是这个组」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Facet {
    Source(String),
    Group(String),
    Tag(String),
    Urgency(Urgency),
}

/// 条件的类别。同类条件之间是「或」，不同类之间是「与」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FacetKind {
    Source,
    Group,
    Tag,
    Urgency,
}

impl Facet {
    fn kind(&self) -> FacetKind {
        match self {
            Facet::Source(_) => FacetKind::Source,
            Facet::Group(_) => FacetKind::Group,
            Facet::Tag(_) => FacetKind::Tag,
            Facet::Urgency(_) => FacetKind::Urgency,
        }
    }

    fn matches(&self, item: &CardPayload) -> bool {
        match self {
            Facet::Source(name) => item.source.as_ref() == Some(name),
            Facet::Group(group) => item.grouping_key() == Some(group.as_str()),
            Facet::Tag(tag) => item.tags.iter().any(|t| t == tag),
            Facet::Urgency(urgency) => item.urgency == *urgency,
        }
    }

    fn label(&self) -> String {
        match self {
            Facet::Source(name) => format!("来源 {name}"),
            Facet::Group(group) => format!("分组：{group}"),
            Facet::Tag(tag) => format!("#{tag}"),
            Facet::Urgency(urgency) => format!("紧急度：{}", urgency_label(*urgency)),
        }
    }
}

/// 同类「或」：选中 ci 和 mail，两个组的都算。跨类「与」：每一类里至少要
/// 有一个条件命中。没有条件的类别直接放行。
fn facets_match(item: &CardPayload, facets: &[Facet]) -> bool {
    [
        FacetKind::Source,
        FacetKind::Group,
        FacetKind::Tag,
        FacetKind::Urgency,
    ]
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
    if let Some(source) = &item.source {
        haystack.push(' ');
        haystack.push_str(&source.to_lowercase());
    }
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
fn visible_history<'a>(
    items: &'a [CardPayload],
    mut include: impl FnMut(&CardPayload) -> bool,
    facets: &[Facet],
    query: &str,
) -> Vec<&'a CardPayload> {
    let mut pinned = Vec::new();
    let mut rest = Vec::new();
    for item in items
        .iter()
        .rev()
        .filter(|item| facets_match(item, facets) && query_matches(item, query) && include(item))
    {
        if item.pinned {
            pinned.push(item);
        } else {
            rest.push(item);
        }
    }
    pinned.extend(rest);
    pinned
}

/// 列表筛选。搜索与精确筛选是另外两层，同时生效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryFilter {
    Running,
    Completed,
    Issues,
    All,
    Unread,
    Withheld,
    Pending,
    Failed,
}

const SPLIT_WIDTH: f32 = 760.;
const FILTERS: [(&str, &str, HistoryFilter); 8] = [
    ("filter-all", "全部", HistoryFilter::All),
    ("filter-pending", "待处理", HistoryFilter::Pending),
    ("filter-running", "进行中", HistoryFilter::Running),
    ("filter-issues", "任务异常", HistoryFilter::Issues),
    ("filter-finished", "已结束", HistoryFilter::Completed),
    ("filter-failed", "未送达", HistoryFilter::Failed),
    ("filter-unread", "未读", HistoryFilter::Unread),
    ("filter-withheld", "未上屏", HistoryFilter::Withheld),
];

/// 主筛选条上的四项；其余收进「更多」菜单，带计数和选中态。
const PRIMARY_FILTERS: [HistoryFilter; 4] = [
    HistoryFilter::All,
    HistoryFilter::Pending,
    HistoryFilter::Running,
    HistoryFilter::Unread,
];

/// 「更多」按钮的标签：收进去的筛选被选中时要显示出来，否则用户看不到当前筛选。
fn more_label(filter: HistoryFilter) -> Option<&'static str> {
    if PRIMARY_FILTERS.contains(&filter) {
        return None;
    }
    FILTERS
        .iter()
        .find(|(_, _, candidate)| *candidate == filter)
        .map(|(_, label, _)| *label)
}

impl HistoryFilter {
    pub(crate) fn matches(self, item: &CardPayload, center: &NotificationCenter) -> bool {
        match self {
            Self::Running => item.task_state == Some(crate::model::TaskState::Running),
            Self::Completed => item.task_state.is_some_and(|state| !state.active()),
            Self::Issues => matches!(
                item.task_state,
                Some(crate::model::TaskState::Failed | crate::model::TaskState::Interrupted)
            ),
            Self::All => true,
            Self::Unread => !center.read_ids().contains(&item.id),
            Self::Withheld => item.withheld,
            Self::Pending => item
                .actions
                .iter()
                .any(|action| action.kind.is_decision() && center.action_available(item, action)),
            Self::Failed => matches!(
                item.resolution.as_ref().map(|r| &r.delivery),
                Some(DeliveryState::Failed { .. })
            ),
        }
    }
}

pub struct HistoryView {
    center: Entity<NotificationCenter>,
    query: Entity<InputState>,
    filter: HistoryFilter,
    facets: Vec<Facet>,
    selected: HashSet<Uuid>,
    selecting: bool,
    search_scope: Option<(HistoryFilter, Vec<Facet>, String)>,
    shortcuts_open: bool,
    known_ids: HashSet<Uuid>,
    pending_arrivals: HashSet<Uuid>,
    rendered_ids: Vec<Uuid>,
    split_open: bool,
    /// 展开全文的行。
    expanded: Option<Uuid>,
    hovered: Option<Uuid>,
    /// 第一次点「清除」只进入确认，再点才清空。
    clear_armed: bool,
    /// 可见列表里的下标，0 是列表的第一行。勾选是另一套，不跟光标走。
    cursor: usize,
    /// 列表容器的焦点。键只在它或它的子节点上才到得了这里。
    list_focus: FocusHandle,
    list_scroll: ListState,
    reveal_cursor: bool,
    _subscriptions: Vec<Subscription>,
}

impl HistoryView {
    pub fn new(
        center: Entity<NotificationCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&center, |this, center, cx| {
            let ids: HashSet<_> = center
                .read(cx)
                .history()
                .iter()
                .map(|item| item.id)
                .collect();
            let cursor_id = this.rendered_ids.get(this.cursor).copied();
            if this.list_scroll.logical_scroll_top().item_ix > 0
                || this.list_scroll.logical_scroll_top().offset_in_item > px(2.)
                || this.expanded.is_some()
                || this.selecting
            {
                this.pending_arrivals
                    .extend(ids.difference(&this.known_ids).copied());
            }
            this.known_ids = ids;
            this.pending_arrivals
                .retain(|id| this.known_ids.contains(id));
            this.selected.retain(|id| this.known_ids.contains(id));
            this.expanded = this.expanded.filter(|id| this.known_ids.contains(id));
            if this.known_ids.is_empty() {
                this.clear_armed = false;
            }
            let visible = this.visible_now(cx);
            if let Some(index) =
                cursor_id.and_then(|id| visible.iter().position(|item| item.id == id))
            {
                this.cursor = index;
            } else {
                this.clamp_cursor(visible.len());
            }
            cx.notify();
        });
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索标题、正文、分组或标签"));
        let query_events = cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected.clear();
                this.pending_arrivals.clear();
                this.expanded = None;
                this.cursor = 0;
                this.list_scroll.scroll_to(ListOffset::default());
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
        let known_ids = center
            .read(cx)
            .history()
            .iter()
            .map(|item| item.id)
            .collect();
        Self {
            center,
            query,
            filter: HistoryFilter::All,
            facets: Vec::new(),
            selected: HashSet::new(),
            selecting: false,
            search_scope: None,
            shortcuts_open: false,
            known_ids,
            pending_arrivals: HashSet::new(),
            rendered_ids: Vec::new(),
            split_open: true,
            expanded: None,
            hovered: None,
            clear_armed: false,
            cursor: 0,
            list_focus,
            reveal_cursor: false,
            list_scroll: ListState::new(0, ListAlignment::Top, px(96.)),
            _subscriptions: vec![observe, query_events, appearance],
        }
    }

    pub(crate) fn reveal_notification(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_arrivals.remove(&id);
        if !self.visible_now(cx).iter().any(|item| item.id == id) {
            if self.search_scope.is_none() {
                self.search_scope = Some((
                    self.filter,
                    std::mem::take(&mut self.facets),
                    self.query.read(cx).value().to_string(),
                ));
            }
            self.filter = HistoryFilter::All;
            self.facets.clear();
            self.query
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        if let Some(index) = self.visible_now(cx).iter().position(|item| item.id == id) {
            self.selecting = false;
            self.selected.clear();
            self.expanded = Some(id);
            self.split_open = true;
            self.set_cursor(index, cx);
            window.focus(&self.list_focus, cx);
        }
    }

    /// “全部历史”也包含阅读期间到达的条目，清除先前面板里的搜索和筛选。
    pub(crate) fn reveal_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_scope = None;
        self.filter = HistoryFilter::All;
        self.facets.clear();
        self.expanded = None;
        self.split_open = true;
        self.selected.clear();
        self.selecting = false;
        self.pending_arrivals.clear();
        self.query.update(cx, |input, cx| input.clean(window, cx));
        self.set_cursor(0, cx);
        window.focus(&self.list_focus, cx);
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

    pub(crate) fn set_filter(&mut self, filter: HistoryFilter, cx: &mut Context<Self>) {
        if self.filter == filter && self.pending_arrivals.is_empty() {
            return;
        }
        self.filter = filter;
        self.selected.clear();
        self.pending_arrivals.clear();
        self.expanded = None;
        self.cursor = 0;
        self.list_scroll.scroll_to(ListOffset::default());
        cx.notify();
    }

    /// 加进精确筛选，或（已经在了）移除。
    fn toggle_facet(&mut self, facet: Facet, cx: &mut Context<Self>) {
        self.selected.clear();
        self.pending_arrivals.clear();
        if let Some(index) = self.facets.iter().position(|existing| *existing == facet) {
            self.facets.remove(index);
        } else {
            self.facets.push(facet);
        }
        self.expanded = None;
        self.cursor = 0;
        self.list_scroll.scroll_to(ListOffset::default());
        cx.notify();
    }

    fn visible_now<'a>(&self, cx: &'a App) -> Vec<&'a CardPayload> {
        self.filtered_rows(cx, None)
    }

    fn filtered_rows<'a>(
        &self,
        cx: &'a App,
        mut counts: Option<&mut [usize; FILTERS.len()]>,
    ) -> Vec<&'a CardPayload> {
        let query = self.query.read(cx).value();
        let center = self.center.read(cx);
        visible_history(
            center.history(),
            |item| {
                if let Some(counts) = counts.as_deref_mut() {
                    for (count, (_, _, filter)) in counts.iter_mut().zip(FILTERS) {
                        *count += usize::from(filter.matches(item, center));
                    }
                }
                !self.pending_arrivals.contains(&item.id) && self.filter.matches(item, center)
            },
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
        self.reveal_cursor = true;
        cx.notify();
    }

    fn toggle_expanded(&mut self, id: Uuid, index: usize, window: &Window, cx: &mut Context<Self>) {
        let open = if window.viewport_size().width >= px(SPLIT_WIDTH) {
            self.split_open && self.cursor == index
        } else {
            self.expanded == Some(id)
        };
        self.cursor = index;
        self.expanded = (!open).then_some(id);
        self.split_open = !open;
        cx.notify();
    }

    /// 键盘交回搜索框。⌘F 用；测试也从这里聚焦。
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.query.focus_handle(cx), cx);
    }

    /// 搜索框有焦点时什么都不做，所有键留给输入（包括 ⌘Z、⌘F）。
    /// 回车只在列表自己持有焦点时等于点当前行：焦点在按钮上时，回车是那个按钮。
    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.center.read(cx).comment_has_focus(window, cx) {
            return;
        }
        if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            if self.shortcuts_open {
                self.shortcuts_open = false;
            } else if self.clear_armed {
                self.disarm_clear(cx);
            } else if self.selecting {
                self.selecting = false;
                self.selected.clear();
            } else if let Some((filter, facets, query)) = self.search_scope.take() {
                self.filter = filter;
                self.facets = facets;
                self.query
                    .update(cx, |state, cx| state.set_value(query, window, cx));
                window.focus(&self.list_focus, cx);
            } else if self.query.focus_handle(cx).is_focused(window) {
                window.focus(&self.list_focus, cx);
            } else if self.expanded.is_some()
                || (self.split_open && window.viewport_size().width >= px(SPLIT_WIDTH))
            {
                self.split_open = false;
                self.expanded = None;
            } else {
                return;
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.query.focus_handle(cx).is_focused(window) && event.keystroke.key != "j" {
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
        let len = visible.len();
        let current = visible
            .get(self.cursor)
            .map(|item| (item.id, item.click_url.is_none()));
        match key {
            "up" | "down" | "home" | "end" => {
                let last = len.saturating_sub(1);
                let next = match key {
                    "up" => self.cursor.saturating_sub(1),
                    "down" => (self.cursor + 1).min(last),
                    "home" => 0,
                    _ => last,
                };
                if window.viewport_size().width >= px(SPLIT_WIDTH) && self.split_open {
                    self.expanded = visible.get(next).map(|item| item.id);
                }
                cx.stop_propagation();
                self.set_cursor(next, cx);
            }
            // 回车点当前行、空格展开或收起当前行。两个键都只在列表自己持有
            // 焦点时才算数：焦点在某个按钮上时，它们属于那个按钮。
            "enter" | "space" if self.list_focus.is_focused(window) => {
                let Some((id, no_url)) = current else {
                    return;
                };
                cx.stop_propagation();
                if key == "space" || no_url {
                    self.toggle_expanded(id, self.cursor, window, cx);
                } else {
                    self.send(cx, Command::Tap(id));
                }
            }
            "backspace" | "delete" => {
                let ids = if !self.selected.is_empty() {
                    self.selected.iter().copied().collect::<Vec<_>>()
                } else if let Some((id, _)) = current {
                    vec![id]
                } else {
                    return;
                };
                cx.stop_propagation();
                self.center.update(cx, |center, cx| {
                    center.request_remove_history(ids, window, cx)
                });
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
            "j" => {
                if self.search_scope.is_none() {
                    self.search_scope = Some((
                        self.filter,
                        std::mem::take(&mut self.facets),
                        self.query.read(cx).value().to_string(),
                    ));
                    self.filter = HistoryFilter::All;
                    self.expanded = None;
                    self.selected.clear();
                    self.set_cursor(0, cx);
                }
                self.focus_search(window, cx);
                Some(true)
            }
            "/" => {
                self.shortcuts_open = !self.shortcuts_open;
                cx.notify();
                Some(true)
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
        label: String,
        filter: HistoryFilter,
        cx: &mut Context<Self>,
    ) -> Button {
        let button = Button::new(id)
            .small()
            .label(label)
            .px_2()
            .selected(self.filter == filter);
        let button = if self.filter == filter {
            button.primary()
        } else {
            button.ghost()
        };
        button.on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
    }

    fn toolbar(
        &self,
        visible: &[Uuid],
        total: usize,
        counts: [usize; FILTERS.len()],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted_foreground = theme.muted_foreground;
        let muted = theme.muted;
        let radius = theme.radius;
        let center = self.center.read(cx);
        let undo_available = center.undo_available();
        // 行内按钮要回调到这个视图：筛选条和撤销条都从这里拿句柄。
        let view = cx.entity();
        let visible_ids = visible.to_vec();
        let selected_visible = visible_ids
            .iter()
            .filter(|id| self.selected.contains(id))
            .count();
        let all_visible = !visible_ids.is_empty() && selected_visible == visible_ids.len();
        let some_visible = selected_visible > 0 && !all_visible;
        let selected: Vec<Uuid> = self.selected.iter().copied().collect();

        v_flex()
            .w_full()
            .gap_2()
            .px_3()
            .py_2()
            .child(
                Input::new(&self.query)
                    .prefix(
                        Icon::new(IconName::Search)
                            .small()
                            .text_color(muted_foreground),
                    )
                    .cleanable(true),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .when(self.selecting, |this| {
                        this.child(
                            Checkbox::new("select-visible")
                                .small()
                                .checked(all_visible)
                                .indeterminate(some_visible)
                                .disabled(visible_ids.is_empty())
                                .accessibility_label("选择当前列表")
                                .on_change(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_visible(&visible_ids, cx);
                                })),
                        )
                    })
                    .child(
                        h_flex()
                            .rounded(radius)
                            .bg(muted)
                            .p_0p5()
                            .max_w_full()
                            .flex_wrap()
                            .children(
                                FILTERS
                                    .into_iter()
                                    .zip(counts)
                                    .filter(|((_, _, filter), _)| PRIMARY_FILTERS.contains(filter))
                                    .map(|((id, label, filter), count)| {
                                        self.filter_button(
                                            id,
                                            format!("{label} {count}"),
                                            filter,
                                            cx,
                                        )
                                    }),
                            ),
                    )
                    .child({
                        let view = view.clone();
                        let overflow: Vec<_> = FILTERS
                            .into_iter()
                            .zip(counts)
                            .filter(|((_, _, filter), _)| !PRIMARY_FILTERS.contains(filter))
                            .collect();
                        let active = self.filter;
                        let active_label = more_label(active);
                        let button = Button::new("filter-more")
                            .small()
                            .px_2()
                            .dropdown_caret(true)
                            .label(active_label.unwrap_or("更多"))
                            .selected(active_label.is_some());
                        let button = if active_label.is_some() {
                            button.primary()
                        } else {
                            button.ghost()
                        };
                        button.dropdown_menu(move |menu, _, _| {
                            overflow
                                .iter()
                                .fold(menu, |menu, ((_, label, filter), count)| {
                                    let view = view.clone();
                                    let filter = *filter;
                                    menu.item(
                                        PopupMenuItem::new(format!("{label} {count}"))
                                            .checked(active == filter)
                                            .on_click(move |_, _, cx| {
                                                view.update(cx, |view, cx| {
                                                    view.set_filter(filter, cx)
                                                })
                                            }),
                                    )
                                })
                        })
                    })
                    .child(div().flex_1())
                    .child({
                        let groups: std::collections::BTreeSet<_> = self
                            .center
                            .read(cx)
                            .history()
                            .iter()
                            .filter_map(|item| item.grouping_key().map(str::to_owned))
                            .collect();
                        let view = cx.entity();
                        Button::new("filter-sources")
                            .xsmall()
                            .ghost()
                            .label("分组")
                            .disabled(groups.is_empty())
                            .dropdown_menu(move |menu, _, _| {
                                groups.iter().fold(menu, |menu, group| {
                                    let view = view.clone();
                                    let key = group.clone();
                                    menu.item(PopupMenuItem::new(group.clone()).on_click(
                                        move |_, _, cx| {
                                            view.update(cx, |view, cx| {
                                                view.toggle_facet(Facet::Group(key.clone()), cx)
                                            });
                                        },
                                    ))
                                })
                            })
                    })
                    .child(div().text_xs().text_color(muted_foreground).child(
                        if visible.len() == total {
                            format!("{total} 条")
                        } else {
                            format!("{} / {total} 条", visible.len())
                        },
                    )),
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
                                    let label = facet.label();
                                    Button::new(SharedString::from(format!("facet-{index}")))
                                        .xsmall()
                                        .outline()
                                        .max_w_full()
                                        .overflow_hidden()
                                        .label(format!("{label} ×"))
                                        .tooltip(format!("移除筛选 {label}"))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            view.update(cx, |view, cx| {
                                                // 按值移除：两次重绘之间连点两下，下标已经不对了。
                                                view.facets.retain(|existing| existing != &facet);
                                                view.selected.clear();
                                                view.cursor = 0;
                                                view.list_scroll.scroll_to(ListOffset::default());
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
                                        view.selected.clear();
                                        view.cursor = 0;
                                        view.list_scroll.scroll_to(ListOffset::default());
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
                        .flex_wrap()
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
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.center.update(cx, |center, cx| {
                                        center.request_remove_history(remove.clone(), window, cx)
                                    });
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
                                .child("已删除通知"),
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

    fn header(&self, total: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let unread = self.center.read(cx).unread_count();
        let now = cx.background_executor().now();
        let silenced = self.center.read(cx).is_silenced(now);
        let manual = self.center.read(cx).is_manually_silenced(now);
        let scheduled = self.center.read(cx).quiet_hours_active();
        let silence_text = if scheduled {
            format!("定时静默至 {}", self.center.read(cx).config.quiet_hours.end)
        } else {
            silence_label(self.center.read(cx).silenced_until_epoch(now))
        };
        let center = self.center.clone();

        h_flex()
            .w_full()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(17.)).font_semibold().child("通知中心"))
                    .when(total > 0, |this| {
                        this.child(div().text_xs().text_color(theme.muted_foreground).child(
                            if unread == 0 {
                                "没有未读通知".to_owned()
                            } else {
                                format!("{unread} 条未读")
                            },
                        ))
                    })
                    .when(silenced, |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(silence_text),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .child(
                        icon_button(
                            "toggle-silence",
                            if silenced {
                                IconName::BellOff
                            } else {
                                IconName::Bell
                            },
                            if manual {
                                "解除手动静默"
                            } else {
                                "静默 1 小时"
                            },
                        )
                        .selected(silenced)
                        .on_click(move |_, _, cx| {
                            center.update(cx, |center, cx| {
                                center.handle_command(Command::ToggleSilence, cx)
                            });
                        }),
                    )
                    .child(
                        Button::new("history-select")
                            .small()
                            .ghost()
                            .label(if self.selecting { "完成" } else { "选择" })
                            .disabled(total == 0)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.selecting = !this.selecting;
                                this.selected.clear();
                                window.focus(&this.list_focus, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("mark-all-read", IconName::CheckCheck, "全部标为已读")
                            .disabled(unread == 0)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.send(cx, Command::MarkAllRead)),
                            ),
                    )
                    .child(
                        icon_button("clear-history", IconName::Trash, "清空历史")
                            .disabled(total == 0 || self.clear_armed)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_armed = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("open-settings", IconName::Settings, "设置")
                            .on_click(|_, _, cx| crate::app::open_settings_window(cx)),
                    ),
            )
    }

    fn clear_confirmation(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .mx_3()
            .mb_2()
            .p_2()
            .gap_2()
            .items_center()
            .flex_wrap()
            .rounded(theme.radius)
            .bg(theme.danger.opacity(0.10))
            .child(div().flex_1().min_w_0().text_sm().child("清空所有通知？"))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("cancel-clear")
                            .small()
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| this.disarm_clear(cx))),
                    )
                    .child(
                        Button::new("confirm-clear")
                            .small()
                            .danger()
                            .label("确认清空")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_armed = false;
                                this.send(cx, Command::ClearHistory);
                            })),
                    ),
            )
    }

    fn empty_state(&self, no_history: bool, cx: &Context<Self>) -> impl IntoElement {
        let (icon, title, action) = if no_history {
            (
                IconName::Inbox,
                "暂无通知",
                Button::new("history-test-notification")
                    .small()
                    .outline()
                    .label("发送测试通知")
                    .on_click(cx.listener(|this, _, _, cx| {
                        crate::app::send_test_notification(&this.center, cx);
                    })),
            )
        } else {
            (
                IconName::Search,
                if self.facets.is_empty() && self.query.read(cx).value().is_empty() {
                    match self.filter {
                        HistoryFilter::Unread => "已全部读完",
                        HistoryFilter::Pending => "暂无待处理请求",
                        HistoryFilter::Failed => "没有未送达的决定",
                        _ => "没有匹配的通知",
                    }
                } else {
                    "没有匹配的通知"
                },
                Button::new("history-reset-filters")
                    .small()
                    .outline()
                    .label("重置搜索和筛选")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.query
                            .update(cx, |query, cx| query.set_value("", window, cx));
                        this.filter = HistoryFilter::All;
                        this.facets.clear();
                        this.set_cursor(0, cx);
                        window.focus(&this.list_focus, cx);
                    })),
            )
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .justify_center()
            .id("history-empty-state")
            .overflow_y_scroll()
            .p_3()
            .child(
                Empty::new()
                    .header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(Icon::new(icon)),
                            )
                            .title(EmptyTitle::new().child(title)),
                    )
                    .content(EmptyContent::new().child(action)),
            )
    }
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (total, read, live_ids) = {
            let center = self.center.read(cx);
            let total = center.history().len();
            let read: HashSet<Uuid> = center.read_ids().iter().copied().collect();
            let live_ids: HashSet<Uuid> = center.live().iter().map(|c| c.item.id).collect();
            (total, read, live_ids)
        };
        let mut counts = [0; FILTERS.len()];
        let visible = self.filtered_rows(cx, Some(&mut counts));
        self.clamp_cursor(visible.len());
        let ids: Vec<_> = visible.iter().map(|item| item.id).collect();
        let wide = window.viewport_size().width >= px(SPLIT_WIDTH);
        // 置顶改变排序后，详情和键盘操作仍应指向原通知。
        if wide && self.split_open && !self.selecting && ids != self.rendered_ids {
            if let Some(index) = self
                .expanded
                .and_then(|id| ids.iter().position(|x| *x == id))
            {
                self.cursor = index;
                self.reveal_cursor = true;
            } else {
                self.expanded = None;
            }
        }
        if ids != self.rendered_ids {
            self.hovered = self.hovered.filter(|id| ids.contains(id));
            let anchor = self.list_scroll.logical_scroll_top();
            self.list_scroll
                .reset_with_uniform_height(ids.len(), px(86.));
            if anchor.item_ix > 0
                && let Some(index) = self
                    .rendered_ids
                    .get(anchor.item_ix)
                    .and_then(|id| ids.iter().position(|x| x == id))
            {
                self.list_scroll.scroll_to(ListOffset {
                    item_ix: index,
                    ..anchor
                });
            }
            self.rendered_ids = ids;
        }
        if self.reveal_cursor && self.cursor < self.list_scroll.item_count() {
            if self.list_scroll.bounds_for_item(self.cursor).is_some() {
                self.list_scroll.scroll_to_reveal_item(self.cursor);
            } else {
                self.list_scroll.scroll_to(ListOffset {
                    item_ix: self.cursor,
                    offset_in_item: px(0.),
                });
            }
            self.reveal_cursor = false;
        }
        let now = now_epoch();
        let view = cx.entity();
        let theme = cx.theme().clone();
        let detail = visible
            .get(self.cursor)
            .filter(|_| wide && self.split_open && !self.selecting)
            .map(|item| (self.cursor, (*item).clone()));
        let detail_id = detail.as_ref().map(|(_, item)| item.id);
        let list = if visible.is_empty() {
            self.empty_state(total == 0, cx).into_any_element()
        } else {
            let indices: std::collections::HashMap<_, _> = self
                .center
                .read(cx)
                .history()
                .iter()
                .enumerate()
                .map(|(index, item)| (item.id, index))
                .collect();
            let positions: Vec<_> = visible.iter().map(|item| indices[&item.id]).collect();
            let latest = positions.iter().max().copied();
            let view = view.clone();
            let read = read.clone();
            let live_ids = live_ids.clone();
            let theme = theme.clone();
            div()
                .id("history-list")
                .flex_1()
                .min_w_0()
                .h_full()
                .px_3()
                .py_2()
                .child(
                    list(self.list_scroll.clone(), move |index, _, cx| {
                        let state = view.read(cx);
                        let history = state.center.read(cx).history();
                        let Some(item) = positions.get(index).and_then(|i| history.get(*i)) else {
                            return div().into_any_element();
                        };
                        let section = |item: &CardPayload| {
                            if item.pinned {
                                "置顶"
                            } else {
                                history_day(item.timestamp, now)
                            }
                        };
                        let label = section(item);
                        let first = index == 0
                            || history
                                .get(positions[index - 1])
                                .is_none_or(|previous| section(previous) != label);
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .when(first, |this| {
                                this.child(
                                    div()
                                        .px_2()
                                        .pt_2()
                                        .pb_1()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(label),
                                )
                            })
                            .child(HistoryRow {
                                item: item.clone(),
                                read: read.contains(&item.id),
                                live: live_ids.contains(&item.id),
                                selected: state.selected.contains(&item.id),
                                selecting: state.selecting,
                                index,
                                latest: Some(positions[index]) == latest,
                                expanded: !wide && state.expanded == Some(item.id),
                                detail_pane: false,
                                detail_open: detail_id == Some(item.id),
                                current: index == state.cursor,
                                now,
                                center: state.center.clone(),
                                view: view.clone(),
                            })
                            .into_any_element()
                    })
                    .size_full(),
                )
                .into_any_element()
        };

        v_flex()
            .id("history-panel")
            .track_focus(&self.list_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_list_key(event, window, cx);
            }))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.header(total, cx))
            .when(self.shortcuts_open, |this| {
                this.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_xs()
                        .child("↑↓ 移动　空格展开　↩ 打开原文　⌘F 搜索　⌘J 搜索全部　⌘Z 撤销"),
                )
            })
            .when(self.search_scope.is_some(), |this| {
                this.child(div().px_3().text_xs().child("搜索全部通知 · Esc 恢复筛选"))
            })
            .when(self.clear_armed, |this| {
                this.child(self.clear_confirmation(cx))
            })
            .when(total > 0 || self.center.read(cx).undo_available(), |this| {
                this.child(self.toolbar(&self.rendered_ids, total, counts, cx))
            })
            .child(Separator::horizontal())
            .when(!self.pending_arrivals.is_empty(), |this| {
                this.child(
                    Button::new("show-new-notifications")
                        .small()
                        .ghost()
                        .label(format!("↑ {} 条新通知", self.pending_arrivals.len()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.pending_arrivals.clear();
                            this.list_scroll.scroll_to(ListOffset::default());
                            this.set_cursor(0, cx);
                            window.focus(&this.list_focus, cx);
                        })),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(theme.muted.opacity(0.45))
                            .child(list),
                    )
                    .when_some(detail, |this, (index, item)| {
                        this.child(
                            v_flex()
                                .id(SharedString::from(format!("history-detail-{}", item.id)))
                                .w(relative(0.57))
                                .h_full()
                                .flex_shrink_0()
                                .overflow_y_scroll()
                                .border_l_1()
                                .border_color(theme.border)
                                .p_4()
                                .child(HistoryRow {
                                    item: item.clone(),
                                    read: read.contains(&item.id),
                                    live: live_ids.contains(&item.id),
                                    selected: false,
                                    selecting: self.selecting,
                                    index,
                                    latest: false,
                                    expanded: true,
                                    detail_pane: true,
                                    detail_open: false,
                                    current: false,
                                    now,
                                    center: self.center.clone(),
                                    view,
                                }),
                        )
                    }),
            )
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
                    .text_color(theme.foreground)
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
    selecting: bool,
    index: usize,
    latest: bool,
    expanded: bool,
    detail_pane: bool,
    detail_open: bool,
    current: bool,
    now: i64,
    center: Entity<NotificationCenter>,
    view: Entity<HistoryView>,
}

impl RenderOnce for HistoryRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let id = self.item.id;
        let comment = (!self.detail_open)
            .then(|| self.center.read(cx).comment_input_for(id))
            .flatten();
        // 决策已送出（或正在送）的条目不再画决策类按钮。
        let center = self.center.read(cx);
        let has_actions = self
            .item
            .actions
            .iter()
            .any(|action| center.action_available(&self.item, action));

        let view = self.view.clone();
        let status = match self.item.resolution.as_ref().map(|r| &r.delivery) {
            Some(DeliveryState::Failed { .. }) => {
                Some(("未送达", IconName::TriangleAlert, theme.warning))
            }
            Some(DeliveryState::Pending) => Some(("发送中", IconName::RotateCcw, theme.info)),
            Some(DeliveryState::Done) => Some(("已完成", IconName::CircleCheck, theme.success)),
            None if HistoryFilter::Pending.matches(&self.item, center) => {
                Some(("待处理", IconName::Inbox, theme.info))
            }
            None => self.item.task_state.map(|state| {
                let (icon, color) = match state {
                    crate::model::TaskState::Running => (IconName::RotateCcw, theme.info),
                    crate::model::TaskState::Succeeded => (IconName::CircleCheck, theme.success),
                    crate::model::TaskState::Cancelled => (IconName::Inbox, theme.muted_foreground),
                    _ => (IconName::TriangleAlert, theme.warning),
                };
                (state.label(), icon, color)
            }),
        };
        let show_tile =
            !self.detail_pane && !self.selecting && window.viewport_size().width >= px(SPLIT_WIDTH);
        let row_view = view.clone();
        let index = self.index;
        let selecting = self.selecting;
        let selected = self.selected;
        let current = self.current;
        let hovered = self.view.read(cx).hovered;
        let hover_view = self.view.clone();
        let row = h_flex()
            .id(if self.detail_pane {
                ElementId::Name(format!("history-content-{id}").into())
            } else {
                ElementId::Uuid(id)
            })
            .test_support()
            .w_full()
            .items_start()
            .gap_2()
            .p_3()
            .rounded(px(12.))
            .when(selected || current || self.detail_open, |this| {
                this.bg(theme.info.opacity(0.13))
            })
            .when(
                !selected && !current && !self.detail_open && !self.detail_pane,
                |this| this.hover(|this| this.bg(theme.accent.opacity(0.55))),
            )
            .cursor_pointer()
            .when(current, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_2()
                        .bottom_2()
                        .w(px(2.))
                        .rounded_full()
                        .bg(theme.info)
                        .id(SharedString::from(format!("history-cursor-{id}")))
                        .test_support(),
                )
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                row_view.update(cx, |view, cx| {
                    window.focus(&view.list_focus, cx);
                    if selecting {
                        view.cursor = index;
                        if !view.selected.remove(&id) {
                            view.selected.insert(id);
                        }
                        cx.notify();
                    } else {
                        view.toggle_expanded(id, index, window, cx);
                    }
                });
            })
            .when(!self.detail_pane && !selecting, |row| {
                row.on_hover(move |inside, _, cx| {
                    hover_view.update(cx, |v, cx| {
                        if *inside {
                            v.hovered = Some(id)
                        } else if v.hovered == Some(id) {
                            v.hovered = None
                        } else {
                            return;
                        }
                        cx.notify();
                    });
                })
            });
        if !self.expanded && !self.selecting && hovered != Some(id) && comment.is_none() {
            let summary = hovered.is_none() && self.latest;
            return row.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .id(SharedString::from(format!("history-expand-{id}")))
                            .test_support()
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .child(self.item.title.clone()),
                    )
                    .when(summary && !self.item.body_markdown.is_empty(), |row| {
                        row.child(
                            div()
                                .text_sm()
                                .line_clamp(1)
                                .text_color(theme.muted_foreground)
                                .child(plain_text(&self.item.body_markdown)),
                        )
                    }),
            );
        }
        row.when(hovered == Some(id), |r| r.bg(theme.info.opacity(0.10)))
            .when(show_tile, |this| {
                let (_, icon, color) = status.unwrap_or_else(|| match self.item.urgency {
                    Urgency::Critical => ("", IconName::TriangleAlert, theme.danger),
                    _ => ("", IconName::Bell, theme.info),
                });
                this.child(
                    h_flex()
                        .size(px(34.))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(color.opacity(0.12))
                        .child(Icon::new(icon).text_color(color)),
                )
            })
            .when(selecting, |this| {
                this.child(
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
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .when(self.detail_pane, |this| this.gap_3())
                    .when_some(status, |this, (label, icon, color)| {
                        this.child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .flex_wrap()
                                .text_xs()
                                .font_medium()
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .rounded_full()
                                        .px_2()
                                        .py_0p5()
                                        .bg(color.opacity(0.13))
                                        .when(!show_tile, |this| {
                                            this.child(Icon::new(icon).xsmall().text_color(color))
                                        })
                                        .child(label),
                                )
                                .when(self.expanded && center.has_waiters(id), |this| {
                                    this.child(
                                        div()
                                            .text_color(theme.muted_foreground)
                                            .child(center.wait_label(id, cx)),
                                    )
                                }),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_medium()
                                    .when(self.expanded, |this| {
                                        this.text_size(px(if self.detail_pane { 21. } else { 17. }))
                                            .font_semibold()
                                    })
                                    .when(!self.read, |this| this.font_semibold())
                                    .when(!self.expanded, |this| this.line_clamp(2))
                                    .child(self.item.title.clone()),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .when(!self.read, |this| {
                                        this.child(div().size_1p5().rounded_full().bg(theme.info))
                                    })
                                    .child(format_timestamp(self.item.timestamp, self.now)),
                            ),
                    )
                    .when(!self.item.body_markdown.trim().is_empty(), |this| {
                        if self.expanded {
                            this.child(expanded_body(&self.item, cx))
                        } else {
                            this.child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .line_clamp(1)
                                    .child(plain_text(&self.item.body_markdown)),
                            )
                        }
                    })
                    .when_some(
                        self.item
                            .island
                            .clone()
                            .filter(|_| self.expanded || self.item.task_state.is_some()),
                        |this, island| this.child(island_view(&island, theme)),
                    )
                    .when(!self.detail_open && !self.item.tags.is_empty(), |this| {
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
                    .when(
                        self.expanded && !self.selecting && has_actions && comment.is_none(),
                        |this| this.child(self.actions_row(cx)),
                    )
                    .when_some(
                        self.item.resolution.as_ref().filter(|_| self.expanded),
                        |this, resolution| this.child(self.resolution_line(resolution, cx)),
                    )
                    .when(self.expanded && self.item.task_state.is_some(), |row| {
                        row.child(
                            Button::new(SharedString::from(format!("copy-task-{id}")))
                                .ghost()
                                .xsmall()
                                .label("复制任务 ID")
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()))
                                }),
                        )
                    })
                    .when_some(self.item.remind_at, |this, at| {
                        let actor = self.center.clone();
                        this.child(
                            Button::new(SharedString::from(format!("cancel-reminder-{id}")))
                                .xsmall()
                                .ghost()
                                .label(format!("{} 提醒 · 取消", crate::timefmt::format_clock(at)))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    actor.update(cx, |c, cx| c.remind(id, None, cx));
                                }),
                        )
                    })
                    .when_some(comment, |this, input: Entity<InputState>| {
                        this.child(CommentEntry {
                            card: id,
                            input,
                            option: self.center.read(cx).comment_option_for(id).cloned(),
                            center: self.center.downgrade(),
                        })
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .when(self.detail_open, |this| {
                                this.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(
                                            self.item.grouping_key().unwrap_or_default().to_owned(),
                                        ),
                                )
                            })
                            .when(!self.detail_open, |this| this.child(self.meta_line(cx)))
                            .child(self.row_actions()),
                    ),
            )
    }
}

impl HistoryRow {
    /// 元信息行：置顶标记、紧急度、分组、顶替次数、屏上 / 未上屏和组静音。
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
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap_1()
            .items_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .when_some(self.item.source.clone(), |line, source| {
                let view = self.view.clone();
                line.child(
                    Button::new(SharedString::from(format!("source-{id}")))
                        .xsmall()
                        .ghost()
                        .label(source.clone())
                        .tooltip("只看此来源")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            view.update(cx, |view, cx| {
                                view.toggle_facet(Facet::Source(source.clone()), cx)
                            });
                        }),
                )
            })
            .when(self.item.sensitive, |this| this.child("仅本次会话"))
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
                        .secondary()
                        .max_w_full()
                        .overflow_hidden()
                        .label(key.clone())
                        .tooltip(format!("只看分组 {key}"))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            view.update(cx, |view, cx| {
                                view.toggle_facet(Facet::Group(key.clone()), cx)
                            });
                        }),
                )
            }
            None => line,
        };
        line = line
            .when_some(replacement_label(self.item.occurrences), |this, label| {
                this.child(label)
            })
            .when(self.live, |this| this.child("屏上"))
            .when(self.item.withheld, |this| this.child("未上屏"));
        if let Some(key) = group_key {
            let center = self.center.clone();
            line = line.child(
                icon_button(
                    SharedString::from(format!("group-silence-{id}")),
                    if group_silenced {
                        IconName::BellOff
                    } else {
                        IconName::Bell
                    },
                    if group_silenced {
                        "解除分组静音"
                    } else {
                        "静音此组 1 小时"
                    },
                )
                .xsmall()
                .selected(group_silenced)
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
        line.into_any_element()
    }

    /// 行里的动作按钮。`decided` = 决策已经送出（或正在送）：这时决策类按钮
    /// 不再画——再点一次等于把同一次批准重发。普通链接不受影响。
    /// 下标仍是动作在原列表里的位置（执行时按它取动作）。
    fn actions_row(&self, cx: &App) -> AnyElement {
        let id = self.item.id;
        let buttons: Vec<AnyElement> = self
            .item
            .actions
            .iter()
            .enumerate()
            .filter(|(_, action)| self.center.read(cx).action_available(&self.item, action))
            .map(|(index, action)| {
                let center = self.center.clone();
                if action.options.is_empty() {
                    action_button(&center.downgrade(), id, index, action)
                        .tooltip(action_hint(action))
                        .into_any_element()
                } else {
                    option_button(&center.downgrade(), id, index, action, Anchor::TopRight)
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
                        .label("重试送达")
                        .tooltip("沿用原决定、选项和批注重新发送")
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            center.update(cx, |center, cx| center.request_retry(id, window, cx));
                        }),
                )
            })
            .into_any_element()
    }

    /// 行尾的管理按钮：展开全文、置顶、标已读 / 未读、删除。
    fn row_actions(&self) -> AnyElement {
        let id = self.item.id;

        let view = self.view.clone();
        let index = self.index;
        let expanded = self.expanded || self.detail_open;
        let view_pin = self.view.clone();
        let pinned = self.item.pinned;
        h_flex()
            .flex_shrink_0()
            .when(!self.detail_pane, |this| {
                this.child(
                    icon_button(
                        SharedString::from(format!("history-expand-{id}")),
                        if expanded {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        },
                        if expanded { "收起" } else { "展开全文" },
                    )
                    .xsmall()
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        view.update(cx, |view, cx| view.toggle_expanded(id, index, window, cx));
                    }),
                )
            })
            .when(
                self.item.click_url.is_some() && !self.selecting && !self.detail_open,
                |this| {
                    let center = self.center.clone();
                    this.child(
                        icon_button(
                            SharedString::from(format!("history-link-{id}")),
                            IconName::ExternalLink,
                            "打开原文",
                        )
                        .xsmall()
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            center.update(cx, |center, cx| {
                                center.handle_command(Command::Tap(id), cx)
                            });
                        }),
                    )
                },
            )
            .when(self.expanded && !self.selecting, |this| {
                this.child(
                    icon_button(
                        SharedString::from(format!("history-pin-{id}")),
                        if pinned {
                            IconName::PinOff
                        } else {
                            IconName::Pin
                        },
                        if pinned { "取消置顶" } else { "置顶" },
                    )
                    .xsmall()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        view_pin.update(cx, |view, cx| {
                            view.expanded = Some(id);
                            view.cursor = index;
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
                    icon_button(
                        SharedString::from(button_id),
                        if read {
                            IconName::CircleDot
                        } else {
                            IconName::Check
                        },
                        label,
                    )
                    .xsmall()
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
                    icon_button(
                        SharedString::from(format!("history-delete-{id}")),
                        IconName::Trash,
                        "删除",
                    )
                    .xsmall()
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        center.update(cx, |center, cx| {
                            center.request_remove_history(vec![id], window, cx)
                        });
                    })
                })
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        FILTERS, Facet, HistoryFilter, PRIMARY_FILTERS, facets_match, more_label,
        replacement_label, visible_history,
    };
    use crate::model::CardPayload;

    #[test]
    fn replacement_label_counts_cards_that_were_replaced() {
        assert_eq!(replacement_label(0), None);
        assert_eq!(replacement_label(1), None);
        assert_eq!(replacement_label(2).as_deref(), Some("已顶替 1 条"));
        assert_eq!(replacement_label(4).as_deref(), Some("已顶替 3 条"));
    }

    /// 主条四项、其余进「更多」；被收进去的那项选中时，按钮上要显示它的名字。
    #[test]
    fn only_four_filters_stay_on_the_toolbar() {
        assert_eq!(PRIMARY_FILTERS.len(), 4);
        for (_, _, filter) in FILTERS {
            assert_eq!(
                more_label(filter).is_some(),
                !PRIMARY_FILTERS.contains(&filter),
                "{filter:?}"
            );
        }
        assert_eq!(more_label(HistoryFilter::All), None);
        assert_eq!(more_label(HistoryFilter::Issues), Some("任务异常"));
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

        let all = visible_history(&items, |_| true, &none, "  ");
        assert_eq!(all[0].id, newer.id, "最新的在前");
        assert_eq!(all[1].id, older.id);

        let unread = visible_history(&items, |item| !read.contains(&item.id), &none, "");
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].id, newer.id);

        let withheld = visible_history(&items, |item| item.withheld, &none, "");
        assert_eq!(withheld.len(), 1);
        assert_eq!(withheld[0].id, newer.id);

        let by_body = visible_history(&items, |_| true, &none, "红了");
        assert_eq!(by_body.len(), 1);
        assert_eq!(by_body[0].id, older.id, "搜的是去掉记号的正文");

        let by_group = visible_history(&items, |_| true, &none, "CI");
        assert_eq!(by_group.len(), 1);
        assert_eq!(by_group[0].id, older.id);

        let by_tag = visible_history(&items, |_| true, &none, "inbox");
        assert_eq!(by_tag.len(), 1);

        let missed = visible_history(&items, |item| !read.contains(&item.id), &none, "构建");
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

        let rows = visible_history(&items, |_| true, &[], "");
        let titles: Vec<&str> = rows.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(
            titles,
            ["middle", "newer", "older"],
            "置顶的排最前，其余仍是新的在前"
        );
    }
}
