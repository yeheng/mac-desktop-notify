//! NotificationCenter：GPUI 主线程上的单一 actor。
//!
//! 所有入口——HTTP/WS/socket 的后台线程、横幅上的按钮、历史面板、寿命
//! 时钟——都汇入这里串行处理。actor 内部**没有阻塞 IO**：窗口操作、系统
//! 通知、打开链接、回执落盘、webhook 全是它调用的出口，测试时可以只测
//! 状态迁移。
//!
//! 三条与早先实现不同的语义（都写在这里，免得当成 bug）：
//! 1. 悬停暂停作用于**整叠**卡片（鼠标在横幅窗口内即暂停），不是单张。
//!    悬停只暂停寿命，不把层叠拉开成一列：收起时后面的卡片只上移一条 peek；
//! 2. 卡片本体被点击 = 已读 + 关闭（组件库的 `on_click` 语义），没有
//!    「只标已读不关闭」的中间态；
//! 3. 脚本在 QuickJS 里跑，不堵 actor：推送先落地，回填和按钮钩子在后台完成。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::{
    component::{
        Theme, ThemeMode, WindowExt, h_flex,
        input::{InputEvent, InputState},
        notification::Notification,
        v_flex,
    },
    *,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ack_store::{self, AckStore, NotificationAck};
use crate::card::{
    CommentEntry, action_button, group_silence_button, later_button, option_button,
    toast_card_height, toast_copy,
};
use crate::config::{Config, SystemNotificationMode, ThemeAppearance, ThemeSettings};
use crate::dwell::{DwellPolicy, DwellTiming};
use crate::history::NotificationLog;
use crate::history_store::{HistoryLoadOutcome, NotificationHistoryStore};
use crate::hub::Hub;
use crate::model::*;
use crate::script::{self, ScriptEngine, ScriptHost, ScriptOutput};
use crate::toast::{ToastRoot, primary_visible_bounds, toast_window_bounds, toast_window_options};
use crate::url_ingress::parse_ack;

/// 横幅 toast 的 `NotificationId` 类型标签；与 `ElementId::Uuid` 组合成唯一键。
pub struct ToastKind;

/// 寿命时钟步长。倒计时精度对用户不可见（横幅不画进度条），250ms 足够。
const TICK: Duration = Duration::from_millis(250);

/// 横幅窗口几何的运行时值在 `settings.json` 的 `toast` 里。这里只留
/// 没法配的几个：没卡时的隐藏线（gpui 没有单窗口 hide）、层叠露出的
/// 层数和一条 peek。后两者必须和组件库的 Sonner 折叠栈一致，配成别的
/// 数窗口和卡片会对不齐。
pub const TOAST_HIDDEN_H: f32 = 2.0;
/// 层叠时露出来的层数，与 `ToastMotion::sonner` 的 `collapsed_visible` 一致。
const LAYERED_VISIBLE: usize = 3;
/// 组件一帧要排版的卡数。折叠堆本来就只露 `LAYERED_VISIBLE` 张，
/// 再多的卡只占着队尾。组件的 `max_items` 取「保留最后 N 条」，
/// 所以 N = 可见层数时，画出来的那一堆与之前一模一样。
///
/// 之前这里是 `usize::MAX`：每一帧都要给**全部**在屏的卡建元素、排文本、
/// 测高度，测完还要 `refresh_windows()` 重来一遍——推送一多就是平方级的
/// 代价（实测 300 张时单次推送要 ~800ms，界面变成幻灯片）。历史与
/// `live` 队列不受这个数限制：卡片照样留在历史里，只是超过可见层数的
/// 那几张不占渲染预算。
const VISIBLE_STACK: usize = LAYERED_VISIBLE;
/// 层与层之间露出的一条，与 Sonner `collapsed_peek` 一致。
const STACK_PEEK: f32 = 14.0;
/// 收起后窗口先保持原高度。一格弹簧大约 500ms 落定，这里多留一点，
/// 避免窗口先变矮把还在上升的卡片裁掉。
const TOAST_SHRINK_HOLD: Duration = Duration::from_millis(700);
/// 比这个更小的高度差不当成收缩，避免测量噪声反复改窗口。
const HEIGHT_EPS: f32 = 0.5;

/// 收缩被推迟时记住的那一档：窗口保持 `held`，到 `until` 再改成 `target`。
struct ShrinkHold {
    held: f32,
    target: f32,
    until: Instant,
}

struct LayeredHeight {
    height: f32,
    /// 需要新排一个到点再贴合的定时器。同一目标重复进来时是 None。
    arm: Option<Instant>,
}

/// 可见层叠的高度。最新一张 rank 0，更旧的往下错一条 peek。
/// rank ≥ `LAYERED_VISIBLE` 的卡完全藏住，不计入。
fn layered_stack_extent(card_heights: &[f32]) -> f32 {
    let count = card_heights.len();
    let mut extent = 0.0_f32;
    for (index, height) in card_heights.iter().copied().enumerate() {
        let rank = count - 1 - index;
        if rank >= LAYERED_VISIBLE {
            continue;
        }
        extent = extent.max(STACK_PEEK * rank as f32 + height);
    }
    extent
}

/// 决定这一帧窗口该用的高度。
///
/// 收缩先按住 `TOAST_SHRINK_HOLD`，让后面的卡片先升一格，窗口再变矮。
/// 长高立刻生效。到点必须落地，不能因为目标仍更矮就再按住一轮。
fn resolve_layered_height(
    current: Option<f32>,
    hold: &mut Option<ShrinkHold>,
    target: f32,
    now: Instant,
) -> LayeredHeight {
    if let Some(existing) = hold.as_mut() {
        if now >= existing.until {
            *hold = None;
            return LayeredHeight {
                height: target,
                arm: None,
            };
        }
        if target + HEIGHT_EPS >= existing.held {
            *hold = None;
            return LayeredHeight {
                height: target,
                arm: None,
            };
        }
        if (target - existing.target).abs() > HEIGHT_EPS {
            let until = now + TOAST_SHRINK_HOLD;
            existing.target = target;
            existing.until = until;
            return LayeredHeight {
                height: existing.held,
                arm: Some(until),
            };
        }
        return LayeredHeight {
            height: existing.held,
            arm: None,
        };
    }

    let Some(current) = current else {
        return LayeredHeight {
            height: target,
            arm: None,
        };
    };
    if target + HEIGHT_EPS < current {
        let until = now + TOAST_SHRINK_HOLD;
        *hold = Some(ShrinkHold {
            held: current,
            target,
            until,
        });
        return LayeredHeight {
            height: current,
            arm: Some(until),
        };
    }
    LayeredHeight {
        height: target,
        arm: None,
    }
}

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
    /// 用户在下拉列表里挑的那一项。随批注一起送出去。
    option: Option<ActionOption>,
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
    /// 一组的静默租约。`minutes` 为 `None` 或 ≤ 0 时解除该组。空白组被忽略。
    /// 不改全局租约，也不写入设置文件。
    SilenceGroup {
        group: String,
        minutes: Option<f64>,
    },
    /// 立刻结束一张阻塞卡的占屏，改跑稍后倒计时。已经有倒计时的卡不动。
    Snooze(Uuid),
    /// 点击一条消息（横幅本体 / 历史行）：有 clickUrl 打开，并标已读。
    Tap(Uuid),
    /// 从历史删掉这些 id。还在屏上的横幅一并收掉，不标已读。
    RemoveHistory(Vec<Uuid>),
    /// 标已读，不打开链接，也不收横幅。
    MarkRead(Vec<Uuid>),
    /// 改回未读。不在册的 id 忽略。
    MarkUnread(Vec<Uuid>),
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

/// 一组静默租约的对外形状。`until` 是 Unix 秒。
#[derive(Clone, Debug, PartialEq)]
pub struct GroupSilence {
    pub group: String,
    pub until: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusSnapshot {
    pub unread_count: usize,
    pub history_count: usize,
    pub silenced: bool,
    /// 静默到期的 Unix 秒（定时静默才有）。
    pub silenced_until: Option<f64>,
    /// 仍未到期的按组租约，按组名排序。
    pub group_silence: Vec<GroupSilence>,
}

/// 设置文件落盘的状态。设置面板用它显示「已保存 / 保存失败」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConfigSaveState {
    /// 还没改过设置，或改动还在防抖窗口里。
    #[default]
    Idle,
    /// 已写回 `settings.json`。
    Saved,
    /// 写盘失败，附带原因。
    Failed(String),
}

/// 后台线程手里的桥（Send + Sync + Clone）。
///
/// `futures::channel::mpsc::unbounded` 把请求送进主线程的前台任务；
/// 需要应答的请求另带一条 `std::sync::mpsc` 回来。主线程 5 秒不答
/// （比如正在退出）就当没送到。
#[derive(Clone)]
pub struct Bridge {
    tx: UnboundedSender<Request>,
    scripts: Arc<ScriptEngine>,
}

const ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(5);

impl Bridge {
    pub fn channel(scripts: Arc<ScriptEngine>) -> (Self, UnboundedReceiver<Request>) {
        let (tx, rx) = unbounded();
        (Self { tx, scripts }, rx)
    }

    /// `/v1/exec` 与 WS exec：在调用线程里同步跑完。`notify.push` 再绕回 actor。
    pub fn run_script(&self, name: &str, input: Value, timeout: Duration) -> Value {
        let mut host = BridgeHost {
            bridge: Some(self.clone()),
        };
        self.scripts
            .execute(name, input, timeout, &mut host)
            .to_exec_json()
    }

    pub fn send(&self, cmd: Command) -> bool {
        self.tx.unbounded_send(Request::Command(cmd)).is_ok()
    }

