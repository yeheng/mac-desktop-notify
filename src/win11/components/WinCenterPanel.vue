<script setup lang="ts">
/**
 * Windows 11 通知中心面板：头部（通知 + 全部清除）→ 按应用分组列表 →
 * 日历。内容 = 活动 presentations ∪ 历史（id 去重，活动在前）——
 * Windows 语义：面板打开时 toast"转移"进面板，同一条不重复出现。
 */
import { computed } from "vue";
import WinCalendar from "./WinCalendar.vue";
import WinNotifGroup from "./WinNotifGroup.vue";
import type { WinGroup, WinNotif } from "../lib/types";
import { winStore } from "../winStore";

const groups = computed<WinGroup[]>(() => {
  const live = winStore.presentations.value;
  const liveIds = new Set(live.map((p) => p.id));
  const readIds = winStore.state.readIds;
  const merged: WinNotif[] = [
    ...live.map((n) => ({ ...n, live: true })),
    ...winStore.state.history
      .filter((h) => !liveIds.has(h.id))
      .map((n) => ({ ...n, live: false })),
  ].map((n) => ({ ...n, read: n.read || readIds.has(n.id) }));

  const map = new Map<string, WinNotif[]>();
  for (const item of merged) {
    const key = item.group?.trim().toLowerCase() || "";
    const list = map.get(key);
    if (list) list.push(item);
    else map.set(key, [item]);
  }
  const out: WinGroup[] = [];
  for (const [key, items] of map) {
    items.sort((a, b) => b.timestamp - a.timestamp);
    out.push({ key, items });
  }
  out.sort((a, b) => b.items[0].timestamp - a.items[0].timestamp);
  return out;
});

function clearAll() {
  winStore.clearAll();
}
</script>

<template>
  <section class="win-panel win-surface">
    <header class="win-panel-head">
      <h1 class="win-panel-title">通知</h1>
      <button v-if="groups.length" class="win-clear-btn" @click="clearAll">
        全部清除
      </button>
    </header>

    <div v-if="groups.length" class="win-panel-list">
      <WinNotifGroup v-for="group in groups" :key="group.key" :group="group" />
    </div>
    <p v-else class="win-empty">无新通知</p>

    <WinCalendar />
  </section>
</template>

<style scoped>
.win-panel {
  display: flex;
  flex-direction: column;
  max-height: calc(100% - 32px); /* GEOM_PAD 之外的窗口预算 */
  overflow-y: auto;
  padding: var(--win-card-pad) 4px 6px;
}

.win-panel-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 var(--win-card-pad) 8px;
}
.win-panel-title {
  margin: 0;
  font-size: 16px;
  line-height: 22px;
  font-weight: 600;
  color: var(--win-text);
}
.win-clear-btn {
  border: 0;
  background: transparent;
  padding: 4px 8px;
  border-radius: var(--win-radius-sm);
  font-family: inherit;
  font-size: 13px;
  color: var(--win-accent);
  cursor: pointer;
}
.win-clear-btn:hover {
  color: var(--win-accent-hover);
  background: var(--win-card-hover);
}

.win-panel-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 0 4px;
}

.win-empty {
  margin: 24px 0;
  text-align: center;
  font-size: 14px;
  color: var(--win-text-2);
}
</style>
