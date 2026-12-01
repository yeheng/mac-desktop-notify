# 插件运行时重设计：Rust 宿主 + Bun 插件进程

日期：2026-10-16 · 状态：提案（未拍板） · 评审对象：`src-tauri/src/script_host.rs` 及其继任者

---

## 0. 实测事实（设计地基，全部在本机验证）

| # | 事实 | 证据 | 对设计的含义 |
|---|------|------|--------------|
| F1 | `bun --permission` 在 bun 1.3.14 / macOS 27 上**完全不生效**，且 bun 静默忽略未知 flag | `bun --permission nettest.js` → `net: 200`；`bun --definitely-not-a-flag x.js` 正常运行 | Bun 自带权限系统**不能当安全边界**，连报错都不会有 |
| F2 | `sandbox-exec`（Seatbelt）在 macOS 27 仍可用 | `deny network-outbound` + `deny file-write*` profile：网络被断、写入被拒（连 /dev/null 都拒） | 内核级隔离仍是我们手里唯一真墙 |
| F3 | 现有 `new Function("console","notify","fetch",…)` "沙箱"只是**参数遮蔽**：`globalThis.fetch` 未被遮蔽，且 bun 的 fetch 支持 `file://` | `new Function("fetch","return globalThis.fetch")()( "file:///etc/hosts")` 可读任意文件；`Bun.spawn`、动态 `import()` 全部可用 | 现有脚本引擎的隔离是**安全剧场**：脚本可读 `~/.ssh`、起进程、绕过 worker 桥直连网络 |

结论：安全不能靠 JS 层遮蔽，也不能靠 bun 的 flag；**只能靠进程隔离 + 内核沙箱**。

---

## 1. 目标与非目标

**目标**
1. 插件能 `import` npm 生态（`octokit`、`playwright-core`、`yaml`……）——bun 作为入口运行真实 ESM 包。
2. 插件进程出事（崩溃、挂死、吃内存、作恶）不影响宿主与其余插件。
3. 宿主对多个子进程有统一的生命周期管理：启动、握手、监控、重启、回收、团灭。
4. 现有 `scripts/` 目录与其同步桥契约**零改写**（向后兼容是神圣的）。

**非目标（YAGNI）**
- 中心化插件市场/registry（先支持本地目录与 git URL）。
- 跨平台沙箱（Linux 要 bubblewrap——这是 mac-desktop-notify，等有 Linux 用户再说）。
- 插件 GUI/配置界面（先 manifest + settings 里一张表）。
- 热重载（SIGTERM 后重启就是冷重载，够用）。

---

## 2. 总体架构：一个运行时，两种生命周期

不造两套引擎。**一个 bun 子进程运行时，一个行 JSON 协议，两种生命周期**：

```
┌─────────────── Rust 宿主（Tauri）───────────────┐
│  validator ─ stack(actor) ─ supervisor(actor)   │
│      ▲              ▲              │ mpsc Cmd   │
│      │ StackEvent   │              ▼            │
│  HTTP/WS API    UI webview   HashMap<Id,Slot>   │
└───────────────────────┬─────────────────────────┘
                        │ stdin/stdout 行 JSON
              ┌─────────▼──────────┐
              │ bun 插件进程 ×N    │ ← sandbox-exec 包裹
              │ host.js v2 + 插件  │    （deny default + 窄豁免）
              │ ESM entry + npm   │
              └────────────────────┘
```

- **one-shot（脚本）**：现状保留——推送回填、按钮钩子、`/v1/exec`。进程跑完即杀。
- **resident（插件）**：新增——常驻进程，订阅事件、定时触发、跨调用保持状态（登录 token、内存缓存）。

判断依据：bun 空进程启动 ~30-80ms、RSS ~40-60MB。回填/钩子这种"一次一事"用 one-shot 进程最省心（内存归零、故障域即进程）；而"GitHub PR 每 5 分钟轮询"或"维护一个 WebSocket"用 one-shot 就是每次冷启动 + 重新认证——必须常驻。

**现有 `scripts/` 是没有 package.json 的退化插件**：走 `new Function` 老路径（同步桥语义不变），不带 npm。检测规则只有一条：目录里有 `package.json` → 新世界；没有 → 老路径。

---

## 3. 安全模型：一道真墙 + 能力缺席

四层，但**只有一处执法点**（内核），其余是体验与治理：

### 3.1 内核墙（Seatbelt）——唯一执法点

每个插件子进程由 Rust 用 `sandbox-exec -p` 包裹（profile 字符串内联，不落盘），deny default + 窄豁免：

```scheme
(version 1)
(deny default)
(import "system.sb")                          ;; bun 起得来所需的 mach/JIT 基础豁免
(allow file-read* (subpath "<plugins_root>")) ;; 代码与 node_modules 只读
(allow file-read* (subpath "/usr/local/etc")) ;; 证书链等极少数系统读
(allow file-write* (subpath "<plugin_data>")) ;; 唯一可写区：插件自己的 data/
;; 没有 network 豁免。没有 process-exec 豁免。
```

