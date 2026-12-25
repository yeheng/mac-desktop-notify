use super::*;
use crate::native::NativeUi;
use std::sync::Mutex;

#[derive(Default, Clone)]
struct Recorder(Arc<Mutex<Vec<UiCommand>>>);
impl NativeUi for Recorder {
    fn dispatch(&self, cmd: UiCommand) -> Result<(), String> {
        match &cmd {
            UiCommand::Login { enabled } => {
                crate::platform::test_recorder::record_login_item(*enabled)
            }
            UiCommand::Sound { name } => crate::platform::test_recorder::record_sound(name),
            UiCommand::Focus { bundle } => crate::platform::test_recorder::record_focus(bundle),
            _ => {}
        }
        self.0.lock().unwrap().push(cmd);
        Ok(())
    }
}
struct Fixture {
    center: NotificationCenter,
    runtime: Runtime,
    queue: mpsc::Receiver<Request>,
    ui: Recorder,
    _dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (tx, queue) = mpsc::channel();
        let ui = Recorder::default();
        let mut runtime = Runtime::new(Box::new(ui.clone()), tx);
        runtime.clock = Some(Instant::now());
        let center = NotificationCenter::new(
            Config {
                http_enabled: false,
                socket_enabled: false,
                ..Config::default()
            },
            Arc::new(Hub::new()),
            NotificationHistoryStore::new(dir.path().join("history.json")),
            dir.path().join("settings.json"),
        );
        Self {
            center,
            runtime,
            queue,
            ui,
            _dir: dir,
        }
    }
    fn opened_url(&self) -> Option<String> {
        self.ui.0.lock().unwrap().iter().find_map(|e| match e {
            UiCommand::OpenUrl { url } => Some(url.clone()),
            _ => None,
        })
    }
    fn update<T>(&mut self, f: impl FnOnce(&mut NotificationCenter, &mut Runtime) -> T) -> T {
        f(&mut self.center, &mut self.runtime)
    }
    fn advance(&mut self, delta: Duration) {
        let end = self.runtime.now() + delta;
        while self.runtime.now() + TICK <= end {
            self.runtime.clock = Some(self.runtime.now() + TICK);
            if self.center.ticking {
                self.center.tick(&mut self.runtime);
            }
        }
        self.runtime.clock = Some(end);
        self.center.flush(&mut self.runtime, true);
    }
    fn drain(&mut self) {
        while self.runtime.jobs.get() > 0 {
            let request = self.queue.recv_timeout(Duration::from_secs(5)).unwrap();
            self.runtime.jobs.set(self.runtime.jobs.get() - 1);
            self.center.handle(request, &mut self.runtime);
        }
    }
}
fn item(title: &str) -> CardPayload {
    CardPayload::minimal(title)
}
#[test]
fn task_identity_survives_other_projects_and_dismissal() {
    let mut cx = Fixture::new();

    cx.update(|c, cx| {
        let mut first = item("A");
        first.task_state = Some(TaskState::Running);
        first.group = Some("ci".into());
        let mut other = first.clone();
        other.id = Uuid::new_v4();
        other.title = "B".into();
        let id = first.id;
        c.deliver(first, cx);
        c.deliver(other.clone(), cx);
        assert_eq!(c.live.len(), 2);
        assert!(!c.update_live("ci", progress_patch(0.1), cx));
        c.retire(id, DismissReason::Closed, cx);
        assert!(c.update_card(id, progress_patch(0.7), cx));
        assert!(c.log.get(other.id).unwrap().island.is_none());
        assert!(!c.is_live(id));
        let finish = LivePatch {
            task_only: true,
            task_state: Some(TaskState::Failed),
            ..Default::default()
        };
        assert!(c.update_card(id, finish.clone(), cx));
        assert_eq!(c.history().last().unwrap().id, id);
        assert!(c.is_live(id));
        assert!(!c.update_card(id, finish.clone(), cx));
        let mut old = item("旧客户端");
        old.group = Some("ci".into());
        let legacy_id = old.id;
        c.deliver(old, cx);
        assert!(!c.update_card(legacy_id, finish, cx));
        assert_eq!(c.log.get(id).unwrap().task_state, Some(TaskState::Failed));
        assert!(c.log.get(id).unwrap().island.is_none());
        assert_eq!(c.history().len(), 3);
    });
}

#[test]
fn restored_reminder_starts_the_clock_without_new_pushes() {
    let mut f = Fixture::new();
    let mut card = item("follow up");
    let id = card.id;
    card.remind_at = Some(now_secs() - 1.);
    f.center.log.restore(vec![card], HashSet::new());
    f.center.store.save(&f.center.log).unwrap();
    f.center = NotificationCenter::new(
        f.center.config.clone(),
        f.center.hub.clone(),
        f.center.store,
        f.center.settings_path,
    );
    f.advance(TICK);
    assert!(f.center.is_live(id));
}

#[test]
fn reminder_reopens_once_and_can_be_cancelled() {
    let mut cx = Fixture::new();

    cx.update(|c, cx| {
        let m = item("跟进");
        let id = m.id;
        c.deliver(m, cx);
        c.remind(id, Some(5), cx);
        assert!(!c.is_live(id));
        let at = c.next_reminder.unwrap();
        c.fire_reminders(at - 1., cx);
        assert!(!c.is_live(id));
        c.fire_reminders(at, cx);
        assert!(c.is_live(id));
        assert!(c.next_reminder.is_none());
        assert_eq!(c.history().len(), 1);
        c.remind(id, Some(5), cx);
        c.remind(id, None, cx);
        c.fire_reminders(at + 400., cx);
        assert!(!c.is_live(id));
    });
}

#[test]
fn source_focus_and_sensitive_delivery() {
    let mut cx = Fixture::new();

    cx.update(|c, cx| {
        c.config.focus_mode = FocusMode::Coding;
        let mut job = item("CI");
        job.source = Some("构建".into());
        job.native = Some(true);
        assert_eq!(c.deliver(job.clone(), cx), PushOutcome::Withheld);
        job.id = Uuid::new_v4();
        job.task_state = Some(TaskState::Succeeded);
        assert_eq!(c.deliver(job.clone(), cx), PushOutcome::Displayed);
        c.config
            .source_policies
            .insert("构建".into(), SourcePolicy::Failures);
        job.id = Uuid::new_v4();
        assert_eq!(c.deliver(job.clone(), cx), PushOutcome::Withheld);
        job.id = Uuid::new_v4();
        job.sensitive = true;
        job.task_state = Some(TaskState::Failed);
        assert_eq!(c.deliver(job, cx), PushOutcome::Displayed);
        assert_eq!(c.mirrored_count(), 1);
        c.config.focus_mode = FocusMode::Presentation;
        assert!(c.redact_for_capture());
    });
}

#[test]
fn deliver_records_history_and_presents() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        assert_eq!(center.deliver(item("a"), cx), PushOutcome::Displayed);
        assert_eq!(center.live().len(), 1);
        assert_eq!(center.history().len(), 1);
        assert_eq!(center.unread_count(), 1);
        assert_eq!(center.live()[0].remaining, Some(Duration::from_secs(5)));
    });
}

#[test]
fn silenced_push_is_withheld_but_recorded() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let now = cx.now();
        center.set_silence(Some(30.0), cx);
        assert!(center.is_silenced(now));
        assert_eq!(center.deliver(item("quiet"), cx), PushOutcome::Withheld);
        assert!(center.live().is_empty());
        assert_eq!(center.history().len(), 1);
        assert!(center.history()[0].withheld, "静默拦下的卡片要标成未上屏");
        let until = center.silenced_until_epoch(now).unwrap();
        assert!(until > now_secs() + 29.0 * 60.0);
        center.set_silence(None, cx);
        assert!(!center.is_silenced(now));
        assert_eq!(center.live()[0].item.title, "静默期间收到 1 条通知");
    });
}

#[test]
fn native_field_overrides_the_mirror_setting() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        // 档位 Off：缺省不镜像，显式 true 必须镜像。
        center.config.system_notification_mode = SystemNotificationMode::Off;
        let mut explicit = item("explicit");
        explicit.native = Some(true);
        center.deliver(explicit, cx);
        assert_eq!(
            center.mirrored_count(),
            1,
            "native=true 在 Off 档也必须镜像"
        );

        let mut never = item("never");
        never.native = Some(false);
        center.deliver(never, cx);
        assert_eq!(center.mirrored_count(), 1, "native=false 不能镜像");

        center.deliver(item("default"), cx);
        assert_eq!(center.mirrored_count(), 1, "缺省跟随设置：Off 档不镜像");

        // 档位 Always：缺省镜像，显式 false 不镜像。
        center.config.system_notification_mode = SystemNotificationMode::Always;
        center.deliver(item("default-always"), cx);
        assert_eq!(center.mirrored_count(), 2, "缺省跟随设置：Always 档镜像");

        let mut never = item("never-always");
        never.native = Some(false);
        center.deliver(never, cx);
        assert_eq!(center.mirrored_count(), 2, "native=false 压过 Always 档");
    });
}

