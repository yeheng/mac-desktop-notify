# MacDesktopNotify

macOS 桌面通知中心：屏上 toast 卡片栈 + 历史浏览 + **HTTP / WebSocket / Unix socket 三通道 API** + 用户脚本回填。

Rust + [GPUI](https://github.com/zed-industries/zed)（[gpui-kit](https://gpui-kit.com)）写的原生应用，不占 Dock，只在菜单栏留一个铃铛。

```bash
cargo build          # 产物 target/debug/gpui-nc
cargo test           # 275 个测试（260 单测 + 15 个 mdn 线路测试）
cargo run            # 启动：菜单栏托盘 + 横幅窗口 + 三通道 API
```

托盘图标跟着状态走：有未读时铃铛上点一个红点，静默时画一道斜杠，提示里写「3 条未读 · 已静默」。菜单除历史记录 / 设置 / 退出外，还有**全部标为已读**、**静音 1 小时 / 解除静默**、最近用过的几个分组的**静音 / 解除**（已静默的排前面）和**发一条测试通知**。应用是菜单栏 Accessory，不占 Dock。

历史面板是通知日志，不是编辑器。有记录时可以搜索标题、正文、分组和标签，按全部 / 未读 / 未上屏过滤，勾选后批量标已读、标未读或删除。点一行仍是打开链接并标已读。删除一条正在屏上的通知会同时收掉横幅。清空全部仍要再确认一次。面板打开后，方向键移动当前行，Home / End 跳到两端，回车等于点这一行，空格展开或收起当前行，Delete 或 Backspace 删除已勾选的行（没有勾选就删除当前行），⌘Z 撤销最近一次删除（只有一步；清空全部或清某个组之后不能再撤销），⌘F 聚焦搜索，Esc 先取消清空确认、再取消勾选。搜索框有焦点时这些键留给输入。有分组的横幅上可以静音该组 60 分钟，和历史里的「静音此组」是同一条租约，不关掉正在显示的卡片。

行里还有几样日常用得上的：

- **置顶**：行尾的图钉。置顶的排在列表最前，不按时间走。
- **精确筛选**：点行里的分组、标签（`#标签`）或紧急度标记，就只看这一类。搜索是子串匹配（搜 `ci` 会把正文里的 `circle` 也带出来），这个是精确匹配。列表上方出现筛选条，逐个移除或一次清除；同类的条件之间是「或」，不同类之间是「与」。
- **展开全文**：行尾的箭头。正文不再截成三行，代码块等宽显示，右上角能一键复制 Markdown 原文。
- **决策摘要**：做过审批的条目写着当时选了什么、带没带批注、送没送到；失败的带「重试」（见下面的「决策记录与重试」）。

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

### 命令行 `mdn`

`cargo build` 会多出一个 `target/debug/mdn`——通知中心的伴侣命令行。它和通知中心**不共享进程**，就是一个 HTTP / Unix socket 客户端（路径与协议常量取自同一份库，不另写一套）。

```bash
mdn push --title "构建完成" --body "42 个用例全过" --group ci --tag ci
mdn ask  --title "部署到生产？" --action "批准#primary" --option "批准:灰度" --wait 120
mdn wrap --only-fail -- make test        # 失败才推通知；退出码照抄 make 的
mdn silence 30 --group ci                # 只静音这一组 30 分钟
mdn silence --off                        # 解除全局静默
mdn status
mdn watch                                # 订阅事件流，每帧一行 JSON
```

- 默认走 `127.0.0.1:4770`（`--port` 或 `NC_HTTP_PORT` 可改）；`--unix` 改走 `MacDesktopNotify/api.sock`，`--socket PATH` 指定路径。
- 动作的小语法：`'标签'`（纯回答，给 `ask` 用）、`'标签#primary'`（带样式）、`'标签=URL'`（打开链接）、`'标签@URL'`（回调）、`'标签!脚本名'`（跑脚本）。`--option '动作标签:选项[=值]'` 给某个动作加下拉项；指向不存在的动作会报错，不会静悄悄丢掉。
- `--json '<整份推送体>'` 绕过所有选项拼装。
- **退出码**：`0` 成功（`ask` = 用户决定了）、`1` 传输或协议错误、`2` 用法错误；`ask` 另有 `2` 决策没送达、`3` 卡片离屏、`4` 等待超时、`5` 被静默拦下。`wrap` 原样返回被包命令的退出码——通知推不出去也不改它。
- `wrap` 默认成功失败都推；`--only-fail` 只在失败时推。失败的卡片是 critical，分组默认 `wrap:<命令名>`，同一条命令反复跑会互相顶替而不是堆一屏。

### 设置面板

托盘「设置」或历史面板右上角的齿轮打开设置面板，分五页：**通用**（停留时长、卡片位置、系统通知镜像、critical 老化、历史条数、一键发测试通知、放行的 URL scheme、提示音、定时静默、录屏脱敏、开机自启）、**横幅**（宽度、边距、留白、阴影余量、正文行数）、**计时**（动作保持、critical 倒计时与稍后提醒）、**外观**（明暗模式、字体、字号、圆角、17 项配色）、**接口**（HTTP 开关与端口、Unix socket、历史面板尺寸）。

面板读的就是运行中的那份配置：**改动当场生效**（主题、计时、横幅几何立即跟随；卡片位置变了会重开横幅窗口——gpui 不能移动窗口），并在 300ms 防抖后写回设置文件，底栏显示「已保存 / 保存失败」。**没碰过的字段不进文件**：可选字段保持 `None`，主题覆盖仍由组件库默认值兜底。

| 项 | 生效时机 |
|---|---|
| 主题、计时、停留时长、横幅几何、历史条数 | 立即 |
| 卡片位置 | 立即（重开横幅窗口） |
| HTTP 开关与端口、Unix socket 开关 | **重启后生效**（监听器在启动时绑定） |

设置文件：`~/Library/Application Support/GpuiNc/settings.json`（`NC_SETTINGS_PATH` 可改道）。写入是「临时文件 + rename」原子落盘，权限 `0600`。

「通用」页底部有一组**测试**按钮：普通通知、带进度条、关键审批（允许 / 驳回）、带选项的部署审批。点一下就发一条，不用敲 curl——调外观配色时顺手就能看效果。卡片走和 API 一样的投递入口，所以横幅、历史、决策记录看到的都是真实行为；审批按钮用的是本机回执（`notch-notify://ack`），不会往任何外部地址发请求。静默时测试卡只会进历史。

### 动作选项与样式

动作可以带一列选项，让用户挑一项，**挑选结果跟着决策一起回传给发送方**。

```json
{
  "title": "部署到哪个环境？",
  "actions": [{
    "label": "部署",
    "style": "primary",
    "callback": "https://example.com/deploy",
    "options": [{ "label": "预发", "value": "staging" }, { "label": "生产" }]
  }]
}
```

- `value` 缺省与 `label` 相同；label ≤ 24 字、value ≤ 64 字、最多 8 项，坏项只丢自己。
- **选项只挂在能把结果送回去的动作上**：`callback`、`script`、回执按钮（`notch-notify://ack`）、纯回答（`reply`）。普通网页链接（`url`）没有回传通道，选项会被丢掉。
- 挑中的那一项送到哪：`callback` 的请求体多一个 `option`；回执文件和 WS 的 `ack` 帧多一个 `option`；脚本钩子的 `input` 多一个 `option`；`/v1/ask` 的应答体多一个 `option`。没挑过就没有这个键——老发送方不受影响。
- `style` 是按钮的视觉语义：`"primary"` 强调主操作，`"danger"` 警示不能点错的那个（也认 `"destructive"`）；缺省是描边按钮。「允许 / 驳回」这种一对，值得标上。
- 界面：横幅上 1~3 个动作**全部**铺在正文下面，带选项的是下拉（菜单展开时横幅窗口会长高，免得菜单被裁掉）；历史面板里一样。
- 回调载荷长这样：

  ```json
  {"label":"部署","notificationID":"<uuid>","decidedAt":1700000000.0,"option":{"label":"生产","value":"prod"}}
  ```

- 动作同时要批注（`input: 1`）时：先挑一项，批注框打开并把挑中的那项显示在输入框旁边，发送时两者一起回传。

### 决策记录与重试

能把结果送回去的动作（`callback`、`script`、回执按钮、纯回答 `reply`）算一次**决策**。点了哪个、挑了什么、批注写了什么、什么时候点的，都记在这条通知的历史条目里（`resolution`，随 `history.json` 落盘，`/v1/history` 也带出来）。

- **送达后不能再点**：历史里这条通知的决策按钮不再画——再点一次等于把同一次批准重发。同一条上的普通链接不受影响，照常能点。
- **失败可以重试**：回调没送到（非 2xx、连不上）或脚本钩子抛错时，除了照旧推一张诊断卡，历史里还会记下原因。诊断卡和历史行上都带「重试」，按**原来的动作、选项、批注和决策时刻**再发一次，`decidedAt` 不变——发送方可以按 `(notificationID, decidedAt)` 认出这是同一次决策的重发，而不是又一次批准。重试成功后，指向这次失败的诊断卡一并收掉。
- 打开网页链接（普通 `url` 动作）不算决策：不记录，点几次都行。
- 纯回答（`reply`）没有外部出口可失败：点了就算送达，`/v1/ask` 的等待者立刻拿到 `decided`。

---

## 推送协议

### HTTP

默认监听 `127.0.0.1:4770`（`NC_HTTP=0` 可关）。Unix socket 默认 `~/Library/Application Support/MacDesktopNotify/api.sock`（`NC_SOCKET=0` 可关），两者承载**同一套路由**。

| 方法 | 路径 | 请求体 | 成功响应 |
|---|---|---|---|
| POST | `/v1/push` | 推送 JSON（见下） | `{"outcome":"displayed"\|"withheld","id":"<uuid>"}` |
| POST | `/v1/ask` | 推送 JSON + 可选 `waitTimeout`（秒） | `{"status":"decided"\|"failed"\|"dismissed"\|"withheld"\|"timeout","id":"<uuid>",…}`（见「同步提问」） |
| PATCH | `/v1/live/{group}` | 补丁 JSON（`title` / `body` / `island` / `actions`） | `{"ok":true,"updated":true\|false,"group":"ci"}`（见「原地更新」） |
| POST | `/v1/clear` | 可选 `{"group":"ci"}` | `{"ok":true}` |
| POST | `/v1/exec` | `{"script":"ci","input":{…},"timeoutMs":10000}` | `{"ok":true\|false,"result":?,"error":?,"logs":[…]}` |
| POST | `/v1/silence` | 可选 `{"minutes":60}`；另可带 `group` 只静音一组 | `{"ok":true,"silenced":true,"until":<epoch秒>}`；带组时多一个 `group` |
| DELETE | `/v1/silence` | — | `{"ok":true,"silenced":false}` |
| GET | `/v1/history?limit=20` | — | `{"items":[…],"unreadCount":3}` |
| GET | `/v1/status` | — | `{"unreadCount":3,"historyCount":50,"silenced":false,"pendingCount":0,"groupSilence":[],"listening":{…}}` |

错误形状统一 `{"error":"原因"}`，校验失败额外带 `{"field":"title"}`。状态码：`400` 非法请求、`403` 非本机 Host/Origin、`404` 未知路径、`405` 已知路径错方法、`413` 请求体超限（> 32 KiB）、`431` 请求头超限（> 8 KiB）、`429` 同时等待的提问太多、`503` 通知中心不可用或连接数达上限。

- **静默**：`minutes` 缺省 = 60；`≤ 0` = 解除静默；上限 1440 分钟。带 `group` 时同一套规则只作用于这一组，不改全局租约；trim 后为空是 `400`。`DELETE /v1/silence` 仍只解除全局。组租约不进设置文件，进程退出即消失。静默拦下的历史条目带 `withheld: true`。
- **status** 的 `groupSilence` 是未到期的组租约，`[{group, until}]`，按组名排序。`listening` 除了 `http` / `unixSocket`，还有 `httpPort`、`socketPath`（实际绑上的端口与路径）、`httpError`、`socketError`、`socketNotice`——监听没就位时，启动后还会推一条「本地接口异常」卡片。
- **exec**：脚本失败也是 `200`，错误在载荷的 `error` 里。`timeoutMs` 缺省 10000，钳制到 100…10000。
- **history**：`limit` 缺省 20，钳制到 1…50；返回**最新**若干条（后缀）。条目里除了推送字段，还有 `read`、`withheld`、`pinned`（置顶时才有），以及做过决策时的 `resolution`：`{"actionIndex":2,"label":"部署","option":{"label":"生产","value":"prod"},"comment":"走灰度","decidedAt":1700000000.0,"delivery":{"state":"failed","reason":"HTTP 502"}}`。`option` 和 `comment` 没有就不出键；`delivery` 三种状态同一个形状——`{"state":"done"}`、`{"state":"pending"}`，失败的多一个 `reason`。
- **clear**：无体/空体 = 清全部；有体必须能解析——坏 JSON 报 `400`，**绝不**悄悄清全部。
- **push 的 outcome**：`displayed` = 已上屏；`withheld` = 被静默闸门拦下、只入了历史。通知中心没应答时是 `503`，**不会**拿 `withheld` 顶替——那会把「没送出去」说成「送出去了」。
- 响应一律 `Connection: close`（无 keep-alive）；请求头 ≤ 8 KiB。

### 同步提问

`POST /v1/ask` 把「推一条通知」和「等用户回答」合成一次调用：卡片上屏，连接**阻塞**到用户做出决策、卡片离屏或等待超时，然后一次返回结局。它是给脚本和 CI 用的——`curl` 挂在那儿等批准，比轮询历史干净。

```bash
curl -s localhost:4770/v1/ask -d '{
  "title": "部署到生产？",
  "urgency": "critical",
  "actions": [
    {"label": "批准", "style": "primary", "reply": true, "options": [{"label": "灰度"}, {"label": "全量"}]},
    {"label": "再等等", "reply": true}
  ],
  "waitTimeout": 120
}'
```

- 请求体 = 一份普通推送 JSON，多一个可选 `waitTimeout`（**秒**，缺省 120，钳制到 1…600；不是数字报 `400` 并带 `field: "waitTimeout"`）。
- 应答恒 `200`，靠 `status` 区分结局：

  | `status` | 含义 | 额外字段 |
  |---|---|---|
  | `decided` | 用户选了动作，决策也送达了 | `action`、`label`、`decidedAt`、`delivery`，挑了选项/写了批注时多 `option` / `comment` |
  | `failed` | 用户选了动作，但回传没送到（回调失败、脚本抛错、回执写盘失败） | 同上，另带 `reason` |
  | `dismissed` | 卡片离屏，没人做决策 | `reason`：`timeout` / `closed` / `replaced` / `cleared` / `deleted` / `action`（点了普通链接，不是决策） |
  | `withheld` | 被静默闸门拦下，只进了历史——立刻返回，不等 |
  | `timeout` | 等的人先超时了，决策还没发生 | — |

- **`reply` 动作**：只有 `label` 的动作一向会被丢掉；加 `"reply": true`（或 `1`）才留下，语义是「把这次选择回传给正在等的人」，没有任何外部出口。`reply` 排在 `script` / `callback` / `url` 之后——同一条动作上写了别的出口，`reply` 不生效。
- **答复的是结局，不是「用户点过了」**：`callback` / `script` 动作要等投递有结果（成功或失败）才答复，所以等待者可能比用户的手慢几秒。
- 同时阻塞的提问上限 **16** 条（每条占一个连接线程），超出回 `429`。通知中心没应答时是 `503`——不会编一个 `timeout` 顶替。
- WebSocket 上有同名操作：`{"op":"ask", …}`，结果帧先回 `{"type":"result","ok":true,"id":"…","pending":true}`，结局稍后以 `askResult` 帧扇出（形状同上面的应答体，多一个 `type`）。

### 原地更新

`PATCH /v1/live/{group}` 改这一组**最新的一张在屏卡**，不新推一条、不动寿命。进度条、长跑任务的日志尾部、事后才出现的按钮，都该走这里——每 500ms 重推一条只会把屏幕堆满，还把入场动画重播十次。

```bash
curl -s -X PATCH localhost:4770/v1/live/ci -d '{"island":{"text":"60%","icon":"rocket","progress":0.6}}'
# {"ok":true,"updated":true,"group":"ci"}
```

- 只认四个字段：`title`、`body`、`island`、`actions`。认不出的字段忽略（与推送同款宽容），但一个可更新字段都没有是 `400`——拼错字段名不能静悄悄地什么都不做。
- **`island` 传 `{}` = 清掉状态行**；传 `null` 是「别动它」。`actions` 走和推送一样的归一化（含严格形状检查）。
- **寿命不动**：已经跑起来的倒计时不重置，阻塞卡不因为被更新就转成倒计时。
- `title` / `body` 是组件推入时定死的，改它们只能摘掉重推——**入场动画会重播一次**。`island` / `actions` 画在 content 闭包里，只刷窗口，不重播。
- 该组没有在屏的卡（已超时、关掉、被顶替）不是错误：回 `200 {"ok":true,"updated":false}`。通知中心没应答是 `503`。
- 历史里同一条一并改（`history.json` 与 `/v1/history` 看到的是最终状态）；WS 同步发一帧 `{"type":"updated","id":"…","group":"…"}`。
- WebSocket：`{"op":"update","group":"ci","island":{…}}`，结果帧只说 `ok`。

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
| 动作回执 | `{"type":"ack","token":"…","label":"…","notificationID":"…","decidedAt":<epoch秒>,"persisted":true}`；挑过下拉选项时多一个 `"option":{"label":"…","value":"…"}` |
| 已投递 | `{"type":"delivered","id":"<uuid>","outcome":"displayed"\|"withheld"}` |
| 决策 | `{"type":"decision","id":"<uuid>","action":0,"label":"批准","decidedAt":<epoch秒>,"delivery":{"state":"done"}}`；挑了选项/写了批注时多 `option` / `comment`。决策做出时发一次（`delivery` 是 `pending`），回传有结局再发一次 |
| 离屏 | `{"type":"dismissed","id":"<uuid>","reason":"timeout"\|"closed"\|"replaced"\|"cleared"\|"deleted"}`；决策离屏不发这帧 |
| 原地更新 | `{"type":"updated","id":"<uuid>","group":"ci"}` |
| 静默变化 | `{"type":"silenceChanged","silenced":true,"until":<epoch秒>\|null,"groupSilence":[{"group":"ci","until":<epoch秒>}]}` |
| 提问结局 | `{"type":"askResult","id":"<uuid>","status":"decided"\|"failed"\|"dismissed"\|"withheld"\|"timeout",…}`（字段同 `/v1/ask` 应答体） |

客户端命令帧：`{"op":"push"|"ask"|"update"|"clear"|"silence"|"exec", …}`，字段与对应 HTTP 端点一致（`push` / `ask` 帧支持 `actions` / `tags` / `blocks` 数组）。每条命令一帧结果，用 `ref` 关联；`logs` 字段只在 `exec` 的结果帧里出现。`ask` 的结果帧只说「已上屏」，结局走 `askResult`。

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
| `urgency` | `low` / `normal` / `critical`；横幅上分别是灰铃铛、蓝色 i、红色叉 |
| `timeout` | 秒，**1…60**；NaN/Inf 视为未提供 |
| `group` | trim 后 ≤ **64** 字；空白组永不折叠任何东西 |
| `tags` | 最多 **8** 个，每个 ≤ **24** 字，大小写不敏感去重 |
| `actions` | 最多 **3** 个；`label` ≤ **24** 字且非空；可带 `style`（见「动作选项与样式」） |
| `island` | `{text?, icon?, progress?}`；`progress` 钳到 0…1；全空则整体缺席。横幅和历史里画成状态行加进度条；`icon` 认一组语义名（`rocket`、`check`、`error`、`warning`、`clock`、`git`…），认不出的原样当文字显示 |
| `native` | `true`/`false` 或整数（≠0 算真）；缺省跟随应用设置 |
| `clickUrl` | `http`/`https`/`mailto`，以及放行的 scheme（见下） |
| `script` | 脚本名（规则见下）；带 `script` 时 `title` 可缺省（占位标题） |
| `blocks` | 入口糖：`text` / `code` / `heading`（`level` 1…6）/ `list`（`items`, `ordered`）；脱糖成 Markdown 正文 |

**超长截断而非拒绝**；一个动作不合法只丢自己，推送永不因动作失败。

**动作的 url / script / callback / focus / reply**：本实现按**优先级**取第一个有效值（script > callback > url > focus > reply），而不是要求严格三选一。callback 只认 `http`/`https`。`url` 按钮只认 `http`/`https`/`mailto`、`notch-notify://ack`，以及**用户在设置里放行的 scheme**（见下）。`focus` 是 bundle id（字母数字与 `.-_`，≤ 128 字），点了把那个应用切到前台——不是决策：不记 `resolution`，没有回传通道，所以选项和批注都会被丢掉。`reply` 要显式写 `"reply": true`（或 `1`）才生效：只有 `label` 的动作照旧丢掉。`callback` 与 `reply` 的批注意图来自 `input` 标志；`url` 按钮的批注意图来自 ack URL 里的 `input=1`。

**放行的 URL scheme**：默认只有 `http` / `https` / `mailto` 与回执按钮能点开——`file://` 点下去等于把本地应用启动起来，通知不该有这份权力。要让 `vscode://`、`slack://` 这类 scheme 能用：设置面板「通用 → 链接」里填（逗号分隔），或 `settings.json` 的 `allowedUrlSchemes`，或 `NC_ALLOWED_URL_SCHEMES=vscode,slack`。**`file`、`javascript`、`data`、`vbscript`、`about` 永远放行不了**，写了也会被过滤掉。这份白名单是进程级策略：校验闸与历史解码共用同一份，改了当场生效。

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
| `notify.update(id, fields)` | 原地改**指定 id** 的那张卡（屏上与历史一起），返回 `"updated"` / `"rejected: …"`。字段规则同 `/v1/live`：`title` / `body` / `island` / `actions`，寿命不动 |
| `kv.get(key)` / `kv.set(key, value)` / `kv.del(key)` / `kv.keys()` | 键值存储：键 ≤ 128 字、值 ≤ 64 KiB、总数 ≤ 1000。原子落盘在 `MacDesktopNotify/kv.json`（0600）。写入被拒时返回 `{ok:false, error:…}` |
| `fetch(url, options?)` | **同步**返回响应（10 秒超时，只允许 http/https）。这就是为什么脚本能写 `const r = fetch(...)` |

`input` 的字段：`{id, title, body, urgency, timeout?, group?, actions?[]}`。动作钩子的 `input` 是 `{label, comment?, option?, args?, notification}`——`comment` 和 `option` 是用户点按钮时写的那句批注、挑的那一项，没有就不出这两个键。

### 三条触发路径

1. **回填**：推送带 `script` 字段 → 推送先落地（标题是 `⏳ 脚本生成中：<name>`），脚本返回的**对象**里出现的字段覆盖原消息（缺席的键保持原值；唯一例外 `clickUrl`，缺席即清除）。覆盖后的字段全部重新走一遍入口归一化。脚本失败也是回填：正文变成 `⚠️ 脚本失败：…` 并附日志尾部 3 行。
2. **按钮钩子**：点了 `script` 类动作 → 卡片随点击退役，钩子在后台跑，失败推一条诊断通知。
3. **手动执行**：`POST /v1/exec` 或 WS `{"op":"exec"}` → 同步等结果。
4. **定时探针**（`schedules`，见「定时探针」）：到点在后台跑脚本，脚本自己决定推不推。
5. **入口钩子**（`on_ingress.js`，见「入口规则与钩子」）：每条外部推送先过它。

并发上限 **4**，超出的执行立即失败（`error: "busy"`，不排队）。回填与钩子的预算是 **15 秒**，exec 缺省 10 秒（钳到 100 ms…10 s）。

**引擎是进程内 QuickJS**：超时由中断打断，不起子进程，也不留僵尸线程。

### 设置面板「脚本」页

设置面板最后一页是**脚本工坊**：列出现有脚本、编辑、**运行**、保存、删除。运行是试跑——推不了通知（宿主不接），只看日志与返回值；保存走原子写。跑之前会先把编辑器里的内容存下来，所以「运行」跑的就是你看到的那份。

---

## 入口规则与钩子

通知从外面进中心之前有**两道闸**：先规则，后钩子。都作用于外部推送（HTTP / WS / `notify.push` / 深链）；通知中心自己产生的卡片（诊断卡、测试卡）不受影响。闸门跑在**投递线程**上——钩子是脚本，可能跑十几秒，不能占着主线程把界面冻住。

### 规则（`settings.json` 的 `ingress.rules`）

```json
[{
  "name": "丢掉夜间构建的噪音",
  "match": { "group": "ci", "tags": ["nightly"], "urgency": "low" },
  "action": { "action": "drop" }
}, {
  "name": "生产告警提到关键",
  "match": { "bodyContains": "生产" },
  "action": { "action": "rewrite", "urgency": "critical" }
}, {
  "name": "告警都归到 ops 组",
  "match": { "tags": ["alert"] },
  "action": { "action": "route", "group": "ops" }
}]
```

- **第一条命中的规则说了算**——像防火墙，不像管道：两条规则都改标题时，结果不该取决于谁写在前面。
- 匹配字段之间是**与**，`tags` 之内是**或**（命中一个就行）。`group` 精确匹配（trim 后比），`titleContains` / `bodyContains` 不区分大小写。
- 动作三种：`drop`（整条丢掉，**连历史都不进**）、`rewrite`（改 `title` / `body` / `urgency` / `group` / `tags`，缺席的键不动）、`route`（只改分组）。规则改过的字段照常走归一化闸。
- 被丢掉的推送：`/v1/push` 返回 `{"outcome":"dropped","id":…}`，`/v1/ask` 立刻回 `{"status":"dropped"}`。

### 钩子（`on_ingress.js`）

把 `on_ingress.js` 放进脚本目录就生效（配置里的 `ingress.hook` 是脚本名，默认 `on_ingress`；文件不在就安静跳过，不报错）。脚本拿到推送的字段 `{title, body, urgency, group?, tags?, actions?, clickUrl?, timeout?}`，返回：

- `{"drop": true}` → 丢掉这条推送；
- 带字段的对象（`title` / `body` / `urgency` / `group` / `tags` / `timeout` / `actions` / `clickUrl` / `island`）→ 改写后再入中心，缺席的键不动；
- 别的（`null`、字符串…）→ 照旧推送。

钩子写坏了**不会**让通知消失：照旧推送，错误打一行日志。钩子里 `notify.push` 不会递归再进钩子（规则照跑）。

---

## 定时探针

`settings.json` 的 `schedules` 让脚本按计划自动跑——「探针」就是定时去问一句「现在怎么样了」，脚本自己决定推不推通知：

```json
[{
  "name": "ci", "script": "ci-status", "everyMinutes": 5, "args": {"repo": "app"},
  "notifyOnFailure": true
}, {
  "name": "日报", "script": "daily-report", "at": "09:30"
}]
```

- 两种节奏：`everyMinutes`（钳到 1…1440）与 `at`（每天的 `HH:MM`）。上限 16 条；脚本名不合法或两种节奏都没写的计划不排。
- 到点在**后台线程**跑脚本（预算 15 秒），成功时安静——通知由脚本自己 `notify.push`。失败推一张诊断卡（`notifyOnFailure: false` 可以关掉），WS 同步发一帧 `{"type":"scheduleRan","name":…,"ok":…}`。
- 改配置重排计划时，同名的**沿用原来的下次触发时刻**——改设置不该让所有探针立刻重跑一遍。

---

## 升级转发与远程访问

### 升级转发（`escalation`）

critical 的通知挂了太久没人理，就转发到别处（值班、短信网关、另一台机器）：

```json
{
  "escalation": {
    "enabled": true,
    "afterSeconds": 300,
    "webhook": "https://ops.example/hook",
    "token": "secret"
  }
}
```

- 触发条件：critical 的卡在屏上超过 `afterSeconds`（缺省 300）仍**没有决策**。已经批准 / 驳回过的、非 critical 的、转发过一次的，都不再碰——转出去是提醒，不是骚扰。
- webhook 收到 `POST` JSON：`{"id","title","body","group","tags","escalatedAt"}`；配了 `token` 就带 `Authorization: Bearer <令牌>`。只认 `http`/`https` 的 webhook。转发失败只记日志，不影响通知中心自己。

### 远程访问（`httpBind` + `httpToken`）

接口默认只听 `127.0.0.1`。要让别的机器推通知进来：

```json
{ "httpBind": "0.0.0.0", "httpToken": "一长串随机字符串" }
```

- **非回环地址必须配令牌**，否则启动时直接拒绝监听——没有鉴权的远程通知接口等于把桌面内容送给整个局域网。
- 设了令牌后每个请求都要带 `Authorization: Bearer <令牌>`，不对就 `401`。远程模式下 Host / Origin 两道本机闸不再适用（远端请求的 Host 本来就不是本机名）；Unix socket 不受影响（0600 的本机文件，不走令牌）。
- 令牌可以用环境变量给（不必落盘）：`NC_HTTP_BIND=0.0.0.0 NC_HTTP_TOKEN=…`；`NC_HTTP_TOKEN=`（空）显式清除。

---

## 情景感知与日常

几样让通知中心「懂事」的东西，都能在设置面板「通用」页里改，也能写 `settings.json`：

- **定时静默**（`quietHours`）：每天的固定时间段不上屏，只进历史。跨午夜也算（`22:00`–`08:00`）。与手动静默是「或」的关系。钟点写坏了当没开——宁可出声，别把通知吞了。
- **录屏脱敏**（`privacy.redactWhenCaptured`，默认开）：屏幕正在被录制或共享时，新上屏的卡片只显示「内容已隐藏」，标题、正文、状态行都不上屏；动作按钮留着，录屏时也点得了。**历史里仍是原文**，已经在屏上的卡不追溯改写（重推会重播入场动画，录屏的人反而会看到内容闪一下）。
- **提示音**（`sound`，默认关）：打开后按紧急度放一声系统提示音（`Ping` / `Sosumi` / `Blow`…），某一组想用别的声音写进 `sound.groups`。卡片没上屏（静默拦下）时不出声。
- **开机自启**（`launchAtLogin`，默认关）：走 `SMAppService`；`cargo run` 的裸二进制没有 bundle，注册不上（静默失败）。启动时只在配置为真时注册，不去注销用户在系统设置里手动开的。
- **全局热键**（`hotkeys`，默认一个都不注册）：`{"history": "cmd+shift+n", "silence": "cmd+shift+alt+s"}`。走 Carbon 的 `RegisterEventHotKey`——**不需要辅助功能权限**，也不会吞掉别的应用的组合键（被占了就注册失败，只打一行日志）。默认不注册是因为 ⌘⇧N 在很多应用里是「新建窗口」。
- **托盘状态**：有未读时铃铛点红点，静默时画斜杠，提示里写未读数与静默；菜单里有「全部标为已读」「静音 / 解除」「最近几个分组的静音 / 解除」和「发一条测试通知」。

多屏跟随没做：横幅窗口由 gpui 建，位置只能靠重建窗口改；而 AppKit 的屏幕坐标（左下原点）与 gpui 的显示器 `bounds` 之间的换算在这个环境里没法验证，猜错只会把横幅放到屏幕外。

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
| `NC_ALLOWED_URL_SCHEMES` | 逗号分隔的 scheme | 额外放行可点开的 URL scheme（`file` / `javascript` / `data` 等永远不行） |
| `NC_HTTP_BIND` | 监听地址 | 缺省 `127.0.0.1`；改成别的地址即远程监听（必须配令牌，见「远程访问」） |
| `NC_HTTP_TOKEN` | Bearer 令牌 | 每个请求都要带对 `Authorization: Bearer <令牌>`；空串 = 显式清除 |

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
{"token":"approve-123","label":"批准","notificationID":"<uuid>","decidedAt":700000000.0,"comment":"staging 还没回归","option":{"label":"生产","value":"prod"}}
```

`comment` 和 `option` 都是挑过 / 写过才有，没挑过就没有这两个键。

两个刻意的怪癖，**不要「修」**：

- 键名是 `notificationID`（属性名原样，不是 camelCase）。
- `decidedAt` 是 **2001 参考纪元秒**（`JSONEncoder` 默认日期编码），不是 Unix 秒。WS 的 ack 帧里 `decidedAt` 才是 Unix 秒——这个不对称同样是契约。

`token` 只接受 `[A-Za-z0-9_-]{1,128}`；`comment` 上限 500 字符。

---

## 开发

```bash
cargo test                      # 275 个测试
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

CI（`.github/workflows/ci.yml`）跑的就是这三道闸；`v*` tag 上再打一个 `.app` 包发到 Release。

### 结构

```
src/
  lib.rs          库面：两个可执行文件共用同一份模块
  main.rs         通知中心入口（只调 `app::run`）
  app.rs          启动装配：主题 → actor → 三通道 API → 横幅窗口 → 托盘
  bin/mdn.rs      伴侣命令行（HTTP / Unix socket / WebSocket 客户端）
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
  ingress.rs      入口规则引擎 + on_ingress 钩子（投递线程上的两道闸）
  kv.rs           脚本键值存储（原子落盘、上限钳制）
  schedule.rs     定时探针（everyMinutes / at 两种节奏）
  workshop.rs     脚本工坊的文件操作（列 / 读 / 写 / 删 / 试跑）
  workshop_view.rs 脚本工坊界面（设置面板「脚本」页）
  platform.rs     平台出口（切到前台、放提示音、录屏探测、开机自启）
  hotkey.rs       全局热键（Carbon RegisterEventHotKey）
  url_ingress.rs  notch-notify:// 解析
  card.rs         横幅文案、正文分块（plain_text / body_blocks）、状态进度条与卡片上的按钮
  toast.rs        横幅窗口的根视图与几何
  history_view.rs 历史面板（搜索、精确筛选、展开、置顶、决策摘要）
  settings_view.rs 设置面板
  tray.rs         菜单栏托盘
  hub.rs          WS 事件扇出
  timefmt.rs      时间的人话格式
tests/cli.rs      mdn 的线路测试（真起服务、真跑二进制）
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
- **`/v1/ask` 占一条连接线程**：提问期间那条连接不干别的，同时最多 16 条（超出 `429`）。等待者由 actor 的寿命时钟叫醒，时钟步长 250ms——超时报答最多晚一步。
- **深链要 .app 包**：`cargo run` 出来的二进制收不到 `notch-notify://`。
- **入口钩子拖慢所有推送**：`on_ingress.js` 跑在投递线程上，跑多久推送就等多久（预算 15 秒）。只放轻逻辑；重的轮询请用定时探针。
- **定时探针最多 16 条**：每条到点占一个脚本并发名额（上限 4），探针太密会互相挤掉（`busy`）。
- **全局热键的 FFI 没跑过**：解析与 id→动作的映射有单测，Carbon 的注册与回调只验证到「编译 + 链接」。真机上第一次用之前，建议先用 `cmd+shift+alt+s` 这类不常用的组合试一下。
- **多屏跟随没做**：见「情景感知与日常」末尾。
- **单实例靠共享 socket**：启动前探测 `MacDesktopNotify/api.sock`，被占了（另一个实例）就退出。`NC_SOCKET=0` 时没有这道保护——两个实例会抢同一个 TCP 端口。
- **屏上卡片只排版 3 张**：更旧的卡留在历史里，不再占渲染预算。
- **横幅窗口高度是估算的**：卡片由组件库画，没有实测高度可拿，窗口按字宽估卡片多高（动作按钮按拉丁 7.5px、CJK 14px 估会折成几行）。估大了只是多占一点透明区域，估小了会裁掉卡片下沿，所以宁可估大；换了很大的主题字号时估算不会跟着放大。
