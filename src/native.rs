//! The actor owns mutations. Native clients receive display data, never executable actions.
use crate::{
    center::{Command, NotificationCenter, Request},
    config::{
        Config, FocusMode, SystemNotificationMode, ThemeAppearance, ToastBackend, ToastPosition,
    },
    model::{
        ActionKind, ActionOption, ActionStyle, CardPayload, NotificationAction, StatusLine, Urgency,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::mpsc::Sender,
    time::Instant,
};
use uuid::Uuid;

pub type Work = Box<dyn FnOnce(&mut NotificationCenter, &mut Runtime) + Send>;
pub trait NativeUi: Send {
    fn dispatch(&self, command: UiCommand) -> Result<(), String>;
}
#[derive(Serialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UiCommand {
    Recent {
        items: Vec<Value>,
    },
    Notifications {
        items: Vec<Value>,
        count: usize,
    },
    History {
        items: Vec<Value>,
        undo: bool,
    },
    Tray {
        unread: usize,
        silenced: bool,
        pending: usize,
        running: usize,
    },
    Window {
        name: String,
    },
    Settings {
        data: Value,
    },
    Mirror {
        title: String,
        body: String,
    },
    OpenUrl {
        url: String,
    },
    Sound {
        name: String,
    },
    Focus {
        bundle: String,
    },
    Login {
        enabled: bool,
    },
    Message {
        text: String,
    },
    SaveError {
        text: String,
    },
}
#[derive(Deserialize, Serialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UiEvent {
    Capture {
        active: bool,
    },
    BannerTap {
        id: Uuid,
    },
    #[cfg(unix)]
    InstallCli,
    Recent,
    Pause {
        active: bool,
    },
    History {
        visible: bool,
        #[serde(default)]
        stack: bool,
    },
    Window {
        name: String,
    },
    Tap {
        id: Uuid,
    },
    Close {
        id: Uuid,
        unread: bool,
    },
    Action {
        id: Uuid,
        revision: String,
        index: usize,
        option: Option<usize>,
        comment: Option<String>,
    },
    Retry {
        id: Uuid,
        revision: String,
    },
    Read {
        ids: Vec<Uuid>,
        read: bool,
    },
    Pin {
        ids: Vec<Uuid>,
        pinned: bool,
    },
    Remove {
        ids: Vec<Uuid>,
    },
    Undo,
    ReadAll,
    Silence,
    Test {
        #[serde(default)]
        kind: TestCard,
    },
    Mute {
        group: String,
        enabled: bool,
    },
    Remind {
        id: Uuid,
        minutes: Option<u32>,
    },
    Snooze {
        id: Uuid,
    },
    Configure {
        island: bool,
        #[serde(default)]
        window: bool,
        dwell: f64,
        login: bool,
        follow: bool,
        focus: FocusMode,
        position: ToastPosition,
        theme: ThemeAppearance,
        sound: bool,
        redact: bool,
        mirror: SystemNotificationMode,
        quiet: crate::config::QuietHours,
        width: f32,
        margin: f32,
        lines: usize,
        #[serde(rename = "islandRadius")]
        island_radius: Option<u32>,
        trigger: [u32; 3],
        profile: Option<Box<crate::config::ToastOverrides>>,
    },
    RetrySave,
    Url {
        url: String,
    },
}

