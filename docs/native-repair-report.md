# 横幅与设置窗口修复记录

依据：`plan.md`。代码侧改动、自动化回归与重放脚本修复已完成；2026-12-16 在实机（120Hz 内置屏）完成同屏录屏对照、六场景回放和可执行的帧时序采集。
Instruments 全量采集受磁盘空间与 ktrace 体积限制失败；首次回放后期因系统锁屏中断的两个场景已于 10:37–10:39 解锁并激活应用后补测完成。2026-12-16 10:57–11:24 又为 `long`、`burst`、`live-update` 各补采单轮 6 秒 `Animation Hitches` trace（`/tmp/nc-perf/inst-long.trace`、`inst-burst.trace`、`inst-live4.trace`）；其中 `inst-live4` 在 rel 5.13–5.64s 出现约 29.6ms 的 frame-lifetime 长帧块，11:50–12:02 补采三轮干净 trace（`inst-live5.trace`、`inst-live6.trace`、`inst-live7.trace`）复核，确认 live4 长帧块与同时发生的系统 Teams 通知横幅显示对齐，三轮复采均未复现该长帧块（见下文）。其他场景仍未获得有效 Instruments 呈现数据。下面逐项标注实测口径与未测项，不编造数值。

## 已提交的改动

| 提交 | 范围 | 内容 |
|---|---|---|
| `c58504b` | 窗口调度 / 配置分发 | `src/center.rs`、`src/toast.rs`（建窗关闭阴影） |
| `f7eb141` | 横幅动效 / 退场内容复用 | `src/toast.rs` |
| `655079e` | 设置窗口初始化 / 搜索 / 编辑 | `src/settings_view.rs` |

### 窗口调度与配置分发（`c58504b`）

- `NotificationCenter::fit_toast_window` 改为按轮合并：一轮里的多次投递、测高回传和菜单变化只排一次
  `cx.defer`，执行时按最新状态计算最终高度，只调用一次 `resize`（仅高度变化时）和 `refresh`。
- 关闭 AppKit 矩形阴影从每次贴合移到 `ToastRoot::new`，建窗时设置一次。
- `set_config` 先判等，再按差异分发：URL scheme、开机自启、入口规则、定时计划、主题/几何、横幅设置、隐私、
  历史面板尺寸各自只在相关字段变化时处理。无关开关不再触发 `sync_schedules`、主题刷新、横幅窗口贴合或重建。

### 横幅动效与退场复用（`f7eb141`）

- 新卡首次渲染从首次可绘制帧的 `now` 起算，不再在存在退场卡时回退到 `shown_at`（会跳过开场）。
- macOS 右上角入场方向改为从右边缘水平滑入；Windows 角落和其余位置保持原方向，Legacy 保持原方向。
- 入场起始透明度从 0.24 改为 0；位移、透明度、退场接续抽成纯函数，补端点、单调性、打断连续性测试。
  具体时长、距离和淡入曲线仍待在 macOS 实机录屏校准。
- 退场卡片保留原 `BannerView` 的冻结副本（缓存倒计时与文案），转退场时失效一次缓存，之后用
  `Entity::cached` 复用已布局内容，不再每帧重建正文和按钮；退场层继续 occlude 阻止交互。

### 设置窗口（`655079e`）

- `SettingsView::new` 不再枚举字体、创建 17 个主题色盘、4 个横幅色盘和工坊编辑器：
  字体列表在首次渲染字体行时枚举并缓存；色盘和工坊在首次进入对应页时创建（`ensure_page_resources`）；
  未打开页面保留静态标题、说明和关键词，搜索照常命中。
- 搜索订阅只响应 `InputEvent::Change`；按查询值缓存匹配结果（`Filter`），查询不变时不重复过滤；
  行 key 使用每组原始行号，过滤不改变输入框/滑块的 keyed state 身份。
- `Field::Dropdown` 选项改为渲染时求值，字体下拉动态读取缓存列表和当前配置。
- 每个页面独立 `ScrollHandle`；清空搜索恢复原选择页和各自滚动位置。
- 主题连续调色通过 `App::defer` 合并同一帧内的中间值，只提交最后一个值。
- 面板根获得焦点并处理 ⌘F 聚焦搜索框；搜索框开启 `clean_on_escape`，Esc 清空查询（输入法组合由输入框先处理）。
- 横幅草稿「应用」只合并 `position` 与 `toast` 字段（已有测试确认不覆盖编辑期间其他页的修改）。

