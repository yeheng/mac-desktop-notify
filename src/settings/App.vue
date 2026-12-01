<script setup lang="ts">
/**
 * 设置窗（Swift SettingsView：6 分类 + 可搜索侧栏 + 实时卡片预览 + 首次引导）。
 * 与真卡共用 MarkdownBody；改动经 settingsStore 自动防抖保存（Rust 落盘 +
 * 广播 live 生效）。历史页内嵌（Swift 同款，嵌在设置窗里）。
 *
 * 视觉对齐 System Settings：侧栏彩色图标块、分组卡片（Form grouped）、
 * 拨杆开关、滑块带数值与端点提示——Swift SettingsView 的同款排布。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { settingsStore, initSettingsStore } from "@/stores/settings";
import CardPreview from "@/components/settings/CardPreview.vue";
import HistoryPanel from "@/components/settings/HistoryPanel.vue";
import Onboarding from "@/components/settings/Onboarding.vue";
import {
  Bell,
  Clock,
  Info,
  Network,
  Paintbrush,
  Settings,
  type LucideIcon,
} from "lucide-vue-next";
import type { ToastPosition, MotionKind, QuietMode, SystemNotificationMode } from "@/types";

const s = computed(() => settingsStore.state.settings);

interface Category {
  id: string;
  label: string;
  icon: LucideIcon;
  color: string;
  subtitle: string;
}
// Swift SettingsSection：顺序、图标、颜色、副标题逐项对齐。
const categories: Category[] = [
  { id: "general", label: "通用", icon: Settings, color: "#8e8e93", subtitle: "出现位置、全屏与录屏时隐藏、触觉反馈、登录启动。" },
  { id: "history", label: "历史", icon: Clock, color: "#ff9500", subtitle: "逐条浏览与搜索筛选，最新在前；已读/删除与撤销，同组消息分别列出。" },
  { id: "appearance", label: "外观", icon: Paintbrush, color: "#007aff", subtitle: "实时预览、动画（进场/退场/弹性）与内容字号。" },
  { id: "notifications", label: "通知", icon: Bell, color: "#ff3b30", subtitle: "提醒档位、声音、历史保留、快捷键（⌃⌥N）、锁屏或睡眠时的行为。" },
  { id: "interface", label: "接口", icon: Network, color: "#5856d6", subtitle: "让本机脚本与 Web 应用通过 HTTP、WebSocket 或 Unix socket 对接。仅监听本机。" },
  { id: "about", label: "关于", icon: Info, color: "#30b0c7", subtitle: "版本、接入示例与首次引导。" },
];
const active = ref<string>("general");
const search = ref("");
const visibleCategories = computed(() => {
  const q = search.value.trim();
  return q
    ? categories.filter((c) => `${c.label}${c.subtitle}`.includes(q))
    : categories;
});
const activeCategory = computed(
  () => categories.find((c) => c.id === active.value) ?? categories[0],
);

// 搜索把当前分类滤掉时跟到第一个可见项（Swift onChange 同款）。
watch(visibleCategories, (list) => {
  if (list.length > 0 && !list.some((c) => c.id === active.value)) active.value = list[0].id;
});

const positions: { value: ToastPosition; label: string; detail: string }[] = [
  { value: "topRight", label: "右上角", detail: "贴着屏幕右上角。适合全屏工作——通知从角落进来，不挡视线中央。" },
  { value: "bottomRight", label: "右下角", detail: "贴着屏幕右下角。适合 Dock 常在右侧，且不希望顶部被占用。" },
  { value: "topCenter", label: "顶部居中（菜单栏下方）", detail: "贴着屏幕顶部中央，紧贴在菜单栏下方。任何显示器都可用；刘海位置与无刘海屏一致。" },
  { value: "topLeft", label: "左上角", detail: "贴着屏幕左上角。适合菜单栏右侧已满是图标、左侧更空的桌面。" },
  { value: "bottomLeft", label: "左下角", detail: "贴着屏幕左下角。适合 Dock 在底部且左侧空闲的桌面。" },
  { value: "bottomCenter", label: "底部居中（Dock 上方）", detail: "贴着屏幕底部中央，Dock 上方。Dock 隐藏或常驻两侧时最稳。" },
];
const positionDetail = computed(
  () => positions.find((p) => p.value === s.value.position)?.detail ?? "",
);
const motions: MotionKind[] = ["slide", "fade", "zoom", "bounce", "none"];
const motionLabel: Record<MotionKind, string> = {
  slide: "滑入滑出", fade: "淡入淡出", zoom: "缩放", bounce: "弹跳", none: "无动画",
};
const quietModes: { value: QuietMode; label: string }[] = [
  { value: "off", label: "照常显示" },
  { value: "historyOnly", label: "静默存入历史" },
  { value: "criticalOnly", label: "仅紧急消息穿透" },
];
const sysModes: { value: SystemNotificationMode; label: string }[] = [
  { value: "off", label: "关闭" },
  { value: "whenHidden", label: "卡片不可见时" },
  { value: "always", label: "每条都发" },
];

// 提醒档位（Swift attention preset）：quiet=3s+降级 / balanced=5s+降级 / immediate=10s+常驻。
type Preset = "quiet" | "balanced" | "immediate" | "custom";
const preset = computed<Preset>(() => {
  const { dwellSeconds, ageOutCriticals } = s.value;
  if (dwellSeconds === 3 && ageOutCriticals) return "quiet";
  if (dwellSeconds === 5 && ageOutCriticals) return "balanced";
  if (dwellSeconds === 10 && !ageOutCriticals) return "immediate";
  return "custom";
});
function applyPreset(p: "quiet" | "balanced" | "immediate") {
  if (p === "quiet") { s.value.dwellSeconds = 3; s.value.ageOutCriticals = true; }
  if (p === "balanced") { s.value.dwellSeconds = 5; s.value.ageOutCriticals = true; }
  if (p === "immediate") { s.value.dwellSeconds = 10; s.value.ageOutCriticals = false; }
}
function restoreAppearanceDefaults() {
  const d = settingsStore.DEFAULT_SETTINGS;
  s.value.motionEnter = d.motionEnter;
  s.value.motionExit = d.motionExit;
  s.value.motionEnterMs = d.motionEnterMs;
  s.value.motionExitMs = d.motionExitMs;
  s.value.motionDamping = d.motionDamping;
  s.value.contentFontSize = d.contentFontSize;
  s.value.opacity = d.opacity;
}

/** 打开 Windows 通知中心面板（复刻壳窗口懒创建）。 */
function openWincenter() {
  void invoke("open_wincenter").catch((e) => console.error("[wincenter]", e));
}

