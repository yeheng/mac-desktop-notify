//! NotificationCenter：GPUI 主线程上的单一 actor。
//!
//! 与 Tauri 版 `stack.rs` 的 actor 同构：所有入口——HTTP/WS/socket 的后台
//! 线程、横幅上的按钮、历史面板、寿命时钟——都汇入这里串行处理。actor 内部
//! **没有阻塞 IO**：窗口操作、系统通知、打开链接、回执落盘、webhook 全是它
//! 调用的出口，测试时可以只测状态迁移。
//!
//! 与 Tauri 版的三处刻意差异：
//! 1. 悬停暂停作用于**整叠**卡片（鼠标在横幅窗口内即暂停），不是单张——
//!    gpui-component 的 toast 栈是 Sonner 式折叠栈，悬停时整叠展开，
//!    「指针停在哪张上」在折叠态下没有答案；
//! 2. 卡片本体被点击 = 已读 + 关闭（组件库的 `on_click` 语义），没有
//!    「只标已读不关闭」的中间态；
//! 3. 没有脚本引擎：`script` 字段保证 wire 兼容，按钮点了会推一条诊断通知。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, Theme, WindowExt,
        input::{InputEvent, InputState},
        notification::Notification,
    },
    *,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ack_store::{self, AckStore, NotificationAck};
use crate::card::ToastCardContent;
use crate::config::{Config, SystemNotificationMode};
use crate::dwell::{DwellPolicy, DwellTiming};
use crate::history::NotificationLog;
use crate::history_store::{HistoryLoadOutcome, NotificationHistoryStore};
use crate::hub::Hub;
use crate::model::*;
use crate::url_ingress::parse_ack;

/// 横幅 toast 的 `NotificationId` 类型标签；与 `ElementId::Uuid` 组合成唯一键。
pub struct ToastKind;

/// 寿命时钟步长。倒计时精度对用户不可见（横幅不画进度条），250ms 足够。
const TICK: Duration = Duration::from_millis(250);

/// 横幅窗口几何（像素）。宽度 = 组件库卡片默认宽。高度**贴合卡片栈**：
/// 窗口背景是系统毛玻璃材质（`WindowBackgroundAppearance::Blurred`），多出来
/// 的空白也会被材质盖住，所以窗口必须刚好包住卡片；没卡时缩成 2px 并把
/// 背景切回透明（gpui 没有单窗口 hide）。
pub const TOAST_WIDTH: f32 = 382.0;
pub const TOAST_MARGIN: f32 = 8.0;
pub const TOAST_HIDDEN_H: f32 = 2.0;
/// 底部锚点没法按内容缩放（gpui 不能编程移动窗口，缩高会让栈底上浮），
/// 常驻这个高度。
pub const TOAST_EXPANDED_H: f32 = 640.0;
/// 栈顶留的一条：悬停时显示「全部清除」药丸。
pub const TOAST_PILL_STRIP: f32 = 30.0;
/// 组件库卡片外壳的上下 padding（`py_3p5` = 14px × 2）；内容高度由卡片
/// 自己量上来（`card_measured`），外壳高度 = 内容 + 这个数。
const CARD_CHROME: f32 = 28.0;
/// 还没量到高度的新卡的估算值（只在第一帧用）。
const CARD_ESTIMATE: f32 = 96.0;
/// Sonner 栈的层叠参数，与 `gpui_base::toast::ToastMotion::sonner` 保持一致。
const STACK_PEEK: f32 = 14.0;
const STACK_GAP: f32 = 14.0;

/// 一张活卡：消息 + 寿命簿记（Swift `Presentation`）。
#[derive(Clone, Debug)]
pub struct LiveCard {
    pub item: CardPayload,
    pub policy: DwellPolicy,
    /// 暂停时冻结的剩余预算；None = 阻塞（critical）。
    pub remaining: Option<Duration>,
    /// 运行中的倒计时截止；None = 没在跑（暂停/阻塞）。
    pub deadline: Option<Instant>,
    /// 动作 hold 的释放时刻；None = 无 hold 或已释放。
    pub hold_until: Option<Instant>,
    /// critical 的老化降级时刻。
    pub age_out_at: Option<Instant>,
}

struct CommentDraft {
    card: Uuid,
    action: usize,
    input: Entity<InputState>,
}

/// 进 actor 的命令（UI 与 API 共用一套词汇）。
pub enum Command {
    /// 投递；带 reply 时同步回去向（HTTP/WS 门要 outcome）。
    Deliver(Box<CardPayload>, Option<mpsc::Sender<PushOutcome>>),
    /// `None` = 清全部；`Some(group)` = 只清一组（屏上与历史一起）。
    Clear(Option<String>),
    /// 分钟数；`None` 或 ≤ 0 = 解除静默。
    Silence(Option<f64>),
    /// 点击一条消息（横幅本体 / 历史行）：有 clickUrl 打开，并标已读。
    Tap(Uuid),
    RemoveHistory(Uuid),
    MarkAllRead,
    ClearHistory,
    ToggleSilence,
}

/// 后台线程 → 主线程的请求：命令或同步查询。
pub enum Request {
    Command(Command),
    History(mpsc::Sender<HistorySnapshot>),
    Status(mpsc::Sender<StatusSnapshot>),
}