## 自动化验证

在 macOS arm64、项目工具链下运行：

- `cargo test --offline`：库测试 **288 passed / 0 failed**；CLI 线路测试 **15 passed / 0 failed**；
  main / mdn / doc-tests 均为 0 测试。
  - 首次全量运行时 `api::wire_tests::a_remote_bind_without_a_token_is_refused` 并行下失败一次
    （共享全局 flags 的并发竞争），单独运行和再次全量运行均通过；属既有测试并行性问题，本轮未改动 `src/api.rs`。
- `cargo clippy --offline --all-targets`：无警告、无错误。
- `bash -n tools/replay-toast.sh`：通过。
- 新增回归覆盖：
  - `src/center.rs`：同轮投递合并贴合、无关配置不触达窗口/主题、过期或重复测高空值忽略、
    悬停暂停整叠并从剩余时间续跑。
  - `src/toast.rs`：macOS 右上角方向、入场端点/单调性、入场中途关闭的位移与透明度连续性、
    存在退场卡时新卡首帧时钟仍取首次渲染时刻。
  - `src/settings_view.rs`：重资源按页懒初始化、清空搜索恢复原页与过滤缓存、跨页编辑不被横幅草稿覆盖、
    连续调色只落末值、⌘F 聚焦搜索与 Esc 清空。

## 重放脚本

`tools/replay-toast.sh` 通过现有 HTTP 接口覆盖：短文、长文、审批按钮、每 100ms 一条连发 10 条、
同组每秒 10 次原地更新持续 5 秒、入场中关闭、三张连续关闭。所有卡片带 `replay-` 分组，只清理自己的分组。

```bash
# 视觉对照（默认 1 轮）
tools/replay-toast.sh all
# 性能采集口径（关闭录屏后）
REPLAY_WARMUP=1 REPLAY_ROUNDS=30 tools/replay-toast.sh short
```

场景：`short long approval burst live-update close-during-enter consecutive-close`。

2026-12-16 实机回放时发现并修复 live-update 中 `$i：` 被 bash 误当变量名的问题（改为 `${i}`；修复前 0.34s 即退出且未发 PATCH）。`src/trace.rs` 及其调用点仍在工作区未提交。

## 实机校准与性能采集（2026-12-16）

### 环境与口径

- 系统：macOS 27.2.1 (26B131)，Apple Silicon MacBook Pro，内置 Liquid Retina XDR
  3456×2234（1728×1117 点 @2x），深色模式，`reduceMotion=0`，`reduceTransparency=0`。
  首次回放为 AC 供电（电量约 98%）；10:37 补测为电池供电（100%，实测刷新率仍为 120Hz）。
- 刷新率：`CGDisplayCopyDisplayMode` 实测 120.0Hz，`NSScreen.maximumFramesPerSecond=120`；
  帧预算 8.333ms，>1.5× 预算阈值为 12.5ms。
- 追踪：应用以 `NC_TRACE=1` 输出匿名 `NCTRACE` 事件（`src/trace.rs` 与 `src/center.rs`、
  `src/toast.rs` 插桩，均未提交），时间戳为系统 epoch ns。六场景各 30 轮回放数据保存在
  `/tmp/nc-perf/app-trace-1.log`、`/tmp/nc-perf/suite-markers.tsv`（前四场景）与
  `/tmp/nc-perf/app-trace-4.log`、`/tmp/nc-perf/suite-markers-4.tsv`（解锁后补测的两个场景），
  请求日志为 `/tmp/nc-perf/http-log.jsonl`。
- 前台条件：性能采集时需让横幅应用处于活动状态（`open -b com.yeheng.macdesktopnotify`）。
  应用在后台未激活时 GPUI 渲染会降到 33.3ms（30Hz），激活后恢复 8.33ms（120Hz）；本次补测
  首次后台运行的数据因此作废，下列结果来自激活后的干净重跑。