// 自动防抖保存（Rust 落盘 + 广播）。
//
// 加载完成前**不保存**：`initSettingsStore()` 会整体替换 `state.settings`，
// 那次替换会触发这个 watcher → 一次「用户什么都没改」的写盘 + 广播。
let saveTimer = 0;
let loaded = false;
watch(
  () => ({ ...s.value }),
  () => {
    if (!loaded) return;
    window.clearTimeout(saveTimer);
    saveTimer = window.setTimeout(() => void settingsStore.saveSettings(), 300);
  },
  { deep: true },
);

// 关窗前把防抖窗口里攒下的那次保存补上——否则最后 300ms 的编辑会随
// webview 一起消失。
onBeforeUnmount(() => {
  window.clearTimeout(saveTimer);
  if (loaded) void settingsStore.saveSettings();
});

// 首次运行引导。
const ONBOARD_KEY = "nc-replica-onboarded";
const showOnboarding = ref(false);
onMounted(async () => {
  await initSettingsStore();
  loaded = true;
  // 托盘「打开面板」用 settings.html#history 直达历史页。
  const hash = location.hash.replace("#", "");
  if (categories.some((c) => c.id === hash)) active.value = hash;
  showOnboarding.value = localStorage.getItem(ONBOARD_KEY) !== "1";
});
function finishOnboarding() {
  localStorage.setItem(ONBOARD_KEY, "1");
  showOnboarding.value = false;
}
function rerunOnboarding() {
  localStorage.removeItem(ONBOARD_KEY);
  showOnboarding.value = true;
}
</script>