#[test]
fn group_push_replaces_older_card_and_increments_occurrences() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut first = item("first");
        first.group = Some("ci".into());
        center.deliver(first, cx);
        let mut second = item("second");
        second.group = Some("ci".into());
        center.deliver(second, cx);
        assert_eq!(center.live().len(), 1);
        assert_eq!(center.history().len(), 1);
        assert_eq!(center.history()[0].occurrences, 2);
        assert_eq!(center.history()[0].title, "second");
        assert_eq!(
            crate::card::replacement_label(center.history()[0].occurrences).as_deref(),
            Some("已顶替 1 条")
        );
    });
}

#[test]
fn blank_group_keeps_both_cards() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut first = item("a");
        first.group = Some("   ".into());
        center.deliver(first, cx);
        let mut second = item("b");
        second.group = Some(String::new());
        center.deliver(second, cx);
        assert_eq!(center.history().len(), 2);
        assert!(
            center
                .history()
                .iter()
                .all(|card| { crate::card::replacement_label(card.occurrences).is_none() })
        );
    });
}

#[test]
fn sender_cannot_mark_a_card_withheld() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut spoofed = item("spoof");
        spoofed.withheld = true;
        assert_eq!(center.deliver(spoofed, cx), PushOutcome::Displayed);
        assert!(!center.history()[0].withheld);
        assert_eq!(center.live().len(), 1);
    });
}

#[test]
fn group_silence_withholds_only_that_group() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        center.handle_command(
            Command::SilenceGroup {
                group: "ci".into(),
                minutes: Some(30.0),
            },
            cx,
        );
        let mut build = item("build");
        build.group = Some("ci".into());
        assert_eq!(center.deliver(build, cx), PushOutcome::Withheld);
        assert!(center.history()[0].withheld);
        assert!(center.live().is_empty());

        let mut mail = item("mail");
        mail.group = Some("mail".into());
        assert_eq!(center.deliver(mail, cx), PushOutcome::Displayed);
        assert!(!center.history()[1].withheld);
        assert_eq!(center.live().len(), 1);

        let now = cx.now();
        let leases = center.status(now).group_silence;
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0].group, "ci");

        center.handle_command(
            Command::SilenceGroup {
                group: "ci".into(),
                minutes: Some(0.0),
            },
            cx,
        );
        let mut again = item("build-2");
        again.group = Some("ci".into());
        assert_eq!(center.deliver(again, cx), PushOutcome::Displayed);

        center.handle_command(
            Command::SilenceGroup {
                group: "   ".into(),
                minutes: Some(30.0),
            },
            cx,
        );
        assert!(center.status(cx.now()).group_silence.is_empty());

        center.set_silence(Some(10.0), cx);
        assert_eq!(center.deliver(item("any"), cx), PushOutcome::Withheld);
        assert!(center.history().last().unwrap().withheld);
    });
}

#[test]
fn snooze_demotes_a_blocking_card_and_leaves_history() {
    let mut cx = Fixture::new();

    let id = cx.update(|center, cx| {
        let mut crit = item("crit");
        crit.urgency = Urgency::Critical;
        center.deliver(crit, cx);
        assert_eq!(center.live()[0].remaining, None, "critical 一开始阻塞");
        let id = center.live()[0].item.id;
        center.snooze(id, cx);
        assert_eq!(center.live()[0].remaining, Some(Duration::from_secs(300)));
        assert!(center.live()[0].age_out_at.is_none());
        assert_eq!(center.history().len(), 1);
        assert_eq!(center.history()[0].id, id);
        center.snooze(id, cx);
        assert_eq!(
            center.live()[0].remaining,
            Some(Duration::from_secs(300)),
            "已经在倒计时的卡不再被稍后重置"
        );
        center.snooze(Uuid::new_v4(), cx);
        id
    });
    cx.advance(Duration::from_secs(10));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert_eq!(center.live().len(), 1, "10 秒走不完 5 分钟预算");
        assert_eq!(center.live()[0].item.id, id);
    });
    cx.advance(Duration::from_secs(300));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.live().is_empty(), "稍后预算结束就离屏");
        assert_eq!(center.history().len(), 1, "离屏不删历史");
        assert_eq!(center.history()[0].id, id);
    });
}

#[test]
fn snooze_does_not_fire_the_sender_action() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut crit = item("crit");
        crit.urgency = Urgency::Critical;
        crit.actions = vec![NotificationAction {
            label: "ok".into(),
            kind: ActionKind::Url {
                url: "https://x.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }];
        center.deliver(crit, cx);
        let id = center.live()[0].item.id;
        center.snooze(id, cx);
        assert!(center.live()[0].hold_until.is_some());
        assert_eq!(center.history().len(), 1, "稍后不是一次动作");
        assert_eq!(center.history()[0].title, "crit");
    });
}

#[test]
fn snooze_leaves_a_normal_card_on_its_own_budget() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        center.deliver(item("plain"), cx);
        let id = center.live()[0].item.id;
        let remaining = center.live()[0].remaining;
        center.snooze(id, cx);
        assert_eq!(center.live()[0].remaining, remaining);
        assert_eq!(center.history().len(), 1);
    });
}

#[test]
fn fourth_card_stays_on_screen_and_in_history() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut critical = item("crit");
        critical.urgency = Urgency::Critical;
        center.deliver(critical, cx);
        center.deliver(item("b"), cx);
        center.deliver(item("c"), cx);
        center.deliver(item("d"), cx);
        assert_eq!(center.live().len(), 4, "不再按 3 张挤掉旧卡");
        let titles: Vec<&str> = center
            .live()
            .iter()
            .map(|c| c.item.title.as_str())
            .collect();
        assert_eq!(titles, ["crit", "b", "c", "d"]);
        assert_eq!(center.history().len(), 4);
        assert_eq!(center.unread_count(), 4);
    });
}

/// 回填改内容不改变队列顺序：重推的那一段要按时间顺序回去，
/// 否则旧卡会冒到堆顶。
#[test]
fn rewrite_keeps_the_queue_order() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        for index in 0..4 {
            center.deliver(item(&format!("t{index}")), cx);
        }
        let mut rewritten = center.live()[1].item.clone();
        rewritten.title = "改过".into();
        center.rewrite(rewritten, cx);
        let titles: Vec<&str> = center
            .live()
            .iter()
            .map(|c| c.item.title.as_str())
            .collect();
        assert_eq!(titles, ["t0", "改过", "t2", "t3"], "顺序不变");
    });
}

#[test]
fn dwell_counts_down_and_retires_unread() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let card = CardPayload {
            timeout: Some(1.0),
            ..item("fleeting")
        };
        center.deliver(card, cx);
        assert!(center.tick(cx), "有时钟要跑");
    });
    // 跑过 1 秒预算 + 两个 tick 的采样误差。
    cx.advance(Duration::from_millis(1500));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.live().is_empty());
        assert_eq!(center.history().len(), 1, "退役不删历史");
        assert_eq!(center.unread_count(), 1, "超时退役不标已读");
        assert!(!center.ticking);
    });
}

#[test]
fn hover_pauses_countdown() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        center.deliver(
            CardPayload {
                timeout: Some(1.0),
                ..item("paused")
            },
            cx,
        );
        center.set_stack_hovered(true, cx);
    });
    cx.advance(Duration::from_millis(2000));
    cx.drain();
    cx.update(|center, cx| {
        assert_eq!(center.live().len(), 1, "悬停期间不退役");
        assert_eq!(
            center.live()[0].remaining,
            Some(Duration::from_secs(1)),
            "预算原封不动"
        );
        center.set_stack_hovered(false, cx);
    });
    cx.advance(Duration::from_millis(2000));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.live().is_empty(), "离开后倒计时跑完");
    });
}

#[test]
fn critical_blocks_until_age_out_then_counts_down() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut crit = item("crit");
        crit.urgency = Urgency::Critical;
        center.deliver(crit, cx);
        assert_eq!(center.live()[0].remaining, None, "critical 阻塞");
        // 把老化时刻拉到现在，模拟 5 分钟过去。
        center.live[0].age_out_at = Some(cx.now());
        center.tick(cx);
        let card = &center.live[0];
        assert_eq!(
            card.remaining,
            Some(Duration::from_secs(300)),
            "降级后跑 5 分钟倒计时"
        );
        assert!(card.age_out_at.is_none());
    });
}