- 口径差异：`Instruments val2.trace` 及补采的 `inst-long/inst-burst/inst-live4.trace` 的呈现间隔取
  `hitches-frame-lifetimes` 的 `start+duration`（呈现时刻）：按每轮 push 后 0.32s、clear 后 0.30s
  的活跃窗口筛选（依据 frame start），窗口内按相邻 frame start 间隔 >50ms 切段并丢弃少于 3 帧的
  碎片段，段内按时间顺序计算呈现间隔。`close-during-enter`、`consecutive-close`（以及未列入表中
  的审批场景）仍没有有效 Instruments trace，表中“提交口径”使用 `NCTRACE render` 事件间隔（只记录
  最前 live 卡渲染，不含纯退场帧），不能冒充呈现时间线。首帧延迟在 NC_TRACE 口径下为
  `recv → 首个 opacity>0 的 render`；Instruments 单轮另给出 `recv → 首个可见提交` 和
  `recv → 首个呈现帧`。
- 锁屏与补测：首次回放进行到 02:11:22 时系统自动锁屏并关闭显示器（截图确认停在登录界面），
  之后 GPUI 动画帧停止。`live-update` 第 30 轮（02:11:18 开始）只采到 02:11:22.104，
  已从统计剔除，保留有效 29 轮；当时 `close-during-enter` 与 `consecutive-close` 的 30 轮
  没有有效动画帧，已作废。2026-12-16 10:34 解锁后，在保持显示器常亮且激活应用的条件下
  于 10:37–10:39 重跑这两个场景各 30 轮（`app-trace-4.log`、`suite-markers-4.tsv`），
  均获得完整 120Hz 入场渲染帧，已回填下表。

### 同屏录屏对照（`/tmp/nc-perf/final-vs2.mov`）

- 录制条件：3456×2234、14s VFR、162 帧；深色 `backdrop2` 浮窗铺底；先触发系统
  `terminal-notifier` 短通知，再触发本项目 `REPLAY_ROUNDS=1 tools/replay-toast.sh short`。
  录屏期间临时将“当镜像或共享屏幕时”设为允许通知，录制后已通过系统设置恢复为关闭。
- 录屏为 VFR，且浮窗/录屏状态下应用入场帧在录屏中呈 33.3ms 采样；以下仅用于视觉轨迹、
  边距和时长对照，不用于帧率性能。坐标已换算为屏幕点（1728×1117），阈值检测 bbox
  含卡片有效区域，精度约 1pt。

| 项目 | 系统横幅 | 本项目横幅 |
|---|---|---|
| 首次可见 | f058 t=2.2417s，右边缘仅露约 25pt 局部 | f123 t=9.1250s，距最终位置约 +32pt |
| 入场路径/时长 | 从屏幕右边缘整宽滑入（行程约 360pt），带模糊/淡入；约 0.42s 到位（2.65–2.72s 稳定） | 右侧 32pt 短滑入并淡入；代码 210ms，录屏首次可见到基本到位约 142ms（f123→f127，受 VFR 影响） |
| 稳定 bbox | (1368,43)-(1711,102)：宽 343pt、高 59pt；右距 17pt、顶距 43pt | (1360,57)-(1715,144)：宽 355pt、高 87pt；右距 13pt、顶距 57pt |
| 背景亮度 fill | 29 → 46 淡入 | 27 → 33 淡入 |
| 退场 | f097 t=7.1833s 仍稳定，f098 7.2000s 开始右移，f108 7.3667s 收尾，约 166.7ms | f146 t=11.6167s 起，f149–f152 右移并淡出，约 11.80s 消失；实测约 166–200ms（右移约 32pt，受阈值/淡出影响） |

当前 `SIDE_SLIDE=32`、入场 210ms、退场 175ms、起始透明度 0；与系统相比，入场距离和
时长差异明显，右距/顶距与卡片高度也有差异。本轮只采集基线，未改动这些常量。

### Instruments 采集

- 有效 trace：`/tmp/nc-perf/val2.trace`（6s，Animation Hitches，干净 fresh 应用、无录屏/浮窗、
  120Hz；短片短通知 1 轮，push 后 1s 清除）。已导出 `val2-hitches-renders.xml`、
  `val2-hitches-frame-lifetimes.xml`、`val2-hitches-updates.xml`、`val2-hitches-gpu.xml`、
  `val2-display-surface-swap.xml` 等。