<template>
  <Onboarding v-if="showOnboarding" @done="finishOnboarding" />

  <div v-else class="settings">
    <aside class="sidebar">
      <input v-model="search" class="search" type="search" placeholder="搜索" />
      <nav>
        <button
          v-for="c in visibleCategories"
          :key="c.id"
          :data-active="active === c.id"
          @click="active = c.id"
        >
          <span class="side-icon" :style="{ background: c.color }">
            <component :is="c.icon" :size="13" :stroke-width="2.2" />
          </span>
          {{ c.label }}
        </button>
      </nav>
    </aside>

    <main class="content">
      <header class="page-head">
        <span class="page-icon" :style="{ background: activeCategory.color }">
          <component :is="activeCategory.icon" :size="28" :stroke-width="2" />
        </span>
        <h2>{{ activeCategory.label }}</h2>
        <p>{{ activeCategory.subtitle }}</p>
      </header>

      <!-- 通用 -->
      <section v-if="active === 'general'" class="panel">
        <div class="group">
          <label class="row toggle">
            <div class="row-text">
              <span>全屏应用中隐藏</span>
            </div>
            <input v-model="s.fullscreenHide" class="switch" type="checkbox" />
          </label>
          <label class="row toggle">
            <div class="row-text">
              <span>屏幕录制时隐藏</span>
              <p class="row-caption">共享屏幕、录屏与截图时通知不入画面，会议演示不会泄露消息内容。</p>
            </div>
            <input v-model="s.screenRecordingExclude" class="switch" type="checkbox" />
          </label>
          <label class="row toggle">
            <div class="row-text">
              <span>触觉反馈</span>
              <p class="row-caption">点击关闭卡片或展开堆叠时，触控板给出轻戳确认。</p>
            </div>
            <input v-model="s.hapticsEnabled" class="switch" type="checkbox" />
          </label>
        </div>
        <p class="group-footer">点击卡片标记已读；点左上角 × 关闭。悬停只暂停指针所在卡片的倒计时。</p>

        <div class="group">
          <label class="row">
            <span>出现位置</span>
            <select v-model="s.position">
              <option v-for="p in positions" :key="p.value" :value="p.value">{{ p.label }}</option>
            </select>
          </label>
        </div>
        <p class="group-footer">{{ positionDetail }}</p>

        <div class="group">
          <label class="row toggle">
            <div class="row-text">
              <span>登录时打开</span>
            </div>
            <input v-model="s.autostart" class="switch" type="checkbox" />
          </label>
        </div>
      </section>

      <!-- 外观 -->
      <section v-else-if="active === 'appearance'" class="panel">
        <CardPreview :settings="s" />
        <div class="group">
          <label class="row">
            <span>进场动画</span>
            <select v-model="s.motionEnter"><option v-for="m in motions" :key="m" :value="m">{{ motionLabel[m] }}</option></select>
          </label>
          <label class="row">
            <span>退场动画</span>
            <select v-model="s.motionExit"><option v-for="m in motions" :key="m" :value="m">{{ motionLabel[m] }}</option></select>
          </label>
          <div class="row slider">
            <div class="slider-head"><span>进场时长</span><span class="row-value">{{ s.motionEnterMs }}ms</span></div>
            <div class="slider-track">
              <span class="slider-hint">0</span>
              <input v-model.number="s.motionEnterMs" type="range" min="0" max="1200" step="20" aria-label="进场时长" />
              <span class="slider-hint">1200</span>
            </div>
          </div>
          <div class="row slider">
            <div class="slider-head"><span>退场时长</span><span class="row-value">{{ s.motionExitMs }}ms</span></div>
            <div class="slider-track">
              <span class="slider-hint">0</span>
              <input v-model.number="s.motionExitMs" type="range" min="0" max="1200" step="20" aria-label="退场时长" />
              <span class="slider-hint">1200</span>
            </div>
          </div>
          <div class="row slider">
            <div class="slider-head">
              <span>弹性</span>
              <span class="row-value">{{ (s.motionDamping ?? 0.86).toFixed(2) }}</span>
            </div>
            <div class="slider-track">
              <span class="slider-hint">弹</span>
              <input
                v-model.number="s.motionDamping"
                type="range"
                min="0.3"
                max="1"
                step="0.05"
                aria-label="弹性阻尼"
                :disabled="s.motionEnter !== 'slide' && s.motionEnter !== 'bounce'"
              />
              <span class="slider-hint">稳</span>
            </div>
          </div>
        </div>
        <p class="group-footer">弹性只作用于进场弹簧（slide / 弹跳）；值越大越稳，越小回冲越明显。</p>

        <div class="group">
          <div class="row slider">
            <div class="slider-head">
              <span>内容字号</span>
              <span class="row-value">{{ s.contentFontSize }}pt</span>
            </div>
            <div class="slider-track">
              <span class="slider-hint">10</span>
              <input v-model.number="s.contentFontSize" type="range" min="10" max="20" step="1" aria-label="内容字号" />
              <span class="slider-hint">20</span>
            </div>
          </div>
          <div class="row slider">
            <div class="slider-head">
              <span>透明度</span>
              <span class="row-value">{{ Math.round(s.opacity * 100) }}%</span>
            </div>
            <div class="slider-track">
              <span class="slider-hint">40%</span>
              <input v-model.number="s.opacity" type="range" min="0.4" max="1" step="0.05" aria-label="透明度" />
              <span class="slider-hint">100%</span>
            </div>
          </div>
          <label class="row">
            <span>通知皮肤</span>
            <select v-model="s.skin">
              <option value="macos">macOS 通知中心</option>
              <option value="windows">Windows 11 通知中心</option>
            </select>
          </label>
          <div class="row">
            <span></span>
            <button class="btn" @click="openWincenter">打开 Windows 通知中心</button>
          </div>
          <div class="row">
            <span></span>
            <button class="btn" @click="restoreAppearanceDefaults">恢复外观默认</button>
          </div>
        </div>
        <p class="group-footer">透明度只调淡毛玻璃，文字与描边保持不透明。切到 Windows 皮肤后通知以 Windows 11 复刻样式上屏（右下角 toast + 通知中心面板），托盘菜单也可随时打开。</p>
        <p v-if="s.reduceMotion" class="note">系统「减少动态效果」已开启，动画将自动关闭。</p>
        <p v-if="s.reduceTransparency" class="note">系统「减少透明度」已开启，材质退化为实色。</p>
      </section>

      <!-- 接口 -->
      <section v-else-if="active === 'interface'" class="panel">
        <div class="group">
          <label class="row toggle">
            <div class="row-text"><span>启用 Unix Socket</span></div>
            <input v-model="s.socketEnabled" class="switch" type="checkbox" />
          </label>
          <label class="row">
            <span>Socket 路径</span>
            <input :value="s.socketPath ?? '默认（api.sock）'" disabled />
          </label>
        </div>
        <div class="group">
          <label class="row toggle">
            <div class="row-text"><span>启用 HTTP / WebSocket</span></div>
            <input v-model="s.httpEnabled" class="switch" type="checkbox" />
          </label>
          <label class="row">
            <span>HTTP 端口</span>
            <input v-model.number="s.httpPort" type="number" min="1" max="65535" />
          </label>
        </div>
        <p class="group-footer">HTTP 仅绑定 127.0.0.1；端口改动重启后生效。</p>
      </section>

      <!-- 通知 -->
      <section v-else-if="active === 'notifications'" class="panel">
        <div class="group">
          <div class="row">
            <span>提醒档位</span>
            <div class="seg">
              <button v-for="p in (['quiet','balanced','immediate'] as const)" :key="p" :data-active="preset===p" @click="applyPreset(p)">
                {{ p === "quiet" ? "安静" : p === "balanced" ? "平衡" : "即时" }}
              </button>
            </div>
          </div>
          <div class="row slider">
            <div class="slider-head"><span>停留时长</span><span class="row-value">{{ s.dwellSeconds }}s</span></div>
            <div class="slider-track">
              <span class="slider-hint">1</span>
              <input v-model.number="s.dwellSeconds" type="range" min="1" max="60" step="1" aria-label="停留时长" />
              <span class="slider-hint">60</span>
            </div>
          </div>
          <label class="row toggle">
            <div class="row-text"><span>Critical 无人理会时降级</span></div>
            <input v-model="s.ageOutCriticals" class="switch" type="checkbox" />
          </label>
        </div>
        <p v-if="preset === 'custom'" class="group-footer">自定义组合（dwell {{ s.dwellSeconds }}s · critical {{ s.ageOutCriticals ? "降级" : "常驻" }}）。</p>

        <div class="group">
          <label class="row toggle">
            <div class="row-text"><span>退出后保留历史消息</span></div>
            <input v-model="s.persistHistory" class="switch" type="checkbox" />
          </label>
          <label class="row toggle">
            <div class="row-text"><span>启用声音效果</span></div>
            <input v-model="s.soundEnabled" class="switch" type="checkbox" />
          </label>
          <label class="row">
            <span>系统通知中心</span>
            <select v-model="s.systemNotificationMode"><option v-for="m in sysModes" :key="m.value" :value="m.value">{{ m.label }}</option></select>
          </label>
          <label class="row">
            <span>离开时行为</span>
            <select v-model="s.quietMode"><option v-for="m in quietModes" :key="m.value" :value="m.value">{{ m.label }}</option></select>
          </label>
        </div>

        <div class="group">
          <label class="row toggle">
            <div class="row-text">
              <span>⌃⌥N 全局切换面板</span>
              <p class="row-caption">按下 ⌃⌥N 打开历史面板；若和弦被其他应用占用，会推一条诊断通知。</p>
            </div>
            <input v-model="s.hotkeyEnabled" class="switch" type="checkbox" />
          </label>
        </div>
      </section>

      <!-- 历史 -->
      <section v-else-if="active === 'history'" class="panel">
        <HistoryPanel />
      </section>

      <!-- 关于 -->
      <section v-else class="panel">
        <div class="group">
          <label class="row"><span>版本</span><span class="row-value">NC Replica 0.1.0</span></label>
          <label class="row"><span>系统</span><span class="row-value">macOS 14+</span></label>
        </div>
        <div class="group">
          <div class="row snippet">
            <code>open 'notch-notify://push?title=构建完成&amp;body=全部通过'</code>
          </div>
          <div class="row snippet">
            <code>curl -X POST --data '{"title":"构建完成","body":"全部通过"}' 127.0.0.1:4770/v1/push</code>
          </div>
        </div>
        <p class="group-footer">接入示例；完整协议（紧急度、分组、动作按钮、回执）见 README。</p>
        <div class="onboard-row">
          <button class="btn" @click="rerunOnboarding">重新运行首次引导</button>
        </div>
      </section>
    </main>
  </div>