#[test]
fn actions_hold_countdown_until_released() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut with_action = item("approve");
        with_action.timeout = Some(1.0);
        with_action.actions = vec![NotificationAction {
            label: "ok".into(),
            kind: ActionKind::Url {
                url: "https://x.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }];
        center.deliver(with_action, cx);
        assert!(center.live[0].hold_until.is_some(), "有动作就挂起");
    });
    cx.advance(Duration::from_secs(3));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert_eq!(center.live().len(), 1, "hold 期间 1 秒预算不退役");
        // 释放 hold（模拟 5 分钟过去）。
        center.live[0].hold_until = Some(cx.now());
        center.tick(cx);
        assert!(center.live[0].hold_until.is_none());
    });
    cx.advance(Duration::from_secs(2));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.live().is_empty());
    });
}

#[test]
fn clear_group_only_takes_that_group() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        for (title, group) in [("a", Some("ci")), ("b", Some("ci")), ("c", None)] {
            let mut i = item(title);
            i.group = group.map(str::to_string);
            center.deliver(i, cx);
        }
        center.handle_command(Command::Clear(Some("ci".into())), cx);
        assert_eq!(center.live().len(), 1);
        assert_eq!(center.history().len(), 1);
        assert_eq!(center.history()[0].title, "c");
        center.handle_command(Command::Clear(None), cx);
        assert!(center.live().is_empty());
        assert!(center.history().is_empty());
    });
}

#[test]
fn manual_close_marks_read_but_expiry_does_not() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let first = item("first");
        let second = item("second");
        center.deliver(first.clone(), cx);
        center.deliver(second.clone(), cx);
        center.retire(first.id, DismissReason::Closed, cx);
        assert!(center.read_ids().contains(&first.id));
        assert!(!center.read_ids().contains(&second.id));
        center.handle_command(Command::Tap(second.id), cx);
        assert!(center.read_ids().contains(&second.id), "tap 标已读");
        assert_eq!(center.live().len(), 1, "历史面板点正文不收横幅");
    });
}

#[test]
fn remove_history_retires_a_live_card() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        center.deliver(item("live"), cx);
        let id = center.history()[0].id;
        center.handle_command(Command::RemoveHistory(vec![id]), cx);
        assert!(center.live().is_empty(), "删历史要把屏上的横幅一起收掉");
        assert!(center.history().is_empty());
        center.handle_command(Command::RemoveHistory(vec![id]), cx);
        center.handle_command(Command::RemoveHistory(vec![]), cx);
    });
}

#[test]
fn mark_read_leaves_the_card_up_and_does_not_open_its_url() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut card = item("link");
        card.click_url = Some("https://example.test/a".into());
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.handle_command(Command::MarkRead(vec![id, Uuid::new_v4()]), cx);
        assert!(center.read_ids().contains(&id));
        assert_eq!(center.live().len(), 1, "标已读不收横幅");
        assert_eq!(center.history().len(), 1);
        center.handle_command(Command::MarkUnread(vec![id]), cx);
        assert!(!center.read_ids().contains(&id));
        assert_eq!(center.unread_count(), 1);
    });
    assert!(cx.opened_url().is_none(), "标已读不打开链接");
}

#[test]
fn native_theme_edits_keep_other_profiles_and_accept_older_clients() {
    let mut cx = Fixture::new();
    cx.update(|center, cx| {
        center.config.toast.profiles[1].radius = Some(9.);
        let mut event = serde_json::json!({
            "type":"configure","island":false,"dwell":5,"login":false,"follow":false,
            "focus":"daily","position":"topRight","theme":"dark","sound":true,
            "redact":true,"mirror":"off","quiet":{"enabled":false,"start":"22:00","end":"08:00"},
            "width":400,"margin":12,"lines":3,"islandRadius":0,"trigger":[240,28,250],
            "profile":{"fontSize":99,"dark":[null,null,null,"#FF0000"]}
        });
        cx.event(center, serde_json::from_value(event.clone()).unwrap());
        event.as_object_mut().unwrap().remove("profile");
        event.as_object_mut().unwrap().remove("islandRadius");
        cx.event(center, serde_json::from_value(event.clone()).unwrap());
        assert_eq!(center.config.toast.island_radius, 0);
        let profiles = &center.config.toast.profiles;
        assert_eq!(profiles[0].font_size, Some(32.));
        assert_eq!(profiles[0].dark[3].as_deref(), Some("#FF0000"));
        event["profile"] = serde_json::json!({});
        cx.event(center, serde_json::from_value(event).unwrap());
        assert_eq!(center.config.toast.profiles[0], Default::default());
        assert_eq!(center.config.toast.profiles[1].radius, Some(9.));
    });
}

#[test]
fn native_configure_switches_to_tray_window_backend() {
    use crate::config::ToastBackend;
    let mut cx = Fixture::new();
    cx.update(|center, cx| {
        let event = serde_json::json!({
            "type":"configure","island":false,"window":true,"dwell":5,"login":false,"follow":false,
            "focus":"daily","position":"bottomLeft","theme":"system","sound":false,
            "redact":false,"mirror":"off","quiet":{"enabled":false,"start":"22:00","end":"08:00"},
            "width":343,"margin":17,"lines":2,"trigger":[240,28,250]
        });
        cx.event(center, serde_json::from_value(event.clone()).unwrap());
        assert_eq!(center.config.toast.backend, ToastBackend::Window);
        assert_eq!(center.config.toast_position(), crate::config::ToastPosition::BottomLeft);
        let mut island = event.clone();
        island["window"] = serde_json::json!(false);
        island["island"] = serde_json::json!(true);
        cx.event(center, serde_json::from_value(island).unwrap());
        assert_eq!(center.config.toast.backend, ToastBackend::Island);
        let mut legacy = event;
        legacy.as_object_mut().unwrap().remove("window");
        cx.event(center, serde_json::from_value(legacy).unwrap());
        assert_eq!(center.config.toast.backend, ToastBackend::AppKit);
    });
}

#[test]
fn set_config_applies_at_once_and_persists_after_debounce() {
    let mut cx = Fixture::new();
    let settings_path = cx.center.settings_path.clone();
    cx.update(|center, cx| {
        let mut config = center.config.clone();
        config.dwell_seconds = 12.0;
        config.theme.mode = crate::config::ThemeAppearance::Dark;
        center.set_config(config, cx);
        assert_eq!(center.config.dwell_seconds, 12.0, "配置当场生效");
        assert_eq!(center.timing.dwell, Duration::from_secs(12), "计时跟着换");
        assert_eq!(
            center.config.theme.mode,
            crate::config::ThemeAppearance::Dark
        );
    });
    // 下一个时钟周期落盘。
    cx.advance(Duration::from_millis(400));
    cx.drain();
    cx.update(|center, _| {
        assert_eq!(center.config_save_state(), &ConfigSaveState::Saved);
    });
    let bytes = std::fs::read(&settings_path).unwrap();
    let saved: Config = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved.dwell_seconds, 12.0);
    assert_eq!(saved.theme.mode, crate::config::ThemeAppearance::Dark);
}

#[test]
fn set_config_pulls_out_of_range_values() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut config = center.config.clone();
        config.toast.width = 20.0;
        config.dwell_seconds = 9999.0;
        center.set_config(config, cx);
        assert_eq!(center.config.toast.width, 160.0, "越界值被收回");
        assert_eq!(center.config.dwell_seconds, 60.0);
    });
}

#[test]
fn hovering_pauses_the_whole_stack_and_resumes_remaining_time() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        center.deliver(item("一"), cx);
        center.deliver(item("二"), cx);
    });
    cx.advance(Duration::from_millis(500));
    cx.drain();
    cx.update(|center, cx| center.set_stack_hovered(true, cx));
    cx.advance(Duration::from_secs(30));
    cx.drain();
    cx.update(|center, _| {
        assert_eq!(center.live().len(), 2, "悬停期间整叠都停表");
    });
    cx.update(|center, cx| center.set_stack_hovered(false, cx));
    cx.advance(Duration::from_secs(3));
    cx.drain();
    cx.update(|center, _| {
        assert_eq!(center.live().len(), 2, "移出后从剩余时间续上");
    });
    cx.advance(Duration::from_secs(3));
    cx.drain();
    cx.update(|center, _| {
        assert_eq!(center.live().len(), 0, "剩余倒计时到点收掉");
    });
}
/// callback 的请求体：挑过的那一项跟着决策回去，没挑过就没有这个键。
#[::core::prelude::v1::test]
fn callback_body_carries_the_chosen_option() {
    let action = NotificationAction {
        label: "部署".into(),
        kind: ActionKind::Callback {
            url: "https://c.example/deploy".into(),
        },
        wants_comment: false,
        options: Vec::new(),
        style: ActionStyle::Default,
    };
    let id = Uuid::new_v4();
    let plain = callback_body(&action, id, None, None, 1_700_000_000.0);
    assert_eq!(plain["label"], "部署");
    assert!(plain.get("option").is_none(), "没挑过就没有 option");
    assert_eq!(plain["decidedAt"], 1_700_000_000.0, "决策时刻由调用方给");

    let option = ActionOption {
        label: "生产".into(),
        value: "prod".into(),
    };
    let chosen = callback_body(
        &action,
        id,
        Some("走灰度".into()),
        Some(&option),
        1_700_000_001.0,
    );
    assert_eq!(chosen["option"]["label"], "生产");
    assert_eq!(chosen["option"]["value"], "prod");
    assert_eq!(chosen["comment"], "走灰度");
    assert_eq!(chosen["notificationID"], id.to_string());
    assert_eq!(chosen["decidedAt"], 1_700_000_001.0);
}
fn callback_action(label: &str, options: Vec<ActionOption>) -> NotificationAction {
    NotificationAction {
        label: label.into(),
        kind: ActionKind::Callback {
            url: "http://127.0.0.1:1".into(),
        },
        wants_comment: false,
        options,
        style: ActionStyle::Default,
    }
}

