# vendor/

## gpui-base

`gpui-base` 是 gpui-kit 的组件库底座（crates.io 上的 `gpui-base 0.12.0`）。
这里放的是它的一份完整副本，`Cargo.toml` 里用 `[patch.crates-io]` 指过来：

```toml
[patch.crates-io]
gpui-base = { path = "vendor/gpui-base" }
```

### 为什么 vendored

副本里只有**一个文件**被改过：`src/toast.rs`。改动是让折叠堆保持折叠——
上游的悬停会把整叠卡片摊开成���列，于是「点掉一张卡」时后面每一张都要从
队头重播一次滑入动画。改完之后，移除一张卡只影响它后面那些卡的 rank，
它们各上移一条 peek。

```diff
-        let expanded = self.state.is_expanded();
+        // Stay in the layered pile. …
+        let expanded = false;
```

要重新生成这份副本（升级 gpui-kit 时）：

```bash
# 1. 取上游的 0.12.x
cargo vendor --versioned-dirs   # 或者直接解 crates.io 上的 .crate
# 2. 把 src/toast.rs 的那一处改动打回去
# 3. 更新 Cargo.toml 里的版本号与 Cargo.lock
```

打回那处改动时，**先确认上游有没有自己修**——上游改了的话就不用再打补丁，
把副本删掉、`[patch.crates-io]` 一并去掉即可。

### 代价

这份副本让仓库大了 6 MB（240 个文件），而且上游的修复不会自动进来。值不值
取决于那个动画问题有多难受；真要去掉它，改成 fork 上游 + `[patch]` 指向
fork 更干净。

## 别的目录

没有别的 vendored 依赖。
