/**
 * 设置窗 store：设置的读取/保存 + 历史页数据与操作。
 *
 * 设置窗是独立 webview（settings.html），与 toast 窗各自一份 store。这里只做
 * 两件事：把设置/历史经 Tauri 命令读写（Rust 是唯一事实源），并把历史操作
 * （已读/删除/撤销/全选/清空）转发成命令后刷新。
 */
import { reactive } from "vue";
import { listen } from "@tauri-apps/api/event";
import { invokeQuiet, invokeSafe } from "@/lib/invoke";
import type {
  HistoryData,
  HistoryItem,
  NotificationAction,
  ToastSettings,
  ToastState,
} from "@/types";

const DEFAULT_SETTINGS: ToastSettings = {
  position: "topRight",
  opacity: 1,
  motionEnter: "slide",
  motionExit: "slide",
  motionEnterMs: 420,
  motionExitMs: 260,
  motionDamping: null,
  dwellSeconds: 5,
  contentFontSize: 13,
  ageOutCriticals: true,
  quietMode: "off",
  reduceMotion: false,
  reduceTransparency: false,
  fullscreenHide: true,
  screenRecordingExclude: true,
  soundEnabled: true,
  hapticsEnabled: true,
  persistHistory: true,
  httpEnabled: true,
  httpPort: 4770,
  socketEnabled: true,
  socketPath: null,
  systemNotificationMode: "whenHidden",
  skin: "windows",
  hotkeyEnabled: true,
  autostart: false,
};

interface SettingsState {
  settings: ToastSettings;
  history: HistoryData;
  /**
   * 历史加载失败的原因。**加载失败 ≠ 历史为空**——界面必须能区分这两件事，
   * 否则用户会以为自己的消息被弄丢了。
   */
  historyError: string | null;
  /** 当前还在屏上的卡片 id（历史行的「正在显示」徽标）。 */
  liveIds: string[];
}

const state = reactive<SettingsState>({
  settings: { ...DEFAULT_SETTINGS },
  history: { items: [], readIds: [], unreadCount: 0 },
  historyError: null,
  liveIds: [],
});

export async function loadSettings() {
  const res = await invokeSafe<ToastSettings>("get_settings", undefined, "读取设置失败");
  if (res.ok) state.settings = res.value;
}

export async function saveSettings() {
  // Rust 侧对非法枚举值**报错**而不是悄悄保留旧值——这里把它变成一条
  // 看得见的诊断通知，而不是只写进控制台。
  await invokeSafe("update_settings", { settings: state.settings }, "保存设置失败");
}

export async function loadHistory() {
  // 失败**不**推诊断通知：历史页自己会把「加载失败」显示出来（见
  // HistoryPanel），再弹一条通知就是同一件事说两遍。
  const res = await invokeQuiet<HistoryData>("get_history");
  if (res.ok) {
    state.history = res.value;
    state.historyError = null;
  } else {
    state.historyError = res.error;
  }
}

export async function initSettingsStore() {
  // toast://state 是全应用广播（Rust emit 到所有 webview）：设置窗顺带
  // 记下在屏卡片 id，历史行的「正在显示」徽标靠它（Swift HistoryRow.status）。
  const res = await invokeQuiet<ToastState>("get_state");
  if (res.ok) state.liveIds = res.value.presentations.map((p) => p.id);
  void listen<ToastState>("toast://state", (event) => {
    state.liveIds = event.payload.presentations.map((p) => p.id);
  });
  await Promise.all([loadSettings(), loadHistory()]);
}

export const settingsStore = {
  state,
  DEFAULT_SETTINGS,
  loadSettings,
  saveSettings,
  loadHistory,

  async markRead(id: string): Promise<boolean> {
    const res = await invokeSafe("mark_history_read", { id }, "标记已读失败");
    await loadHistory();
    return res.ok;
  },
  async markUnread(id: string): Promise<boolean> {
    const res = await invokeSafe("mark_history_unread", { id }, "标记未读失败");
    await loadHistory();
    return res.ok;
  },
  async deleteItem(id: string): Promise<boolean> {
    const res = await invokeSafe("delete_history", { id }, "删除失败");
    await loadHistory();
    return res.ok;
  },
  async restore(item: HistoryItem, read: boolean): Promise<boolean> {
    const res = await invokeSafe("restore_history", { item, read }, "撤销失败");
    await loadHistory();
    return res.ok;
  },
  async markAllRead(): Promise<boolean> {
    const res = await invokeSafe("mark_all_read", undefined, "全部标已读失败");
    await loadHistory();
    return res.ok;
  },
  /** 历史行的动作按钮：与卡片动作同一条 Rust 路径（落回执/回调/开链）。 */
  async performAction(cardId: string, action: NotificationAction, comment?: string): Promise<void> {
    await invokeSafe(
      "perform_action",
      { cardId, action, comment: comment ?? null },
      "动作执行失败",
    );
    await loadHistory();
  },
  async clearHistory(): Promise<boolean> {
    const res = await invokeSafe("clear_history", undefined, "清空历史失败");
    await loadHistory();
    return res.ok;
  },
};
