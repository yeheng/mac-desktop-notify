//! 串行处理来自 API、脚本和原生客户端的业务请求。
use crate::native::{Runtime, UiCommand};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;

use crate::ack_store::{self, AckStore, NotificationAck};
use crate::config::{Config, FocusMode, SourcePolicy, SystemNotificationMode};
use crate::dwell::{DwellPolicy, DwellTiming};
use crate::history::NotificationLog;
use crate::history_store::{HistoryLoadOutcome, NotificationHistoryStore};
use crate::hub::Hub;
use crate::ingress::{Gate, GateOutcome, IngressConfig, SharedConfig};
use crate::model::*;
use crate::script::{self, ScriptEngine, ScriptHost, ScriptOutput};
use crate::url_ingress::parse_ack;

/// 寿命与调度检查步长。横幅用当前截止时间绘制倒计时。
const TICK: Duration = Duration::from_millis(250);

pub struct LiveCard {
    is_ask: bool,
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
    /// 上屏时刻。升级转发靠它算「挂了多久」。
    pub shown_at: Instant,
    /// 已经升级转发过了（只转一次，不反复骚扰）。
    pub escalated: bool,
}

impl LiveCard {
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

/// 后台线程 → 业务线程的请求：命令或同步查询。
pub enum Request {
    Work(crate::native::Work),
    Quit,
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
/// `std::sync::mpsc` 把请求送进业务线程；
/// 需要应答的请求另带一条 `std::sync::mpsc` 回来。业务线程 5 秒不答
/// （比如正在退出）就当没送到。
#[derive(Clone)]
pub struct Bridge {
    pub(crate) tx: mpsc::Sender<Request>,
    scripts: Arc<ScriptEngine>,
    /// 入口闸门：规则 + `on_ingress.js` 钩子。跑在**投递线程**上——
    /// 钩子是脚本，可能跑十几秒，不能占着业务线程。
    gate: Arc<Gate>,
}

const ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(5);

impl Bridge {
    pub fn channel(scripts: Arc<ScriptEngine>) -> (Self, mpsc::Receiver<Request>) {
        let (tx, rx) = mpsc::channel();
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
        self.tx.send(Request::Command(cmd)).is_ok()
    }

    fn roundtrip<T>(&self, make: impl FnOnce(mpsc::Sender<T>) -> Request) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(make(tx)).ok()?;
        rx.recv_timeout(ROUNDTRIP_TIMEOUT).ok()
    }