fn option(label: &str, value: &str) -> ActionOption {
    ActionOption {
        label: label.into(),
        value: value.into(),
    }
}

/// 历史里的标题（旧的在前）。返回持有所有权的字符串：能从 `update` 闭包里带出来。
fn titles(center: &NotificationCenter) -> Vec<String> {
    center
        .history()
        .iter()
        .map(|card| card.title.clone())
        .collect()
}

/// callback 的全程：决策落盘为「发送中」→ 失败记下原因并推带「重试」的
/// 诊断卡 → 重试带着原来的选项、批注和决策时刻原样再发 → 成功后诊断卡收掉。
#[test]
fn failed_callback_is_recorded_and_retried_with_the_same_decision() {
    let mut cx = Fixture::new();

    use std::sync::Mutex;
    let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/decide", server.local_addr().unwrap());
    let log = sent.clone();
    let handle = std::thread::spawn(move || {
        use std::io::{BufRead, Read, Write};
        for status in [502, 200] {
            let (stream, _) = server.accept().unwrap();
            let mut stream = std::io::BufReader::new(stream);
            let mut len = 0;
            for line in stream.by_ref().lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                if let Some(size) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = size.parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            stream.read_exact(&mut body).unwrap();
            log.lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            write!(
                stream.get_mut(),
                "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        }
    });

    let (id, decided_at) = cx.update(|center, cx| {
        let mut card = item("部署审批");
        card.actions = vec![callback_action("部署", vec![option("生产", "prod")])];
        card.actions[0].kind = ActionKind::Callback { url };
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.perform_action(
            id,
            0,
            Some("  紧急修复  ".into()),
            Some(option("生产", "prod")),
            cx,
        );
        let resolution = center.history()[0]
            .resolution
            .clone()
            .expect("决策要落进历史");
        assert_eq!(resolution.delivery, DeliveryState::Pending);
        assert_eq!(resolution.label, "部署");
        assert_eq!(
            resolution.option.as_ref().map(|o| o.value.as_str()),
            Some("prod")
        );
        assert_eq!(
            resolution.comment.as_deref(),
            Some("紧急修复"),
            "批注先归一（trim）再记"
        );
        assert!(!center.is_live(id), "屏上的卡随动作退役");
        assert!(center.read_ids().contains(&id), "动作即已读");
        (id, resolution.decided_at)
    });
    cx.drain();
    cx.update(|center, cx| {
        let resolution = center.history()[0].resolution.clone().unwrap();
        assert_eq!(
            resolution.delivery,
            DeliveryState::Failed {
                reason: "HTTP 502".into()
            }
        );
        let diagnostic = center
            .history()
            .iter()
            .find(|card| card.title == "动作回调失败")
            .expect("回调失败要出声");
        assert_eq!(diagnostic.retry_of, Some(id));
        assert!(diagnostic.body_markdown.contains("HTTP 502"));
        // 失败的决策才重发。
        center.retry_action(id, cx);
    });
    cx.drain();
    cx.update(|center, cx| {
        assert_eq!(
            titles(center),
            ["部署审批"],
            "重试成功后，指向这次失败的诊断卡一并收掉"
        );
        let resolution = center.history()[0].resolution.clone().unwrap();
        assert_eq!(resolution.delivery, DeliveryState::Done);
        assert_eq!(resolution.decided_at, decided_at, "重试沿用原决策时刻");
        // 再点重试是空操作：已经送达的决策不重发。
        center.retry_action(id, cx);
    });
    cx.drain();

    handle.join().unwrap();
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "首发一次，重试一次");
    for body in &sent {
        assert_eq!(body["label"], "部署");
        assert_eq!(body["option"]["value"], "prod");
        assert_eq!(body["comment"], "紧急修复");
        assert_eq!(body["notificationID"], id.to_string());
        assert_eq!(body["decidedAt"], decided_at, "重发的是同一次决策");
    }
}

#[test]
fn retired_action_never_retries_or_shifts_the_next_callback() {
    let mut f = Fixture::new();
    let card: CardPayload = serde_json::from_value(json!({"title":"old","actions":[
        {"label":"run","script":"ci","callback":"https://unused.example"},
        {"label":"approve","callback":"https://approve.example"}
    ]}))
    .unwrap();
    let mut card: CardPayload =
        serde_json::from_value(serde_json::to_value(card).unwrap()).unwrap();
    assert_eq!(card.actions.len(), 2);
    let id = card.id;
    card.resolution = Some(ActionResolution {
        action_index: 0,
        label: "run".into(),
        option: None,
        comment: None,
        decided_at: 1.,
        delivery: DeliveryState::Failed {
            reason: "old".into(),
        },
    });
    f.center.deliver(card, &mut f.runtime);
    assert!(f.center.retryable(id).is_none());
    let r = f
        .center
        .log
        .get_mut(id)
        .unwrap()
        .resolution
        .as_mut()
        .unwrap();
    r.action_index = 1;
    r.label = "approve".into();
    assert!(f.center.retryable(id).is_some());
}
/// 打开链接不是要回报给发送方的决策：不记、不禁用，点几次都行。
#[test]
fn plain_link_actions_are_not_recorded_as_decisions() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut card = item("看看");
        card.actions = vec![NotificationAction {
            label: "打开".into(),
            kind: ActionKind::Url {
                url: "https://x.example".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }];
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.perform_action(id, 0, None, None, cx);
        assert!(
            center.history()[0].resolution.is_none(),
            "打开链接不写进决策记录"
        );
        center.perform_action(id, 0, None, None, cx);
    });
    assert_eq!(cx.opened_url().as_deref(), Some("https://x.example"));
}

/// ack 回执按钮：挑中的选项写进回执文件，历史里记成已送达。
#[test]
fn ack_action_keeps_the_choice_in_the_receipt_and_the_history() {
    let mut cx = Fixture::new();
    let settings_path = cx.center.settings_path.clone();
    let acks = settings_path.parent().unwrap().join("acks");
    cx.update(|center, cx| {
        // 回执目录是客户端契约路径；测试里改到临时目录，不碰用户的真实回执。
        center.ack_store = AckStore::new(acks.clone());
        let mut card = item("审批");
        card.actions = vec![NotificationAction {
            label: "批准".into(),
            kind: ActionKind::Url {
                url: "notch-notify://ack?token=build-42".into(),
            },
            wants_comment: false,
            options: vec![option("是", "yes")],
            style: ActionStyle::Default,
        }];
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.perform_action(id, 0, None, Some(option("是", "yes")), cx);
        assert_eq!(
            center.history()[0]
                .resolution
                .as_ref()
                .map(|r| r.delivery.clone()),
            Some(DeliveryState::Done)
        );
    });
    assert!(cx.opened_url().is_none(), "回执按钮不打开链接");
    let text = std::fs::read_to_string(acks.join("build-42.json")).unwrap();
    assert!(text.contains(r#""option":{"label":"是","value":"yes"}"#));
}

/// 删除可以撤销一步：条目按时间回到原位，已读态一并恢复，横幅不弹回。
#[test]
fn undo_puts_entries_back_in_time_order_with_their_read_state() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut ids = Vec::new();
        for (title, stamp) in [("a", 100.0), ("b", 200.0), ("c", 300.0)] {
            let mut card = item(title);
            card.timestamp = stamp;
            center.deliver(card, cx);
            ids.push(center.history().last().unwrap().id);
        }
        let [a, _b, c] = [ids[0], ids[1], ids[2]];
        assert!(!center.undo_available(), "没删过东西就没得撤销");
        center.handle_command(Command::MarkRead(vec![a]), cx);
        center.handle_command(Command::RemoveHistory(vec![a, c]), cx);
        assert!(center.undo_available());
        assert_eq!(titles(center), ["b"]);
        assert!(!center.is_live(c));

        center.handle_command(Command::UndoRemoveHistory, cx);
        assert_eq!(titles(center), ["a", "b", "c"], "按时间回到原位");
        assert!(center.read_ids().contains(&a), "删前已读的恢复成已读");
        assert!(!center.read_ids().contains(&c), "删前未读的仍是未读");
        assert!(!center.is_live(c), "撤销只恢复历史记录，不把横幅弹回屏上");
        assert!(!center.undo_available(), "撤销只有一步");

        center.handle_command(Command::UndoRemoveHistory, cx);
        assert_eq!(titles(center), ["a", "b", "c"], "没有可撤销的不动历史");
    });
}

