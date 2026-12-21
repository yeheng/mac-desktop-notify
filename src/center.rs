//! NotificationCenter：GPUI 主线程上的单一 actor。
//!
//! 所有入口——HTTP/WS/socket 的后台线程、横幅上的按钮、历史面板、寿命
//! 时钟——都汇入这里串行处理。actor 内部**没有阻塞 IO**：窗口操作、系统
//! 通知、打开链接、回执落盘、webhook 全是它调用的出口，测试时可以只测
//! 状态迁移。
//!
//! 三条与早先实现不同的语义（都写在这里，免得当成 bug）：
//! 1. 鼠标悬停在卡片堆上时，暂停整叠倒计时。
//!    悬停只暂停寿命，不把层叠拉开成一列：收起时后面的卡片只上移一条 peek；
//! 2. 点击横幅正文打开链接并标为已读，横幅另有收起并标为未读的入口；
//! 3. 脚本在 QuickJS 里跑，不堵 actor：推送先落地，回填和按钮钩子在后台完成。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::{
    component::{
        Theme, ThemeMode, h_flex,
        input::{InputEvent, InputState},
        v_flex,
    },
    *,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ack_store::{self, AckStore, NotificationAck};
use crate::card::{
    CommentEntry, action_row_count, action_row_width, banner_actions, group_silence_button,
    later_button, retry_button, toast_card_height, toast_copy,
};
use crate::config::{
    Config, FocusMode, SourcePolicy, SystemNotificationMode, ThemeAppearance, ThemeSettings,
};
use crate::dwell::{DwellPolicy, DwellTiming};
use crate::history::NotificationLog;
use crate::history_store::{HistoryLoadOutcome, NotificationHistoryStore};
use crate::hub::Hub;
use crate::ingress::{Gate, GateOutcome, IngressConfig, SharedConfig};
use crate::model::*;
use crate::script::{self, ScriptEngine, ScriptHost, ScriptOutput};
use crate::toast::{ToastRoot, primary_visible_bounds, toast_window_bounds, toast_window_options};
use crate::url_ingress::parse_ack;

/// 寿命与调度检查步长。横幅用当前截止时间绘制倒计时。
const TICK: Duration = Duration::from_millis(250);

