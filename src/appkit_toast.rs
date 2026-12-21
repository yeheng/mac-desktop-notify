//! AppKit renders the front card and native island pages. Rust owns decisions.
#[path = "island.rs"]
pub(crate) mod island;
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    time::Instant,
};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gpui_kit::{App, Context};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::card::{ToastCopy, toast_copy};
use crate::center::{Command, NotificationCenter};
use crate::config::{Config, ToastBackend, ToastPosition, ToastStyle};
use crate::model::{CardPayload, Urgency};

type Callback = extern "C" fn(*const c_void, i32, *const u8, usize);

unsafe extern "C" {
    fn mdn_panel_create(
        callback: Option<Callback>,
        context: *const c_void,
        island: bool,
    ) -> *mut c_void;
    fn mdn_panel_show(panel: *mut c_void, bytes: *const u8, len: usize);
    fn mdn_panel_progress(panel: *mut c_void, value: f64, seconds: f64);
    fn mdn_panel_hide(panel: *mut c_void, immediate: bool);
    fn mdn_panel_watch(panel: *mut c_void, follow: bool, width: u32, height: u32, delay_ms: u32);
    fn mdn_panel_destroy(panel: *mut c_void);
}

struct Events {
    id: Cell<Option<Uuid>>,
    rows: RefCell<Vec<Uuid>>,
    sender: UnboundedSender<(Uuid, i32, Option<Uuid>, String)>,
}

// Never borrow the GPUI entity within an AppKit event or a tracking-area callback.
extern "C" fn on_event(context: *const c_void, event: i32, bytes: *const u8, len: usize) {
    // SAFETY: live() pins the box until destroy() disconnects this callback on the main thread.
    let events = unsafe { &*context.cast::<Events>() };
    if event == WAKE {
        let _ = events
            .sender
            .unbounded_send((Uuid::nil(), event, None, String::new()));
    } else if let Some(id) = events.id.get() {
        let row = events
            .rows
            .borrow()
            .get(event.wrapping_sub(island::ROW) as usize)
            .copied();
        let comment = if len == 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes, len) }).into_owned()
        };
        let _ = events.sender.unbounded_send((id, event, row, comment));
    }
}

// Matches the control tags in appkit_toast.m. Ignore unknown tags and stale clicks.
const OPEN: i32 = 1;
pub(crate) const CLOSE: i32 = 2;
pub(crate) const EXPAND: i32 = 3;
const HISTORY: i32 = 10;
pub(crate) const WAKE: i32 = 11;
const MANAGE: i32 = 12;
pub(crate) const ENTER: i32 = 4;
pub(crate) const LEAVE: i32 = 5;
pub(crate) const MORE: i32 = 6;
pub(crate) const UNREAD: i32 = 7;
pub(crate) const MUTE: i32 = 8;
pub(crate) const UNMUTE: i32 = 9;
pub(crate) const REMIND: i32 = 100;

#[derive(Clone, Copy, Default, PartialEq)]
struct Controls {
    hidden: bool,
    seconds: Option<u64>,
    ended: bool,
    actionable: bool,
    menu: bool,
    reminder: bool,
    muted: Option<bool>,
}

impl Controls {
    fn current(center: &NotificationCenter, item: &CardPayload, cx: &App) -> Self {
        let id = item.id;
        let hidden = center.redact_for_capture();
        let seconds = center.wait_seconds(id, cx);
        let menu = !hidden && seconds.is_none() && center.toast_menu == Some(id);
        Self {
            hidden,
            seconds,
            menu,
            ended: center.ask_has_ended(id),
            actionable: item.retry_of.is_some()
                || item
                    .actions
                    .iter()
                    .any(|a| center.action_available(item, a)),
            reminder: menu && center.can_remind(id),
            muted: if menu {
                item.grouping_key()
                    .map(|g| center.is_group_silenced(g, cx.background_executor().now()))
            } else {
                None
            },
        }
    }

