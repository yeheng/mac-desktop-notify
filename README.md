# NC Replica

macOS 桌面通知中心：屏上 toast 卡片栈 + 历史浏览 + **HTTP / WebSocket / Unix socket 三通道 API** + 用户脚本回填。

Rust（Tauri 2）负责全部状态机与原生窗口手术，Vue 3 负责卡片渲染。`swift/` 是同一产品的 SwiftUI 旧实现，作为协议与行为的参照。

> **功能完整性核查**：逐个功能的「是否完整 / 验证结果 / 测试用例」见 [`docs/功能完整性核查.md`](docs/功能完整性核查.md)——含 11 项已知缺口与 20 条待补测试用例。

> **协议兼容**：本实现与 Swift 版共享 `MacDesktopNotify/` 下的**脚本目录**、**回执目录**与 **Unix socket 路径**，并刻意保持**回执文件的字节格式**一致。改动这三处会让既有客户端与脚本失效——它们是契约，不是实现细节。详见[落盘路径](#落盘路径)。

---

## GPUI 版（当前分支）

本分支是 **GPUI（Rust）重写版**，工程在仓库根目录，与上面的 Tauri 版是两份独立实现：

```bash
cargo build          # 产物 target/debug/gpui-nc
cargo test           # 106 个单测
cargo run            # 启动：菜单栏托盘 + 横幅窗口 + 三通道 API
```

托盘菜单只有三项：**历史记录**、**设置**、**退出**。应用是菜单栏 Accessory，不占 Dock。

历史面板是通知日志，不是编辑器。有记录时可以搜索标题、正文、分组和标签，按全部 / 未读 / 未上屏过滤，勾选后批量标已读、标未读或删除。点一行仍是打开链接并标已读。删除一条正在屏上的通知会同时收掉横幅。清空全部仍要再确认一次。面板打开后，方向键移动当前行，Home / End 跳到两端，回车等于点这一行，Delete 或 Backspace 删除已勾选的行（没有勾选就删除当前行），Esc 先取消清空确认、再取消勾选。搜索框有焦点时这些键留给输入。有分组的横幅上可以静音该组 60 分钟，和历史里的「静音此组」是同一条租约，不关掉正在显示的卡片。

### 与 Tauri 版的协议差异

- **脚本引擎是进程内 QuickJS**，不是 bun 子进程。目录、包装、`console.log` / `notify.push` / `notify.clear` / 同步 `fetch`、回填、按钮钩子、`/v1/exec` 和并发上限都按下面的「脚本」一节。超时由引擎中断打断。`NC_BUN_PATH` 与 `NC_SCRIPT_HOST_DIR` 本版不用。
- **`native` 是每条覆盖**：显式 `true` = 必镜像到系统通知中心（哪怕卡片已上屏），显式 `false` = 绝不镜像，缺省才跟随设置的档位。
- **单实例**：启动前探测共享 socket（`MacDesktopNotify/api.sock`）。它已被占用（另一个实例，或 Swift / Tauri 版）时本实例直接退出，不装托盘、不开窗口。
- **`/v1/status` 的 `listening`** 在既有 `http` / `unixSocket` 之外新增 `httpPort`、`socketPath`（实际绑上的端口与路径）、`httpError`、`socketError`、`socketNotice`（没按配置就位的原因；没有问题时为 `null`）。监听没就位时，启动后还会推一条「本地接口异常」卡片。

### 设置面板

托盘「设置」或历史面板右上角的齿轮打开设置面板，分五页：**通用**（停留时长、卡片位置、系统通知镜像、critical 老化、历史条数）、**横幅**（宽度、边距、留白、阴影余量、正文行数）、**计时**（动作保持、critical 倒计时与稍后提醒）、**外观**（明暗模式、字体、字号、圆角、17 项配色）、**接口**（HTTP 开关与端口、Unix socket、历史面板尺寸）。

面板读的就是运行中的那份配置：**改动当场生效**（主题、计时、横幅几何立即跟随；卡片位置变了会重开横幅窗口——gpui 不能移动窗口），并在 300ms 防抖后写回设置文件，底栏显示「已保存 / 保存失败」。**没碰过的字段不进文件**：可选字段保持 `None`，主题覆盖仍由组件库默认值兜底。

| 项 | 生效时机 |
|---|---|
| 主题、计时、停留时长、横幅几何、历史条数 | 立即 |
| 卡片位置 | 立即（重开横幅窗口） |
| HTTP 开关与端口、Unix socket 开关 | **重启后生效**（监听器在启动时绑定） |

设置文件：`~/Library/Application Support/GpuiNc/settings.json`（`NC_SETTINGS_PATH` 可改道）。写入是「临时文件 + rename」原子落盘；`NC_SILENCED` 只播种运行时静默，永不持久化。启动优先级仍是**默认值 → `NC_*` 环境变量 → `settings.json`**。

### 动作选项（callback 下拉）

GPUI 版新增：动作可以带一列选项，让用户挑一项，**挑选结果跟着决策一起回传给发送方**。

```json
{
  "title": "部署到哪个环境？",
  "actions": [{
    "label": "部署",
    "callback": "https://example.com/deploy",
    "options": [{ "label": "预发", "value": "staging" }, { "label": "生产" }]
  }]
}
```

- `value` 缺省与 `label` 相同；label ≤ 24 字、value ≤ 64 字、最多 8 项，坏项只丢自己。
- **只有 `callback` 动作带得动选项**——别的 kind（`url` / `script`）没有把选择送回去的通道，选项会被丢掉。
- 界面：横幅卡片上的动作按钮变成下拉（`content` 槽里的下拉按钮，菜单展开时横幅窗口会长高，免得菜单被裁掉）；历史面板里的同一个动作也是下拉。
- 回调载荷多一个 `option`：

  ```json
  {"label": "部署", "notificationID": "<uuid>", "decidedAt": 1700000000.0, "option": {"label": "生产", "value": "prod"}}
  ```

  没挑过就没有 `option` 这个键——老发送方不受影响。
- 动作同时要批注（`input: 1`）时：先挑一项，批注框打开并把挑中的那项显示在输入框旁边，发送时两者一起回传。

---

## 快速开始

```bash
# 依赖：Node ≥ 20、pnpm、Rust stable、macOS SDK
pnpm install

# 前端类型检查 + 构建
pnpm build          # = vue-tsc --noEmit && vite build

# 开发模式（Tauri + Vite 热更新）
pnpm tauri dev

# 打包
pnpm tauri build
```

脚本功能另需 [bun](https://bun.sh)（`bun` 或 `~/.bun/bin/bun`）。**没有 bun 时脚本功能降级**：`/v1/exec` 返回「bun 不可用」，推送回填把错误写进卡片正文，其余功能不受影响。

---

## 推送协议

### HTTP

默认监听 `127.0.0.1:4770`（`NC_HTTP=0` 可关）。Unix socket 默认 `~/Library/Application Support/MacDesktopNotify/api.sock`（`NC_SOCKET=0` 可关），两者承载**同一套路由**。

| 方法 | 路径 | 请求体 | 成功响应 |
|---|---|---|---|
| POST | `/v1/push` | 推送 JSON（见下） | `{"outcome":"displayed"\|"withheld","id":"<uuid>"}` |
| POST | `/v1/clear` | 可选 `{"group":"ci"}` | `{"ok":true}` |
| POST | `/v1/exec` | `{"script":"ci","input":{…},"timeoutMs":10000}` | `{"ok":true\|false,"result":?,"error":?,"logs":[…]}` |
| POST | `/v1/silence` | 可选 `{"minutes":60}`；另可带 `group` 只静音一组 | `{"ok":true,"silenced":true,"until":<epoch秒>}`；带组时多一个 `group` |
| DELETE | `/v1/silence` | — | `{"ok":true,"silenced":false}` |
| GET | `/v1/history?limit=20` | — | `{"items":[…],"unreadCount":3}` |
| GET | `/v1/status` | — | `{"unreadCount":3,"historyCount":50,"silenced":false,"pendingCount":0,"groupSilence":[],"listening":{"unixSocket":true,"http":true}}` |

错误形状统一 `{"error":"原因"}`，校验失败额外带 `{"field":"title"}`。状态码：`400` 非法请求、`403` 非本机 Host/Origin、`404` 未知路径、`405` 已知路径错方法、`413` 请求体超限（> 32 KiB）、`503` 连接数达上限。

- **静默**：`minutes` 缺省 = 60；`≤ 0` = 解除静默；上限 1440 分钟。带 `group` 时同一套规则只作用于这一组，不改全局租约；trim 后为空是 `400`。`DELETE /v1/silence` 仍只解除全局。组租约不进设置文件，进程退出即消失。静默拦下的历史条目带 `withheld: true`。
- **status** 的 `groupSilence` 是未到期的组租约，`[{group, until}]`，按组名排序。
- **exec**：脚本失败也是 `200`，错误在载荷的 `error` 里。`timeoutMs` 缺省 10000，钳制到 100…10000。
- **history**：`limit` 缺省 20，钳制到 1…50；返回**最新**若干条（后缀）。
- **clear**：无体/空体 = 清全部；有体必须能解析——坏 JSON 报 `400`，**绝不**悄悄清全部。
- 响应一律 `Connection: close`（无 keep-alive）；请求头 ≤ 8 KiB。

### WebSocket

`GET /v1/events` 升级为 WebSocket（`Sec-WebSocket-Version` 必须是 `13`）。Origin 只放行本机与 `file://`。

服务端帧：

| 帧 | 形状 |
|---|---|
| 握手问候 | `{"type":"hello","unreadCount":3}` |
| 命令结果 | `{"type":"result","ok":true\|false,"ref":"<原样回传>","result":?,"error":?,"logs":[…]}` |
| 未读数变化 | `{"type":"unreadCount","count":4}` |
| 动作回执 | `{"type":"ack","token":"…","label":"…","notificationID":"…","decidedAt":<epoch秒>,"persisted":true}` |

客户端命令帧：`{"op":"push"|"clear"|"silence"|"exec", …}`，字段与对应 HTTP 端点一致（`push` 帧支持 `actions` / `tags` / `blocks` 数组）。每条命令一帧结果，用 `ref` 关联；`logs` 字段只在 `exec` 的结果帧里出现。

### URL Scheme

`notch-notify://` 由 deep-link 插件接管：

- `notch-notify://push?title=…&body=…&urgency=critical&timeout=8&group=ci&tags=ci,prod&click=…&script=…&actions=<JSON数组>`
  `actions` 是一段 JSON 文本（≤ 1000 字符，解析失败按空处理）；`tags` 逗号分隔。
- `notch-notify://clear` —— 清全部；`notch-notify://clear?group=ci` —— 只清某组。
- `notch-notify://ack?token=…&label=…&input=1` —— **不是推送入口**，是动作按钮的 URL 形式：点了就写回执文件，不开浏览器。`input=1` 表示该按钮要一行批注。

---

## 推送字段

| 字段 | 规则 |
|---|---|
| `title` | 必填（除非带 `script`），trim 后 ≤ **200** 字（按字素簇，不切碎 emoji） |
| `body` | ≤ **5000** 字 |
| `timeout` | 秒，**1…60**；NaN/Inf 视为未提供 |
| `group` | trim 后 ≤ **64** 字；空白组永不折叠任何东西 |
| `tags` | 最多 **8** 个，每个 ≤ **24** 字，大小写不敏感去重 |
| `actions` | 最多 **3** 个；`label` ≤ **24** 字且非空 |
| `island` | `{text?, icon?, progress?}`；`progress` 钳到 0…1；全空则整体缺席 |
| `native` | `true`/`false` 或整数（≠0 算真）；缺省跟随应用设置 |
| `clickUrl` | 合法 URL |
| `script` | 脚本名（规则见下）；带 `script` 时 `title` 可缺省（占位标题） |
| `blocks` | 入口糖：`text` / `code` / `heading`（`level` 1…6）/ `list`（`items`, `ordered`）；脱糖成 Markdown 正文 |

**超长截断而非拒绝**；一个动作不合法只丢自己，推送永不因动作失败。

**动作的 url / script / callback**：本实现按**优先级**取第一个有效值（script > callback > url），而不是要求严格三选一。callback 只认 `http`/`https`。`callback` 的批注意图来自 `input` 标志；`url` 按钮的批注意图来自 ack URL 里的 `input=1`。

**blocks 的类型匹配会 trim 并转小写**（`"Text"`、`" CODE "` 都认）；未知类型丢弃；全部为空则让位给 `body`。

---

## 寿命规则

一张卡能活多久，是一张表（`src-tauri/src/dwell.rs`）：

| urgency | actions | budget（自退倒计时） | holds（挂起倒计时） | ages out（老化降级） |
|---|---|---|---|---|
| `critical` | — | 无（阻塞，永不自退） | 无 | 5 分钟后转 5 分钟倒计时 |
| 其他 | 有 | `timeout ?? dwell` | 有 | 无 |
| 其他 | 无 | `timeout ?? dwell` | 无 | 无 |

`dwell` 缺省 5 秒（设置项 `dwellSeconds`，可调 0.1…60）。`ageOutCriticals` 关时 critical 永不老化。按钮的 hold 在 5 分钟无人理会后释放。

---

## 脚本

### 放哪、叫什么

脚本放在 `~/Library/Application Support/MacDesktopNotify/scripts/<name>.js`（**与 Swift 版共享目录**）。`<name>` 只接受 `[A-Za-z0-9_-]{1,64}`——这条规则同时是路径穿越防线。

### 怎么写

脚本正文被包成 `return function (input) { … }` 调用，因此顶层 `return` 可用。脚本只看得见三个桥和一个入参：

| 全局 | 说明 |
|---|---|
| `console.log(…)` | 日志；最多保留最近 200 行、每行 2000 字符 |
| `notify.push(fields)` | 推一条新通知，返回 `"displayed"` / `"withheld"` / `"rejected: …"`。**不允许再带 `script`**（防递归），`actions` 只认 `{label, url}` |
| `notify.clear(group?)` | 清全部或某组 |
| `fetch(url, options?)` | **同步**返回响应（10 秒超时，只允许 http/https）。这就是为什么脚本能写 `const r = fetch(...)` |

`input` 的字段：`{id, title, body, urgency, timeout?, group?, actions?[]}`。动作钩子的 `input` 是 `{label, comment?, args?, notification}`。

### 三条触发路径

1. **回填**：推送带 `script` 字段 → 推送先落地（标题是 `⏳ 脚本生成中：<name>`），脚本返回的**对象**里出现的字段覆盖原消息（缺席的键保持原值；唯一例外 `clickUrl`，缺席即清除）。覆盖后的字段全部重新走一遍入口归一化。脚本失败也是回填：正文变成 `⚠️ 脚本失败：…` 并附日志尾部 3 行。
2. **按钮钩子**：点了 `script` 类动作 → 卡片随点击退役，钩子后台跑，失败推一条诊断通知。
3. **手动执行**：`POST /v1/exec` 或 WS `{"op":"exec"}` → 同步等结果。

并发上限 **4**，超出的执行立即失败（`error: "busy"`，不排队）。回填与钩子的预算是 **15 秒**，exec 缺省 10 秒（钳到 100 ms…10 s）。

**引擎是进程内 QuickJS**：超时由中断打断，不起子进程，也不留僵尸线程。`NC_BUN_PATH` 本版不用。

---

## 环境变量

### 行为开关

| 变量 | 取值 | 作用 |
|---|---|---|
| `NC_SILENCED` | `1`/`0` | `1` = 永久静默：只入历史，永不上屏（不受菜单/API 的定时静默影响） |
| `NC_AGE_OUT_CRITICALS` | `1`/`0` | `0` = critical 永不老化降级 |
| `NC_FULLSCREEN_HIDE` | `1`/`0` | `0` = 前台全屏应用时不压制通知 |
| `NC_EXCLUDE_SCREEN_RECORDING` | `1`/`0` | `0` = 允许被屏录/截图看到 |
| `NC_SOUND` | `1`/`0` | `0` = 不响提示音 |
| `NC_HAPTICS` | `1`/`0` | `0` = 不触发触觉反馈 |
| `NC_HTTP` | `1`/`0` | `0` = 不监听 TCP |
| `NC_SOCKET` | `1`/`0` | `0` = 不监听 Unix socket |
| `NC_HTTP_PORT` | 端口 | TCP 端口，缺省 `4770` |
| `NC_POSITION` | `topRight`/`topCenter`/`topLeft`/`bottomRight`/`bottomLeft`/`bottomCenter` | 卡片锚点 |
| `NC_MOTION_ENTER` / `NC_MOTION_EXIT` | `slide`/`fade`/`zoom`/`bounce`/`none` | 入/退场动效 |
| `NC_AWAY` | `off`/`historyOnly`/`criticalOnly` | 用户离开时的行为 |
| `NC_OPACITY` | `0.4`…`1.0` | 材质不透明度 |
| `NC_DWELL` | ≥ `0.1` 秒 | 无 `timeout` 时的默认寿命 |
| `NC_SYSTEM_NOTIFICATION` | `off`/`whenHidden`/`always` | 镜像到系统通知中心的档位 |
| `NC_HOTKEY` | `1`/`0` | `0` = 关掉 ⌃⌥N 全局热键 |
| `NC_AUTOSTART` | `1`/`0` | 登录时启动 |

启动优先级：**默认值 → `NC_*` 环境变量 → `settings.json`**（文件是设置存储，覆盖环境）。`NC_SILENCED` 只播种运行时静默，永不持久化。

### 测试缝与调试

| 变量 | 作用 |
|---|---|
| `NC_SETTINGS_PATH` | 改道 `settings.json` |
| `NC_HISTORY_PATH` | 改道 `history.json` |
| `NC_SCRIPTS_DIR` | 改道脚本目录 |
| `NC_SCRIPT_HOST_DIR` | 改道 bun 宿主文件目录 |
| `NC_ACKS_DIR` | 改道回执目录 |
| `NC_BUN_PATH` | Tauri 版指定 bun；GPUI 版忽略 |
| `NC_ALLOW_CAPTURE` | 置任意值即允许屏录/截图看到窗口（默认排除） |
| `VITE_DEBUG_SOLID` | `1` = 用 DOM 纯色盖住原生毛玻璃（调试用，默认 `0`） |

---

## 落盘路径

| 路径 | 内容 | 与 Swift 版 |
|---|---|---|
| `~/Library/Application Support/NcReplica/settings.json` | 设置 | 私有 |
| `~/Library/Application Support/NcReplica/history.json` | 历史快照（`schemaVersion` / `items` / `readIds`） | 私有 |
| `~/Library/Application Support/NcReplica/script-host/` | bun 宿主文件（`host.js` / `bridge_worker.js`，内置资源） | 私有 |
| `~/Library/Application Support/MacDesktopNotify/scripts/` | 用户脚本 `<name>.js` | **共享** |
| `~/Library/Application Support/MacDesktopNotify/acks/` | 动作回执 `<token>.json` | **共享** |
| `~/Library/Application Support/MacDesktopNotify/api.sock` | Unix socket | **共享** |

写入一律「临时文件 + rename」原子落盘。历史快照读不动时**归档**而不是覆盖（`history-unreadable-<ts>.json`），绝不把坏档静默写成空历史。

### 共享契约：回执文件格式

`acks/<token>.json`：

```json
{"token":"approve-123","label":"批准","notificationID":"<uuid>","decidedAt":700000000.0,"comment":"staging 还没回归"}
```

两个刻意的怪癖，**不要"修"**：

- 键名是 `notificationID`（Swift 属性名，不是 camelCase）——为了与 Swift 版字节兼容。
- `decidedAt` 是 **2001 参考纪元秒**（`JSONEncoder` 默认日期编码），不是 Unix 秒。WS 的 ack 帧里 `decidedAt` 才是 Unix 秒——这个不对称同样是契约。

`token` 只接受 `[A-Za-z0-9_-]{1,128}`；`comment` 上限 500 字符。

---

## 已知行为分歧（与 Swift 版）

| 项 | 本实现（Tauri） | Swift 版 |
|---|---|---|
| 动作 `url`/`script`/`callback` | 按**优先级**取第一个有效值（script > callback > url） | 要求**严格三选一**，否则整个动作丢弃 |
| 脚本引擎 | `bun` 子进程，超时**杀掉** | 进程内 JavaScriptCore，超时留下僵尸线程（另有 8 线程熔断线） |
| 历史文件 | `NcReplica/history.json`，`readIds` / `clickUrl`，timestamp 为 **Unix 秒** | `MacDesktopNotify/history.json`，`readIDs` / `clickURL`，timestamp 为 **2001 参考纪元秒** |
| 卡片展开/收起 | 无收起态，卡片恒显直展 | 有展开/收起与 10 秒自动收起 |
| 卡片背景 | 原生 `NSVisualEffectView` + DOM 只画文字 | SwiftUI 视图自带背景 |

### 设置项接线（原「尚未落地」清单，2026-10-26 已全部落地）

下列设置此前「只存不用」，现已全部接上消费者（详见 [`docs/功能完整性核查.md`](docs/功能完整性核查.md) §6.3）：

| 设置 | 落地方式 |
|---|---|
| `hotkeyEnabled`（⌃⌥N 全局热键） | `tauri-plugin-global-shortcut`：⌃⌥N 打开历史面板；被占用时推诊断通知 |
| `autostart`（登录时启动） | `tauri-plugin-autostart`（LaunchAgent），设置变化即时注册/注销 |
| `screenRecordingExclude`（屏录隐藏） | 配置驱动 `setSharingType`；`NC_ALLOW_CAPTURE=1` 仍是调试逃生门 |
| `motionDamping`（弹簧阻尼） | 前端 `springEase()` 按阻尼动态生成 cubic-bezier（0.86 → 无回冲，0.68 → 轻回冲，更低更弹） |

完整的缺口清单见 [`docs/功能完整性核查.md`](docs/功能完整性核查.md)。

历史文件虽然字段不同，但**目录不同**，两版互不覆盖对方的历史。

---

## 开发

```bash
# Rust 单测（102 个，含 11 个真实 socket 集成测试）
cd src-tauri && cargo test --lib

# Rust lint（零告警）
cd src-tauri && cargo clippy --all-targets

# 前端类型检查 + 构建
pnpm build
```

### 结构

```
src-tauri/src/
  lib.rs         启动装配：单实例锁、命令注册、托盘、深链
  stack.rs       卡片栈状态机：单 actor + 单事件通道（全部 IO 在 Notifier 后面）
  dwell.rs       寿命表（纯函数）
  model.rs       CardPayload / ActionKind / StatusLine
  validator.rs   唯一的入口归一化闸（所有门共用）
  api.rs         HTTP + WebSocket + Unix socket 三通道
  script.rs      脚本回填的纯逻辑
  script_host.rs bun 子进程引擎（并发闸 / 看门狗 / 日志环）
  script_store.rs 脚本文件读取（名字白名单）
  platform.rs    macOS 平台层：NSPanel 手术、材质面、点击穿透、主线程缓存
  notifier.rs    actor 的 IO 出口（广播 / 窗口 / 声音 / 系统通知镜像）
  manager.rs     命令层（薄壳）+ 设置 DTO
  config.rs      配置：一个结构体、一个文件
  history.rs     历史日志（history + 已读集 + prune 不变式）
  history_store.rs 历史持久化（三态加载 + 归档）
  ack_store.rs   回执存储（token 白名单 + 原子写）
  actions.rs     动作执行：ack 回执落盘 + callback webhook
  url_ingress.rs notch-notify:// 解析
  layout.rs      锚点与窗口几何（纯计算）

src/
  stores/        两个 webview 各一份 store（toast / settings）
  composables/   useFrameReporter（原生材质面几何同步）、useDwellProgress（倒计时插值）
  components/    toast/ 卡片栈、settings/ 设置与历史页
  lib/invoke.ts  所有 Tauri 调用的唯一入口（失败可见）
```

### 设计要点

- **单 actor、单通道**：命令（前端意图）、入口（投递）与定时器到点全部汇入同一条 tokio 通道串行处理，对应 Swift 的 `@MainActor`。状态机内部**没有 IO**——窗口、声音、系统通知、打开链接全在 `Notifier` 后面，测试用 `NullNotifier`。
- **一张寿命表**：`dwell.rs` 是「这张卡能活多久」的唯一答案，状态机只负责应用它。
- **一道归一化闸**：HTTP、WebSocket、URL scheme、脚本回填四条路共用 `validator.rs`。管线写两遍就会漏字段。
- **一次迁移一次广播**：状态变更只广播一次，广播里带完整快照（前端只是镜像）。
- **失败可见**：所有 Tauri 调用走 `src/lib/invoke.ts`，失败会推成一条看得见的诊断通知；每帧的高频路径只记日志，不刷屏。