- val2 实测：
  - push recv 相对 trace 2.25833s；首个 `opacity>0` 提交帧起始 2.26564s；呈现时刻
    （frame-lifetime start+duration）2.28177s；`recv→提交` 7.31ms，`recv→呈现` 23.44ms。
    252 行帧生命周期 duration：P50=16.13ms、P95=16.16ms、min=14.84ms、max=31.42ms。
  - 入场活跃段（呈现 2.28177–2.57344s）：36 帧、35 个间隔，P50=8.334ms，P95=8.336ms，
    max=8.339ms，0/35 超过 12.5ms。
  - 退场及收尾活跃段（呈现 3.29011–3.54010s）：27 帧、26 个间隔，P50=8.333ms，
    P95=14.584ms，max=33.333ms；2/26=7.69% 超过 12.5ms（16.67ms 与 33.33ms 各一次），
    连续超限最大 1。
  - 上述两段合计：63 帧、61 个间隔，P50=8.333ms，P95=8.337ms，P99=23.333ms，
    max=33.333ms，>1.5×预算 2/61=3.28%，连续超限最大 1。
- 补采 6s 单轮 trace（2026-12-16 10:57–11:24）：
  - 条件：`xcrun xctrace record --template 'Animation Hitches' --time-limit 6s --attach <pid>`；
    隔离应用以 `NC_TRACE=1` 启动，`open -a build/MacDesktopNotify.app` 激活前台（显示名为
    “通知中心”），`caffeinate -d -u -i` 保持显示器常亮；每场景使用 fresh 应用实例单轮重放。
    `long`、`burst` 按固定延迟触发；`live-update` 轮询 xctrace 临时 `.ktrace` 文件创建时刻，
    在其出现后约 0.33s 触发，使 push 落在 trace 相对 0.406s（frame-lifetimes 首帧从 0.35–0.42s
    开始）。`--time-limit 6s` 的实际帧数据跨度受限时结束后收尾写入影响，多次采集在
    6.75–8.37s 不等；本次 `long`=0.415–8.356s、`burst`=0.348–8.373s、
    `live-update`=0.406–7.656s。
  - `long`（`/tmp/nc-perf/inst-long.trace`，266 帧）：push recv rel 1.9243s，clear recv rel 4.4501s；
    首个可见 render rel 1.9426s（recv→提交 18.29ms），首个呈现帧 rel 1.9558s（recv→呈现 31.57ms）。
    活跃段 2 段共 36+26=62 帧、60 个间隔，P50=8.333ms，P95=8.754ms，P99=31.832ms，
    max=41.667ms；>12.5ms 3/60=5.00%，连续超限最大 1（16.67/25.00/41.67ms 各一次）。
    入场段 36 帧/35 间隔 P95=8.337ms、max=16.666ms、超限 1/35；退场段 26 帧/25 间隔
    P95=21.665ms、max=41.667ms、超限 2/25。
  - `burst`（`/tmp/nc-perf/inst-burst.trace`，674 帧）：10 次 push recv rel 2.201–3.293s，
    10 次 clear recv rel 4.627–5.536s；首个可见 render rel 2.210s（recv→提交 9.27ms），
    首个呈现帧 rel 2.231s（recv→呈现 30.22ms）。活跃段 2 段共 161+132=293 帧、291 个间隔
    （窗口内另有 1 个 2 帧/16.7ms 碎片段按口径丢弃），P50=8.333ms，P95=8.338ms，
    P99=16.666ms，max=50.003ms；>12.5ms 4/291=1.38%，连续超限最大 1（16.67ms×3、50.00ms×1）。
    入场段 161 帧/160 间隔 P95=8.336ms、max=50.003ms、超限 2/160；退场段 132 帧/131 间隔
    P95=8.339ms、max=16.666ms、超限 2/131。
  - `live-update`（`/tmp/nc-perf/inst-live4.trace`，627 帧，fresh 应用单轮）：push recv rel 0.4057s，
    50 条 update recv rel 0.775–6.826s，clear recv rel 7.4575s，退场帧延续到呈现 rel 7.672s。
    首个可见 render rel 0.4171s（recv→提交 11.46ms），首个呈现帧 rel 0.4385s（recv→呈现 32.78ms）。
    活跃段 17 个密集段共 615 帧、598 个间隔（另有 1 个 2 帧/16.6ms 碎片段按口径丢弃），
    P50=8.333ms，P95=16.667ms，P99=41.667ms，max=50.000ms；>12.5ms 51/598=8.53%，
    连续超限最大 5。退场段 24 帧/23 间隔 P95=8.337ms、max=8.338ms、超限 0/23。
    该轮呈现口径超限明显高于同期提交口径（该轮 NC_TRACE render 密集段 4/483=0.83%，30 轮提交
    口径 2.071%）；该轮 frame-lifetime duration 有 64 帧 >20ms（其中 61 帧位于 rel 5.1322–5.6425s，
    中位 29.56ms、范围 26.63–39.63ms；另外入场前后 3 帧 40.51/45.62/27.29ms）。
  - `live-update` 长帧块归因（`inst-live4`）：该轮 trace epoch 为 11:21:48.5605，5.1322–5.6425s
    对应墙钟 11:21:53.6927–11:21:54.203。同时段系统日志显示：11:21:53.671
    `NotificationCenter[97315]` 显示 `com.microsoft.skype.teams` 通知横幅（`displaying as banner`、
    `makeNotificationCenterWindow(visible: true)`、`notificationListWindowShould(orderIn: true)`，
    播放系统提示音 Rebound）；11:21:53.689 `WindowServer` 执行
    `[OrderWindowGroupFrontConditionally]: order window: 15d3 op: 1 relative: 0`；11:21:53.711
    `corebrightnessd` 记录 `key=EDRHeadroomRequest ... result=0`。该块内应用侧 render/framewait/gpu
    耗时中位数为 2.12/12.86/1.05ms，与相邻基线 4.3–4.9s 的 2.76/12.39/0.56ms 同量级；
    frame start/present 仍大体保持 8.33ms 节拍（present 间隔仅块起始 2 个 >12.5ms，最大 25.005ms）。
    因此这 29.6ms 是系统通知横幅弹出、窗口前置与 EDR 响应造成的呈现侧 frame-lifetime 延迟抬升
    （约 +13ms），不是应用自身 layout/render 长帧；live4 的 8.53% 呈现超限（51/598）主要来自整轮
    散布的帧提交间隙，而非该长帧块本身（块内仅 2/51）。
  - `live-update` 干净复采三轮（2026-12-16 11:50–12:02，条件同前：120Hz 内置屏、`--time-limit 6s`、
    fresh 应用单轮 `live-update`、`open -a` 前台激活、`caffeinate` 常亮；系统日志均无 NotificationCenter
    横幅显示、无 WindowServer 前置窗口、无 corebrightnessd EDR 请求；`live5` 窗口内仅
    11:50:43.470 前一条系统横幅过期消失与 11:50:43.808 `order window: 15d3 op: 0`，均早于其 trace
    epoch 11:50:44.204）：
    - `live5`（`/tmp/nc-perf/inst-live5.trace`，epoch 11:50:44.204，帧跨度 0.322–6.747s，763 帧）：
      push recv rel 0.3733s，50 条 update rel 0.710–6.807s；clear recv rel 7.4427s，未落入 trace 帧数据。
      frame-lifetime >20ms 仅冷启动/首次进入 3 帧（0.374s 47.42ms、0.407s 31.13ms、0.721s 25.83ms），
      无 29.6ms 长帧块。呈现活跃段 756 帧/755 间隔（单段连续），P50=8.333ms，P95=8.337ms，
      P99=8.339ms，max=25.000ms；>12.5ms 6/755=0.795%，连续超限最大 1。
      首个可见 render recv→提交 26.86ms、recv→呈现 48.51ms。
    - `live6`（`/tmp/nc-perf/inst-live6.trace`，epoch 11:52:20.300，帧跨度 0.352–6.993s，572 帧）：
      push recv rel 0.3818s，50 条 update rel 0.712–6.747s；clear recv rel 7.3756s，未覆盖。
      frame-lifetime >20ms 仅冷启动/首次进入 3 帧（0.382s 35.84ms、0.395s 39.93ms、0.724s 27.44ms），
      无 29.6ms 长帧块。活跃段 16 段共 564 帧/548 间隔（3 个 2 帧碎片段按口径丢弃），
      P50=8.333ms，P95=16.667ms，P99=41.667ms，max=50.002ms；>12.5ms 44/548=8.029%，连续超限最大 4。
      首个可见 render recv→提交 12.41ms、recv→呈现 28.05ms。
    - `live7`（`/tmp/nc-perf/inst-live7.trace`，epoch 12:01:49.295，帧跨度 0.380–7.447s，591 帧）：
      push recv rel 0.3913s，50 条 update rel 0.728–6.899s；clear recv rel 7.5404s，未覆盖。
      frame-lifetime >20ms 仅冷启动/首次进入 3 帧（0.392s 37.97ms、0.404s 34.56ms、0.736s 27.58ms），
      无 29.6ms 长帧块。活跃段 16 段共 577 帧/561 间隔（3 个 2 帧碎片段丢弃），
      P50=8.333ms，P95=16.667ms，P99=41.667ms，max=50.003ms；>12.5ms 62/561=11.052%，连续超限最大 7。
      首个可见 render recv→提交 14.26ms、recv→呈现 30.15ms。
    - 结论与限制：三轮干净复采均未复现 live4 的 29.6ms 长帧块，支持其来源为并发系统通知/合成层事件，
      而非应用自身；但三轮呈现超限率在 0.795%–11.052% 间波动（live6/live7 约 8%–11%，与 live4 的
      8.53% 同量级）。差异来自 frame-lifetime 记录的帧提交间隙：`live5` 记录 763 帧连续 120Hz
      （同期 NC_TRACE render 仅 526 条，部分在 trace 帧尾之后），`live6`/`live7` 分别只记录 572/591 帧
      并出现多次 40–75ms 帧起始间隙（间隙内 NC_TRACE 无 render 或仅少量帧）。该轮间口径波动的
      原因尚未确定，不能据此宣称 live-update 呈现时间线全面达标；另三轮 6s trace 的帧尾跨度
      （6.747/6.993/7.447s）均短于 clear recv（7.443/7.376/7.540s），未覆盖 clear/退场；仅 live4
      （帧尾 7.672s）覆盖退场段 24 帧/23 间隔，但含 5.13s 系统通知干扰段。
