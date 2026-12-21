//! Shared banner actions and native island history. Sender commands stay in Rust.
use super::*;
use crate::history_view::HistoryFilter;
use crate::model::ActionResolution;

pub(crate) const ROW: i32 = 1000;
const ACTION: i32 = 30;
const OPTION: i32 = 200;
pub(crate) const CONFIRM: i32 = 50;
const RETRY: i32 = 51;
const LINK: i32 = 52;
const LIMIT: usize = 5;

pub(crate) struct Page {
    pub(crate) token: Uuid,
    history: Option<HistoryFilter>,
    item: Option<CardPayload>,
    action: Option<usize>,
    option: Option<usize>,
    retry: Option<(Uuid, ActionResolution)>,
}

fn needs_confirmation(action: &crate::model::NotificationAction) -> bool {
    action.wants_comment
        || action.kind.is_decision()
        || action.style == crate::model::ActionStyle::Danger
}

#[derive(Default)]
pub(crate) struct Choices {
    pub buttons: Vec<(i32, String)>,
    pub comment: bool,
    pub selected: Option<i32>,
    pub confirm: Option<String>,
    pub danger: bool,
}

fn option_tag(i: usize, j: usize) -> i32 {
    OPTION + (i * crate::validator::MAX_ACTION_OPTIONS + j) as i32
}

impl Page {
    pub(crate) fn history(filter: HistoryFilter) -> Self {
        Self {
            token: Uuid::new_v4(),
            history: Some(filter),
            item: None,
            action: None,
            option: None,
            retry: None,
        }
    }

    pub(crate) fn detail(item: CardPayload) -> Self {
        Self {
            history: None,
            item: Some(item),
            ..Self::history(HistoryFilter::All)
        }
    }

    pub(crate) fn front(&self) -> Option<Uuid> {
        self.item
            .as_ref()
            .filter(|_| self.history.is_none())
            .map(|i| i.id)
    }

    pub(crate) fn editing(&self) -> bool {
        self.action.is_some() || self.retry.is_some()
    }

    fn back(&mut self) -> bool {
        self.option = None;
        if self.retry.take().is_some() || self.action.take().is_some() {
            return true;
        }
        self.item.take().is_some() && self.history.is_some()
    }

