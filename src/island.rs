//! Navigation within the native island. Only labels and numeric button tags cross into AppKit.
use super::*;
use crate::history_view::HistoryFilter;
use crate::model::ActionResolution;

pub(super) const ROW: i32 = 1000;
const PREVIOUS: i32 = 20;
const NEXT: i32 = 21;
const ACTION: i32 = 30;
const OPTION: i32 = 40;
const CONFIRM: i32 = 50;
const RETRY: i32 = 51;
const LINK: i32 = 52;
const LIMIT: usize = 6;

pub(crate) struct Page {
    pub(crate) token: Uuid,
    history: Option<(HistoryFilter, usize)>,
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

impl Page {
    pub(crate) fn history(filter: HistoryFilter) -> Self {
        Self {
            token: Uuid::new_v4(),
            history: Some((filter, 0)),
            item: None,
            action: None,
            option: None,
            retry: None,
        }
    }

    pub(super) fn detail(item: CardPayload, c: &NotificationCenter) -> Self {
        Self {
            history: None,
            action: Self::single_action(&item, c),
            item: Some(item),
            ..Self::history(HistoryFilter::All)
        }
    }

    fn single_action(item: &CardPayload, c: &NotificationCenter) -> Option<usize> {
        let [action] = item.actions.as_slice() else {
            return None;
        };
        (item.click_url.is_none()
            && item.retry_of.is_none()
            && c.action_available(item, action)
            && (action.wants_comment || !action.options.is_empty()))
        .then_some(0)
    }

    fn back(&mut self) -> bool {
        self.option = None;
        if self.retry.take().is_some()
            || (self.action.take().is_some()
                && self.item.as_ref().is_some_and(|i| {
                    i.actions.len() > 1 || i.click_url.is_some() || i.retry_of.is_some()
                }))
        {
            return true;
        }
        self.item.take().is_some() && self.history.is_some()
    }

    fn current(&self, c: &NotificationCenter) -> Option<CardPayload> {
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
        if self.item.is_none() {
            let (filter, page) = self.history.unwrap();
            let items: Vec<_> = c
                .history()
                .iter()
                .rev()
                .filter(|i| filter.matches(i, c))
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
                    HistoryFilter::All => "全部通知",
                }
            }
            .into();
            data["expand"] = "收起".into();
            if page > 0 {
                buttons.push((PREVIOUS, "上一页".into()))
            }
            for item in items.iter().skip(page * LIMIT).take(LIMIT) {
                let mark = if c.read_ids().contains(&item.id) {
                    "　"
                } else {
                    "● "
                };
                buttons.push((
                    ROW + rows.len() as i32,
                    format!(
                        "{mark}{}    {}",
                        crate::timefmt::format_clock(item.timestamp),
                        toast_copy(item).title
                    ),
                ));
                rows.push(item.id);
            }
            if items.len() > (page + 1) * LIMIT {
                buttons.push((NEXT, "下一页".into()))
            }
        } else if let Some(item) = self.current(c) {
            let copy = toast_copy(&item);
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
            if self.retry.is_some() {
                data["detail"] = "沿用原决定、选项和批注重新发送".into();
                buttons.push((CONFIRM, "确认重试送达".into()));
            } else if let Some(index) = self.action {
                let a = &item.actions[index];
                if !c.action_available(&item, a) {
                    data["detail"] = "操作已失效".into();
                } else {
                    data["detail"] = "".into();
                    data["close"] = false.into();
                    data["expand"] = "取消".into();
                    data["form"] = true.into();
                    for (i, o) in a.options.iter().enumerate() {
                        buttons.push((OPTION + i as i32, o.label.clone()));
                    }
                    if let Some(i) = self.option {
                        data["selected"] = (OPTION + i as i32).into();
                    }
                    if a.wants_comment {
                        // The event token changes on every selection. The draft belongs to the action.
                        data["comment"] = format!("{}:{index}", item.id).into();
                    }
                    if needs_confirmation(a) {
                        data["needsChoice"] =
                            (!a.options.is_empty() && self.option.is_none()).into();
                        data["danger"] = (a.style == crate::model::ActionStyle::Danger).into();
                        buttons.push((CONFIRM, format!("确认{}", a.label)));
                    } else {
                        data["detail"] = a.label.clone().into();
                    }
                }
            } else {
                for (i, a) in item.actions.iter().enumerate() {
                    if c.action_available(&item, a) {
                        buttons.push((ACTION + i as i32, a.label.clone()))
                    }
                }
                if c.retryable(item.retry_of.unwrap_or(item.id)).is_some() {
                    buttons.push((RETRY, "重试送达".into()))
                }
                if item.click_url.is_some() && !c.has_waiters(item.id) {
                    buttons.push((LINK, "打开原文".into()))
                }
            }
        } else {
            data["title"] = "通知已更新或移除，请返回".into()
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
    if c.island_page.as_ref().is_none_or(|p| p.token != token) {
        return;
    }
    if matches!(event, ENTER | LEAVE | OPEN) {
        return;
    }
    let mut page = *c.island_page.take().unwrap();
    if event == CLOSE || c.redact_for_capture() {
        c.show_island(None, cx);
        return;
    }
    let mut keep = true;
    if event == EXPAND {
        keep = page.back();
    } else if page.item.is_none() {
        let (filter, offset) = page.history.as_mut().unwrap();
        if event == PREVIOUS {
            *offset = offset.saturating_sub(1)
        } else if event == NEXT {
            *offset += 1
        } else if let Some(id) = row
            && let Some(item) = c.find_item(id)
            && filter.matches(&item, c)
        {
            page.action = Page::single_action(&item, c);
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
            if (ACTION..OPTION).contains(&event) && page.action.is_none() {
                let i = (event - ACTION) as usize;
                if item
                    .actions
                    .get(i)
                    .is_some_and(|a| c.action_available(&item, a))
                {
                    page.action = Some(i)
                }
            }
            if let Some(i) = page.action {
                let a = &item.actions[i];
                if (OPTION..CONFIRM).contains(&event)
                    && a.options.get((event - OPTION) as usize).is_some()
                {
                    page.option = Some((event - OPTION) as usize);
                }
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