- **网络零豁免**：插件不能自己联网。所有 HTTP 走宿主 RPC 代理（见 3.3）。DNS 也不需要。
- **进程零豁免**：插件起不了子进程（fork bomb、`Bun.spawn("sh")` 直接被内核拒）。
- 为什么不用独立用户/容器：桌面通知 app 拖一个 launchd 服务帐号，复杂度配不上威胁模型。Seatbelt 拦的是"插件失控/作恶"，不是"用户自己 root 中招后防 APT"。

### 3.2 能力缺席——manifest 声明，用户批准，宿主注入

`nc.json`（或 package.json 的 `"nc"` 字段）：

```json
{
  "id": "github-prs",
  "version": "1.2.0",
  "entry": "dist/index.js",
  "lifecycle": "resident",
  "permissions": {
    "net": ["api.github.com", "uploads.github.com"],
    "kv": true,
    "notify": true,
    "subscribe": ["notification.displayed"],
    "schedule": "*/5 * * * *"
  },
  "budget": { "rss_mb": 256, "handshake_ms": 5000, "idle_recycle_min": 10 }
}
```

安装/升级时弹权限确认（升级时展示 **diff**）。执行期：未授权的能力**在 ctx 上根本不存在**——不是运行时报权限错误，是函数缺席。`net` 白名单在宿主代理侧逐请求执法（见 3.3），插件侧同时把 `globalThis.fetch` 替换为代理版（对 npm 包透明——它们以为自己在用标准 fetch），内核墙兜底：即便替换被绕过，子进程也没有 socket。

### 3.3 网络即服务（复用现有桥模式）

现有 `bridge_worker.js` 已证明：fetch 走宿主桥、限 http/https、10s 超时。插件版升级为：

- 宿主侧按 manifest `net` 白名单做逐请求 ACL（域名匹配在宿主做，SNI/Host 级，比 Seatbelt 的 DNS 预解析过滤可靠）；
- 请求/响应记账（插件审计页可见"谁在打谁"）；
- 超时、并发、体积上限（复用现有 `RESP_CAPACITY` 思路）。

### 3.4 治理：递归、速率、预算

- **递归**：事件帧携带 `depth`。`notification.displayed → 插件A → notify.push → 插件A` 允许（深度1）；再触发即拒（上限 2）。现有 `notify.push 拒绝 script 字段` 的规则平移为通用深度闸。
- **速率**：每插件令牌桶（推送 20 次/分钟，突发 10）；超限应答 `rejected: rate`。
- **回填归一化**：插件改写消息继续走 validator **同一道闸**（`script.rs` 头注释里 Swift 的教训——回填自搞一套字段规则曾把 `{timeout: NaN}` 送进落盘。此门已修，不得重开）。

---

## 4. 进程管理：单所有者 Supervisor

**数据结构先行**：所有子进程的所有权归**一个** tokio actor task（与现有 `stack.rs` 同构——项目里已验证过的模式），`mpsc<Cmd>` 进、事件出。不搞 `Arc<Mutex<HashMap<Id, Child>>>` 锁汤。

```rust
enum Cmd {
    Boot,                                  // 启动 autostart 插件（错峰 200ms）
    Start(PluginId), Stop(PluginId),
    Event { id: PluginId, depth: u8, payload: Value },
    Exec { script: String, input: Value, budget: Duration, reply: oneshot },
    Tick,                                  // 每 5s：RSS 轮询 + ping 对账
    Reap(Pid),                             // wait 收尸
}

struct Slot {
    child: Child,
    pgid: i32,                             // posix_spawn SETPGROUP
    state: State,                          // Starting/Ready/Backoff(剩余)/Failed
    backoff: Duration, crash_window: Vec<Instant>,
    last_pong: Instant, rss_kb: u64,
}
```