#[derive(Clone, Debug)]
pub struct HistorySnapshot {
    pub items: Vec<CardPayload>,
    pub read_ids: Vec<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusSnapshot {
    pub unread_count: usize,
    pub history_count: usize,
    pub silenced: bool,
    /// 静默到期的 Unix 秒（定时静默才有）。
    pub silenced_until: Option<f64>,
}

/// 后台线程手里的桥（Send + Sync + Clone）。
///
/// `futures::channel::mpsc::unbounded` 把请求送进主线程的前台任务；
/// 需要应答的请求另带一条 `std::sync::mpsc` 回来。主线程 5 秒不答
/// （比如正在退出）就当没送到。
#[derive(Clone)]
pub struct Bridge {
    tx: UnboundedSender<Request>,
}

const ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(5);

impl Bridge {
    pub fn channel() -> (Self, UnboundedReceiver<Request>) {
        let (tx, rx) = unbounded();
        (Self { tx }, rx)
    }

    pub fn send(&self, cmd: Command) -> bool {
        self.tx.unbounded_send(Request::Command(cmd)).is_ok()
    }

    fn roundtrip<T>(&self, make: impl FnOnce(mpsc::Sender<T>) -> Request) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        self.tx.unbounded_send(make(tx)).ok()?;
        rx.recv_timeout(ROUNDTRIP_TIMEOUT).ok()
    }

    pub fn deliver(&self, item: CardPayload) -> PushOutcome {
        self.roundtrip(|tx| Request::Command(Command::Deliver(Box::new(item), Some(tx))))
            .unwrap_or(PushOutcome::Withheld)
    }

    pub fn history(&self) -> Option<HistorySnapshot> {
        self.roundtrip(Request::History)
    }

    pub fn status(&self) -> Option<StatusSnapshot> {
        self.roundtrip(Request::Status)
    }
}

/// 主线程上的请求泵：一条前台任务把 channel 里的请求串行交给 actor。
/// 放在 `App` 上的任务与应用同寿，退出时随之释放。
pub fn pump(cx: &mut App, center: &Entity<NotificationCenter>, mut rx: UnboundedReceiver<Request>) {
    use futures::StreamExt as _;
    let center = center.downgrade();
    cx.spawn(async move |cx| {
        while let Some(request) = rx.next().await {
            let center = center.clone();
            let alive = cx.update(|cx| {
                let Some(center) = center.upgrade() else {
                    return false;
                };
                center.update(cx, |center, cx| center.handle(request, cx));
                true
            });
            if !alive {
                break;
            }
        }
    })
    .detach();
}

pub struct NotificationCenter {
    pub config: Config,
    log: NotificationLog,
    store: NotificationHistoryStore,
    ack_store: AckStore,
    live: Vec<LiveCard>,
    stack_hovered: bool,
    silenced_until: Option<Instant>,
    timing: DwellTiming,
    /// 横幅窗口（Root 包着 `ToastRoot`，所以这里只拿 Any 句柄）。
    toast_window: Option<AnyWindowHandle>,
    toast_height: Option<f32>,
    /// 当前窗口背景档：空栈透明，有卡毛玻璃。
    toast_background: Option<WindowBackgroundAppearance>,
    /// 栈顶药丸条当前是否在窗口里（悬停时才在）。
    toast_strip: bool,
    /// 每张活卡的内容高度（卡片自己量上来的）。
    measured: HashMap<Uuid, f32>,
    hub: Arc<Hub>,
    last_unread: Option<usize>,
    ticking: bool,
    comment: Option<CommentDraft>,
    save_pending: bool,
    _subscriptions: Vec<Subscription>,
}

impl NotificationCenter {
    pub fn new(
        _cx: &mut Context<Self>,
        config: Config,
        hub: Arc<Hub>,
        store: NotificationHistoryStore,
    ) -> Self {
        let mut log = NotificationLog::default();
        match store.load() {
            HistoryLoadOutcome::Loaded(items, read) => log.restore(items, read),
            // 读不动的档归档而不是覆盖——下一次保存从零开始，字节仍可手工救回。
            HistoryLoadOutcome::Unreadable => {
                if let Some(archived) = store.archive_unreadable() {
                    eprintln!("[history] 快照无法解析，已归档到 {}", archived.display());
                }
            }
            HistoryLoadOutcome::NoHistory => {}
        }
        let unread = log.unread_count();
        let mut center = Self {
            config,
            log,
            store,
            ack_store: AckStore::new(AckStore::default_dir()),
            live: Vec::new(),
            stack_hovered: false,
            silenced_until: None,
            timing: DwellTiming::default(),
            toast_window: None,
            toast_height: None,
            toast_background: None,
            toast_strip: false,
            measured: HashMap::new(),
            hub,
            last_unread: Some(unread),
            ticking: false,
            comment: None,
            save_pending: false,
            _subscriptions: Vec::new(),
        };
        center.broadcast_unread();
        center
    }

    // ── 读接口（历史面板 / 测试） ───────────────────────────────────────

    pub fn history(&self) -> &[CardPayload] {
        self.log.history()
    }

    pub fn read_ids(&self) -> &HashSet<Uuid> {
        self.log.read_ids()
    }

    pub fn unread_count(&self) -> usize {
        self.log.unread_count()
    }