    pub(crate) fn choices(&self, c: &NotificationCenter, item: &CardPayload) -> Choices {
        let mut form = Choices::default();
        for (i, a) in item
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| c.action_available(item, a))
        {
            if a.wants_comment {
                form.comment = true;
            }
            if a.options.is_empty() {
                form.buttons.push((ACTION + i as i32, a.label.clone()));
            } else {
                for (j, o) in a.options.iter().enumerate() {
                    let label = if item.actions.len() == 1 {
                        o.label.clone()
                    } else {
                        format!("{} · {}", a.label, o.label)
                    };
                    form.buttons.push((option_tag(i, j), label));
                }
            }
            if self.action == Some(i) {
                form.selected = Some(self.option.map_or(ACTION + i as i32, |j| option_tag(i, j)));
                form.danger = a.style == crate::model::ActionStyle::Danger;
                form.confirm = Some(format!("确认{}", a.label));
            }
        }
        if form.confirm.is_none()
            && item.actions.len() == 1
            && !item.actions[0].options.is_empty()
            && !form.buttons.is_empty()
        {
            form.confirm = Some(format!("确认{}", item.actions[0].label));
        }
        form
    }

    pub(crate) fn current(&self, c: &NotificationCenter) -> Option<CardPayload> {
        let expected = self.item.as_ref()?;
        let item = c.find_item(expected.id)?;
        (item.title == expected.title
            && item.body_markdown == expected.body_markdown
            && item.actions == expected.actions
            && item.click_url == expected.click_url
            && item.retry_of == expected.retry_of)
            .then_some(item)
    }

    pub(crate) fn render(&self, c: &NotificationCenter, cx: &App, rows: &mut Vec<Uuid>) -> Value {
        let mut data = json!({"width":c.config.toast.width,"follow":c.config.follow_pointer,"lines":6,
            "source":"通知","title":"","body":"","detail":"","expand":"返回","prominent":true,"close":true,
            "page":true,"reduce":cx.reduce_motion(),"buttons":[]});
        if c.redact_for_capture() {
            data["title"] = "通知（内容已隐藏）".into();
            data["hidden"] = true.into();
            return data;
        }
        let mut buttons = Vec::<(i32, String)>::new();
        let island = c.config.toast.backend == ToastBackend::Island;
        if island {
            data["manage"] = true.into();
        }
        if self.item.is_none() {
            let filter = self.history.unwrap();
            let items: Vec<_> = c
                .history()
                .iter()
                .rev()
                .filter(|i| filter.matches(i, c))
                .take(LIMIT)
                .collect();
            data["source"] = "通知历史".into();
            data["status"] = format!("{} 条", items.len()).into();
            data["title"] = if items.is_empty() {
                "暂无通知"
            } else {
                match filter {
                    HistoryFilter::Pending => "待处理",
                    HistoryFilter::Running => "进行中",
                    HistoryFilter::Issues => "任务异常",
                    HistoryFilter::Failed => "未送达",
                    HistoryFilter::Unread => "未读",
                    HistoryFilter::Completed => "已结束",
                    HistoryFilter::Withheld => "未上屏",
                    HistoryFilter::All => "最近通知",
                }
            }
            .into();
            data["expand"] = "".into();
            data["prominent"] = false.into();
            data["latest"] = true.into();
            let mut summaries = vec![];
            for item in items {
                let copy = toast_copy(item);
                buttons.push((ROW + rows.len() as i32, copy.title.to_string()));
                summaries.push(copy.body.to_string());
                rows.push(item.id);
            }
            data["summaries"] = json!(summaries);
        } else if let Some(item) = self.current(c) {
            let copy = toast_copy(&item);
            if self.history.is_none() {
                let controls = Controls::current(c, &item, cx);
                data = payload(&c.config, &item, &copy, c.live().len(), controls);
                data["lines"] = c.config.toast.body_max_lines.max(12).into();
                data["page"] = true.into();
                data["front"] = true.into();
                if island {
                    data["manage"] = true.into();
                    let mut recent = vec![];
                    let mut summaries = vec![];
                    for older in c
                        .history()
                        .iter()
                        .rev()
                        .filter(|i| i.id != item.id)
                        .take(LIMIT - 1)
                    {
                        let copy = toast_copy(older);
                        recent.push((ROW + rows.len() as i32, copy.title.to_string()));
                        summaries.push(copy.body.to_string());
                        rows.push(older.id);
                    }
                    data["recent"] = json!(recent);
                    data["summaries"] = json!(summaries);
                }
                data["reduce"] = cx.reduce_motion().into();
                data["compactAfter"] = 0.into();
                data["more"] =
                    (!self.editing() && !controls.actionable && controls.seconds.is_none()).into();
            } else {
                data["title"] = copy.title.as_ref().into();
                data["body"] = copy.body.as_ref().into();
                data["detail"] = copy.context.as_ref().into();
                data["source"] = item.source.as_deref().unwrap_or("通知详情").into();
                data["status"] = c
                    .wait_seconds(item.id, cx)
                    .map_or_else(
                        || crate::timefmt::format_clock(item.timestamp),
                        |s| format!("{s} 秒"),
                    )
                    .into();
            }
            if self.retry.is_some() {
                data["detail"] = "沿用原决定、选项和批注重新发送".into();
                buttons.push((CONFIRM, "确认重试送达".into()));
            } else {
                let form = self.choices(c, &item);
                buttons = form.buttons;
                if island
                    && c.ask_has_ended(item.id)
                    && item.actions.iter().any(|a| a.wants_comment)
                {
                    data["retainDraft"] = item.id.to_string().into();
                    data["detail"] = "等待已结束，批注未发送".into();
                }
                if form.comment {
                    data["comment"] = item.id.to_string().into();
                }
                if let Some(selected) = form.selected {
                    data["selected"] = selected.into();
                }
                if self.history.is_some() && item.click_url.is_some() && !c.has_waiters(item.id) {
                    buttons.push((LINK, "打开原文".into()))
                }
                if let Some(label) = form.confirm {
                    data["needsChoice"] = form.selected.is_none().into();
                    data["danger"] = form.danger.into();
                    buttons.push((CONFIRM, label));
                }
                if !buttons.is_empty() {
                    data["form"] = true.into();
                    data["expand"] = "取消".into();
                    data["detail"] = "".into();
                }
                if buttons.is_empty() && c.retryable(item.retry_of.unwrap_or(item.id)).is_some() {
                    buttons.push((RETRY, "重试送达".into()))
                }
            }
        } else {
            data["title"] = "通知已更新或移除，请返回".into()
        }
        if self.front().is_some() && !self.editing() && data["needsChoice"] != true {
            data["expand"] = "".into();
        }
        data["buttons"] = json!(buttons);
        data
    }
}

