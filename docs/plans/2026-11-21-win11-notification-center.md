# Windows 11 通知中心复刻 · UI/UX 规格书

> 一比一复刻 Windows 11 的通知体验（toast 横幅 + Win+N 通知中心面板），作为
> mac-desktop-notify 的可切换皮肤（macOS / Windows）。
> 规格来源：微软官方文档（App notification content，learn.microsoft.com）、
> Fluent 2 设计系统、社区实测值（ramensoftware Windhawk 样式库、win11React）。
> 标注【官方】的来自微软文档；其余为社区实测近似值，验收时对照 Win11 实机校准。

## 1. 范围

复刻 Win+N 面板（通知中心 + 日历）与 toast 横幅。**不含** Quick Settings
（Win+A，独立面板，后续扩展项）、Focus Assist 全屏抑制的 Windows 专属规则
（沿用现有 dwell/quietMode 语义）。

## 2. 视觉 token

### 暗色（默认）
| token | 值 | 用途 |
|---|---|---|
| `--win-acrylic` | rgba(44,44,44,0.8) + backdrop-blur(30px) saturate(125%) | 面板/toast 底 |
| `--win-card` | #2B2B2B | 通知卡片（实色） |
| `--win-card-hover` | rgba(255,255,255,0.0605) | 行/按钮 hover |
| `--win-card-press` | rgba(255,255,255,0.0419) | 按压 |
| `--win-text` | rgba(255,255,255,0.9569) | 主文字 |
| `--win-text-2` | rgba(255,255,255,0.6047) | 次级（应用名/时间戳） |
| `--win-text-3` | rgba(255,255,255,0.3725) | 禁用 |
| `--win-divider` | rgba(255,255,255,0.0837) | 分隔线 |
| `--win-accent` | #0078D4 | 链接/清除按钮/今天圆点 |
| `--win-accent-hover` | #0086E8 | |
| `--win-radius` | 8px | 卡片与面板 |
| `--win-shadow` | 0 8px 16px rgba(0,0,0,0.14), 0 0 1px rgba(0,0,0,0.2) | 浮层 |

### 亮色
| token | 值 |
|---|---|
| `--win-acrylic` | rgba(249,249,249,0.85) + 同 blur |
| `--win-card` | #FFFFFF |
| `--win-card-hover` | rgba(0,0,0,0.037) |
| `--win-text` | rgba(0,0,0,0.896) |
| `--win-text-2` | rgba(0,0,0,0.6047) |
| `--win-divider` | rgba(0,0,0,0.0837) |

字体：`"Segoe UI Variable Text", "Segoe UI", system-ui, -apple-system, "PingFang SC", sans-serif`
（macOS 无 Segoe UI，观感近似非像素级——已知差距）。

### 关键尺寸【官方+实测】
- toast 总宽 **378px**（内容列 364px —— hero 图 364×180 官方实锤）；卡内 padding 14px
- attribution 图标 16×16；appLogo 48×48【官方】；按钮图标 16×16【官方】
- 标题 14px/600 最多 2 行；正文 14px/400 最多 4 行（截断+底部渐隐）【官方】
- 时间戳/应用名 12px
- 按钮高 32px、圆角 4px；actions 上限 5 个（常用 2 个）【官方】
- 通知中心面板宽 378px，高 ≤ 屏高 75%，右下角边距 8px
- 面板分组卡 padding 14px；展开条目图标 44px

## 3. 结构

### Toast（右下角，同显上限 3，多余折叠为 +N 计数条）
```
┌─ acrylic 378px, radius 8 ─────────────┐
│ ▣ 应用名(12px,.6)          ⋯  ✕(hover)│  ← attribution 行
│ 标题（14/600，≤2 行）                   │
│ 正文（14，≤4 行，渐隐截断）              │
│ [ghost 按钮] [ghost 按钮]              │  ← actions（可选）
└───────────────────────────────────────┘
```
- 无 dwell 进度条（Windows 语义：超时直接退役，预算沿用现有 timeout/dwellSeconds）
- ⋯ 菜单：右键/点击弹出（关闭通知 / 打开链接）；一比一从简
- 点击卡身：执行 clickUrl（无则仅标记已读）