    pub fn live(&self) -> &[LiveCard] {
        &self.live
    }

    pub fn is_live(&self, id: Uuid) -> bool {
        self.live.iter().any(|c| c.item.id == id)
    }

    /// 静默 = 环境播种的永久静默 或 未到期的定时静默。
    pub fn is_silenced(&self, now: Instant) -> bool {
        self.config.silenced || self.silenced_until.is_some_and(|t| t > now)
    }

    pub fn silenced_until_epoch(&self, now: Instant) -> Option<f64> {
        self.silenced_until
            .filter(|t| *t > now)
            .map(|t| now_secs() + t.saturating_duration_since(now).as_secs_f64())
    }

    pub fn stack_hovered(&self) -> bool {
        self.stack_hovered
    }

    /// 卡片内容在 prepaint 时把高度报上来；变了就重新贴合窗口（延后到
    /// 本帧之后，布局中途不动窗口）。
    pub fn card_measured(&mut self, id: Uuid, height: f32, cx: &mut Context<Self>) {
        if !self.is_live(id) || self.measured.get(&id).is_some_and(|h| (h - height).abs() < 0.5) {
            return;
        }
        self.measured.insert(id, height);
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |center, cx| center.fit_toast_window(cx));
        });
    }

    /// 卡片栈的高度（折叠, 展开），按 `ToastStack` 的几何算：折叠时每张比
    /// 前一张低 `peek`，展开时依次排列留 `gap`。
    fn stack_height(&self) -> (f32, f32) {
        let heights: Vec<f32> = self
            .live
            .iter()
            .map(|card| {
                self.measured
                    .get(&card.item.id)
                    .copied()
                    .unwrap_or(CARD_ESTIMATE)
                    + CARD_CHROME
            })
            .collect();
        let count = heights.len();
        let collapsed = heights
            .iter()
            .enumerate()
            .map(|(index, height)| height + STACK_PEEK * (count - 1 - index) as f32)
            .fold(0.0, f32::max);
        let expanded: f32 = heights.iter().sum::<f32>() + STACK_GAP * count.saturating_sub(1) as f32;
        (collapsed, expanded)
    }

    pub fn comment_input_for(&self, card: Uuid) -> Option<Entity<InputState>> {
        self.comment
            .as_ref()
            .filter(|draft| draft.card == card)
            .map(|draft| draft.input.clone())
    }

    fn history_snapshot(&self) -> HistorySnapshot {
        HistorySnapshot {
            items: self.log.history().to_vec(),
            read_ids: self.log.read_ids().iter().copied().collect(),
        }
    }

    fn status(&self, now: Instant) -> StatusSnapshot {
        StatusSnapshot {
            unread_count: self.log.unread_count(),
            history_count: self.log.history().len(),
            silenced: self.is_silenced(now),
            silenced_until: self.silenced_until_epoch(now),
        }
    }

    // ── 入口 ────────────────────────────────────────────────────────────

    pub fn handle(&mut self, request: Request, cx: &mut Context<Self>) {
        match request {
            Request::Command(command) => self.handle_command(command, cx),
            Request::History(reply) => {
                let _ = reply.send(self.history_snapshot());
            }
            Request::Status(reply) => {
                let _ = reply.send(self.status(cx.background_executor().now()));
            }
        }
    }

    pub fn handle_command(&mut self, command: Command, cx: &mut Context<Self>) {
        match command {
            Command::Deliver(item, reply) => {
                let outcome = self.deliver(*item, cx);
                if let Some(reply) = reply {
                    let _ = reply.send(outcome);
                }
            }
            Command::Clear(group) => self.clear(group, cx),
            Command::ClearHistory => self.clear(None, cx),
            Command::Silence(minutes) => self.set_silence(minutes, cx),
            Command::ToggleSilence => {
                if self.is_silenced(cx.background_executor().now()) {
                    self.set_silence(None, cx);
                } else {
                    self.set_silence(Some(60.0), cx);
                }
            }
            Command::Tap(id) => self.tap(id, cx),
            Command::RemoveHistory(id) => {
                if self.log.remove(id).is_some() {
                    self.after_history_change(cx);
                }
            }
            Command::MarkAllRead => {
                self.log.mark_all_read();
                self.after_history_change(cx);
            }
        }
    }

    /// 横幅窗口就位后挂上来（启动时序：先建 actor，再开窗口）。
    pub fn attach_toast_window(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        self.toast_window = Some(window);
        self.toast_height = None;
        // 启动前就已在 live 里的卡（窗口开得晚）补推一次。
        for card in self.live.clone() {
            self.push_toast(&card.item, cx);
        }
        self.fit_toast_window(cx);
    }

    // ── 投递 / 上屏 / 退役 ──────────────────────────────────────────────

    fn deliver(&mut self, item: CardPayload, cx: &mut Context<Self>) -> PushOutcome {
        // 分组顶替：同组旧消息（屏上与历史）先走，×N 累计继承。
        let mut item = item;
        if let Some(key) = item.grouping_key().map(str::to_string) {
            let occurrences = self
                .live
                .iter()
                .map(|c| &c.item)
                .chain(self.log.history().iter())
                .find(|c| c.grouping_key() == Some(key.as_str()))
                .map(|c| c.occurrences.saturating_add(1))
                .unwrap_or(1);
            if let Some(index) = self
                .live
                .iter()
                .position(|c| c.item.grouping_key() == Some(key.as_str()))
            {
                let id = self.live[index].item.id;
                self.retire(id, false, cx);
            }
            self.log.remove_group(&key);
            item.occurrences = occurrences;
        }

        self.log.record(item.clone());

        let withheld = self.is_silenced(cx.background_executor().now());
        // 系统通知中心镜像：卡片不上屏（或 always 档）时补发一条——卡片管呈现，
        // 系统通知管兜底。
        if self.should_mirror_to_system(withheld) {
            self.mirror_to_system(&item, cx);
        }
        if withheld {
            self.after_history_change(cx);
            return PushOutcome::Withheld;
        }

        self.present(item, cx);
        self.after_history_change(cx);
        PushOutcome::Displayed
    }

    fn should_mirror_to_system(&self, withheld: bool) -> bool {
        match self.config.system_notification_mode {
            SystemNotificationMode::Off => false,
            SystemNotificationMode::WhenHidden => withheld,
            SystemNotificationMode::Always => true,
        }
    }

    fn mirror_to_system(&self, item: &CardPayload, cx: &mut App) {
        let title = if item.title.is_empty() {
            "通知".to_owned()
        } else {
            item.title.clone()
        };
        cx.show_system_notification(SystemNotification {
            tag: format!("gpui-nc/{}", item.id).into(),
            title: title.into(),
            body: crate::card::plain_text(&item.body_markdown).into(),
            actions: Vec::new(),
        });
    }

    fn resolve_policy(&self, item: &CardPayload) -> DwellPolicy {
        DwellPolicy::resolve(
            item.urgency,
            !item.actions.is_empty(),
            item.timeout,
            self.config.dwell_seconds,
            self.config.age_out_criticals,
            self.timing,
        )
    }

    /// 上屏：上限挤位、武装寿命规则、推到横幅窗口。
    fn present(&mut self, item: CardPayload, cx: &mut Context<Self>) {
        // 上限：最老的非 critical 先退役（unread）——critical 总有位置。
        while self.live.len() >= self.config.visible_card_limit {
            match self
                .live
                .iter()
                .position(|c| c.item.urgency != Urgency::Critical)
            {
                Some(index) => {
                    let id = self.live[index].item.id;
                    self.retire(id, false, cx);
                }
                None => break,
            }
        }

        let policy = self.resolve_policy(&item);
        let now = cx.background_executor().now();
        let has_actions = !item.actions.is_empty();
        self.live.push(LiveCard {
            item: item.clone(),
            policy,
            remaining: policy.budget,
            deadline: None,
            hold_until: policy
                .hold_release_after
                .filter(|_| has_actions)
                .map(|d| now + d),
            age_out_at: policy.age_out_after.map(|d| now + d),
        });
        self.push_toast(&item, cx);
        self.fit_toast_window(cx);
        self.start_ticker(cx);
    }

    fn push_toast(&self, item: &CardPayload, cx: &mut Context<Self>) {
        let Some(window) = self.toast_window else {
            return;
        };
        let weak = cx.weak_entity();
        let id = item.id;
        let theme = cx.theme();
        let icon_color = if item.urgency == Urgency::Critical {
            theme.danger
        } else {
            theme.primary
        };
        let note = Notification::new()
            .id1::<ToastKind>(ElementId::Uuid(id))
            .autohide(false)
            .icon(Icon::new(IconName::Bell).small().text_color(icon_color))
            // 卡片自己是一层半透明的深色底（macOS 通知卡的材质层）：挡住折叠
            // 栈里后面的卡，又让窗口的毛玻璃从圆角和露头处透出来。不画边框、
            // 阴影——系统已经给窗口画了阴影。
            .bg(theme.tokens.popover.opacity(0.78))
            .border_0()
            .shadow_none()
            .content({
                // 内容闭包每帧重建，所以持有一份消息数据和一个弱引用进 actor。
                let item = item.clone();
                let weak = weak.clone();
                move |_, _, _| {
                    ToastCardContent {
                        item: item.clone(),
                        center: weak.clone(),
                    }
                    .into_any_element()
                }
            })
            .on_click({
                let weak = weak.clone();
                move |_, _, cx| {
                    let _ = weak.update(cx, |center, cx| center.tap(id, cx));
                }
            })
            .on_close(move |_, cx| {
                let _ = weak.update(cx, |center, cx| center.toast_closed(id, cx));
            });
        let _ = window.update(cx, |_, window, cx| window.push_notification(note, cx));
    }

    /// 退役：离开的只是对屏幕的占用，消息留在历史。
    fn retire(&mut self, id: Uuid, read: bool, cx: &mut Context<Self>) {
        let Some(index) = self.live.iter().position(|c| c.item.id == id) else {
            return;
        };
        self.live.remove(index);
        self.measured.remove(&id);
        if self.comment.as_ref().is_some_and(|draft| draft.card == id) {
            self.take_comment();
        }
        if read {
            self.log.mark_read(id);
        }
        self.remove_toast(id, cx);
        self.fit_toast_window(cx);
        self.after_history_change(cx);
    }

    fn remove_toast(&self, id: Uuid, cx: &mut Context<Self>) {
        let Some(window) = self.toast_window else {
            return;
        };
        let _ = window.update(cx, |_, window, cx| {
            window.remove_notification1::<ToastKind>(ElementId::Uuid(id), cx)
        });
    }

    /// 组件库关闭了这张 toast（关闭按钮 / 中键 / 本体点击后的 dismiss）：
    /// 还在 live 里就是用户关的 → 标已读；已被我们退役的 → 什么都不做。
    fn toast_closed(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.is_live(id) {
            self.retire(id, true, cx);
        }
    }

    fn clear(&mut self, group: Option<String>, cx: &mut Context<Self>) {
        match group {
            None => {
                let ids: Vec<Uuid> = self.live.iter().map(|c| c.item.id).collect();
                for id in ids {
                    self.retire(id, false, cx);
                }
                self.log.clear();
            }
            Some(key) => {
                let removed: HashSet<Uuid> = self.log.remove_group(&key).into_iter().collect();
                let ids: Vec<Uuid> = self
                    .live
                    .iter()
                    .filter(|c| removed.contains(&c.item.id))
                    .map(|c| c.item.id)
                    .collect();
                for id in ids {
                    self.retire(id, false, cx);
                }
            }
        }
        self.after_history_change(cx);
    }

    fn set_silence(&mut self, minutes: Option<f64>, cx: &mut Context<Self>) {
        self.silenced_until = minutes
            .filter(|m| *m > 0.0)
            .map(|m| cx.background_executor().now() + Duration::from_secs_f64(m * 60.0));
        self.start_ticker(cx);
        self.broadcast_unread();
        cx.notify();
    }

    pub fn set_stack_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.stack_hovered == hovered {
            return;
        }
        self.stack_hovered = hovered;
        self.fit_toast_window(cx);
        cx.notify();
    }

    // ── 点击 / 动作 ─────────────────────────────────────────────────────

    fn tap(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let click_url = self
            .live
            .iter()
            .find(|c| c.item.id == id)
            .and_then(|c| c.item.click_url.clone());
        if let Some(url) = click_url {
            cx.open_url(&url);
        }
        if self.log.mark_read(id) {
            self.after_history_change(cx);
        }
        // 关闭由组件库的 on_click 完成：dismiss → on_close → retire(read)。
    }

    /// 横幅按钮被点：要批注的先开输入框，否则直接执行。
    pub fn action_clicked(
        &mut self,
        card: Uuid,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wants_comment = self
            .find_item(card)
            .and_then(|item| item.actions.get(action).cloned())
            .is_some_and(|a| a.wants_comment);
        if wants_comment {
            self.begin_comment(card, action, window, cx);
        } else {
            self.perform_action(card, action, None, cx);
        }
    }

    /// 消息可能只在历史里（历史面板的按钮）：照样执行，只标已读、不退役。
    fn find_item(&self, id: Uuid) -> Option<CardPayload> {
        self.live
            .iter()
            .find(|c| c.item.id == id)
            .map(|c| c.item.clone())
            .or_else(|| self.log.history().iter().find(|c| c.id == id).cloned())
    }

    fn perform_action(
        &mut self,
        card: Uuid,
        action: usize,
        comment: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some((item, action)) = self
            .find_item(card)
            .and_then(|item| item.actions.get(action).cloned().map(|a| (item, a)))
        else {
            return;
        };
        let comment = ack_store::normalize_comment(comment);
        match &action.kind {
            ActionKind::Url { url } => match parse_ack(url) {
                Some((token, label, _)) => {
                    self.record_ack(&token, &label, &action, item.id, comment)
                }
                None => cx.open_url(url),
            },
            ActionKind::Callback { url } => {
                self.send_callback(url.clone(), &action, item.id, comment, cx)
            }
            ActionKind::Script { name, .. } => {
                // 没有脚本引擎：按钮的失败必须出声（决策 #4 的精神）。
                let diagnostic = CardPayload {
                    body_markdown: format!(
                        "动作「{}」要求运行脚本 `{name}`，但本版本没有脚本引擎（Tauri 版用 bun 子进程）。",
                        action.label
                    ),
                    ..CardPayload::minimal("脚本未执行")
                };
                self.deliver(diagnostic, cx);
            }
        }
        // 屏上的卡随动作退役（标已读）；历史里的条目只标已读。
        if self.is_live(card) {
            self.retire(card, true, cx);
        } else if self.log.mark_read(card) {
            self.after_history_change(cx);
        }
    }

    /// 回执落盘 + WS 扇出。写盘失败只降 persisted，事件照发——「点了」这个
    /// 事实不因落盘失败而消失。
    fn record_ack(
        &self,
        token: &str,
        url_label: &str,
        action: &NotificationAction,
        notification_id: Uuid,
        comment: Option<String>,
    ) {
        let now = ack_store::now_epoch();
        let label = if url_label.is_empty() {
            action.label.clone()
        } else {
            url_label.to_owned()
        };
        let receipt = NotificationAck {
            token: token.to_owned(),
            label: label.clone(),
            notification_id,
            // 磁盘 = 2001 纪元秒（JSONEncoder 默认；字节兼容 Swift）。
            decided_at: ack_store::epoch_to_reference(now),
            comment,
        };
        let persisted = match self.ack_store.write(&receipt) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("[ack] 回执写盘失败（token={token}）：{e}");
                false
            }
        };
        // 帧 = epoch 秒（Swift ackDidRecord 同款的不对称）。
        self.hub.send(
            &json!({
                "type": "ack",
                "token": token,
                "label": label,
                "notificationID": notification_id.to_string(),
                "decidedAt": now,
                "persisted": persisted,
            })
            .to_string(),
        );
    }

    /// callback 动作：App 自己 POST 决策到发送方端点，fire-and-forget。
    /// 失败必须出声：丢掉的批准比吵人的通知更糟。
    fn send_callback(
        &self,
        url: String,
        action: &NotificationAction,
        notification_id: Uuid,
        comment: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut body = json!({
            "label": action.label,
            "notificationID": notification_id.to_string(),
            "decidedAt": ack_store::now_epoch(),
        });
        if let Some(comment) = comment {
            body["comment"] = Value::String(comment);
        }
        let client = cx.http_client();
        let target = url.clone();
        let label = action.label.clone();
        cx.spawn(async move |this, cx| {
            let request = client.post_json(&url, body.to_string().into());
            let result = cx.background_executor().spawn(request).await;
            let failure = match result {
                Ok(response) if response.status().is_success() => None,
                Ok(response) => Some(format!("HTTP {}", response.status().as_u16())),
                Err(e) => Some(e.to_string()),
            };
            if let Some(reason) = failure {
                eprintln!("[callback] 动作回调失败（{label}）：{reason}");
                let diagnostic = CardPayload {
                    body_markdown: format!("**{label}** 的回调未能送达 `{target}`\n\n{reason}"),
                    ..CardPayload::minimal("动作回调失败")
                };
                let _ = this.update(cx, |center, cx| center.deliver(diagnostic, cx));
            }
        })
        .detach();
    }

    // ── 批注输入 ────────────────────────────────────────────────────────

    fn begin_comment(
        &mut self,
        card: Uuid,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.take_comment();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("写一句批注…"));
        let subscription = cx.subscribe_in(&input, window, {
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_comment(card, window, cx);
                }
            }
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        self.comment = Some(CommentDraft {
            card,
            action,
            input,
        });
        self._subscriptions.push(subscription);
        // 卡片是组件库的实体，不是我们的：它不观察 actor，只能整窗重绘。
        cx.refresh_windows();
    }

    pub fn submit_comment(&mut self, card: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.comment.take() else {
            return;
        };
        let comment = draft.input.read(cx).value().to_string();
        let _ = window;
        self.perform_action(card, draft.action, Some(comment), cx);
        cx.refresh_windows();
    }

    pub fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        self.take_comment();
        cx.refresh_windows();
    }

    fn take_comment(&mut self) {
        // 订阅存在 `_subscriptions` 里，随 actor 一起走；这里只收起草稿。
        self.comment = None;
    }

    // ── 寿命时钟 ────────────────────────────────────────────────────────

    fn needs_clock(&self) -> bool {
        self.silenced_until.is_some()
            || self.live.iter().any(|card| {
                card.remaining.is_some() || card.age_out_at.is_some() || card.hold_until.is_some()
            })
    }

    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticking || !self.needs_clock() {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let running = this
                    .update(cx, |center, cx| center.tick(cx))
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();
    }

    /// 一步时钟：老化 → hold 释放 → 倒计时。返回时钟是否还需要继续。
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        // 时钟来自执行器：测试里是假钟，可以拨快；生产里就是 Instant::now()。
        let now = cx.background_executor().now();
        if self.silenced_until.is_some_and(|t| t <= now) {
            self.silenced_until = None;
            self.broadcast_unread();
            cx.notify();
        }
        let stack_hovered = self.stack_hovered;
        let comment_card = self.comment.as_ref().map(|draft| draft.card);
        let held_by_stack = |card: &LiveCard| stack_hovered || comment_card == Some(card.item.id);
        let mut expired = Vec::new();
        for card in &mut self.live {
            // 1. critical 老化：阻塞卡有了倒计时，动作随之挂住它。
            if card.age_out_at.is_some_and(|at| at <= now) {
                let has_actions = !card.item.actions.is_empty();
                card.policy = card.policy.demoted_to_snooze(has_actions, self.timing);
                card.remaining = card.policy.budget;
                card.deadline = None;
                card.hold_until = card.policy.hold_release_after.map(|d| now + d);
                card.age_out_at = None;
            }
            // 2. 没人理会的动作 hold 到期释放。
            if card.hold_until.is_some_and(|t| t <= now) {
                card.hold_until = None;
            }
            // 3. 倒计时：暂停时把余量存回卡片，恢复时重新起跑。
            let held = held_by_stack(card) || card.hold_until.is_some_and(|t| t > now);
            let Some(remaining) = card.remaining else {
                continue;
            };
            if held {
                if let Some(deadline) = card.deadline.take() {
                    card.remaining = Some(
                        deadline
                            .saturating_duration_since(now)
                            .max(Duration::from_millis(100)),
                    );
                }
            } else {
                if card.deadline.is_none() {
                    card.deadline = Some(now + remaining);
                }
                if card.deadline.is_some_and(|deadline| deadline <= now) {
                    expired.push(card.item.id);
                }
            }
        }
        for id in expired {
            self.retire(id, false, cx);
        }
        self.ticking = self.needs_clock();
        self.ticking
    }

    // ── 横幅窗口几何 ────────────────────────────────────────────────────

    /// 没卡 = 隐藏线；有卡 = 折叠高，鼠标在窗口内 = 展开高。底部锚点例外：
    /// gpui 不能编程移动窗口，缩高会让栈底上浮，所以底部锚点常驻展开高。
    fn fit_toast_window(&mut self, cx: &mut Context<Self>) {
        let Some(window) = self.toast_window else {
            return;
        };
        let (height, background) = if self.live.is_empty() {
            (TOAST_HIDDEN_H, WindowBackgroundAppearance::Transparent)
        } else if self.config.position.is_bottom() {
            (TOAST_EXPANDED_H, WindowBackgroundAppearance::Blurred)
        } else {
            // 药丸条只在指针停着时存在：栈整体下移一条，给「全部清除」让位。
            let (collapsed, expanded) = self.stack_height();
            let (stack, strip) = if self.stack_hovered {
                (expanded, true)
            } else {
                (collapsed, false)
            };
            let strip_height = if strip { TOAST_PILL_STRIP } else { 0.0 };
            if self.toast_strip != strip {
                self.toast_strip = strip;
                set_stack_top_margin(strip_height, cx);
            }
            (
                strip_height + stack.ceil() + 1.0,
                WindowBackgroundAppearance::Blurred,
            )
        };
        let height_changed = self.toast_height != Some(height);
        let background_changed = self.toast_background != Some(background);
        if !height_changed && !background_changed {
            return;
        }
        self.toast_height = Some(height);
        self.toast_background = Some(background);
        let _ = window.update(cx, |_, window, _| {
            if height_changed {
                window.resize(size(px(TOAST_WIDTH), px(height)));
            }
            if background_changed {
                window.set_background_appearance(background);
            }
        });
    }

    // ── 出口 ────────────────────────────────────────────────────────────

    /// 一次历史迁移：WS 未读帧（只在变化时）、防抖落盘、通知观察者。
    fn after_history_change(&mut self, cx: &mut Context<Self>) {
        self.broadcast_unread();
        self.schedule_save(cx);
        cx.notify();
    }

    fn broadcast_unread(&mut self) {
        let count = self.log.unread_count();
        if self.last_unread != Some(count) {
            self.last_unread = Some(count);
            self.hub
                .send(&json!({ "type": "unreadCount", "count": count }).to_string());
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.save_pending {
            return;
        }
        self.save_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |center, cx| center.persist_now(cx));
        })
        .detach();
    }

    fn persist_now(&mut self, cx: &mut Context<Self>) {
        self.save_pending = false;
        let log = self.log.clone();
        let store = self.store.clone();
        cx.background_spawn(async move {
            if let Err(e) = store.save(&log) {
                eprintln!("[history] 保存失败：{e}");
            }
        })
        .detach();
    }
}

