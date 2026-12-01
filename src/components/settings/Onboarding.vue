<script setup lang="ts">
/**
 * 首次运行引导（Swift OnboardingView 三步）：① 发一条测试通知 ② 复制接入
 * 片段 ③ 选提醒档位。可跳过（稍后设置）；完成后写 localStorage，「设置 →
 * 关于」可重跑。
 *
 * 档位是**单选 + 「开始使用」确认**，不是点选即生效——点一下就关窗的
 * 交互会让用户不确定自己选没选上（Swift presetStep 同款）。
 */
import { computed, ref } from "vue";
import { invokeSafe } from "@/lib/invoke";
import { settingsStore } from "@/stores/settings";
import { Check, Copy, Send, CircleCheck, Circle } from "lucide-vue-next";

const emit = defineEmits<{ (e: "done"): void }>();
const step = ref(0);
const copied = ref(false);
const testFeedback = ref<"displayed" | "withheld" | null>(null);
const selectedPreset = ref<"quiet" | "balanced" | "instant">("balanced");

const snippet = "open 'notch-notify://push?title=构建完成&body=全部通过'";

const presets = [
  { id: "quiet", title: "安静", detail: "卡片停留 3 秒；适合高频脚本。critical 5 分钟无人理会自动降级。" },
  { id: "balanced", title: "平衡", detail: "卡片停留 5 秒（默认）。critical 5 分钟无人理会自动降级。" },
  { id: "instant", title: "即时", detail: "卡片停留 10 秒，critical 常驻直到手动处理。" },
] as const;

const isLast = computed(() => step.value === 2);

async function sendTest() {
  const res = await invokeSafe("push_demo", undefined, "发送测试通知失败");
  // 在屏 → displayed 文案；被静默/离开拦下只进了历史 → withheld 文案
  // （Swift 按 PushOutcome 分支，这里按屏上是否有卡判断）。
  window.setTimeout(() => {
    testFeedback.value = res.ok && settingsStore.state.liveIds.length > 0 ? "displayed" : "withheld";
  }, 300);
}

async function copySnippet() {
  try {
    await navigator.clipboard.writeText(snippet);
    copied.value = true;
    window.setTimeout(() => (copied.value = false), 1200);
  } catch {
    copied.value = false;
  }
}

function openHistory() {
  void invokeSafe("open_settings", { tab: "history" }, "打开历史信息失败");
}

function advance() {
  if (isLast.value) {
    applyPreset(selectedPreset.value);
  } else {
    step.value += 1;
  }
}

async function applyPreset(p: "quiet" | "balanced" | "instant") {
  const s = settingsStore.state.settings;
  if (p === "quiet") { s.dwellSeconds = 3; s.ageOutCriticals = true; }
  if (p === "balanced") { s.dwellSeconds = 5; s.ageOutCriticals = true; }
  if (p === "instant") { s.dwellSeconds = 10; s.ageOutCriticals = false; }
  await settingsStore.saveSettings();
  emit("done");
}
</script>

<template>
  <div class="onboard">
    <div class="card" role="group" aria-label="首次运行引导">
      <header>
        <h1>欢迎使用 NotchNotify</h1>
        <p class="subtitle">把脚本、CI 和 Agent 的消息推进刘海。三步即可用起来。</p>
      </header>

      <div v-if="step === 0" class="body">
        <div class="step-head">
          <h2>第 1 步 · 看一眼效果</h2>
          <p>发一条真实的通知，亲眼看看它长什么样。</p>
        </div>
        <button class="primary wide" @click="sendTest">
          <Send :size="14" :stroke-width="2" />
          发送一条测试通知
        </button>
        <template v-if="testFeedback">
          <p class="caption">
            {{
              testFeedback === "displayed"
                ? "测试通知已发送，请查看屏幕上的通知卡片；全屏时请先退出全屏。"
                : "测试通知已保存；静默或离开状态下不会弹出，可在历史信息中查看。"
            }}
          </p>
          <button class="link" @click="openHistory">查看历史信息</button>
        </template>
        <p class="caption">
          通知卡片出现在屏幕角落，与系统横幅一致的层叠样式。正文直接展开显示；点击卡片标记已读；点左上角 ×（悬停出现）或向屏幕边缘滑走才关闭。消息都会保留在历史中（⌃⌥N 打开）。
        </p>
      </div>

      <div v-else-if="step === 1" class="body">
        <div class="step-head">
          <h2>第 2 步 · 接入你的脚本</h2>
          <p>复制到终端试试，或粘进任何语言的项目。</p>
        </div>
        <div class="snippet">
          <code>{{ snippet }}</code>
          <button :title="copied ? '已复制' : '复制'" @click="copySnippet">
            <Check v-if="copied" :size="13" :stroke-width="2" />
            <Copy v-else :size="13" :stroke-width="1.8" />
          </button>
        </div>
        <p class="caption">完整协议（紧急度、分组、动作按钮、回执）见 README。</p>
      </div>

      <div v-else class="body">
        <div class="step-head">
          <h2>第 3 步 · 选一个档位</h2>
          <p>随时可以在设置里改。</p>
        </div>
        <div class="presets" role="radiogroup" aria-label="提醒档位">
          <button
            v-for="p in presets"
            :key="p.id"
            class="preset"
            role="radio"
            :aria-checked="selectedPreset === p.id"
            :data-selected="selectedPreset === p.id"
            @click="selectedPreset = p.id"
          >
            <CircleCheck v-if="selectedPreset === p.id" class="preset-mark checked" :size="18" :stroke-width="1.8" />
            <Circle v-else class="preset-mark" :size="18" :stroke-width="1.8" />
            <span class="preset-text">
              <b>{{ p.title }}</b>
              <span>{{ p.detail }}</span>
            </span>
          </button>
        </div>
      </div>

      <div class="divider" />

      <footer>
        <button class="link" title="可从设置 → 关于重新打开引导" @click="emit('done')">稍后设置</button>
        <div class="progress" role="progressbar" :aria-valuenow="step + 1" aria-valuemin="1" aria-valuemax="3">
          <div class="progress-fill" :style="{ width: `${((step + 1) / 3) * 100}%` }" />
        </div>
        <button v-if="step > 0" class="link" @click="step -= 1">上一步</button>
        <button class="primary" @click="advance">{{ isLast ? "开始使用" : "继续" }}</button>
      </footer>
    </div>
  </div>