- 全量采集失败：02:02–02:13 计划采集 6 场景 30 轮（760s），`Animation Hitches` 生成约 358GB
  逻辑大小的原始 ktrace（0.5–1GB/s），保存时 `xctrace` 报
  `Transferred trace file is malformed`（exit 2）；系统盘仅剩约 12GB 且删除文件不回收空间
  （已用小文件验证），因此全量 Instruments 呈现时间线缺失；后续已补采 `long`、`burst`、
  `live-update` 的单轮 6 秒 trace（见上），其余场景（包括后补的 `close-during-enter`、
  `consecutive-close`）只有 NC_TRACE 提交口径，未编造呈现数据。

### 实机帧时间表（2026-12-16 实测）

> 帧预算 8.333ms，超限阈值 12.5ms；“连续超限”为连续超过 12.5ms 的最大间隔个数。
> “提交”为 NC_TRACE 提交口径；“呈现”为 Instruments 呈现口径（val2 及补采的 6s 单轮 trace）。

| 场景 | 刷新率 | 首帧延迟 P95 | 帧间隔 P95 | >1.5×预算占比 | 连续超限 | 窗口 resize/refresh 次数（每轮均值） |
|---|---|---|---|---|---|---|
| 短文首张 | 120Hz | 提交 7.88ms（NC_TRACE 30 轮 n=30，max 8.53ms）；val2 单轮 提交 7.31ms / 呈现 23.44ms | 呈现 8.34ms（Instruments val2 63 帧/61 间隔）；提交 8.38ms（NC_TRACE 968 间隔） | Instruments 3.28%（2/61）；NC_TRACE 0.207%（2/968） | 1（两者均） | 2.03 / 9.00（30 轮；fit 4.03/轮） |
| 长文 | 120Hz | 提交 16.83ms（30 轮 n=30，max 17.26ms）；6s 单轮 提交 18.29ms / 呈现 31.57ms | 呈现 8.75ms（Instruments 6s 单轮 62 帧/60 间隔）；提交 8.35ms（1049 间隔，max 8.45ms） | Instruments 5.00%（3/60）；NC_TRACE 0.000%（0/1049） | 呈现 1；提交 0 | 0.00 / 9.00（30 轮；fit 3.00/轮） |
| 连发 10 条 | 120Hz | 提交 16.16ms（30 轮 300 条，max 16.80ms）；6s 单轮 提交 9.27ms / 呈现 30.22ms | 呈现 8.34ms（Instruments 6s 单轮 293 帧/291 间隔）；提交 8.35ms（5619 间隔，max 49.98ms） | Instruments 1.38%（4/291）；NC_TRACE 0.356%（20/5619） | 呈现 1；提交 2 | 2.03 / 12.63（30 轮；fit 32.03/轮） |
| 同 ID 更新 5 秒 | 120Hz | 提交 16.53ms（有效 29 轮 n=29，max 17.02ms）；update→下次 render P95 7.92ms（1449/1450，miss 1，max 39.81ms）；6s 单轮 live4 提交 11.46ms / 呈现 32.78ms；复采 live5/6/7 提交 26.86/12.41/14.26ms、呈现 48.51/28.05/30.15ms | 呈现 16.67ms（live4 615 帧/598 间隔；live6 564/548；live7 577/561）；live5 8.34ms（756/755）；提交 8.35ms（14290 间隔，max 50.00ms） | Instruments live4 8.53%（51/598）；复采 live5 0.80%（6/755）、live6 8.03%（44/548）、live7 11.05%（62/561）；NC_TRACE 2.071%（296/14290） | 呈现 live4 5/live5 1/live6 4/live7 7；提交 3 | 0.00 / 27.03（有效 29 轮；fit 73.00/轮；entering render 754，新入场序列 29 次，无重播） |
| 入场中关闭 | 120Hz | 提交 16.34ms（30 轮 n=30，max 17.23ms） | 提交 8.92ms（291 间隔，max 9.25ms） | 0.000%（0/291） | 0 | 0.00 / 0.00（30 轮；fit 3.00/轮，prepaint 1.00/轮） |
| 连续关闭 | 120Hz | 提交 9.84ms（30 轮 90 次推送，max 12.40ms） | 提交 8.84ms（3061 间隔，max 49.99ms） | 2.908%（89/3061） | 2 | 5.00 / 6.00（30 轮；fit 12.00/轮，prepaint 4.00/轮） |