/// 横幅窗口几何的运行时值在 `settings.json` 的 `toast` 里。这里只留
/// 没法配的几个：没卡时的隐藏线（gpui 没有单窗口 hide）、层叠露出的
/// 层数和一条 peek。后两者必须和组件库的 Sonner 折叠栈一致，配成别的
/// 数窗口和卡片会对不齐。
pub const TOAST_HIDDEN_H: f32 = 2.0;
/// 折叠堆最多可见的层数。
pub(crate) const VISIBLE_STACK: usize = 3;
/// 层与层之间露出的一条，与 Sonner `collapsed_peek` 一致。
const STACK_PEEK: f32 = 14.0;
/// 收起后窗口先保持原高度。一格弹簧大约 500ms 落定，这里多留一点，
/// 避免窗口先变矮把还在上升的卡片裁掉。只管堆叠收起：开窗估算到实测的
/// 修正不等它（见 `apply_toast_fit`），那一帧卡片还没显形。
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
/// rank ≥ `VISIBLE_STACK` 的卡完全藏住，不计入。
fn layered_stack_extent(card_heights: &[f32]) -> f32 {
    let count = card_heights.len();
    let mut extent = 0.0_f32;
    for (index, height) in card_heights.iter().copied().enumerate() {
        let rank = count - 1 - index;
        if rank >= VISIBLE_STACK {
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
/// 估算高度到实测高度的修正不走这里，调用方直接落地。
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
    is_ask: bool,
    pub item: CardPayload,
    pub(crate) view: Entity<crate::toast::BannerView>,
    pub policy: DwellPolicy,
    /// 暂停时冻结的剩余预算；None = 阻塞（critical）。
    pub remaining: Option<Duration>,
    /// 运行中的倒计时截止；None = 没在跑（暂停/阻塞）。
    pub deadline: Option<Instant>,
    /// 动作 hold 的释放时刻；None = 无 hold 或已释放。
    pub hold_until: Option<Instant>,
    /// critical 的老化降级时刻。
    pub age_out_at: Option<Instant>,
    /// 上屏时刻。升级转发靠它算「挂了多久」。
    pub shown_at: Instant,
    /// 已经升级转发过了（只转一次，不反复骚扰）。
    pub escalated: bool,
}

struct CommentDraft {
    card: Uuid,
    action: usize,
    expected: NotificationAction,
    title: String,
    body: String,
    /// 用户在下拉列表里挑的那一项。随批注一起送出去。
    option: Option<ActionOption>,
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl LiveCard {
    fn refresh_view(&self, cx: &mut App) {
        self.view.update(cx, |view, cx| {
            view.set_item(&self.item);
            cx.notify();
        });
    }

    fn pause_countdown(&mut self, now: Instant) {
        if let Some(deadline) = self.deadline.take() {
            self.remaining = Some(
                deadline
                    .saturating_duration_since(now)
                    .max(Duration::from_millis(100)),
            );
        }
    }

    fn countdown(&self) -> (Option<Instant>, Option<Duration>) {
        if self.hold_until.is_some() {
            (None, None)
        } else {
            (self.deadline, self.remaining)
        }
    }
}

/// `/v1/ask` 的等待结局（HTTP 应答体与 WS `askResult` 帧共用一套形状）。
#[derive(Clone, Debug, PartialEq)]
pub enum AskOutcome {
    /// 用户选了动作，决策也已送达（回执落盘 / callback 成功 / 纯回答）。
    Decided(ActionResolution),
    /// 用户选了动作，但回传没送到：callback 失败、脚本失败、回执写盘失败。
    /// 决策本身在历史里，卡片上带「重试」。
    Failed(ActionResolution),
    /// 卡片离屏，没人做决策：超时、关闭、被同组顶替、被清掉、被删。
    Dismissed(DismissReason),
    /// 静默闸门拦下：只进了历史，没上屏，没人会看到它。
    Withheld,
    /// 等的人先超时了，决策还没发生。
    TimedOut,
    /// 入口闸门（规则 / 钩子）把它丢了：这张卡从不存在。
    Dropped,
}

impl AskOutcome {
    /// wire 形状。`status` 是唯一的分支判据，其余字段随分支出现。
    pub fn to_json(&self, id: Uuid) -> Value {
        let mut body = json!({ "id": id.to_string() });
        match self {
            AskOutcome::Decided(resolution) => {
                body["status"] = "decided".into();
                decision_fields(&mut body, resolution);
            }
            AskOutcome::Failed(resolution) => {
                body["status"] = "failed".into();
                decision_fields(&mut body, resolution);
                if let DeliveryState::Failed { reason } = &resolution.delivery {
                    body["reason"] = reason.clone().into();
                }
            }
            AskOutcome::Dismissed(reason) => {
                body["status"] = "dismissed".into();
                body["reason"] = reason.label().into();
            }
            AskOutcome::Withheld => body["status"] = "withheld".into(),
            AskOutcome::TimedOut => body["status"] = "timeout".into(),
            AskOutcome::Dropped => body["status"] = "dropped".into(),
        }
        body
    }
}

/// 决策帧与 askResult 帧共用的字段：动作、选项、批注、时刻、投递状态。
fn decision_fields(frame: &mut Value, resolution: &ActionResolution) {
    frame["action"] = resolution.action_index.into();
    frame["label"] = resolution.label.clone().into();
    frame["decidedAt"] = resolution.decided_at.into();
    frame["delivery"] = json!(resolution.delivery);
    if let Some(option) = &resolution.option {
        frame["option"] = json!({"label": option.label, "value": option.value});
    }
    if let Some(comment) = &resolution.comment {
        frame["comment"] = comment.clone().into();
    }
}

/// 一个等待者的回信方式。
pub enum WaitSink {
    /// HTTP `/v1/ask`：连接线程阻塞在这条 channel 上。
    Reply(mpsc::Sender<AskOutcome>),
    /// WS `ask`：结果走 `askResult` 帧扇出。
    Broadcast,
}

struct Waiter {
    deadline: Instant,
    sink: WaitSink,
}

/// 进 actor 的命令（UI 与 API 共用一套词汇）。
pub enum Command {
    /// 投递；带 reply 时同步回去向（HTTP/WS 门要 outcome）。
    Deliver(Box<CardPayload>, Option<mpsc::Sender<PushOutcome>>),
    /// 同步提问：上屏并等用户决策，最长等 `wait`。
    /// 静默拦下时立刻回 `Withheld`；否则等决策、离屏或超时。
    Ask(Box<CardPayload>, Duration, WaitSink),
    /// 原地改这一组最新的一张在屏卡（进度条、动作、正文）。寿命不动。
    /// 带 reply 时同步回「到底改没改到」——该组没有在屏的卡不是错误。
    UpdateLive {
        group: String,
        patch: Box<LivePatch>,
        reply: Option<mpsc::Sender<bool>>,
    },
    /// 原地改**指定 id** 的那一张（脚本的 `notify.update`）。带 reply 时
    /// 同步回「改没改到」。
    UpdateCard {
        id: Uuid,
        patch: Box<LivePatch>,
        reply: Option<mpsc::Sender<bool>>,
    },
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
    /// 按保存的决策原样重发失败的 callback / script（卡片或历史里的「重试」）。
    RetryAction(Uuid),
    /// 点击一条消息（横幅本体 / 历史行）：有 clickUrl 打开，并标已读。
    Tap(Uuid),
    /// 从历史删掉这些 id。还在屏上的横幅一并收掉，不标已读。
    RemoveHistory(Vec<Uuid>),
    /// 撤销最近一次删除：把条目按时间插回历史，恢复已读态。
    UndoRemoveHistory,
    /// 置顶 / 取消置顶历史里的条目。
    SetPinned(Vec<Uuid>, bool),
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
    Saving,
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
    /// 入口闸门：规则 + `on_ingress.js` 钩子。跑在**投递线程**上——
    /// 钩子是脚本，可能跑十几秒，不能占着 GPUI 主线程。
    gate: Arc<Gate>,
}

const ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(5);

impl Bridge {
    pub fn channel(scripts: Arc<ScriptEngine>) -> (Self, UnboundedReceiver<Request>) {
        let (tx, rx) = unbounded();
        let gate = Arc::new(Gate::new(
            Arc::new(SharedConfig::default()),
            scripts.clone(),
        ));
        (Self { tx, scripts, gate }, rx)
    }

    /// 换一份入口配置（设置面板改完立即生效）。
    pub fn set_ingress(&self, config: &IngressConfig) {
        self.gate.set_config(config.clone());
    }

    /// 入口闸门：规则 → 钩子。
    pub(crate) fn gate_pass(&self, item: CardPayload) -> GateOutcome {
        let mut host = BridgeHost {
            bridge: Some(self.clone()),
        };
        self.gate.run(item, &mut host)
    }

    /// `/v1/exec` 与 WS exec：在调用线程里同步跑完。`notify.push` 再绕回 actor。
    pub fn run_script(&self, name: &str, input: Value, timeout: Duration) -> Value {
        if !self.gate.allows_scripts() {
            return json!({"ok":false,"error":"接口调用脚本已禁用","logs":[]});
        }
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
    ///
    /// 入口闸门（规则 + 钩子）在这里跑：投递线程，不是 GPUI 主线程。
    pub fn deliver(&self, item: CardPayload) -> Option<PushOutcome> {
        let item = match self.gate_pass(item) {
            GateOutcome::Pass(item) => *item,
            GateOutcome::Drop => return Some(PushOutcome::Dropped),
        };
        self.roundtrip(|tx| Request::Command(Command::Deliver(Box::new(item), Some(tx))))
    }

    /// 同步提问：阻塞到用户决策、卡片离屏或 `wait` 到期。
    /// `None` = 通知中心没应答（actor 卡住或正在退出）。
    pub fn ask(&self, item: CardPayload, wait: Duration) -> Option<AskOutcome> {
        let item = match self.gate_pass(item) {
            GateOutcome::Pass(item) => *item,
            // 被入口闸门丢掉：立刻答复，别让发起方等满整个超时。
            GateOutcome::Drop => return Some(AskOutcome::Dropped),
        };
        let (tx, rx) = mpsc::channel();
        self.tx
            .unbounded_send(Request::Command(Command::Ask(
                Box::new(item),
                wait,
                WaitSink::Reply(tx),
            )))
            .ok()?;
        // 时钟步长是 TICK，等待者到期后最多晚一步才被叫醒，留足余量。
        rx.recv_timeout(wait + ROUNDTRIP_TIMEOUT).ok()
    }

    /// 原地改这一组最新的一张在屏卡。`Some(true)` = 改到了；`Some(false)` =
    /// 该组没有在屏的卡（已经超时、关掉或被顶替了）；`None` = 通知中心没应答。
    pub fn update_live(&self, group: String, patch: LivePatch) -> Option<bool> {
        self.roundtrip(|tx| {
            Request::Command(Command::UpdateLive {
                group,
                patch: Box::new(patch),
                reply: Some(tx),
            })
        })
    }

    /// 原地改指定 id 的那一张卡。`Some(true)` = 改到了。
    pub fn update_card(&self, id: Uuid, patch: LivePatch) -> Option<bool> {
        self.roundtrip(|tx| {
            Request::Command(Command::UpdateCard {
                id,
                patch: Box::new(patch),
                reply: Some(tx),
            })
        })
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
    pub(crate) expanded_stack: bool,
    pub(crate) pending_toasts: HashSet<Uuid>,
    pub(crate) toast_menu: Option<Uuid>,
    toast_display: Option<DisplayId>,
    capture_active: bool,
    quiet_count: usize,
    next_reminder: Option<f64>,
    silenced_until: Option<Instant>,
    /// 按组的静默租约。运行时状态，进程退出即消失，不进 settings.json。
    group_silence: BTreeMap<String, Instant>,
    timing: DwellTiming,
    /// 横幅窗口（Root 包着 `ToastRoot`，所以这里只拿 Any 句柄）。
    toast_window: Option<AnyWindowHandle>,
    pub(crate) island_hidden: bool,
    pub(crate) island_page: Option<Box<crate::appkit_toast::island::Page>>,
    native_toast: Option<crate::appkit_toast::Panel>,
    toast_height: Option<f32>,
    measured_toast: Option<(Uuid, f32)>,
    /// 窗口现在的高度还只是开窗前的估算，没被实测确认过。
    toast_height_estimated: bool,
    /// 收缩先按住更高的一档，到点再把窗口收短。
    toast_shrink: Option<ShrinkHold>,
    /// 本轮已经排过一次贴合：同一轮里的投递、测高和菜单变化合并成一次窗口调用。
    toast_fit_pending: bool,
    /// 哪张卡的哪个下拉菜单正开着。开着时横幅窗口要长高，菜单才不会被裁掉。
    option_menu_open: Option<(Uuid, usize)>,
    hub: Arc<Hub>,
    scripts: Arc<ScriptEngine>,
    /// 脚本里的 `notify.push` / `notify.clear` 要绕回这条桥。测试不挂也能回填。
    pub bridge: Option<Bridge>,
    last_unread: Option<usize>,
    ticking: bool,
    comment: Option<CommentDraft>,
    /// 最近一次用户删除的条目（条目 + 删前的已读态），供「撤销删除」放回。
    /// 只留最近一次：新的删除覆盖它。
    last_removed: Vec<(CardPayload, bool)>,
    /// 正在等决策的 `/v1/ask`（与 WS `ask`）。按卡片 id 分组；卡片有了
    /// 结局、离屏或等待者超时后整组摘掉。
    waiters: HashMap<Uuid, Vec<Waiter>>,
    /// 上一步时钟看到的「是否在定时静默窗口里」。只用来发现边界跨越。
    quiet_now: bool,
    /// 定时探针的下次触发时刻。
    scheduler: crate::schedule::Scheduler,
    save_pending: bool,
    save_task: Option<Task<()>>,
    config_save_pending: bool,
    config_save_state: ConfigSaveState,
    /// 镜像到系统通知中心的次数。测试专用，生产构建里不存在。
    #[cfg(test)]
    mirrored: usize,
    /// 窗口贴合、resize 和主题刷新的次数。测试专用。
    #[cfg(test)]
    toast_fit_count: usize,
    #[cfg(test)]
    toast_resize_count: usize,
    #[cfg(test)]
    theme_reflect_count: usize,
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
            HistoryLoadOutcome::Loaded(mut items, read) => {
                for item in &mut items {
                    if item.task_state == Some(TaskState::Running) {
                        item.task_state = Some(TaskState::Interrupted);
                    }
                    if let Some(decision) = &mut item.resolution
                        && decision.delivery == DeliveryState::Pending
                    {
                        decision.delivery = DeliveryState::Failed {
                            reason: "应用曾退出，送达情况未知。请先向接收方确认".into(),
                        };
                    }
                }
                log.restore(items, read);
                log.expire(config.history_days, now_secs());
            }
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
            expanded_stack: false,
            pending_toasts: HashSet::new(),
            toast_menu: None,
            toast_display: None,
            capture_active: false,
            quiet_count: 0,
            next_reminder: None,
            silenced_until: None,
            group_silence: BTreeMap::new(),
            timing,
            toast_window: None,
            island_hidden: false,
            island_page: None,
            native_toast: None,
            toast_height: None,
            measured_toast: None,
            toast_height_estimated: false,
            toast_shrink: None,
            toast_fit_pending: false,
            option_menu_open: None,
            hub,
            scripts,
            bridge: None,
            last_unread: Some(unread),
            ticking: false,
            comment: None,
            last_removed: Vec::new(),
            waiters: HashMap::new(),
            quiet_now: false,
            scheduler: crate::schedule::Scheduler::default(),
            save_pending: false,
            save_task: None,
            config_save_pending: false,
            config_save_state: ConfigSaveState::Idle,
            #[cfg(test)]
            mirrored: 0,
            #[cfg(test)]
            toast_fit_count: 0,
            #[cfg(test)]
            toast_resize_count: 0,
            #[cfg(test)]
            theme_reflect_count: 0,
            _subscriptions: Vec::new(),
        };
        center._subscriptions.push(_cx.on_app_quit(|center, cx| {
            if center.config_save_pending {
                center.persist_config_now(cx);
            }
            if center.save_pending {
                center.persist_now(cx);
            }
            let save = center.save_task.take();
            async move {
                if let Some(save) = save {
                    save.await;
                }
            }
        }));
        center.update_next_reminder();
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

    #[cfg(test)]
    pub(crate) fn live_mut(&mut self) -> &mut [LiveCard] {
        &mut self.live
    }

    pub fn is_live(&self, id: Uuid) -> bool {
        self.live.iter().any(|c| c.item.id == id)
    }

    /// 静默 = 环境播种的永久静默 / 未到期的定时静默 / 定时静默窗口内。
    pub fn is_silenced(&self, now: Instant) -> bool {
        self.config.focus_mode == FocusMode::Quiet
            || self.config.silenced
            || self.silenced_until.is_some_and(|t| t > now)
            || self.quiet_hours_active()
    }

    pub fn is_manually_silenced(&self, now: Instant) -> bool {
        self.config.silenced || self.silenced_until.is_some_and(|until| until > now)
    }

    /// 现在是不是在定时静默窗口里。钟点取本地时间——用户说的是「晚上十点」，
    /// 不是 UTC 的晚上十点。
    pub fn quiet_hours_active(&self) -> bool {
        self.config
            .quiet_hours
            .contains(crate::timefmt::local_minute_of_day())
    }

    /// 设置开启时，录制或共享期间的横幅用脱敏副本绘制。
    pub fn redact_for_capture(&self) -> bool {
        self.config.focus_mode == FocusMode::Presentation
            || (self.config.privacy.redact_when_captured && crate::platform::screen_is_captured())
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

    /// 有没有可撤销的删除（历史面板据此显示「撤销删除」）。
    pub fn undo_available(&self) -> bool {
        !self.last_removed.is_empty()
    }

    /// 镜像到系统通知中心的次数（测试专用）。
    #[cfg(test)]
    pub fn mirrored_count(&self) -> usize {
        self.mirrored
    }

    /// 把配置里的计划排进调度器。同名的沿用原来的时刻——改配置不该让
    /// 所有探针立刻重跑一遍。
    pub fn sync_schedules(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        self.scheduler
            .sync(&self.config.schedules, now, crate::schedule::local_minute());
        self.start_ticker(cx);
    }

    /// 换一份配置：能立刻生效的当场生效，落盘的防抖后写回设置文件。
    ///
    /// 越界值在这里被 `sanitize` 收回合法区间——设置面板是唯一写入口，
    /// 但配置文件是手写的，不能信任。
    pub fn set_config(&mut self, config: Config, cx: &mut Context<Self>) {
        let config = config.sanitize();
        if config == self.config {
            return;
        }
        let previous = std::mem::replace(&mut self.config, config);
        self.timing = self.config.dwell_timing();
        // 按差异分发：某一类设置没变就不碰它对应的订阅者和窗口。普通开关
        // 往返一次不该重排定时任务、重刷主题或让横幅窗口重新贴合。
        if previous.allowed_url_schemes != self.config.allowed_url_schemes {
            // URL scheme 白名单是进程级策略：面板里改完当场生效，校验闸与历史
            // 解码立刻认新的一份。
            crate::model::set_extra_url_schemes(self.config.allowed_url_schemes.clone());
        }
        // 开机自启是明确的用户动作：两个方向都立刻执行（启动时只注册不注销，
        // 免得跟系统设置里手动开的打架）。
        if previous.launch_at_login != self.config.launch_at_login {
            crate::platform::set_launch_at_login(self.config.launch_at_login);
        }
        // 入口规则与钩子：桥上那份共享配置当场换掉，下一条推送就按新的来。
        if previous.ingress != self.config.ingress
            && let Some(bridge) = &self.bridge
        {
            bridge.set_ingress(&self.config.ingress);
        }
        // 定时探针：计划变了就重排。同名的沿用原来的下次触发时刻。
        if previous.schedules != self.config.schedules {
            self.sync_schedules(cx);
        }
        let theme_changed = previous.theme != self.config.theme
            || previous.toast_position() != self.config.toast_position()
            || previous.toast.width != self.config.toast.width
            || previous.toast.margin != self.config.toast.margin
            || previous.toast.corner_inset != self.config.toast.corner_inset;
        if theme_changed {
            #[cfg(test)]
            {
                self.theme_reflect_count += 1;
            }
            // 主题：先跟系统（或切到固定明暗），再把配置盖上去。
            refresh_appearance(&self.config, None, cx);
        }
        if previous.toast.backend != self.config.toast.backend {
            self.native_toast = None;
            self.island_hidden = false;
            self.island_page = None;
            self.set_expanded(false, cx);
            self.measured_toast = None;
            self.toast_shrink = None;
        }
        let rebuild = previous.toast_position() != self.config.toast_position()
            || previous.toast.width != self.config.toast.width
            || previous.toast.margin != self.config.toast.margin;
        if previous.follow_pointer != self.config.follow_pointer {
            self.toast_display = self.target_display(cx);
        }
        if rebuild || previous.follow_pointer != self.config.follow_pointer {
            // gpui 不能编程移动窗口：位置变了只能关掉旧的开个新的。
            self.rebuild_toast_window(cx);
        } else if previous.toast != self.config.toast {
            // 卡片外观、正文行数或留白变了：内容要重画，高度按新设置重算。
            self.fit_toast_window(cx);
        }
        if previous.history_limit != self.config.history_limit
            || previous.history_days != self.config.history_days
        {
            self.log.set_limit(self.config.history_limit);
            self.log.expire(self.config.history_days, now_secs());
            self.after_history_change(cx);
        }
        if previous.quiet_hours != self.config.quiet_hours {
            self.start_ticker(cx);
        }
        if previous.privacy != self.config.privacy || previous.focus_mode != self.config.focus_mode
        {
            if self.redact_for_capture() {
                self.toast_menu = None;
            }
            self.start_ticker(cx);
            self.refresh_toast_window(cx);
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
        self.quiet_summary(cx);
        self.schedule_config_save(cx);
        cx.notify();
    }

    /// 取走「历史面板要重新贴合尺寸」的标记。窗口层据此 resize 一次。
    pub fn take_history_window_resize(&mut self) -> bool {
        std::mem::take(&mut self.history_window_dirty)
    }

    /// 位置变了：关掉旧横幅窗口，按新位置开一个新的。
    ///
    /// 开窗不能在 actor 的 update 里做：`open_window` 会同步画一帧，
    /// `ToastRoot::render` 要读 actor——读一个正在被更新的实体会 panic。
    /// 所以这里只摘掉旧窗口，关旧窗、开新窗、挂接都推到本轮 effect 之后，
    /// 那时 actor 已经归还。中间这段时间 `toast_window` 是空的：同一轮里
    /// 到达的投递靠 `attach_toast_window` 重新贴合，不会漏。
    fn rebuild_toast_window(&mut self, cx: &mut Context<Self>) {
        let old = self.toast_window.take();
        self.toast_height = None;
        self.measured_toast = None;
        self.toast_height_estimated = false;
        self.toast_shrink = None;
        self.stack_hovered = false;
        let position = self.config.toast_position();
        let display_id = self.toast_display;
        let toast = self.config.toast.clone();
        let weak = cx.weak_entity();
        let weak_for_view = weak.clone();
        cx.defer(move |cx| {
            if let Some(old) = old {
                let _ = old.update(cx, |_, window, _| window.remove_window());
            }
            let display = display_id.and_then(|id| cx.find_display(id));
            let visible = display
                .as_ref()
                .map_or_else(|| primary_visible_bounds(cx), |d| d.visible_bounds());
            let bounds = toast_window_bounds(position, visible, &toast);
            let mut options = toast_window_options(bounds);
            options.display_id = display.map(|d| d.id());
            let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| ToastRoot::new(weak_for_view, window, cx))
            })
            .expect("failed to open toast window");
            let _ = weak.update(cx, |center, cx| center.attach_toast_window(handle, cx));
        });
    }

    /// 防抖落盘：连着改几个设置只写一次文件。
    pub(crate) fn retry_config_save(&mut self, cx: &mut Context<Self>) {
        self.schedule_config_save(cx);
    }

    fn schedule_config_save(&mut self, cx: &mut Context<Self>) {
        if self.config_save_pending {
            return;
        }
        self.config_save_pending = true;
        self.config_save_state = ConfigSaveState::Saving;
        cx.notify();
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
    /// 窗口顶到可见区边缘，所以先留卡片离边的 margin，再留圆角 clearance 和
    /// 阴影垫，并且不超过屏幕可见高度。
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
        (stack + toast.margin + toast.corner_clearance(radius_lg) + toast.shadow_pad).min(limit)
    }

    /// 背后的卡只露叠层边缘，每层和最前面那张等高。
    fn pending_card_heights(&self) -> Vec<f32> {
        let Some(card) = self.live.last() else {
            return Vec::new();
        };
        let commenting = self
            .comment
            .as_ref()
            .is_some_and(|draft| draft.card == card.item.id);
        let row_width = action_row_width(self.config.toast.width);
        let action_rows = action_row_count(&card.item.actions, row_width);
        let system_rows = usize::from(card.item.retry_of.is_some());
        let copy = toast_copy(&card.item);
        let has_progress = card
            .item
            .island
            .as_ref()
            .is_some_and(|s| s.progress.is_some());
        let has_detail = has_progress || !copy.context.is_empty();
        let extra_actions = self.live.len() > 1
            || (has_detail && row_width < crate::card::MIN_INLINE_FOOTER)
            || crate::card::body_overflows(&copy.body, row_width, self.config.toast.body_max_lines);
        // Stack and full-text links share the footer unless there is metadata or too little room.
        let extra = if extra_actions && (has_detail || row_width < 280.) {
            28.
        } else {
            0.
        };
        let wait_status_height = if card.is_ask { 24.0 } else { 0.0 };
        let skin = crate::card::BannerStyle::metrics(&self.config.toast);
        let height = extra
            + (skin.0 - 14.).max(0.) * 2.
            + (skin.1 - 13.).max(0.) * (self.config.toast.body_max_lines + 4) as f32 * 1.6
            + if self.toast_menu.is_some() { 104. } else { 0. }
            + wait_status_height
            + toast_card_height(
                &copy,
                self.config.toast.width,
                self.config.toast.body_max_lines,
                action_rows,
                commenting,
                has_progress,
                system_rows,
            );
        vec![height; self.live.len().min(VISIBLE_STACK)]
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

    pub fn group_silence_snapshot(&self, now: Instant) -> Vec<GroupSilence> {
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
                crate::trace::event(
                    "recv",
                    format_args!("kind=push card={}", crate::trace::card_seq(item.id)),
                );
                let outcome = self.deliver(*item, cx);
                if let Some(reply) = reply {
                    let _ = reply.send(outcome);
                }
            }
            Command::Ask(item, wait, sink) => {
                crate::trace::event(
                    "recv",
                    format_args!("kind=ask card={}", crate::trace::card_seq(item.id)),
                );
                self.ask(*item, wait, sink, cx)
            }
            Command::UpdateLive {
                group,
                patch,
                reply,
            } => {
                crate::trace::event("recv", format_args!("kind=update"));
                let updated = self.update_live(&group, *patch, cx);
                if let Some(reply) = reply {
                    let _ = reply.send(updated);
                }
            }
            Command::UpdateCard { id, patch, reply } => {
                let updated = self.update_card(id, *patch, cx);
                if let Some(reply) = reply {
                    let _ = reply.send(updated);
                }
            }
            Command::Clear(group) => {
                crate::trace::event(
                    "recv",
                    format_args!(
                        "kind=clear scope={}",
                        if group.is_some() { "group" } else { "all" }
                    ),
                );
                self.clear(group, cx)
            }
            Command::ClearHistory => self.clear(None, cx),
            Command::Silence(minutes) => self.set_silence(minutes, cx),
            Command::SilenceGroup { group, minutes } => self.set_group_silence(group, minutes, cx),
            Command::Snooze(id) => self.snooze(id, cx),
            Command::RetryAction(id) => self.retry_action(id, cx),
            Command::ToggleSilence => {
                if self.is_manually_silenced(cx.background_executor().now()) {
                    self.set_silence(None, cx);
                } else {
                    self.set_silence(Some(60.0), cx);
                }
            }
            Command::Tap(id) => self.tap(id, cx),
            Command::RemoveHistory(ids) => self.delete_entries(&ids, true, cx),
            Command::UndoRemoveHistory => self.undo_remove(cx),
            Command::SetPinned(ids, pinned) => self.set_pinned(&ids, pinned, cx),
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
        bridge.set_ingress(&self.config.ingress);
        self.bridge = Some(bridge);
    }

    /// 横幅窗口就位后挂上来（启动时序：先建 actor，再开窗口）。
    pub fn attach_toast_window(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        self.toast_window = Some(window);
        self.toast_height = None;
        self.measured_toast = None;
        self.toast_height_estimated = false;
        self.toast_shrink = None;
        self.stack_hovered = false;
        self.fit_toast_window(cx);
    }

    // ── 投递 / 上屏 / 退役 ──────────────────────────────────────────────

    fn withhold(&self, item: &CardPayload, now: Instant) -> bool {
        if self.is_silenced(now)
            || item
                .grouping_key()
                .is_some_and(|key| self.is_group_silenced(key, now))
        {
            return true;
        }
        let failed = item.task_state == Some(TaskState::Failed) || item.retry_of.is_some();
        match item
            .source
            .as_ref()
            .and_then(|name| self.config.source_policies.get(name))
        {
            Some(SourcePolicy::History) => return true,
            Some(SourcePolicy::Failures) if !failed => return true,
            _ => {}
        }
        let important = failed
            || item.urgency == Urgency::Critical
            || item.actions.iter().any(|a| a.kind.is_decision());
        match self.config.focus_mode {
            FocusMode::Daily => false,
            FocusMode::Coding => !important && !item.task_state.is_some_and(|s| !s.active()),
            FocusMode::Focus | FocusMode::Presentation => !important,
            FocusMode::Quiet => true,
        }
    }

    fn deliver(&mut self, mut item: CardPayload, cx: &mut Context<Self>) -> PushOutcome {
        // 脚本先落地，回填在后台盖字段。卡片上不留 script，避免重启后再跑一遍。
        if !self.config.ingress.allow_script_requests && item.script.is_some() {
            return PushOutcome::Dropped;
        }
        let script_name = item.script.take();
        // 发送方带的 withheld 不作数。闸门判定之后才写。
        item.withheld = false;
        // 分组顶替：同组旧消息（屏上与历史）先走，×N 累计继承。
        if let Some(key) = item.replace_key() {
            let occurrences = self
                .live
                .iter()
                .map(|c| &c.item)
                .chain(self.log.history().iter())
                .find(|c| c.replace_key() == Some(key))
                .map(|c| c.occurrences.saturating_add(1))
                .unwrap_or(1);
            if let Some(index) = self
                .live
                .iter()
                .position(|c| c.item.replace_key() == Some(key))
            {
                let id = self.live[index].item.id;
                self.retire(id, DismissReason::Replaced, cx);
            }
            let old = self
                .log
                .history()
                .iter()
                .filter(|m| m.replace_key() == Some(key))
                .map(|m| m.id)
                .collect();
            self.log.remove_all(&old);
            item.occurrences = occurrences;
        }

        let now = cx.background_executor().now();
        let withheld = self.withhold(&item, now);
        item.withheld = withheld;
        if withheld && self.is_silenced(now) {
            self.quiet_count += 1;
        }
        self.log.expire(self.config.history_days, now_secs());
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
        // 只有真的上了屏才出声：静默拦下的卡没人看见，出声等于谎报。
        if outcome == PushOutcome::Displayed
            && let Some(sound) = self
                .config
                .sound
                .sound_for(item.grouping_key(), item.urgency)
        {
            crate::platform::play_sound(sound);
        }
        self.hub.send(
            &json!({
                "type": "delivered",
                "id": item.id.to_string(),
                "outcome": outcome.label(),
            })
            .to_string(),
        );
        if let Some(name) = script_name {
            self.schedule_backfill(name, item, cx);
        }
        outcome
    }

    /// `/v1/ask`：上屏并挂一个等待者。静默拦下的卡没人会看到，立刻答复，
    /// 不占等待名额。
    fn ask(&mut self, item: CardPayload, wait: Duration, sink: WaitSink, cx: &mut Context<Self>) {
        let id = item.id;
        match self.deliver(item, cx) {
            PushOutcome::Withheld => return self.answer(id, sink, &AskOutcome::Withheld),
            PushOutcome::Dropped => return self.answer(id, sink, &AskOutcome::Dropped),
            PushOutcome::Displayed => {}
        }
        if let Some(card) = self.live.iter_mut().find(|card| card.item.id == id) {
            card.is_ask = true;
        }
        let deadline = cx.background_executor().now() + wait;
        self.waiters
            .entry(id)
            .or_default()
            .push(Waiter { deadline, sink });
        self.start_ticker(cx);
    }

    /// 给一个等待者回信。HTTP 的 channel 断了（客户端走了）就丢掉。
    fn answer(&self, id: Uuid, sink: WaitSink, outcome: &AskOutcome) {
        match sink {
            WaitSink::Reply(tx) => {
                let _ = tx.send(outcome.clone());
            }
            WaitSink::Broadcast => {
                let mut frame = outcome.to_json(id);
                frame["type"] = "askResult".into();
                self.hub.send(&frame.to_string());
            }
        }
    }

    /// 这张卡的所有等待者一起叫醒。
    fn wake_waiters(&mut self, id: Uuid, outcome: AskOutcome) {
        for waiter in self.waiters.remove(&id).unwrap_or_default() {
            self.answer(id, waiter.sink, &outcome);
        }
    }

    /// 卡片已经不在历史也不在屏上（被删、被清）：等它的人得知道。
    fn wake_orphaned_waiters(&mut self, reason: DismissReason) {
        let gone: Vec<Uuid> = self
            .waiters
            .keys()
            .copied()
            .filter(|id| self.log.get(*id).is_none() && !self.is_live(*id))
            .collect();
        for id in gone {
            self.wake_waiters(id, AskOutcome::Dismissed(reason));
        }
    }

    /// 决策有了着落：WS 发一帧 `decision`，等待者按投递状态叫醒。
    /// callback / 脚本还在跑（Pending）时只发帧——等待者要的是结局，
    /// 不是「用户点过了」。
    fn announce_decision(&mut self, id: Uuid, resolution: &ActionResolution) {
        let mut frame = json!({ "type": "decision", "id": id.to_string() });
        decision_fields(&mut frame, resolution);
        self.hub.send(&frame.to_string());
        let outcome = match &resolution.delivery {
            DeliveryState::Done => AskOutcome::Decided(resolution.clone()),
            DeliveryState::Failed { .. } => AskOutcome::Failed(resolution.clone()),
            DeliveryState::Pending => return,
        };
        self.wake_waiters(id, outcome);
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
        if original.task_state.is_some_and(|state| !state.active()) || original.resolution.is_some()
        {
            return;
        }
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

    /// 点了 script 动作：卡片已经退役，钩子在后台跑。结局回到 `finish_hook`。
    fn schedule_hook(
        &self,
        name: String,
        args: Option<Value>,
        label: String,
        decision: &Decision,
        item: &CardPayload,
        cx: &mut Context<Self>,
    ) {
        let id = item.id;
        let input = script::hook_input(
            &label,
            decision.comment.as_deref(),
            decision.option.as_ref(),
            args.as_ref(),
            item,
        );
        let engine = self.scripts.clone();
        let bridge = self.bridge.clone();
        let script_name = name.clone();
        let task = spawn_script(cx, move || {
            let mut host = BridgeHost { bridge };
            engine.execute(&name, input, script::JOB_TIMEOUT, &mut host)
        });
        cx.spawn(async move |this, cx| {
            let output = task.await;
            let _ = this.update(cx, |center, cx| {
                center.finish_hook(id, label, script_name, output, cx)
            });
        })
        .detach();
    }

    /// 按钮钩子的结局：成功只把决策标成已执行；失败记下原因，并另推一张带
    /// 「重试」的诊断卡。
    fn finish_hook(
        &mut self,
        id: Uuid,
        label: String,
        script_name: String,
        output: ScriptOutput,
        cx: &mut Context<Self>,
    ) {
        if output.ok {
            self.set_delivery(id, DeliveryState::Done, cx);
            return;
        }
        let reason = output.error.unwrap_or_else(|| "脚本失败".into());
        let body = script::failure_markdown(
            &format!("动作「{label}」的脚本 `{script_name}` 失败：{reason}"),
            &output.logs,
        );
        self.delivery_failed(id, reason, "脚本未执行", body, cx);
    }

    /// 一次决策的投递状态变了（callback / 脚本钩子的结局回来）。
    fn set_delivery(&mut self, id: Uuid, delivery: DeliveryState, cx: &mut Context<Self>) {
        let updated = self.log.get_mut(id).and_then(|item| {
            let resolution = item.resolution.as_mut()?;
            if resolution.delivery == delivery {
                return None;
            }
            resolution.delivery = delivery;
            Some(resolution.clone())
        });
        if let Some(resolution) = updated {
            self.after_history_change(cx);
            // 结局回来了：等这张卡的人现在才知道该听哪一个。
            self.announce_decision(id, &resolution);
        }
    }

    /// 决策没送出去：历史里记下原因，并推一张指向这次决策的诊断卡——
    /// 卡上的「重试」会带着原选项和原批注再发一次。
    /// 历史里只记原因的第一行（脚本错误带多行堆栈）；完整内容在诊断卡正文里。
    fn delivery_failed(
        &mut self,
        id: Uuid,
        reason: String,
        title: &str,
        body_markdown: String,
        cx: &mut Context<Self>,
    ) {
        let headline = reason
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("失败")
            .to_owned();
        self.set_delivery(id, DeliveryState::Failed { reason: headline }, cx);
        let diagnostic = CardPayload {
            body_markdown,
            sensitive: self.log.get(id).is_some_and(|item| item.sensitive),
            retry_of: Some(id),
            ..CardPayload::minimal(title)
        };
        self.deliver(diagnostic, cx);
    }

    pub(crate) fn retryable(&self, id: Uuid) -> Option<&ActionResolution> {
        let item = self.log.get(id)?;
        let resolution = item.resolution.as_ref()?;
        let action = item.actions.get(resolution.action_index)?;
        if !self.config.ingress.allow_script_requests
            && matches!(action.kind, ActionKind::Script { .. })
        {
            return None;
        }
        matches!(resolution.delivery, DeliveryState::Failed { .. }).then_some(resolution)
    }

    pub(crate) fn request_retry(&self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(original) = self.retryable(id).cloned() else {
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            "重试送达？",
            Some("将沿用原决定、选项和批注重新发送。"),
            &["取消", "重试送达"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(1) {
                let _ = this.update(cx, |center, cx| {
                    if center.retryable(id) == Some(&original) {
                        center.handle_command(Command::RetryAction(id), cx);
                    }
                });
            }
        })
        .detach();
    }

    /// 「重试」：按保存的决策（动作、选项、批注、决策时刻）原样重发。
    /// 只重发确实失败过的；成功或进行中的决策不动。
    pub fn retry_action(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(resolution) = self.retryable(id) else {
            return;
        };
        let decision = resolution.decision();
        // 指向这次失败的诊断卡一并收掉，免得重试成功后还挂着一条「失败」。
        let diagnostics: Vec<Uuid> = self
            .log
            .history()
            .iter()
            .filter(|card| card.retry_of == Some(id))
            .map(|card| card.id)
            .collect();
        self.delete_entries(&diagnostics, false, cx);
        self.dispatch_action(id, decision, true, cx);
    }

    /// 同一张卡换内容，横幅在原来的位置按新字段重算寿命。
    fn rewrite(&mut self, item: CardPayload, cx: &mut Context<Self>) {
        let id = item.id;
        if let Some(index) = self.live.iter().position(|card| card.item.id == id) {
            let policy = self.resolve_policy(&item);
            let now = cx.background_executor().now();
            let card = &mut self.live[index];
            card.policy = policy;
            card.remaining = policy.budget;
            card.deadline = None;
            card.hold_until = policy.hold_release_after.map(|duration| now + duration);
            card.age_out_at = policy.age_out_after.map(|duration| now + duration);
            card.item = item.clone();
            card.refresh_view(cx);
            self.fit_toast_window(cx);
            self.start_ticker(cx);
        }
        self.log.replace(id, item);
        self.after_history_change(cx);
    }

    /// 原地改**某一张**卡（按 id），屏上和历史一起改。
    ///
    /// `notify.update` 走这里：脚本知道卡的 id，要改的是那一张，不是同组的
    /// 最新一张。卡不在屏上（已经走了）就只改历史——脚本可能晚了几秒才回来。
    fn update_card(&mut self, id: Uuid, patch: LivePatch, cx: &mut Context<Self>) -> bool {
        let index = self.live.iter().position(|card| card.item.id == id);
        let current = self
            .log
            .get(id)
            .or_else(|| index.map(|i| &self.live[i].item));
        let Some(current) = current else { return false };
        if (patch.task_only || patch.task_state.is_some())
            && !current.task_state.is_some_and(TaskState::active)
        {
            return false;
        }
        if current.task_state.is_some_and(|state| !state.active())
            || (current.resolution.is_some() && patch.actions.is_some())
        {
            return false;
        }
        if patch.task_state.is_some_and(|state| !state.active()) {
            let mut finished = current.clone();
            patch.apply(&mut finished);
            finished.withheld = self.withhold(&finished, cx.background_executor().now());
            self.log.mark_unread(id);
            if finished.withheld && self.is_silenced(cx.background_executor().now()) {
                self.quiet_count += 1;
            }
            if !finished.withheld
                && let Some(sound) = self
                    .config
                    .sound
                    .sound_for(finished.grouping_key(), finished.urgency)
            {
                crate::platform::play_sound(sound);
            }
            if self.should_mirror_to_system(&finished, finished.withheld) {
                self.mirror_to_system(&finished, cx)
            }
            if index.is_some() && finished.withheld {
                self.retire(id, DismissReason::TimedOut, cx);
            } else if index.is_none() && !finished.withheld {
                self.present(finished.clone(), cx);
            }
            self.rewrite(finished, cx);
            self.hub
                .send(&json!({"type":"updated","id":id,"taskState":patch.task_state}).to_string());
            return true;
        }
        if let Some(index) = index {
            patch.apply(&mut self.live[index].item);
            self.live[index].refresh_view(cx);
            self.fit_toast_window(cx);
        }
        if let Some(stored) = self.log.get_mut(id) {
            patch.apply(stored);
        }
        self.hub.send(
            &json!({
                "type": "updated",
                "id": id.to_string(),
            })
            .to_string(),
        );
        self.after_history_change(cx);
        true
    }

    /// 原地改这一组**最新的一张在屏卡**，历史里的同一条一并改。返回有没有改到。
    ///
    /// 原地更新，不重置寿命，也不重播入场动画。
    fn update_live(&mut self, group: &str, patch: LivePatch, cx: &mut Context<Self>) -> bool {
        let Some(index) = self
            .live
            .iter()
            .rposition(|card| card.item.replace_key() == Some(group))
        else {
            return false;
        };
        let id = self.live[index].item.id;
        if patch.task_state.is_some() || patch.task_only {
            return false;
        }
        patch.apply(&mut self.live[index].item);
        self.live[index].refresh_view(cx);
        if let Some(stored) = self.log.get_mut(id) {
            patch.apply(stored);
        }
        crate::trace::event(
            "updated",
            format_args!(
                "card={} live={}",
                crate::trace::card_seq(id),
                self.live.len()
            ),
        );
        self.fit_toast_window(cx);
        self.hub.send(
            &json!({
                "type": "updated",
                "id": id.to_string(),
                "group": group,
            })
            .to_string(),
        );
        self.after_history_change(cx);
        true
    }

    /// 该不该镜像到系统通知中心。发送方的 `native` 是**每条覆盖**，压过应用设置：
    /// `true` = 必镜像（哪怕卡片已经上屏），`false` = 绝不镜像；只有缺省才看档位。
    fn should_mirror_to_system(&self, item: &CardPayload, withheld: bool) -> bool {
        if item.sensitive
            || self.redact_for_capture()
            || (withheld
                && (self.config.focus_mode != FocusMode::Daily
                    || item
                        .source
                        .as_ref()
                        .is_some_and(|s| self.config.source_policies.contains_key(s))))
        {
            return false;
        }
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

    fn target_display(&self, cx: &App) -> Option<DisplayId> {
        if !self.config.follow_pointer {
            return None;
        }
        let id = crate::platform::pointer_display()?;
        cx.find_display(id)
            .filter(|d| cx.primary_display().is_none_or(|p| p.id() != d.id()))
            .map(|d| d.id())
    }

    /// 上屏：武装寿命规则、推到横幅窗口。不按张数挤掉旧卡——到的都留着，
    /// 直到超时、关闭或清除。窗口高度另有屏幕上限。
    fn present(&mut self, item: CardPayload, cx: &mut Context<Self>) {
        self.island_hidden = false;
        if self.live.is_empty() && self.toast_window.is_some() && self.config.follow_pointer {
            let target = self.target_display(cx);
            if target != self.toast_display {
                self.toast_display = target;
                self.rebuild_toast_window(cx);
            }
        }
        let policy = self.resolve_policy(&item);
        let now = cx.background_executor().now();
        let has_actions = !item.actions.is_empty();
        if self.expanded_stack {
            self.pending_toasts.insert(item.id);
        }
        let insert = self.live.last().map_or(0, |front| {
            let interacting = self.toast_menu.is_some()
                || self.stack_hovered
                || self
                    .comment
                    .as_ref()
                    .is_some_and(|draft| draft.card == front.item.id)
                || self
                    .option_menu_open
                    .is_some_and(|(id, _)| id == front.item.id);
            self.live.len() - usize::from(interacting && !self.expanded_stack)
        });
        let weak = cx.weak_entity();
        let view = cx.new(|_| crate::toast::BannerView::new(weak, &item));
        let trace_card = crate::trace::card_seq(item.id);
        self.live.insert(
            insert,
            LiveCard {
                is_ask: false,
                view,
                item,
                policy,
                remaining: policy.budget,
                deadline: None,
                hold_until: policy
                    .hold_release_after
                    .filter(|_| has_actions)
                    .map(|d| now + d),
                age_out_at: policy.age_out_after.map(|d| now + d),
                shown_at: now,
                escalated: false,
            },
        );
        crate::trace::event(
            "present",
            format_args!("card={trace_card} live={}", self.live.len()),
        );
        self.fit_toast_window(cx);
        self.start_ticker(cx);
    }

    pub(crate) fn management(
        &self,
        item: &CardPayload,
        center: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let id = item.id;
        let later = self
            .live
            .iter()
            .find(|card| card.item.id == id)
            .map_or(item.urgency == Urgency::Critical, |card| {
                card.policy.budget.is_none() && item.urgency == Urgency::Critical
            });
        let group_key = item.grouping_key();
        let now = cx.background_executor().now();
        h_flex()
            .gap_1()
            .flex_wrap()
            .child(crate::card::banner_control(id, center, true))
            .children(
                self.can_remind(id)
                    .then(|| crate::card::reminder_choices(center, id)),
            )
            .children(
                later.then(|| later_button(center, id, self.config.timing.critical_snooze_seconds)),
            )
            .children(
                group_key.map(|key| {
                    group_silence_button(center, id, key, self.is_group_silenced(key, now))
                }),
            )
            .into_any_element()
    }

    /// 横幅正文下只保留状态、发送方动作、批注与失败重试。
    pub(crate) fn toast_content(
        &self,
        item: &CardPayload,
        center: &WeakEntity<Self>,
        style: crate::card::BannerStyle,
        cx: &App,
    ) -> Option<AnyElement> {
        let id = item.id;
        let waiting_ended = self.ask_has_ended(id);
        let has_system_row = item.retry_of.is_some() || self.has_waiters(id) || waiting_ended;
        if item.actions.is_empty() && !has_system_row {
            return None;
        }
        let mac = (style.kind == crate::config::ToastStyle::MacOs).then_some(cx);
        let mut column = v_flex().gap_1();
        if self.has_waiters(id) {
            column = column.child(
                div()
                    .text_xs()
                    .text_color(style.secondary)
                    .child(self.wait_label(id, cx)),
            );
        } else if waiting_ended {
            column = column.child(
                div()
                    .text_xs()
                    .text_color(style.secondary)
                    .child("请求方已停止等待"),
            );
        }
        if let Some(draft) = self.comment.as_ref().filter(|draft| {
            draft.card == id && !(waiting_ended && matches!(draft.expected.kind, ActionKind::Reply))
        }) {
            column = column.child(CommentEntry {
                card: id,
                input: draft.input.clone(),
                option: draft.option.clone(),
                center: center.clone(),
            });
        } else if self.expanded_stack && !item.actions.is_empty() {
            // 底部锚点的横幅贴屏幕下沿，菜单往上开；顶部锚点的往下开，
            // 窗口会因此长高（见 option_menu_extra_height）。
            let anchor = if self.config.toast_position().is_bottom() {
                Anchor::BottomRight
            } else {
                Anchor::TopRight
            };
            column = column.child(banner_actions(
                center,
                id,
                &item.actions,
                anchor,
                waiting_ended,
                mac,
            ));
        }
        if let Some(original) = item.retry_of {
            column = if self.retryable(original).is_some() {
                let retry = retry_button(center, id, original);
                column.child(if let Some(cx) = mac {
                    crate::card::mac_action(retry, ActionStyle::Primary, cx).w_full()
                } else {
                    retry
                })
            } else {
                column.child(
                    div()
                        .text_xs()
                        .text_color(style.secondary)
                        .child("原决定已不可重试"),
                )
            };
        }
        Some(column.into_any_element())
    }

    /// 退役：离开的只是对屏幕的占用，消息留在历史。
    /// `reason` 决定要不要标已读、WS 怎么说、以及等这张卡的人拿到什么。
    /// 决策（`Action`）自己会经 `announce_decision` 答复等待者，这里不重复。
    fn retire(&mut self, id: Uuid, reason: DismissReason, cx: &mut Context<Self>) {
        self.retire_with_read_state(id, reason, false, cx);
    }

    fn retire_with_read_state(
        &mut self,
        id: Uuid,
        reason: DismissReason,
        mark_unread: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.live.iter().position(|c| c.item.id == id) else {
            return;
        };
        self.live.remove(index);
        if self.island_page.as_ref().and_then(|p| p.front()) == Some(id) {
            self.island_page = None;
            self.stack_hovered = false;
        }
        crate::trace::event(
            "retire",
            format_args!(
                "card={} live={} reason={}",
                crate::trace::card_seq(id),
                self.live.len(),
                reason.label()
            ),
        );
        self.pending_toasts.remove(&id);
        if self.toast_menu == Some(id) {
            self.toast_menu = None;
        }
        if self.live.len() == self.pending_toasts.len() {
            self.pending_toasts.clear();
        }
        if self.live.is_empty() {
            self.expanded_stack = false;
        }
        if self.comment.as_ref().is_some_and(|draft| draft.card == id) {
            self.take_comment();
        }
        if self.option_menu_open.is_some_and(|(card, _)| card == id) {
            self.option_menu_open = None;
        }
        if mark_unread {
            self.log.mark_unread(id);
        } else if reason.marks_read() {
            self.log.mark_read(id);
        }
        if self.live.is_empty() {
            self.stack_hovered = false;
        }
        self.fit_toast_window(cx);
        self.after_history_change(cx);
        if reason == DismissReason::Action {
            return;
        }
        self.hub.send(
            &json!({
                "type": "dismissed",
                "id": id.to_string(),
                "reason": reason.label(),
            })
            .to_string(),
        );
        self.wake_waiters(id, AskOutcome::Dismissed(reason));
    }

    pub(crate) fn action_available(&self, item: &CardPayload, action: &NotificationAction) -> bool {
        if !self.config.ingress.allow_script_requests
            && matches!(action.kind, ActionKind::Script { .. })
        {
            return false;
        }
        !action.kind.is_decision()
            || (item.resolution.is_none()
                && (!matches!(action.kind, ActionKind::Reply) || self.has_waiters(item.id)))
    }

    pub(crate) fn ask_has_ended(&self, id: Uuid) -> bool {
        !self.has_waiters(id)
            && self
                .live
                .iter()
                .any(|card| card.item.id == id && card.is_ask)
    }

    pub(crate) fn wait_seconds(&self, id: Uuid, cx: &App) -> Option<u64> {
        let now = cx.background_executor().now();
        self.waiters
            .get(&id)
            .into_iter()
            .flatten()
            .map(|w| {
                w.deadline
                    .saturating_duration_since(now)
                    .as_secs_f64()
                    .ceil() as u64
            })
            .min()
    }

    pub(crate) fn wait_label(&self, id: Uuid, cx: &App) -> String {
        let seconds = self.wait_seconds(id, cx).unwrap_or(0);
        format!("请求方正在等待答复 · 剩余 {seconds} 秒")
    }

    pub(crate) fn has_waiters(&self, id: Uuid) -> bool {
        self.waiters
            .get(&id)
            .is_some_and(|waiters| !waiters.is_empty())
    }

    pub(crate) fn request_close_banner(
        &mut self,
        id: Uuid,
        mark_unread: bool,
        open_link: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_live(id) || (open_link && self.redact_for_capture()) {
            return;
        }
        if !self.has_waiters(id) {
            if open_link {
                self.click_banner(id, cx);
            } else {
                self.close_banner(id, mark_unread, cx);
            }
            return;
        }
        let reply = window.prompt(
            PromptLevel::Warning,
            "结束等待并关闭通知？",
            Some(if mark_unread {
                "请求方将停止等待答复。通知会保留在通知中心并标为未读。"
            } else {
                "请求方将停止等待答复。通知会保留在通知中心并标为已读。"
            }),
            &["取消", "结束等待并关闭"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if reply.await == Ok(1) {
                let _ = this.update(cx, |center, cx| {
                    if center.is_live(id) && (!open_link || !center.redact_for_capture()) {
                        if open_link {
                            center.click_banner(id, cx);
                        } else {
                            center.close_banner(id, mark_unread, cx);
                        }
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn request_remove_history(
        &mut self,
        ids: Vec<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ids.iter().any(|id| self.has_waiters(*id)) {
            self.delete_entries(&ids, true, cx);
            return;
        }
        let reply = window.prompt(
            PromptLevel::Warning,
            "删除通知会结束本次等待",
            Some("撤销删除只能恢复记录，无法恢复请求方的等待。"),
            &["取消", "确认删除"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if reply.await == Ok(1) {
                let _ = this.update(cx, |center, cx| center.delete_entries(&ids, true, cx));
            }
        })
        .detach();
    }

    pub(crate) fn close_banner(&mut self, id: Uuid, mark_unread: bool, cx: &mut Context<Self>) {
        self.retire_with_read_state(id, DismissReason::Closed, mark_unread, cx);
    }

    pub(crate) fn click_banner(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.is_live(id) {
            self.tap(id, cx);
            self.close_banner(id, false, cx);
        }
    }

    /// 从历史删掉这些 id。还在屏上的横幅一并收掉，不标已读。
    /// `remember` = 记进撤销缓冲。只有用户主动的删除才记；重试时顺手收掉
    /// 诊断卡不算，否则会把真正可撤销的那次删除挤掉。
    fn delete_entries(&mut self, ids: &[Uuid], remember: bool, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let mut removed = Vec::new();
        for id in ids {
            if self.is_live(*id) {
                self.retire(*id, DismissReason::Deleted, cx);
            }
            let was_read = self.log.read_ids().contains(id);
            if let Some(item) = self.log.remove(*id) {
                removed.push((item, was_read));
            }
        }
        if removed.is_empty() {
            return;
        }
        if remember {
            self.last_removed = removed;
        }
        self.wake_orphaned_waiters(DismissReason::Deleted);
        self.after_history_change(cx);
    }

    /// 撤销最近一次删除：条目按时间戳回到原来的位置，已读态一并恢复。
    /// 只恢复历史记录，不把横幅重新弹回屏上。
    fn undo_remove(&mut self, cx: &mut Context<Self>) {
        let entries = std::mem::take(&mut self.last_removed);
        if entries.is_empty() {
            return;
        }
        self.log.restore_entries(entries);
        self.after_history_change(cx);
    }

    fn set_pinned(&mut self, ids: &[Uuid], pinned: bool, cx: &mut Context<Self>) {
        let mut changed = false;
        for id in ids {
            changed |= self
                .log
                .get_mut(*id)
                .is_some_and(|item| std::mem::replace(&mut item.pinned, pinned) != pinned);
        }
        if changed {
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
        // 清空是明确的「都不要了」：之后 ⌘Z 不该再把其中任何一条放回来。
        self.last_removed.clear();
        match group {
            None => {
                let ids: Vec<Uuid> = self.live.iter().map(|c| c.item.id).collect();
                for id in ids {
                    self.retire(id, DismissReason::Cleared, cx);
                }
                self.log.clear();
            }
            Some(key) => {
                self.log.remove_group(&key);
                let ids: Vec<Uuid> = self
                    .live
                    .iter()
                    .filter(|c| c.item.grouping_key() == Some(key.as_str()))
                    .map(|c| c.item.id)
                    .collect();
                for id in ids {
                    self.retire(id, DismissReason::Cleared, cx);
                }
            }
        }
        self.wake_orphaned_waiters(DismissReason::Cleared);
        self.after_history_change(cx);
    }

    fn quiet_summary(&mut self, cx: &mut Context<Self>) {
        if self.quiet_count == 0 || self.is_silenced(cx.background_executor().now()) {
            return;
        }
        let count = std::mem::take(&mut self.quiet_count);
        let mut summary = CardPayload::minimal(format!("静默期间收到 {count} 条通知"));
        summary.body_markdown = "在通知中心的「未上屏」中查看仍保留的消息".into();
        summary.native = Some(false);
        self.deliver(summary, cx);
    }

    fn set_silence(&mut self, minutes: Option<f64>, cx: &mut Context<Self>) {
        self.silenced_until = minutes
            .filter(|m| *m > 0.0)
            .map(|m| cx.background_executor().now() + Duration::from_secs_f64(m * 60.0));
        self.quiet_summary(cx);
        self.start_ticker(cx);
        self.broadcast_unread();
        self.broadcast_silence(cx);
        cx.notify();
    }

    /// 静默状态变了：WS 订阅者要能跟着改自己的行为（别再往静默的通道里灌）。
    fn broadcast_silence(&mut self, cx: &mut Context<Self>) {
        let status = self.status(cx.background_executor().now());
        let frame = json!({
            "type": "silenceChanged",
            "silenced": status.silenced,
            "until": status.silenced_until,
            "groupSilence": status.group_silence.iter()
                .map(|row| json!({"group": row.group, "until": row.until}))
                .collect::<Vec<Value>>(),
        });
        self.hub.send(&frame.to_string());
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
        // 重画横幅，让系统按钮显示当前静音状态。
        self.refresh_toast_window(cx);
        self.broadcast_silence(cx);
        cx.notify();
    }

    pub(crate) fn hide_island(&mut self, cx: &mut Context<Self>) {
        self.island_hidden = true;
        self.show_island(None, cx);
    }

    pub(crate) fn show_island(
        &mut self,
        page: Option<crate::appkit_toast::island::Page>,
        cx: &mut Context<Self>,
    ) {
        self.toast_menu = None;
        if page.is_some() {
            self.island_hidden = false;
        }
        self.stack_hovered = page.as_ref().and_then(|p| p.front()).is_some();
        self.island_page = page.map(Box::new);
        if self.island_page.is_some() {
            let now = cx.background_executor().now();
            for card in &mut self.live {
                card.pause_countdown(now)
            }
            self.start_ticker(cx);
        }
        self.fit_toast_window(cx);
    }

    pub(crate) fn uses_appkit(&self) -> bool {
        self.config.toast.backend.uses_appkit() && !self.expanded_stack
    }

    fn refresh_toast_window(&self, cx: &mut Context<Self>) {
        if self.uses_appkit() {
            if let Some(panel) = &self.native_toast {
                panel.refresh(self, cx, false);
            }
            return;
        }
        let Some(window) = self.toast_window else {
            return;
        };
        crate::trace::event("refresh", format_args!("source=center"));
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
        self.refresh_toast_window(cx);
        self.start_ticker(cx);
        cx.notify();
    }

    pub(crate) fn set_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        self.measured_toast = None;
        self.island_page = None;
        self.expanded_stack = expanded && !self.live.is_empty();
        self.pending_toasts.clear();
        self.toast_menu = None;
        self.set_stack_hovered(false, cx);
        if self.expanded_stack {
            let now = cx.background_executor().now();
            for card in &mut self.live {
                card.pause_countdown(now);
            }
        }
        self.fit_toast_window(cx);
    }

    pub(crate) fn dismiss_management(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.toast_menu == Some(id) {
            self.toast_menu = None;
            self.fit_toast_window(cx);
        }
    }

    pub(crate) fn toggle_toast_menu(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.is_live(id) {
            return;
        }
        self.toast_menu = (self.toast_menu != Some(id)).then_some(id);
        if self.toast_menu.is_some() {
            let now = cx.background_executor().now();
            for card in &mut self.live {
                card.pause_countdown(now);
            }
        }
        self.fit_toast_window(cx);
    }

    pub fn set_stack_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.stack_hovered == hovered {
            return;
        }
        if !hovered
            && (self.island_page.as_ref().is_some_and(|p| p.editing())
                || self
                    .live
                    .last()
                    .is_some_and(|card| card.view.read(cx).has_draft(cx)))
        {
            return;
        }
        self.stack_hovered = hovered;
        if !self.expanded_stack && self.toast_menu.is_none() {
            if hovered && !self.redact_for_capture() {
                self.island_page = self.live.last().map(|card| {
                    Box::new(crate::appkit_toast::island::Page::detail(card.item.clone()))
                });
            } else if self.island_page.as_ref().and_then(|p| p.front()).is_some() {
                self.island_page = None;
            }
        }
        if hovered {
            let now = cx.background_executor().now();
            for card in &mut self.live {
                card.pause_countdown(now);
            }
        }
        if let Some(card) = self.live.last() {
            card.view.update(cx, |_, cx| cx.notify());
        }
        self.refresh_toast_window(cx);
    }

    // ── 点击 / 动作 ─────────────────────────────────────────────────────

    pub(crate) fn tap(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let click_url = self.find_item(id).and_then(|item| item.click_url);
        if let Some(url) = click_url {
            cx.open_url(&url);
        }
        if self.log.mark_read(id) {
            self.after_history_change(cx);
        }
    }

    /// 界面上的动作先核对它仍是用户看到的版本，再打开确认或批注。
    pub(crate) fn request_action(
        &mut self,
        card: Uuid,
        index: usize,
        expected: &NotificationAction,
        option: Option<ActionOption>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(card) else {
            return;
        };
        if self.redact_for_capture()
            && self
                .toast_window
                .is_some_and(|handle| handle.window_id() == window.window_handle().window_id())
        {
            return;
        }
        if !self.action_available(&item, expected)
            || item.actions.get(index) != Some(expected)
            || (expected.kind.is_decision()
                && self
                    .log
                    .get(card)
                    .is_some_and(|item| item.resolution.is_some()))
        {
            return;
        }
        if expected.style == crate::model::ActionStyle::Danger
            || (expected.kind.is_decision() && (option.is_some() || !expected.wants_comment))
        {
            let label = option.as_ref().map_or_else(
                || expected.label.clone(),
                |option| format!("{} · {}", expected.label, option.label),
            );
            let reply = window.prompt(
                PromptLevel::Warning,
                &label,
                Some(&item.title),
                &["取消", "确认"],
                cx,
            );
            let expected = expected.clone();
            window
                .spawn(cx, {
                    let center = cx.entity().downgrade();
                    async move |cx| {
                        if reply.await != Ok(1) {
                            return;
                        }
                        let _ = cx.update(|window, cx| {
                            let _ = center.update(cx, |center, cx| {
                                let capture_hidden = center.redact_for_capture()
                                    && center.toast_window.is_some_and(|handle| {
                                        handle.window_id() == window.window_handle().window_id()
                                    });
                                if !capture_hidden
                                    && center.find_item(card).is_some_and(|current| {
                                        current.title == item.title
                                            && current.body_markdown == item.body_markdown
                                            && current.actions.get(index) == Some(&expected)
                                            && center.action_available(&current, &expected)
                                    })
                                {
                                    if let Some(option) = option {
                                        center.select_option(card, index, option, window, cx);
                                    } else {
                                        center.action_clicked(card, index, window, cx);
                                    }
                                }
                            });
                        });
                    }
                })
                .detach();
        } else if let Some(option) = option {
            self.select_option(card, index, option, window, cx);
        } else {
            self.action_clicked(card, index, window, cx);
        }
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
    pub(crate) fn find_item(&self, id: Uuid) -> Option<CardPayload> {
        self.live
            .iter()
            .find(|c| c.item.id == id)
            .map(|c| c.item.clone())
            .or_else(|| self.log.history().iter().find(|c| c.id == id).cloned())
    }

    /// 执行第 `action` 个动作，并把这次决策记进历史。屏上的卡随动作退役
    /// （标已读）；只在历史里的条目只标已读。
    pub(crate) fn perform_action(
        &mut self,
        card: Uuid,
        action: usize,
        comment: Option<String>,
        option: Option<ActionOption>,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_action(
            card,
            Decision {
                action,
                comment,
                option,
                decided_at: ack_store::now_epoch(),
            },
            false,
            cx,
        )
    }

    /// `decided_at` 是决策发生的时刻。重试沿用原时刻：发送方才能按
    /// (notificationID, decidedAt) 认出这是同一次决策的重发，而不是又一次批准。
    fn dispatch_action(
        &mut self,
        card: Uuid,
        decision: Decision,
        retry: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((item, action)) = self.find_item(card).and_then(|item| {
            item.actions
                .get(decision.action)
                .cloned()
                .map(|a| (item, a))
        }) else {
            return;
        };
        if !self.config.ingress.allow_script_requests
            && matches!(action.kind, ActionKind::Script { .. })
        {
            return;
        }
        if matches!(action.kind, ActionKind::Reply)
            && (self.ask_has_ended(card)
                || self.waiters.get(&card).is_some_and(|waiters| {
                    waiters
                        .iter()
                        .all(|w| w.deadline <= cx.background_executor().now())
                }))
        {
            return;
        }
        if action.kind.is_decision()
            && !retry
            && self
                .log
                .get(card)
                .is_some_and(|item| item.resolution.is_some())
        {
            return;
        }
        let decision = Decision {
            // 批注先归一（trim，空 = 没有）再发、再记。
            comment: ack_store::normalize_comment(decision.comment),
            ..decision
        };
        // URL / 回执是同步动作，落盘即有结果；callback 与脚本在后台完成，
        // 结局由 `set_delivery` 写回。
        let delivery = match &action.kind {
            ActionKind::Url { url } => match parse_ack(url) {
                Some((token, label, _)) => {
                    self.record_ack(&token, &label, &action, item.id, &decision)
                }
                None => {
                    cx.open_url(url);
                    DeliveryState::Done
                }
            },
            ActionKind::Callback { url } => {
                self.send_callback(url.clone(), &action, item.id, &decision, cx);
                DeliveryState::Pending
            }
            ActionKind::Script { name, args } => {
                self.schedule_hook(
                    name.clone(),
                    args.clone(),
                    action.label.clone(),
                    &decision,
                    &item,
                    cx,
                );
                DeliveryState::Pending
            }
            // 纯回答：没有出口可失败，决策即送达。
            ActionKind::Reply => DeliveryState::Done,
            // 切应用：不是决策，没有东西要回传；点一次切一次。
            ActionKind::FocusApp { bundle_id } => {
                crate::platform::focus_app(bundle_id);
                DeliveryState::Done
            }
        };
        // 只有决策（callback / 脚本 / ack / 纯回答）写进历史：普通链接点几次都行，
        // 记下来只会让按钮在点过一次之后被禁用。
        if action.kind.is_decision()
            && let Some(stored) = self.log.get_mut(card)
        {
            stored.remind_at = None;
            stored.resolution = Some(ActionResolution::recorded(decision, action.label, delivery));
        }
        if self.is_live(card) {
            self.retire(card, DismissReason::Action, cx);
        } else {
            self.log.mark_read(card);
            self.after_history_change(cx);
        }
        match self.log.get(card).and_then(|item| item.resolution.clone()) {
            Some(resolution) => self.announce_decision(card, &resolution),
            // 纯链接不是决策，但等这张卡的人仍要有个说法。
            None => self.wake_waiters(card, AskOutcome::Dismissed(DismissReason::Action)),
        }
    }

    /// 回执落盘 + WS 扇出。写盘失败只降 persisted，事件照发——「点了」这个
    /// 事实不因落盘失败而消失。挑中的选项跟着回执一起走。返回投递状态。
    fn record_ack(
        &self,
        token: &str,
        url_label: &str,
        action: &NotificationAction,
        notification_id: Uuid,
        decision: &Decision,
    ) -> DeliveryState {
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
            decided_at: ack_store::epoch_to_reference(decision.decided_at),
            comment: decision.comment.clone(),
            option: decision.option.clone(),
        };
        let persisted = match self.ack_store.write(&receipt) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("[ack] 回执写盘失败（token={token}）：{e}");
                false
            }
        };
        // 帧 = epoch 秒（Swift ackDidRecord 同款的不对称）。
        let mut frame = json!({
            "type": "ack",
            "token": token,
            "label": label,
            "notificationID": notification_id.to_string(),
            "decidedAt": decision.decided_at,
            "persisted": persisted,
        });
        if let Some(option) = &decision.option {
            frame["option"] = json!({"label": option.label, "value": option.value});
        }
        self.hub.send(&frame.to_string());
        if persisted {
            DeliveryState::Done
        } else {
            DeliveryState::Failed {
                reason: "回执写盘失败".into(),
            }
        }
    }

    /// callback 动作：App 自己 POST 决策到发送方端点。结局回到
    /// `finish_delivery`——失败必须出声：丢掉的批准比吵人的通知更糟。
    fn send_callback(
        &self,
        url: String,
        action: &NotificationAction,
        notification_id: Uuid,
        decision: &Decision,
        cx: &mut Context<Self>,
    ) {
        let body = callback_body(
            action,
            notification_id,
            decision.comment.clone(),
            decision.option.as_ref(),
            decision.decided_at,
        );
        let client = cx.http_client();
        let target = url.clone();
        let label = action.label.clone();
        cx.spawn(async move |this, cx| {
            let request = client.post_json(&url, body.to_string().into());
            let result = cx.background_executor().spawn(request).await;
            let outcome = match result {
                Ok(response) if response.status().is_success() => Ok(()),
                Ok(response) => Err(format!("HTTP {}", response.status().as_u16())),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |center, cx| {
                center.finish_delivery(notification_id, outcome, &label, &target, cx)
            });
        })
        .detach();
    }

    /// callback 的结局：成功只把决策标成已送达；失败记下原因，并推一张带
    /// 「重试」的诊断卡。
    fn finish_delivery(
        &mut self,
        id: Uuid,
        outcome: Result<(), String>,
        label: &str,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(()) => self.set_delivery(id, DeliveryState::Done, cx),
            Err(reason) => {
                eprintln!("[callback] 动作回调失败（{label}）：{reason}");
                let body = format!("**{label}** 的回调未能送达 `{target}`\n\n{reason}");
                self.delivery_failed(id, reason, "动作回调失败", body, cx);
            }
        }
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
        let Some(item) = self.find_item(card) else {
            return;
        };
        let Some(expected) = item.actions.get(action).cloned() else {
            return;
        };
        self.take_comment();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("写一句批注…"));
        let subscription = cx.subscribe_in(&input, window, {
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.submit_comment(card, window, cx);
                }
            }
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        self.comment = Some(CommentDraft {
            title: item.title,
            body: item.body_markdown,
            card,
            action,
            expected,
            option,
            input,
            _subscription: subscription,
        });
        self.fit_toast_window(cx);
        cx.notify();
    }

    pub fn submit_comment(&mut self, card: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.comment.as_ref().is_none_or(|draft| draft.card != card) {
            return;
        }
        let Some(draft) = self.comment.take() else {
            return;
        };
        let comment = draft.input.read(cx).value().to_string();
        let capture_hidden = self.redact_for_capture()
            && self
                .toast_window
                .is_some_and(|handle| handle.window_id() == window.window_handle().window_id());
        if !capture_hidden
            && self.find_item(card).is_some_and(|item| {
                item.title == draft.title
                    && item.body_markdown == draft.body
                    && item.actions.get(draft.action) == Some(&draft.expected)
                    && self.action_available(&item, &draft.expected)
            })
        {
            self.perform_action(card, draft.action, Some(comment), draft.option, cx);
        }
        self.fit_toast_window(cx);
        cx.notify();
    }

    pub fn cancel_comment(&mut self, cx: &mut Context<Self>) {
        self.take_comment();
        self.fit_toast_window(cx);
        cx.notify();
    }

    fn take_comment(&mut self) {
        self.comment = None;
    }

    pub(crate) fn comment_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.comment
            .as_ref()
            .is_some_and(|draft| draft.input.focus_handle(cx).is_focused(window))
    }

    // ── 寿命时钟 ────────────────────────────────────────────────────────

    fn update_next_reminder(&mut self) {
        self.next_reminder = self
            .history()
            .iter()
            .filter_map(|item| item.remind_at)
            .min_by(f64::total_cmp);
    }

    pub(crate) fn can_remind(&self, id: Uuid) -> bool {
        !self.has_waiters(id)
            && self.log.get(id).is_some_and(|item| {
                item.resolution.is_none()
                    && !item
                        .actions
                        .iter()
                        .any(|a| matches!(a.kind, ActionKind::Reply))
            })
    }

    pub(crate) fn remind(&mut self, id: Uuid, minutes: Option<u32>, cx: &mut Context<Self>) {
        if !self.can_remind(id) {
            return;
        }
        let Some(item) = self.log.get_mut(id) else {
            return;
        };
        item.remind_at = minutes.map(|m| now_secs() + 60. * f64::from(m));
        if minutes.is_some() {
            self.retire_with_read_state(id, DismissReason::Closed, true, cx);
        }
        self.after_history_change(cx);
        self.start_ticker(cx);
    }

    fn fire_reminders(&mut self, epoch: f64, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .history()
            .iter()
            .filter(|item| item.remind_at.is_some_and(|at| at <= epoch))
            .map(|item| item.id)
            .collect();
        for id in ids {
            let Some(mut item) = self.log.get(id).cloned() else {
                continue;
            };
            item.remind_at = None;
            item.withheld = self.withhold(&item, cx.background_executor().now());
            self.log.replace(id, item.clone());
            self.log.mark_unread(id);
            if !item.withheld && !self.is_live(id) {
                self.present(item, cx)
            }
        }
        self.after_history_change(cx);
    }

    fn needs_clock(&self) -> bool {
        self.next_reminder.is_some() || self.silenced_until.is_some()
            || !self.group_silence.is_empty()
            || !self.waiters.is_empty()
            // 定时静默的边界要有人盯着：到点得告诉订阅者状态变了。
            || self.config.quiet_hours.enabled
            || self.scheduler.is_active()
            || (self.config.privacy.redact_when_captured && (!self.live.is_empty() || self.island_page.is_some()))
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
        let captured = self.redact_for_capture();
        if self.capture_active != captured {
            self.capture_active = captured;
            if captured {
                self.toast_menu = None;
            }
            self.fit_toast_window(cx);
            self.refresh_toast_window(cx);
            cx.notify();
        }
        if self.next_reminder.is_some_and(|at| at <= now_secs()) {
            self.fire_reminders(now_secs(), cx);
        }
        let mut silence_changed = false;
        if self.silenced_until.is_some_and(|t| t <= now) {
            self.silenced_until = None;
            silence_changed = true;
        }
        let before = self.group_silence.len();
        self.group_silence.retain(|_, until| *until > now);
        // 定时静默跨过边界（进窗口 / 出窗口）也是一次状态变化。
        let quiet = self.quiet_hours_active();
        if quiet != self.quiet_now {
            self.quiet_now = quiet;
            silence_changed = true;
        }
        if silence_changed || self.group_silence.len() != before {
            self.quiet_summary(cx);
            self.refresh_toast_window(cx);
            self.broadcast_unread();
            self.broadcast_silence(cx);
            cx.notify();
        }
        let stack_hovered = self.stack_hovered
            || self.expanded_stack
            || self.island_page.is_some()
            || self.toast_menu.is_some();
        let comment_card = self.comment.as_ref().map(|draft| draft.card);
        let option_card = self.option_menu_open.map(|(card, _)| card);
        let held_by_stack = |card: &LiveCard| {
            stack_hovered || comment_card == Some(card.item.id) || option_card == Some(card.item.id)
        };
        let before = self.live.last().map(LiveCard::countdown);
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
                card.pause_countdown(now);
            } else {
                if card.deadline.is_none() {
                    card.deadline = Some(now + remaining);
                }
                if card.deadline.is_some_and(|deadline| deadline <= now) {
                    expired.push(card.item.id);
                }
            }
        }
        if before != self.live.last().map(LiveCard::countdown)
            || self.live.last().is_some_and(|card| card.deadline.is_some())
        {
            self.refresh_toast_window(cx);
        }
        for id in expired {
            self.retire(id, DismissReason::TimedOut, cx);
        }
        self.run_due_schedules(now, cx);
        self.check_escalations(now, cx);
        // 等待者到期：一张卡上可以有好几个等的人，各自的截止不同。
        let mut timed_out: Vec<(Uuid, Vec<Waiter>)> = Vec::new();
        for (id, waiters) in &mut self.waiters {
            let (gone, kept): (Vec<Waiter>, Vec<Waiter>) = std::mem::take(waiters)
                .into_iter()
                .partition(|w| w.deadline <= now);
            *waiters = kept;
            if !gone.is_empty() {
                timed_out.push((*id, gone));
            }
        }
        self.waiters.retain(|_, waiters| !waiters.is_empty());
        if !self.waiters.is_empty()
            && self.waiters.values().flatten().any(|w| {
                w.deadline.saturating_duration_since(now).subsec_millis() < TICK.as_millis() as u32
            })
        {
            for card in &self.live {
                if self.has_waiters(card.item.id) {
                    card.refresh_view(cx);
                }
            }
            self.refresh_toast_window(cx);
            cx.notify();
        }
        if !timed_out.is_empty() {
            if self.comment.as_ref().is_some_and(|draft| {
                matches!(draft.expected.kind, ActionKind::Reply) && self.ask_has_ended(draft.card)
            }) {
                self.take_comment();
            }
            self.fit_toast_window(cx);
            self.refresh_toast_window(cx);
            cx.notify();
        }
        for (id, waiters) in timed_out {
            for waiter in waiters {
                self.answer(id, waiter.sink, &AskOutcome::TimedOut);
            }
        }
        self.ticking = self.needs_clock();
        self.ticking
    }

    /// 升级转发：critical 的卡挂了太久还没人理，就转发到 webhook。
    ///
    /// 只转**还没决策**的卡（`resolution` 是空的）：已经批准或驳回过的，
    /// 转出去只是骚扰。每张卡只转一次。
    fn check_escalations(&mut self, now: Instant, cx: &mut Context<Self>) {
        let Some((webhook, token)) = self.config.escalation.target() else {
            return;
        };
        let after = Duration::from_secs(self.config.escalation.after_seconds.max(1) as u64);
        let mut to_forward = Vec::new();
        for card in &mut self.live {
            if card.escalated
                || card.item.sensitive
                || card.item.urgency != Urgency::Critical
                || card.item.resolution.is_some()
                || now.saturating_duration_since(card.shown_at) < after
            {
                continue;
            }
            card.escalated = true;
            to_forward.push(card.item.clone());
        }
        for item in to_forward {
            self.forward_escalation(&item, webhook, token, cx);
        }
    }

    /// 把一条没人理的 critical 通知 POST 出去。失败只记日志：转发失败不该
    /// 影响通知中心自己的行为。
    ///
    /// 用 `ureq` 而不是 `cx.http_client()`：转发要带自定义的
    /// `Authorization` 头，而组件库的 `post_json` 不给自定义头的机会。
    /// 请求跑在后台线程上，不占 GPUI 主线程。
    fn forward_escalation(
        &self,
        item: &CardPayload,
        webhook: &str,
        token: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let body = json!({
            "id": item.id.to_string(),
            "title": item.title,
            "body": item.body_markdown,
            "group": item.group,
            "tags": item.tags,
            "escalatedAt": now_secs(),
        })
        .to_string();
        let webhook = webhook.to_owned();
        let token = token.map(str::to_owned);
        // background_spawn = 纯后台、不回主线程：日志写完就完。
        cx.background_spawn(async move {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(10))
                .timeout_write(Duration::from_secs(10))
                .build();
            let mut request = agent.post(&webhook);
            request = request.set("Content-Type", "application/json");
            if let Some(token) = &token {
                request = request.set("Authorization", &format!("Bearer {token}"));
            }
            match request.send_string(&body) {
                Ok(response) if (200..300).contains(&response.status()) => {}
                Ok(response) => {
                    eprintln!("[escalation] 转发失败：HTTP {}", response.status());
                }
                Err(error) => eprintln!("[escalation] 转发失败：{error}"),
            }
        })
        .detach();
    }

    /// 到点的定时探针：在后台跑脚本，脚本自己决定推不推通知。
    ///
    /// 脚本失败时推一张诊断卡——静默失败等于没跑，用户以为探针还在工作。
    fn run_due_schedules(&mut self, now: Instant, cx: &mut Context<Self>) {
        for name in self.scheduler.due(now) {
            let Some(schedule) = self
                .config
                .schedules
                .iter()
                .find(|schedule| schedule.name == name)
                .cloned()
            else {
                continue;
            };
            // 排下一次（在跑之前排）：脚本跑很久也不会连着触发。
            self.scheduler
                .schedule_next(&name, &schedule, now, crate::schedule::local_minute());
            self.run_schedule(&schedule, cx);
        }
    }

    /// 跑一个定时探针。脚本在后台线程跑，结果回来再处理。
    fn run_schedule(&self, schedule: &crate::schedule::Schedule, cx: &mut Context<Self>) {
        let script_name = schedule.script.clone();
        let input = schedule.input();
        let notify_on_failure = schedule.notify_on_failure;
        // 闭包要 'static：计划自己带一份。
        let schedule = schedule.clone();
        let engine = self.scripts.clone();
        let bridge = self.bridge.clone();
        let task = spawn_script(cx, move || {
            let mut host = BridgeHost { bridge };
            engine.execute(&script_name, input, crate::script::JOB_TIMEOUT, &mut host)
        });
        cx.spawn(async move |this, cx| {
            let output = task.await;
            let _ = this.update(cx, |center, cx| {
                center.finish_schedule(&schedule, output, notify_on_failure, cx)
            });
        })
        .detach();
    }

    /// 探针跑完：成功就安静（脚本自己推了通知）；失败推一张诊断卡。
    fn finish_schedule(
        &mut self,
        schedule: &crate::schedule::Schedule,
        output: ScriptOutput,
        notify_on_failure: bool,
        cx: &mut Context<Self>,
    ) {
        if output.ok {
            self.hub.send(
                &json!({
                    "type": "scheduleRan",
                    "name": schedule.name,
                    "ok": true,
                })
                .to_string(),
            );
            return;
        }
        let reason = output.error.clone().unwrap_or_else(|| "脚本失败".into());
        eprintln!("[schedule] 探针 `{}` 失败：{reason}", schedule.name);
        self.hub.send(
            &json!({
                "type": "scheduleRan",
                "name": schedule.name,
                "ok": false,
                "error": reason,
            })
            .to_string(),
        );
        if !notify_on_failure {
            return;
        }
        let body = script::failure_markdown(
            &format!("探针「{}」的脚本 `{}` 失败", schedule.name, schedule.script),
            &output.logs,
        );
        let card = CardPayload {
            body_markdown: body,
            tags: vec!["schedule".into()],
            ..CardPayload::minimal(format!("定时探针失败：{}", schedule.name))
        };
        self.deliver(card, cx);
    }

    // ── 横幅窗口几何 ────────────────────────────────────────────────────

    /// 下拉菜单展开/收起。展开时横幅窗口要长高一点，否则菜单被窗口裁掉。
    /// `action` 是这张卡上第几个动作的下拉——它决定菜单有几项。
    pub fn set_option_menu_open(
        &mut self,
        card: Uuid,
        action: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let next = open.then_some((card, action));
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
        if self.config.toast_position().is_bottom() {
            return 0.0;
        }
        let Some((card, index)) = self.option_menu_open else {
            return 0.0;
        };
        // 卡已经离屏（菜单开着时到期或被收掉）就不再为它留高度。
        let count = self
            .live
            .iter()
            .find(|c| c.item.id == card)
            .and_then(|c| c.item.actions.get(index))
            .map(|action| action.options.len())
            .unwrap_or(0);
        if count == 0 {
            return 0.0;
        }
        count as f32 * crate::card::MENU_ITEM_HEIGHT
            + crate::card::MENU_PADDING
            + crate::card::MENU_MARGIN
    }

    pub(crate) fn record_toast_height(&mut self, id: Uuid, height: f32, cx: &mut Context<Self>) {
        if self.expanded_stack || self.live.last().is_none_or(|c| c.item.id != id) || height <= 0. {
            return;
        }
        if self.measured_toast == Some((id, height)) {
            return;
        }
        self.measured_toast = Some((id, height));
        self.fit_toast_window(cx);
    }

    /// 没卡 = 隐藏线。有卡 = 层叠堆露出的高度，并且不超过屏幕可见高度。
    /// 变矮先按住 `TOAST_SHRINK_HOLD`，让后面的卡片先升一格，窗口再跟着收。
    /// 变高（新卡、选项菜单）立刻生效。底部锚点例外：gpui 不能移动窗口，
    /// 缩高会让栈底上浮，所以底部窗口保持屏幕高，卡片由组件贴在窗口底部。
    /// 请求本轮结束前贴合一次窗口。同一轮里的连续投递、测高回传和菜单
    /// 变化只排一次，真正执行时按当时的状态算出最终尺寸，去重后只调一次窗口。
    fn fit_toast_window(&mut self, cx: &mut Context<Self>) {
        if self.toast_fit_pending {
            return;
        }
        self.toast_fit_pending = true;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |center, cx| center.flush_toast_fit(cx));
        });
    }

    fn flush_toast_fit(&mut self, cx: &mut Context<Self>) {
        self.toast_fit_pending = false;
        self.apply_toast_fit(cx);
    }

    fn apply_toast_fit(&mut self, cx: &mut Context<Self>) {
        let Some(window) = self.toast_window else {
            return;
        };
        if self.uses_appkit() {
            // 折叠态只让 NSPanel 接收鼠标，GPUI 窗口留给展开列表。
            if self.toast_height != Some(TOAST_HIDDEN_H) {
                let width = self.config.toast.width;
                if window
                    .update(cx, |_, window, _| {
                        window.resize(size(px(width), px(TOAST_HIDDEN_H)));
                        window.refresh();
                    })
                    .is_err()
                {
                    self.fit_toast_window(cx);
                    return;
                }
                self.toast_height = Some(TOAST_HIDDEN_H);
            }
            if self.native_toast.is_none()
                && (!self.live.is_empty()
                    || self.config.toast.backend == crate::config::ToastBackend::Island)
            {
                self.native_toast = Some(crate::appkit_toast::Panel::live(
                    self.config.toast.backend,
                    cx,
                ));
            }
            if let Some(panel) = &self.native_toast {
                panel.refresh(self, cx, true);
            }
            return;
        }
        self.native_toast = None;
        #[cfg(test)]
        {
            self.toast_fit_count += 1;
        }
        let screen = window
            .update(cx, |_, window, cx| toast_screen_limit(window, cx))
            .unwrap_or(900.0);
        let radius_lg = window
            .update(cx, |_, _, cx| f32::from(Theme::global(cx).radius_lg))
            .unwrap_or(8.0);
        // 这一轮的高度来自前卡实测还是开窗前的估算。
        let mut from_measurement = false;
        let raw = if self.live.is_empty() {
            TOAST_HIDDEN_H
        } else if self.config.toast_position().is_bottom() {
            screen
        } else if self.expanded_stack {
            let count = self.live.len() - self.pending_toasts.len();
            (90. + count as f32 * 160.).min(screen * 0.8)
        } else {
            // 菜单开着就长高一点：菜单画在窗口里，窗口不够高会被裁掉。
            let extra = self.option_menu_extra_height();
            let heights = match self.measured_toast {
                Some((id, h)) if self.live.last().is_some_and(|c| c.item.id == id) => {
                    from_measurement = true;
                    vec![h; self.live.len().min(VISIBLE_STACK)]
                }
                _ => self.pending_card_heights(),
            };
            let fitted = Self::fitted_toast_height(&heights, screen, &self.config.toast, radius_lg);
            (fitted + extra).min(screen)
        };
        // 首帧测高回传：窗口还停在开窗前的估算高度上，这一帧卡片 opacity 是 0。
        // 直接改成实测高度，不等 hold。等到 700ms 后再收，卡片早已完全可见，
        // setContentSize 之后旧帧会被 WindowServer 按新高度压扁一到两帧，
        // 看起来就是闪一下。已经有 hold 说明后面的卡还在往上弹，照旧按住。
        let corrects_estimate =
            from_measurement && self.toast_height_estimated && self.toast_shrink.is_none();
        let decision = if self.expanded_stack
            || cx.reduce_motion()
            || (self.config.toast_position().is_bottom() && raw != TOAST_HIDDEN_H)
            || corrects_estimate
        {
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
            if height_changed {
                window.resize(size(px(width), px(height)));
            }
            window.refresh();
        });
        if updated.is_ok() {
            crate::trace::event(
                "fit",
                format_args!(
                    "height={:.1} resize={} live={} expanded={} from={} hold={}",
                    height,
                    height_changed,
                    self.live.len(),
                    self.expanded_stack,
                    if from_measurement {
                        "measured"
                    } else {
                        "estimate"
                    },
                    if corrects_estimate {
                        "bypassed"
                    } else if decision.arm.is_some() {
                        "armed"
                    } else if self.toast_shrink.is_some() {
                        "held"
                    } else {
                        "none"
                    }
                ),
            );
            if height_changed {
                #[cfg(test)]
                {
                    self.toast_resize_count += 1;
                }
            }
            // 估算高度只有被实测确认（高度对上、也没被 hold 按住）才算落地。
            if height_changed || (from_measurement && self.toast_shrink.is_none()) {
                self.toast_height_estimated = !from_measurement;
            }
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
        if let Some(page) = &self.island_page {
            if let Some(id) = page.front()
                && page.current(self).is_none()
            {
                self.island_page = self
                    .find_item(id)
                    .map(|item| Box::new(crate::appkit_toast::island::Page::detail(item)));
            }
            self.fit_toast_window(cx)
        }
        self.update_next_reminder();
        if self.next_reminder.is_some() {
            self.start_ticker(cx)
        }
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
        let previous = self.save_task.take();
        self.save_task = Some(cx.background_spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            if let Err(e) = store.save(&log) {
                eprintln!("[history] 保存失败：{e}");
            }
        }));
    }
}

