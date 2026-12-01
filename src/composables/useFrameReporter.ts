/**
 * 原生材质面同步（对应 Swift MaterialBackground 的逐卡片 NSVisualEffectView）。
 *
 * 窗口是透明的：卡片背面是 Rust 侧逐面维护的 NSVisualEffectView，DOM 只画
 * 文字、描边与铬件。因此卡片几何每帧都要送到 Rust（platform.rs），否则
 * 原生玻璃会停在旧位置——CSS transform 造成的偏移也必须算进去，
 * `getBoundingClientRect()` 返回的已是变换后的矩形。
 *
 * 顺序即 z 序：querySelectorAll 的文档序 = Swift 里子视图的添加序，
 * 后上报的面压在先上报的面上（卡片 → 关闭圆盘）。
 *
 * 协议的一条硬约定：**空数组 = 「把全部原生面清掉」**，不是「没东西可发」。
 * store 曾把空数组当噪声吞掉，于是 Rust 永远收不到拆除信号——原生面泄漏，
 * 而且 LAST_FRAMES 留着旧矩形，点击穿透继续按已经消失的卡片判定命中。
 */
import { onScopeDispose, watch, type Ref } from "vue";
import { toastStore } from "@/stores/notifications";
import { deckScale } from "@/lib/motion";
import type { SurfaceFrame } from "@/types";

const CARD_RADIUS = 16;
const CLOSE_RADIUS = 11;

function readFrames(container: HTMLElement): SurfaceFrame[] {
  const frames: SurfaceFrame[] = [];
  for (const element of Array.from(container.querySelectorAll<HTMLElement>("[data-surface]"))) {
    const kind = element.dataset.surface;
    const rect = element.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    const style = getComputedStyle(element);
    const alpha = Number(style.opacity || "1");
    // 刻意**不**跳过 alpha≈0 的面：退场时卡片的 opacity 被过渡到 0，
    // 玻璃必须跟着一起淡掉。把它从列表里剔掉 = 文字在空气里淡出。
    // 淡出本身是 Rust 的事（它按 alpha 设 NSVisualEffectView 的 alphaValue）。
    if (kind === "edge") {
      const depth = Number(element.dataset.depth || "1");
      frames.push({
        id: `edge-${depth}`,
        x: rect.left,
        y: rect.top,
        width: rect.width,
        height: rect.height,
        alpha: depth === 1 ? 0.75 : 0.5,
        radius: CARD_RADIUS * deckScale(depth),
        topOnly: true,
      });
    } else if (kind === "close") {
      const cardId = element.dataset.cardId;
      if (!cardId) continue;
      frames.push({
        id: `close-${cardId}`,
        x: rect.left,
        y: rect.top,
        width: rect.width,
        height: rect.height,
        alpha,
        radius: CLOSE_RADIUS,
        topOnly: false,
      });
    } else if (kind === "card") {
      const cardId = element.dataset.cardId;
      if (!cardId) continue;
      frames.push({
        id: cardId,
        x: rect.left,
        y: rect.top,
        width: rect.width,
        height: rect.height,
        alpha,
        radius: CARD_RADIUS,
        topOnly: false,
      });
    }
  }
  return frames;
}

export function useFrameReporter(container: Ref<HTMLElement | null>) {
  let raf = 0;
  let lastFrames: SurfaceFrame[] = [];
  let lastHeight = -1;

  const changed = (next: SurfaceFrame[]): boolean => {
    if (next.length !== lastFrames.length) return true;
    for (let i = 0; i < next.length; i += 1) {
      const a = lastFrames[i];
      const b = next[i];
      if (
        a.id !== b.id ||
        Math.abs(a.x - b.x) > 0.05 ||
        Math.abs(a.y - b.y) > 0.05 ||
        Math.abs(a.width - b.width) > 0.05 ||
        Math.abs(a.height - b.height) > 0.05 ||
        Math.abs(a.alpha - b.alpha) > 0.01
      ) {
        return true;
      }
    }
    return false;
  };

  /** 量一遍并按需上报（几何 + 内容高度）。 */
  const measure = () => {
    const element = container.value;
    if (!element) return;
    const frames = readFrames(element);
    if (changed(frames)) {
      lastFrames = frames;
      toastStore.reportFrames(frames);
    }
    // 内容高度驱动窗口尺寸（Swift StackHostingView.onLayout 的对应物）。
    const height = Math.ceil(element.scrollHeight);
    if (height > 0 && Math.abs(height - lastHeight) > 0.5) {
      lastHeight = height;
      toastStore.reportContentHeight(height);
    }
  };

  const tick = () => {
    raf = 0;
    const element = container.value;
    if (!element) {
      // 容器还没挂上：继续等，别把循环停在这儿。
      raf = requestAnimationFrame(tick);
      return;
    }
    if (toastStore.state.presentations.length === 0) {
      // 空栈。但退场中的卡片还在 DOM 里（TransitionGroup 的 leave）——
      // 继续上报，让玻璃跟着文字一起淡完。
      if (element.querySelector("[data-surface]") !== null) {
        measure();
        raf = requestAnimationFrame(tick);
        return;
      }
      // DOM 里真的一个面都没有了：发「全部清掉」。空数组是协议的一部分。
      if (lastFrames.length > 0) {
        lastFrames = [];
        lastHeight = -1;
        toastStore.reportFrames([]);
      }
      // 空栈不烧 CPU：循环停住，等下一批卡片把它唤醒。
      return;
    }
    measure();
    raf = requestAnimationFrame(tick);
  };

  const start = () => {
    if (raf === 0) raf = requestAnimationFrame(tick);
  };
  const stop = () => {
    if (raf !== 0) cancelAnimationFrame(raf);
    raf = 0;
  };

  watch(
    () => toastStore.state.presentations.length,
    () => {
      // 状态跳变时立刻补一帧，不等下一个 rAF（避免首帧错位）。
      // flush:'post' —— Vue 默认的 'pre' 在 DOM patch **之前**跑，量到的
      // 是上一帧的旧几何，正是它声称要避免的错位。
      start();
      measure();
    },
    { flush: "post" },
  );

  onScopeDispose(stop);
  return { start, stop };
}
