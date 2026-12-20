#!/bin/bash
# 横幅场景重放脚本：通过现有本地 HTTP 接口按固定脚本触发通知。
# 用法：
#   tools/replay-toast.sh [all|short|long|approval|burst|live-update|close-during-enter|consecutive-close]
# 环境变量：
#   NC_URL=http://127.0.0.1:4770  REPLAY_ROUNDS=1  REPLAY_WARMUP=0
# 所有卡片都带 replay- 前缀的分组，结束时只清这些分组，不清用户的其他通知。
# 每个场景默认跑 1 轮做视觉对照；做性能统计时设 REPLAY_WARMUP=1 REPLAY_ROUNDS=30，
# 并在关闭录屏的情况下用 Instruments 采集。

set -eu

BASE="${NC_URL:-http://127.0.0.1:4770}"
ROUNDS="${REPLAY_ROUNDS:-1}"
WARMUP="${REPLAY_WARMUP:-0}"

post() {
    curl -fsS --max-time 5 -X POST -H 'Content-Type: application/json' -d "$2" "$BASE$1"
    printf '\n'
}

patch_live() {
    curl -fsS --max-time 5 -X PATCH -H 'Content-Type: application/json' -d "$2" "$BASE$1"
    printf '\n'
}

clear_group() {
    post /v1/clear "{\"group\":\"$1\"}" >/dev/null
}

scenario_short() {
    post /v1/push '{"title":"短通知","body":"一行正文，正常停留后离场","group":"replay-short","timeout":5}' >/dev/null
    sleep 2.5
    clear_group replay-short
    sleep 0.4
}

scenario_long() {
    post /v1/push '{"title":"长文通知","body":"集成测试在连接数据库时超时，已重试三次。请检查测试环境的连接配置和服务日志，修复后重新运行构建。\n\n第二次失败发生在迁移步骤：echo_worker 等待上游回执超过 30 秒。\n\n第三次重试前请先确认只读副本已经同步完成，并记录当前迁移版本。","group":"replay-long","timeout":6}' >/dev/null
    sleep 2.5
    clear_group replay-long
    sleep 0.4
}

scenario_approval() {
    post /v1/push '{"title":"发布审批","body":"允许把构建部署到生产吗？","urgency":"critical","group":"replay-approval","actions":[{"label":"允许","style":"primary","reply":true},{"label":"驳回","style":"danger","reply":true}]}' >/dev/null
    sleep 3
    clear_group replay-approval
    sleep 0.4
}

# 每 100ms 一条连发 10 条，堆叠到三层以上，再逐组关闭观察补位。
scenario_burst() {
    local i group
    for i in $(seq 1 10); do
        group="replay-burst-$i"
        post /v1/push "{\"title\":\"连发 $i\",\"body\":\"第 $i 条，每 100ms 一条\",\"group\":\"$group\",\"timeout\":8}" >/dev/null
        sleep 0.1
    done
    sleep 1.2
    for i in $(seq 1 10); do
        clear_group "replay-burst-$i"
        sleep 0.08
    done
    sleep 0.5
}

# 同 ID 原地更新：每秒 10 次、持续 5 秒，长短文交替，不重播入场。
scenario_live_update() {
    post /v1/push '{"title":"构建进度","body":"准备依赖","group":"replay-live","timeout":20,"island":{"text":"0%","progress":0}}' >/dev/null
    sleep 0.3
    local i pct body
    for i in $(seq 1 50); do
        pct=$((i * 2))
        if [ $((i % 5)) -eq 0 ]; then
            body="短更新 $i"
        else
            body="长更新 ${i}：正在处理任务并同步中间状态，这一段文字用于触发横幅高度与宽度的重新排版，确认原地更新不会重播入场。"
        fi
        patch_live /v1/live/replay-live "{\"title\":\"构建进度 $i\",\"body\":\"$body\",\"island\":{\"text\":\"$pct%\",\"progress\":$i}}" >/dev/null
        sleep 0.1
    done
    sleep 0.5
    clear_group replay-live
    sleep 0.4
}

# 入场中途关闭：先推一张，约 60ms 后清掉分组，观察退场是否从当前帧接续。
scenario_close_during_enter() {
    post /v1/push '{"title":"入场中关闭","body":"这条在入场动画中途被收掉","group":"replay-close-entry","timeout":8}' >/dev/null
    sleep 0.06
    clear_group replay-close-entry
    sleep 0.6
}

# 连续关闭：三张叠在一起，逐组清掉，观察下层补位与窗口收缩。
scenario_consecutive_close() {
    local i group
    for i in $(seq 1 3); do
        group="replay-consecutive-$i"
        post /v1/push "{\"title\":\"连续关闭 $i\",\"body\":\"叠层里的第 $i 张\",\"group\":\"$group\",\"timeout\":10}" >/dev/null
        sleep 0.05
    done
    sleep 0.8
    for i in $(seq 1 3); do
        clear_group "replay-consecutive-$i"
        sleep 0.25
    done
    sleep 0.5
}

run_one() {
    local name="$1"
    if [ "$WARMUP" -gt 0 ]; then
        echo "== $name 预热" >&2
        "scenario_$name"
    fi
    local round=1
    while [ "$round" -le "$ROUNDS" ]; do
        echo "== $name 第 $round/$ROUNDS 轮" >&2
        "scenario_$name"
        round=$((round + 1))
    done
}

ALL="short long approval burst live-update close-during-enter consecutive-close"
TARGET="${1:-all}"

case "$TARGET" in
    all)
        for name in $ALL; do run_one "${name//-/_}"; done
        ;;
    short|long|approval|burst|live-update|close-during-enter|consecutive-close)
        run_one "${TARGET//-/_}"
        ;;
    *)
        echo "未知场景：$TARGET" >&2
        echo "可用：all $ALL" >&2
        exit 2
        ;;
esac

echo "完成。展开列表、菜单、录屏脱敏、深浅色和多屏缩放需要手动操作，见 docs/native-repair-report.md。" >&2