    /// 同步投递并等去向应答。`None` = 通知中心没应答（actor 卡住或
    /// 正在退出）——与 `Withheld` 分开：后者是静默闸门拦下、确实只入了
    /// 历史。分不清就会把“没送出去”说成“送出去了”。
    ///
    /// 入口闸门（规则 + 钩子）在这里跑：投递线程，不占业务线程。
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
            .send(Request::Command(Command::Ask(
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
pub struct NotificationCenter {
    pub config: Config,
    log: NotificationLog,
    store: NotificationHistoryStore,
    /// 设置文件路径。设置面板改完配置写回这里。
    settings_path: PathBuf,
    ack_store: AckStore,
    live: Vec<LiveCard>,
    stack_hovered: bool,
    pub(crate) capture_active: bool,
    quiet_count: usize,
    next_reminder: Option<f64>,
    silenced_until: Option<Instant>,
    /// 按组的静默租约。运行时状态，进程退出即消失，不进 settings.json。
    group_silence: BTreeMap<String, Instant>,
    timing: DwellTiming,
    hub: Arc<Hub>,
    scripts: Arc<ScriptEngine>,
    /// 脚本里的 `notify.push` / `notify.clear` 要绕回这条桥。测试不挂也能回填。
    pub bridge: Option<Bridge>,
    last_unread: Option<usize>,
    pub(crate) ticking: bool,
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
    save_task: Option<std::thread::JoinHandle<()>>,
    config_save_pending: bool,
    config_save_state: ConfigSaveState,
    /// 镜像到系统通知中心的次数。测试专用，生产构建里不存在。
    #[cfg(test)]
    mirrored: usize,
}

impl NotificationCenter {
    pub fn new(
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
        let mut center = Self {
            config,
            log,
            store,
            settings_path,
            ack_store: AckStore::new(AckStore::default_dir()),
            live: Vec::new(),
            stack_hovered: false,
            capture_active: false,
            quiet_count: 0,
            next_reminder: None,
            silenced_until: None,
            group_silence: BTreeMap::new(),
            timing,
            hub,
            scripts,
            bridge: None,
            last_unread: Some(unread),
            ticking: false,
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
        };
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
            || (self.config.privacy.redact_when_captured && self.capture_active)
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
    pub fn sync_schedules(&mut self, cx: &mut Runtime) {
        let now = cx.now();
        self.scheduler
            .sync(&self.config.schedules, now, crate::schedule::local_minute());
        self.start_ticker();
    }

    /// 换一份配置：能立刻生效的当场生效，落盘的防抖后写回设置文件。
    ///
    /// 越界值在这里被 `sanitize` 收回合法区间——设置面板是唯一写入口，
    /// 但配置文件是手写的，不能信任。
    pub fn set_config(&mut self, config: Config, cx: &mut Runtime) {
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
            cx.emit(UiCommand::Login {
                enabled: self.config.launch_at_login,
            });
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
        cx.configure(&self.config);
        if previous.history_limit != self.config.history_limit
            || previous.history_days != self.config.history_days
        {
            self.log.set_limit(self.config.history_limit);
            self.log.expire(self.config.history_days, now_secs());
            self.after_history_change(cx);
        }
        if previous.quiet_hours != self.config.quiet_hours {
            self.start_ticker();
        }
        self.quiet_summary(cx);
        self.schedule_config_save(cx);
        cx.notify();
    }
    pub(crate) fn retry_config_save(&mut self, cx: &mut Runtime) {
        self.schedule_config_save(cx);
    }

    fn schedule_config_save(&mut self, cx: &mut Runtime) {
        if self.config_save_pending {
            return;
        }
        self.config_save_pending = true;
        self.config_save_state = ConfigSaveState::Saving;
        cx.notify();
    }
    fn persist_config_now(&mut self, cx: &mut Runtime) {
        self.config_save_pending = false;
        self.config_save_state = match self.config.save_to(&self.settings_path) {
            Ok(()) => ConfigSaveState::Saved,
            Err(e) => {
                eprintln!("[config] 设置写盘失败：{e}");
                cx.emit(UiCommand::SaveError {
                    text: e.to_string(),
                });
                ConfigSaveState::Failed(e.to_string())
            }
        };
        cx.notify();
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

    pub fn handle(&mut self, request: Request, cx: &mut Runtime) {
        match request {
            Request::Work(f) => f(self, cx),
            Request::Quit => unreachable!(),
            Request::Command(command) => self.handle_command(command, cx),
            Request::History(reply) => {
                let _ = reply.send(self.history_snapshot());
            }
            Request::Status(reply) => {
                let _ = reply.send(self.status(cx.now()));
            }
        }
    }

    pub fn handle_command(&mut self, command: Command, cx: &mut Runtime) {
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
                if self.is_manually_silenced(cx.now()) {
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

    fn deliver(&mut self, mut item: CardPayload, cx: &mut Runtime) -> PushOutcome {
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

        let now = cx.now();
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
            cx.emit(UiCommand::Sound {
                name: sound.to_owned(),
            });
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
    fn ask(&mut self, item: CardPayload, wait: Duration, sink: WaitSink, cx: &mut Runtime) {
        let id = item.id;
        match self.deliver(item, cx) {
            PushOutcome::Withheld => return self.answer(id, sink, &AskOutcome::Withheld),
            PushOutcome::Dropped => return self.answer(id, sink, &AskOutcome::Dropped),
            PushOutcome::Displayed => {}
        }
        if let Some(card) = self.live.iter_mut().find(|card| card.item.id == id) {
            card.is_ask = true;
        }
        let deadline = cx.now() + wait;
        self.waiters
            .entry(id)
            .or_default()
            .push(Waiter { deadline, sink });
        self.start_ticker();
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
    fn schedule_backfill(&self, name: String, item: CardPayload, cx: &mut Runtime) {
        let id = item.id;
        let input = script::backfill_input(&item);
        let engine = self.scripts.clone();
        let bridge = self.bridge.clone();
        cx.work(move || {
            let mut host = BridgeHost { bridge };
            let output = engine.execute(&name, input, script::JOB_TIMEOUT, &mut host);
            move |center, cx| center.finish_backfill(id, output, cx)
        });
    }

    fn finish_backfill(&mut self, id: Uuid, output: ScriptOutput, cx: &mut Runtime) {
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
        cx: &mut Runtime,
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
        cx.work(move || {
            let mut host = BridgeHost { bridge };
            let output = engine.execute(&name, input, script::JOB_TIMEOUT, &mut host);
            move |center, cx| center.finish_hook(id, label, script_name, output, cx)
        });
    }

    /// 按钮钩子的结局：成功只把决策标成已执行；失败记下原因，并另推一张带
    /// 「重试」的诊断卡。
    fn finish_hook(
        &mut self,
        id: Uuid,
        label: String,
        script_name: String,
        output: ScriptOutput,
        cx: &mut Runtime,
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
    fn set_delivery(&mut self, id: Uuid, delivery: DeliveryState, cx: &mut Runtime) {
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
        cx: &mut Runtime,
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

    /// 「重试」：按保存的决策（动作、选项、批注、决策时刻）原样重发。
    /// 只重发确实失败过的；成功或进行中的决策不动。
    pub fn retry_action(&mut self, id: Uuid, cx: &mut Runtime) {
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
    fn rewrite(&mut self, item: CardPayload, cx: &mut Runtime) {
        let id = item.id;
        if let Some(index) = self.live.iter().position(|card| card.item.id == id) {
            let policy = self.resolve_policy(&item);
            let now = cx.now();
            let card = &mut self.live[index];
            card.policy = policy;
            card.remaining = policy.budget;
            card.deadline = None;
            card.hold_until = policy.hold_release_after.map(|duration| now + duration);
            card.age_out_at = policy.age_out_after.map(|duration| now + duration);
            card.item = item.clone();
            cx.present();
            self.start_ticker();
        }
        self.log.replace(id, item);
        self.after_history_change(cx);
    }

    /// 原地改**某一张**卡（按 id），屏上和历史一起改。
    ///
    /// `notify.update` 走这里：脚本知道卡的 id，要改的是那一张，不是同组的
    /// 最新一张。卡不在屏上（已经走了）就只改历史——脚本可能晚了几秒才回来。
    fn update_card(&mut self, id: Uuid, patch: LivePatch, cx: &mut Runtime) -> bool {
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
            finished.withheld = self.withhold(&finished, cx.now());
            self.log.mark_unread(id);
            if finished.withheld && self.is_silenced(cx.now()) {
                self.quiet_count += 1;
            }
            if !finished.withheld
                && let Some(sound) = self
                    .config
                    .sound
                    .sound_for(finished.grouping_key(), finished.urgency)
            {
                cx.emit(UiCommand::Sound {
                    name: sound.to_owned(),
                });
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
            cx.present();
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
    fn update_live(&mut self, group: &str, patch: LivePatch, cx: &mut Runtime) -> bool {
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
        cx.present();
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

    fn mirror_to_system(&mut self, item: &CardPayload, cx: &mut Runtime) {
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
        cx.emit(UiCommand::Mirror {
            title,
            body: crate::card::plain_text(&item.body_markdown),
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

    fn present(&mut self, item: CardPayload, cx: &mut Runtime) {
        let policy = self.resolve_policy(&item);
        let now = cx.now();
        let has_actions = !item.actions.is_empty();
        let insert = self.live.len() - usize::from(self.stack_hovered && !self.live.is_empty());
        let trace_card = crate::trace::card_seq(item.id);
        self.live.insert(
            insert,
            LiveCard {
                is_ask: false,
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
        cx.present();
        self.start_ticker();
    }
    fn retire(&mut self, id: Uuid, reason: DismissReason, cx: &mut Runtime) {
        self.retire_with_read_state(id, reason, false, cx);
    }

    fn retire_with_read_state(
        &mut self,
        id: Uuid,
        reason: DismissReason,
        mark_unread: bool,
        cx: &mut Runtime,
    ) {
        let Some(index) = self.live.iter().position(|c| c.item.id == id) else {
            return;
        };
        self.live.remove(index);
        crate::trace::event(
            "retire",
            format_args!(
                "card={} live={} reason={}",
                crate::trace::card_seq(id),
                self.live.len(),
                reason.label()
            ),
        );
        if mark_unread {
            self.log.mark_unread(id);
        } else if reason.marks_read() {
            self.log.mark_read(id);
        }
        if self.live.is_empty() {
            self.stack_hovered = false;
        }
        cx.present();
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

    pub(crate) fn wait_seconds(&self, id: Uuid, cx: &Runtime) -> Option<u64> {
        let now = cx.now();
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

    pub(crate) fn has_waiters(&self, id: Uuid) -> bool {
        self.waiters
            .get(&id)
            .is_some_and(|waiters| !waiters.is_empty())
    }

    pub(crate) fn close_banner(&mut self, id: Uuid, mark_unread: bool, cx: &mut Runtime) {
        self.retire_with_read_state(id, DismissReason::Closed, mark_unread, cx);
    }

    pub(crate) fn click_banner(&mut self, id: Uuid, cx: &mut Runtime) {
        if self.is_live(id) {
            self.tap(id, cx);
            self.close_banner(id, false, cx);
        }
    }

    /// 从历史删掉这些 id。还在屏上的横幅一并收掉，不标已读。
    /// `remember` = 记进撤销缓冲。只有用户主动的删除才记；重试时顺手收掉
    /// 诊断卡不算，否则会把真正可撤销的那次删除挤掉。
    fn delete_entries(&mut self, ids: &[Uuid], remember: bool, cx: &mut Runtime) {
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
    fn undo_remove(&mut self, cx: &mut Runtime) {
        let entries = std::mem::take(&mut self.last_removed);
        if entries.is_empty() {
            return;
        }
        self.log.restore_entries(entries);
        self.after_history_change(cx);
    }

    fn set_pinned(&mut self, ids: &[Uuid], pinned: bool, cx: &mut Runtime) {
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

    fn set_read(&mut self, ids: &[Uuid], read: bool, cx: &mut Runtime) {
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

    fn clear(&mut self, group: Option<String>, cx: &mut Runtime) {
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

    fn quiet_summary(&mut self, cx: &mut Runtime) {
        if self.quiet_count == 0 || self.is_silenced(cx.now()) {
            return;
        }
        let count = std::mem::take(&mut self.quiet_count);
        let mut summary = CardPayload::minimal(format!("静默期间收到 {count} 条通知"));
        summary.body_markdown = "在通知中心的「未上屏」中查看仍保留的消息".into();
        summary.native = Some(false);
        self.deliver(summary, cx);
    }

    fn set_silence(&mut self, minutes: Option<f64>, cx: &mut Runtime) {
        self.silenced_until = minutes
            .filter(|m| *m > 0.0)
            .map(|m| cx.now() + Duration::from_secs_f64(m * 60.0));
        self.quiet_summary(cx);
        self.start_ticker();
        self.broadcast_unread();
        self.broadcast_silence(cx);
        cx.notify();
    }

    /// 静默状态变了：WS 订阅者要能跟着改自己的行为（别再往静默的通道里灌）。
    fn broadcast_silence(&mut self, cx: &mut Runtime) {
        let status = self.status(cx.now());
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

    fn set_group_silence(&mut self, group: String, minutes: Option<f64>, cx: &mut Runtime) {
        let Some(key) = crate::validator::norm_group(Some(group.as_str())) else {
            return;
        };
        match minutes {
            Some(minutes) if minutes > 0.0 => {
                let until = cx.now() + Duration::from_secs_f64(minutes * 60.0);
                self.group_silence.insert(key, until);
            }
            _ => {
                self.group_silence.remove(&key);
            }
        }
        self.start_ticker();
        // 重画横幅，让系统按钮显示当前静音状态。
        cx.present();
        self.broadcast_silence(cx);
        cx.notify();
    }

    /// 立刻把一张阻塞卡降成稍后倒计时。普通卡已经有预算，这里不动它。
    pub fn snooze(&mut self, id: Uuid, cx: &mut Runtime) {
        let now = cx.now();
        let timing = self.timing;
        let Some(card) = self.live.iter_mut().find(|card| card.item.id == id) else {
            return;
        };
        if card.policy.budget.is_some() {
            return;
        }
        demote_live(card, now, timing);
        cx.present();
        self.start_ticker();
        cx.notify();
    }
    pub fn set_stack_hovered(&mut self, hovered: bool, cx: &mut Runtime) {
        if self.stack_hovered == hovered {
            return;
        }
        self.stack_hovered = hovered;
        if hovered {
            for card in &mut self.live {
                card.pause_countdown(cx.now());
            }
        }
        cx.present();
    }
    pub(crate) fn tap(&mut self, id: Uuid, cx: &mut Runtime) {
        let click_url = self.find_item(id).and_then(|item| item.click_url);
        if let Some(url) = click_url {
            cx.open_url(&url);
        }
        if self.log.mark_read(id) {
            self.after_history_change(cx);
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
        cx: &mut Runtime,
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
    fn dispatch_action(&mut self, card: Uuid, decision: Decision, retry: bool, cx: &mut Runtime) {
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
                || self
                    .waiters
                    .get(&card)
                    .is_some_and(|waiters| waiters.iter().all(|w| w.deadline <= cx.now())))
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
                cx.emit(UiCommand::Focus {
                    bundle: bundle_id.to_owned(),
                });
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
        cx: &mut Runtime,
    ) {
        let body = callback_body(
            action,
            notification_id,
            decision.comment.clone(),
            decision.option.as_ref(),
            decision.decided_at,
        );
        let label = action.label.clone();
        cx.work(move || {
            let outcome = ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(15))
                .redirects(0)
                .build()
                .post(&url)
                .set("Content-Type", "application/json")
                .send_string(&body.to_string())
                .map_err(|e| match e {
                    ureq::Error::Status(n, _) => format!("HTTP {n}"),
                    e => e.to_string(),
                })
                .and_then(|r| {
                    if (200..300).contains(&r.status()) {
                        Ok(())
                    } else {
                        Err(format!("HTTP {}", r.status()))
                    }
                });
            move |center, cx| center.finish_delivery(notification_id, outcome, &label, &url, cx)
        });
    }
    /// callback 的结局：成功只把决策标成已送达；失败记下原因，并推一张带
    /// 「重试」的诊断卡。
    fn finish_delivery(
        &mut self,
        id: Uuid,
        outcome: Result<(), String>,
        label: &str,
        target: &str,
        cx: &mut Runtime,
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

    pub(crate) fn remind(&mut self, id: Uuid, minutes: Option<u32>, cx: &mut Runtime) {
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
        self.start_ticker();
    }

    fn fire_reminders(&mut self, epoch: f64, cx: &mut Runtime) {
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
            item.withheld = self.withhold(&item, cx.now());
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

            || self.live.iter().any(|card| {
                card.remaining.is_some() || card.age_out_at.is_some() || card.hold_until.is_some()
            })
    }

    fn start_ticker(&mut self) {
        self.ticking = self.needs_clock();
    }
    pub(crate) fn tick(&mut self, cx: &mut Runtime) -> bool {
        // 时钟来自执行器：测试里是假钟，可以拨快；生产里就是 Instant::now()。
        let now = cx.now();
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
            cx.present();
            self.broadcast_unread();
            self.broadcast_silence(cx);
            cx.notify();
        }
        let held_by_stack = self.stack_hovered;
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
            let held = held_by_stack || card.hold_until.is_some_and(|t| t > now);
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
        if before != self.live.last().map(LiveCard::countdown) {
            cx.present();
        }
        for id in expired {
            self.retire(id, DismissReason::TimedOut, cx);
        }
        self.run_due_schedules(now, cx);
        self.check_escalations(now);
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
            cx.present();
            cx.notify();
        }
        if !timed_out.is_empty() {
            cx.present();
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
    fn check_escalations(&mut self, now: Instant) {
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
            self.forward_escalation(&item, webhook, token);
        }
    }

    /// 把一条没人理的 critical 通知 POST 出去。失败只记日志：转发失败不该
    /// 影响通知中心自己的行为。
    ///
    fn forward_escalation(&self, item: &CardPayload, webhook: &str, token: Option<&str>) {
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
        std::thread::spawn(move || {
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
        });
    }

    /// 到点的定时探针：在后台跑脚本，脚本自己决定推不推通知。
    ///
    /// 脚本失败时推一张诊断卡——静默失败等于没跑，用户以为探针还在工作。
    fn run_due_schedules(&mut self, now: Instant, cx: &mut Runtime) {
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
    fn run_schedule(&self, schedule: &crate::schedule::Schedule, cx: &mut Runtime) {
        let script_name = schedule.script.clone();
        let input = schedule.input();
        let notify_on_failure = schedule.notify_on_failure;
        // 闭包要 'static：计划自己带一份。
        let schedule = schedule.clone();
        let engine = self.scripts.clone();
        let bridge = self.bridge.clone();
        cx.work(move || {
            let mut host = BridgeHost { bridge };
            let output = engine.execute(&script_name, input, crate::script::JOB_TIMEOUT, &mut host);
            move |center, cx| center.finish_schedule(&schedule, output, notify_on_failure, cx)
        });
    }

    /// 探针跑完：成功就安静（脚本自己推了通知）；失败推一张诊断卡。
    fn finish_schedule(
        &mut self,
        schedule: &crate::schedule::Schedule,
        output: ScriptOutput,
        notify_on_failure: bool,
        cx: &mut Runtime,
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

    // ── 出口 ────────────────────────────────────────────────────────────

    /// 一次历史迁移：WS 未读帧（只在变化时）、防抖落盘、通知观察者。
    fn after_history_change(&mut self, cx: &mut Runtime) {
        self.update_next_reminder();
        if self.next_reminder.is_some() {
            self.start_ticker()
        }
        self.broadcast_unread();
        self.save_pending = true;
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

    pub(crate) fn flush(&mut self, cx: &mut Runtime, quit: bool) {
        if self.config_save_pending {
            self.persist_config_now(cx);
        }
        if self
            .save_task
            .as_ref()
            .is_some_and(|j| quit || j.is_finished())
        {
            let previous = self.save_task.take().unwrap();
            if previous.join().is_err() {
                eprintln!("[history] 保存线程异常");
            }
        }
        if self.save_pending && self.save_task.is_none() {
            self.save_pending = false;
            let log = self.log.clone();
            let store = self.store.clone();
            self.save_task = Some(std::thread::spawn(move || {
                if let Err(e) = store.save(&log) {
                    eprintln!("[history] 保存失败：{e}");
                }
            }));
            if quit {
                self.flush(cx, true);
            }
        }
    }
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

fn failed_script_card(original: &CardPayload, error: &str, logs: &[String]) -> CardPayload {
    let mut item = original.clone();
    item.script = None;
    item.body_markdown = script::failure_markdown(error, logs);
    item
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
#[cfg(test)]
#[path = "center_tests.rs"]
mod tests;