表注：

1. “窗口 resize/refresh 次数”来自 30 轮（`live-update` 为有效 29 轮）`NCTRACE fit` 中
   `resize=true` 次数与 `refresh` 事件次数的每轮均值；`fit` 含去重后的贴合事件。
2. `live-update` 有效 29 轮共 1450 条更新，`entering=true` 渲染共 754 帧（约每轮 26 帧），
   其中 `entering_ms < 5` 的渲染 29 次，与 29 轮新通知一一对应，原地更新没有重播入场；
   1450 条更新中只有 1 条在 150ms 内没有匹配到下一帧 render（miss 1）。
3. `close-during-enter`、`consecutive-close` 为 10:37–10:39 解锁并激活应用后的补测结果：
   首帧延迟取 `recv → 首个 opacity>0 的 render` 提交；`close-during-enter` 每轮约 60ms 后清除，
   只统计到 live 卡入场渲染（无纯退场帧日志）；`consecutive-close` 每轮 3 次推送共 90 次。
   两个场景均未获得有效 Instruments 呈现时间线。
4. 表中 `long`、`burst`、`live-update` 的 Instruments 呈现数据来自 2026-12-16 补采的单轮
   6 秒 trace（fresh 应用、前台激活、120Hz），与 30 轮 NC_TRACE 提交口径不是同一批回放。
   `live-update` 的 live4 帧跨度 7.656s，覆盖 push/50 次更新/clear/退场，但 rel 5.13–5.64s 的
   61 帧 >20ms（中位 29.56ms）经系统日志确认与 `com.microsoft.skype.teams` 系统通知横幅弹出、
   WindowServer 前置窗口（`order window: 15d3 op: 1`）及 corebrightnessd EDR 请求时间对齐，
   属外部呈现延迟而非应用 layout/render 异常；该轮 8.53% 呈现超限主要来自整轮散布的帧提交间隙。
   随后三轮干净复采（live5/live6/live7）均未复现 29.6ms 长帧块（仅冷启动 3 帧 >20ms），
   但呈现超限为 0.80%/8.03%/11.05%，live5 连续 120Hz、live6/7 有 40–75ms 帧间隙，轮间波动原因
   尚未确定；且三轮 6s trace 帧尾（6.747/6.993/7.447s）均未覆盖 clear/退场（clear recv 7.443/7.376/7.540s）。
   因此 live-update 呈现时间线仍未达到可复现的达标结论。

