## 升级前

本版移除了内置脚本执行、入口钩子和定时探针。若原先依靠脚本过滤或脱敏，升级前请把规则迁到发送端或 `ingress.rules`，避免敏感内容直接显示或写入历史。原脚本和 KV 文件保留在本机。

## 安装

1. 下载并解压 `MacDesktopNotify-*.zip`
2. 将 `MacDesktopNotify.app` 拖入 `/Applications`
3. 打开应用，在「设置 → 通用」试发通知，也可以安装随包提供的 mdn 命令。

如果系统无法验证下载包，请先核对来源和签名。默认 CI 使用 ad-hoc 签名，可在本机从源码构建。

> **系统要求**：macOS 14+（Apple Silicon）。Intel Mac 请参照 [README](https://github.com/yeheng/mac-desktop-notify#快速开始) 从源码构建。
>
> 详见 [README 中的升级说明、URL Scheme 和本地 API](https://github.com/yeheng/mac-desktop-notify)。
