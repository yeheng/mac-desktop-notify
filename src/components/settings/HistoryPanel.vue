<script setup lang="ts">
/**
 * 历史页（Swift HistoryView）：列表浏览、搜索标题/正文/标签、全部/未读/紧急
 * 筛选、手风琴展开（展开即已读，正文 + 动作按钮）、逐条已读/删除、删除 4 秒
 * 可撤销（窗口内合并）、全部已读、清除历史（需确认）。内嵌于设置窗。
 *
 * 对齐 Swift 的两条交互语义：
 * - 未读筛选下，本会话内读过的行**保留**（换筛选才消失）——读完就在指针
 *   底下消失是最坏的一种反馈（HistoryView.onMarkedRead / sessionRead）；
 * - 展开行里的动作按钮照常可用（审批/回执入口在卡片离屏后仍可达）。
 */
import { computed, ref, onBeforeUnmount, watch } from "vue";
import { settingsStore } from "@/stores/settings";
import MarkdownBody from "@/components/toast/MarkdownBody.vue";
import ActionRow from "@/components/toast/ActionRow.vue";
import { describe } from "@/lib/relativeTime";
import { Circle, Mail, MailOpen, Sparkles, Trash2, TriangleAlert, Inbox } from "lucide-vue-next";
import type { HistoryItem, NotificationAction, Urgency } from "@/types";

const query = ref("");
const filter = ref<"all" | "unread" | "critical">("all");
const expanded = ref<string | null>(null);
const readSet = computed(() => new Set(settingsStore.state.history.readIds));
/** 本会话内读过的行 id：未读筛选下继续显示，换筛选即失效（Swift 同款）。 */
const sessionRead = ref<Set<string>>(new Set());
watch(filter, () => (sessionRead.value = new Set()));

/** 撤销栈：4 秒窗口内的连续删除合并成一条撤销（Swift 同款）。 */
const undo = ref<{ items: { item: HistoryItem; read: boolean }[] } | null>(null);
let undoTimer = 0;
onBeforeUnmount(() => window.clearTimeout(undoTimer));

const filtered = computed(() =>
  settingsStore.state.history.items.filter((it) => {
    if (filter.value === "unread" && readSet.value.has(it.id) && !sessionRead.value.has(it.id)) {
      return false;
    }
    if (filter.value === "critical" && it.urgency !== "critical") return false;
    const q = query.value.trim().toLowerCase();
    if (!q) return true;
    return `${it.title} ${it.bodyMarkdown} ${it.tags.join(" ")}`.toLowerCase().includes(q);
  }),
);

const isRead = (it: HistoryItem) => readSet.value.has(it.id);
const isLive = (it: HistoryItem) => settingsStore.state.liveIds.includes(it.id);

const urgencyIcon = {
  low: Circle,
  normal: Sparkles,
  critical: TriangleAlert,
} as const;
const urgencyLabel: Record<Urgency, string> = {
  low: "低紧急度",
  normal: "普通紧急度",
  critical: "紧急",
};

function toggleExpand(it: HistoryItem) {
  expanded.value = expanded.value === it.id ? null : it.id;
  if (!isRead(it)) markRead(it);
}

function markRead(it: HistoryItem) {
  void settingsStore.markRead(it.id);
  sessionRead.value = new Set(sessionRead.value).add(it.id);
}

function toggleRead(it: HistoryItem) {
  if (isRead(it)) {
    sessionRead.value = new Set([...sessionRead.value].filter((x) => x !== it.id));
    void settingsStore.markUnread(it.id);
  } else {
    markRead(it);
  }
}

async function onDelete(it: HistoryItem) {
  const read = isRead(it);
  if (expanded.value === it.id) expanded.value = null;
  // 删除没真的发生，就**不要**给一个假的「撤销」——用户点了撤销会发现
  // 什么都没变，那比不提供撤销更让人困惑。
  if (!(await settingsStore.deleteItem(it.id))) return;
  if (undo.value) {
    undo.value.items.push({ item: it, read });
  } else {
    undo.value = { items: [{ item: it, read }] };
  }
  window.clearTimeout(undoTimer);
  undoTimer = window.setTimeout(() => (undo.value = null), 4000);
}