## 实机待办与未解决项

以下为仍未完成或需复测项，不构成通过：

1. **P0 对照基线**：已完成同机同缩放录屏与逐帧视觉基线（见上文 `final-vs2.mov` 对照）；
   系统入场为整宽约 0.42s、本项目为 32pt/210ms，右距、顶距和卡片高度也有差异。
   是否按基线调整 `SIDE_SLIDE = 32`、入场 210ms、退场 175ms 和起始透明度 0 待决定，本轮未改常量。
2. **追踪与性能**：匿名追踪点（请求/投递/贴合/ToastRoot 渲染/prepaint/退场）已加入工作区
   `src/trace.rs` 及调用点但未提交；已验证 120Hz 高刷，并完成六个场景 30 轮的 NC_TRACE
   提交时间线（`live-update` 有效 29 轮），以及 `short`（val2）与 `long`/`burst`/`live-update`
   的单轮 6 秒 Instruments 呈现时间线。Instruments 全量 30 轮因 358GB ktrace 与
   `Transferred trace file is malformed` 失败；`close-during-enter`、`consecutive-close` 等其余
   场景的呈现时间线及主线程/合成完整时间线仍缺；`live-update` 的 live4 29.6ms 长帧块已归因于
   并发系统通知横幅/窗口前置/EDR 请求，三轮干净复采未见该长帧块，但复采间呈现超限
   （0.80%–11.05%）波动原因与无单一干净全时间线（缺 clear/退场）仍待解决；采集时还需保持
   应用前台活动，否则帧率降到 30Hz。
