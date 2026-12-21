# 在 Mac 上接收任务结果和审批

## 第一次使用

将 MacDesktopNotify.app 放到固定目录后打开。点菜单栏铃铛，进入「设置 → 通用」，试发普通通知和审批，再点「安装 mdn」。它在 `~/.local/bin/mdn` 建立指向应用包内命令行的链接，遇到同名文件会停止。移动应用后需要检查链接。可直接使用绝对路径或在当前终端运行以下命令。

```sh
export PATH="$HOME/.local/bin:$PATH"
mdn status
mdn wrap --track -- sleep 3
mdn wrap --only-fail -- sh -c 'exit 7'
```

最后一条故意失败，命令退出码为 7。菜单栏有「待处理」「进行中」「任务异常」「未送达」时会显示对应入口和数量。任务失败与审批回执未送达可以分开查。

## 终端与自动化

以下示例在运行通知中心的 Mac 上执行。每次 wrap 有独立 ID，默认只发结果，`--track` 同时显示执行中。两者都省略命令参数和输出，可用 `--title` 指定不含路径的标题。与 `--only-fail` 同时使用时只报告失败。

```sh
mdn wrap --track --source Terminal --title 本地构建 -- cargo build
mdn wrap --only-fail --source CI --group app-tests -- cargo test
mdn ask --title '继续部署？' --action '批准#primary' --action '拒绝#danger' --wait 60
```

审批需同时检查标准输出 JSON 的 `status == "decided"` 和选中的 `label` 或 `action`。拒绝也是有效答复，单看退出码 0 会误放行。关闭、超时和静默均不能当成批准。

如果工具提供完成事件的命令回调，可将下列命令分别放入对应的成功回调。失败时用第三条的写法。命令不读取提示词、对话或工具日志，也不会自动修改其他应用的配置。

```sh
~/.local/bin/mdn push --source Codex --title '代码任务完成' --task-state succeeded
~/.local/bin/mdn push --source 'Claude Code' --title '代码任务完成' --task-state succeeded
~/.local/bin/mdn push --source CI --title '构建失败' --task-state failed --urgency critical
```

「设置 → 自动化 → 新建 → 测试摘要模板」会填入示例代码和 JSON。点「运行」先保存再试跑，改动 failed 可对比返回的标题和紧急度。最近五次摘要仅在当前工坊会话可见。脚本可访问网络，请只运行可信代码。「自动化」页可关闭接口脚本调用，已配置的入口钩子和定时探针仍然有效。

## 按 ID 更新任务

```sh
job=$(mdn push --title '构建中' --source CI --group build --task-state running |
      python3 -c 'import json,sys; print(json.load(sys.stdin)["taskId"])') &&
mdn update "$job" --json '{"island":{"text":"60%","progress":0.6}}' &&
mdn update "$job" --json '{"title":"构建通过","taskState":"succeeded"}'
```

- HTTP 使用 `POST /v1/push` 与 `PATCH /v1/tasks/{id}`。WebSocket 使用 `op: "push"` 和带 `taskId` 的 `op: "update"`。成功接收任务后 `taskId` 与历史记录的 `id` 相同。入口丢弃的推送没有 taskId。
- 任务从 `running` 到 `succeeded`、`failed` 或 `cancelled`。也可以只发送一次最终结果。卡片离屏后仍可更新保留的任务，结束时按当前通知规则决定是否上屏。重启时原运行中记录标为 `interrupted`，等待调用方按 ID 确认，应用不会重新执行命令。
- 检查响应中的 `updated`。任务已结束、已删除、被容量限制淘汰或不是任务时可能返回 HTTP 200 和 `updated:false`。普通卡继续使用 `PATCH /v1/live/{group}`，只更新在屏普通卡。分组名可用于批量清除或静音。
- v1 接口扩展采用新增可选字段，旧数据缺少任务字段时按普通通知处理。调用方应忽略未知响应字段。若将来改变必填字段或既有语义，应另设主版本路径。

## 提醒和隐私

横幅菜单支持 5 分钟、15 分钟、1 小时后再提醒，可在通知中心取消。等待答复、纯回答动作和已有决策的通知不能延后。到期重新应用静默和来源规则。保留天数为 0 时不按时间清理。置顶、活动任务、已排期提醒免于按天清理，仍受保留条数限制。

「设置 → 通知」中可按已出现的来源选择跟随模式、仅失败或仅历史。来源名由调用方填写，不能证明身份。全局和分组静默优先，随后应用来源规则和模式。仅失败规则也可能挡住审批。

| 模式 | 提醒范围 |
| --- | --- |
| 日常 | 通过规则的通知 |
| 编程 | 任务结果、关键通知、失败和审批 |
| 专注 | 关键通知、失败和审批 |
| 演示 | 采用专注范围，横幅隐藏内容 |
| 勿扰 | 只记历史，退出全局静默时汇总本次会话的计数 |

`mdn push --sensitive` 或 JSON 的 `sensitive:true` 让内容留在本机会话，不写历史文件，不出现在历史 API，也不镜像或升级转发。横幅与通知中心仍可显示原文。显式配置的脚本、回执、回调和决策事件仍可能处理内容。敏感提醒和任务无法跨重启恢复。

本机 HTTP 默认不要求令牌。设置 `NC_HTTP_TOKEN` 后，HTTP 和 WebSocket 客户端需带相同令牌。环境变量提供的监听地址和临时令牌不会随设置保存。远程监听需要非空令牌，HTTP 本身不提供传输加密。Unix socket 依赖本机文件权限。

## 备份与恢复

```sh
mdn backup "$HOME/mdn-backup-01"
# 退出通知中心后，从可信目录恢复
mdn restore "$HOME/mdn-backup-01"
```

导出读取磁盘上已有的 settings.json 和 history.json。为包含最新记录，建议先正常退出应用。目标需为新目录，父目录需存在。目录权限 0700，文件权限 0600。**备份可能含令牌和历史原文，请勿公开。** 脚本、KV、回执和临时会话需另行处理。

恢复先校验版本和内容，再在备份旁创建 mdn-before-UUID 保存原文件。仅替换备份中存在的文件。每个文件原子写入，两个文件之间没有事务保证。若中途失败，可从自动保存的目录恢复。旧设置没有横幅样式时沿用原主题。

## 发布与验证

```sh
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
./build_app.sh
codesign --verify --deep --strict build/MacDesktopNotify.app
MDN_REPLAY=1 python3 tools/smoke-bundle.py
```

本机包默认用 ad-hoc 签名。正式打包可向 build_app.sh 提供已配置的 `MDN_SIGN_IDENTITY` 和钥匙串公证配置名 `MDN_NOTARY_PROFILE`。启用「启动时检查更新」后会查询 GitHub 最新发布版本并提示手动下载，默认关闭。

冒烟测试需 Mac 桌面，使用临时目录、独立端口和打包后的 mdn。覆盖重启恢复、同组任务、终态保护、离屏更新、敏感通知、来源、审批超时和七组横幅重放。渲染事件计数不代表屏幕帧率。

发版前还需验证正式签名公证、不同缩放多屏、VoiceOver、实际屏幕共享脱敏、连续运行和系统呈现帧时间。性能对照方法见[实机记录](native-repair-report.md)。跨设备审批、自动替换应用和多 Mac 同步未包含在本机包内。