pub struct Runtime {
    ui: Box<dyn NativeUi>,
    tx: Sender<Request>,
    dirty: bool,
    live_dirty: bool,
    history_open: bool,
    stack: bool,
    #[cfg(test)]
    pub(crate) clock: Option<Instant>,
    #[cfg(test)]
    pub(crate) jobs: std::cell::Cell<usize>,
}
impl Runtime {
    pub fn new(ui: Box<dyn NativeUi>, tx: Sender<Request>) -> Self {
        Self {
            ui,
            tx,
            dirty: true,
            live_dirty: true,
            history_open: false,
            stack: false,
            #[cfg(test)]
            clock: None,
            #[cfg(test)]
            jobs: Default::default(),
        }
    }
    pub fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = self.clock {
            return now;
        }
        Instant::now()
    }
    pub fn work<F: FnOnce(&mut NotificationCenter, &mut Runtime) + Send + 'static>(
        &self,
        job: impl FnOnce() -> F + Send + 'static,
    ) {
        #[cfg(test)]
        self.jobs.set(self.jobs.get() + 1);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let done = job();
            let _ = tx.send(Request::Work(Box::new(done)));
        });
    }
    pub fn emit(&self, cmd: UiCommand) {
        if let Err(e) = self.ui.dispatch(cmd) {
            eprintln!("[native] {e}")
        }
    }
    pub fn open_url(&self, url: &str) {
        self.emit(UiCommand::OpenUrl { url: url.into() })
    }
    pub fn notify(&mut self) {
        self.dirty = true;
    }
    pub fn present(&mut self) {
        self.live_dirty = true;
    }
    pub fn configure(&mut self, c: &Config) {
        let p = c.toast_position();
        self.emit(UiCommand::Settings { data: json!({
            "toast":c.toast,"x":p.normalized().0,"bottom":p.is_bottom(),
            "follow":c.follow_pointer,"focus":c.focus_mode,"login":c.launch_at_login,
            "dwell":c.dwell_seconds,"history":c.history_window,"theme":c.theme.mode,
            "position":c.position,"sound":c.sound.enabled,"redact":c.privacy.redact_when_captured,
            "mirror":c.system_notification_mode,"quiet":c.quiet_hours
        }) });
        self.present();
    }
    pub fn publish(&mut self, c: &NotificationCenter) {
        if std::mem::take(&mut self.live_dirty) {
            let hidden = c.redact_for_capture();
            let limit = if self.stack || cfg!(windows) {
                usize::MAX
            } else {
                1
            };
            let items = c
                .live()
                .iter()
                .rev()
                .take(limit)
                .map(|card| {
                    if hidden || (cfg!(windows) && card.item.sensitive) {
                        return json!({"id":card.item.id,"title":"通知（内容已隐藏）",
                        "body":"","detail":"","hidden":true,"actions":[],
                        "wait":c.wait_seconds(card.item.id,self)});
                    }
                    let mut row = projection(c, &card.item, self, c.saved_item(card.item.id));
                    #[cfg(windows)]
                    {
                        row["replace"] = json!(card.item.replace_key().is_some());
                    }
                    row["body"] = crate::card::plain_text(&card.item.body_markdown).into();
                    row["time"] = crate::timefmt::format_clock(card.item.timestamp).into();
                    row["wait"] = json!(c.wait_seconds(card.item.id, self));
                    if card.hold_until.is_none()
                        && let Some(budget) = card.policy.budget
                        && !budget.is_zero()
                        && let Some(remaining) = card.remaining
                    {
                        let left = card
                            .deadline
                            .map_or(remaining, |end| end.saturating_duration_since(self.now()));
                        row["fraction"] =
                            json!((left.as_secs_f64() / budget.as_secs_f64()).min(1.));
                        if card.deadline.is_some() {
                            row["seconds"] = json!(left.as_secs_f64());
                        }
                    }
                    row["blocking"] = json!(card.policy.budget.is_none());
                    row
                })
                .collect();
            self.emit(UiCommand::Notifications {
                items,
                count: c.live().len(),
            });
        }
        if std::mem::take(&mut self.dirty) {
            self.emit(UiCommand::Tray {
                unread: c.unread_count(),
                silenced: c.is_silenced(self.now()),
                pending: c
                    .history()
                    .iter()
                    .filter(|i| pending_decision(c, i))
                    .count(),
                running: c
                    .history()
                    .iter()
                    .filter(|i| i.task_state == Some(crate::model::TaskState::Running))
                    .count(),
            });
            if self.history_open {
                let mut items: Vec<_> = c
                    .history()
                    .iter()
                    .rev()
                    .map(|item| history_row(c, item, self))
                    .collect();
                items.sort_by_key(|row| {
                    if row["pinned"] == true {
                        0
                    } else if row["pending"] == true {
                        1
                    } else if row["state"] == "running" {
                        2
                    } else {
                        3
                    }
                });
                self.emit(UiCommand::History {
                    items,
                    undo: c.undo_available(),
                });
            }
        }
    }
    pub fn event(&mut self, c: &mut NotificationCenter, e: UiEvent) {
        if let Err(text) = self.apply(c, e) {
            self.emit(UiCommand::Message { text })
        }
    }
    fn apply(&mut self, c: &mut NotificationCenter, e: UiEvent) -> Result<(), String> {
        use UiEvent::*;
        match e {
            Capture { active } => {
                c.capture_active = active;
                if c.redact_for_capture() {
                    self.emit(UiCommand::Recent { items: vec![] });
                }
                self.present();
            }
            BannerTap { id } => {
                if !c.has_waiters(id) && !c.redact_for_capture() {
                    c.click_banner(id, self)
                }
            }
            Recent => {
                let items = if c.redact_for_capture() {
                    vec![]
                } else {
                    c.history()
                        .iter()
                        .rev()
                        .take(3)
                        .map(|item| {
                            let copy = crate::card::toast_copy(item);
                            let status = display_status(c, item);
                            json!({"id":item.id,"status":status,"title":copy.title,"body":copy.body,
                                "detail":copy.context,"source":item.source.as_deref()
                                    .or_else(||item.grouping_key()).unwrap_or(""),
                                "group":item.grouping_key().unwrap_or(""),
                                "time":crate::timefmt::format_clock(item.timestamp),
                                "timestamp":item.timestamp,"state":item.task_state})
                        })
                        .collect()
                };
                self.emit(UiCommand::Recent { items });
            }
            #[cfg(unix)]
            InstallCli => {
                let home = std::env::var_os("HOME").ok_or("找不到用户目录")?;
                let binary = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .with_file_name("mdn");
                link_cli(&binary, std::path::Path::new(&home)).map_err(|e| e.to_string())?;
                self.emit(UiCommand::Message {
                    text: "已安装到 ~/.local/bin/mdn".into(),
                });
            }
            Pause { active } => c.set_stack_hovered(active, self),
            History { visible, stack } => {
                self.stack = visible && stack;
                self.present();
                self.history_open = visible && !stack;
                self.notify()
            }
            Window { name } => self.emit(UiCommand::Window { name }),
            Tap { id } => c.handle_command(Command::Tap(id), self),
            Close { id, unread } => c.close_banner(id, unread, self),
            Action {
                id,
                revision: rev,
                index,
                option,
                comment,
            } => {
                let item = c.find_item(id).ok_or("通知已失效")?;
                let action = item
                    .actions
                    .get(index)
                    .filter(|a| revision(&item) == rev && c.action_available(&item, a))
                    .ok_or("操作已变更，请重新选择")?;
                let choice = match option {
                    Some(i) => Some(action.options.get(i).ok_or("选项无效")?.clone()),
                    None if action.options.is_empty() => None,
                    _ => return Err("需要选择一项".into()),
                };
                if comment.is_some() && !action.wants_comment {
                    return Err("操作不接受批注".into());
                }
                c.perform_action(id, index, comment, choice, self);
            }
            Retry { id, revision: rev } => {
                if c.find_item(id).is_some_and(|item| revision(&item) == rev) {
                    c.retry_action(id, self)
                }
            }
            Read { ids, read } => c.handle_command(
                if read {
                    Command::MarkRead(ids)
                } else {
                    Command::MarkUnread(ids)
                },
                self,
            ),
            Pin { ids, pinned } => c.handle_command(Command::SetPinned(ids, pinned), self),
            Remove { ids } => c.handle_command(Command::RemoveHistory(ids), self),
            Undo => c.handle_command(Command::UndoRemoveHistory, self),
            ReadAll => c.handle_command(Command::MarkAllRead, self),
            Silence => c.handle_command(Command::ToggleSilence, self),
            Test { kind } => {
                c.handle_command(Command::Deliver(Box::new(test_card(kind)), None), self)
            }
            Mute { group, enabled } => c.handle_command(
                Command::SilenceGroup {
                    group,
                    minutes: enabled.then_some(60.),
                },
                self,
            ),
            Remind { id, minutes } => c.remind(id, minutes, self),
            Snooze { id } => c.snooze(id, self),
            Configure {
                island,
                window,
                dwell,
                login,
                follow,
                focus,
                position,
                theme,
                sound,
                redact,
                mirror,
                quiet,
                width,
                margin,
                lines,
                island_radius,
                trigger,
                profile,
            } => {
                let mut cfg = c.config.clone();
                cfg.position = position;
                cfg.theme.mode = theme;
                cfg.sound.enabled = sound;
                cfg.privacy.redact_when_captured = redact;
                cfg.system_notification_mode = mirror;
                cfg.quiet_hours = quiet;
                if let Some(mut profile) = profile {
                    let mac = &mut cfg.toast.profiles[crate::config::ToastStyle::MacOs.index()];
                    profile.layout = mac.layout.take();
                    *mac = *profile;
                }
                cfg.toast.width = width;
                cfg.toast.margin = margin;
                cfg.toast.body_max_lines = lines;
                if let Some(radius) = island_radius {
                    cfg.toast.island_radius = radius;
                }
                [
                    cfg.toast.island_trigger_width,
                    cfg.toast.island_trigger_height,
                    cfg.toast.island_trigger_delay_ms,
                ] = trigger;
                cfg.toast.select_backend(if window {
                    ToastBackend::Window
                } else if island {
                    ToastBackend::Island
                } else {
                    ToastBackend::AppKit
                });
                cfg.dwell_seconds = dwell;
                cfg.launch_at_login = login;
                cfg.follow_pointer = follow;
                cfg.focus_mode = focus;
                c.set_config(cfg, self);
            }
            RetrySave => c.retry_config_save(self),
            Url { url } => {
                use crate::url_ingress::{UrlIntent, intent};
                match intent(&url) {
                    UrlIntent::Push(item) => {
                        let bridge = c.bridge.clone().ok_or("服务尚未启动")?;
                        std::thread::spawn(move || bridge.deliver(*item));
                    }
                    UrlIntent::Clear(group) => c.handle_command(Command::Clear(group), self),
                    UrlIntent::Ignore => {}
                }
            }
        }
        Ok(())
    }
}