3. **AppKit 图层方案**：后续已加入可选原生面板，见下方实测。GPUI 仍是默认实现。
4. **设置窗口刷新范围拆分**：侧栏、当前页、实时预览、保存状态仍在同一个 `SettingsView` 实体里，
   一次横幅草稿变化仍会让整页 render（虽然匹配过滤与静态数据已缓存）；尚未拆成独立子视图。
5. **字体枚举与工坊初始化**：已从打开窗口延迟到首次渲染/进入对应页，但仍在主线程一次完成，
   未利用首屏后的空闲帧分批准备。
6. **视觉与无障碍对齐**：系统设置控件基线、间距、菜单/色板弹层定位、失焦非活动态、
   焦点环、VoiceOver 标签、增强对比度、最小尺寸连续缩放裁剪均需实机逐项检查。
7. **其余实机场景**：展开列表与来信、菜单打开时可操作与不抢焦点、录屏脱敏即时清屏、深浅色、
   多屏缩放、六个位置透明区点击穿透与边缘裁剪、试弹与真实通知并发、保存时关闭重开。
8. **性能目标复测**：设置热态重开 ≤200ms、已有窗口前置 ≤100ms、切页/搜索/开关反馈 ≤50ms 均未测。

### AppKit 折叠横幅复测（2026-12-20）

在同机 1728 × 1117 pt 桌面上，按进程读取独立测试包的窗口边界。右上角短通知含标题、来源及一行正文，实测为 `(1368, 43, 343, 59)`，任务状态和审批为 343 × 75 pt，带进度条为 343 × 89 pt。短通知与上文系统样本的边界一致。Core Animation 入场配置为 360 pt、420 ms，退场为 167 ms。本轮没有逐帧比对系统动画。

AppKit 通过公开的 `NSGlassEffectView` 提供材质，旧系统回退到 `NSVisualEffectView`。用 `nm -m` 确认应用包中的玻璃视图为弱引用。原生面板测试覆盖无图标标题、悬停、窄屏菜单命中、进度、动画中断和立即隐藏。两种实现均通过短文、长文、审批、连发、进度更新、入场中关闭和连续关闭回放。