    fn roundtrip<T>(&self, make: impl FnOnce(mpsc::Sender<T>) -> Request) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        self.tx.unbounded_send(make(tx)).ok()?;
        rx.recv_timeout(ROUNDTRIP_TIMEOUT).ok()
    }

    /// 同步投递并等去向应答。`None` = 通知中心没应答（actor 卡住或
    /// 正在退出）——与 `Withheld` 分开：后者是静默闸门拦下、确实只入了
    /// 历史。分不清就会把“没送出去”说成“送出去了”。
    pub fn deliver(&self, item: CardPayload) -> Option<PushOutcome> {
        self.roundtrip(|tx| Request::Command(Command::Deliver(Box::new(item), Some(tx))))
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
    /// 设置文件路径。设置面板改完配置写回这里。
    settings_path: PathBuf,
    /// 上次同步给历史面板的尺寸。配置没变就不覆盖用户手动拖出的窗口。
    history_window_size: Option<(f32, f32)>,
    /// 历史面板尺寸待重新贴合（配置里的尺寸变了）。
    history_window_dirty: bool,
    ack_store: AckStore,
    live: Vec<LiveCard>,
    stack_hovered: bool,
    silenced_until: Option<Instant>,
    /// 按组的静默租约。运行时状态，进程退出即消失，不进 settings.json。
    group_silence: BTreeMap<String, Instant>,
    timing: DwellTiming,
    /// 横幅窗口（Root 包着 `ToastRoot`，所以这里只拿 Any 句柄）。
    toast_window: Option<AnyWindowHandle>,
    toast_height: Option<f32>,
    /// 收缩先按住更高的一档，到点再把窗口收短。
    toast_shrink: Option<ShrinkHold>,
    /// 哪张卡的下拉菜单正开着。开着时横幅窗口要长高，菜单才不会被裁掉。
    option_menu_open: Option<Uuid>,
    hub: Arc<Hub>,
    scripts: Arc<ScriptEngine>,
    /// 脚本里的 `notify.push` / `notify.clear` 要绕回这条桥。测试不挂也能回填。
    bridge: Option<Bridge>,
    last_unread: Option<usize>,
    ticking: bool,
    comment: Option<CommentDraft>,
    save_pending: bool,
    config_save_pending: bool,
    config_save_state: ConfigSaveState,
    /// 镜像到系统通知中心的次数。测试专用，生产构建里不存在。
    #[cfg(test)]
    mirrored: usize,
    _subscriptions: Vec<Subscription>,
}

impl NotificationCenter {
    pub fn new(
        _cx: &mut Context<Self>,
        config: Config,
        hub: Arc<Hub>,
        store: NotificationHistoryStore,
        settings_path: PathBuf,
        scripts: Arc<ScriptEngine>,
    ) -> Self {
        let mut log = NotificationLog::with_limit(config.history_limit);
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
        let timing = config.dwell_timing();
        let history_window_size = Some((config.history_window.width, config.history_window.height));
        let mut center = Self {
            config,
            log,
            store,
            settings_path,
            history_window_size,
            history_window_dirty: false,
            ack_store: AckStore::new(AckStore::default_dir()),
            live: Vec::new(),
            stack_hovered: false,
            silenced_until: None,
            group_silence: BTreeMap::new(),
            timing,
            toast_window: None,
            toast_height: None,
            toast_shrink: None,
            option_menu_open: None,
            hub,
            scripts,
            bridge: None,
            last_unread: Some(unread),
            ticking: false,
            comment: None,
            save_pending: false,
            config_save_pending: false,
            config_save_state: ConfigSaveState::Idle,
            #[cfg(test)]
            mirrored: 0,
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

    /// 这一组的租约还在。过期的条目留到时钟清掉，判定本身看时刻。
    pub fn is_group_silenced(&self, key: &str, now: Instant) -> bool {
        self.group_silence.get(key).is_some_and(|t| *t > now)
    }

    pub fn silenced_until_epoch(&self, now: Instant) -> Option<f64> {
        self.silenced_until
            .filter(|t| *t > now)
            .map(|t| now_secs() + t.saturating_duration_since(now).as_secs_f64())
    }

    /// 设置文件的落盘状态（面板用来显示「已保存 / 保存失败」）。
    pub fn config_save_state(&self) -> &ConfigSaveState {
        &self.config_save_state
    }

    /// 设置文件路径（面板底栏显示的就是它）。
    pub fn settings_path(&self) -> &Path {
        &self.settings_path
    }

    /// 镜像到系统通知中心的次数（测试专用）。
    #[cfg(test)]
    pub fn mirrored_count(&self) -> usize {
        self.mirrored
    }

    /// 换一份配置：能立刻生效的当场生效，落盘的防抖后写回设置文件。
    ///
    /// 越界值在这里被 `sanitize` 收回合法区间——设置面板是唯一写入口，
    /// 但配置文件是手写的，不能信任。
    pub fn set_config(&mut self, config: Config, cx: &mut Context<Self>) {
        let config = config.sanitize();
        let previous = std::mem::replace(&mut self.config, config);
        self.timing = self.config.dwell_timing();
        // 主题：先跟系统（或切到固定明暗），再把配置盖上去。
        refresh_appearance(&self.config, None, cx);
        if previous.position != self.config.position {
            // gpui 不能编程移动窗口：位置变了只能关掉旧的开个新的。
            self.rebuild_toast_window(cx);
        } else {
            self.fit_toast_window(cx);
        }
        // 历史面板的尺寸只有真的变了才重新贴合：改别的设置不该抹掉用户拖出来的窗口大小。
        let size = (
            self.config.history_window.width,
            self.config.history_window.height,
        );
        if self.history_window_size != Some(size) {
            self.history_window_size = Some(size);
            self.history_window_dirty = true;
        }
        self.schedule_config_save(cx);
        cx.notify();
    }

    /// 取走「历史面板要重新贴合尺寸」的标记。窗口层据此 resize 一次。
    pub fn take_history_window_resize(&mut self) -> bool {
        std::mem::take(&mut self.history_window_dirty)
    }

    /// 位置变了：关掉旧横幅窗口，按新位置开一个新的，卡片重新推一遍。
    fn rebuild_toast_window(&mut self, cx: &mut Context<Self>) {
        if let Some(window) = self.toast_window.take() {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        let bounds = toast_window_bounds(
            self.config.position,
            primary_visible_bounds(cx),
            &self.config.toast,
        );
        let weak = cx.weak_entity();
        let (handle, _) =
            gpui_kit::open_window(toast_window_options(bounds), cx, move |window, cx| {
                cx.new(|cx| ToastRoot::new(weak, window, cx))
            })
            .expect("failed to open toast window");
        self.toast_window = Some(handle);
        // 新窗口是空的：屏上的卡要重新推一遍。
        for card in self.live.clone() {
            self.push_toast(&card.item, cx);
        }
        self.fit_toast_window(cx);
    }

    /// 防抖落盘：连着改几个设置只写一次文件。
    fn schedule_config_save(&mut self, cx: &mut Context<Self>) {
        if self.config_save_pending {
            return;
        }
        self.config_save_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |center, cx| center.persist_config_now(cx));
        })
        .detach();
    }

    fn persist_config_now(&mut self, cx: &mut Context<Self>) {
        self.config_save_pending = false;
        self.config_save_state = match self.config.save_to(&self.settings_path) {
            Ok(()) => ConfigSaveState::Saved,
            Err(e) => {
                eprintln!("[config] 设置写盘失败：{e}");
                ConfigSaveState::Failed(e.to_string())
            }
        };
        cx.notify();
    }

    /// 层叠堆要占的窗口高度。空栈是隐藏线。有卡时只算露出来的三层：
    /// 最新的一张在最上面，更旧的往下错一条 peek，第四张起完全藏住，不把窗口撑高。
    /// 再加上沿圆角留白和阴影垫，并且不超过屏幕可见高度。
    fn fitted_toast_height(
        card_heights: &[f32],
        screen_height: f32,
        toast: &crate::config::ToastSettings,
        radius_lg: f32,
    ) -> f32 {
        if card_heights.is_empty() {
            return TOAST_HIDDEN_H;
        }
        let stack = layered_stack_extent(card_heights);
        let limit = screen_height.max(TOAST_HIDDEN_H);
        (stack + toast.corner_clearance(radius_lg) + toast.shadow_pad).min(limit)
    }

    /// 只有顶部 `VISIBLE_STACK` 张参与窗口高度计算：更旧的卡完全藏住，
    /// 算它们的高度是白算的 O(n)。
    ///
    /// 切片取的是**队尾**，`layered_stack_extent` 里的 rank = count-1-index
    /// 在切片前后算出来是同一个值，可见堆的高度不受影响。
    fn pending_card_heights(&self) -> Vec<f32> {
        let start = self.live.len().saturating_sub(VISIBLE_STACK);
        self.live[start..]
            .iter()
            .map(|card| {
                let commenting = self
                    .comment
                    .as_ref()
                    .is_some_and(|draft| draft.card == card.item.id);
                let options = card
                    .item
                    .actions
                    .first()
                    .is_some_and(|action| !action.options.is_empty());
                // 带选项的动作不占右侧的 action 槽——它变成 content 槽里的下拉。
                let has_action = !options && !card.item.actions.is_empty();
                let later = card.item.urgency == Urgency::Critical;
                let group_silence = card.item.grouping_key().is_some();
                toast_card_height(
                    &toast_copy(&card.item, self.config.toast.body_max_lines),
                    has_action,
                    commenting,
                    options,
                    later,
                    group_silence,
                )
            })
            .collect()
    }

    pub fn comment_input_for(&self, card: Uuid) -> Option<Entity<InputState>> {
        self.comment
            .as_ref()
            .filter(|draft| draft.card == card)
            .map(|draft| draft.input.clone())
    }