/// 新的删除覆盖撤销缓冲；删一个不存在的 id 不清空缓冲。
#[test]
fn a_new_delete_replaces_the_undo_buffer() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let (first, second) = {
            center.deliver(item("first"), cx);
            let first = center.history()[0].id;
            center.deliver(item("second"), cx);
            (first, center.history()[1].id)
        };
        center.handle_command(Command::RemoveHistory(vec![first]), cx);
        // 删不在册的 id：什么都没删，缓冲不动。
        center.handle_command(Command::RemoveHistory(vec![first]), cx);
        center.handle_command(Command::RemoveHistory(vec![]), cx);
        center.handle_command(Command::UndoRemoveHistory, cx);
        assert_eq!(titles(center), ["first", "second"]);

        center.handle_command(Command::RemoveHistory(vec![first]), cx);
        center.handle_command(Command::RemoveHistory(vec![second]), cx);
        assert!(center.history().is_empty());
        center.handle_command(Command::UndoRemoveHistory, cx);
        assert_eq!(titles(center), ["second"], "只撤销最近一次删除");

        // 清空是明确的「都不要了」：清一组、清全部，都让撤销缓冲失效。
        let mut grouped = item("grouped");
        grouped.group = Some("ci".into());
        center.deliver(grouped, cx);
        let grouped = center.history()[1].id;
        center.handle_command(Command::RemoveHistory(vec![grouped]), cx);
        assert!(center.undo_available());
        center.deliver(item("another"), cx);
        center.handle_command(Command::Clear(Some("ci".into())), cx);
        assert!(!center.undo_available(), "清一组后没有可撤销的删除");
        center.handle_command(Command::RemoveHistory(vec![second]), cx);
        assert!(center.undo_available());
        center.handle_command(Command::ClearHistory, cx);
        assert!(!center.undo_available(), "清全部后没有可撤销的删除");
        center.handle_command(Command::UndoRemoveHistory, cx);
        assert!(center.history().is_empty(), "清空之后 ⌘Z 什么都不会放回来");
    });
}

/// 置顶只翻标记：不动位置、已读态和屏上的横幅。
#[test]
fn pinning_flips_the_flag_and_nothing_else() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut card = item("留着");
        card.click_url = Some("https://x.example".into());
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.handle_command(Command::SetPinned(vec![id], true), cx);
        assert!(center.history()[0].pinned);
        assert!(center.is_live(id));
        assert!(!center.read_ids().contains(&id));
        // 重复置顶、给不在册的 id 置顶都不出错。
        center.handle_command(Command::SetPinned(vec![id, Uuid::new_v4()], true), cx);
        center.handle_command(Command::SetPinned(vec![id], false), cx);
        assert!(!center.history()[0].pinned);
    });
    assert!(cx.opened_url().is_none(), "置顶不打开链接");
}
#[test]
fn ack_frame_carries_the_chosen_option() {
    let mut cx = Fixture::new();
    let dir = std::env::temp_dir().join(format!("gpui-nc-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let frames = cx.center.hub.subscribe();
    cx.update(|center, cx| {
        center.ack_store = AckStore::new(dir.join("acks"));
        let mut card = item("审批");
        card.actions = vec![NotificationAction {
            label: "批准".into(),
            kind: ActionKind::Url {
                url: "notch-notify://ack?token=ws-42".into(),
            },
            wants_comment: false,
            options: vec![option("是", "yes")],
            style: ActionStyle::Default,
        }];
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.perform_action(id, 0, Some("可以".into()), Some(option("是", "yes")), cx);
    });

    // 投递时还有一帧未读数变化：只认 ack 那一帧。
    let ack = frames
        .try_iter()
        .find(|frame| frame.contains(r#""type":"ack""#))
        .expect("ack 帧");
    let ack: Value = serde_json::from_str(&ack).unwrap();
    assert_eq!(ack["token"], "ws-42");
    assert_eq!(ack["label"], "批准");
    assert_eq!(ack["option"], json!({"label": "是", "value": "yes"}));
    assert_eq!(ack["persisted"], true);
}
/// 按 id 改那一张卡，屏上和历史一起改。
#[test]
fn a_card_update_by_id_changes_that_card_and_its_history() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        // 不同组：同组的新消息会顶替旧的（那样就没有第二张了）。
        let mut first = item("第一张");
        first.group = Some("ci-a".into());
        center.deliver(first, cx);
        let mut second = item("第二张");
        second.group = Some("ci-b".into());
        center.deliver(second, cx);
        let target = center.live()[0].item.id;
        let other = center.live()[1].item.id;

        assert!(center.update_card(
            target,
            LivePatch {
                island: Some(Some(StatusLine {
                    text: Some("60%".into()),
                    icon: None,
                    progress: Some(0.6),
                })),
                ..LivePatch::default()
            },
            cx,
        ));
        assert_eq!(
            center.live()[0].item.island.as_ref().unwrap().progress,
            Some(0.6)
        );
        assert!(center.live()[1].item.island.is_none(), "另一张不受影响");
        assert_eq!(
            center.history()[0].island.as_ref().unwrap().progress,
            Some(0.6),
            "历史里那一条也改了"
        );
        assert!(center.history()[1].island.is_none());

        // 不存在的 id：改不到，但不是崩。
        assert!(!center.update_card(Uuid::new_v4(), LivePatch::default(), cx));
        let _ = other;
    });
}

/// 入口闸门在**投递线程**上跑（不是 actor）：规则丢掉的东西连历史都不进。
/// 闸门本身的行为在 `ingress.rs` 的单测里；这里只证明桥确实走了闸门。
#[test]
fn the_bridge_drops_a_push_the_gate_rejects() {
    let (bridge, _requests) = Bridge::channel();
    bridge.set_ingress(&crate::ingress::IngressConfig {
        rules: vec![crate::ingress::IngressRule {
            name: "丢 ci".into(),
            matcher: crate::ingress::RuleMatch {
                group: Some("ci".into()),
                ..Default::default()
            },
            action: crate::ingress::RuleAction::Drop,
        }],
    });
    let mut dropped = item("低优先级");
    dropped.group = Some("ci".into());
    // 被丢掉时**不**走 actor 往返：不需要泵，也等不到应答。
    assert_eq!(bridge.deliver(dropped), Some(PushOutcome::Dropped));
}

fn reply_action(label: &str, options: Vec<ActionOption>) -> NotificationAction {
    NotificationAction {
        label: label.into(),
        kind: ActionKind::Reply,
        wants_comment: false,
        options,
        style: ActionStyle::Default,
    }
}

fn frames_of(frames: &mpsc::Receiver<String>) -> Vec<Value> {
    frames
        .try_iter()
        .filter_map(|frame| serde_json::from_str::<Value>(&frame).ok())
        .collect()
}

/// `/v1/ask` 的全程：上屏 → 用户点纯回答 → 等待者拿到决策；线上是
/// delivered + decision 两帧，决策离屏不发 dismissed。
#[test]
fn an_ask_is_answered_by_a_reply_action_and_announced_on_the_wire() {
    let mut cx = Fixture::new();
    let frames = cx.center.hub.subscribe();
    let (tx, rx) = mpsc::channel();
    cx.update(|center, cx| {
        let mut card = item("部署?");
        card.actions = vec![reply_action("批准", vec![option("生产", "prod")])];
        center.handle_command(
            Command::Ask(Box::new(card), Duration::from_secs(30), WaitSink::Reply(tx)),
            cx,
        );
        assert_eq!(center.waiters.len(), 1);
        let id = center.history()[0].id;
        center.perform_action(id, 0, Some("可以".into()), Some(option("生产", "prod")), cx);
        assert!(center.waiters.is_empty(), "答完就摘掉等待者");
    });
    let AskOutcome::Decided(resolution) = rx.try_recv().expect("等待者被叫醒") else {
        panic!("应拿到决策");
    };
    assert_eq!(resolution.label, "批准");
    assert_eq!(resolution.comment.as_deref(), Some("可以"));
    assert_eq!(resolution.option, Some(option("生产", "prod")));
    assert_eq!(resolution.delivery, DeliveryState::Done);

    let all = frames_of(&frames);
    assert_eq!(all.iter().filter(|v| v["type"] == "delivered").count(), 1);
    assert!(
        all.iter().all(|v| v["type"] != "dismissed"),
        "决策离屏不是「被关掉」"
    );
    let decision = all
        .iter()
        .find(|v| v["type"] == "decision")
        .expect("decision 帧");
    assert_eq!(decision["label"], "批准");
    assert_eq!(
        decision["option"],
        json!({"label": "生产", "value": "prod"})
    );
    assert_eq!(decision["comment"], "可以");
    assert_eq!(decision["delivery"], json!({"state": "done"}));
}

/// 静默闸门拦下的提问立刻答复，不占等待名额——没人会看到那张卡。
#[test]
fn an_ask_is_answered_at_once_when_the_gate_is_silenced() {
    let mut cx = Fixture::new();

    let (tx, rx) = mpsc::channel();
    cx.update(|center, cx| {
        center.set_silence(Some(10.0), cx);
        center.handle_command(
            Command::Ask(
                Box::new(item("部署?")),
                Duration::from_secs(30),
                WaitSink::Reply(tx),
            ),
            cx,
        );
        assert!(center.waiters.is_empty());
    });
    assert_eq!(rx.try_recv().unwrap(), AskOutcome::Withheld);
}

/// 卡片被清掉：等它的人拿到离屏原因，线上同步发 dismissed 帧。
#[test]
fn an_ask_is_dismissed_when_the_card_leaves_the_screen() {
    let mut cx = Fixture::new();
    let frames = cx.center.hub.subscribe();
    let (tx, rx) = mpsc::channel();
    cx.update(|center, cx| {
        center.handle_command(
            Command::Ask(
                Box::new(item("部署?")),
                Duration::from_secs(30),
                WaitSink::Reply(tx),
            ),
            cx,
        );
        center.handle_command(Command::Clear(None), cx);
        assert!(center.waiters.is_empty());
    });
    assert_eq!(
        rx.try_recv().unwrap(),
        AskOutcome::Dismissed(DismissReason::Cleared)
    );
    let dismissed = frames_of(&frames)
        .into_iter()
        .find(|v| v["type"] == "dismissed")
        .expect("dismissed 帧");
    assert_eq!(dismissed["reason"], "cleared");
}

/// 等待者到期走 actor 时钟：有时钟在跑，到点给答复并摘掉。
#[test]
fn an_ask_times_out_on_the_actor_clock() {
    let mut cx = Fixture::new();

    let (tx, rx) = mpsc::channel();
    let id = cx.update(|center, cx| {
        let mut card = item("部署?");
        card.urgency = Urgency::Critical;
        card.actions.push(reply_action("批准", vec![]));
        let id = card.id;
        center.handle_command(
            Command::Ask(Box::new(card), Duration::from_secs(1), WaitSink::Reply(tx)),
            cx,
        );
        assert!(center.needs_clock(), "有等待者，时钟不能停");
        id
    });
    cx.advance(Duration::from_secs(2));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.waiters.is_empty());
        assert!(center.is_live(id));
        assert!(center.ask_has_ended(id));
        center.perform_action(id, 0, None, None, cx);
        assert!(center.history()[0].resolution.is_none());
    });
    assert_eq!(rx.try_recv().unwrap(), AskOutcome::TimedOut);
}

