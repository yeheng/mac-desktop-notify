/**
 * 通知中心状态store。
 *
 * Rust 侧 manager.rs 是唯一真源（对应 Swift NotificationManager）：栈成员、
 * 展开态、dwell 计时、已读/退役都在 Rust。本 store 只做两件事：
 *   1. 镜像 `toast://state` 事件；
 *   2. 把交互意图转发成 Tauri 命令。
 *
 * 退出动画不在这里：卡片离开 DOM 由 Vue TransitionGroup 的 leave 钩子承担
 * （对应 Swift `animateMembership(removal:)` 的 removal transition），
 * 原生材质面在整段退场期间由 useFrameReporter 持续上报。
 */
import { reactive } from "vue";
import { listen } from "@tauri-apps/api/event";
import { invokeQuiet, invokeSafe } from "@/lib/invoke";
import type {
  NotificationAction,
  Presentation,
  SurfaceFrame,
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

interface StoreState {
  presentations: Presentation[];
  stackExpanded: boolean;
  settings: ToastSettings;
  unreadCount: number;
  silenced: boolean;
  maxStackHeight: number;
}

const state = reactive<StoreState>({
  presentations: [],
  stackExpanded: false,
  settings: { ...DEFAULT_SETTINGS },
  unreadCount: 0,
  silenced: false,
  maxStackHeight: 540,
});

/** 拖拽中的实时偏移（退场时从当前偏移续滑，对应 Swift withAnimation(exit)）。 */
const dragOffsets = new Map<string, number>();

/** 层叠态：未展开且多于一张。单张既非层叠也非展开（ToastStackView.piled）。 */
export function computePiled(): boolean {
  return !state.stackExpanded && state.presentations.length > 1;
}

function applyState(next: ToastState) {
  state.presentations = next.presentations;
  state.stackExpanded = next.stackExpanded;
  state.settings = next.settings;
  state.unreadCount = next.unreadCount;
  state.silenced = next.silenced;
  state.maxStackHeight = next.maxStackHeight;
}

let unlisten: (() => void) | null = null;

export async function initStore() {
  if (unlisten) return;
  unlisten = await listen<ToastState>("toast://state", (event) => {
    applyState(event.payload);
  });
  // 再拉一次快照兜底（事件流会覆盖它）。失败时保持默认值——事件会补上。
  const res = await invokeQuiet<ToastState>("get_state");
  if (res.ok) applyState(res.value);
}

export const toastStore = {
  state,
  computePiled,

  /** 层叠态下整块可见的卡片（Swift visibleCards：层叠只渲染最新一张）。 */
  visibleCards(): Presentation[] {
    return computePiled() ? state.presentations.slice(-1) : state.presentations;
  },

  /** 层叠时排在前排后面的卡片数（Swift behindCount）。 */
  behindCount(): number {
    return Math.max(0, state.presentations.length - 1);
  },

  setDragOffset(id: string, offset: number) {
    dragOffsets.set(id, offset);
  },
  dragOffset(id: string): number {
    return dragOffsets.get(id) ?? 0;
  },
  clearDragOffset(id: string) {
    dragOffsets.delete(id);
  },

  // ---- 交互意图 → Rust ----------------------------------------------------

  tap(id: string) {
    void invokeSafe("tap_card", { id }, "标记已读失败");
  },
  close(id: string) {
    void invokeSafe("close_card", { id }, "关闭通知失败");
  },
  hover(id: string, hovering: boolean) {
    // 高频路径：只记日志，不推通知（鼠标来回移动就能刷满通知）。
    void invokeQuiet("set_hovering", { id, hovering });
  },
  setStackExpanded(expanded: boolean) {
    void invokeSafe("set_stack_expanded", { expanded }, "展开/收起失败");
  },
  performAction(cardId: string, action: NotificationAction, comment?: string) {
    void invokeSafe(
      "perform_action",
      { cardId, action, comment: comment ?? null },
      "动作执行失败",
    );
  },
  dragDismiss(id: string) {
    void invokeSafe("drag_dismiss", { id }, "滑走失败");
  },
  haptic(kind: string) {
    if (state.settings.hapticsEnabled) void invokeQuiet("haptic", { kind });
  },
  remindLater(id: string, seconds: number) {
    void invokeSafe("remind_later", { id, seconds }, "稍后提醒失败");
  },

  // ---- 演示 / 静默 --------------------------------------------------------

  pushDemo() {
    void invokeSafe("push_demo", undefined, "演示推送失败");
  },
  clearAll() {
    void invokeSafe("clear_all", undefined, "清空消息失败");
  },
  silence(minutes = 60) {
    void invokeSafe("silence", { minutes }, "静默设置失败");
  },
  resumeSilence() {
    void invokeSafe("resume_silence", undefined, "取消静默失败");
  },

  // ---- 原生材质面同步 ------------------------------------------------------

  /**
   * 上报原生材质面的几何。
   *
   * **空数组 = 「把全部原生面清掉」**，不是「没东西可发」——它是唯一的
   * 拆除信号。曾经这里有一句 `if (frames.length === 0) return;` 把空数组
   * 当噪声吞掉：Rust 于是永远收不到拆除信号，原生面泄漏，LAST_FRAMES
   * 留着旧矩形，点击穿透继续按已经消失的卡片判定命中。
   */
  reportFrames(frames: SurfaceFrame[]) {
    // 每帧路径：只记日志。
    void invokeQuiet("report_frames", { frames });
  },
  reportContentHeight(height: number) {
    void invokeQuiet("report_content_height", { height });
  },
  borrowKey() {
    void invokeSafe("borrow_key", undefined, "无法获取键盘输入焦点");
  },
  releaseKey() {
    void invokeQuiet("release_key");
  },
  openUrl(url: string) {
    void invokeSafe("open_url", { url }, "打开链接失败");
  },
};