function onUndo() {
  if (!undo.value) return;
  for (const { item, read } of undo.value.items) {
    void settingsStore.restore(item, read);
  }
  window.clearTimeout(undoTimer);
  undo.value = null;
}

function resetFilters() {
  query.value = "";
  filter.value = "all";
}

async function onClear() {
  if (window.confirm("清除全部历史？此操作不可撤销。")) {
    await settingsStore.clearHistory();
  }
}

function performHistoryAction(cardId: string, action: NotificationAction, comment?: string) {
  void settingsStore.performAction(cardId, action, comment);
}
</script>

<template>
  <div class="history">
    <div class="history-toolbar">
      <input v-model="query" class="his-search" type="search" placeholder="搜索标题或正文" />
      <select v-model="filter" class="his-filter" aria-label="筛选">
        <option value="all">全部</option>
        <option value="unread">未读</option>
        <option value="critical">紧急</option>
      </select>
    </div>

    <div class="history-meta">
      <span class="his-unread-count">未读 {{ settingsStore.state.history.unreadCount }}</span>
      <span class="his-actions">
        <button :disabled="settingsStore.state.history.unreadCount === 0" @click="settingsStore.markAllRead()">全部已读</button>
        <button :disabled="settingsStore.state.history.items.length === 0" @click="onClear">清除历史…</button>
      </span>
    </div>

    <div v-if="settingsStore.state.historyError" class="his-empty his-error">
      历史加载失败：{{ settingsStore.state.historyError }}
    </div>
    <div v-else-if="settingsStore.state.history.items.length === 0" class="his-empty">
      <Inbox :size="28" :stroke-width="1.5" class="his-empty-icon" />
      <span>暂无历史消息</span>
    </div>
    <div v-else-if="filtered.length === 0" class="his-empty">
      <span>没有匹配的消息</span>
      <button class="his-show-all" @click="resetFilters">显示全部消息</button>
    </div>

    <ul v-else class="his-list">
      <li v-for="it in filtered" :key="it.id" :data-expanded="expanded === it.id">
        <div class="his-row" @click="toggleExpand(it)">
          <span class="his-urgency" :data-urgency="it.urgency" :title="urgencyLabel[it.urgency]">
            <component :is="urgencyIcon[it.urgency]" :size="12" :stroke-width="2.5" />
          </span>
          <span class="his-title">{{ it.title || "（无标题）" }}</span>
          <span v-if="it.occurrences > 1" class="his-occ" :title="`该分组累计推送 ${it.occurrences} 次`">×{{ it.occurrences }}</span>
          <span class="his-badge" :data-status="isLive(it) ? 'current' : isRead(it) ? 'past' : 'unread'">
            {{ isLive(it) ? "正在显示" : isRead(it) ? "历史" : "未读" }}
          </span>
          <span class="his-time">{{ describe(it.timestamp * 1000, Date.now()) }}</span>
          <button
            class="his-icon-btn"
            :title="isRead(it) ? '标为未读' : '标为已读'"
            :aria-label="isRead(it) ? '标为未读' : '标为已读'"
            @click.stop="toggleRead(it)"
          >
            <MailOpen v-if="!isRead(it)" :size="13" :stroke-width="1.8" />
            <Mail v-else :size="13" :stroke-width="1.8" />
          </button>
          <button class="his-icon-btn" title="删除这条消息" aria-label="删除这条消息" @click.stop="onDelete(it)">
            <Trash2 :size="13" :stroke-width="1.8" />
          </button>
        </div>
        <div v-if="expanded === it.id" class="his-body">
          <MarkdownBody :body-markdown="it.bodyMarkdown" :font-size="settingsStore.state.settings.contentFontSize" />
          <ActionRow
            v-if="it.actions.length"
            class="his-actions-row"
            :card-id="it.id"
            :actions="it.actions"
            :performer="performHistoryAction"
            :borrow-keys="false"
          />
        </div>
      </li>
    </ul>

    <transition name="undo">
      <div v-if="undo" class="his-undo">
        <template v-if="undo.items.length === 1">
          已删除「{{ undo.items[0].item.title || "消息" }}」
        </template>
        <template v-else>已删除 {{ undo.items.length }} 条消息</template>
        <button @click="onUndo">撤销</button>
      </div>
    </transition>
  </div>
</template>

