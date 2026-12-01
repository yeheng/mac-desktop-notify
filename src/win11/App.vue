<script setup lang="ts">
/**
 * Windows 11 通知壳根组件。窗口即内容 bounding box：
 * 壳层贴窗口底缘（顶部 GEOM_PAD 是进场动画余量），高度由
 * winStore.scheduleGeometry 按 ResizeObserver 上报的 DOM 高摆放。
 *
 * 形态：center（面板打开，通知"转移"进面板）→ toast（右下堆栈）→
 * hidden（无内容隐藏窗口）。互斥由 winStore.mode 计算。
 */
import { computed, onMounted, ref, watch } from "vue";
import WinCenterPanel from "./components/WinCenterPanel.vue";
import WinToastCard from "./components/WinToastCard.vue";
import { winStore, scheduleGeometry } from "./winStore";

const mode = computed(() => winStore.mode.value);

/** Windows 堆栈同显上限 3（规格书 §3：多余折叠为 +N 计数条，点击开面板）。 */
const MAX_TOASTS = 3;
const visibleToasts = computed(() => winStore.presentations.value.slice(-MAX_TOASTS));
const overflowCount = computed(() =>
  Math.max(0, winStore.presentations.value.length - MAX_TOASTS),
);

const stackEl = ref<HTMLElement | null>(null);
const panelEl = ref<HTMLElement | { $el?: Element } | null>(null);

/** TransitionGroup/单根组件的 ref 是组件实例，DOM 根用 $el 取。 */
const elOf = (el: HTMLElement | { $el?: Element } | null): Element | null => {
  if (!el) return null;
  return el instanceof Element ? el : (el.$el ?? null);
};

/** 直读当前两形态的 DOM 高度。 */
function measureHeights() {
  const stack = elOf(stackEl.value);
  const panel = elOf(panelEl.value);
  winStore.state.stackHeight =
    stack instanceof HTMLElement ? stack.scrollHeight : 0;
  winStore.state.panelHeight =
    panel instanceof HTMLElement ? panel.scrollHeight : 0;
}

onMounted(() => {
  document.body.dataset.reduceMotion = String(winStore.settings.value.reduceMotion);
  // RO 兜底可见态的尺寸变化（面板内分组展开等）；挂起态不可靠（见下）。
  const ro = new ResizeObserver(() => {
    measureHeights();
    scheduleGeometry();
  });
  watch(
    [stackEl, panelEl],
    ([stack, panel]) => {
      ro.disconnect();
      const stackDom = elOf(stack);
      const panelDom = elOf(panel);
      if (stackDom) ro.observe(stackDom);
      if (panelDom) ro.observe(panelDom);
    },
    { immediate: true },
  );
});

// 上屏主路径：微任务 watcher（flush: post，DOM 更新后同步测量）。
// **不能只靠 RO/rAF**：从未可见的 webview 会被 macOS 挂起渲染帧
// （rAF/RO/定时器全停，IPC 不受影响），窗口亮不起来——微任务不受挂起影响。
watch(
  [mode, () => winStore.presentations.value.length],
  () => {
    measureHeights();
    scheduleGeometry();
  },
  { flush: "post" },
);

// reduceMotion 是系统派生设置，广播随时可能更新。
watch(
  () => winStore.settings.value.reduceMotion,
  (v) => {
    document.body.dataset.reduceMotion = String(v);
  },
);
</script>

<template>
  <div class="win-shell">
    <Transition v-if="mode === 'center'" name="win-panel">
      <WinCenterPanel ref="panelEl" />
    </Transition>
    <div v-else-if="mode === 'toast'" ref="stackEl" class="win-toast-zone">
      <button
        v-if="overflowCount > 0"
        class="win-overflow"
        @click="winStore.openPanel()"
      >
        还有 {{ overflowCount }} 条通知
      </button>
      <TransitionGroup name="win-toast" tag="div" class="win-toast-stack">
        <WinToastCard v-for="p in visibleToasts" :key="p.id" :item="p" />
      </TransitionGroup>
    </div>
  </div>
</template>

<style scoped>
.win-shell {
  position: fixed;
  inset: 0;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  overflow: hidden;
  padding-top: 32px; /* GEOM_PAD：进场动画余量 */
}

/* 堆栈区：+N 计数条 + 卡片。高度观察（stackEl ref）挂在 zone 上，
 * 计数条出现/消失引起的高度变化一并计入窗口几何。 */
.win-toast-zone {
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 100%;
  overflow: hidden;
}

.win-toast-stack {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.win-overflow {
  align-self: flex-end;
  border: 0;
  border-radius: var(--win-radius);
  padding: 4px 12px;
  background: var(--win-card);
  color: var(--win-accent);
  font-family: inherit;
  font-size: 12px;
  cursor: pointer;
  box-shadow: var(--win-shadow);
}
.win-overflow:hover {
  color: var(--win-accent-hover);
  background: var(--win-card-hover);
}

/* ---- Fluent 动效（规格书第 4 节） ---- */

.win-toast-enter-active {
  transition:
    opacity 250ms var(--win-ease-enter),
    transform 250ms var(--win-ease-enter);
}
.win-toast-leave-active {
  transition:
    opacity 150ms var(--win-ease-exit),
    transform 150ms var(--win-ease-exit);
}
.win-toast-enter-from {
  opacity: 0;
  transform: translateY(24px);
}
.win-toast-leave-to {
  opacity: 0;
  transform: translateX(48px);
}
.win-toast-move {
  transition: transform 250ms var(--win-ease-enter);
}

.win-panel-enter-active {
  transition:
    opacity 200ms var(--win-ease-enter),
    transform 200ms var(--win-ease-enter);
}
.win-panel-leave-active {
  transition:
    opacity 150ms var(--win-ease-exit),
    transform 150ms var(--win-ease-exit);
}
.win-panel-enter-from,
.win-panel-leave-to {
  opacity: 0;
  transform: translateY(-8px);
}
</style>