    /// 批注草稿里带着的那一项（用户在下拉列表里挑的）。
    pub fn comment_option_for(&self, card: Uuid) -> Option<&ActionOption> {
        self.comment
            .as_ref()
            .filter(|draft| draft.card == card)
            .and_then(|draft| draft.option.as_ref())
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
            group_silence: self.group_silence_snapshot(now),
        }
    }

    fn group_silence_snapshot(&self, now: Instant) -> Vec<GroupSilence> {
        self.group_silence
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(group, until)| GroupSilence {
                group: group.clone(),
                until: now_secs() + until.saturating_duration_since(now).as_secs_f64(),
            })
            .collect()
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
            Command::SilenceGroup { group, minutes } => self.set_group_silence(group, minutes, cx),
            Command::Snooze(id) => self.snooze(id, cx),
            Command::ToggleSilence => {
                if self.is_silenced(cx.background_executor().now()) {
                    self.set_silence(None, cx);
                } else {
                    self.set_silence(Some(60.0), cx);
                }
            }
            Command::Tap(id) => self.tap(id, cx),
            Command::RemoveHistory(ids) => self.remove_history(&ids, cx),
            Command::MarkRead(ids) => self.set_read(&ids, true, cx),
            Command::MarkUnread(ids) => self.set_read(&ids, false, cx),
            Command::MarkAllRead => {
                self.log.mark_all_read();
                self.after_history_change(cx);
            }
        }
    }

    /// 脚本宿主要能把 `notify.push` 送回 actor。泵起来之后再挂。
    pub fn attach_bridge(&mut self, bridge: Bridge) {
        self.bridge = Some(bridge);
    }

    /// 横幅窗口就位后挂上来（启动时序：先建 actor，再开窗口）。
    pub fn attach_toast_window(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        self.toast_window = Some(window);
        self.toast_height = None;
        self.toast_shrink = None;
        // 启动前就已在 live 里的卡（窗口开得晚）补推一次。
        for card in self.live.clone() {
            self.push_toast(&card.item, cx);
        }
        self.fit_toast_window(cx);
    }

    // ── 投递 / 上屏 / 退役 ──────────────────────────────────────────────

    fn deliver(&mut self, mut item: CardPayload, cx: &mut Context<Self>) -> PushOutcome {
        // 脚本先落地，回填在后台盖字段。卡片上不留 script，避免重启后再跑一遍。
        let script_name = item.script.take();
        // 发送方带的 withheld 不作数。闸门判定之后才写。
        item.withheld = false;
        // 分组顶替：同组旧消息（屏上与历史）先走，×N 累计继承。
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

        let now = cx.background_executor().now();
        let withheld = self.is_silenced(now)
            || item
                .grouping_key()
                .is_some_and(|key| self.is_group_silenced(key, now));
        item.withheld = withheld;
        self.log.record(item.clone());

        // 系统通知中心镜像：卡片不上屏（或 always 档）时补发一条——卡片管呈现，
        // 系统通知管兜底。
        if self.should_mirror_to_system(&item, withheld) {
            self.mirror_to_system(&item, cx);
        }
        let outcome = if withheld {
            self.after_history_change(cx);
            PushOutcome::Withheld
        } else {
            self.present(item.clone(), cx);
            self.after_history_change(cx);
            PushOutcome::Displayed
        };
        if let Some(name) = script_name {
            self.schedule_backfill(name, item, cx);
        }
        outcome
    }

    /// 回填不堵投递：卡片已经在历史里，脚本回来再按 id 改它。
    /// 这期间被顶替或删掉的卡片不再复活。
    fn schedule_backfill(&self, name: String, item: CardPayload, cx: &mut Context<Self>) {
        let id = item.id;
        let input = script::backfill_input(&item);
        let engine = self.scripts.clone();
        let bridge = self.bridge.clone();
        let task = spawn_script(cx, move || {
            let mut host = BridgeHost { bridge };
            engine.execute(&name, input, script::JOB_TIMEOUT, &mut host)
        });
        cx.spawn(async move |this, cx| {
            let output = task.await;
            let _ = this.update(cx, |center, cx| center.finish_backfill(id, output, cx));
        })
        .detach();
    }

    fn finish_backfill(&mut self, id: Uuid, output: ScriptOutput, cx: &mut Context<Self>) {
        let Some(original) = self.find_item(id) else {
            return;
        };
        let next = match output.ok {
            true => match script::apply_backfill(&original, &output.value) {
                Ok(item) => item,
                Err(error) => failed_script_card(&original, &error, &output.logs),
            },
            false => failed_script_card(
                &original,
                output.error.as_deref().unwrap_or("脚本失败"),
                &output.logs,
            ),
        };
        self.rewrite(next, cx);
    }

    /// 点了 script 动作：卡片已经退役，钩子在后台跑。失败另推一张诊断卡。
    fn schedule_hook(
        &self,
        name: String,
        args: Option<Value>,
        label: String,
        comment: Option<String>,
        item: &CardPayload,
        cx: &mut Context<Self>,
    ) {
        let input = script::hook_input(&label, comment.as_deref(), args.as_ref(), item);
        let engine = self.scripts.clone();
        let bridge = self.bridge.clone();
        let script_name = name.clone();
        let task = spawn_script(cx, move || {
            let mut host = BridgeHost { bridge };
            engine.execute(&name, input, script::JOB_TIMEOUT, &mut host)
        });
        cx.spawn(async move |this, cx| {
            let output = task.await;
            if output.ok {
                return;
            }
            let reason = output.error.unwrap_or_else(|| "脚本失败".into());
            let diagnostic = CardPayload {
                body_markdown: script::failure_markdown(
                    &format!("动作「{label}」的脚本 `{script_name}` 失败：{reason}"),
                    &output.logs,
                ),
                ..CardPayload::minimal("脚本未执行")
            };
            let _ = this.update(cx, |center, cx| {
                center.deliver(diagnostic, cx);
            });
        })
        .detach();
    }

    /// 同一张卡换内容。还在屏上的话寿命按新字段重算，横幅拆掉再挂。
    fn rewrite(&mut self, item: CardPayload, cx: &mut Context<Self>) {
        let id = item.id;
        let live = self.live.iter().any(|card| card.item.id == id);
        if live {
            let policy = self.resolve_policy(&item);
            let now = cx.background_executor().now();
            let has_actions = !item.actions.is_empty();
            let mut index = None;
            if let Some(position) = self.live.iter().position(|card| card.item.id == id) {
                index = Some(position);
                let card = &mut self.live[position];
                card.policy = policy;
                card.remaining = policy.budget;
                card.deadline = None;
                card.hold_until = policy
                    .hold_release_after
                    .filter(|_| has_actions)
                    .map(|duration| now + duration);
                card.age_out_at = policy.age_out_after.map(|duration| now + duration);
                card.item = item.clone();
            }
            self.remove_toast(id, cx);
            // 组件的 push 总是插到队尾（= 最新），单独重推一张会把旧卡
            // 顶到堆顶。所以从它开始把后面的一段按时间顺序重推一遍，
            // 顺序才回来。代价是这一段的入场动画重放一次。
            //
            // 已经不在可见堆里的卡不用重推：它本来就不在屏上，重推反而
            // 让它冒到最上面（组件只画最新 `VISIBLE_STACK` 张）。
            if let Some(index) = index
                && index >= self.live.len().saturating_sub(VISIBLE_STACK)
            {
                self.repush_from(index, cx);
            }
            self.fit_toast_window(cx);
            self.start_ticker(cx);
        }
        self.log.replace(id, item);
        self.after_history_change(cx);
    }

    /// 该不该镜像到系统通知中心。发送方的 `native` 是**每条覆盖**，压过应用设置：
    /// `true` = 必镜像（哪怕卡片已经上屏），`false` = 绝不镜像；只有缺省才看档位。
    fn should_mirror_to_system(&self, item: &CardPayload, withheld: bool) -> bool {
        if let Some(native) = item.native {
            return native;
        }
        match self.config.system_notification_mode {
            SystemNotificationMode::Off => false,
            SystemNotificationMode::WhenHidden => withheld,
            SystemNotificationMode::Always => true,
        }
    }

    fn mirror_to_system(&mut self, item: &CardPayload, cx: &mut App) {
        // 测试平台把系统通知记在 platform 里，从这里够不着；留个计数让投递
        // 路径的镜像行为可断言。生产构建里这个字段不存在。
        #[cfg(test)]
        {
            self.mirrored += 1;
        }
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

    /// 上屏：武装寿命规则、推到横幅窗口。不按张数挤掉旧卡——到的都留着，
    /// 直到超时、关闭或清除。窗口高度另有屏幕上限。
    fn present(&mut self, item: CardPayload, cx: &mut Context<Self>) {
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
        let copy = toast_copy(item, self.config.toast.body_max_lines);
        // 寿命由 actor 时钟退役。组件库的 autohide 到期会走 on_close，
        // 那会被当成用户关闭并标已读。
        let mut note = Notification::new()
            .id1::<ToastKind>(ElementId::Uuid(id))
            .autohide(false)
            .title(copy.title)
            .with_type(copy.kind);
        if let Some(message) = copy.message {
            note = note.message(message);
        }
        let first = item.actions.first();
        let options = first
            .map(|action| action.options.clone())
            .unwrap_or_default();
        // 带选项的动作不占右侧的 action 槽（组件那里只收普通按钮）：
        // 它变成 content 槽里的下拉，用户挑一项才执行。
        if options.is_empty()
            && let Some(action) = first
        {
            let label = action.label.clone();
            let center = weak.clone();
            note = note.action(move |_, _, _| action_button(&center, id, 0, &label));
        }
        // 组件没有批注槽。只有第一个动作要求批注时，才用它公开的 content
        // 槽放输入行；带选项的动作也用它放下拉。批注草稿开着时，content
        // 槽让位给输入行——选项已经跟着草稿走了。critical 的「稍后」和
        // 分组静音并排在这一槽的最后一行，没有分组的卡片不挂静音按钮。
        let wants_comment = first.is_some_and(|action| action.wants_comment);
        let later = item.urgency == Urgency::Critical;
        let group_key = item.grouping_key().map(str::to_owned);
        if wants_comment || !options.is_empty() || later || group_key.is_some() {
            let center = weak.clone();
            let label = first.map(|action| action.label.clone()).unwrap_or_default();
            note = note.content(move |_, _, cx| {
                let Some(actor) = center.upgrade() else {
                    return div().into_any_element();
                };
                let mut column = v_flex().gap_1();
                if let Some(input) = actor.read(cx).comment_input_for(id) {
                    let option = actor.read(cx).comment_option_for(id).cloned();
                    column = column.child(CommentEntry {
                        card: id,
                        input,
                        option,
                        center: center.clone(),
                    });
                } else if !options.is_empty() {
                    // 底部锚点的横幅贴屏幕下沿，菜单往上开；顶部锚点的往下开，
                    // 窗口会因此长高（见 option_menu_extra_height）。
                    let bottom = actor.read(cx).config.position.is_bottom();
                    let anchor = if bottom {
                        Anchor::BottomRight
                    } else {
                        Anchor::TopRight
                    };
                    column = column.child(option_button(&center, id, 0, &label, &options, anchor));
                }
                if later || group_key.is_some() {
                    let mut row = h_flex().gap_1();
                    if later {
                        row = row.child(later_button(&center, id));
                    }
                    if let Some(key) = group_key.as_deref() {
                        let now = cx.background_executor().now();
                        let silenced = actor.read(cx).is_group_silenced(key, now);
                        row = row.child(group_silence_button(&center, id, key, silenced));
                    }
                    column = column.child(row);
                }
                column.into_any_element()
            });
        }
        let note = note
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

    /// 从 `start` 开始把 `live` 里的卡按时间顺序重推一遍。
    ///
    /// 组件的 toast 管理器按插入顺序排队，`push` 永远插到队尾（= 最新）。
    /// 摘掉一张再推，等于把它挪成最新——堆的顺序就错了。把从它开始的
    /// 一段按时间顺序重推，顺序才回来。
    fn repush_from(&self, start: usize, cx: &mut Context<Self>) {
        for card in self.live[start..].iter() {
            self.push_toast(&card.item, cx);
        }
    }

    /// 退役：离开的只是对屏幕的占用，消息留在历史。
    fn retire(&mut self, id: Uuid, read: bool, cx: &mut Context<Self>) {
        let Some(index) = self.live.iter().position(|c| c.item.id == id) else {
            return;
        };
        self.live.remove(index);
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
        let removed = window.update(cx, |_, window, cx| {
            window.remove_notification1::<ToastKind>(ElementId::Uuid(id), cx)
        });
        if removed.is_err() {
            // 事件回调里窗口正被 update 占用：推到本帧之后再摘这张卡。
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| {
                    window.remove_notification1::<ToastKind>(ElementId::Uuid(id), cx)
                });
            });
        }
    }

    /// 组件库关闭了这张 toast（关闭按钮 / 中键 / 本体点击后的 dismiss）：
    /// 还在 live 里就是用户关的 → 标已读；已被我们退役的 → 什么都不做。
    fn toast_closed(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.is_live(id) {
            self.retire(id, true, cx);
        }
    }

    fn remove_history(&mut self, ids: &[Uuid], cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let mut removed = false;
        for id in ids {
            if self.is_live(*id) {
                self.retire(*id, false, cx);
            }
            if self.log.remove(*id).is_some() {
                removed = true;
            }
        }
        if removed {
            self.after_history_change(cx);
        }
    }

    fn set_read(&mut self, ids: &[Uuid], read: bool, cx: &mut Context<Self>) {
        let mut changed = false;
        for id in ids {
            changed |= if read {
                self.log.mark_read(*id)
            } else {
                self.log.mark_unread(*id)
            };
        }
        if changed {
            self.after_history_change(cx);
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

    fn set_group_silence(&mut self, group: String, minutes: Option<f64>, cx: &mut Context<Self>) {
        let Some(key) = crate::validator::norm_group(Some(group.as_str())) else {
            return;
        };
        match minutes {
            Some(minutes) if minutes > 0.0 => {
                let until =
                    cx.background_executor().now() + Duration::from_secs_f64(minutes * 60.0);
                self.group_silence.insert(key, until);
            }
            _ => {
                self.group_silence.remove(&key);
            }
        }
        self.start_ticker(cx);
        // 按钮文案在横幅的 content 闭包里现读。横幅窗口不观察 actor，
        // 这里直接叫它重画，标签才会从「静音此组」换成「解除此组」。
        self.refresh_toast_window(cx);
        cx.notify();
    }

    fn refresh_toast_window(&self, cx: &mut Context<Self>) {
        let Some(window) = self.toast_window else {
            return;
        };
        if window.update(cx, |_, window, _| window.refresh()).is_err() {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| window.refresh());
            });
        }
    }

    /// 立刻把一张阻塞卡降成稍后倒计时。普通卡已经有预算，这里不动它。
    pub fn snooze(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let timing = self.timing;
        let Some(card) = self.live.iter_mut().find(|card| card.item.id == id) else {
            return;
        };
        if card.policy.budget.is_some() {
            return;
        }
        demote_live(card, now, timing);
        self.start_ticker(cx);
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
            self.begin_comment(card, action, window, cx, None);
        } else {
            self.perform_action(card, action, None, None, cx);
        }
    }

    /// 用户在下拉列表里挑了一项。要批注的动作先开批注框，选项跟着草稿走。
    pub fn select_option(
        &mut self,
        card: Uuid,
        action: usize,
        option: ActionOption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wants_comment = self
            .find_item(card)
            .and_then(|item| item.actions.get(action).cloned())
            .is_some_and(|a| a.wants_comment);
        if wants_comment {
            self.begin_comment(card, action, window, cx, Some(option));
        } else {
            self.perform_action(card, action, None, Some(option), cx);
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
        option: Option<ActionOption>,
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
                self.send_callback(url.clone(), &action, item.id, comment, option, cx)
            }
            ActionKind::Script { name, args } => {
                self.schedule_hook(
                    name.clone(),
                    args.clone(),
                    action.label.clone(),
                    comment,
                    &item,
                    cx,
                );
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
        option: Option<ActionOption>,
        cx: &mut Context<Self>,
    ) {
        let body = callback_body(action, notification_id, comment, option.as_ref());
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
        option: Option<ActionOption>,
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
            option,
            input,
        });
        self._subscriptions.push(subscription);
        self.fit_toast_window(cx);
        // 卡片是组件库的实体，不是我们的：它不观察 actor，只能整窗重绘。
        cx.refresh_windows();
    }

    pub fn submit_comment(&mut self, card: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.comment.take() else {
            return;
        };
        let comment = draft.input.read(cx).value().to_string();
        let _ = window;
        self.perform_action(card, draft.action, Some(comment), draft.option, cx);
        self.fit_toast_window(cx);
        cx.refresh_windows();
    }

    pub fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        self.take_comment();
        self.fit_toast_window(cx);
        cx.refresh_windows();
    }

    fn take_comment(&mut self) {
        // 订阅存在 `_subscriptions` 里，随 actor 一起走；这里只收起草稿。
        self.comment = None;
    }

    // ── 寿命时钟 ────────────────────────────────────────────────────────

    fn needs_clock(&self) -> bool {
        self.silenced_until.is_some()
            || !self.group_silence.is_empty()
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
        let mut silence_changed = false;
        if self.silenced_until.is_some_and(|t| t <= now) {
            self.silenced_until = None;
            silence_changed = true;
        }
        let before = self.group_silence.len();
        self.group_silence.retain(|_, until| *until > now);
        if silence_changed || self.group_silence.len() != before {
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
                demote_live(card, now, self.timing);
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

    /// 下拉菜单展开/收起。展开时横幅窗口要长高一点，否则菜单被窗口裁掉。
    pub fn set_option_menu_open(&mut self, card: Uuid, open: bool, cx: &mut Context<Self>) {
        let next = open.then_some(card);
        if self.option_menu_open == next {
            return;
        }
        self.option_menu_open = next;
        self.fit_toast_window(cx);
    }

    /// 菜单展开时要额外的高度。菜单画在横幅窗口里，窗口不够高就被裁掉。
    ///
    /// 底部锚点的横幅窗口本来就是整屏高，菜单往上开就行，不用加高。
    fn option_menu_extra_height(&self) -> f32 {
        if self.config.position.is_bottom() {
            return 0.0;
        }
        let Some(card) = self.option_menu_open else {
            return 0.0;
        };
        let count = self
            .live
            .iter()
            .find(|c| c.item.id == card)
            .and_then(|c| c.item.actions.first())
            .map(|action| action.options.len())
            .unwrap_or(0);
        if count == 0 {
            return 0.0;
        }
        count as f32 * crate::card::MENU_ITEM_HEIGHT
            + crate::card::MENU_PADDING
            + crate::card::MENU_MARGIN
    }

    /// 没卡 = 隐藏线。有卡 = 层叠堆露出的高度，并且不超过屏幕可见高度。
    /// 变矮先按住 `TOAST_SHRINK_HOLD`，让后面的卡片先升一格，窗口再跟着收。
    /// 变高（新卡、选项菜单）立刻生效。底部锚点例外：gpui 不能移动窗口，
    /// 缩高会让栈底上浮，所以底部窗口保持屏幕高，卡片由组件贴在窗口底部。
    fn fit_toast_window(&mut self, cx: &mut Context<Self>) {
        let Some(window) = self.toast_window else {
            return;
        };
        let screen = window
            .update(cx, |_, window, cx| {
                toast_screen_limit(window, cx, self.config.toast.margin)
            })
            .unwrap_or(900.0);
        let radius_lg = window
            .update(cx, |_, _, cx| f32::from(Theme::global(cx).radius_lg))
            .unwrap_or(8.0);
        let raw = if self.live.is_empty() {
            TOAST_HIDDEN_H
        } else if self.config.position.is_bottom() {
            screen
        } else {
            // 菜单开着就长高一点：菜单画在窗口里，窗口不够高会被裁掉。
            let extra = self.option_menu_extra_height();
            let fitted = Self::fitted_toast_height(
                &self.pending_card_heights(),
                screen,
                &self.config.toast,
                radius_lg,
            );
            (fitted + extra).min(screen)
        };
        let decision = if self.config.position.is_bottom() {
            self.toast_shrink = None;
            LayeredHeight {
                height: raw,
                arm: None,
            }
        } else {
            let now = cx.background_executor().now();
            resolve_layered_height(self.toast_height, &mut self.toast_shrink, raw, now)
        };
        if let Some(until) = decision.arm {
            self.schedule_shrink_release(until, cx);
        }
        let height = decision.height;
        let height_changed = self.toast_height != Some(height);
        let width = self.config.toast.width;
        let updated = window.update(cx, |_, window, _| {
            // 每次贴合都关一次：AppKit 不会因为我们没改背景就自己关掉阴影。
            crate::toast::disable_window_shadow(window);
            if height_changed {
                window.resize(size(px(width), px(height)));
            }
        });
        if updated.is_ok() {
            self.toast_height = Some(height);
        } else {
            // 事件回调里窗口正被 update 占用，直接贴合只会得到「window not found」。
            // 推到本帧之后：窗口回到 map 里再算高度、再 resize。
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |center, cx| center.fit_toast_window(cx));
            });
        }
    }

    /// 到点再贴合一次。截止时刻对不上说明期间又排过一轮（又收了一张，
    /// 或窗口已经长高把这次收缩取消了），这次就什么都不做。
    fn schedule_shrink_release(&self, until: Instant, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_SHRINK_HOLD).await;
            let _ = this.update(cx, |center, cx| {
                let matches = center
                    .toast_shrink
                    .as_ref()
                    .is_some_and(|hold| hold.until == until);
                if !matches {
                    return;
                }
                // 定时器可能略早于截止时刻。先把截止拨到现在，这次贴合才会落地，
                // 而不是看见「还没到点」就再按住一轮。
                if let Some(hold) = center.toast_shrink.as_mut() {
                    hold.until = cx.background_executor().now();
                }
                center.fit_toast_window(cx);
            });
        })
        .detach();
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