<style scoped>
.history { display: flex; flex-direction: column; gap: 12px; min-width: 460px; min-height: 300px; }
.history-toolbar { display: flex; gap: 8px; }
.his-search { flex: 1; padding: 5px 10px; border: 1px solid var(--border); border-radius: 8px; background: transparent; color: inherit; font-size: 13px; }
.his-filter { width: 95px; padding: 4px 8px; border: 1px solid var(--border); border-radius: 8px; background: transparent; color: inherit; font-size: 12px; }
.his-filter option { color: initial; background: var(--popover); }
.history-meta { display: flex; justify-content: space-between; align-items: center; }
.his-unread-count { font-size: 11px; font-weight: 500; color: var(--muted-foreground); }
.his-actions { display: flex; gap: 6px; }
.his-actions button, .his-show-all { padding: 4px 10px; font-size: 12px; border: 1px solid var(--border); border-radius: 8px; background: transparent; color: inherit; cursor: pointer; }
.his-actions button:disabled { opacity: 0.4; cursor: default; }
.his-empty { display: flex; flex-direction: column; align-items: center; gap: 8px; padding: 32px 24px; color: var(--muted-foreground); font-size: 13px; }
.his-empty-icon { opacity: 0.5; }
.his-error { color: var(--destructive, #d9534f); }

.his-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 2px; }
.his-list li { border-radius: 8px; overflow: hidden; }
/* Swift HistoryRow：行常驻 primary 0.05，悬停 0.09（不是未读染色）。 */
.his-row {
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 8px 10px;
  cursor: pointer;
  border-radius: 8px;
  background: color-mix(in srgb, var(--primary) 5%, transparent);
  transition: background-color 0.12s ease-in-out;
}
.his-row:hover { background: color-mix(in srgb, var(--primary) 9%, transparent); }
.his-urgency { display: flex; width: 16px; height: 16px; align-items: center; justify-content: center; flex: 0 0 auto; }
.his-urgency[data-urgency="low"] { color: var(--muted-foreground); }
.his-urgency[data-urgency="normal"] { color: var(--toast-accent, #007aff); }
.his-urgency[data-urgency="critical"] { color: var(--toast-level-error, #df6e7b); }
.his-title { flex: 0 1 auto; min-width: 0; font-size: 12px; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.his-occ { font-size: 10px; font-weight: 600; color: var(--muted-foreground); font-variant-numeric: tabular-nums; }
.his-badge {
  font-size: 9px;
  font-weight: 600;
  padding: 2px 6px;
  border-radius: 999px;
  flex: 0 0 auto;
}
.his-badge[data-status="current"] { color: #34c759; background: color-mix(in srgb, #34c759 15%, transparent); }
.his-badge[data-status="unread"] { color: var(--toast-accent, #007aff); background: color-mix(in srgb, var(--toast-accent, #007aff) 15%, transparent); }
.his-badge[data-status="past"] { color: var(--muted-foreground); background: color-mix(in srgb, var(--muted-foreground) 15%, transparent); }
.his-time { margin-left: auto; font-size: 10px; font-weight: 500; color: var(--muted-foreground); white-space: nowrap; }
.his-icon-btn {
  border: 0;
  background: transparent;
  color: var(--muted-foreground);
  cursor: pointer;
  padding: 3px;
  display: flex;
  border-radius: 6px;
  flex: 0 0 auto;
}
.his-icon-btn:hover { background: color-mix(in srgb, var(--primary) 10%, transparent); color: var(--foreground); }
.his-body { padding: 4px 12px 12px; display: flex; flex-direction: column; gap: 10px; }
.his-actions-row { padding-left: 25px; }

.his-undo { position: fixed; bottom: 16px; left: 50%; transform: translateX(-50%); display: flex; gap: 12px; align-items: center; padding: 8px 14px; border-radius: 10px; background: var(--popover); border: 1px solid var(--border); box-shadow: 0 6px 20px rgba(0,0,0,0.2); font-size: 12px; font-weight: 500; }
.his-undo button { color: var(--primary); background: transparent; border: 0; cursor: pointer; font-weight: 600; }
.undo-enter-active, .undo-leave-active { transition: opacity 0.2s, transform 0.2s; }
.undo-enter-from, .undo-leave-to { opacity: 0; transform: translateX(-50%) translateY(8px); }
</style>