    // Only ordinary notification management is sent to AppKit. Sender actions stay in Rust.
    fn buttons(self) -> Vec<(i32, String)> {
        let mut buttons = Vec::new();
        if !self.menu {
            return buttons;
        }
        if self.reminder {
            for (minutes, label) in crate::card::REMINDERS {
                buttons.push((REMIND + minutes as i32, format!("{label}后提醒")));
            }
        }
        buttons.push((UNREAD, "收起并保留未读".into()));
        if let Some(muted) = self.muted {
            buttons.push(if muted {
                (UNMUTE, "解除本组静音".into())
            } else {
                (MUTE, "本组静音 1 小时".into())
            });
        }
        buttons
    }
}

pub(crate) fn handle_event(
    center: &mut NotificationCenter,
    id: Uuid,
    event: i32,
    cx: &mut Context<NotificationCenter>,
) {
    if center.island_page.is_some() {
        return;
    }
    if event == WAKE && center.config.toast.backend == ToastBackend::Island {
        if center.redact_for_capture() {
            return;
        }
        if let Some(card) = center.live().last()
            && center
                .history()
                .last()
                .is_some_and(|item| item.id == card.item.id)
        {
            center.show_island(Some(island::Page::detail(card.item.clone())), cx);
        } else {
            center.show_island(
                Some(island::Page::history(
                    crate::history_view::HistoryFilter::All,
                )),
                cx,
            );
        }
        return;
    }
    let Some(front) = center.live().last() else {
        return;
    };
    if !center.uses_appkit() || front.item.id != id {
        return;
    }
    let item = &front.item;
    let waiting = center.has_waiters(id);
    match event {
        ENTER => center.set_stack_hovered(true, cx),
        LEAVE if center.config.toast.backend == ToastBackend::Island => center.hide_island(cx),
        LEAVE => center.set_stack_hovered(false, cx),
        CLOSE if !waiting => center.close_banner(id, false, cx),
        OPEN if center.toast_menu == Some(id) => center.dismiss_management(id, cx),
        OPEN if item.click_url.is_some() && !waiting && !center.redact_for_capture() => {
            center.click_banner(id, cx)
        }
        HISTORY if center.config.toast.backend == ToastBackend::AppKit => {
            cx.defer(|cx| crate::app::open_history_window(cx))
        }
        HISTORY
            if center.config.toast.backend == ToastBackend::Island
                && !center.redact_for_capture() =>
        {
            center.show_island(
                Some(island::Page::history(
                    crate::history_view::HistoryFilter::All,
                )),
                cx,
            )
        }
        OPEN | CLOSE | EXPAND if center.config.toast.backend == ToastBackend::Island => {
            if !center.redact_for_capture() {
                center.show_island(Some(island::Page::detail(item.clone())), cx)
            }
        }
        OPEN | CLOSE | EXPAND => center.set_expanded(true, cx),
        MORE if !waiting && !center.redact_for_capture() => center.toggle_toast_menu(id, cx),
        _ => {
            // Revalidate after crossing the asynchronous boundary, including menu state.
            let controls = Controls::current(center, item, cx);
            if !controls.buttons().iter().any(|(tag, _)| *tag == event) {
                return;
            }
            match event {
                UNREAD => center.close_banner(id, true, cx),
                MUTE | UNMUTE => {
                    let Some(group) = item.grouping_key().map(str::to_owned) else {
                        return;
                    };
                    center.dismiss_management(id, cx);
                    center.handle_command(
                        Command::SilenceGroup {
                            group,
                            minutes: (event == MUTE).then_some(60.),
                        },
                        cx,
                    );
                }
                tag if tag > REMIND => center.remind(id, Some((tag - REMIND) as u32), cx),
                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Meter {
    Fixed(f64),
    Countdown(Instant),
}

pub(crate) struct Panel {
    handle: NonNull<c_void>,
    events: Option<Box<Events>>,
    controls: Cell<Controls>,
    meter: Cell<Option<Meter>>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        // The retained panel and its callback are released before events.
        unsafe { mdn_panel_destroy(self.handle.as_ptr()) }
    }
}

impl Panel {
    fn create(backend: ToastBackend, events: Option<Box<Events>>) -> Self {
        let context = events
            .as_deref()
            .map_or(std::ptr::null(), std::ptr::from_ref);
        let callback = events.as_ref().map(|_| on_event as Callback);
        let raw =
            unsafe { mdn_panel_create(callback, context.cast(), backend == ToastBackend::Island) };
        Self {
            handle: NonNull::new(raw).expect("AppKit NSPanel"),
            events,
            controls: Cell::default(),
            meter: Cell::default(),
        }
    }

    pub fn live(backend: ToastBackend, cx: &mut Context<NotificationCenter>) -> Self {
        let (sender, mut receiver) = unbounded();
        cx.spawn(async move |weak, cx| {
            while let Some((id, event, row, comment)) = receiver.next().await {
                let _ = weak.update(cx, |center, cx| {
                    if center.island_page.is_some() {
                        island::handle(center, id, event, row, comment, cx)
                    } else {
                        handle_event(center, id, event, cx);
                    }
                });
            }
        })
        .detach();
        Self::create(
            backend,
            Some(Box::new(Events {
                id: Cell::new(None),
                rows: RefCell::default(),
                sender,
            })),
        )
    }

    pub fn trial(config: &Config, item: &CardPayload, cx: &App) -> Self {
        let panel = Self::create(config.toast.backend, None);
        let mut data = payload(
            config,
            item,
            &toast_copy(item),
            1,
            Controls {
                actionable: !item.actions.is_empty(),
                ..Default::default()
            },
        );
        data["more"] = false.into();
        data["enter"] = true.into();
        data["reduce"] = cx.reduce_motion().into();
        panel.show(&data);
        panel.progress(item.island.as_ref().and_then(|s| s.progress), None, cx);
        panel
    }

    fn show(&self, data: &Value) {
        let bytes = data.to_string();
        // AppKit reads the buffer synchronously and retains its own strings.
        unsafe { mdn_panel_show(self.handle.as_ptr(), bytes.as_ptr(), bytes.len()) }
    }

    fn progress(&self, value: Option<f64>, deadline: Option<Instant>, cx: &App) {
        // The actor owns expiry. AppKit interpolates once per deadline, including after a pause.
        let deadline = deadline.filter(|_| !cx.reduce_motion());
        let key = value.map(|v| deadline.map_or(Meter::Fixed(v), Meter::Countdown));
        if self.meter.replace(key) == key {
            return;
        }
        let seconds = deadline.map_or(0., |end| {
            end.saturating_duration_since(cx.background_executor().now())
                .as_secs_f64()
        });
        unsafe { mdn_panel_progress(self.handle.as_ptr(), value.unwrap_or(-1.), seconds) }
    }

    pub fn refresh(&self, center: &NotificationCenter, cx: &App, layout: bool) {
        let Some(events) = &self.events else { return };
        if layout && center.config.toast.backend == ToastBackend::Island {
            let toast = &center.config.toast;
            unsafe {
                mdn_panel_watch(
                    self.handle.as_ptr(),
                    center.config.follow_pointer,
                    toast.island_trigger_width,
                    toast.island_trigger_height,
                    toast.island_trigger_delay_ms,
                )
            }
        }
        if let Some(page) = &center.island_page {
            let mut rows = Vec::new();
            let data = page.render(center, cx, &mut rows);
            events.rows.replace(rows);
            events.id.set(Some(page.token));
            self.show(&data);
            self.meter.set(None);
            if page.front().is_some() && !center.redact_for_capture() {
                self.progress(
                    center
                        .live()
                        .last()
                        .and_then(|v| v.item.island.as_ref()?.progress),
                    None,
                    cx,
                );
            }
            return;
        }
        let Some(card) = center.live().last().filter(|_| !center.island_hidden) else {
            let immediate = cx.reduce_motion() || center.redact_for_capture();
            if events.id.take().is_some() || immediate {
                unsafe { mdn_panel_hide(self.handle.as_ptr(), immediate) }
                crate::trace::event("appkit-hide", format_args!("live=0"));
            }
            return;
        };
        let item = &card.item;
        let front_changed = events.id.replace(Some(item.id)) != Some(item.id);
        let controls = Controls::current(center, item, cx);
        let hidden = controls.hidden;
        let changed = self.controls.replace(controls) != controls;
        if layout || front_changed || changed {
            let mut data = payload(
                &center.config,
                item,
                &card.view.read(cx).copy,
                center.live().len(),
                controls,
            );
            // Revealing an older card or returning from the GPUI list isn't a new delivery.
            let (_, enter) = card
                .view
                .read(cx)
                .begin_presentation(cx.background_executor().now());
            data["replace"] = front_changed.into();
            data["reduce"] = cx.reduce_motion().into();
            data["enter"] = enter.into();
            self.show(&data);
            self.meter.set(None);
            crate::trace::event(
                "appkit-render",
                format_args!(
                    "card={} live={} enter={} hidden={}",
                    crate::trace::card_seq(item.id),
                    center.live().len(),
                    enter,
                    hidden
                ),
            );
        }
        if hidden {
            self.progress(None, None, cx);
        } else if let Some(value) = item.island.as_ref().and_then(|s| s.progress) {
            self.progress(Some(value), None, cx);
        } else {
            let value = crate::toast::countdown(card, cx.background_executor().now());
            self.progress(value.map(f64::from), card.deadline, cx);
        }
    }
}

fn payload(
    config: &Config,
    item: &CardPayload,
    copy: &ToastCopy,
    count: usize,
    controls: Controls,
) -> Value {
    let toast = &config.toast;
    let position = config.toast_position();
    let top_gap = if position == ToastPosition::TopRight
        && toast.style == ToastStyle::MacOs
        && (toast.width, toast.margin) == ToastBackend::AppKit.mac_layout()
    {
        10.
    } else {
        toast.margin
    };
    let mut data = json!({
        "width":config.toast.width, "margin":config.toast.margin, "lines":config.toast.body_max_lines,
        "topGap": top_gap,
        "x":position.normalized().0, "bottom":position.is_bottom(),
        "follow":config.follow_pointer, "hidden":controls.hidden,
        "title":"通知（内容已隐藏）", "body":"", "detail":"",
        "expand":"", "buttons":[],
        "close":controls.seconds.is_none()
    });
    if controls.hidden {
        return data;
    }

    let progress = item.island.as_ref().and_then(|s| s.progress);
    data["title"] = copy.title.as_ref().into();
    data["body"] = copy.body.as_ref().into();
    data["more"] = controls.seconds.is_none().into();
    data["buttons"] = json!(controls.buttons());
    data["detail"] = if let Some(seconds) = controls.seconds {
        format!("等待答复 · {seconds} 秒").into()
    } else if controls.ended {
        "等待已结束".into()
    } else {
        copy.context.as_ref().into()
    };
    if let Some(value) = progress {
        data["percent"] = format!("{:.0}%", value * 100.).into();
        data["taskProgress"] = true.into();
    }
    if toast.backend == ToastBackend::Island {
        let source = item
            .source
            .as_deref()
            .or_else(|| item.grouping_key())
            .filter(|name| !name.is_empty() && *name != copy.title.as_ref())
            .unwrap_or("通知");
        data["source"] = source.into();
        if progress.is_none() {
            data["status"] = if let Some(seconds) = controls.seconds {
                format!("{seconds} 秒")
            } else if count > 1 {
                format!("{count} 条")
            } else if let Some(state) = item.task_state {
                state.label().to_owned()
            } else {
                crate::timefmt::format_clock(item.timestamp)
            }
            .into();
        }
        if controls.seconds.is_some() {
            data["detail"] = "等待答复".into();
        } else if !controls.ended {
            let status = data["status"].as_str().unwrap_or("");
            data["detail"] = copy
                .context
                .split(" · ")
                .filter(|s| *s != source && *s != status)
                .collect::<Vec<_>>()
                .join(" · ")
                .into();
        }
    }
    data["prominent"] = false.into();
    data["history"] = (toast.backend != ToastBackend::Island).into();
    // Never hide a decision, an urgent message or a stack behind a compact title.
    if toast.backend == ToastBackend::Island
        && count == 1
        && item.urgency != Urgency::Critical
        && !controls.actionable
        && controls.seconds.is_none()
        && !controls.ended
    {
        data["compactAfter"] = 2.4.into();
    }
    data["openLabel"] = if item.click_url.is_some() && controls.seconds.is_none() {
        "打开原文"
    } else {
        "展开通知"
    }
    .into();
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_only_compacts_single_noncritical_notifications() {
        let mut config = Config::default();
        let mut item = CardPayload::minimal("准备完成 🎉");
        let can_compact = |config: &Config, item: &CardPayload, count, controls| {
            payload(config, item, &toast_copy(item), count, controls)["compactAfter"].is_number()
        };
        config.toast.backend = ToastBackend::AppKit;
        assert!(!can_compact(&config, &item, 1, Controls::default()));
        config.toast.backend = ToastBackend::Island;
        assert!(can_compact(&config, &item, 1, Controls::default()));
        assert!(!can_compact(&config, &item, 2, Controls::default()));
        for controls in [
            Controls {
                hidden: true,
                ..Default::default()
            },
            Controls {
                seconds: Some(13),
                ..Default::default()
            },
            Controls {
                actionable: true,
                ..Default::default()
            },
            Controls {
                ended: true,
                ..Default::default()
            },
        ] {
            assert!(!can_compact(&config, &item, 1, controls));
        }
        item.urgency = Urgency::Critical;
        assert!(!can_compact(&config, &item, 1, Controls::default()));
    }

    #[test]
    fn short_notification_uses_system_spacing_only_for_the_standard_preset() {
        let mut config = Config::default();
        let toast = &mut config.toast;
        (toast.width, toast.margin) = ToastBackend::AppKit.mac_layout();
        let item = CardPayload::minimal("构建完成");
        let data =
            |config: &Config| payload(config, &item, &toast_copy(&item), 1, Controls::default());
        let simple = data(&config);
        assert_eq!(simple["topGap"], 10.);
        assert_eq!(simple["detail"], "");
        assert!(simple.get("symbol").is_none() && simple.get("tint").is_none());
        assert_eq!(simple["prominent"], false);
        assert_eq!(simple["expand"], "");
        let mut grouped = item.clone();
        grouped.source = Some("Terminal".into());
        let grouped_data = payload(
            &config,
            &grouped,
            &toast_copy(&grouped),
            1,
            Controls::default(),
        );
        assert_eq!(grouped_data["detail"], "Terminal");
        config.toast.width = 400.;
        assert_eq!(data(&config)["topGap"], 17.);
    }

    #[test]
    fn native_payload_uses_shared_text_and_redacts_before_the_bridge() {
        let mut item = CardPayload::minimal("secret-title 🎉");
        item.source = Some("secret-source".into());
        item.body_markdown = "**secret-body**".into();
        item.island = Some(crate::model::StatusLine {
            text: Some("secret-status".into()),
            icon: Some("rocket".into()),
            progress: Some(0.8),
        });
        let copy = toast_copy(&item);
        let config = Config::default();
        let visible = payload(&config, &item, &copy, 3, Controls::default());
        assert_eq!(visible["title"], "secret-title 🎉");
        assert!(!visible.to_string().contains("rocket"));
        assert_eq!(visible["body"], "secret-body");
        assert_eq!(visible["prominent"], false);
        assert_eq!(visible["expand"], "");
        assert_eq!(visible["detail"], "secret-source · secret-status");
        assert_eq!(visible["percent"], "80%");
        let waiting = payload(
            &config,
            &item,
            &copy,
            1,
            Controls {
                seconds: Some(17),
                ..Default::default()
            },
        );
        assert_eq!(waiting["detail"], "等待答复 · 17 秒");
        assert_eq!(waiting["prominent"], false);
        assert_eq!(waiting["expand"], "");
        assert_eq!(waiting["close"], false);
        assert_eq!(waiting["more"], false);
        assert!(
            !payload(
                &config,
                &item,
                &copy,
                3,
                Controls {
                    hidden: true,
                    ..Default::default()
                }
            )
            .to_string()
            .contains("secret")
        );
    }
}