/// 阻塞卡变成稍后倒计时：还在屏上，只是不再占死屏幕。
fn demote_live(card: &mut LiveCard, now: Instant, timing: DwellTiming) {
    let has_actions = !card.item.actions.is_empty();
    card.policy = card.policy.demoted_to_snooze(has_actions, timing);
    card.remaining = card.policy.budget;
    card.deadline = None;
    card.hold_until = card
        .policy
        .hold_release_after
        .map(|duration| now + duration);
    card.age_out_at = None;
}

/// 脚本宿主。没有桥时（测试还没挂上）push 拒绝、clear 丢掉，回填本身不受影响。
struct BridgeHost {
    bridge: Option<Bridge>,
}

impl ScriptHost for BridgeHost {
    fn push(&mut self, fields: Value) -> String {
        let Some(bridge) = &self.bridge else {
            return "rejected: 通知中心不可用".into();
        };
        let bytes = match serde_json::to_vec(&fields) {
            Ok(bytes) => bytes,
            Err(_) => return "rejected: 请求体不是合法 JSON".into(),
        };
        match crate::validator::validate(&bytes) {
            Ok(mut item) => {
                item.script = None;
                // 没应答时不能说成 withheld：脚本会以为“静默拦下了”。
                match bridge.deliver(item) {
                    Some(outcome) => outcome.label().to_owned(),
                    None => "rejected: 通知中心不可用".into(),
                }
            }
            Err((_, error)) => format!(
                "rejected: {}",
                error["error"].as_str().unwrap_or("非法推送")
            ),
        }
    }