/// 提问要的是结局，不是「用户点过了」：callback 还在跑时先不答复，
/// 投递失败回来才给 Failed。
#[test]
fn an_ask_waits_for_the_delivery_outcome_not_just_the_click() {
    let mut cx = Fixture::new();

    let (tx, rx) = mpsc::channel();
    cx.update(|center, cx| {
        let mut card = item("部署?");
        card.actions = vec![callback_action("批准", Vec::new())];
        center.handle_command(
            Command::Ask(Box::new(card), Duration::from_secs(30), WaitSink::Reply(tx)),
            cx,
        );
        let id = center.history()[0].id;
        center.perform_action(id, 0, None, None, cx);
        assert!(rx.try_recv().is_err(), "callback 还在跑：先别答复");
        center.set_delivery(
            id,
            DeliveryState::Failed {
                reason: "HTTP 500".into(),
            },
            cx,
        );
    });
    match rx.try_recv().expect("结局回来才答复") {
        AskOutcome::Failed(resolution) => assert_eq!(
            resolution.delivery,
            DeliveryState::Failed {
                reason: "HTTP 500".into()
            }
        ),
        other => panic!("应拿到失败结局，实际 {other:?}"),
    }
}

/// WS 的 `ask` 不阻塞：结果走 `askResult` 帧。
#[test]
fn a_broadcast_ask_answers_with_an_ask_result_frame() {
    let mut cx = Fixture::new();
    let frames = cx.center.hub.subscribe();
    cx.update(|center, cx| {
        let mut card = item("部署?");
        card.actions = vec![reply_action("批准", Vec::new())];
        center.handle_command(
            Command::Ask(Box::new(card), Duration::from_secs(30), WaitSink::Broadcast),
            cx,
        );
        let id = center.history()[0].id;
        center.perform_action(id, 0, None, None, cx);
    });
    let frame = frames_of(&frames)
        .into_iter()
        .find(|v| v["type"] == "askResult")
        .expect("askResult 帧");
    assert_eq!(frame["status"], "decided");
    assert_eq!(frame["label"], "批准");
    assert_eq!(frame["delivery"], json!({"state": "done"}));
}

/// 静默与按组租约的变化都要上线路：订阅者得跟着改自己的行为。
#[test]
fn silence_changes_reach_the_wire() {
    let mut cx = Fixture::new();
    let frames = cx.center.hub.subscribe();
    cx.update(|center, cx| {
        center.set_silence(Some(10.0), cx);
        center.set_group_silence("ci".into(), Some(5.0), cx);
    });
    let all: Vec<Value> = frames_of(&frames)
        .into_iter()
        .filter(|v| v["type"] == "silenceChanged")
        .collect();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0]["silenced"], true);
    assert!(all[0]["until"].is_number(), "定时静默带到期时刻");
    assert_eq!(all[0]["groupSilence"], json!([]));
    assert_eq!(all[1]["groupSilence"][0]["group"], "ci");

    cx.advance(Duration::from_secs(11 * 60));
    cx.drain();
    cx.update(|center, cx| center.tick(cx));
    // 按组租约（5 分钟）先到期，全局静默（10 分钟）后到期：一路各发一帧，
    // 订阅者要的是最后一帧的稳态。
    let after = frames_of(&frames)
        .into_iter()
        .rfind(|v| v["type"] == "silenceChanged")
        .expect("到期后还要发一帧");
    assert_eq!(after["silenced"], false);
    assert_eq!(after["until"], Value::Null);
    assert_eq!(after["groupSilence"], json!([]));
}

/// 切应用不是决策：点了就切，不记 `resolution`，按钮也不会被禁用。
#[test]
fn a_focus_action_switches_apps_and_records_nothing() {
    let mut cx = Fixture::new();

    let _ = crate::platform::test_recorder::take_focused();
    cx.update(|center, cx| {
        let mut card = item("构建完成");
        card.actions = vec![NotificationAction {
            label: "回到终端".into(),
            kind: ActionKind::FocusApp {
                bundle_id: "com.apple.Terminal".into(),
            },
            wants_comment: false,
            options: Vec::new(),
            style: ActionStyle::Default,
        }];
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.perform_action(id, 0, None, None, cx);
        assert!(center.history()[0].resolution.is_none(), "不是决策");
        assert!(center.live().is_empty(), "卡片随动作退役");
    });
    assert_eq!(
        crate::platform::test_recorder::take_focused(),
        ["com.apple.Terminal"]
    );
}

/// 提示音只在上屏时放：静默拦下的卡没人看见，出声等于谎报。
#[test]
fn a_displayed_card_plays_its_sound_and_a_withheld_one_does_not() {
    let mut cx = Fixture::new();

    let _ = crate::platform::test_recorder::take_sounds();
    cx.update(|center, cx| {
        center.config.sound.enabled = true;
        center
            .config
            .sound
            .groups
            .insert("ci".into(), "Blow".into());

        let mut card = item("构建完成");
        card.urgency = Urgency::Critical;
        center.deliver(card, cx);
        assert_eq!(crate::platform::test_recorder::take_sounds(), ["Sosumi"]);

        let mut grouped = item("部署");
        grouped.group = Some("ci".into());
        center.deliver(grouped, cx);
        assert_eq!(
            crate::platform::test_recorder::take_sounds(),
            ["Blow"],
            "组覆盖压过紧急度"
        );

        center.set_silence(Some(10.0), cx);
        center.deliver(item("被拦下"), cx);
        assert!(
            crate::platform::test_recorder::take_sounds().is_empty(),
            "没上屏就不出声"
        );
    });
}

