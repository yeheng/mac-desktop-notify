/**
 * Swift `ToastMotion` 的 CSS 映射。
 *
 * Swift:
 *   slide  → spring(response: ms, dampingFraction: damping ?? 0.86)
 *   bounce → spring(response: ms, dampingFraction: damping ?? 0.68)
 *   fade/zoom → easeOut(ms)；退出一律 easeOut(ms)，none 无动画
 *   transition: slide/bounce = offset(slideVector)+opacity，
 *               fade = opacity，zoom = scale(0.92 入 / 0.95 出)+opacity
 *
 * Web 侧用 cubic-bezier 近似弹簧曲线（重度阻尼 spring ≈ easeOutQuint；
 * 欠阻尼 bounce ≈ easeOutBack 的轻微回冲），并以 transition 实现同一形状。
 * 阻尼设置（motionDamping）经 springEase 进曲线——null = 动效各自默认。
 */
import type { MotionKind, ToastPosition } from "@/types";

/** Swift `ToastPosition.slideVector(cardWidth:)`。 */
export function slideVector(position: ToastPosition, cardWidth = 346) {
  switch (position) {
    case "topRight":
    case "bottomRight":
      return { x: cardWidth + 64, y: 0 };
    case "topLeft":
    case "bottomLeft":
      return { x: -(cardWidth + 64), y: 0 };
    case "topCenter":
      return { x: 0, y: -140 };
    case "bottomCenter":
      return { x: 0, y: 140 };
  }
}

const ENTER_EASE = "cubic-bezier(0.22, 1, 0.36, 1)"; // ≈ spring(0.86)，重阻尼段共用
// spring(0.68) 的回冲近似由 springEase(bounce, null) 动态生成：
// cubic-bezier(0.34, 1.56, 0.64, 1)
const EXIT_EASE = "cubic-bezier(0.16, 1, 0.3, 1)"; // easeOut

/**
 * 弹簧阻尼 → 进场缓动曲线（Swift `spring(dampingFraction:)` 的 CSS 近似）。
 *
 * 映射：阻尼 0.86（slide 默认）→ 无回冲的 ENTER_EASE；0.68（bounce 默认）
 * → BOUNCE_EASE 的 1.56 回冲；线性内插，回冲上限 1.9（0.3 阻尼封顶）。
 * `null` 表示沿用动效各自的默认阻尼（与 Swift `damping ?? default` 同义）。
 */
export function springEase(motion: MotionKind, damping: number | null): string {
  const d = damping ?? (motion === "bounce" ? 0.68 : 0.86);
  if (d >= 0.86) return ENTER_EASE;
  const overshoot = Math.min(1.9, 1 + (0.86 - d) * 3.1);
  return `cubic-bezier(0.34, ${overshoot.toFixed(2)}, 0.64, 1)`;
}

/** 卡片入/出场的 CSS transition（transform + opacity）。退场一律 easeOut
 *  （Swift 同规格：damping 只作用于进场弹簧）。 */
export function membershipTransition(
  motion: MotionKind,
  entering: boolean,
  ms: number,
  reduceMotion: boolean,
  damping: number | null = null,
): string {
  if (motion === "none" || reduceMotion) return "none";
  const duration = `${Math.max(50, ms) / 1000}s`;
  const ease = entering
    ? motion === "bounce" || motion === "slide"
      ? springEase(motion, damping)
      : ENTER_EASE
    : EXIT_EASE;
  const props =
    motion === "fade"
      ? ["opacity"]
      : ["transform", "opacity"];
  return props.map((p) => `${p} ${duration} ${ease}`).join(", ");
}

/** 卡片静止态 → 动画起始态的 transform（进场前 / 退场后的位置）。 */
export function membershipOffsetTransform(
  motion: MotionKind,
  entering: boolean,
  position: ToastPosition,
): string {
  switch (motion) {
    case "slide":
    case "bounce": {
      const v = slideVector(position);
      return `translate3d(${v.x}px, ${v.y}px, 0)`;
    }
    case "zoom":
      return `scale(${entering ? 0.92 : 0.95})`;
    case "fade":
    case "none":
      return "none";
  }
}

/** 拖拽橡皮筋（Swift ToastCardView.dismissDrag）：90pt 内线性跟随，
 *  超出部分按 0.5 系数递增抵抗；透明度 320pt 内衰减到 0.25。 */
export function rubberBand(travelled: number): number {
  const clamped = Math.max(0, travelled);
  return clamped <= 90 ? clamped : 90 + (clamped - 90) * 0.5;
}

export const DRAG_DISMISS_TRAVELLED = 90;
export const DRAG_DISMISS_PREDICTED = 220;
export const DRAG_OPACITY_RANGE = 320;

/** Swift `dismissDrag` 的判决：travelled 或 predictedEnd 过线即滑走。 */
export function shouldDismissDrag(travelled: number, predicted: number): boolean {
  return travelled > DRAG_DISMISS_TRAVELLED || predicted > DRAG_DISMISS_PREDICTED;
}



/** 层叠边缘的每层缩放（ToastStackView.deckEdge）。 */
export const deckScale = (depth: number) => (depth === 1 ? 0.94 : 0.88);
