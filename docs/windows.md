# Windows 10/11 x64 桌面通知中心

将 ZIP 解压到固定的本地目录，以普通用户身份运行 `gpui-nc.exe`。同目录的 `mdn.exe` 是命令行工具。首次启动会为当前用户登记系统通知标识和 `mdn-desktop:` 协议。移动文件后请手动运行一次应用，已启用登录启动时会同步更新路径。

## 快速使用

在解压目录打开 PowerShell，保持应用运行。

```powershell
.\mdn.exe status
.\mdn.exe push --title "构建完成" --body "检查通过" --source CI
.\mdn.exe ask --title "继续部署？" --action "批准#primary" --action "取消#danger" --wait 120
```

点击系统气泡打开通知中心。在「待处理」中选择请求和操作，按需选择选项或填写批注，然后点击「执行…」确认。清除系统气泡不会标为已读，也不会答复请求。请求过期后操作会失效。

- 单击托盘图标打开历史，右键可静默、切换专注模式、设置登录启动和提示音、发送测试通知或退出。关闭窗口后应用留在托盘。启动参数 `--tray` 可直接进入托盘。
- 可筛选待处理、进行中、失败或未送达、未读和已置顶的通知，支持稍后提醒、重试、删除和撤销。运行中任务可通过 `mdn update` 更新，进度沿用 `island.progress` 字段，范围为 0 到 1。
- 系统气泡由 Windows 控制显示位置、停留时间和勿扰策略。关闭系统通知后仍可查看应用历史。系统气泡可能保留在 Windows 通知中心，分享屏幕前请手动切换到演示模式，并检查已有通知。Windows 端未接入自动录屏检测。敏感通知的气泡隐藏正文和标题，应用窗口内仍可查看原文。
- HTTP 和 WebSocket 默认使用 `127.0.0.1:4770`，可用 `NC_HTTP_PORT` 修改。Windows 不支持 `--unix` 和 `--socket`。默认本机接口无需认证，共用电脑请配置 `NC_HTTP_TOKEN`。
- 数据目录为 `%LOCALAPPDATA%\MacDesktopNotify`，包含 settings.json、history.json 和 acks。文件创建时明确授权当前用户和 SYSTEM。恢复备份前请从托盘退出应用。

## 构建与验收

在安装了 Rust 和 Visual Studio C++ 构建工具的 Windows x64 上，从仓库根目录执行 `.\build_windows.ps1`。输出为 `build\MacDesktopNotify-Windows-x64.zip`。此脚本不签名。

`cargo test --locked --all-targets` 运行核心和 CLI 测试。仅在独立测试账户中执行 `cargo test --locked --test windows -- --ignored`。它会启动窗口、注册当前用户的通知协议，用随机端口和临时历史验证任务更新、标记已读、托盘、第二实例唤醒和重启恢复。

发布前请在 Windows 10 和 11 桌面分别检查以下行为。

1. 打开和关闭 Windows 通知权限，验证关闭时应用历史仍收到消息。
2. 更新同一任务的进度，检查气泡原地变化。清除气泡后确认未读数和待审批状态保持不变。
3. 保留一条系统通知，从托盘退出应用，点击通知验证冷启动。再次点击应唤醒已有窗口。
4. 用 `Get-Acl "$env:LOCALAPPDATA\MacDesktopNotify\history.json" | Format-List` 核对访问控制，确认其他普通账户不能读取文件。

## 卸载

关闭登录启动并从托盘退出。若要清除注册信息，先确认以下当前用户注册表项仍指向本应用，再删除这两项。删除程序目录即可移除客户端，数据目录按需保留。

- `HKCU\Software\Classes\AppUserModelId\Yeheng.MacDesktopNotify`
- `HKCU\Software\Classes\mdn-desktop`