/// 共享时清除横幅内容和动作，历史仍保留原文。
pub(crate) fn redact(item: &mut CardPayload) {
    item.title = "通知（内容已隐藏）".into();
    item.body_markdown.clear();
    item.island = None;
    item.actions.clear();
    item.group = None;
    item.source = None;
    item.task_state = None;
    item.script = None;
    item.tags.clear();
    item.click_url = None;
    item.retry_of = None;
}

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

    fn update(&mut self, id: &str, fields: Value) -> String {
        let Some(bridge) = &self.bridge else {
            return "rejected: 通知中心不可用".into();
        };
        let Ok(id) = uuid::Uuid::parse_str(id) else {
            return "rejected: id 不是 uuid".into();
        };
        let patch = match crate::validator::validate_patch(fields.to_string().as_bytes()) {
            Ok(patch) => patch,
            Err((_, error)) => {
                return format!(
                    "rejected: {}",
                    error["error"].as_str().unwrap_or("补丁不合法")
                );
            }
        };
        match bridge.update_card(id, patch) {
            Some(true) => "updated".into(),
            Some(false) => "rejected: 没有这张卡".into(),
            None => "rejected: 通知中心不可用".into(),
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

/// 横幅窗口从可见区上沿能长到的高度。窗口顶到菜单栏下沿、下沿贴 Dock，
/// 所以上限就是可见区高；卡片离边的 margin 由视图锚点留，不在这里扣。
fn toast_screen_limit(window: &Window, cx: &App) -> f32 {
    window
        .display(cx)
        .or_else(|| cx.primary_display())
        .map(|display| f32::from(display.visible_bounds().size.height))
        .unwrap_or(900.0)
        .max(TOAST_HIDDEN_H)
}

/// callback 的请求体。用户在下拉列表里挑的那一项跟着决策一起送回去——
/// 发送方要知道自己被批准的是哪一项。没挑过就没有 `option` 这个键。
/// `decided_at` 由调用方给（重试沿用原时刻），这里不自己取当前时间。
pub fn callback_body(
    action: &NotificationAction,
    notification_id: Uuid,
    comment: Option<String>,
    option: Option<&ActionOption>,
    decided_at: f64,
) -> Value {
    let mut body = json!({
        "label": action.label,
        "notificationID": notification_id.to_string(),
        "decidedAt": decided_at,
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
        theme.notification.placement = toast_anchor(config.toast_position());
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
        // 三张 54：两条 peek + 一张卡高 + 离边 8 + 上沿 12 + 阴影 16。
        let three = [54.0, 54.0, 54.0];
        assert_eq!(
            NotificationCenter::fitted_toast_height(&three, 900.0, &toast, 8.0),
            14.0 * 2.0 + 54.0 + 8.0 + 12.0 + 16.0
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
    fn island_hover_limits_history_and_preserves_drafts(cx: &mut TestAppContext) {
        use crate::appkit_toast::{ENTER, LEAVE, WAKE, handle_event, island};
        let actor = center(cx);
        let id = actor.update(cx, |c, cx| {
            c.config.toast.backend = crate::config::ToastBackend::Island;
            let mut ids = vec![];
            for i in 0..7 {
                let note = item(&format!("通知 {i}"));
                ids.push(note.id);
                c.deliver(note, cx);
            }
            let id = ids[6];
            handle_event(c, id, ENTER, cx);
            let page = c.island_page.as_ref().unwrap();
            let mut rows = vec![];
            let data = page.render(c, cx, &mut rows);
            assert_eq!(data["manage"], true);
            assert_eq!(rows, [ids[5], ids[4], ids[3], ids[2]]);
            island::handle(c, page.token, LEAVE, None, String::new(), cx);
            assert!(c.island_hidden && c.island_page.is_none() && c.is_live(id));
            c.close_banner(id, false, cx);
            handle_event(c, Uuid::nil(), WAKE, cx);
            let page = c.island_page.as_ref().unwrap();
            assert!(page.front().is_none(), "较旧的横幅不能顶替最新的历史记录");
            island::handle(c, page.token, LEAVE, None, String::new(), cx);
            for id in &ids[..6] {
                c.close_banner(*id, false, cx);
            }
            handle_event(c, Uuid::nil(), WAKE, cx);
            let page = c.island_page.as_ref().unwrap();
            rows.clear();
            let data = page.render(c, cx, &mut rows);
            assert_eq!(data["buttons"].as_array().unwrap().len(), 5);
            assert_eq!(rows, [ids[6], ids[5], ids[4], ids[3], ids[2]]);
            assert_eq!(c.history().len(), 7);
            island::handle(c, page.token, LEAVE, None, String::new(), cx);
            assert!(c.island_hidden);
            let mut note = item("审批");
            note.timeout = Some(1.0);
            let mut action = callback_action("批准", vec![]);
            action.wants_comment = true;
            note.actions = vec![action];
            let id = note.id;
            c.deliver(note, cx);
            assert!(!c.island_hidden);
            handle_event(c, id, ENTER, cx);
            let page = c.island_page.as_ref().unwrap();
            island::handle(c, page.token, LEAVE, None, "草稿".into(), cx);
            c.live.last_mut().unwrap().hold_until = None;
            id
        });
        cx.background_executor.advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        actor.update(cx, |c, cx| {
            c.tick(cx);
            assert!(c.is_live(id) && c.island_page.is_some() && !c.island_hidden);
        });
    }

    #[gpui_kit::test]
    fn island_reply_and_history_navigate_independently(cx: &mut TestAppContext) {
        use crate::appkit_toast::{EXPAND, handle_event, island};
        use crate::history_view::HistoryFilter;

        fn click(
            c: &mut NotificationCenter,
            label: &str,
            cx: &mut Context<NotificationCenter>,
        ) -> Uuid {
            assert!(!c.expanded_stack && c.uses_appkit());
            let p = c.island_page.as_ref().unwrap();
            let token = p.token;
            let mut rows = vec![];
            let data = p.render(c, cx, &mut rows);
            let button = data["buttons"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b[1].as_str().unwrap().ends_with(label))
                .unwrap();
            island::handle(
                c,
                token,
                button[0].as_i64().unwrap() as i32,
                rows.get((button[0].as_i64().unwrap() - island::ROW as i64) as usize)
                    .copied(),
                "同意".into(),
                cx,
            );
            token
        }
        center(cx).update(cx, |c, cx| {
            c.config.toast.backend = crate::config::ToastBackend::Island;
            let mut ask = item("部署");
            let id = ask.id;
            let mut action = reply_action(
                "批准",
                vec![option("预发", "staging"), option("生产", "prod")],
            );
            action.wants_comment = true;
            ask.actions = vec![action];
            c.ask(ask, Duration::from_secs(30), WaitSink::Broadcast, cx);
            handle_event(c, id, crate::appkit_toast::ENTER, cx);
            let form = |c: &NotificationCenter, cx: &App| {
                c.island_page.as_ref().unwrap().render(c, cx, &mut vec![])
            };
            let before = form(c, cx);
            let page = c.island_page.as_ref().unwrap();
            island::handle(
                c,
                page.token,
                crate::appkit_toast::LEAVE,
                None,
                "在写".into(),
                cx,
            );
            assert!(c.island_page.is_some());
            let page = c.island_page.as_ref().unwrap();
            island::handle(
                c,
                page.token,
                crate::appkit_toast::LEAVE,
                None,
                String::new(),
                cx,
            );
            assert!(c.island_page.is_none());
            handle_event(c, id, crate::appkit_toast::ENTER, cx);
            assert_eq!(before["needsChoice"], true);
            assert!(before["comment"].is_string());
            click(c, "确认批准", cx);
            assert!(c.has_waiters(id));
            click(c, "预发", cx);
            let old = click(c, "生产", cx);
            let after = form(c, cx);
            let page = c.island_page.as_ref().unwrap();
            island::handle(
                c,
                page.token,
                crate::appkit_toast::LEAVE,
                None,
                String::new(),
                cx,
            );
            assert!(c.island_page.is_some());
            assert_eq!(after["needsChoice"], false);
            assert_eq!(before["comment"], after["comment"]);
            assert_eq!(after["selected"], after["buttons"][1][0]);
            island::handle(c, old, EXPAND, None, String::new(), cx);
            assert!(c.has_waiters(id));
            click(c, "确认批准", cx);
            let result = c.history()[0].resolution.as_ref().unwrap();
            assert_eq!(result.comment.as_deref(), Some("同意"));
            assert_eq!(result.option, Some(option("生产", "prod")));
            assert!(c.island_page.is_none() && c.live().is_empty());
            c.show_island(Some(island::Page::history(HistoryFilter::All)), cx);
            click(c, "部署", cx);
            let page = c.island_page.as_ref().unwrap();
            assert_eq!(page.render(c, cx, &mut vec![])["title"], "部署");
            island::handle(c, page.token, EXPAND, None, String::new(), cx);
            let page = c.island_page.as_ref().unwrap();
            assert_eq!(page.render(c, cx, &mut vec![])["source"], "通知历史");
            c.config.focus_mode = crate::config::FocusMode::Presentation;
            assert!(!page.render(c, cx, &mut vec![]).to_string().contains("部署"));
            c.config.focus_mode = crate::config::FocusMode::Daily;
            c.show_island(None, cx);
            let mut ask = item("审批");
            let id = ask.id;
            let mut reject = reply_action("驳回", vec![]);
            reject.wants_comment = true;
            reject.style = ActionStyle::Danger;
            ask.actions = vec![reply_action("允许", vec![]), reject];
            c.ask(ask, Duration::from_secs(30), WaitSink::Broadcast, cx);
            handle_event(c, id, crate::appkit_toast::ENTER, cx);
            assert!(form(c, cx)["comment"].is_string());
            assert_eq!(form(c, cx)["buttons"].as_array().unwrap().len(), 2);
            click(c, "驳回", cx);
            assert_eq!(form(c, cx)["danger"], true);
            island::handle(
                c,
                c.island_page.as_ref().unwrap().token,
                EXPAND,
                None,
                String::new(),
                cx,
            );
            assert!(c.island_page.is_none());
            assert!(c.has_waiters(id));
            handle_event(c, id, crate::appkit_toast::ENTER, cx);
            click(c, "允许", cx);
            click(c, "确认允许", cx);
            assert!(
                c.history()
                    .last()
                    .unwrap()
                    .resolution
                    .as_ref()
                    .unwrap()
                    .comment
                    .is_none()
            );
        });
    }

    #[gpui_kit::test]
    fn native_hover_shows_plain_choices_without_an_input(cx: &mut TestAppContext) {
        use crate::appkit_toast::{ENTER, LEAVE, handle_event, island};
        use crate::config::ToastBackend;
        for backend in [ToastBackend::Island, ToastBackend::AppKit] {
            center(cx).update(cx, |c, cx| {
                c.config.toast.backend = backend;
                let mut note = item("发布");
                note.actions = vec![callback_action(
                    "部署",
                    vec![option("预发", "stage"), option("生产", "prod")],
                )];
                let id = note.id;
                c.deliver(note, cx);
                assert!(c.island_page.is_none());
                handle_event(c, id, ENTER, cx);
                let page = c.island_page.as_ref().unwrap();
                let data = page.render(c, cx, &mut vec![]);
                assert!(data["comment"].is_null());
                assert_eq!(data["buttons"][0][1], "预发");
                assert_eq!(data["buttons"][1][1], "生产");
                island::handle(c, page.token, LEAVE, None, String::new(), cx);
                assert!(c.island_page.is_none() && c.is_live(id));
            });
        }
    }

    #[gpui_kit::test]
    fn native_events_expand_collapse_and_protect_pending_replies(cx: &mut TestAppContext) {
        use crate::appkit_toast::{CLOSE, EXPAND, handle_event};
        let actor = center(cx);
        actor.update(cx, |c, cx| {
            c.config.toast.backend = crate::config::ToastBackend::AppKit;
            let first = item("展开");
            let id = first.id;
            c.deliver(first, cx);
            handle_event(c, id, EXPAND, cx);
            assert!(c.expanded_stack && !c.uses_appkit());
            handle_event(c, id, CLOSE, cx);
            assert!(c.is_live(id));
            c.set_expanded(false, cx);
            assert!(c.uses_appkit());
            handle_event(c, id, CLOSE, cx);
            assert!(!c.is_live(id));
            let mut ask = item("批准？");
            ask.actions = vec![reply_action("批准", vec![])];
            let pending = ask.id;
            c.ask(ask, Duration::from_secs(30), WaitSink::Broadcast, cx);
            handle_event(c, id, CLOSE, cx);
            assert!(c.uses_appkit());
            handle_event(c, pending, CLOSE, cx);
            assert!(c.expanded_stack && c.is_live(pending) && c.has_waiters(pending));
        });
    }

    #[gpui_kit::test]
    fn native_management_keeps_the_front_and_rechecks_each_operation(cx: &mut TestAppContext) {
        use crate::appkit_toast::{MORE, MUTE, REMIND, UNMUTE, UNREAD, handle_event};
        let actor = center(cx);
        actor.update(cx, |c, cx| {
            c.config.toast.backend = crate::config::ToastBackend::AppKit;
            let mut first = item("构建");
            first.group = Some("ci".into());
            let id = first.id;
            c.deliver(first, cx);
            handle_event(c, id, REMIND + 5, cx);
            assert!(c.is_live(id), "未打开菜单的过期点击无效");
            handle_event(c, id, MORE, cx);
            c.deliver(item("新消息"), cx);
            assert_eq!(c.live.last().unwrap().item.id, id);
            handle_event(c, id, MUTE, cx);
            assert!(c.is_group_silenced("ci", cx.background_executor().now()));
            assert!(c.toast_menu.is_none() && c.is_live(id));
            handle_event(c, id, MORE, cx);
            handle_event(c, id, MUTE, cx);
            assert_eq!(c.toast_menu, Some(id), "不能重复执行已失效的静音动作");
            handle_event(c, id, UNMUTE, cx);
            assert!(!c.is_group_silenced("ci", cx.background_executor().now()));
            handle_event(c, id, MORE, cx);
            handle_event(c, id, REMIND + 9, cx);
            assert!(c.log.get(id).unwrap().remind_at.is_none());
            handle_event(c, id, REMIND + 15, cx);
            assert!(!c.is_live(id));
            assert!(c.log.get(id).unwrap().remind_at.is_some());
            let other = c.live.last().unwrap().item.id;
            c.log.mark_read(other);
            handle_event(c, other, MORE, cx);
            handle_event(c, other, UNREAD, cx);
            assert!(!c.is_live(other) && !c.read_ids().contains(&other));
        });
    }

    #[gpui_kit::test]
    fn native_menu_does_not_outlive_privacy_or_interfere_with_an_ask(cx: &mut TestAppContext) {
        use crate::appkit_toast::{MORE, REMIND, UNREAD, handle_event};
        let actor = center(cx);
        actor.update(cx, |c, cx| {
            c.config.toast.backend = crate::config::ToastBackend::AppKit;
            let card = item("私密");
            let id = card.id;
            c.deliver(card, cx);
            handle_event(c, id, MORE, cx);
            let mut config = c.config.clone();
            config.focus_mode = FocusMode::Presentation;
            c.set_config(config, cx);
            handle_event(c, id, MORE, cx);
            handle_event(c, id, UNREAD, cx);
            assert!(c.toast_menu.is_none() && c.is_live(id));
            c.config.focus_mode = FocusMode::Daily;
            let mut ask = item("等待审批");
            ask.actions = vec![reply_action("回复", vec![])];
            let id = ask.id;
            c.ask(ask, Duration::from_secs(20), WaitSink::Broadcast, cx);
            handle_event(c, id, MORE, cx);
            handle_event(c, id, REMIND + 5, cx);
            assert!(c.toast_menu.is_none() && c.has_waiters(id));
        });
    }

    #[gpui_kit::test]
    fn task_identity_survives_other_projects_and_dismissal(cx: &mut TestAppContext) {
        let actor = center(cx);
        actor.update(cx, |c, cx| {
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

    #[gpui_kit::test]
    fn reminder_reopens_once_and_can_be_cancelled(cx: &mut TestAppContext) {
        let actor = center(cx);
        actor.update(cx, |c, cx| {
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

    #[gpui_kit::test]
    fn source_focus_and_sensitive_delivery(cx: &mut TestAppContext) {
        let actor = center(cx);
        actor.update(cx, |c, cx| {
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
            assert_eq!(center.live()[0].item.title, "静默期间收到 1 条通知");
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
                style: ActionStyle::Default,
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
                style: ActionStyle::Default,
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
                style: ActionStyle::Default,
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
            center.retire(first.id, DismissReason::Closed, cx);
            assert!(center.read_ids().contains(&first.id));
            assert!(!center.read_ids().contains(&second.id));
            center.handle_command(Command::Tap(second.id), cx);
            assert!(center.read_ids().contains(&second.id), "tap 标已读");
            assert_eq!(center.live().len(), 1, "历史面板点正文不收横幅");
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

    /// 同一轮里的多条投递合并成一次窗口贴合，不按张数反复 resize/refresh。
    #[gpui_kit::test]
    fn same_turn_deliveries_coalesce_into_one_window_fit(cx: &mut TestAppContext) {
        let center = center(cx);
        let _handle = open_toast(cx, &center);
        center.update(cx, |center, cx| {
            center.toast_fit_count = 0;
            center.toast_resize_count = 0;
            for index in 0..5 {
                center.deliver(item(&format!("批量 {index}")), cx);
            }
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            // 一轮五条投递合并成一次贴合；刷新后测高回来再贴合一次校准高度。
            assert!(
                center.toast_fit_count <= 2,
                "五条同轮投递不该按张数反复贴合，实际 {}",
                center.toast_fit_count
            );
            assert!(
                center.toast_resize_count <= 2,
                "每轮最多 resize 一次，实际 {}",
                center.toast_resize_count
            );
        });
    }

    /// 无关设置变更不碰主题、不贴合窗口；外观变更才走各自的路径。
    #[gpui_kit::test]
    fn unrelated_config_changes_skip_window_and_theme_work(cx: &mut TestAppContext) {
        let center = center(cx);
        let _handle = open_toast(cx, &center);
        center.update(cx, |center, cx| {
            center.toast_fit_count = 0;
            center.toast_resize_count = 0;
            center.theme_reflect_count = 0;
            let mut config = center.config.clone();
            config.history_limit = 77;
            config.dwell_seconds = 9.0;
            center.set_config(config, cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.toast_fit_count, 0, "无关键不重新贴合横幅窗口");
            assert_eq!(center.toast_resize_count, 0);
            assert_eq!(center.theme_reflect_count, 0, "无关键不刷新主题");
        });

        center.update(cx, |center, cx| {
            let mut config = center.config.clone();
            config.theme.colors.primary = Some("#112233".into());
            center.set_config(config, cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.theme_reflect_count, 1, "主题变更刷新一次");
            assert_eq!(center.toast_fit_count, 0, "只改颜色不动横幅几何");
        });

        center.update(cx, |center, cx| {
            let mut config = center.config.clone();
            config.toast.body_max_lines = 4;
            center.set_config(config, cx);
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.toast_fit_count, 1, "正文行数变更要重算横幅高度");
        });
    }

    /// 过期的测高回传不能影响新卡；同一高度的重复回传也不再触发贴合。
    #[gpui_kit::test]
    fn stale_or_duplicate_height_measurements_are_ignored(cx: &mut TestAppContext) {
        let center = center(cx);
        let old = center.update(cx, |center, cx| {
            let card = item("旧卡");
            let id = card.id;
            center.deliver(card, cx);
            id
        });
        let new = center.update(cx, |center, cx| {
            let card = item("新卡");
            let id = card.id;
            center.deliver(card, cx);
            id
        });
        let _handle = open_toast(cx, &center);
        center.update(cx, |center, cx| {
            center.toast_fit_count = 0;
            center.record_toast_height(old, 140.0, cx);
            center.record_toast_height(Uuid::new_v4(), 140.0, cx);
            assert!(center.measured_toast.is_none(), "不是前卡的测高一律丢掉");
            center.record_toast_height(new, 96.0, cx);
            center.record_toast_height(new, 96.0, cx);
            assert_eq!(center.measured_toast, Some((new, 96.0)));
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.toast_fit_count, 1, "只有真实的高度变化触发一轮贴合");
        });
    }

    /// 开窗先按估算高度撑开；首帧测高回来就直接改成实测高度，不排 700ms 的
    /// hold。那一帧卡片还没显形，缩小不会压扁可见内容；等到 hold 到点再收，
    /// 卡片早已完全可见，旧帧会被 WindowServer 按新高度压扁一到两帧。
    #[gpui_kit::test]
    fn first_measurement_corrects_the_estimated_height_without_hold(cx: &mut TestAppContext) {
        let center = center(cx);
        let _handle = open_toast(cx, &center);
        center.update(cx, |center, cx| {
            let mut card = item("首帧实测");
            card.body_markdown = "带正文的卡片，估算高度比实测高".into();
            center.deliver(card, cx);
        });
        // 这一轮里：按估算贴合一次，刷新画帧、测高回来、再按实测贴合一次。
        cx.run_until_parked();
        let (estimated_card, height, card_height) = center.update(cx, |center, _| {
            let (_, card_height) = center.measured_toast.expect("首帧应回传实测高度");
            (
                center.pending_card_heights()[0],
                center.toast_height.expect("应已贴合"),
                card_height,
            )
        });
        let (screen, radius) = cx
            .update_window(_handle, |_, window, cx| {
                (
                    toast_screen_limit(window, cx),
                    f32::from(Theme::global(cx).radius_lg),
                )
            })
            .expect("window");
        let toast = cx.update(|cx| center.read(cx).config.toast.clone());
        let estimated =
            NotificationCenter::fitted_toast_height(&[estimated_card], screen, &toast, radius);
        let measured =
            NotificationCenter::fitted_toast_height(&[card_height], screen, &toast, radius);
        assert!(
            measured < estimated - 1.0,
            "这张卡实测应比估算矮：{measured} vs {estimated}"
        );
        assert!(
            (height - measured).abs() < 0.5,
            "首帧之后窗口就该是实测高度，而不是估算：{height} vs {measured}（估算 {estimated}）"
        );
        center.update(cx, |center, _| {
            assert!(center.toast_shrink.is_none(), "估算修正不排 hold");
            assert!(!center.toast_height_estimated, "窗口高度已被实测确认");
            center.toast_resize_count = 0;
        });

        // 过了 hold 也没有第二次收缩。
        cx.background_executor
            .advance_clock(TOAST_SHRINK_HOLD + Duration::from_millis(200));
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.toast_height, Some(measured), "之后窗口不再变矮");
            assert_eq!(center.toast_resize_count, 0, "没有第二次 resize");
            assert!(center.toast_shrink.is_none());
        });
    }

    /// 悬停暂停整叠倒计时，移出后从剩余时间续跑。
    #[gpui_kit::test]
    fn hovering_pauses_the_whole_stack_and_resumes_remaining_time(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            center.deliver(item("一"), cx);
            center.deliver(item("二"), cx);
        });
        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        center.update(cx, |center, cx| center.set_stack_hovered(true, cx));
        cx.background_executor
            .advance_clock(Duration::from_secs(30));
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.live().len(), 2, "悬停期间整叠都停表");
        });
        center.update(cx, |center, cx| center.set_stack_hovered(false, cx));
        cx.background_executor.advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.live().len(), 2, "移出后从剩余时间续上");
        });
        cx.background_executor.advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(center.live().len(), 0, "剩余倒计时到点收掉");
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
            style: ActionStyle::Default,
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
    fn toast_options_appear_on_hover_inside_the_window(cx: &mut TestAppContext) {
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
            style: ActionStyle::Default,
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

        // 把时钟推过入场时长。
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
            assert!(window.find_all_by_label("生产").is_empty());
            hover_toast(window, cx);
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
            hover_toast(window, cx);
            window.click(SharedString::from(format!("toast-manage-{grouped}")), cx);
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
            assert!(window.find_all_by_label("解除此组").is_empty());
            hover_toast(window, cx);
            window.click(SharedString::from(format!("toast-manage-{grouped}")), cx);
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
    fn compact_history_keeps_actions_visible_and_recovers_from_an_empty_filter(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestWindowExt as _;

        let center = center(cx);
        let for_window = center.clone();
        let (handle, _) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: size(px(280.), px(420.)),
                })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window, window, cx))
            })
            .expect("open compact history")
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("history-test-notification", cx);
        })
        .expect("window closed");
        let long = center.update(cx, |center, cx| {
            assert_eq!(center.history()[0].title, "测试通知");
            let mut note = item(&"一条很长的通知标题".repeat(8));
            note.group = Some("很长的通知分组".repeat(8));
            let id = note.id;
            center.deliver(note, cx);
            id
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("history-select", cx);
            window.render_frame(cx);
            window.click("select-visible", cx);
            window.render_frame(cx);
            let width = window.viewport_size().width;
            for id in [
                "filter-pending".into(),
                "filter-more".into(),
                "clear-history".into(),
                "clear-selection".into(),
                format!("history-group-{long}"),
                format!("history-expand-{long}"),
            ] {
                let bounds = window.find(SharedString::from(id.clone())).bounds();
                assert!(bounds.size.width > px(0.));
                assert!(
                    bounds.left() >= px(0.) && bounds.right() <= width,
                    "{id} {bounds:?} width {width:?}"
                );
            }
            window.click("clear-selection", cx);
            // 待处理这一档此刻是空的：进空状态，再从空状态里重置回来。
            window.click("filter-pending", cx);
            window.render_frame(cx);
            window.click("history-reset-filters", cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!("history-expand-{long}")))
                    .is_some()
            );
        })
        .expect("window closed");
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
            window.click("history-select", cx);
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
            window.click("history-select", cx);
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
            style: ActionStyle::Default,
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

    /// 单击展开，回车打开链接。Delete 删除勾选或当前行。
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

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(ElementId::Uuid(linked), cx);
            window.render_frame(cx);
        })
        .expect("window closed");
        assert!(cx.opened_url().is_none(), "展开通知不会打开外链");
        center.update(cx, |center, _| {
            assert!(
                !center.read_ids().contains(&linked),
                "展开通知不改变未读状态"
            );
        });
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
            window.click("history-select", cx);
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
            window.click("history-select", cx);
            window.render_frame(cx);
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

        let piled_height = cx
            .update_window(handle, |_, window, _| {
                f32::from(window.viewport_size().height)
            })
            .unwrap();
        let front = ids[2];
        cx.update_window(handle, |_, window, cx| {
            window.click(SharedString::from(format!("toast-close-{front}")), cx);
        })
        .expect("window");

        let mut last_ys = Vec::new();
        let mut saw_two = false;
        for frame in 1..=20 {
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
                    if live == 2 && frame * 40 < TOAST_SHRINK_HOLD.as_millis() {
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

    fn callback_action(label: &str, options: Vec<ActionOption>) -> NotificationAction {
        NotificationAction {
            label: label.into(),
            kind: ActionKind::Callback {
                url: "https://c.example/decide".into(),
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
    #[gpui_kit::test]
    fn failed_callback_is_recorded_and_retried_with_the_same_decision(cx: &mut TestAppContext) {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
        let attempts = Arc::new(AtomicUsize::new(0));
        let client = gpui_kit::http_client::FakeHttpClient::create({
            let sent = sent.clone();
            move |request| {
                let sent = sent.clone();
                // 外层是 Fn 闭包，每次请求都要留下自己的一份计数器。
                let attempts = attempts.clone();
                async move {
                    use futures::AsyncReadExt as _;
                    let mut bytes = Vec::new();
                    request.into_body().read_to_end(&mut bytes).await?;
                    if let Ok(body) = serde_json::from_slice::<Value>(&bytes) {
                        sent.lock().unwrap().push(body);
                    }
                    // 第一次 502，之后 200。
                    let status = if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        502
                    } else {
                        200
                    };
                    Ok(gpui_kit::http_client::Response::builder()
                        .status(status)
                        .body(Default::default())
                        .unwrap())
                }
            }
        });
        cx.update(|cx| cx.set_http_client(client));

        let center = center(cx);
        let (id, decided_at) = center.update(cx, |center, cx| {
            let mut card = item("部署审批");
            card.actions = vec![callback_action("部署", vec![option("生产", "prod")])];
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
        cx.run_until_parked();
        center.update(cx, |center, cx| {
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
        cx.run_until_parked();
        center.update(cx, |center, cx| {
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
        cx.run_until_parked();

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

    /// 脚本钩子失败同样留下可重试的决策；脚本修好后重试成功。
    #[gpui_kit::test]
    fn failed_hook_is_retryable_once_the_script_is_fixed(cx: &mut TestAppContext) {
        let (center, settings_path) = center_with_path(cx);
        let scripts = settings_path.parent().unwrap().join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let hook = scripts.join("flaky.js");
        std::fs::write(&hook, r#"throw new Error("抖了一下");"#).unwrap();

        let id = center.update(cx, |center, cx| {
            let mut card = item("跑一下");
            card.actions = vec![NotificationAction {
                label: "跑".into(),
                kind: ActionKind::Script {
                    name: "flaky".into(),
                    args: None,
                },
                wants_comment: false,
                options: Vec::new(),
                style: ActionStyle::Default,
            }];
            center.deliver(card, cx);
            let id = center.history()[0].id;
            center.perform_action(id, 0, None, None, cx);
            assert_eq!(
                center.history()[0]
                    .resolution
                    .as_ref()
                    .map(|r| r.delivery.clone()),
                Some(DeliveryState::Pending)
            );
            id
        });
        cx.run_until_parked();
        center.update(cx, |center, _| {
            let resolution = center.history()[0].resolution.clone().unwrap();
            assert_eq!(
                resolution.delivery,
                DeliveryState::Failed {
                    reason: "Error: 抖了一下".into()
                }
            );
            let diagnostic = center
                .history()
                .iter()
                .find(|card| card.title == "脚本未执行")
                .expect("钩子失败要出声");
            assert_eq!(diagnostic.retry_of, Some(id));
        });

        std::fs::write(&hook, r#"return { ok: true };"#).unwrap();
        center.update(cx, |center, cx| center.retry_action(id, cx));
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert_eq!(titles(center), ["跑一下"], "诊断卡收掉");
            assert_eq!(
                center.history()[0]
                    .resolution
                    .as_ref()
                    .map(|r| r.delivery.clone()),
                Some(DeliveryState::Done)
            );
        });
    }

    /// 打开链接不是要回报给发送方的决策：不记、不禁用，点几次都行。
    #[gpui_kit::test]
    fn plain_link_actions_are_not_recorded_as_decisions(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn ack_action_keeps_the_choice_in_the_receipt_and_the_history(cx: &mut TestAppContext) {
        let (center, settings_path) = center_with_path(cx);
        let acks = settings_path.parent().unwrap().join("acks");
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn undo_puts_entries_back_in_time_order_with_their_read_state(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn a_new_delete_replaces_the_undo_buffer(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn pinning_flips_the_flag_and_nothing_else(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

    fn hover_toast(window: &mut Window, cx: &mut App) {
        use gpui_kit::test::TestWindowExt as _;
        let position = point(px(100.), px(30.));
        window.dispatch_event(
            gpui_kit::InputEvent::to_platform_input(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        window.render_frame(cx);
    }

    fn open_toast(cx: &mut TestAppContext, center: &Entity<NotificationCenter>) -> AnyWindowHandle {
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
        // 把时钟推过入场时长。
        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        handle
    }

    #[gpui_kit::test]
    fn toast_geometry_and_motion_do_not_refresh_unrelated_windows(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        struct Probe(usize);
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.0 += 1;
                div()
            }
        }
        let center = center(cx);
        let toast = open_toast(cx, &center);
        let (_other, probe) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Probe(0)))
                .unwrap()
        });
        cx.run_until_parked();
        let initial = cx.update(|cx| probe.read(cx).0);
        let id = center.update(cx, |c, cx| {
            c.deliver(item("first"), cx);
            c.deliver(item("second"), cx);
            c.live.last().unwrap().item.id
        });
        for frame in 0..24 {
            cx.background_executor
                .advance_clock(Duration::from_millis(16));
            cx.update_window(toast, |_, w, cx| {
                if frame == 0 {
                    w.bounds_changed(cx);
                }
                w.simulate_next_frame(cx);
                if frame == 15 {
                    hover_toast(w, cx);
                    w.click(SharedString::from(format!("toast-close-{id}")), cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.update(|cx| {
            assert_eq!(center.read(cx).live().len(), 1);
            assert_eq!(probe.read(cx).0, initial, "横幅不应唤醒无关窗口");
        });
    }

    #[gpui_kit::test]
    fn expanded_stack_holds_cards_and_queues_new_arrivals(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let center = center(cx);
        center.update(cx, |c, cx| {
            for i in 0..8 {
                c.deliver(item(&format!("通知 {i}")), cx);
            }
        });
        let handle = open_toast(cx, &center);
        cx.update_window(handle, |_, w, cx| {
            w.bounds_changed(cx);
            w.render_frame(cx);
            hover_toast(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            w.bounds_changed(cx);
            w.render_frame(cx);
            w.click("toast-expand", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            w.bounds_changed(cx);
            w.render_frame(cx);
            assert!(w.find_all("notification").len() > 3);
            assert!(w.try_find("toast-collapse").is_some());
        })
        .unwrap();
        let new = center.update(cx, |c, cx| {
            assert!(c.expanded_stack);
            let card = item("新到");
            let id = card.id;
            c.deliver(card, cx);
            assert!(c.pending_toasts.contains(&id));
            id
        });
        cx.background_executor
            .advance_clock(Duration::from_secs(20));
        cx.run_until_parked();
        cx.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            let target = SharedString::from(format!("toast-close-{new}"));
            assert!(w.try_find(target.clone()).is_none());
            w.click("toast-new", cx);
            w.render_frame(cx);
            assert!(w.try_find(target).is_some());
            w.click("toast-collapse", cx);
        })
        .unwrap();
        center.update(cx, |c, _| {
            assert!(!c.expanded_stack);
            assert!(c.pending_toasts.is_empty());
            assert_eq!(c.live.len(), 9);
            assert!(c.read_ids().is_empty());
        });
    }

    #[gpui_kit::test]
    fn history_only_builds_viewport_and_keyboard_reveals_last_row(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let center = center(cx);
        let oldest = center.update(cx, |c, cx| {
            for i in 0..50 {
                c.deliver(item(&format!("历史 {i}")), cx);
            }
            c.history()[0].id
        });
        let handle = open_history(cx, &center);
        let last = SharedString::from(format!("history-expand-{oldest}"));
        cx.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(last.clone()).is_none());
        })
        .unwrap();
        cx.simulate_keystrokes(handle, "end");
        cx.update_window(handle, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(last).is_some());
        })
        .unwrap();
    }

    /// 改位置要换一个横幅窗口。开窗不能在 actor 的 update 里做：`open_window`
    /// 会同步画一帧，`ToastRoot::render` 读正在更新的 actor 会 panic——设置面板
    /// 里切一次位置，鼠标事件回调里整个进程直接 abort。
    #[gpui_kit::test]
    fn changing_position_rebuilds_the_toast_window_outside_the_actor(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let (center, _) = center_with_path(cx);
        let card = center.update(cx, |center, cx| {
            let card = item("换位置时还在屏上");
            center.deliver(card.clone(), cx);
            card.id
        });
        let old = open_toast(cx, &center);
        cx.update_window(old, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert_eq!(window.find_all("notification").len(), 1, "旧窗口里有卡");
        })
        .expect("old toast window");

        center.update(cx, |center, cx| {
            let mut config = center.config.clone();
            config.position = crate::config::ToastPosition::BottomLeft;
            center.set_config(config, cx);
            // 旧窗口当场摘掉；新窗口等本轮 effect 结束再开。
            assert!(center.toast_window.is_none());
        });
        cx.run_until_parked();

        let new = center
            .read_with(cx, |center, _| center.toast_window)
            .expect("新横幅窗口");
        assert_ne!(new, old, "位置变了要换窗口：gpui 不能编程移动窗口");
        assert!(cx.update_window(old, |_, _, _| ()).is_err(), "旧窗口要关掉");
        cx.update_window(new, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert_eq!(window.find_all("notification").len(), 1, "卡要跟到新窗口");
            // 底部锚点的窗口是整屏高（缩高会让栈底上浮）。
            assert!(f32::from(window.viewport_size().height) > 2.0);
        })
        .expect("new toast window");
        assert!(center.read_with(cx, |center, _| center.is_live(card)));
    }

    #[gpui_kit::test]
    fn banner_controls_choose_read_state_without_opening_the_link(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let center = center(cx);
        let (older, front) = center.update(cx, |center, cx| {
            let older = item("较早通知");
            let mut front = item("已读但还没处理完");
            front.click_url = Some("https://example.test/details".into());
            let ids = (older.id, front.id);
            center.deliver(older, cx);
            center.deliver(front, cx);
            center.set_read(&[ids.1], true, cx);
            ids
        });
        let handle = open_toast(cx, &center);
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!("toast-close-{older}")))
                    .is_none()
            );
            hover_toast(window, cx);
            window.click(SharedString::from(format!("toast-manage-{front}")), cx);
            window.render_frame(cx);
            window.click(SharedString::from(format!("toast-unread-{front}")), cx);
            window.render_frame(cx);
            assert!(window.try_find("notification-exit").is_some());
        })
        .expect("window closed");

        assert!(cx.opened_url().is_none());
        center.update(cx, |center, _| {
            assert!(!center.is_live(front));
            assert!(center.history().iter().any(|item| item.id == front));
            assert!(!center.read_ids().contains(&front));
        });

        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("notification-exit").is_none());
            hover_toast(window, cx);
            window.click(SharedString::from(format!("toast-close-{older}")), cx);
        })
        .expect("window closed");
        assert!(center.read_with(cx, |center, _| center.read_ids().contains(&older)));
    }

    #[gpui_kit::test]
    fn banner_countdown_freezes_on_hover_and_reduced_motion_skips_exit(cx: &mut TestAppContext) {
        use gpui_kit::{InputEvent as _, test::TestWindowExt as _};

        let center = center(cx);
        let id = center.update(cx, |center, cx| {
            cx.set_reduce_motion(true);
            let card = item("倒计时");
            let id = card.id;
            center.deliver(card, cx);
            id
        });
        let handle = open_toast(cx, &center);
        let bar_width =
            |window: &mut Window| window.find("toast-countdown-fill").bounds().size.width;
        let paused = cx
            .update_window(handle, |_, window, cx| {
                window.bounds_changed(cx);
                window.render_frame(cx);
                window.dispatch_event(
                    MouseMoveEvent {
                        position: point(px(100.), px(30.)),
                        pressed_button: None,
                        modifiers: Modifiers::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
                bar_width(window)
            })
            .expect("window closed");
        cx.background_executor.advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(bar_width(window), paused);
            window.dispatch_event(
                MouseMoveEvent {
                    position: point(px(100.), px(200.)),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
        })
        .expect("window closed");
        cx.background_executor.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(bar_width(window) < paused);
            hover_toast(window, cx);
            window.click(SharedString::from(format!("toast-close-{id}")), cx);
            window.render_frame(cx);
            assert!(window.try_find("notification-exit").is_none());
        })
        .expect("window closed");
    }

    #[gpui_kit::test]
    fn toast_limits_multiline_preview_and_keeps_full_text_access(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let center = center(cx);
        let id = center.update(cx, |center, cx| {
            let mut card = item("构建日志");
            card.body_markdown = "日志内容\n".repeat(30);
            let id = card.id;
            center.deliver(card, cx);
            id
        });
        let handle = open_toast(cx, &center);
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            let summary = window
                .find(SharedString::from(format!("toast-summary-{id}")))
                .bounds();
            assert!(summary.size.height < px(100.), "长正文应限制在两行");
            assert!(window.try_find("toast-full").is_none());
            assert!(window.try_find("toast-open-history").is_none());
            hover_toast(window, cx);
            assert!(window.try_find("toast-open-history").is_some());
            assert!(
                window
                    .find(SharedString::from(format!("toast-summary-{id}")))
                    .bounds()
                    .size
                    .height
                    > summary.size.height
            );
            assert_eq!(
                center.read(cx).history()[0].body_markdown.lines().count(),
                30
            );
        })
        .unwrap();
    }

    /// 横幅上 1~3 个动作都画得出来，不再只有第一个；系统按钮照旧在最后一行。
    #[gpui_kit::test]
    fn toast_separates_actions_from_management(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let center = center(cx);
        let mut card = item("部署审批");
        card.urgency = Urgency::Critical;
        card.group = Some("ci".into());
        card.actions = vec![
            callback_action("允许", vec![]),
            callback_action("驳回", vec![]),
            callback_action("延期", vec![option("明天", "tomorrow")]),
        ];
        let id = card.id;
        center.update(cx, |center, cx| center.deliver(card, cx));
        let handle = open_toast(cx, &center);

        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert!(window.find_all_by_label("静音此组").is_empty());
            assert!(window.find_all_by_label("倒计时收起").is_empty());
            hover_toast(window, cx);
            window.click(SharedString::from(format!("toast-manage-{id}")), cx);
            window.render_frame(cx);
            for label in ["允许", "驳回", "延期 · 明天", "倒计时收起", "静音此组"]
            {
                assert!(
                    !window.find_all_by_label(label).is_empty(),
                    "横幅上要有「{label}」"
                );
            }
        })
        .expect("window closed");

        // 退场动画期间按钮仍画在原处，卡片维持原来的高度。
        center.update(cx, |center, cx| {
            let id = center.history()[0].id;
            center.handle_command(Command::RemoveHistory(vec![id]), cx);
            assert!(center.live().is_empty());
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            for label in ["允许", "驳回", "延期 · 明天"] {
                assert!(
                    !window.find_all_by_label(label).is_empty(),
                    "退场动画期间「{label}」还在"
                );
            }
        })
        .expect("window closed");
    }

    /// 回调失败后横幅上出现「重试」；点了带着原决策再发一次，旧诊断卡被新的顶替。
    #[gpui_kit::test]
    fn failed_callback_toast_offers_a_retry(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        // 测试环境默认的 HTTP 客户端对任何请求都回 404。
        let center = center(cx);
        let id = center.update(cx, |center, cx| {
            let mut card = item("部署审批");
            card.actions = vec![callback_action("部署", vec![option("生产", "prod")])];
            center.deliver(card, cx);
            let id = center.history()[0].id;
            center.perform_action(id, 0, None, Some(option("生产", "prod")), cx);
            id
        });
        let handle = open_toast(cx, &center);
        cx.run_until_parked();
        let diagnostic = center.update(cx, |center, _| {
            center
                .history()
                .iter()
                .find(|card| card.retry_of == Some(id))
                .expect("失败诊断卡")
                .id
        });
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            hover_toast(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.bounds_changed(cx);
            window.render_frame(cx);
            assert!(
                !window.find_all_by_label("重试").is_empty(),
                "诊断卡上要有重试"
            );
            window.click(SharedString::from(format!("toast-retry-{diagnostic}")), cx);
        })
        .expect("window closed");
        cx.simulate_prompt_answer("重试送达");
        cx.run_until_parked();
        center.update(cx, |center, _| {
            assert!(
                center.history().iter().all(|card| card.id != diagnostic),
                "点重试时旧诊断卡收掉"
            );
            assert_eq!(
                titles(center),
                ["部署审批", "动作回调失败"],
                "重试又失败，换一张新诊断卡"
            );
            assert_eq!(
                center
                    .history()
                    .iter()
                    .filter(|card| card.retry_of == Some(id))
                    .count(),
                1
            );
        });
        center.update(cx, |center, cx| {
            center.handle_command(Command::RemoveHistory(vec![id]), cx);
            assert!(center.retryable(id).is_none());
        });
    }

    fn hover_history(window: &mut Window, cx: &mut App, id: Uuid) {
        use gpui_kit::test::TestWindowExt as _;
        let position = window.find(ElementId::Uuid(id)).bounds().center();
        window.dispatch_event(
            gpui_kit::InputEvent::to_platform_input(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        window.render_frame(cx);
    }

    fn open_history(
        cx: &mut TestAppContext,
        center: &Entity<NotificationCenter>,
    ) -> AnyWindowHandle {
        let for_window = center.clone();
        let (handle, _) = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| crate::history_view::HistoryView::new(for_window.clone(), window, cx))
            })
            .expect("open history window")
        });
        handle
    }

    #[gpui_kit::test]
    fn history_status_tabs_track_decisions_and_delivery(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        let center = center(cx);
        let id = center.update(cx, |c, cx| {
            let mut card = item("部署审批");
            card.actions = vec![callback_action("部署", vec![])];
            let id = card.id;
            c.deliver(card, cx);
            c.deliver(item("普通通知"), cx);
            id
        });
        let handle = open_history(cx, &center);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find_all_by_label("待处理 1").len(), 1);
            window.click("filter-pending", cx);
            window.render_frame(cx);
            assert!(window.try_find(ElementId::Uuid(id)).is_some());
            assert_eq!(window.find_all_by_label("部署").len(), 1);
            window.click(ElementId::NamedInteger("action".into(), 0), cx);
        })
        .unwrap();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("确认");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find_all_by_label("待处理 0").len(), 1);
            // 未送达收在「更多」里：先打开菜单，再点菜单项。
            window.click("filter-more", cx);
            window.render_frame(cx);
            let failed = window.find_by_label("未送达 1");
            window.click(failed.path().last().unwrap().clone(), cx);
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!("history-retry-{id}")))
                    .is_some()
            );
            assert!(window.find_all_by_label("部署").is_empty());
            window.click(SharedString::from(format!("history-retry-{id}")), cx);
        })
        .unwrap();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("取消");
        cx.run_until_parked();
        center.update(cx, |c, _| {
            assert!(matches!(
                c.log.get(id).unwrap().resolution.as_ref().unwrap().delivery,
                DeliveryState::Failed { .. }
            ))
        });
    }

    /// 历史面板的行内操作：置顶把条目排到最前，展开出现复制按钮，
    /// 点分组加精确筛选，⌘Z 撤销删除。
    #[gpui_kit::test]
    fn history_rows_pin_expand_filter_and_undo(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let center = center(cx);
        let (ci, mail) = center.update(cx, |center, cx| {
            let mut build = item("构建");
            build.group = Some("ci".into());
            build.body_markdown = "```\nerror: E0432\n```".into();
            center.deliver(build, cx);
            let ci = center.history()[0].id;
            let mut note = item("邮件");
            note.group = Some("mail".into());
            center.deliver(note, cx);
            (ci, center.history()[1].id)
        });
        let handle = open_history(cx, &center);
        // 每行都有自己的展开按钮：它在，这一行就在列表里。
        let row = |id: Uuid| SharedString::from(format!("history-expand-{id}"));
        let above = |window: &mut Window, top: Uuid, below: Uuid| {
            let top_y = window.find(row(top)).bounds().origin.y;
            let below_y = window.find(row(below)).bounds().origin.y;
            top_y < below_y
        };

        // 初始顺序：新的在前（邮件在上）。
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(above(window, mail, ci));
            // 置顶：标记翻过去，条目排到列表第一行。
            assert!(
                window
                    .try_find(SharedString::from(format!("history-pin-{mail}")))
                    .is_some()
            );
            window.click(SharedString::from(format!("history-pin-{mail}")), cx);
            window.render_frame(cx);
            assert!(above(window, mail, ci), "置顶的仍在最前");
        })
        .expect("window closed");
        center.update(cx, |center, _| assert!(center.history()[1].pinned));

        // 取消置顶后回到时间顺序。
        cx.update_window(handle, |_, window, cx| {
            window.click(SharedString::from(format!("history-pin-{mail}")), cx);
            window.render_frame(cx);
            assert!(
                above(window, mail, ci),
                "取消置顶：新的仍在前（邮件本来就在上面）"
            );
        })
        .expect("window closed");
        center.update(cx, |center, _| assert!(!center.history()[1].pinned));

        cx.update_window(handle, |_, window, cx| {
            // 把较旧的「构建」置顶：它要跳到「邮件」上面去。
            window.click(row(ci), cx);
            window.render_frame(cx);
            window.click(SharedString::from(format!("history-pin-{ci}")), cx);
            window.render_frame(cx);
            assert!(above(window, ci, mail), "置顶的跳到最前");
            window.click(SharedString::from(format!("history-pin-{ci}")), cx);
            window.render_frame(cx);
            assert!(above(window, mail, ci), "取消置顶回到时间顺序");

            // 展开内容出现「复制原文」。
            assert!(!window.find_all_by_label("复制原文").is_empty());
            window.click(SharedString::from(format!("history-copy-{ci}")), cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some("```\nerror: E0432\n```".to_owned()),
                "复制的是原文，不是去掉记号的纯文本"
            );
            window.click(row(ci), cx);
            window.render_frame(cx);
            assert!(window.find_all_by_label("复制原文").is_empty());

            hover_history(window, cx, ci);
            // 点分组 = 只看这个组：筛选条出现，另一组的行不见。
            window.click(SharedString::from(format!("history-group-{ci}")), cx);
            window.render_frame(cx);
            assert!(window.try_find("facet-0").is_some(), "筛选条出现");
            assert!(window.try_find(row(ci)).is_some(), "只剩 ci 那一行");
            assert!(window.try_find(row(mail)).is_none());
            window.click("facets-clear", cx);
            window.render_frame(cx);
            assert!(window.try_find("facet-0").is_none());
            assert!(window.try_find(row(mail)).is_some(), "清除筛选后两行都回来");

            // 删除后出现「撤销删除」；⌘Z 把它放回来。
            window.click(row(ci), cx);
            window.render_frame(cx);
            window.click(SharedString::from(format!("history-delete-{ci}")), cx);
            window.render_frame(cx);
            assert!(window.try_find(row(ci)).is_none());
            assert!(window.try_find("undo-delete").is_some());
        })
        .expect("window closed");
        assert_eq!(
            center.update(cx, |center, _| titles(center)),
            ["邮件"],
            "删除后只剩邮件"
        );
        cx.simulate_keystrokes(handle, "cmd-z");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(row(ci)).is_some(), "撤销后那一行回来");
            assert!(above(window, mail, ci), "回来还在原来的位置（时间顺序）");
            assert!(window.try_find("undo-delete").is_none(), "撤销只有一步");
        })
        .expect("window closed");
        assert_eq!(
            center.update(cx, |center, _| titles(center)),
            ["构建", "邮件"],
            "撤销后历史按时间顺序恢复"
        );
    }

    /// 空格展开当前行，再按收起；⌘F 把键盘交给搜索框，之后的空格属于输入框。
    #[gpui_kit::test]
    fn history_keys_expand_with_space_and_focus_search_with_cmd_f(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut card = item("长文");
            card.body_markdown = "```\nerror: E0432\n```".into();
            center.deliver(card, cx);
        });
        let handle = open_history(cx, &center);
        let expanded = |window: &mut Window, cx: &mut App| {
            window.render_frame(cx);
            !window.find_all_by_label("复制原文").is_empty()
        };
        cx.update_window(handle, |_, window, cx| {
            assert!(expanded(window, cx), "宽窗口默认显示详情");
            window.click(
                SharedString::from(format!(
                    "history-expand-{}",
                    center.read(cx).history()[0].id
                )),
                cx,
            );
            assert!(!expanded(window, cx), "可以收起详情");
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "space");
        cx.update_window(handle, |_, window, cx| {
            assert!(expanded(window, cx), "空格展开当前行");
        })
        .expect("window closed");
        cx.simulate_keystrokes(handle, "space");
        cx.update_window(handle, |_, window, cx| {
            assert!(!expanded(window, cx), "再按一次收起");
        })
        .expect("window closed");

        cx.simulate_keystrokes(handle, "cmd-f");
        cx.simulate_keystrokes(handle, "space");
        cx.update_window(handle, |_, window, cx| {
            assert!(
                !expanded(window, cx),
                "⌘F 之后焦点在搜索框里，空格是输入框的"
            );
        })
        .expect("window closed");
    }

    /// 标签和紧急度标记跟分组一样是精确筛选的入口；同类条件相加是「或」。
    #[gpui_kit::test]
    fn history_tag_and_urgency_chips_filter_the_list(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let center = center(cx);
        let (release, hotfix, mail) = center.update(cx, |center, cx| {
            let mut release = item("发布");
            release.tags = vec!["prod".into()];
            center.deliver(release, cx);
            let release = center.history()[0].id;
            let mut hotfix = item("紧急修复");
            hotfix.tags = vec!["prod".into()];
            hotfix.urgency = Urgency::Critical;
            center.deliver(hotfix, cx);
            let hotfix = center.history()[1].id;
            let mut mail = item("邮件");
            mail.tags = vec!["inbox".into()];
            center.deliver(mail, cx);
            (release, hotfix, center.history()[2].id)
        });
        let handle = open_history(cx, &center);
        let row = |id: Uuid| SharedString::from(format!("history-expand-{id}"));
        let shown = |window: &mut Window, cx: &mut App| {
            window.render_frame(cx);
            (
                window.try_find(row(release)).is_some(),
                window.try_find(row(hotfix)).is_some(),
                window.try_find(row(mail)).is_some(),
            )
        };

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            hover_history(window, cx, hotfix);
            assert!(
                !window.find_all_by_label("关键").is_empty(),
                "紧急度标记是个有名字的真按钮"
            );
            // 点「#prod」：只留带这个标签的两条。
            hover_history(window, cx, release);
            window.click(
                SharedString::from(format!("history-tag-{release}-prod")),
                cx,
            );
            assert_eq!(shown(window, cx), (true, true, false));
            // 再点「关键」：跨类是「与」，只剩既是 prod 又关键的。
            hover_history(window, cx, hotfix);
            window.click(SharedString::from(format!("history-urgency-{hotfix}")), cx);
            assert_eq!(shown(window, cx), (false, true, false));
            assert!(window.try_find("facet-0").is_some());
            assert!(window.try_find("facet-1").is_some(), "筛选条里两个条件");
            // 再点一次「关键」是取消这个条件。
            hover_history(window, cx, hotfix);
            window.click(SharedString::from(format!("history-urgency-{hotfix}")), cx);
            assert_eq!(shown(window, cx), (true, true, false));
            assert!(window.try_find("facet-1").is_none(), "筛选条里只剩一个条件");
            // 再点一次「#prod」也是取消：三行都回来。
            // （同类条件相加是「或」，但那要两个标签都在还看得见的行上；
            // 这里 prod 把 inbox 那行滤掉了，点不到它，所以逻辑在
            // `facets_match` 的单元测试里验。）
            hover_history(window, cx, release);
            window.click(
                SharedString::from(format!("history-tag-{release}-prod")),
                cx,
            );
            assert_eq!(shown(window, cx), (true, true, true));
            assert!(window.try_find("facet-0").is_none());
        })
        .expect("window closed");
    }

    /// 回执按钮挑了选项：WS 的 ack 帧也带上它（回执文件另有测试）。
    #[gpui_kit::test]
    fn ack_frame_carries_the_chosen_option(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let hub = Arc::new(Hub::new());
        let frames = hub.subscribe();
        let center = cx.update(|cx| {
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
                    hub.clone(),
                    store,
                    dir.join("settings.json"),
                    scripts,
                )
            })
        });
        center.update(cx, |center, cx| {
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

    /// 决策送达后历史里不再画决策按钮（防重放），同一条上的普通链接还在。
    #[gpui_kit::test]
    fn a_delivered_decision_hides_its_buttons_but_keeps_plain_links(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        cx.update(|cx| {
            cx.set_http_client(gpui_kit::http_client::FakeHttpClient::with_200_response())
        });
        let center = center(cx);
        let id = center.update(cx, |center, cx| {
            let mut card = item("部署审批");
            card.actions = vec![
                callback_action("批准", vec![]),
                NotificationAction {
                    label: "打开".into(),
                    kind: ActionKind::Url {
                        url: "https://x.example".into(),
                    },
                    wants_comment: false,
                    options: Vec::new(),
                    style: ActionStyle::Default,
                },
            ];
            center.deliver(card, cx);
            let id = center.history()[0].id;
            center.perform_action(id, 0, None, None, cx);
            id
        });
        cx.run_until_parked();
        let handle = open_history(cx, &center);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .try_find(SharedString::from(format!("history-expand-{id}")))
                    .is_some()
            );
            assert!(
                window.find_all_by_label("批准").is_empty(),
                "已送达的决策不能再点"
            );
            assert!(
                !window.find_all_by_label("打开").is_empty(),
                "普通链接不受影响"
            );
            assert!(
                window.find_all_by_label("重试").is_empty(),
                "送达的决策没有可重试的东西"
            );
        })
        .expect("window closed");
    }

    /// 带自己 Hub 的 center：测试要读 WS 帧。
    fn center_with_hub(
        cx: &mut TestAppContext,
    ) -> (Entity<NotificationCenter>, mpsc::Receiver<String>) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let hub = Arc::new(Hub::new());
        let frames = hub.subscribe();
        let entity = cx.update(|cx| {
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
                    hub.clone(),
                    store,
                    dir.join("settings.json"),
                    scripts,
                )
            })
        });
        (entity, frames)
    }

    /// `notify.update`：按 id 改那一张卡，屏上和历史一起改。
    #[gpui_kit::test]
    fn a_card_update_by_id_changes_that_card_and_its_history(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn the_bridge_drops_a_push_the_gate_rejects(_cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("gpui-nc-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let scripts = Arc::new(crate::script::ScriptEngine::new(dir.join("scripts")));
        let (bridge, _requests) = Bridge::channel(scripts);
        bridge.set_ingress(&crate::ingress::IngressConfig {
            rules: vec![crate::ingress::IngressRule {
                name: "丢 ci".into(),
                matcher: crate::ingress::RuleMatch {
                    group: Some("ci".into()),
                    ..Default::default()
                },
                action: crate::ingress::RuleAction::Drop,
            }],
            hook: None,
            allow_script_requests: false,
        });
        assert_eq!(
            bridge.run_script("test", Value::Null, Duration::from_secs(1))["error"],
            "接口调用脚本已禁用"
        );
        let mut script = item("脚本");
        script.script = Some("test".into());
        assert_eq!(bridge.deliver(script), Some(PushOutcome::Dropped));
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
    #[gpui_kit::test]
    fn an_ask_is_answered_by_a_reply_action_and_announced_on_the_wire(cx: &mut TestAppContext) {
        let (center, frames) = center_with_hub(cx);
        let (tx, rx) = mpsc::channel();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn an_ask_is_answered_at_once_when_the_gate_is_silenced(cx: &mut TestAppContext) {
        let center = center(cx);
        let (tx, rx) = mpsc::channel();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn an_ask_is_dismissed_when_the_card_leaves_the_screen(cx: &mut TestAppContext) {
        let (center, frames) = center_with_hub(cx);
        let (tx, rx) = mpsc::channel();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn an_ask_times_out_on_the_actor_clock(cx: &mut TestAppContext) {
        let center = center(cx);
        let (tx, rx) = mpsc::channel();
        let id = center.update(cx, |center, cx| {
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
        cx.background_executor.advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn an_ask_waits_for_the_delivery_outcome_not_just_the_click(cx: &mut TestAppContext) {
        let center = center(cx);
        let (tx, rx) = mpsc::channel();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn a_broadcast_ask_answers_with_an_ask_result_frame(cx: &mut TestAppContext) {
        let (center, frames) = center_with_hub(cx);
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn silence_changes_reach_the_wire(cx: &mut TestAppContext) {
        let (center, frames) = center_with_hub(cx);
        center.update(cx, |center, cx| {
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

        cx.background_executor
            .advance_clock(Duration::from_secs(11 * 60));
        cx.run_until_parked();
        center.update(cx, |center, cx| center.tick(cx));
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
    #[gpui_kit::test]
    fn a_focus_action_switches_apps_and_records_nothing(cx: &mut TestAppContext) {
        let center = center(cx);
        let _ = crate::platform::test_recorder::take_focused();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn a_displayed_card_plays_its_sound_and_a_withheld_one_does_not(cx: &mut TestAppContext) {
        let center = center(cx);
        let _ = crate::platform::test_recorder::take_sounds();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn quiet_hours_withhold_cards_only_inside_the_window(cx: &mut TestAppContext) {
        fn clock(minute: u32) -> String {
            format!("{:02}:{:02}", minute / 60, minute % 60)
        }

        let center = center(cx);
        let now = crate::timefmt::local_minute_of_day();
        assert!(now < 1440);
        center.update(cx, |center, cx| {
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

    /// 录屏时上屏的卡脱敏，历史里仍是原文；动作按钮留着，不然点不了。
    #[gpui_kit::test]
    fn a_captured_screen_gets_a_redacted_card_but_an_intact_history(cx: &mut TestAppContext) {
        let center = center(cx);
        crate::platform::test_recorder::set_captured(true);
        center.update(cx, |center, cx| {
            let mut card = item("部署到生产？");
            card.body_markdown = "令牌 sk-live-42".into();
            card.island = Some(StatusLine {
                text: Some("60%".into()),
                icon: None,
                progress: Some(0.6),
            });
            card.actions = vec![reply_action("批准", Vec::new())];
            center.deliver(card, cx);

            let mut live = center.live()[0].item.clone();
            assert!(center.redact_for_capture());
            redact(&mut live);
            assert!(live.title.contains("已隐藏"), "{}", live.title);
            assert!(live.body_markdown.is_empty());
            assert!(live.island.is_none());
            assert!(live.actions.is_empty(), "隐藏内容时禁止盲批");

            let stored = &center.history()[0];
            assert_eq!(stored.title, "部署到生产？");
            assert_eq!(stored.body_markdown, "令牌 sk-live-42");
            assert!(stored.island.is_some());

            // 关掉这个开关：照常上屏。
            center.config.privacy.redact_when_captured = false;
            center.deliver(item("不脱敏"), cx);
            assert_eq!(center.live().last().unwrap().item.title, "不脱敏");
        });
        crate::platform::test_recorder::set_captured(false);
    }

    /// 升级转发：critical 挂了太久没人理就标记转发。已经决策过的与
    /// 非 critical 的不碰；每张卡只转一次。
    #[gpui_kit::test]
    fn escalations_fire_once_for_untouched_criticals(cx: &mut TestAppContext) {
        let center = center(cx);
        let crit_id = center.update(cx, |center, cx| {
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
        cx.background_executor
            .advance_clock(Duration::from_secs(11));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(center.live()[0].escalated, "到点就该升级");

            // 再拨一轮：不会重复转发（标记已经打上）。
        });
        cx.background_executor
            .advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(center.live().iter().any(|card| card.item.id == crit_id));
        });
    }

    /// 已经决策过的卡不转发；非 critical 的也不转发。
    #[gpui_kit::test]
    fn escalations_skip_decided_and_non_critical_cards(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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
        cx.background_executor
            .advance_clock(Duration::from_secs(600));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            for card in center.live() {
                assert!(!card.escalated, "{} 不该被升级", card.item.title);
            }
        });
    }

    /// 没配 webhook（或没开）就什么都不做：连 escalated 标记都不打。
    #[gpui_kit::test]
    fn escalations_stay_off_without_a_webhook(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
            let mut crit = item("审批");
            crit.urgency = Urgency::Critical;
            center.deliver(crit, cx);
        });
        // 310 秒：过了升级窗口（10 秒），也过了 critical 老化（300 秒，
        // 转成 5 分钟倒计时），但还没走完倒计时——卡还在屏上。
        cx.background_executor
            .advance_clock(Duration::from_secs(310));
        cx.run_until_parked();
        center.update(cx, |center, cx| {
            center.tick(cx);
            assert!(!center.live()[0].escalated, "没开就不转发");
        });
    }

    /// 开机自启是明确的用户动作：改了才动，没改不碰。
    #[gpui_kit::test]
    fn launch_at_login_is_applied_only_when_it_changes(cx: &mut TestAppContext) {
        let center = center(cx);
        let _ = crate::platform::test_recorder::take_login_items();
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn a_live_patch_updates_card_and_history_without_touching_its_life(cx: &mut TestAppContext) {
        let (center, frames) = center_with_hub(cx);
        center.update(cx, |center, cx| {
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
    #[gpui_kit::test]
    fn a_live_patch_for_a_group_that_left_the_screen_changes_nothing(cx: &mut TestAppContext) {
        let center = center(cx);
        center.update(cx, |center, cx| {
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

    /// 动作补丁应当直接出现在当前横幅上。
    #[gpui_kit::test]
    fn a_live_patch_shows_up_on_the_toast_without_a_repush(cx: &mut TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

        let center = center(cx);
        let mut card = item("构建中");
        card.group = Some("ci".into());
        center.update(cx, |center, cx| center.deliver(card, cx));
        let handle = open_toast(cx, &center);

        center.update(cx, |center, cx| {
            assert!(center.update_live(
                "ci",
                LivePatch {
                    actions: Some(vec![callback_action("批准", Vec::new())]),
                    ..LivePatch::default()
                },
                cx,
            ));
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            hover_toast(window, cx);
            assert!(
                !window.find_all_by_label("批准").is_empty(),
                "补丁里的动作要出现在横幅上"
            );
        })
        .expect("window closed");
    }
}