**生命周期规则（全部是笨而清晰的规则，没有聪明代码）**
- **启动**：spawn（自己进程组 + `NC_SESSION=<uuid>` 环境标记）→ Seatbelt 包裹 → 5s 握手 deadline → `ready` 帧即 Ready。
- **健康**：每 15s ping；2 次失联 = 挂死 → 杀。RSS 每 5s `ps` 轮询，超 `budget.rss_mb` → 杀（macOS 无 cgroup，`RLIMIT_AS` 会弄坏 bun 的 JIT 预留，不能用——轮询+杀是最诚实的办法）。`RLIMIT_NOFILE=256`、`RLIMIT_NPROC=64` 在 spawn 时设。
- **重启**：指数退避 1s→2s→…→60s 封顶；健康 10 分钟后清零。60s 内 3 次崩溃 → **Failed**，用自家通知推一条诊断卡（吃自己的狗粮）。
- **杀**：`kill(-pgid, SIGTERM)` → 2s 宽限 → `kill(-pgid, SIGKILL)` → wait 收尸。进程组保证 bun 再 fork 的 worker 一起死。
- **孤儿**：宿主重启时 `pgrep -f NC_SESSION=<旧uuid>` 扫描团灭上一代残兵。
- **空闲回收**：resident 空闲（无订阅触发）超 `idle_recycle_min` → SIGTERM，事件到达再拉起（懒启动同一机制）。**这解决 8 个常驻 bun = 300-500MB 的真实内存问题**——大多数插件一天被触发不了几次。
- **全局闸拆分**：`MAX_RESIDENT=8`（同时存活）与 `MAX_ONESHOT=16`（并发执行）分开记账。现有单一 `MAX_CONCURRENT=4` 把回填和 exec 混在一个闸里——一波回填洪峰能把手动 exec 全部挤成 busy。

---

## 5. 插件形态：真 ESM 包，npm 直进

```
plugins/github-prs/
├── package.json          # 普通 npm 包声明，"nc" 字段内嵌 manifest
├── bun.lock              # 冻结依赖
├── dist/index.js         # entry
├── node_modules/         # 安装期由宿主执行 bun install 生成
└── data/                 # Seatbelt 唯一可写区；宿主 kv 的默认落盘位
```

```ts
// dist/index.ts —— 插件作者看到的世界
import { Octokit } from "octokit";

export default {
  async start(ctx) {                       // resident 启动：建资源
    this.gh = new Octokit({ auth: ctx.kv.get("token") });
  },
  async onSchedule(ctx) {                  // manifest schedule 触发
    const prs = await this.gh.rest.pulls.list({ state: "open" });
    if (prs.data.length) ctx.notify.push({ title: `${prs.data.length} open PRs`, group: "gh" });
  },
  async onEvent(evt, ctx) {},              // manifest subscribe 触发
  async onAction(input, ctx) {},           // 按钮/命令（现有 script 按钮的超集）
  async stop() {},                         // SIGTERM 后 2s 内收尾
};
```

- `ctx = { notify, fetch(代理版), kv, log }`——**与现有脚本的 `notify/fetch/console` 同形**，只是异步。老脚本是退化情形，学习成本为零。
- npm 兼容的关键：**这是真的 bun 模块执行**（`import` 原生解析 node_modules），不是 `new Function` 字符串拼接。octokit、zod、ws 直接跑。
- 安装期/运行期分离：`bun install --frozen-lockfile` 是**安装动作**，在 Seatbelt **外**执行（装依赖本来就要网络）——信任边界划在"用户显式安装"这个动作上；运行期沙箱内零网络零安装。
- 安装源 v1：本地目录 `nc plugin add ./my-plugin` 与 git URL；完整性：git commit 锁定 + manifest 哈希清单（签名体系等有第二个插件作者再上，ed25519 已预留）。

## 6. IPC 协议：保留行 JSON，加握手与事件

现有协议（行分隔 JSON、`{type: log|notify|result}`）保留，新增帧：

```
Rust→子:  {"type":"init","proto":2,"manifest":{…},"granted":{…}}   握手
子→Rust:  {"type":"ready"}                                          启动完成
双向:     {"type":"rpc","id","method":"fetch|kv.get|kv.put|notify.push","params":…}
          {"type":"rpc-result","id","ok":bool,"value":…}
Rust→子:  {"type":"event","kind":"schedule|notify.displayed|action","depth":u8,"payload":…}
          {"type":"ping"} / {"type":"pong"}
```

一次性脚本沿用老协议（proto:1）不动。行 JSON 的可调试性（`| tee` 抓包直接人读）比 msgpack 的 30% 帧开销值钱；通知载荷 ≤64KB，无大帧需求。

## 7. 迁移顺序（每步零破坏）

1. **Supervisor 重构**：现有 thread-per-exec 收编进 actor，协议不变，全测试绿。
2. **Seatbelt 上线**：先 `NC_SB=1` 环境开关 + 逃逸冒烟测试集（写外部/直连网/起进程/读 ~/.ssh 必须全被拒），默认开。
3. **host.js v2**：ESM entry + ctx 注入 + 事件循环；`new Function` 老路径共存。
4. **安装器**：本地目录 → git URL。
5. **settings 权限页**。

## 8. 测试策略

- 协议黄金帧测试（init/ready/rpc/event/ping 全序列）。
- Supervisor 混沌测试：kill -9、挂死（ping 失联）、RSS 灌水（`Buffer.alloc`）、fork bomb、stdout 洪泛（防 LogRing 无界）、崩溃循环退避与 Failed 判定。
- Seatbelt 逃逸冒烟集（见 7.2，默认 CI 里必跑）。
- 治理测试：递归深度、令牌桶、回填过 validator。