</template>

<style scoped>
.onboard { display: flex; align-items: center; justify-content: center; height: 100vh; }
.card {
  width: 480px;
  padding: 24px;
  border: 1px solid var(--border);
  border-radius: 12px;
  background: var(--popover);
  box-shadow: 0 12px 40px rgba(0, 0, 0, 0.2);
  display: flex;
  flex-direction: column;
}
header h1 { font-family: ui-rounded, -apple-system, sans-serif; font-size: 20px; font-weight: 700; margin: 0 0 4px; }
.subtitle { font-size: 13px; color: var(--muted-foreground); margin: 0; }
.divider { height: 1px; background: var(--border); margin: 14px 0; }

.body { display: flex; flex-direction: column; gap: 12px; min-height: 230px; }
.step-head h2 { font-family: ui-rounded, -apple-system, sans-serif; font-size: 14px; font-weight: 600; margin: 0; }
.step-head p { font-size: 13px; color: var(--muted-foreground); margin: 2px 0 0; }
.caption { font-size: 11px; color: var(--muted-foreground); margin: 0; line-height: 1.5; }

.primary {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 7px 16px;
  border: 0;
  border-radius: 8px;
  background: var(--primary);
  color: var(--primary-foreground);
  cursor: pointer;
  font-size: 13px;
  font-weight: 600;
  align-self: flex-end;
}
.primary.wide { align-self: stretch; padding: 9px 16px; }
.primary:hover { opacity: 0.85; }

.link { border: 0; background: transparent; color: var(--muted-foreground); cursor: pointer; font-size: 13px; padding: 0; align-self: flex-start; }
.link:hover { color: var(--foreground); text-decoration: underline; }

.snippet {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: color-mix(in srgb, var(--primary) 6%, transparent);
}
.snippet code { flex: 1; font-family: ui-monospace, "SF Mono", monospace; font-size: 12px; overflow-x: auto; white-space: nowrap; }
.snippet button {
  display: flex;
  padding: 4px 6px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--muted-foreground);
  cursor: pointer;
}
.snippet button:hover { background: color-mix(in srgb, var(--primary) 10%, transparent); color: var(--foreground); }

.presets { display: flex; flex-direction: column; gap: 4px; }
.preset {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 10px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: inherit;
  cursor: pointer;
  text-align: left;
}
.preset:hover { background: color-mix(in srgb, var(--primary) 6%, transparent); }
.preset[data-selected="true"] { background: color-mix(in srgb, var(--toast-accent, #007aff) 10%, transparent); }
.preset-mark { color: var(--muted-foreground); flex: 0 0 auto; margin-top: 1px; }
.preset-mark.checked { color: var(--toast-accent, #007aff); }
.preset-text { display: flex; flex-direction: column; gap: 2px; }
.preset-text b { font-family: ui-rounded, -apple-system, sans-serif; font-size: 13px; font-weight: 500; }
.preset-text span { font-size: 11px; color: var(--muted-foreground); line-height: 1.4; }

footer { display: flex; align-items: center; gap: 12px; }
footer .primary { margin-left: auto; }
.progress { width: 120px; height: 4px; border-radius: 999px; background: color-mix(in srgb, var(--primary) 15%, transparent); overflow: hidden; }
.progress-fill { height: 100%; background: var(--primary); border-radius: 999px; transition: width 0.2s ease-out; }
</style>