</template>

<style scoped>
.settings { display: flex; height: 100vh; }
.sidebar { width: 215px; padding: 12px; border-right: 1px solid var(--border); display: flex; flex-direction: column; gap: 10px; }
.search { padding: 5px 10px; border: 1px solid var(--border); border-radius: 8px; background: transparent; color: inherit; font-size: 13px; }
.sidebar nav { display: flex; flex-direction: column; gap: 2px; }
.sidebar nav button {
  display: flex;
  align-items: center;
  gap: 8px;
  text-align: left;
  padding: 5px 8px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: inherit;
  cursor: pointer;
  font-size: 13px;
}
.sidebar nav button[data-active="true"] { background: var(--primary); color: var(--primary-foreground); }
.side-icon {
  width: 22px;
  height: 22px;
  border-radius: 6px;
  display: grid;
  place-items: center;
  color: #fff;
  flex: 0 0 auto;
}

.content { flex: 1; overflow-y: auto; padding: 20px 24px 32px; }
.page-head { display: flex; flex-direction: column; align-items: center; gap: 6px; margin-bottom: 18px; }
.page-icon {
  width: 56px;
  height: 56px;
  border-radius: 14px;
  display: grid;
  place-items: center;
  color: #fff;
}
.page-head h2 { font-size: 22px; font-weight: 700; margin: 0; }
.page-head p { font-size: 13px; color: var(--muted-foreground); margin: 0; text-align: center; max-width: 480px; }