### 通知中心面板
```
┌─ acrylic 378px, radius 8 ─────────────┐
│ 通知                        全部清除    │  ← 头部 16/600 + accent 文字钮
│ ┌─────────────────────────────────────┐
│ │ ▣ 应用名              ✕  ▾(≥2条)    │  ← 组头（折叠显最近 1 条）
│ │ 标题 14/600                  15:32  │
│ │ 正文 ≤4 行                          │
│ ├─ 展开后 ──────────────────────────  │
│ │ ◼ 44px 标题              15:32  ✕   │  ← 条目行
│ │      正文 2 行                      │
│ │ ◼ 44px 标题              15:30  ✕   │
│ └─────────────────────────────────────┘
│ ─── 日历 ───                           │
│ ‹  十一月 2026  ›                      │
│ 一 二 三 四 五 六 日                    │
│ … 16 17 (18) …                        │  ← 今天 accent 圆
└───────────────────────────────────────┘
```
- 活动 presentations 合并进列表顶部（id 去重）；未读条目左侧 3px accent 竖条
- 组 ✕ 清除该组全部；条目 ✕ 清除单条；全部清除 = clear_all + clear_history
- Esc / 点窗口外 关闭面板（outside-click 已有 Rust 事件，面板形态下前端监听 document blur 类似物：用 Tauri window blur 事件）

## 4. 动效（Fluent 标准）

| 场景 | 参数 |
|---|---|
| toast 进场 | opacity 0→1 + translateY(24px→0)，250ms cubic-bezier(0,0,0,1) |
| toast 退场 | opacity→0 + translateX(48px)（右滑），150ms cubic-bezier(0.7,0,1,0.5) |
| 面板开 | opacity 0→1 + translateY(-8px→0)，200ms 同减速曲线 |
| 面板关 | 反向 150ms |
| 分组展开 | grid-template-rows 0fr→1fr，200ms（复用现有 style.css 技巧） |
| reduceMotion | 全部退化为纯 fade（现有 reduceMotion 设置沿用） |

## 5. 数据映射（Rust 语义零改动）

| Windows 语义 | 机制 |
|---|---|
| 通知中心列表 | `get_history` ∪ presentations（id 去重，presentations 在前） |
| 未读 | `read:false` → accent 竖条；点击/展开后 `mark_history_read` 或 `tap_card` |
| 条目 ✕ | 活动卡 `close_card`；历史条 `delete_history` |
| 组 ✕ | 组内逐条 close/delete |
| 全部清除 | `clear_all` + `clear_history` |
| 点击 | clickUrl → `open_url`，否则 `tap_card` |
| 动作按钮 | `perform_action` |
| 应用名/图标 | `group` → `sources.ts` 映射（lucide 图标 + accent 色块 16px 圆角 4px），未匹配 = 铃铛 + "通知" |

## 6. 架构

- 新窗口 `wincenter`（win11.html）：transparent/decorations:false/alwaysOnTop/
  skipTaskbar/focus:false/visible:false —— 与 toast 窗同配置，**不做** NSPanel 手术
- 前端自驱几何：Tauri window API setSize/setPosition/hide（capabilities 已放行）；
  无内容即 hide，天然无点击穿透问题（窗口=内容 bounding box）
- 数据：`toast://state` 全局广播直接 listen；历史经 `get_history` 拉取 +
  `toast://history` 现有刷新机制（历史命令调用后 Rust 广播）
- 皮肤开关 `skin: macos|windows`：macOS toast 窗口仅 macos 时 show；wincenter
  窗口由托盘/设置/命令按需创建，切回 macos 时自动关闭
- 入口：托盘"Windows 通知中心"、设置页按钮、`open_wincenter` 命令（事件
  `wincenter://toggle` 驱动面板开合）

## 7. 已知差距（诚实清单）

1. 字体：macOS 无 Segoe UI Variable → system-ui/PingFang 近似
2. 窗口未做 NSPanel/浮层级手术：点击面板会激活 App；macOS 全屏 App 之上
   可能盖不住（alwaysOnTop 在全屏空间的限制）——后续可参数化 platform.rs 手术
3. acrylic 为 CSS backdrop-filter 近似（无系统合成器噪声纹理）
4. toast 同显 3 张为简化复刻（Windows 实际每屏每应用策略更复杂）
5. 日历不带农历/日程（公历月视图 + 今天高亮）

## 8. 验收清单

- [ ] toast：右下弹出、进场/退场动效、hover ✕、按钮、超时退役
- [ ] 面板：托盘/设置打开、分组折叠展开、未读标记、单条/组/全部清除、日历切月
- [ ] 皮肤切换：macos↔windows 双向，切回后现有 macOS 栈行为不变
- [ ] `cargo test` 全绿；`npm run build`（vue-tsc）全绿
- [ ] 视觉：截图对照 Win11 实机（卡片圆角/acrylic/间距/字级）
