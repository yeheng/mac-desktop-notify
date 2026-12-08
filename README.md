# MacDesktopNotify

macOS 桌面通知中心：屏上 toast 卡片栈 + 历史浏览 + **HTTP / WebSocket / Unix socket 三通道 API** + 用户脚本回填。

Rust + [GPUI](https://github.com/zed-industries/zed)（[gpui-kit](https://gpui-kit.com)）写的原生应用，不占 Dock，只在菜单栏留一个铃铛。

```bash
cargo build          # 产物 target/debug/gpui-nc
cargo test           # 150 个单测（含真实 socket 的线路测试）
cargo run            # 启动：菜单栏托盘 + 横幅窗口 + 三通道 API
```

托盘菜单只有三项：**历史记录**、**设置**、**退出**。应用是菜单栏 Accessory，不占 Dock。

历史面板是通知日志，不是编辑器。有记录时可以搜索标题、正文、分组和标签，按全部 / 未读 / 未上屏过滤，勾选后批量标已读、标未读或删除。点一行仍是打开链接并标已读。删除一条正在屏上的通知会同时收掉横幅。清空全部仍要再确认一次。面板打开后，方向键移动当前行，Home / End 跳到两端，回车等于点这一行，Delete 或 Backspace 删除已勾选的行（没有勾选就删除当前行），Esc 先取消清空确认、再取消勾选。搜索框有焦点时这些键留给输入。有分组的横幅上可以静音该组 60 分钟，和历史里的「静音此组」是同一条租约，不关掉正在显示的卡片。

---

## 装

### 从源码跑

```bash
git clone <repo> && cd mac-desktop-notify
cargo run
```

### 打一个 .app

```bash
./build_app.sh                 # 用 Cargo.toml 里的版本
VERSION=1.2.3 ./build_app.sh   # 指定版本
```

产物在 `build/MacDesktopNotify.app`。把它拖进 `/Applications` 即可。

**必须打成 .app 才能用深链**：`notch-notify://` 靠 `Info.plist` 里的 `CFBundleURLTypes` 才会被 Launch Services 派发，裸 `cargo run` 的二进制没有 bundle，那条路根本不存在（托盘图标与「菜单栏 Accessory」同理）。脚本是 ad-hoc 签名：首次打开若提示「无法验证开发者」，执行一次

```bash
xattr -dr com.apple.quarantine /Applications/MacDesktopNotify.app
```

### 设置面板

托盘「设置」或历史面板右上角的齿轮打开设置面板，分五页：**通用**（停留时长、卡片位置、系统通知镜像、critical 老化、历史条数）、**横幅**（宽度、边距、留白、阴影余量、正文行数）、**计时**（动作保持、critical 倒计时与稍后提醒）、**外观**（明暗模式、字体、字号、圆角、17 项配色）、**接口**（HTTP 开关与端口、Unix socket、历史面板尺寸）。

面板读的就是运行中的那份配置：**改动当场生效**（主题、计时、横幅几何立即跟随；卡片位置变了会重开横幅窗口——gpui 不能移动窗口），并在 300ms 防抖后写回设置文件，底栏显示「已保存 / 保存失败」。**没碰过的字段不进文件**：可选字段保持 `None`，主题覆盖仍由组件库默认值兜底。

| 项 | 生效时机 |
|---|---|
| 主题、计时、停留时长、横幅几何、历史条数 | 立即 |
| 卡片位置 | 立即（重开横幅窗口） |
| HTTP 开关与端口、Unix socket 开关 | **重启后生效**（监听器在启动时绑定） |

设置文件：`~/Library/Application Support/GpuiNc/settings.json`（`NC_SETTINGS_PATH` 可改道）。写入是「临时文件 + rename」原子落盘，权限 `0600`。

### 动作选项（callback 下拉）

动作可以带一列选项，让用户挑一项，**挑选结果跟着决策一起回传给发送方**。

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
| GET | `/v1/status` | — | `{"unreadCount":3,"historyCount":50,"silenced":false,"pendingCount":0,"groupSilence":[],"listening":{…}}` |

错误形状统一 `{"error":"原因"}`，校验失败额外带 `{"field":"title"}`。状态码：`400` 非法请求、`403` 非本机 Host/Origin、`404` 未知路径、`405` 已知路径错方法、`413` 请求体超限（> 32 KiB）、`431` 请求头超限（> 8 KiB）、`503` 通知中心不可用或连接数达上限。

- **静默**：`minutes` 缺省 = 60；`≤ 0` = 解除静默；上限 1440 分钟。带 `group` 时同一套规则只作用于这一组，不改全局租约；trim 后为空是 `400`。`DELETE /v1/silence` 仍只解除全局。组租约不进设置文件，进程退出即消失。静默拦下的历史条目带 `withheld: true`。
- **status** 的 `groupSilence` 是未到期的组租约，`[{group, until}]`，按组名排序。`listening` 除了 `http` / `unixSocket`，还有 `httpPort`、`socketPath`（实际绑上的端口与路径）、`httpError`、`socketError`、`socketNotice`——监听没就位时，启动后还会推一条「本地接口异常」卡片。
- **exec**：脚本失败也是 `200`，错误在载荷的 `error` 里。`timeoutMs` 缺省 10000，钳制到 100…10000。
- **history**：`limit` 缺省 20，钳制到 1…50；返回**最新**若干条（后缀）。
- **clear**：无体/空体 = 清全部；有体必须能解析——坏 JSON 报 `400`，**绝不**悄悄清全部。
- **push 的 outcome**：`displayed` = 已上屏；`withheld` = 被静默闸门拦下、只入了历史。通知中心没应答时是 `503`，**不会**拿 `withheld` 顶替——那会把「没送出去」说成「送出去了」。
- 响应一律 `Connection: close`（无 keep-alive）；请求头 ≤ 8 KiB。

### 本机与跨站防御

两道闸，都在路由之前：

- **Host 头**必须点名本机（`127.0.0.1` / `localhost` / `[::1]`）——防 DNS rebinding。缺席 Host = 非浏览器客户端（curl、脚本），放行。
- **Origin 头**必须指向本机——防跨站请求（CSRF）。浏览器发起的跨站 POST 一定带 Origin，所以「打开一个网页就往你桌面推通知 / 清历史 / 跑脚本」这条路是堵死的；不带 Origin 的命令行客户端放行。本机来源按 host 判，端口不比（浏览器的 Origin 带端口）。

两道闸都只挡浏览器来的请求。**本机上的任何进程**照样能调这个接口——它没有令牌，也没有沙箱。这是刻意的取舍：通知中心要能被 CI、脚本、编辑器随手调用。

### WebSocket

`GET /v1/events` 升级为 WebSocket（`Sec-WebSocket-Version` 必须是 `13`）。

服务端帧：

| 帧 | 形状 |
|---|---|
| 握手问候 | `{"type":"hello","unreadCount":3}` |
| 命令结果 | `{"type":"result","ok":true\|false,"ref":"<原样回传>","result":?,"error":?,"logs":[…]}` |
| 未读数变化 | `{"type":"unreadCount","count":4}` |
| 动作回执 | `{"type":"ack","token":"…","label":"…","notificationID":"…","decidedAt":<epoch秒>,"persisted":true}` |

客户端命令帧：`{"op":"push"|"clear"|"silence"|"exec", …}`，字段与对应 HTTP 端点一致（`push` 帧支持 `actions` / `tags` / `blocks` 数组）。每条命令一帧结果，用 `ref` 关联；`logs` 字段只在 `exec` 的结果帧里出现。

### URL Scheme

`notch-notify://` 由 deep link 接管（**需要 .app 包**，见「装」）：

- `notch-notify://push?title=…&body=…&urgency=critical&timeout=8&group=ci&tags=ci,prod&click=…&script=…&actions=<JSON数组>`
  `actions` 是一段 JSON 文本（≤ 1000 字符，解析失败按空处理）；`tags` 逗号分隔。
- `notch-notify://clear` —— 清全部；`notch-notify://clear?group=ci` —— 只清某组。
- `notch-notify://ack?token=…&label=…&input=1` —— **不是推送入口**，是动作按钮的 URL 形式：点了就写回执文件，不开浏览器。`input=1` 表示该按钮要一行批注。

`notify.http` 里有成套的调用示例。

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
| `clickUrl` | `http`/`https`/`mailto` |
| `script` | 脚本名（规则见下）；带 `script` 时 `title` 可缺省（占位标题） |
| `blocks` | 入口糖：`text` / `code` / `heading`（`level` 1…6）/ `list`（`items`, `ordered`）；脱糖成 Markdown 正文 |

**超长截断而非拒绝**；一个动作不合法只丢自己，推送永不因动作失败。

**动作的 url / script / callback**：本实现按**优先级**取第一个有效值（script > callback > url），而不是要求严格三选一。callback 只认 `http`/`https`。`url` 按钮只认 `http`/`https`/`mailto` 与 `notch-notify://ack`（其余 scheme 会被丢掉——`file://` 点下去等于把本地文件打开）。`callback` 的批注意图来自 `input` 标志；`url` 按钮的批注意图来自 ack URL 里的 `input=1`。

**blocks 的类型匹配会 trim 并转小写**（`"Text"`、`" CODE "` 都认）；未知类型丢弃；全部为空则让位给 `body`。

---

## 寿命规则

一张卡能活多久，是一张表（`src/dwell.rs`）：

| urgency | actions | budget（自退倒计时） | holds（挂起倒计时） | ages out（老化降级） |
|---|---|---|---|---|
| `critical` | — | 无（阻塞，永不自退） | 无 | 5 分钟后转 5 分钟倒计时 |
| 其他 | 有 | `timeout ?? dwell` | 有 | 无 |
| 其他 | 无 | `timeout ?? dwell` | 无 | 无 |

`dwell` 缺省 5 秒（设置项 `dwellSeconds`，可调 0.1…60）。`ageOutCriticals` 关时 critical 永不老化。按钮的 hold 在 5 分钟无人理会后释放。

屏上同时可以有很多张卡，但**每帧只排版最新 3 张**（折叠堆本来就只露 3 层）。推送再多也不会把界面拖成幻灯片。

---

## 脚本

### 放哪、叫什么

脚本放在 `~/Library/Application Support/MacDesktopNotify/scripts/<name>.js`。`<name>` 只接受 `[A-Za-z0-9_-]{1,64}`——这条规则同时是路径穿越防线。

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
2. **按钮钩子**：点了 `script` 类动作 → 卡片随点击退役，钩子在后台跑，失败推一条诊断通知。
3. **手动执行**：`POST /v1/exec` 或 WS `{"op":"exec"}` → 同步等结果。

并发上限 **4**，超出的执行立即失败（`error: "busy"`，不排队）。回填与钩子的预算是 **15 秒**，exec 缺省 10 秒（钳到 100 ms…10 s）。

**引擎是进程内 QuickJS**：超时由中断打断，不起子进程，也不留僵尸线程。

---

## 环境变量

### 行为开关

| 变量 | 取值 | 作用 |
|---|---|---|
| `NC_SILENCED` | `1`/`0` | `1` = 永久静默：只入历史，永不上屏（不受菜单/API 的定时静默影响） |
| `NC_AGE_OUT_CRITICALS` | `1`/`0` | `0` = critical 永不老化降级 |
| `NC_HTTP` | `1`/`0` | `0` = 不监听 TCP |
| `NC_SOCKET` | `1`/`0` | `0` = 不监听 Unix socket |
| `NC_HTTP_PORT` | 端口 | TCP 端口，缺省 `4770` |
| `NC_POSITION` | `topRight`/`topCenter`/`topLeft`/`bottomRight`/`bottomLeft`/`bottomCenter` | 卡片锚点 |
| `NC_DWELL` | ≥ `0.1` 秒 | 无 `timeout` 时的默认寿命 |
| `NC_SYSTEM_NOTIFICATION` | `off`/`whenHidden`/`always` | 镜像到系统通知中心的档位 |

**优先级：默认值 → `settings.json` → `NC_*` 环境变量。** 环境变量压过文件，是为了让 `NC_HTTP=0` / `NC_SOCKET=0` 这类「出事时用环境变量关掉接口」的手柄一直有效——设置面板写出来的文件带着全部字段（包括 `httpEnabled`），文件优先等于第一次改设置就把逃生阀弄失效。

`NC_SILENCED` 只播种运行时静默，永不持久化。

### 测试缝与调试

| 变量 | 作用 |
|---|---|
| `NC_SETTINGS_PATH` | 改道 `settings.json` |
| `NC_HISTORY_PATH` | 改道 `history.json` |
| `NC_SCRIPTS_DIR` | 改道脚本目录 |
| `NC_ACKS_DIR` | 改道回执目录 |

---

## 落盘路径

| 路径 | 内容 |
|---|---|
| `~/Library/Application Support/GpuiNc/settings.json` | 设置 |
| `~/Library/Application Support/GpuiNc/history.json` | 历史快照（`schemaVersion` / `items` / `readIds`） |
| `~/Library/Application Support/MacDesktopNotify/scripts/` | 用户脚本 `<name>.js` |
| `~/Library/Application Support/MacDesktopNotify/acks/` | 动作回执 `<token>.json` |
| `~/Library/Application Support/MacDesktopNotify/api.sock` | Unix socket |

写入一律「临时文件 + rename」原子落盘，权限 `0600`。历史快照读不动时**归档**而不是覆盖（`history-unreadable-<ts>.json`），绝不把坏档静默写成空历史。

`MacDesktopNotify/` 下的三处（脚本目录、回执目录、socket 路径）是**客户端契约**：别的工具（CI 脚本、编辑器插件）按这几个路径读写，改动会让既有客户端失效。设置与历史在本版自己的目录里，不与别的实现互相覆盖。

### 回执文件格式

`acks/<token>.json`：

```json
{"token":"approve-123","label":"批准","notificationID":"<uuid>","decidedAt":700000000.0,"comment":"staging 还没回归"}
```

两个刻意的怪癖，**不要「修」**：

- 键名是 `notificationID`（属性名原样，不是 camelCase）。
- `decidedAt` 是 **2001 参考纪元秒**（`JSONEncoder` 默认日期编码），不是 Unix 秒。WS 的 ack 帧里 `decidedAt` 才是 Unix 秒——这个不对称同样是契约。

`token` 只接受 `[A-Za-z0-9_-]{1,128}`；`comment` 上限 500 字符。

---

## 开发

```bash
cargo test                      # 150 个单测
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

CI（`.github/workflows/ci.yml`）跑的就是这三道闸；`v*` tag 上再打一个 `.app` 包发到 Release。

### 结构

```
src/
  main.rs         启动装配：主题 → actor → 三通道 API → 横幅窗口 → 托盘
  center.rs       通知中心 actor：投递、寿命时钟、横幅几何、历史、静默、脚本调度
  api.rs          HTTP + WebSocket + Unix socket 三通道（路由、codec、监听器）
  validator.rs    唯一的入口归一化闸（HTTP / WS / URL scheme / 脚本回填共用）
  model.rs        CardPayload / ActionKind / StatusLine
  dwell.rs        寿命表（纯函数）
  script.rs       进程内 QuickJS 引擎 + 回填/钩子逻辑
  history.rs      内存里的历史日志（history + 已读集）
  history_store.rs 历史持久化（三态加载 + 归档）
  ack_store.rs    回执存储（token 白名单 + 原子写）
  atomic_file.rs  原子落盘（tmp + rename + 0600）
  config.rs       配置：一个结构体、一个文件
  url_ingress.rs  notch-notify:// 解析
  card.rs         横幅文案与卡片上的按钮
  toast.rs        横幅窗口的根视图与几何
  history_view.rs 历史面板
  settings_view.rs 设置面板
  tray.rs         菜单栏托盘
  hub.rs          WS 事件扇出
  timefmt.rs      时间的人话格式
vendor/gpui-base/ 组件库的一份副本（只改了一个文件，见 vendor/README.md）
```

### 设计要点

- **单 actor、单通道**：HTTP/WS/socket 的后台线程、横幅上的按钮、历史面板、寿命时钟全部汇入主线程上的一个 actor 串行处理。actor 内部**没有阻塞 IO**：窗口操作、系统通知、打开链接、回执落盘、webhook 全是它的出口，测试时只测状态迁移。
- **一道归一化闸**：HTTP、WebSocket、URL scheme、脚本回填四条路共用 `validator.rs`。管线写两遍就会漏字段。
- **纯函数优先**：寿命表、几何计算、归一化、协议解析都是不碰状态的纯函数，测试直接断言它们；需要 GPUI 的部分用 `TestAppContext`。
- **失败可见**：接口没按配置就位、脚本跑失败、回调发不出去，都会推成一条看得见的诊断通知，不只写日志。

---

## 已知边界

- **本机接口没有令牌**：本机任何进程都能推通知、清历史、跑脚本。只挡了浏览器（Host/Origin 两道闸）。
- **深链要 .app 包**：`cargo run` 出来的二进制收不到 `notch-notify://`。
- **单实例靠共享 socket**：启动前探测 `MacDesktopNotify/api.sock`，被占了（另一个实例）就退出。`NC_SOCKET=0` 时没有这道保护——两个实例会抢同一个 TCP 端口。
- **屏上卡片只排版 3 张**：更旧的卡留在历史里，不再占渲染预算。
