/**
 * dwell 倒计时进度条的前端位插值。
 *
 * 权威寿命在 Rust（dwell.rs / stack.rs）：每次 `toast://state` 广播带上
 * `dwellTotal` / `dwellRemaining` / `dwellHeld`。这里只做*视觉*——以最后
 * 一次广播为基准，在本地位插值出平滑余量；收到 hold 就冻住，不必每秒问
 * 后端。倒计时归零后卡片随即被 Rust 退役（广播把它移出 presentations）。
 *
 * 对应 Swift：倒计时条由呈现层按剩余预算绘制，暂停（hover/动作/压制）
 * 时同一份剩余量被冻结——与后端 pauseDwell 语义一致。
 */
import { computed, onScopeDispose, ref, toValue, watch } from "vue";
import type { MaybeRefOrGetter } from "vue";
import type { Presentation } from "@/types";

export function useDwellProgress(
  presentation: MaybeRefOrGetter<Presentation>,
  reduceMotion: MaybeRefOrGetter<boolean> = false,
) {
  /** 最后一次广播的基准：总量、剩余、是否 hold、对齐时刻。 */
  const sync = ref<{ total: number; remaining: number; held: boolean; at: number } | null>(null);

  // 每次广播刷新基准。Rust 的 dwell_remaining 在每次广播时按 deadline
  // 重算，所以**每次广播都该重新锚定**（新基准就是最新的真值）。
  // 注释曾经写着「只有这三个原语变化才重设 at」——那是一条实现并不遵守
  // 的不变量，而遵守它反而是错的：漏掉一次重锚会让进度条与后端真值
  // 漂移。诚实的第一条：这里就是每次广播都锚一次。
  watch(
    () => {
      const p = toValue(presentation);
      return [p.dwellRemaining, p.dwellTotal, p.dwellHeld] as const;
    },
    () => {
      const p = toValue(presentation);
      const total = p.dwellTotal;
      const remaining = p.dwellRemaining;
      if (total == null || remaining == null || total <= 0) {
        sync.value = null;
        return;
      }
      sync.value = { total, remaining, held: p.dwellHeld === true, at: Date.now() };
    },
    { immediate: true },
  );

  const held = computed(() => sync.value?.held ?? false);
  const reduce = computed(() => toValue(reduceMotion) === true);
  // 只有真正在跑（有倒计时、未 hold、未减弱动效）时才推进时钟。
  const counting = computed(() => sync.value !== null && !held.value && !reduce.value);

  const now = ref(Date.now());
  let raf = 0;
  const stop = () => {
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
  };
  const loop = () => {
    now.value = Date.now();
    raf = requestAnimationFrame(loop);
  };
  watch(
    counting,
    (on) => {
      stop();
      if (on) {
        now.value = Date.now();
        raf = requestAnimationFrame(loop);
      }
    },
    { immediate: true },
  );
  onScopeDispose(stop);

  /** 0…1 的剩余比例；无倒计时或减弱动效 → null（不渲染条）。 */
  const progress = computed<number | null>(() => {
    const s = sync.value;
    if (!s || reduce.value) return null;
    let left = s.remaining;
    if (!s.held) {
      left = Math.max(0, s.remaining - (now.value - s.at) / 1000);
    }
    return s.total > 0 ? Math.min(1, left / s.total) : 0;
  });

  return { progress, held };
}