.panel { display: flex; flex-direction: column; gap: 6px; max-width: 560px; margin: 0 auto; }
/* Form grouped：圆角分组卡片 + 页脚注释（Swift formStyle(.grouped)）。 */
.group {
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--card);
  overflow: hidden;
}
.group > .row { padding: 9px 12px; }
.group > .row + .row { border-top: 1px solid var(--border); }
.group-footer { font-size: 11px; color: var(--muted-foreground); margin: 0 12px 8px; line-height: 1.45; }
.note { font-size: 12px; color: var(--muted-foreground); margin: 0 12px; }

.row { display: flex; align-items: center; justify-content: space-between; gap: 16px; font-size: 13px; }
.row > span:first-child { color: var(--foreground); }
.row-text { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.row-caption { font-size: 11px; color: var(--muted-foreground); margin: 0; line-height: 1.4; }
.row-value { font-size: 12px; color: var(--muted-foreground); font-variant-numeric: tabular-nums; }
.row select, .row input[type="number"] { padding: 4px 8px; border: 1px solid var(--border); border-radius: 6px; background: transparent; color: inherit; min-width: 180px; font-size: 13px; }
.row select option { color: initial; background: var(--popover); }
.row input[type="number"] { min-width: 90px; text-align: right; }

/* 拨杆开关（Swift Toggle .switch）。 */
.switch {
  appearance: none;
  width: 26px;
  height: 15px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--primary) 25%, transparent);
  position: relative;
  transition: background 0.15s ease-in-out;
  cursor: pointer;
  flex: 0 0 auto;
}
.switch::after {
  content: "";
  position: absolute;
  top: 1.5px;
  left: 1.5px;
  width: 12px;
  height: 12px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.25);
  transition: transform 0.15s ease-in-out;
}
.switch:checked { background: var(--toast-accent, #007aff); }
.switch:checked::after { transform: translateX(11px); }

/* 滑块行（Swift SliderRow）：标题+数值一行，端点提示夹住轨道。 */
.row.slider { flex-direction: column; align-items: stretch; gap: 6px; }
.slider-head { display: flex; justify-content: space-between; align-items: center; }
.slider-track { display: flex; align-items: center; gap: 8px; }
.slider-track input[type="range"] { flex: 1; }
.slider-hint { font-size: 10px; color: var(--muted-foreground); white-space: nowrap; }

.btn { padding: 5px 12px; border: 1px solid var(--border); border-radius: 6px; background: transparent; color: inherit; cursor: pointer; font-size: 12px; }
.btn:hover { background: color-mix(in srgb, var(--primary) 6%, transparent); }
.seg { display: flex; gap: 4px; }
.seg button { padding: 4px 12px; font-size: 12px; border: 1px solid var(--border); border-radius: 6px; background: transparent; color: inherit; cursor: pointer; }
.seg button[data-active="true"] { background: var(--primary); color: var(--primary-foreground); border-color: transparent; }

.row.snippet { justify-content: flex-start; }
.row.snippet code {
  font-family: ui-monospace, "SF Mono", monospace;
  font-size: 11px;
  padding: 6px 8px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--primary) 6%, transparent);
  overflow-x: auto;
  white-space: nowrap;
  flex: 1;
}
.onboard-row { display: flex; justify-content: center; margin-top: 12px; }
</style>