impl EventEmitter<()> for NotificationCenter {}

/// 栈顶留白：药丸条在的时候是 `TOAST_PILL_STRIP`，否则 0（窗口贴合栈）。
fn set_stack_top_margin(top: f32, cx: &mut App) {
    Theme::update(cx, |theme| theme.notification.margins.top = px(top));
}

/// 把配置里的锚点与同显上限写进主题——组件库的 `NotificationList` 从主题
/// 读默认 placement / 边距 / max_items。
pub fn apply_theme_settings(config: &Config, cx: &mut App) {
    use gpui_kit::component::Edges;
    let placement = match config.position {
        crate::config::ToastPosition::TopRight => Anchor::TopRight,
        crate::config::ToastPosition::TopCenter => Anchor::TopCenter,
        crate::config::ToastPosition::TopLeft => Anchor::TopLeft,
        crate::config::ToastPosition::BottomRight => Anchor::BottomRight,
        crate::config::ToastPosition::BottomLeft => Anchor::BottomLeft,
        crate::config::ToastPosition::BottomCenter => Anchor::BottomCenter,
    };
    // 窗口自己负责与屏幕边缘的距离；默认的 titlebar 高度偏移对透明横幅是错的。
    Theme::update(cx, |theme| {
        theme.notification.placement = placement;
        theme.notification.margins = Edges::all(px(0.));
        theme.notification.width = px(TOAST_WIDTH);
        theme.notification.max_items = config.visible_card_limit.max(1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, component::Theme};
    // 父模块 glob 了 gpui_kit，`#[test]` 会被 gpui 的 test 宏遮蔽（它会再吐出一个
    // 不带路径的 `#[test]`，无限递归）；显式把 prelude 的那个请回来。
    #[allow(unused_imports)]
    use ::core::prelude::v1::test;

    /// 每个测试一份临时历史文件——绝不碰 `~/Library/Application Support/GpuiNc/`。
    fn center(cx: &mut TestAppContext) -> Entity<NotificationCenter> {
        let dir = std::env::temp_dir().join(format!("gpui-nc-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::default());
            let config = Config {
                http_enabled: false,
                socket_enabled: false,
                ..Config::default()
            };
            let store = NotificationHistoryStore::new(dir.join("history.json"));
            cx.new(|cx| NotificationCenter::new(cx, config, Arc::new(Hub::new()), store))
        })
    }

    fn item(title: &str) -> CardPayload {
        CardPayload::minimal(title)
    }

    #[gpui_kit::test]
    fn deliver_records_history_and_presents(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            assert_eq!(center.deliver(item("a"), cx), PushOutcome::Displayed);
            assert_eq!(center.live().len(), 1);
            assert_eq!(center.history().len(), 1);
            assert_eq!(center.unread_count(), 1);
            assert_eq!(center.live()[0].remaining, Some(Duration::from_secs(5)));
        });
    }

    #[gpui_kit::test]
    fn silenced_push_is_withheld_but_recorded(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let now = cx.background_executor().now();
            center.set_silence(Some(30.0), cx);
            assert!(center.is_silenced(now));
            assert_eq!(center.deliver(item("quiet"), cx), PushOutcome::Withheld);
            assert!(center.live().is_empty());
            assert_eq!(center.history().len(), 1);
            let until = center.silenced_until_epoch(now).unwrap();
            assert!(until > now_secs() + 29.0 * 60.0);
            center.set_silence(None, cx);
            assert!(!center.is_silenced(now));
        });
    }

    #[gpui_kit::test]
    fn group_push_replaces_older_card_and_increments_occurrences(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
        });
    }

    #[gpui_kit::test]
    fn visible_limit_retires_oldest_non_critical_unread(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut critical = item("crit");
            critical.urgency = Urgency::Critical;
            center.deliver(critical, cx);
            center.deliver(item("b"), cx);
            center.deliver(item("c"), cx);
            assert_eq!(center.live().len(), 3);
            center.deliver(item("d"), cx);
            assert_eq!(center.live().len(), 3);
            let titles: Vec<&str> = center
                .live()
                .iter()
                .map(|c| c.item.title.as_str())
                .collect();
            assert_eq!(titles, ["crit", "c", "d"]);
            // 被挤走的 b 留在历史里且未读。
            assert_eq!(center.history().len(), 4);
            assert_eq!(center.unread_count(), 4);
        });
    }

    #[gpui_kit::test]
    fn dwell_counts_down_and_retires_unread(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let card = CardPayload {
                timeout: Some(1.0),
                ..item("fleeting")
            };
            center.deliver(card, cx);
            assert!(center.tick(cx), "有时钟要跑");
        });
        // 跑过 1 秒预算 + 两个 tick 的采样误差。
        cx.background_executor
            .advance_clock(Duration::from_millis(1500));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(center.live().is_empty());
            assert_eq!(center.history().len(), 1, "退役不删历史");
            assert_eq!(center.unread_count(), 1, "超时退役不标已读");
            assert!(!center.ticking);
        });
    }

    #[gpui_kit::test]
    fn hover_pauses_countdown(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            center.deliver(
                CardPayload {
                    timeout: Some(1.0),
                    ..item("paused")
                },
                cx,
            );
            center.set_stack_hovered(true, cx);
        });
        cx.background_executor
            .advance_clock(Duration::from_millis(2000));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            assert_eq!(center.live().len(), 1, "悬停期间不退役");
            assert_eq!(
                center.live()[0].remaining,
                Some(Duration::from_secs(1)),
                "预算原封不动"
            );
            center.set_stack_hovered(false, cx);
        });
        cx.background_executor
            .advance_clock(Duration::from_millis(2000));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(center.live().is_empty(), "离开后倒计时跑完");
        });
    }

    #[gpui_kit::test]
    fn critical_blocks_until_age_out_then_counts_down(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut crit = item("crit");
            crit.urgency = Urgency::Critical;
            center.deliver(crit, cx);
            assert_eq!(center.live()[0].remaining, None, "critical 阻塞");
            // 把老化时刻拉到现在，模拟 5 分钟过去。
            center.live[0].age_out_at = Some(cx.background_executor().now());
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

    #[gpui_kit::test]
    fn actions_hold_countdown_until_released(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut with_action = item("approve");
            with_action.timeout = Some(1.0);
            with_action.actions = vec![NotificationAction {
                label: "ok".into(),
                kind: ActionKind::Url {
                    url: "https://x.example".into(),
                },
                wants_comment: false,
            }];
            center.deliver(with_action, cx);
            assert!(center.live[0].hold_until.is_some(), "有动作就挂起");
        });
        cx.background_executor.advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert_eq!(center.live().len(), 1, "hold 期间 1 秒预算不退役");
            // 释放 hold（模拟 5 分钟过去）。
            center.live[0].hold_until = Some(cx.background_executor().now());
            center.tick(cx);
            assert!(center.live[0].hold_until.is_none());
        });
        cx.background_executor.advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(center.live().is_empty());
        });
    }

    #[gpui_kit::test]
    fn clear_group_only_takes_that_group(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

    #[gpui_kit::test]
    fn manual_close_marks_read_but_expiry_does_not(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let first = item("first");
            let second = item("second");
            center.deliver(first.clone(), cx);
            center.deliver(second.clone(), cx);
            center.retire(first.id, true, cx);
            assert!(center.read_ids().contains(&first.id));
            assert!(!center.read_ids().contains(&second.id));
            center.handle_command(Command::Tap(second.id), cx);
            assert!(center.read_ids().contains(&second.id), "tap 标已读");
            assert_eq!(center.live().len(), 1, "tap 不退役（关闭由组件库完成）");
        });
    }
}