    fn clear(&mut self, group: Option<String>) {
        let Some(bridge) = &self.bridge else {
            return;
        };
        bridge.send(Command::Clear(crate::validator::norm_group(
            group.as_deref(),
        )));
    }
}

/// QuickJS 会堵住调用它的那条线程。
/// `spawn_dedicated` 在生产环境单独开一条线程，不占 GPUI 后台池；
/// 测试调度器则在自己的循环里跑完，`run_until_parked` 能看见结果。
fn spawn_script(
    cx: &mut Context<NotificationCenter>,
    job: impl FnOnce() -> ScriptOutput + Send + 'static,
) -> Task<ScriptOutput> {
    cx.background_executor()
        .scheduler_executor()
        .spawn_dedicated(move |_| async move { job() })
}

fn failed_script_card(original: &CardPayload, error: &str, logs: &[String]) -> CardPayload {
    let mut item = original.clone();
    item.script = None;
    item.body_markdown = script::failure_markdown(error, logs);
    item
}

fn toast_screen_limit(window: &Window, cx: &App, margin: f32) -> f32 {
    let height = window
        .display(cx)
        .or_else(|| cx.primary_display())
        .map(|display| f32::from(display.visible_bounds().size.height))
        .unwrap_or(900.0);
    (height - margin * 2.0).max(TOAST_HIDDEN_H)
}

/// callback 的请求体。用户在下拉列表里挑的那一项跟着决策一起送回去——
/// 发送方要知道自己被批准的是哪一项。没挑过就没有 `option` 这个键。
pub fn callback_body(
    action: &NotificationAction,
    notification_id: Uuid,
    comment: Option<String>,
    option: Option<&ActionOption>,
) -> Value {
    let mut body = json!({
        "label": action.label,
        "notificationID": notification_id.to_string(),
        "decidedAt": ack_store::now_epoch(),
    });
    if let Some(comment) = comment {
        body["comment"] = Value::String(comment);
    }
    if let Some(option) = option {
        body["option"] = json!({"label": option.label, "value": option.value});
    }
    body
}

/// 系统外观变了，或者启动时：跟随系统的主题先同步，再把配置盖上去。
/// 固定 light/dark 时不跟系统走，否则下一次外观通知会把自定义颜色冲掉。
pub fn refresh_appearance(config: &Config, window: Option<&mut Window>, cx: &mut App) {
    if config.theme.mode.follows_system() {
        Theme::sync_system_appearance(window, cx);
    }
    apply_theme_settings(config, cx);
}

/// 把配置里的锚点、宽度和主题覆盖写进 gpui-kit。颜色在切 mode 之后的另一次 update 里改，
/// 同一次改会被该模式的注册主题盖掉。
pub fn apply_theme_settings(config: &Config, cx: &mut App) {
    if let Some(mode) = forced_theme_mode(config.theme.mode) {
        Theme::update(cx, |theme| theme.mode = mode);
    }
    Theme::update(cx, |theme| {
        overlay_theme(&config.theme, theme);
        let inset = config.toast.corner_clearance(f32::from(theme.radius_lg));
        theme.notification.placement = toast_anchor(config.position);
        theme.notification.margins = gpui_kit::component::Edges {
            top: px(inset),
            ..gpui_kit::component::Edges::all(px(0.))
        };
        theme.notification.width = px(config.toast.width);
        // 只画可见的那一叠：折叠堆露出的就是 `VISIBLE_STACK` 张，
        // 再多的每帧都要排版、测高、刷新——推送一多界面就卡死。
        theme.notification.max_items = VISIBLE_STACK;
    });
}

fn forced_theme_mode(mode: ThemeAppearance) -> Option<ThemeMode> {
    match mode {
        ThemeAppearance::System => None,
        ThemeAppearance::Light => Some(ThemeMode::Light),
        ThemeAppearance::Dark => Some(ThemeMode::Dark),
    }
}

fn toast_anchor(position: crate::config::ToastPosition) -> Anchor {
    match position {
        crate::config::ToastPosition::TopRight => Anchor::TopRight,
        crate::config::ToastPosition::TopCenter => Anchor::TopCenter,
        crate::config::ToastPosition::TopLeft => Anchor::TopLeft,
        crate::config::ToastPosition::BottomRight => Anchor::BottomRight,
        crate::config::ToastPosition::BottomLeft => Anchor::BottomLeft,
        crate::config::ToastPosition::BottomCenter => Anchor::BottomCenter,
    }
}

fn overlay_theme(settings: &ThemeSettings, theme: &mut Theme) {
    if let Some(family) = settings.font_family.as_deref() {
        theme.font_family = family.into();
    }
    if let Some(size) = settings.font_size {
        theme.font_size = px(size);
    }
    if let Some(radius) = settings.radius {
        theme.radius = px(radius);
    }
    if let Some(radius_lg) = settings.radius_lg {
        theme.radius_lg = px(radius_lg);
    }
    paint(&mut theme.colors.background, &settings.colors.background);
    paint(&mut theme.colors.foreground, &settings.colors.foreground);
    paint(&mut theme.colors.primary, &settings.colors.primary);
    paint(
        &mut theme.colors.primary_foreground,
        &settings.colors.primary_foreground,
    );
    paint(&mut theme.colors.popover, &settings.colors.popover);
    paint(
        &mut theme.colors.popover_foreground,
        &settings.colors.popover_foreground,
    );
    paint(&mut theme.colors.muted, &settings.colors.muted);
    paint(
        &mut theme.colors.muted_foreground,
        &settings.colors.muted_foreground,
    );
    paint(&mut theme.colors.border, &settings.colors.border);
    paint(&mut theme.colors.danger, &settings.colors.danger);
    paint(
        &mut theme.colors.danger_foreground,
        &settings.colors.danger_foreground,
    );
    paint(&mut theme.colors.info, &settings.colors.info);
    paint(
        &mut theme.colors.info_foreground,
        &settings.colors.info_foreground,
    );
    paint(&mut theme.colors.success, &settings.colors.success);
    paint(
        &mut theme.colors.success_foreground,
        &settings.colors.success_foreground,
    );
    paint(&mut theme.colors.warning, &settings.colors.warning);
    paint(
        &mut theme.colors.warning_foreground,
        &settings.colors.warning_foreground,
    );
}

