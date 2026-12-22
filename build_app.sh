#!/bin/bash
# 打一个可分发的 .app 包。
#
#   ./build_app.sh                 # 用 Cargo.toml 里的版本
#   VERSION=1.2.3 ./build_app.sh   # 指定版本（CI 从 tag 传进来）
#
# 产物：build/MacDesktopNotify.app
#
# 为什么必须有这个脚本：notch-notify:// 深链靠 Info.plist 里的
# CFBundleURLTypes 才会被 Launch Services 派发。裸 `cargo run` 的二进制
# 没有 bundle，深链那条路根本不存在；托盘图标与「菜单栏 Accessory」
# 也一样只有 bundle 里才成立。
#
# 两个环境变量是给本地调试留的出口：
#   NC_SKIP_BUILD=1  只做打包（改了 Info.plist 不必重编译）
#   BIN=<path>       指定要打进包的二进制（默认 target/release/gpui-nc）

set -euo pipefail

cd "$(dirname "$0")"

APP_NAME="MacDesktopNotify"
BUNDLE_ID="com.yeheng.macdesktopnotify"
BUILD_DIR="build"
APP_DIR="$BUILD_DIR/$APP_NAME.app"
CONTENTS="$APP_DIR/Contents"

VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)}"
if [ -z "$VERSION" ]; then
  echo "读不出版本号：Cargo.toml 里没有 version 字段" >&2
  exit 1
fi

if [ "${NC_SKIP_BUILD:-0}" != "1" ]; then
  VERSION="$VERSION" cargo build --release
fi

BIN="${BIN:-target/release/gpui-nc}"
if [ ! -x "$BIN" ]; then
  echo "找不到可执行文件：${BIN}" >&2
  exit 1
fi

CLI_BIN="${CLI_BIN:-target/release/mdn}"
if [ ! -x "$CLI_BIN" ]; then
  echo "找不到命令行工具：$CLI_BIN" >&2
  exit 1
fi

rm -rf "$APP_DIR"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"

cp "$BIN" "$CONTENTS/MacOS/$APP_NAME"
cp "$CLI_BIN" "$CONTENTS/MacOS/mdn"
chmod +x "$CONTENTS/MacOS/$APP_NAME"

sed -e "s/__VERSION__/$VERSION/g" \
  -e "s/__BUNDLE_ID__/$BUNDLE_ID/g" \
  -e "s/__APP_NAME__/$APP_NAME/g" \
  packaging/Info.plist > "$CONTENTS/Info.plist"

# 未配置 Developer ID 时仅生成本机测试包。
if [ -n "${MDN_SIGN_IDENTITY:-}" ]; then
  for file in "$CONTENTS/MacOS/mdn" "$APP_DIR"; do
    codesign --force --options runtime --timestamp --sign "$MDN_SIGN_IDENTITY" "$file"
  done
  codesign --verify --deep --strict "$APP_DIR"
  if [ -n "${MDN_NOTARY_PROFILE:-}" ]; then
    ditto -c -k --keepParent "$APP_DIR" "$BUILD_DIR/notarize.zip"
    xcrun notarytool submit "$BUILD_DIR/notarize.zip" --keychain-profile "$MDN_NOTARY_PROFILE" --wait
    xcrun stapler staple "$APP_DIR"
    xcrun stapler validate "$APP_DIR"
  fi
elif [ -n "${MDN_NOTARY_PROFILE:-}" ]; then
  echo "公证需要 MDN_SIGN_IDENTITY" >&2
  exit 1
elif command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$CONTENTS/MacOS/mdn"
  codesign --force --sign - "$APP_DIR"
  codesign --verify --deep --strict "$APP_DIR"
fi

echo "打好了：${APP_DIR}（版本 ${VERSION}）"