pub(crate) fn handle(
    c: &mut NotificationCenter,
    token: Uuid,
    event: i32,
    row: Option<Uuid>,
    comment: String,
    cx: &mut Context<NotificationCenter>,
) {
    let Some(active) = c.island_page.as_ref() else {
        return;
    };
    if active.token != token && !(event == LEAVE && active.front() == Some(token)) {
        return;
    }
    if c.config.toast.backend == ToastBackend::Island {
        if event == LEAVE {
            if !active.editing() && comment.is_empty() {
                c.hide_island(cx);
            }
            return;
        }
        if event == MANAGE && !c.redact_for_capture() {
            if !active.editing() && comment.is_empty() {
                c.hide_island(cx);
            }
            cx.defer(|cx| crate::app::open_history_manager(cx));
            return;
        }
    }
    if let Some(id) = active.front() {
        match event {
            LEAVE if !active.editing() && comment.is_empty() => {
                c.set_stack_hovered(false, cx);
                return;
            }
            HISTORY | MORE | CLOSE | OPEN => {
                if event == OPEN
                    && (c.redact_for_capture() || active.current(c).is_none() || c.has_waiters(id))
                {
                    return;
                }
                if event == OPEN
                    && (active.editing()
                        || active.item.as_ref().is_none_or(|i| i.click_url.is_none()))
                {
                    return;
                }
                if event == CLOSE && c.has_waiters(id) {
                    return;
                }
                c.show_island(None, cx);
                super::handle_event(c, id, event, cx);
                return;
            }
            _ => {}
        }
    }
    if matches!(event, ENTER | LEAVE | OPEN) {
        return;
    }
    let mut page = *c.island_page.take().unwrap();
    if event == CLOSE || c.redact_for_capture() {
        if c.config.toast.backend == ToastBackend::Island {
            c.hide_island(cx)
        } else {
            c.show_island(None, cx)
        }
        return;
    }
    let mut keep = true;
    if event == EXPAND {
        keep = page.front().is_none() && page.back();
    } else if let Some(id) = row {
        let filter = page.history.unwrap_or(HistoryFilter::All);
        if let Some(item) = c.find_item(id)
            && filter.matches(&item, c)
        {
            page = Page::history(filter);
            page.item = Some(item);
            c.handle_command(Command::MarkRead(vec![id]), cx);
        }
    } else if let Some(item) = page.current(c) {
        if event == RETRY {
            let id = item.retry_of.unwrap_or(item.id);
            page.retry = c.retryable(id).cloned().map(|r| (id, r));
        } else if event == CONFIRM
            && let Some((id, expected)) = &page.retry
        {
            if c.retryable(*id) == Some(expected) {
                c.handle_command(Command::RetryAction(*id), cx)
            }
            keep = false;
        } else if event == LINK && item.click_url.is_some() && !c.has_waiters(item.id) {
            if c.is_live(item.id) {
                c.click_banner(item.id, cx);
            } else {
                c.tap(item.id, cx);
            }
            keep = false;
        } else {
            if event != CONFIRM {
                for (i, a) in item
                    .actions
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| c.action_available(&item, a))
                {
                    let option = a
                        .options
                        .iter()
                        .enumerate()
                        .position(|(j, _)| event == option_tag(i, j));
                    if option.is_some() || (event == ACTION + i as i32 && a.options.is_empty()) {
                        page.action = Some(i);
                        page.option = option;
                        break;
                    }
                }
            }
            if let Some(i) = page.action {
                let a = &item.actions[i];
                let option = page.option.map(|j| a.options[j].clone());
                if (a.options.is_empty() || option.is_some())
                    && c.action_available(&item, a)
                    && (event == CONFIRM || !needs_confirmation(a))
                {
                    c.perform_action(item.id, i, a.wants_comment.then_some(comment), option, cx);
                    keep = false;
                }
            }
        }
    }
    page.token = Uuid::new_v4();
    c.show_island(keep.then_some(page), cx);
}
