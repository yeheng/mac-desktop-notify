<script setup lang="ts">
/**
 * Swift SurfaceChrome.ToastContextMenu：卡片右键菜单。
 *
 * 稍后提醒（30 分钟/1 小时）、关掉这张、历史信息…、管理消息（全部已读/
 * 清除历史…，带确认）、静默开关、设置…——与 Swift NSMenu 同一组语义。
 * （NSMenu 原生子菜单这里用「小标签 + 缩进项」近似：webview 画不出
 * 系统级联菜单。）
 */
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { toastStore } from "@/stores/notifications";
import { invokeQuiet, invokeSafe } from "@/lib/invoke";
import type { HistoryData } from "@/types";

defineProps<{
  cardId: string;
  x: number;
  y: number;
}>();

const emit = defineEmits<{ (e: "close"): void }>();
const root = ref<HTMLElement | null>(null);
/** 历史是否为空：历史信息…/清除历史… 的禁用态（Swift 同款）。 */
const historyEmpty = ref(true);

onMounted(() => {
  document.addEventListener("pointerdown", onDocumentPointerDown, true);
  document.addEventListener("keydown", onKeyDown, true);
  // 菜单打开时问一次历史规模（get_history 是廉价同步命令）。
  void invokeQuiet<HistoryData>("get_history").then((res) => {
    if (res.ok) historyEmpty.value = res.value.items.length === 0;
  });
  // 打开后把焦点交给第一项，方向键在项之间走（NSMenu 的键盘语义）。
  window.setTimeout(() => items()[0]?.focus(), 0);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", onDocumentPointerDown, true);
  document.removeEventListener("keydown", onKeyDown, true);
});

function items(): HTMLButtonElement[] {
  return Array.from(root.value?.querySelectorAll<HTMLButtonElement>("button.toast-menu-item:not(:disabled)") ?? []);
}

function onDocumentPointerDown(event: PointerEvent) {
  if (root.value && !root.value.contains(event.target as Node)) emit("close");
}

function onKeyDown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.stopPropagation();
    emit("close");
    return;
  }
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.stopPropagation();
  const list = items();
  if (list.length === 0) return;
  const current = list.indexOf(document.activeElement as HTMLButtonElement);
  const step = event.key === "ArrowDown" ? 1 : -1;
  const next = current === -1 ? 0 : (current + step + list.length) % list.length;
  list[next]?.focus();
}

function run(action: () => void) {
  action();
  emit("close");
}

function openPanel(tab: string) {
  run(() => void invokeSafe("open_settings", { tab }, "打开窗口失败"));
}

function clearHistory() {
  run(() => {
    if (window.confirm("清除全部历史？此操作不可撤销。")) {
      void invokeSafe("clear_history", undefined, "清空历史失败");
    }
  });
}

const markAllReadDisabled = computed(() => toastStore.state.unreadCount === 0);
</script>

<template>
  <div
    ref="root"
    class="toast-menu"
    role="menu"
    :style="{ left: `${x}px`, top: `${y}px` }"
    @pointerdown.stop
    @contextmenu.prevent.stop
  >
    <div class="toast-menu-label">稍后提醒</div>
    <button class="toast-menu-item" role="menuitem" type="button" @click.stop="run(() => toastStore.remindLater(cardId, 1800))">
      30 分钟后
    </button>
    <button class="toast-menu-item" role="menuitem" type="button" @click.stop="run(() => toastStore.remindLater(cardId, 3600))">
      1 小时后
    </button>
    <div class="toast-menu-separator" />
    <button class="toast-menu-item" role="menuitem" type="button" @click.stop="run(() => toastStore.close(cardId))">
      关掉这张
    </button>
    <div class="toast-menu-separator" />
    <button
      class="toast-menu-item"
      role="menuitem"
      type="button"
      :disabled="historyEmpty"
      @click.stop="openPanel('history')"
    >
      历史信息…
    </button>
    <div class="toast-menu-label">管理消息</div>
    <button
      class="toast-menu-item"
      role="menuitem"
      type="button"
      :disabled="markAllReadDisabled"
      @click.stop="run(() => void invokeSafe('mark_all_read', undefined, '全部标已读失败'))"
    >
      全部标为已读
    </button>
    <button class="toast-menu-item" role="menuitem" type="button" :disabled="historyEmpty" @click.stop="clearHistory">
      清除历史…
    </button>
    <div class="toast-menu-separator" />
    <button
      v-if="!toastStore.state.silenced"
      class="toast-menu-item"
      role="menuitem"
      type="button"
      @click.stop="run(() => toastStore.silence(60))"
    >
      静默 1 小时
    </button>
    <button v-else class="toast-menu-item" role="menuitem" type="button" @click.stop="run(() => toastStore.resumeSilence())">
      取消静默
    </button>
    <div class="toast-menu-separator" />
    <button class="toast-menu-item" role="menuitem" type="button" @click.stop="openPanel('general')">
      设置…
    </button>
  </div>
</template>