fn revision(item: &CardPayload) -> String {
    let mut hash = DefaultHasher::new();
    serde_json::to_vec(item)
        .expect("serializable notification")
        .hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn history_row(c: &NotificationCenter, item: &CardPayload, cx: &Runtime) -> Value {
    use crate::card::BodyBlock;
    let mut row = projection(c, item, cx, Some(item));
    row["time"] =
        crate::timefmt::format_timestamp(item.timestamp, crate::timefmt::now_epoch()).into();
    // Keep the original Markdown for copying. Preview text can truncate long lines.
    row["blocks"] = crate::card::body_blocks(&item.body_markdown)
        .into_iter()
        .map(|block| match block {
            BodyBlock::Text(lines) => json!({"text":lines.join("\n")}),
            BodyBlock::Code(lines) => json!({"text":lines.join("\n"),"code":true}),
        })
        .collect();
    row
}
fn pending_decision(c: &NotificationCenter, item: &CardPayload) -> bool {
    item.actions
        .iter()
        .any(|a| a.kind.is_decision() && c.action_available(item, a))
}

fn display_status(c: &NotificationCenter, item: &CardPayload) -> String {
    use crate::model::DeliveryState;
    match item.resolution.as_ref().map(|r| &r.delivery) {
        Some(DeliveryState::Failed { .. }) => "未送达".into(),
        Some(DeliveryState::Pending) => "发送中".into(),
        Some(DeliveryState::Done) => "已处理".into(),
        None if pending_decision(c, item) => "待处理".into(),
        None if c.ask_has_ended(item.id) => "等待已结束".into(),
        None if let Some(at) = item.remind_at => {
            format!("{} 提醒", crate::timefmt::format_clock(at))
        }
        None => item.task_state.map_or("", |s| s.label()).into(),
    }
}

fn projection(
    c: &NotificationCenter,
    i: &CardPayload,
    cx: &Runtime,
    saved: Option<&CardPayload>,
) -> Value {
    let (title, mut context) = crate::card::heading(i);
    let status = display_status(c, i);
    if !status.is_empty() && Some(status.as_str()) != i.task_state.map(|s| s.label()) {
        context = if context.is_empty() {
            status.clone()
        } else {
            format!("{status} · {context}")
        };
    }
    let actions: Vec<_> = i
        .actions
        .iter()
        .enumerate()
        .filter(|(_, a)| c.action_available(i, a))
        .map(|(index, a)| {
            json!({
                "index":index,"label":a.label,"style":a.style,"comment":a.wants_comment,
                "confirm":a.kind.is_decision()||a.style==ActionStyle::Danger,
                "options":a.options.iter().map(|o|&o.label).collect::<Vec<_>>()
            })
        })
        .collect();
    json!({
        "id":i.id,"revision":revision(i),"title":title,"detail":context,
        "result":i.resolution.as_ref().map(crate::card::resolution_summary).unwrap_or_default(),
        "markdown":i.body_markdown,"group":i.grouping_key().unwrap_or(""),
        "source":i.source.as_deref().or_else(||i.grouping_key()).unwrap_or(""),
        "timestamp":i.timestamp,"reminder":i.remind_at.is_some(),"read":c.read_ids().contains(&i.id),"pinned":i.pinned,
        "tags":i.tags,"urgency":i.urgency.label(),
        "withheld":i.withheld,"state":i.task_state,"link":i.click_url.is_some(),
        "progress":i.island.as_ref().and_then(|s|s.progress),"critical":i.urgency==Urgency::Critical,
        "actions":actions,"ended":c.ask_has_ended(i.id),
        "retry":saved.and_then(NotificationCenter::retryable_item).is_some(),
        "canRemind":saved.is_some_and(|item|c.can_remind(item)),
        "muted":i.grouping_key().is_some_and(|g|c.is_group_silenced(g,cx.now())),
        "pending":pending_decision(c,i),"status":status,
        "undelivered":i.resolution.as_ref().is_some_and(|r|matches!(r.delivery,crate::model::DeliveryState::Failed{..}))
    })
}

#[cfg(unix)]
fn link_cli(binary: &std::path::Path, home: &std::path::Path) -> std::io::Result<()> {
    let dir = home.join(".local/bin");
    if !binary.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "未找到随应用安装的 mdn",
        ));
    }
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("mdn");
    if std::fs::read_link(&path).is_ok_and(|target| target == binary) {
        return Ok(());
    }
    std::os::unix::fs::symlink(binary, path)
}