/// 定时静默：窗口包住此刻就拦下，不包就照常上屏。窗口按本地钟点算。
#[test]
fn quiet_hours_withhold_cards_only_inside_the_window() {
    let mut cx = Fixture::new();
    fn clock(minute: u32) -> String {
        format!("{:02}:{:02}", minute / 60, minute % 60)
    }

    let now = crate::timefmt::local_minute_of_day();
    assert!(now < 1440);
    cx.update(|center, cx| {
        // 窗口包住此刻（前后各留一分钟，跨午夜也对）。
        center.config.quiet_hours = crate::config::QuietHours {
            enabled: true,
            start: clock(now.wrapping_sub(1) % 1440),
            end: clock((now + 2) % 1440),
        };
        assert!(center.quiet_hours_active());
        assert_eq!(center.deliver(item("窗口内"), cx), PushOutcome::Withheld);
        assert!(center.history().last().unwrap().withheld);

        // 窗口在别处：照常上屏。
        center.config.quiet_hours = crate::config::QuietHours {
            enabled: true,
            start: clock((now + 10) % 1440),
            end: clock((now + 20) % 1440),
        };
        assert!(!center.quiet_hours_active());
        assert_eq!(center.deliver(item("窗口外"), cx), PushOutcome::Displayed);
    });
}

/// 录屏时上屏的卡脱敏，历史里仍是原文；隐藏内容时禁止盲批。
#[test]
fn a_captured_screen_gets_a_redacted_card_but_an_intact_history() {
    let mut cx = Fixture::new();

    cx.center.capture_active = true;
    cx.update(|center, cx| {
        let mut card = item("部署到生产？");
        card.body_markdown = "令牌 sk-live-42".into();
        card.island = Some(StatusLine {
            text: Some("60%".into()),
            icon: None,
            progress: Some(0.6),
        });
        card.actions = vec![reply_action("批准", Vec::new())];
        center.deliver(card, cx);

        assert!(center.redact_for_capture());
        cx.publish(center);

        let stored = &center.history()[0];
        assert_eq!(stored.title, "部署到生产？");
        assert_eq!(stored.body_markdown, "令牌 sk-live-42");
        assert!(stored.island.is_some());

        // 关掉这个开关：照常上屏。
        center.config.privacy.redact_when_captured = false;
        center.deliver(item("不脱敏"), cx);
        assert_eq!(center.live().last().unwrap().item.title, "不脱敏");
    });
    let commands = cx.ui.0.lock().unwrap();
    let live = commands
        .iter()
        .find_map(|cmd| match cmd {
            UiCommand::Notifications { items, .. } => items.first(),
            _ => None,
        })
        .unwrap();
    assert!(live["title"].as_str().unwrap().contains("已隐藏"));
    assert_eq!(live["body"], "");
    assert!(live.get("progress").is_none());
    assert_eq!(live["actions"], json!([]));
}

/// 升级转发：critical 挂了太久没人理就标记转发。已经决策过的与
/// 非 critical 的不碰；每张卡只转一次。
#[test]
fn escalations_fire_once_for_untouched_criticals() {
    let mut cx = Fixture::new();

    let crit_id = cx.update(|center, cx| {
        center.config.escalation.after_seconds = 10;
        // webhook 指向一个没人听的本地端口：连接立刻被拒，转发失败只记日志。
        center.config.escalation.enabled = true;
        center.config.escalation.webhook = Some("http://127.0.0.1:1/nope".into());

        let mut crit = item("部署审批");
        crit.urgency = Urgency::Critical;
        crit.actions = vec![reply_action("批准", Vec::new())];
        center.deliver(crit, cx);
        assert!(!center.live()[0].escalated, "还没到点");
        center.live()[0].item.id
    });

    // 时钟在 update 外面拨（测试调度器的规矩）。
    cx.advance(Duration::from_secs(11));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.live()[0].escalated, "到点就该升级");

        // 再拨一轮：不会重复转发（标记已经打上）。
    });
    cx.advance(Duration::from_secs(60));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(center.live().iter().any(|card| card.item.id == crit_id));
    });
}

/// 已经决策过的卡不转发；非 critical 的也不转发。
#[test]
fn escalations_skip_decided_and_non_critical_cards() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        center.config.escalation.after_seconds = 10;
        center.config.escalation.enabled = true;
        center.config.escalation.webhook = Some("http://127.0.0.1:1/nope".into());

        let mut decided = item("已处理");
        decided.urgency = Urgency::Critical;
        decided.actions = vec![reply_action("批准", Vec::new())];
        center.deliver(decided, cx);
        let decided_id = center.live()[0].item.id;
        center.perform_action(decided_id, 0, None, None, cx);

        center.deliver(item("普通"), cx);
    });
    cx.advance(Duration::from_secs(600));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        for card in center.live() {
            assert!(!card.escalated, "{} 不该被升级", card.item.title);
        }
    });
}

/// 没配 webhook（或没开）就什么都不做：连 escalated 标记都不打。
#[test]
fn escalations_stay_off_without_a_webhook() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut crit = item("审批");
        crit.urgency = Urgency::Critical;
        center.deliver(crit, cx);
    });
    // 310 秒：过了升级窗口（10 秒），也过了 critical 老化（300 秒，
    // 转成 5 分钟倒计时），但还没走完倒计时——卡还在屏上。
    cx.advance(Duration::from_secs(310));
    cx.drain();
    cx.update(|center, cx| {
        center.tick(cx);
        assert!(!center.live()[0].escalated, "没开就不转发");
    });
}

/// 开机自启是明确的用户动作：改了才动，没改不碰。
#[test]
fn launch_at_login_is_applied_only_when_it_changes() {
    let mut cx = Fixture::new();

    let _ = crate::platform::test_recorder::take_login_items();
    cx.update(|center, cx| {
        let mut config = center.config.clone();
        config.launch_at_login = true;
        center.set_config(config.clone(), cx);
        assert_eq!(crate::platform::test_recorder::take_login_items(), [true]);

        center.set_config(config.clone(), cx);
        assert!(
            crate::platform::test_recorder::take_login_items().is_empty(),
            "没改就不重复注册"
        );

        config.launch_at_login = false;
        center.set_config(config, cx);
        assert_eq!(crate::platform::test_recorder::take_login_items(), [false]);
    });
}

fn progress_patch(progress: f64) -> LivePatch {
    LivePatch {
        island: Some(Some(StatusLine {
            text: Some(format!("{}%", (progress * 100.0) as u32)),
            icon: None,
            progress: Some(progress),
        })),
        ..LivePatch::default()
    }
}

/// 原地更新：屏上与历史一起改，寿命一点不动——进度条刷十次也不该把
/// 倒计时重置回满。
#[test]
fn a_live_patch_updates_card_and_history_without_touching_its_life() {
    let mut cx = Fixture::new();
    let frames = cx.center.hub.subscribe();
    cx.update(|center, cx| {
        let mut card = item("构建中");
        card.group = Some("ci".into());
        center.deliver(card, cx);
        let id = center.history()[0].id;
        let before = center.live()[0].remaining;

        assert!(center.update_live("ci", progress_patch(0.3), cx));
        assert_eq!(
            center.live()[0].item.island.as_ref().unwrap().progress,
            Some(0.3)
        );
        assert_eq!(
            center.history()[0].island.as_ref().unwrap().progress,
            Some(0.3),
            "历史里同一条一并改"
        );
        assert_eq!(center.live()[0].remaining, before, "寿命不动");
        assert_eq!(center.live()[0].item.id, id, "还是同一条通知");

        assert!(center.update_live("ci", progress_patch(0.9), cx));
        assert_eq!(
            center.live()[0].item.island.as_ref().unwrap().progress,
            Some(0.9)
        );
        assert_eq!(center.history().len(), 1, "更新不是再推一条");
    });
    let updated: Vec<Value> = frames_of(&frames)
        .into_iter()
        .filter(|v| v["type"] == "updated")
        .collect();
    assert_eq!(updated.len(), 2);
    assert_eq!(updated[0]["group"], "ci");
}

/// 这一组已经不在屏上（超时、关掉、被顶替）：更新什么都不做，也不是错误。
#[test]
fn a_live_patch_for_a_group_that_left_the_screen_changes_nothing() {
    let mut cx = Fixture::new();

    cx.update(|center, cx| {
        let mut card = item("构建中");
        card.group = Some("ci".into());
        center.deliver(card, cx);
        let id = center.history()[0].id;
        center.retire(id, DismissReason::TimedOut, cx);

        assert!(!center.update_live("ci", progress_patch(0.5), cx));
        assert!(center.history()[0].island.is_none(), "历史也不改");
        assert!(!center.update_live("别的组", progress_patch(0.5), cx));
    });
}

