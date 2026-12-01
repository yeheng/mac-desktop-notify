<script setup lang="ts">
/**
 * Windows 11 toast 横幅：attribution 行（图标+应用名+关闭）→
 * 标题（≤2 行）+ 正文（≤4 行截断渐隐）→ actions（ghost 按钮 ≤2 个）。
 * 官方结构见 docs/plans/2026-11-21-win11-notification-center.md 第 3 节。
 * 无 dwell 进度条——Windows 语义：超时直接退役，预算由 Rust stack 管理。
 */
import { computed } from "vue";
import { X } from "lucide-vue-next";
import WinSourceIcon from "./WinSourceIcon.vue";
import { winSource } from "../lib/sources";
import { plainText } from "../lib/plain";
import { winStore } from "../winStore";
import type { Presentation } from "@/types";

const props = defineProps<{ item: Presentation }>();

const source = computed(() => winSource(props.item.group));
const body = computed(() => plainText(props.item.bodyMarkdown));
const actions = computed(() => props.item.actions.slice(0, 2));

function activate() {
  if (props.item.clickUrl) {
    winStore.openUrl(props.item.clickUrl);
    winStore.close(props.item.id);
  } else {
    winStore.tap(props.item.id);
  }
}

function runAction(action: (typeof props.item.actions)[number]) {
  winStore.performAction(props.item.id, action);
}
</script>

<template>
  <article
    class="win-toast win-surface"
    :data-urgency="item.urgency"
    @click="activate"
  >
    <header class="win-attribution">
      <WinSourceIcon :source="source" :size="16" />
      <span class="win-app-name">{{ source.name }}</span>
      <span class="win-spacer" />
      <button
        class="win-icon-btn"
        title="关闭通知"
        @click.stop="winStore.close(item.id)"
      >
        <X :size="14" />
      </button>
    </header>

    <div class="win-toast-body">
      <h1 class="win-title win-clamp-2">{{ item.title }}</h1>
      <p v-if="body" class="win-body win-clamp-4">{{ body }}</p>
    </div>

    <footer v-if="actions.length" class="win-actions">
      <button
        v-for="(action, i) in actions"
        :key="i"
        class="win-action-btn"
        @click.stop="runAction(action)"
      >
        {{ action.label }}
      </button>
    </footer>
  </article>
</template>

<style scoped>
.win-toast {
  width: 100%;
  padding: var(--win-card-pad);
  cursor: default;
  transition: background-color 120ms var(--win-ease-enter);
}
.win-toast:hover {
  background-color: var(--win-card-hover);
}

.win-attribution {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}
.win-app-name {
  font-size: 12px;
  line-height: 16px;
  color: var(--win-text-2);
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.win-spacer {
  flex: 1;
}

/* 图标按钮：Fluent ghost 圆角方块。 */
.win-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border: 0;
  border-radius: var(--win-radius-sm);
  background: transparent;
  color: var(--win-text-2);
  cursor: pointer;
}
.win-icon-btn:hover {
  background: var(--win-card-hover);
  color: var(--win-text);
}
.win-icon-btn:active {
  background: var(--win-card-press);
}

.win-toast-body {
  min-width: 0;
}
.win-title {
  margin: 0;
  font-size: 14px;
  line-height: 20px;
  font-weight: 600;
  color: var(--win-text);
  overflow-wrap: anywhere;
}
.win-body {
  margin: 2px 0 0;
  font-size: 14px;
  line-height: 20px;
  font-weight: 400;
  color: var(--win-text);
  overflow-wrap: anywhere;
  white-space: pre-line;
  /* ≤4 行渐隐截断：Windows 正文溢出的标准处理。 */
  position: relative;
}
.win-clamp-4::after {
  content: "";
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 20px;
  background: linear-gradient(transparent, var(--win-fade));
  pointer-events: none;
}

.win-actions {
  display: flex;
  gap: 8px;
  margin-top: 12px;
}
.win-action-btn {
  flex: 1;
  height: 32px;
  border: 0;
  border-radius: var(--win-radius-sm);
  background: transparent;
  color: var(--win-text);
  font-family: inherit;
  font-size: 13px;
  cursor: pointer;
  transition: background-color 120ms var(--win-ease-enter);
}
.win-action-btn:hover {
  background: var(--win-card-hover);
}
.win-action-btn:active {
  background: var(--win-card-press);
}
</style>