#[derive(Default, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TestCard {
    Long,
    #[default]
    Plain,
    Progress,
    Approval,
    Choice,
}

/// 回执按钮：点了写 `acks/<token>.json`，不打开任何链接，也不发任何网络请求。
fn ack_action(
    label: &str,
    token: &str,
    wants_comment: bool,
    style: ActionStyle,
    options: Vec<ActionOption>,
) -> NotificationAction {
    let url = if wants_comment {
        format!("notch-notify://ack?token={token}&input=1")
    } else {
        format!("notch-notify://ack?token={token}")
    };
    NotificationAction {
        label: label.into(),
        kind: ActionKind::Url { url },
        wants_comment,
        options,
        style,
    }
}
fn test_card(kind: TestCard) -> CardPayload {
    match kind {
        TestCard::Long=>CardPayload{body_markdown:"集成测试在连接数据库时超时，已重试三次。请检查测试环境的连接配置和服务日志，修复后重新运行构建。".repeat(3),group:Some("BuildKit".into()),..CardPayload::minimal("构建失败")},
        TestCard::Plain => CardPayload {
            body_markdown: "本机测试包已生成，可以开始试用了 🎉".into(),
            timeout: Some(8.0),
            ..CardPayload::minimal("构建完成")
        },
        TestCard::Progress => CardPayload {
            body_markdown: "正在编译主分支的最新改动。".into(),
            group: Some("demo".into()),
            tags: vec!["demo".into()],
            island: Some(StatusLine {
                text: Some("编译".into()),
                icon: None,
                progress: Some(0.42),
            }),
            timeout: Some(20.0),
            ..CardPayload::minimal("构建进度")
        },
        TestCard::Approval => CardPayload {
            body_markdown: "是否将这次构建发布到测试环境？".into(),
            urgency: Urgency::Critical,
            group: Some("demo".into()),
            tags: vec!["demo".into()],
            actions: vec![
                ack_action(
                    "允许",
                    "demo-approve",
                    false,
                    ActionStyle::Primary,
                    Vec::new(),
                ),
                ack_action("驳回", "demo-reject", true, ActionStyle::Danger, Vec::new()),
            ],
            ..CardPayload::minimal("发布审批")
        },
        TestCard::Choice => CardPayload {
            body_markdown:
                "选择部署环境，可附上批注。确认后，环境和批注会一起写入回执。".into(),
            group: Some("demo".into()),
            tags: vec!["demo".into()],
            timeout: Some(60.0),
            actions: vec![ack_action(
                "部署",
                "demo-deploy",
                true,
                ActionStyle::Primary,
                vec![
                    ActionOption {
                        label: "预发".into(),
                        value: "staging".into(),
                    },
                    ActionOption {
                        label: "生产".into(),
                        value: "prod".into(),
                    },
                ],
            )],
            ..CardPayload::minimal("部署到哪个环境？")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn cli_link_is_idempotent_and_preserves_existing_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let bin = home.join("mdn");
        std::fs::write(&bin, "test").unwrap();
        link_cli(&bin, home).unwrap();
        link_cli(&bin, home).unwrap();
        let other = home.join("other");
        std::fs::write(&other, "other").unwrap();
        assert!(link_cli(&other, home).is_err());
        assert_eq!(
            std::fs::read_link(home.join(".local/bin/mdn")).unwrap(),
            bin
        );
    }

    #[::core::prelude::v1::test]
    fn test_cards_cover_the_shapes_the_panel_can_show() {
        let plain = test_card(TestCard::Plain);
        assert_eq!(plain.urgency, Urgency::Normal);
        assert!(plain.actions.is_empty());

        let progress = test_card(TestCard::Progress);
        assert_eq!(
            progress.island.as_ref().and_then(|i| i.progress),
            Some(0.42)
        );
        assert_eq!(progress.group.as_deref(), Some("demo"));

        let approval = test_card(TestCard::Approval);
        assert_eq!(approval.urgency, Urgency::Critical);
        let styles: Vec<ActionStyle> = approval.actions.iter().map(|a| a.style).collect();
        assert_eq!(styles, [ActionStyle::Primary, ActionStyle::Danger]);
        assert!(
            approval
                .actions
                .iter()
                .all(|a| matches!(&a.kind, ActionKind::Url { url } if url.starts_with("notch-notify://ack"))),
            "测试卡只能写本机回执，不能往外部发请求"
        );
        assert!(!approval.actions[0].wants_comment && approval.actions[1].wants_comment);

        let choice = test_card(TestCard::Choice);
        assert_eq!(choice.actions[0].options.len(), 2);
        assert!(choice.actions[0].wants_comment);
        // 选项只挂在决策上：回执按钮得真的是决策，选项才留得住。
        assert!(choice.actions[0].kind.is_decision());
    }
}
