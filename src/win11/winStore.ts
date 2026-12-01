/**
 * Windows 复刻壳 store：面板状态机 + 历史 + 窗口几何自驱。
 *
 * 通知真源仍是 Rust（`toast://state` 广播），这里只镜像；与 macOS 侧
 * `stores/notifications.ts` 的差别是：本窗口要自己决定显隐与摆放——
 * 窗口 = 内容 bounding box，无内容即隐藏，天然不挡鼠标，不需要
 * platform.rs 的 hit-test 穿透。几何余量（GEOM_PAD）留给进场动画，
 * 内容贴窗口底缘，位移动画在窗口内完成不被裁剪。
 */
import { reactive, computed } from "vue";
import { listen } from "@tauri-apps/api/event";
import { LogicalPosition, LogicalSize } from "@tauri-apps/api/dpi";
import { currentMonitor } from "@tauri-apps/api/window";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { invokeQuiet, invokeSafe } from "@/lib/invoke";
import { toastStore } from "@/stores/notifications";
import type { HistoryItem, Presentation, ToastState } from "@/types";

/** 窗口顶部动画余量：toast 进场 24px、面板进场 8px 都在其中。 */
const GEOM_PAD = 32;
/** 壳宽度（规格书：378px）。 */
const SHELL_WIDTH = 378;
/** 面板/toast 与屏幕工作区边缘的距离。 */
const SCREEN_MARGIN = 8;

type Mode = "hidden" | "toast" | "center";

const state = reactive({
  panelOpen: false,
  history: [] as HistoryItem[],
  readIds: new Set<string>(),
  /** 面板内容高（组件 ResizeObserver 上报，含进场余量的真实 DOM 高）。 */
  panelHeight: 0,
  /** toast 堆栈内容高。 */
  stackHeight: 0,
});

const mode = computed<Mode>(() => {
  if (state.panelOpen) return "center";
  // 皮肤门控（互斥不变量的前端执行点）：macOS 皮肤下本窗不参与 toast
  // 上屏。没有这行，静态声明的本窗会随 toast://state 广播自我 show，
  // 与 macOS 卡片双弹——Rust 管 toast 窗的显隐，这里管本窗的。
  if (toastStore.state.settings.skin !== "windows") return "hidden";
  return toastStore.state.presentations.length > 0 ? "toast" : "hidden";
});

/** 组件层的便捷入口：presentations/settings 在 macOS 侧 store 上。 */
const presentations = computed(() => toastStore.state.presentations);
const settings = computed(() => toastStore.state.settings);

async function refreshHistory() {
  const res = await invokeQuiet<{ items: HistoryItem[]; readIds: string[]; unreadCount: number }>(
    "get_history",
  );
  if (res.ok) {
    state.history = res.value.items;
    state.readIds = new Set(res.value.readIds);
  }
}

function applyState(next: ToastState) {
  toastStore.state.presentations = next.presentations;
  toastStore.state.settings = next.settings;
  toastStore.state.silenced = next.silenced;
  toastStore.state.unreadCount = next.unreadCount;
}

/** 有卡片退役（id 消失）= 落进历史：刷新历史镜像（Windows 语义：超时进中心）。
 *  按 id 集合 diff 而不是比长度——「一退一进」的等长替换也必须触发刷新。 */
function diffPresentations(next: Presentation[], prev: Presentation[]) {
  if (prev.length === 0) return;
  const nextIds = new Set(next.map((p) => p.id));
  if (prev.some((p) => !nextIds.has(p.id))) void refreshHistory();
}

let unlisten: (() => void) | null = null;
let prevPresentations: Presentation[] = [];
/** 面板是否真正拿到过键盘焦点（焦点仲裁，见 onFocusChanged）。 */
let panelHadFocus = false;

export async function initStore() {
  if (unlisten) return;
  const win = getCurrentWebviewWindow();

  unlisten = await listen<ToastState>("toast://state", (event) => {
    diffPresentations(event.payload.presentations, prevPresentations);
    prevPresentations = event.payload.presentations;
    applyState(event.payload);
    void scheduleGeometry();
  });
  const res = await invokeQuiet<ToastState>("get_state");
  if (res.ok) {
    applyState(res.value);
    prevPresentations = res.value.presentations;
  }
  await refreshHistory();

  // 托盘/设置入口：`wincenter://toggle` 开/关面板（Win+N 同款 toggle 语义，
  // 也保证焦点拿不到时永远有第二条关闭路径）。
  await listen("wincenter://toggle", () => {
    togglePanel();
  });

  // 首建路径：Rust 侧 hash 直达（#center）。
  if (location.hash === "#center") openPanel();

  // 点外关闭：**只有真正持有过焦点的 blur** 才收。accessory 应用的
  // setFocus 可能被系统立即夺回（面板刚开就收到一次假 blur）——若不设防，
  // 面板会在 280ms 内自开自关，看起来就是「点了没反应」。
  await win.onFocusChanged(({ payload: focused }) => {
    if (focused) {
      if (state.panelOpen) panelHadFocus = true;
      return;
    }
    if (state.panelOpen && panelHadFocus) closePanel();
  });
  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && state.panelOpen) closePanel();
  });

  void scheduleGeometry();
}