fn paint(slot: &mut Hsla, raw: &Option<String>) {
    let Some(raw) = raw.as_deref().map(str::trim).filter(|raw| !raw.is_empty()) else {
        return;
    };
    match gpui_kit::component::try_parse_color(raw) {
        Ok(color) => *slot = color,
        Err(err) => eprintln!("[theme] 忽略无法解析的颜色 {raw}: {err}"),
    }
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
        center_with_path(cx).0
    }

    /// 同上，但把设置文件路径也交出来：落盘测试要检查它。
    fn center_with_path(cx: &mut TestAppContext) -> (Entity<NotificationCenter>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        let entity = cx.update(|cx| {
            // 主题要按组件库的注册主题来：`Theme::default()` 的深色主题是个
            // 空壳，切到 dark 时会被注册主题的 mode 冲回 light。
            gpui_kit::init(cx);
            let config = Config {
                http_enabled: false,
                socket_enabled: false,
                ..Config::default()
            };
            let store = NotificationHistoryStore::new(dir.join("history.json"));
            let scripts = Arc::new(crate::script::ScriptEngine::new(dir.join("scripts")));
            cx.new(|cx| {
                NotificationCenter::new(
                    cx,
                    config,
                    Arc::new(Hub::new()),
                    store,
                    settings_path.clone(),
                    scripts,
                )
            })
        });
        (entity, settings_path)
    }

    fn item(title: &str) -> CardPayload {
        CardPayload::minimal(title)
    }

    #[::core::prelude::v1::test]
    fn layered_height_hugs_the_visible_pile_and_caps_at_screen() {
        let toast = crate::config::ToastSettings::default();
        assert_eq!(
            NotificationCenter::fitted_toast_height(&[], 900.0, &toast, 8.0),
            TOAST_HIDDEN_H
        );
        // 三张 54：两条 peek + 一张卡高 + 上沿 12 + 阴影 16。
        let three = [54.0, 54.0, 54.0];
        assert_eq!(
            NotificationCenter::fitted_toast_height(&three, 900.0, &toast, 8.0),
            14.0 * 2.0 + 54.0 + 12.0 + 16.0
        );
        // 第四张藏在堆里，窗口不长高。藏起来的高卡同样不算。
        let four = [54.0, 54.0, 54.0, 54.0];
        assert_eq!(
            NotificationCenter::fitted_toast_height(&four, 900.0, &toast, 8.0),
            NotificationCenter::fitted_toast_height(&three, 900.0, &toast, 8.0)
        );
        let hidden_tall = [200.0, 54.0, 54.0, 54.0];
        assert_eq!(
            NotificationCenter::fitted_toast_height(&hidden_tall, 900.0, &toast, 8.0),
            NotificationCenter::fitted_toast_height(&three, 900.0, &toast, 8.0)
        );
        let tall = [100.0, 100.0, 100.0];
        assert_eq!(
            NotificationCenter::fitted_toast_height(&tall, 120.0, &toast, 8.0),
            120.0,
            "超过屏幕就封顶"
        );
    }

    #[::core::prelude::v1::test]
    fn shrink_hold_keeps_the_tall_window_until_the_deadline() {
        let now = Instant::now();
        let mut hold = None;
        let fresh = resolve_layered_height(None, &mut hold, 110.0, now);
        assert_eq!(fresh.height, 110.0);
        assert!(fresh.arm.is_none(), "第一帧没有旧高度，直接用目标");
        assert!(hold.is_none());

        let first = resolve_layered_height(Some(110.0), &mut hold, 96.0, now);
        assert_eq!(first.height, 110.0);
        assert_eq!(first.arm, Some(now + TOAST_SHRINK_HOLD));

        let early = resolve_layered_height(
            Some(110.0),
            &mut hold,
            96.0,
            now + Duration::from_millis(400),
        );
        assert_eq!(early.height, 110.0);
        assert!(early.arm.is_none(), "同一目标不能把截止时间往后推");

        let again = resolve_layered_height(
            Some(110.0),
            &mut hold,
            82.0,
            now + Duration::from_millis(400),
        );
        assert_eq!(again.height, 110.0, "再收一张仍保持更高的那一档");
        assert_eq!(
            again.arm,
            Some(now + Duration::from_millis(400) + TOAST_SHRINK_HOLD)
        );

        let grown = resolve_layered_height(
            Some(110.0),
            &mut hold,
            140.0,
            now + Duration::from_millis(500),
        );
        assert_eq!(grown.height, 140.0, "长高立刻生效");
        assert!(grown.arm.is_none());
        assert!(hold.is_none(), "长高取消尚未落地的收缩");

        let armed = resolve_layered_height(Some(140.0), &mut hold, 110.0, now);
        assert_eq!(armed.height, 140.0);
        let due = now + TOAST_SHRINK_HOLD;
        let landed = resolve_layered_height(Some(140.0), &mut hold, 110.0, due);
        assert_eq!(landed.height, 110.0, "到点必须落地");
        assert!(landed.arm.is_none(), "到点不能再按住一轮");
        assert!(hold.is_none());
    }

    #[gpui_kit::test]
    fn settings_theme_overrides_written_fields_only(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            let before = Theme::global(cx).foreground;
            let danger_before = Theme::global(cx).danger;
            let mut config = Config::default();
            config.theme.colors.popover = Some("#112233".into());
            config.theme.colors.danger = Some("not-a-color".into());
            config.toast.width = 420.0;
            apply_theme_settings(&config, cx);
            let theme = Theme::global(cx);
            assert_eq!(theme.foreground, before, "没写的颜色不能被缺省主题换掉");
            assert_eq!(
                theme.danger, danger_before,
                "非法颜色必须忽略，不能把原色冲掉"
            );
            assert_eq!(
                theme.popover,
                gpui_kit::component::try_parse_color("#112233").unwrap()
            );
            assert_eq!(theme.notification.width, px(420.0));
            assert_eq!(theme.notification.margins.top, px(12.0));

            config.theme.mode = crate::config::ThemeAppearance::Dark;
            config.theme.radius_lg = Some(20.0);
            config.theme.colors.background = Some("#010203".into());
            apply_theme_settings(&config, cx);
            let theme = Theme::global(cx);
            assert!(
                theme.is_dark(),
                "显式 dark 不能被注册主题的默认 mode 冲回 light"
            );
            assert_eq!(theme.radius_lg, px(20.0));
            assert_eq!(
                theme.background,
                gpui_kit::component::try_parse_color("#010203").unwrap()
            );
            assert_eq!(
                theme.notification.margins.top,
                px(24.0),
                "圆角变大后上沿留白要跟着抬，否则上圆角又被裁掉"
            );
        });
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
            assert!(center.history()[0].withheld, "静默拦下的卡片要标成未上屏");
            let until = center.silenced_until_epoch(now).unwrap();
            assert!(until > now_secs() + 29.0 * 60.0);
            center.set_silence(None, cx);
            assert!(!center.is_silenced(now));
        });
    }

    #[gpui_kit::test]
    fn native_field_overrides_the_mirror_setting(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

    #[gpui_kit::test]
    fn script_push_lands_first_then_the_return_value_overwrites_it(cx: &mut TestAppContext) {
        let (center, settings_path) = center_with_path(cx);
        let scripts = settings_path.parent().unwrap().join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join("fill.js"),
            r#"console.log("ran"); return { title: "完成", body: input.body + "!" };"#,
        )
        .unwrap();
        std::fs::write(scripts.join("boom.js"), r#"throw new Error("爆炸");"#).unwrap();
        std::fs::write(scripts.join("hook.js"), r#"return { ok: true };"#).unwrap();

        center.update(cx, |center, cx| {
            let mut scripted = item("待定");
            scripted.script = Some("fill".into());
            scripted.body_markdown = "原文".into();
            scripted.group = Some("ci".into());
            scripted.click_url = Some("https://old.example".into());
            assert_eq!(center.deliver(scripted, cx), PushOutcome::Displayed);
            let stored = &center.history()[0];
            assert_eq!(stored.title, "待定", "回填完成前先落地发送方的标题");
            assert!(stored.script.is_none());
            assert_eq!(stored.group.as_deref(), Some("ci"));
        });
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            let stored = &center.history()[0];
            assert_eq!(stored.title, "完成");
            assert_eq!(stored.body_markdown, "原文!");
            assert!(stored.click_url.is_none(), "返回对象没带 clickUrl 就要清掉");
            assert_eq!(stored.group.as_deref(), Some("ci"));

            let mut missing = item("等脚本");
            missing.script = Some("nope".into());
            missing.body_markdown = "会丢掉".into();
            center.deliver(missing, cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            let failed = center
                .history()
                .iter()
                .find(|card| card.title == "等脚本")
                .unwrap();
            assert!(failed.body_markdown.starts_with("⚠️ 脚本失败："));
            assert!(failed.body_markdown.contains("找不到脚本"));
            assert!(!failed.body_markdown.contains("会丢掉"));

            let mut hooked = item("按钮");
            hooked.actions.push(crate::model::NotificationAction {
                label: "跑".into(),
                kind: crate::model::ActionKind::Script {
                    name: "hook".into(),
                    args: Some(serde_json::json!({"k": 1})),
                },
                wants_comment: false,
                options: Vec::new(),
            });
            center.deliver(hooked, cx);
            let id = center.history().last().unwrap().id;
            center.perform_action(id, 0, None, None, cx);
            assert!(!center.is_live(id), "点了脚本动作，卡片先退役");
        });
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            assert!(
                !center
                    .history()
                    .iter()
                    .any(|card| card.title == "脚本未执行"),
                "钩子成功不再推诊断卡"
            );
            let mut bad = item("坏按钮");
            bad.actions.push(crate::model::NotificationAction {
                label: "炸".into(),
                kind: crate::model::ActionKind::Script {
                    name: "boom".into(),
                    args: None,
                },
                wants_comment: false,
                options: Vec::new(),
            });
            center.deliver(bad, cx);
            let id = center.history().last().unwrap().id;
            center.perform_action(id, 0, None, None, cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            let diagnostic = center
                .history()
                .iter()
                .find(|card| card.title == "脚本未执行")
                .expect("钩子失败要出声");
            assert!(diagnostic.body_markdown.contains("爆炸"));
            assert!(diagnostic.body_markdown.contains("`boom`"));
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
            assert_eq!(
                crate::history_view::replacement_label(center.history()[0].occurrences).as_deref(),
                Some("已顶替 1 条")
            );
        });
    }

    #[gpui_kit::test]
    fn blank_group_keeps_both_cards(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut first = item("a");
            first.group = Some("   ".into());
            center.deliver(first, cx);
            let mut second = item("b");
            second.group = Some(String::new());
            center.deliver(second, cx);
            assert_eq!(center.history().len(), 2);
            assert!(center.history().iter().all(|card| {
                crate::history_view::replacement_label(card.occurrences).is_none()
            }));
        });
    }

    #[gpui_kit::test]
    fn sender_cannot_mark_a_card_withheld(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut spoofed = item("spoof");
            spoofed.withheld = true;
            assert_eq!(center.deliver(spoofed, cx), PushOutcome::Displayed);
            assert!(!center.history()[0].withheld);
            assert_eq!(center.live().len(), 1);
        });
    }

    #[gpui_kit::test]
    fn group_silence_withholds_only_that_group(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

            let now = cx.background_executor().now();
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
            assert!(
                center
                    .status(cx.background_executor().now())
                    .group_silence
                    .is_empty()
            );

            center.set_silence(Some(10.0), cx);
            assert_eq!(center.deliver(item("any"), cx), PushOutcome::Withheld);
            assert!(center.history().last().unwrap().withheld);
        });
    }

    #[gpui_kit::test]
    fn snooze_demotes_a_blocking_card_and_leaves_history(cx: &mut TestAppContext) {
        let center = center(cx);
        let id = center.update(cx, |center, cx| {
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
        cx.background_executor
            .advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert_eq!(center.live().len(), 1, "10 秒走不完 5 分钟预算");
            assert_eq!(center.live()[0].item.id, id);
        });
        cx.background_executor
            .advance_clock(Duration::from_secs(300));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(center.live().is_empty(), "稍后预算结束就离屏");
            assert_eq!(center.history().len(), 1, "离屏不删历史");
            assert_eq!(center.history()[0].id, id);
        });
    }

    #[gpui_kit::test]
    fn snooze_does_not_fire_the_sender_action(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut crit = item("crit");
            crit.urgency = Urgency::Critical;
            crit.actions = vec![NotificationAction {
                label: "ok".into(),
                kind: ActionKind::Url {
                    url: "https://x.example".into(),
                },
                wants_comment: false,
                options: Vec::new(),
            }];
            center.deliver(crit, cx);
            let id = center.live()[0].item.id;
            center.snooze(id, cx);
            assert!(center.live()[0].hold_until.is_some());
            assert_eq!(center.history().len(), 1, "稍后不是一次动作");
            assert_eq!(center.history()[0].title, "crit");
        });
    }

    #[gpui_kit::test]
    fn snooze_leaves_a_normal_card_on_its_own_budget(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            center.deliver(item("plain"), cx);
            let id = center.live()[0].item.id;
            let remaining = center.live()[0].remaining;
            center.snooze(id, cx);
            assert_eq!(center.live()[0].remaining, remaining);
            assert_eq!(center.history().len(), 1);
        });
    }

    #[gpui_kit::test]
    fn fourth_card_stays_on_screen_and_in_history(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

    /// 可见堆只画最新 `VISIBLE_STACK` 张：更旧的卡不占渲染预算。
    ///
    /// 队列本身不截断（卡片留在历史里），但每帧要排版的只有那一叠。
    #[gpui_kit::test]
    fn only_the_visible_stack_is_measured(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            for index in 0..6 {
                center.deliver(item(&format!("t{index}")), cx);
            }
            assert_eq!(center.live().len(), 6, "队列不按张数截断");
            assert_eq!(
                center.pending_card_heights().len(),
                VISIBLE_STACK,
                "只有可见的那一叠参与高度计算"
            );
        });
    }

    /// 回填改内容不改变队列顺序：重推的那一段要按时间顺序回去，
    /// 否则旧卡会冒到堆顶。
    #[gpui_kit::test]
    fn rewrite_keeps_the_queue_order(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
                options: Vec::new(),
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

    #[gpui_kit::test]
    fn remove_history_retires_a_live_card(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            center.deliver(item("live"), cx);
            let id = center.history()[0].id;
            center.handle_command(Command::RemoveHistory(vec![id]), cx);
            assert!(center.live().is_empty(), "删历史要把屏上的横幅一起收掉");
            assert!(center.history().is_empty());
            center.handle_command(Command::RemoveHistory(vec![id]), cx);
            center.handle_command(Command::RemoveHistory(vec![]), cx);
        });
    }

    #[gpui_kit::test]
    fn mark_read_leaves_the_card_up_and_does_not_open_its_url(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

    #[gpui_kit::test]
    fn set_config_applies_at_once_and_persists_after_debounce(cx: &mut TestAppContext) {
        let (center, settings_path) = center_with_path(cx);
        center.update(cx, |center, cx| {
            let mut config = center.config.clone();
            config.dwell_seconds = 12.0;
            config.theme.mode = crate::config::ThemeAppearance::Dark;
            center.set_config(config, cx);
            assert_eq!(center.config.dwell_seconds, 12.0, "配置当场生效");
            assert_eq!(center.timing.dwell, Duration::from_secs(12), "计时跟着换");
            assert!(Theme::global(cx).is_dark(), "主题当场切换，不用重启");
        });
        // 防抖 300ms 之后才落盘。
        cx.background_executor
            .advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.config_save_state(), &ConfigSaveState::Saved);
        });
        let bytes = std::fs::read(&settings_path).unwrap();
        let saved: Config = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved.dwell_seconds, 12.0);
        assert_eq!(saved.theme.mode, crate::config::ThemeAppearance::Dark);
    }

    #[gpui_kit::test]
    fn set_config_pulls_out_of_range_values(cx: &mut TestAppContext) {
        let (center, _) = center_with_path(cx);
        center.update(cx, |center, cx| {
            let mut config = center.config.clone();
            config.toast.width = 20.0;
            config.dwell_seconds = 9999.0;
            center.set_config(config, cx);
            assert_eq!(center.config.toast.width, 160.0, "越界值被收回");
            assert_eq!(center.config.dwell_seconds, 60.0);
        });
    }

    #[gpui_kit::test]
    fn history_window_resize_is_pending_only_when_its_size_changed(cx: &mut TestAppContext) {
        let (center, _) = center_with_path(cx);
        center.update(cx, |center, cx| {
            let mut config = center.config.clone();
            config.dwell_seconds = 9.0;
            center.set_config(config, cx);
            assert!(
                !center.take_history_window_resize(),
                "改别的设置不该动历史面板的窗口大小"
            );
            let mut config = center.config.clone();
            config.history_window.width = 500.0;
            center.set_config(config, cx);
            assert!(
                center.take_history_window_resize(),
                "尺寸变了要重新贴合一次"
            );
            assert!(!center.take_history_window_resize(), "标记只取一次");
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
        };
        let id = Uuid::new_v4();
        let plain = callback_body(&action, id, None, None);
        assert_eq!(plain["label"], "部署");
        assert!(plain.get("option").is_none(), "没挑过就没有 option");

        let option = ActionOption {
            label: "生产".into(),
            value: "prod".into(),
        };
        let chosen = callback_body(&action, id, Some("走灰度".into()), Some(&option));
        assert_eq!(chosen["option"]["label"], "生产");
        assert_eq!(chosen["option"]["value"], "prod");
        assert_eq!(chosen["comment"], "走灰度");
        assert_eq!(chosen["notificationID"], id.to_string());
    }

    /// 用户在下拉列表里挑一项：要批注的动作先开批注框，选项跟着草稿走。
    #[gpui_kit::test]
    fn selecting_an_option_keeps_it_with_the_comment_draft(cx: &mut TestAppContext) {
        struct Blank;

        impl Render for Blank {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                div()
            }
        }

        let (center, _) = center_with_path(cx);
        let mut card_item = item("选一个");
        card_item.actions = vec![NotificationAction {
            label: "部署".into(),
            kind: ActionKind::Callback {
                url: "https://c.example/deploy".into(),
            },
            wants_comment: true,
            options: vec![ActionOption {
                label: "生产".into(),
                value: "prod".into(),
            }],
        }];
        let card = card_item.id;
        center.update(cx, |center, cx| center.deliver(card_item, cx));
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_window, cx| {
                cx.new(|_cx| Blank)
            })
            .expect("open window")
        });
        cx.update_window(handle, |_, window, cx| {
            let option = ActionOption {
                label: "生产".into(),
                value: "prod".into(),
            };
            center.update(cx, |center, cx| {
                center.select_option(card, 0, option, window, cx);
            });
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            let chosen = center
                .comment_option_for(card)
                .expect("选项要跟着批注草稿走");
            assert_eq!(chosen.value, "prod");
            assert!(center.comment_input_for(card).is_some(), "批注框开着");
        });
    }

    /// 横幅卡片里的下拉：菜单要真能打开，而且不能被横幅窗口裁掉。
    #[gpui_kit::test]
    fn toast_option_menu_opens_inside_the_window(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let (center, _) = center_with_path(cx);
        let mut card_item = item("选一个");
        card_item.actions = vec![NotificationAction {
            label: "部署".into(),
            kind: ActionKind::Callback {
                url: "https://c.example/deploy".into(),
            },
            wants_comment: false,
            options: vec![
                ActionOption {
                    label: "预发".into(),
                    value: "staging".into(),
                },
                ActionOption {
                    label: "生产".into(),
                    value: "prod".into(),
                },
            ],
        }];
        center.update(cx, |center, cx| center.deliver(card_item, cx));

        let weak = center.downgrade();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(
                crate::toast::toast_window_options(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(382.), px(2.)),
                }),
                cx,
                move |window, cx| cx.new(|cx| crate::toast::ToastRoot::new(weak, window, cx)),
            )
            .expect("open toast window")
        });
        center.update(cx, |center, cx| center.attach_toast_window(handle, cx));

        // 横幅卡片入场动画期间是隐藏的：把时钟推过入场时长。
        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();

        let card_height = cx
            .update_window(handle, |_, window, cx| {
                // 平台窗口改了尺寸要通知一次，窗口才知道自己的可视区变了。
                window.bounds_changed(cx);
                window.render_frame(cx);
                window.viewport_size().height
            })
            .expect("window closed");
        cx.update_window(handle, |_, window, cx| {
            // 平台窗口改了尺寸要通知一次，窗口才知道自己的可视区变了。
            window.bounds_changed(cx);
            window.render_frame(cx);
            window.click(ElementId::NamedInteger("option".into(), 0), cx);
        })
        .expect("window closed");

        // 菜单展开后的贴合是延后做的（事件回调里窗口正被占用），所以另起一轮。
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            let items = window.find_all_by_label("生产");
            assert_eq!(items.len(), 1, "菜单要打开");
            assert!(
                window.viewport_size().height > card_height,
                "菜单展开时横幅窗口要长高，否则菜单被窗口裁掉：{} → {}",
                card_height,
                window.viewport_size().height
            );
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert_eq!(center.live().len(), 1, "开菜单不该把卡片点掉");
        });
    }

    /// 横幅上的「静音此组」走同一条 60 分钟租约，不收掉这张卡，没有分组的卡不出现这个按钮。
    #[gpui_kit::test]
    fn toast_group_silence_keeps_the_card_and_the_lease(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let (center, _) = center_with_path(cx);
        let (grouped, plain) = center.update(cx, |center, cx| {
            let plain = item("plain");
            let plain_id = plain.id;
            center.deliver(plain, cx);
            let mut grouped = item("grouped");
            grouped.group = Some("ci".into());
            let grouped_id = grouped.id;
            center.deliver(grouped, cx);
            (grouped_id, plain_id)
        });
        let weak = center.downgrade();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(
                crate::toast::toast_window_options(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(382.), px(2.)),
                }),
                cx,
                move |window, cx| cx.new(|cx| crate::toast::ToastRoot::new(weak, window, cx)),
            )
            .expect("open toast window")
        });
        center.update(cx, |center, cx| center.attach_toast_window(handle, cx));
        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!("toast-silence-{grouped}")))
                    .is_some(),
                "有分组的横幅有静音按钮"
            );
            assert!(
                window
                    .try_find(SharedString::from(format!("toast-silence-{plain}")))
                    .is_none(),
                "没有分组的横幅不出现静音按钮"
            );
            window.click(SharedString::from(format!("toast-silence-{grouped}")), cx);
        })
        .expect("window closed");
        cx.run_until_parked();

        center.update(cx, |center, cx| {
            assert!(
                center.live().iter().any(|card| card.item.id == grouped),
                "静音不收掉正在显示的卡片"
            );
            assert_eq!(center.live().len(), 2, "另一张没有分组的卡片还在");
            assert!(!center.read_ids().contains(&grouped), "静音按钮不是点卡片");
            let now = cx.background_executor().now();
            assert!(center.is_group_silenced("ci", now));
            let remaining = center.status(now).group_silence[0].until - crate::model::now_secs();
            assert!(
                (59.0 * 60.0..61.0 * 60.0).contains(&remaining),
                "横幅上的静音是 60 分钟租约，还剩 {remaining} 秒"
            );
        });
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert_eq!(
                window.find_all_by_label("解除此组").len(),
                1,
                "同一条租约，按钮改成解除"
            );
            window.click(SharedString::from(format!("toast-silence-{grouped}")), cx);
        })
        .expect("window closed");
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            assert!(!center.is_group_silenced("ci", cx.background_executor().now()));
            assert!(
                center.live().iter().any(|card| card.item.id == grouped),
                "解除静音也不收掉这张卡"
            );
        });
    }

    #[gpui_kit::test]
    fn clear_history_confirms_and_mark_read_does_not(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let (center, _) = center_with_path(cx);
        center.update(cx, |center, cx| {
            center.deliver(item("a"), cx);
            center.deliver(item("b"), cx);
        });
        let for_window = center.clone();
        let (handle, view) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window.clone(), window, cx))
            })
            .expect("open history window")
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("mark-all-read", cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert_eq!(center.unread_count(), 0, "全部已读是一击");
            assert_eq!(center.history().len(), 2, "已读不删历史");
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("clear-history", cx);
            window.render_frame(cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert_eq!(center.history().len(), 2, "第一次点清除不清空");
        });

        // 窗口根视图是 Root。再次前置走 open_window 交回来的 HistoryView 实体。
        view.update(cx, |view, cx| view.disarm_clear(cx));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("clear-history", cx);
            window.render_frame(cx);
            window.click("cancel-clear", cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert_eq!(center.history().len(), 2, "取消不清空");
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("clear-history", cx);
            window.render_frame(cx);
            window.click("confirm-clear", cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert!(center.history().is_empty(), "确认后才清空");
        });
    }

    #[gpui_kit::test]
    fn history_list_filters_and_deletes_the_selection(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let center = center(cx);
        let (keep, drop_id) = center.update(cx, |center, cx| {
            center.deliver(item("留下"), cx);
            let keep = center.history()[0].id;
            center.deliver(item("删掉"), cx);
            let drop_id = center.history()[1].id;
            center.handle_command(Command::MarkRead(vec![keep]), cx);
            (keep, drop_id)
        });
        let for_window = center.clone();
        let handle = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window.clone(), window, cx))
            })
            .expect("open history window")
            .0
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("filter-unread", cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!("select-{keep}")))
                    .is_none(),
                "已读行离开未读筛选"
            );
            assert!(
                window
                    .try_find(SharedString::from(format!("select-{drop_id}")))
                    .is_some(),
                "未读行还在"
            );
            window.click(SharedString::from(format!("select-{drop_id}")), cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert!(
                !center.read_ids().contains(&drop_id),
                "勾选不是打开，也不标已读"
            );
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("delete-selected", cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert_eq!(center.history().len(), 1);
            assert_eq!(center.history()[0].id, keep);
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("filter-all", cx);
            window.render_frame(cx);
            window.click(SharedString::from(format!("mark-unread-{keep}")), cx);
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert!(!center.read_ids().contains(&keep), "行内按钮把已读改回来");
        });
    }

    /// 历史面板里带选项的动作渲染成下拉，菜单要能打开。
    #[gpui_kit::test]
    fn history_option_action_renders_a_dropdown(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let (center, _) = center_with_path(cx);
        let mut card_item = item("选一个");
        card_item.actions = vec![NotificationAction {
            label: "部署".into(),
            kind: ActionKind::Callback {
                url: "https://c.example/deploy".into(),
            },
            wants_comment: false,
            options: vec![ActionOption {
                label: "预发".into(),
                value: "staging".into(),
            }],
        }];
        center.update(cx, |center, cx| center.deliver(card_item, cx));

        let for_window = center.clone();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window.clone(), window, cx))
            })
            .expect("open history window")
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(ElementId::NamedInteger("option".into(), 0), cx);
            window.render_frame(cx);
            let items = window.find_all_by_label("预发");
            assert_eq!(items.len(), 1, "下拉要打开");
        })
        .expect("window closed");
    }

    /// 历史面板的键：光标在可见列表上移动，搜索框有焦点时不接管。
    #[gpui_kit::test]
    fn history_keys_move_the_cursor_and_leave_search_alone(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let center = center(cx);
        let (older, middle, newer) = center.update(cx, |center, cx| {
            center.deliver(item("older"), cx);
            let older = center.history()[0].id;
            center.deliver(item("middle"), cx);
            let middle = center.history()[1].id;
            center.deliver(item("newer"), cx);
            let newer = center.history()[2].id;
            (older, middle, newer)
        });
        let for_window = center.clone();
        let (handle, view) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window.clone(), window, cx))
            })
            .expect("open history window")
        });
        let cursor = |id: Uuid| SharedString::from(format!("history-cursor-{id}"));

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find(cursor(newer)).is_some(),
                "打开后光标在最新一行"
            );
            assert!(window.try_find(cursor(middle)).is_none());
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "down");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find(cursor(middle)).is_some(),
                "下键到更旧的一行"
            );
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "up home");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(cursor(newer)).is_some(), "Home 回到最新");
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "cmd-down");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find(cursor(newer)).is_some(),
                "带修饰键的方向键不移动光标"
            );
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "end");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(cursor(older)).is_some(), "End 到最旧");
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "home down");
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |view, cx| view.focus_search(window, cx));
            window.render_frame(cx);
        })
        .expect("window closed");
        cx.simulate_keystrokes(handle, "down");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find(cursor(middle)).is_some(),
                "搜索框有焦点时下键不移动光标"
            );
        })
        .expect("window closed");
    }

    /// 回车等于点当前行。Delete 删勾选，没有勾选就删当前行，而且不标已读。
    /// Esc 先取消清空确认，再取消勾选。
    #[gpui_kit::test]
    fn history_keys_tap_delete_and_escape(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let center = center(cx);
        let (keep, drop_id, linked) = center.update(cx, |center, cx| {
            center.deliver(item("keep"), cx);
            let keep = center.history()[0].id;
            center.deliver(item("drop"), cx);
            let drop_id = center.history()[1].id;
            let mut linked_item = item("linked");
            linked_item.click_url = Some("https://example.test/row".into());
            center.deliver(linked_item, cx);
            let linked = center.history()[2].id;
            (keep, drop_id, linked)
        });
        let for_window = center.clone();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window.clone(), window, cx))
            })
            .expect("open history window")
        });

        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .expect("window closed");
        cx.simulate_keystrokes(handle, "enter");
        center.update(cx, |center, _| {
            assert!(center.read_ids().contains(&linked), "回车等于点这一行");
            assert!(!center.read_ids().contains(&drop_id));
            assert_eq!(center.history().len(), 3, "点一行不删历史");
            assert_eq!(center.live().len(), 3, "点一行不收横幅");
        });
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://example.test/row"),
            "回车打开当前行的链接"
        );

        cx.simulate_keystrokes(handle, "down backspace home");
        center.update(cx, |center, _| {
            assert!(
                center.history().iter().all(|item| item.id != drop_id),
                "没有勾选时删除当前行"
            );
            assert!(!center.read_ids().contains(&drop_id), "删除不标已读");
            assert!(
                center.live().iter().all(|card| card.item.id != drop_id),
                "删掉屏上的一行要收掉横幅"
            );
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(SharedString::from(format!("select-{keep}")), cx);
            window.render_frame(cx);
            assert!(window.try_find("delete-selected").is_some());
        })
        .expect("window closed");
        cx.simulate_keystrokes(handle, "escape");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("delete-selected").is_none(), "Esc 取消勾选");
        })
        .expect("window closed");
        center.update(cx, |center, _| {
            assert_eq!(center.history().len(), 2, "取消勾选不删除");
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("clear-history", cx);
            window.render_frame(cx);
            assert!(window.try_find_by_label("确认清空").is_some());
            window.click(SharedString::from(format!("select-{keep}")), cx);
        })
        .expect("window closed");
        cx.simulate_keystrokes(handle, "escape");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find_by_label("确认清空").is_none(),
                "Esc 先取消清空确认"
            );
            assert!(
                window.try_find("delete-selected").is_some(),
                "清空确认还在时，Esc 不清勾选"
            );
        })
        .expect("window closed");
        cx.simulate_keystrokes(handle, "backspace");
        center.update(cx, |center, _| {
            assert!(
                center.history().iter().all(|item| item.id != keep),
                "有勾选时删除勾选，不删当前行"
            );
            assert!(center.history().iter().any(|item| item.id == linked));
        });
    }

    /// 三张层叠。悬停不能把整列拉开；收掉最上面一张后，后面的只上移一条 peek，
    /// 窗口在这一格走完之前不变矮。
    #[gpui_kit::test]
    fn layered_dismiss_moves_the_cards_behind_up_one_slot(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        fn note_ys(window: &mut Window) -> Vec<f32> {
            window
                .find_all("notification")
                .iter()
                .map(|note| f32::from(note.bounds().origin.y))
                .collect()
        }

        let (center, _) = center_with_path(cx);
        let mut ids = Vec::new();
        center.update(cx, |center, cx| {
            for title in ["one", "two", "three"] {
                let card = item(title);
                ids.push(card.id);
                center.deliver(card, cx);
            }
        });
        let weak = center.downgrade();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(
                crate::toast::toast_window_options(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(420.), px(800.)),
                }),
                cx,
                move |window, cx| cx.new(|cx| crate::toast::ToastRoot::new(weak, window, cx)),
            )
            .expect("open toast window")
        });
        center.update(cx, |center, cx| center.attach_toast_window(handle, cx));

        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();

        let (settled, piled_height) = cx
            .update_window(handle, |_, window, cx| {
                window.bounds_changed(cx);
                window.render_frame(cx);
                (note_ys(window), f32::from(window.viewport_size().height))
            })
            .expect("window");
        assert_eq!(settled.len(), 3, "三张都在");
        assert!(
            piled_height < 160.0 && piled_height > 60.0,
            "窗口应贴着三层叠，而不是整列或初始的 800：{piled_height}"
        );
        let gap_1 = settled[1] - settled[0];
        let gap_2 = settled[2] - settled[1];
        assert!(
            (gap_1 - STACK_PEEK).abs() < 1.0 && (gap_2 - STACK_PEEK).abs() < 1.0,
            "层间距应是一条 peek，实际 {settled:?}"
        );
        let tail_before = settled[2];

        cx.update_window(handle, |_, window, cx| {
            window.dispatch_event(
                gpui_kit::InputEvent::to_platform_input(MouseMoveEvent {
                    position: point(px(200.), px(30.)),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
        })
        .expect("window");
        for _ in 0..8 {
            cx.background_executor
                .advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
        }
        let hovered = cx
            .update_window(handle, |_, window, cx| {
                window.bounds_changed(cx);
                window.render_frame(cx);
                note_ys(window)
            })
            .expect("window");
        assert_eq!(hovered.len(), 3);
        assert!(
            hovered[2] <= tail_before + 1.0,
            "悬停不能把后面的卡片往下拉开：{hovered:?}，原来的尾部 {tail_before}"
        );

        let front = ids[2];
        cx.update_window(handle, |_, window, cx| {
            window.remove_notification1::<ToastKind>(ElementId::Uuid(front), cx);
        })
        .expect("window");

        let mut last_ys = Vec::new();
        let mut saw_two = false;
        for _ in 0..20 {
            cx.background_executor
                .advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
            last_ys = cx
                .update_window(handle, |_, window, cx| {
                    window.bounds_changed(cx);
                    window.render_frame(cx);
                    let ys = note_ys(window);
                    if let Some(max_y) = ys.iter().copied().reduce(f32::max) {
                        assert!(
                            max_y <= tail_before + 1.0,
                            "后面的卡片往下走了：{ys:?}，原来的尾部 {tail_before}"
                        );
                    }
                    let live = center.read(cx).live().len();
                    let height = f32::from(window.viewport_size().height);
                    if live == 2 {
                        saw_two = true;
                        assert!(
                            (height - piled_height).abs() < 0.5,
                            "收起当帧窗口不能跟着变矮：{height} vs {piled_height}"
                        );
                    }
                    ys
                })
                .expect("window");
        }
        assert!(saw_two, "最上面那张应该已经离开 live");
        assert_eq!(last_ys.len(), 2, "最上面那张应该已经走了：{last_ys:?}");
        let rise = tail_before - last_ys[1];
        assert!(
            rise > 8.0 && rise < 30.0,
            "尾部应上移大约一格（{STACK_PEEK}px），实际 {rise}，位置 {last_ys:?}"
        );
        assert!(
            (last_ys[1] - last_ys[0] - STACK_PEEK).abs() < 2.0,
            "升完仍是一条 peek：{last_ys:?}"
        );
        assert!(
            (last_ys[0] - settled[0]).abs() < 3.0,
            "新的第一张应停在原来第一张的位置：{last_ys:?} vs {settled:?}"
        );

        cx.background_executor
            .advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
        let shrunk = cx
            .update_window(handle, |_, window, cx| {
                window.bounds_changed(cx);
                window.render_frame(cx);
                f32::from(window.viewport_size().height)
            })
            .expect("window");
        assert!(
            shrunk < piled_height - 8.0,
            "按住结束后窗口要收到两层的高度：{shrunk} vs {piled_height}"
        );
    }
}
