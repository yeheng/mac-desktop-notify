# 原生客户端迁移计划

基线为 1b1d450。先交付 macOS，后续接入 Windows 10/11 和 JavaScript SDK。

## 边界

Rust 管理投递、历史、任务、审批期限、回执、脚本和配置。HTTP、WS、Unix socket、mdn 和 QuickJS 复用 Bridge。原生应用持有事件循环、窗口、菜单、布局、动画、焦点与交互草稿。Rust 通过 NativeUi::dispatch 发送展示命令，原生层把用户意图异步送回 actor。只在应用装配处选择平台。无窗口测试使用记录命令的实现。

C ABI 使用带版本的 UTF-8 JSON 消息，字节只在调用期间有效，异步接收方复制后入队。禁止跨边界抛异常和同步重入。退出先停止接收事件，再排空保存任务。通知只投影显示字段，动作凭证、回调地址与脚本留在核心。过期操作须重新验证。系统接收、用户已读、审批完成是三种独立状态。保留 v1 的 displayed、withheld、dropped 和旧设置文件格式。

## 交付顺序与验收

1. 拆出无 GUI 的通知 actor 和命令通道。测试静默、同组替换、进度更新、过期审批、重复提交、历史恢复与脚本回填。
2. macOS 用现有 Objective-C 和 AppKit 接管 NSApplication、NSStatusItem、NSPanel、通知中心、设置和脚本工作台。保留旧 backend 值的读取能力。用隔离目录启动应用，验证推送、操作、退出保存和重启。检查多屏、录屏脱敏、VoiceOver、键盘和焦点。
3. Windows 10/11 使用 C++/WinRT、Win32 和 AppNotificationManager。系统气泡替代横幅、灵动岛，Tag 和 Group 关联任务。系统清除气泡不算已读或拒绝。确认禁用通知、冷启动激活、进度更新和 ACL，再发布 Windows 客户端。
4. JavaScript 沿用 ScriptHost 和 notify.push/update/clear。后续 mdn.notifications、tasks、dialogs、windows 经权限检查、入口校验和请求 ID 关联 Promise。脚本不能直接注入 UI 事件或代用户审批。

## 回退

保留既有应用标识、配置路径、历史与回执格式。升级前备份数据，退出新进程后可切回基线构建。避免同时运行两个写入同一路径的实例。

## macOS 实现与协议 v1

构建仍保留 `gpui-nc` 可执行名和旧数据目录，以兼容脚本和升级。Cargo 的 build.rs 编译 Objective-C 客户端。Rust 入口启动独立业务线程并在主线程进入 `mdn_run(context, post)`。AppKit 主循环返回后，Rust 发送退出指令并等待保存完成。

- `mdn_dispatch(bytes, length)` 接受 `{"version":1,"command":{"type":"window","name":"history"}}` 形式的命令。原生端复制字节后投递主队列。返回只代表入队，不能据此标记已读。
- `post(context, bytes, length)` 接受 `{"type":"read","ids":["…"],"read":true}` 形式的事件。Rust 在回调内反序列化并入队。上下文仅在主循环期间有效。
- `notifications` 提供最新一条通知和在屏总数。展开列表时发送完整在屏列表。空列表表示隐藏。原生端根据 ID 决定切换或原地刷新。普通倒计时由业务时钟计算，AppKit 插值绘制。审批时限独立执行。
- `action` 携带 id、revision、index 和可选的 option 索引与 comment。Rust 重新读取原记录，核对版本、动作、选项和等待状态。revision 仅在当前进程内识别旧操作，不作为权限凭据。
- `history` 按窗口订阅。演示和录屏脱敏作用于横幅和最近通知。用户主动打开的历史窗口可见原文。录屏检测依赖系统提供的屏幕状态，分享敏感内容前建议手动进入演示模式。
- 窗口内的确认、剪贴板、展开和搜索由 AppKit 本地处理。工作台复用 QuickJS 试跑宿主和独立 KV。脚本无法调用原生回调。
- 设置搜索、输入校验和预览由 AppKit 本地处理。预览面板没有动作回调，不产生测试记录。`configure.profile` 可选，省略时保留原主题，传空对象时恢复默认主题。macOS 使用 `toast.profiles[0]`，保留原布局和其他样式。支持 `fontSize`、`radius`、`padding`、`opacity`，以及 `light` 和 `dark` 两组颜色。每组按背景、标题、正文、进度排列，颜色可用 `#RRGGBB` 或空值。

原生层支持横幅、灵动岛、菜单栏、历史与在屏筛选、设置、工作台和通知镜像。旧的自绘样式未移植。Windows 和扩展 JavaScript SDK 仍在计划中。