export function openPanel() {
  panelHadFocus = false;
  state.panelOpen = true;
  void refreshHistory().then(() => scheduleGeometry());
}

export function closePanel() {
  panelHadFocus = false;
  state.panelOpen = false;
  void scheduleGeometry();
}

export function togglePanel() {
  if (state.panelOpen) closePanel();
  else openPanel();
}

/** 通知中心内容清除（单条/组/全部）后刷新镜像。 */
export function refreshAfterMutation() {
  void refreshHistory();
}

export function isRead(item: { id: string }): boolean {
  return state.readIds.has(item.id);
}

// ---- 几何自驱 ---------------------------------------------------------------

let hideTimer: ReturnType<typeof setTimeout> | null = null;

/**
 * 状态变化 → 直接驱动几何。**不走 rAF**：从未可见的 webview 会被 macOS
 * 挂起渲染帧（rAF/RO/定时器全停，IPC 不受影响），窗口亮不起来——rAF 调度
 * 会把上屏路径锁死在「等窗口可见」的死锁里。高频广播下 IPC 幂等，够便宜。
 */
export function scheduleGeometry() {
  void applyGeometry();
}

async function applyGeometry() {
  const win = getCurrentWebviewWindow();
  const current = mode.value;
  if (current === "hidden") {
    // 延迟隐藏：等 leave 动画（≤250ms）放完；期间新内容出现会取消。
    if (hideTimer !== null) clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      hideTimer = null;
      if (mode.value === "hidden") void getCurrentWebviewWindow().hide();
    }, 280);
    return;
  }
  if (hideTimer !== null) {
    clearTimeout(hideTimer);
    hideTimer = null;
  }
  const monitor = await currentMonitor();
  if (!monitor) {
    await win.show();
    return;
  }
  const sf = monitor.scaleFactor;
  const area = {
    x: monitor.workArea.position.x / sf,
    y: monitor.workArea.position.y / sf,
    width: monitor.workArea.size.width / sf,
    height: monitor.workArea.size.height / sf,
  };

  if (current === "center") {
    // 首帧测量未完成（高度 0）时先不上屏，等 post-flush watcher 测完再来。
    if (state.panelHeight <= 0) return;
    const height = Math.min(
      state.panelHeight + GEOM_PAD,
      area.height * 0.75,
    );
    await win.setSize(new LogicalSize(SHELL_WIDTH, height));
    await win.setPosition(
      new LogicalPosition(
        area.x + area.width - SHELL_WIDTH - SCREEN_MARGIN,
        area.y + area.height - height - SCREEN_MARGIN,
      ),
    );
    await win.show();
    // 面板需要键盘焦点（Esc 收起）：Windows 面板同样捕获输入。
    await win.setFocus();
    return;
  }

  // toast 分支：未测量先不上屏（同 center 的首帧守卫）。
  if (state.stackHeight <= 0) return;
  // 矮屏/横排屏钳制：toast 堆栈最多占工作区 90%（面板分支是 75%，同思路）。
  const height = Math.min(state.stackHeight + GEOM_PAD, area.height * 0.9);
  await win.setSize(new LogicalSize(SHELL_WIDTH, Math.max(height, 1)));
  await win.setPosition(
    new LogicalPosition(
      area.x + area.width - SHELL_WIDTH - SCREEN_MARGIN,
      area.y + area.height - height - SCREEN_MARGIN,
    ),
  );
  await win.show();
}

// ---- 时间文案（Win11 中文格式：同日 HH:MM；昨日「昨天」；更早 M月D日） ----

export function winTimestamp(ts: number): string {
  const date = new Date(ts * 1000);
  const now = new Date();
  const hm = `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
  const sameDay = date.toDateString() === now.toDateString();
  if (sameDay) return hm;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (date.toDateString() === yesterday.toDateString()) return `昨天 ${hm}`;
  return `${date.getMonth() + 1}月${date.getDate()}日 ${hm}`;
}

export const winStore = {
  state,
  mode,
  presentations,
  settings,
  scheduleGeometry,
  openPanel,
  closePanel,
  togglePanel,
  refreshAfterMutation,
  isRead,
  // 交互命令直接复用 macOS 侧 store（同一套 Rust 命令）。
  tap: toastStore.tap,
  close: toastStore.close,
  performAction: toastStore.performAction,
  haptic: toastStore.haptic,
  openUrl: toastStore.openUrl,
  clearAll() {
    // Windows「全部清除」= 活动栈清空 + 历史清空（双命令）。
    toastStore.clearAll();
    void invokeSafe("clear_history", undefined, "清除历史失败").then(refreshAfterMutation);
  },
  removeItem(item: { id: string; group: string | null }) {
    // 活动卡走 close_card（退役进历史），历史条走 delete_history。双发的
    // 安全依赖同队列顺序：两条命令都进 stack.rs 单 actor 事件队列，Close
    // 先执行（若入历史），Delete 随后删除，终态干净——顺序换了就会复现。
    toastStore.close(item.id);
    void invokeSafe("delete_history", { id: item.id }, "删除失败").then(refreshAfterMutation);
  },
  markRead(id: string) {
    void invokeSafe("mark_history_read", { id }, "标记已读失败").then(refreshAfterMutation);
  },
};
