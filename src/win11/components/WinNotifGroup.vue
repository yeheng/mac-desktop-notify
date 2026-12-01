<script setup lang="ts">
/**
 * 通知中心按应用分组卡：组头（图标+应用名+时间+清除+展开）+
 * 条目列表（折叠显最近 1 条，展开显示全部，展开即已读）。
 * 未读条目带 accent 竖条；展开动画 grid 0fr→1fr。
 */
import { computed, ref, watch } from "vue";
import { ChevronDown, X } from "lucide-vue-next";
import WinSourceIcon from "./WinSourceIcon.vue";
import { winSource } from "../lib/sources";
import { plainText } from "../lib/plain";
import type { WinGroup, WinNotif } from "../lib/types";
import { winStore, winTimestamp } from "../winStore";

const props = defineProps<{ group: WinGroup }>();

const source = computed(() => winSource(props.group.items[0]?.group ?? null));
const latest = computed(() => props.group.items[0]);
const expandable = computed(() => props.group.items.length > 1);
const expanded = ref(false);

/** 折叠显示 1 条，展开显示全部（条目列表按时间倒序进来的）。 */
const shown = computed(() => (expanded.value ? props.group.items : props.group.items.slice(0, 1)));

function bodyOf(item: WinNotif): string {
  return plainText(item.bodyMarkdown);
}

function clearGroup() {
  for (const item of props.group.items) winStore.removeItem(item);
}

/** 展开即已读（Windows/macOS 通知中心的共同约定）。
 *  只动历史条目——live 项无未读态，mark_history_read 对它也是空操作。 */
watch(expanded, (open) => {
  if (open) {
    for (const item of props.group.items) {
      if (!item.live && !winStore.isRead(item)) winStore.markRead(item.id);
    }
  }
});

function activate(item: WinNotif) {
  if (item.clickUrl) {
    winStore.openUrl(item.clickUrl);
    winStore.removeItem(item);
  } else {
    winStore.markRead(item.id);
  }
}
</script>

<template>
  <section class="win-group win-surface">
    <header class="win-group-head">
      <WinSourceIcon :source="source" :size="16" />
      <span class="win-app-name">{{ source.name }}</span>
      <span class="win-spacer" />
      <span class="win-group-time">{{ winTimestamp(latest.timestamp) }}</span>
      <button class="win-icon-btn" title="清除此应用的通知" @click="clearGroup">
        <X :size="14" />
      </button>
      <button
        v-if="expandable"
        class="win-icon-btn"
        :title="expanded ? '折叠' : `展开全部 ${group.items.length} 条`"
        @click="expanded = !expanded"
      >
        <ChevronDown :size="14" :style="{ transform: expanded ? 'rotate(180deg)' : 'none' }" />
      </button>
    </header>

    <div class="win-group-list" :class="{ expanded }">
      <div class="win-group-list-clip">
        <ul class="win-group-items">
          <li
            v-for="item in shown"
            :key="item.id"
            class="win-entry"
            :data-unread="item.read || item.live ? undefined : ''"
            @click="activate(item)"
          >
            <WinSourceIcon :source="source" :size="44" class="win-entry-icon" />
            <div class="win-entry-main">
              <div class="win-entry-row">
                <span class="win-entry-title win-clamp-2">{{ item.title }}</span>
                <span class="win-entry-time">{{ winTimestamp(item.timestamp) }}</span>
                <button
                  class="win-icon-btn win-entry-close"
                  title="清除"
                  @click.stop="winStore.removeItem(item)"
                >
                  <X :size="14" />
                </button>
              </div>
              <p v-if="bodyOf(item)" class="win-entry-body win-clamp-2">{{ bodyOf(item) }}</p>
            </div>
          </li>
        </ul>
      </div>
    </div>
  </section>
</template>

<style scoped>
.win-group {
  padding: 6px 0;
}

.win-group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px var(--win-card-pad) 2px;
}
.win-app-name {
  font-size: 12px;
  line-height: 16px;
  color: var(--win-text-2);
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.win-group-time {
  font-size: 12px;
  color: var(--win-text-3);
  white-space: nowrap;
}
.win-spacer {
  flex: 1;
}

/* 展开动画：grid 0fr→1fr（复用现有 style.css 的成熟技巧）。 */
.win-group-list {
  display: grid;
  grid-template-rows: 0fr;
  transition: grid-template-rows 200ms var(--win-ease-enter);
}
.win-group-list.expanded {
  grid-template-rows: 1fr;
}
.win-group-list-clip {
  overflow: hidden;
}

.win-group-items {
  list-style: none;
  margin: 0;
  padding: 0;
}

.win-entry {
  display: flex;
  gap: 10px;
  padding: 8px var(--win-card-pad);
  cursor: default;
  position: relative;
  transition: background-color 120ms var(--win-ease-enter);
}
.win-entry:hover {
  background: var(--win-card-hover);
}
/* 未读：左侧 3px accent 竖条。 */
.win-entry[data-unread]::before {
  content: "";
  position: absolute;
  left: 0;
  top: 10px;
  bottom: 10px;
  width: 3px;
  border-radius: 2px;
  background: var(--win-accent);
}

.win-entry-icon {
  margin-top: 2px;
}
.win-entry-main {
  flex: 1;
  min-width: 0;
}
.win-entry-row {
  display: flex;
  align-items: baseline;
  gap: 8px;
}
.win-entry-title {
  flex: 1;
  font-size: 14px;
  line-height: 19px;
  font-weight: 600;
  color: var(--win-text);
  overflow-wrap: anywhere;
}
.win-entry-time {
  font-size: 12px;
  color: var(--win-text-3);
  white-space: nowrap;
}
.win-entry-close {
  visibility: hidden;
  flex: none;
  align-self: center;
}
.win-entry:hover .win-entry-close {
  visibility: visible;
}
.win-entry-body {
  margin: 2px 0 0;
  font-size: 13px;
  line-height: 18px;
  color: var(--win-text-2);
  overflow-wrap: anywhere;
  white-space: pre-line;
}

.win-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  flex: none;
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
.win-icon-btn svg {
  transition: transform 200ms var(--win-ease-enter);
}
</style>