#[test]
fn native_roundtrip_rejects_stale_actions_and_keeps_callback_targets_private() {
    let mut fixture = Fixture::new();
    let mut note = item("打开项目");
    note.actions.push(NotificationAction {
        label: "打开".into(),
        kind: ActionKind::Url {
            url: "https://example.org/private".into(),
        },
        style: ActionStyle::Default,
        wants_comment: false,
        options: vec![],
    });
    let id = note.id;
    fixture.update(|center, cx| {
        center.deliver(note.clone(), cx);
        cx.publish(center);
    });
    let row = fixture
        .ui
        .0
        .lock()
        .unwrap()
        .iter()
        .find_map(|cmd| match cmd {
            UiCommand::Notifications { items, .. } => items.first().cloned(),
            _ => None,
        })
        .unwrap();
    assert!(!row.to_string().contains("private"));
    let click = || {
        serde_json::from_value(
            json!({"type":"action","id":id,"index":0,"revision":row["revision"]}),
        )
        .unwrap()
    };
    fixture.update(|center, cx| {
        note.title = "已变更".into();
        center.rewrite(note, cx);
        cx.event(center, click());
        assert!(center.is_live(id));
    });
    assert!(fixture.opened_url().is_none());
}

#[test]
fn idle_island_lists_only_the_three_newest_notifications() {
    let mut fixture = Fixture::new();
    fixture.update(|center, cx| {
        for title in ["first", "second", "third", "fourth"] {
            center.deliver(item(title), cx);
        }
        cx.event(center, crate::native::UiEvent::Recent);
    });
    let commands = fixture.ui.0.lock().unwrap();
    let Some(UiCommand::Recent { items }) = commands.last() else {
        panic!("missing recent notifications");
    };
    assert_eq!(
        items
            .iter()
            .map(|row| row["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["fourth", "third", "second"]
    );
}

#[test]
fn capture_hides_content_at_the_native_boundary() {
    let mut fixture = Fixture::new();
    fixture.update(|center, cx| {
        center.deliver(item("confidential"), cx);
        cx.event(center, crate::native::UiEvent::Capture { active: true });
        cx.publish(center);
        cx.event(center, crate::native::UiEvent::Recent);
        assert_eq!(center.history()[0].title, "confidential");
    });
    let commands = fixture.ui.0.lock().unwrap();
    assert!(matches!(&commands[0],UiCommand::Recent{items} if items.is_empty()));
    assert!(commands.iter().any(
        |command| matches!(command,UiCommand::Notifications{items,..} if items[0]["hidden"]==true)
    ));
    assert!(
        !serde_json::to_string(&*commands)
            .unwrap()
            .contains("confidential")
    );
}

#[test]
fn native_approval_and_expiration_are_independent_of_hover() {
    let mut fixture = Fixture::new();
    let mut card = item("批准");
    let id = card.id;
    card.actions = vec![reply_action("允许", vec![option("生产", "prod")])];
    let (tx, rx) = mpsc::channel();
    fixture.update(|center, cx| {
        center.handle_command(
            Command::Ask(Box::new(card), Duration::from_secs(1), WaitSink::Reply(tx)),
            cx,
        );
        cx.event(center, crate::native::UiEvent::Pause { active: true });
        cx.publish(center);
    });
    fixture.advance(Duration::from_secs(2));
    assert_eq!(rx.try_recv().unwrap(), AskOutcome::TimedOut);
    assert!(fixture.center.is_live(id));
    assert!(fixture.center.history()[0].resolution.is_none());
}

#[test]
fn history_prioritizes_pins_decisions_and_running_tasks_without_losing_the_original() {
    let mut f = Fixture::new();
    f.update(|c, cx| {
        let mut pin = item("pinned");
        let id = pin.id;
        pin.body_markdown = "**report**\n```sh\n  exit 1\n```".into();
        c.deliver(pin, cx);
        c.handle_command(Command::SetPinned(vec![id], true), cx);
        let mut ask = item("decision");
        ask.actions.push(NotificationAction {
            kind: ActionKind::Callback {
                url: "https://private.example".into(),
            },
            ..reply_action("approve", vec![])
        });
        c.deliver(ask, cx);
        let mut running = item("running");
        running.task_state = Some(TaskState::Running);
        c.deliver(running, cx);
        c.deliver(item("old"), cx);
        c.deliver(item("new"), cx);
        cx.event(
            c,
            crate::native::UiEvent::History {
                visible: true,
                stack: false,
            },
        );
        cx.publish(c);
    });
    let commands = f.ui.0.lock().unwrap();
    let Some(UiCommand::History { items, .. }) = commands.last() else {
        panic!("missing history")
    };
    assert_eq!(
        items
            .iter()
            .map(|r| r["title"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["pinned", "decision", "running", "new", "old"]
    );
    assert_eq!(
        items[0]["blocks"][1],
        json!({"code":true,"text":"  exit 1"})
    );
    assert!(
        items[0]["markdown"]
            .as_str()
            .unwrap()
            .starts_with("**report**")
    );
    assert_eq!(items[1]["status"], "待处理");
    assert!(!items[1].to_string().contains("private.example"));
    assert_eq!(items[2]["status"], "进行中");
}

#[test]
fn countdown_refreshes_only_live_cards_until_the_request_expires() {
    let mut f = Fixture::new();
    let (tx, _rx) = mpsc::channel();
    let mut card = item("approve");
    card.actions.push(reply_action("ok", vec![]));
    f.update(|c, cx| {
        c.handle_command(
            Command::Ask(Box::new(card), Duration::from_secs(2), WaitSink::Reply(tx)),
            cx,
        );
        cx.event(
            c,
            crate::native::UiEvent::History {
                visible: true,
                stack: false,
            },
        );
        cx.publish(c);
    });
    f.ui.0.lock().unwrap().clear();
    f.advance(Duration::from_secs(1));
    f.update(|c, cx| cx.publish(c));
    {
        let commands = f.ui.0.lock().unwrap();
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd,UiCommand::Notifications{items,..} if items[0]["wait"]==1))
        );
        assert!(
            !commands
                .iter()
                .any(|cmd| matches!(cmd, UiCommand::History { .. }))
        );
    }
    f.advance(Duration::from_secs(1));
    f.update(|c, cx| cx.publish(c));
    assert!(f.ui.0.lock().unwrap().iter().any(|cmd|matches!(cmd,UiCommand::History{items,..} if items[0]["pending"]==false && items[0]["ended"]==true)));
}

#[test]
fn approval_status_matches_across_live_history_and_recent_without_exposing_callback() {
    let mut f = Fixture::new();
    f.update(|c, cx| {
        let mut card = item("approval");
        card.actions.push(NotificationAction {
            kind: ActionKind::Callback {
                url: "https://private.example".into(),
            },
            ..reply_action("approve", vec![])
        });
        c.deliver(card, cx);
        cx.event(
            c,
            crate::native::UiEvent::History {
                visible: true,
                stack: false,
            },
        );
        cx.publish(c);
        cx.event(c, crate::native::UiEvent::Recent);
    });
    let mut seen = [false; 3];
    for command in f.ui.0.lock().unwrap().iter() {
        let (index, items) = match command {
            UiCommand::Notifications { items, .. } => (0, items),
            UiCommand::History { items, .. } => (1, items),
            UiCommand::Recent { items } => (2, items),
            _ => continue,
        };
        seen[index] = true;
        assert_eq!(items[0]["status"], "待处理");
        assert!(!items[0].to_string().contains("private.example"));
        if index == 2 {
            assert!(items[0].get("actions").is_none());
        }
    }
    assert_eq!(seen, [true; 3]);
}

#[test]
fn stack_view_skips_full_history_until_switching_back() {
    let mut f = Fixture::new();
    f.update(|c, cx| {
        c.deliver(item("live"), cx);
        cx.event(
            c,
            crate::native::UiEvent::History {
                visible: true,
                stack: true,
            },
        );
        cx.publish(c);
    });
    {
        let commands = f.ui.0.lock().unwrap();
        assert!(
            commands
                .iter()
                .any(|cmd| matches!(cmd,UiCommand::Notifications{items,..} if items.len()==1))
        );
        assert!(
            !commands
                .iter()
                .any(|cmd| matches!(cmd, UiCommand::History { .. }))
        );
    }
    f.update(|c, cx| {
        cx.event(
            c,
            crate::native::UiEvent::History {
                visible: true,
                stack: false,
            },
        );
        cx.publish(c);
    });
    assert!(
        matches!(f.ui.0.lock().unwrap().last(),Some(UiCommand::History{items,..}) if items.len()==1)
    );
}

#[cfg(windows)]
#[test]
fn sensitive_cards_do_not_send_content_to_windows_notification_history() {
    let mut f = Fixture::new();
    f.update(|c, cx| {
        let mut card = item("private title");
        card.sensitive = true;
        card.body_markdown = "private body".into();
        card.native = Some(true);
        c.deliver(card, cx);
        cx.publish(c);
    });
    let commands = f.ui.0.lock().unwrap();
    assert!(
        commands.iter().any(
            |cmd| matches!(cmd,UiCommand::Notifications{items,..} if items[0]["hidden"]==true)
        )
    );
    assert!(!format!("{commands:?}").contains("private"));
}
