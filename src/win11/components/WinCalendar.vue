<script setup lang="ts">
/**
 * Windows 11 通知中心底部的日历：公历月视图 + 今天 accent 圆 + 上/下月切换。
 * 周一开始（中文 Windows 默认）。农历/日程不在本期范围（规格书 7.5）。
 */
import { computed, ref } from "vue";
import { ChevronLeft, ChevronRight } from "lucide-vue-next";

const today = new Date();
const viewYear = ref(today.getFullYear());
const viewMonth = ref(today.getMonth()); // 0-based

const MONTHS = ["一月", "二月", "三月", "四月", "五月", "六月", "七月", "八月", "九月", "十月", "十一月", "十二月"];
/** 周一开头。 */
const WEEKDAYS = ["一", "二", "三", "四", "五", "六", "日"];

interface DayCell {
  year: number;
  month: number;
  day: number;
  outside: boolean;
  isToday: boolean;
}

const cells = computed<DayCell[]>(() => {
  const year = viewYear.value;
  const month = viewMonth.value;
  const first = new Date(year, month, 1);
  // 周一为第 0 列：getDay() 周日=0 → (getDay()+6)%7。
  const lead = (first.getDay() + 6) % 7;
  const daysInMonth = new Date(year, month + 1, 0).getDate();
  const out: DayCell[] = [];
  const push = (y: number, m: number, d: number, outside: boolean) => {
    out.push({
      year: y,
      month: m,
      day: d,
      outside,
      isToday:
        y === today.getFullYear() && m === today.getMonth() && d === today.getDate(),
    });
  };
  // 上月尾格。
  const daysPrev = new Date(year, month, 0).getDate();
  for (let i = lead - 1; i >= 0; i -= 1) push(year, month - 1, daysPrev - i, true);
  for (let d = 1; d <= daysInMonth; d += 1) push(year, month, d, false);
  // 补满 6 行。
  for (let d = 1; out.length < 42; d += 1) push(year, month + 1, d, true);
  return out;
});

function shift(delta: number) {
  const next = new Date(viewYear.value, viewMonth.value + delta, 1);
  viewYear.value = next.getFullYear();
  viewMonth.value = next.getMonth();
}
</script>

<template>
  <section class="win-calendar">
    <header class="win-cal-head">
      <button class="win-icon-btn" title="上个月" @click="shift(-1)">
        <ChevronLeft :size="14" />
      </button>
      <span class="win-cal-title">{{ MONTHS[viewMonth] }} {{ viewYear }}</span>
      <button class="win-icon-btn" title="下个月" @click="shift(1)">
        <ChevronRight :size="14" />
      </button>
    </header>
    <div class="win-cal-week">
      <span v-for="w in WEEKDAYS" :key="w" class="win-cal-weekday">{{ w }}</span>
    </div>
    <div class="win-cal-grid">
      <button
        v-for="(cell, i) in cells"
        :key="i"
        class="win-cal-day"
        :class="{ outside: cell.outside, today: cell.isToday }"
        :title="cell.isToday ? '今天' : undefined"
      >
        {{ cell.day }}
      </button>
    </div>
  </section>
</template>

<style scoped>
.win-calendar {
  padding: 10px 6px 6px;
  border-top: 1px solid var(--win-divider);
  margin-top: 4px;
}

.win-cal-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 6px;
}
.win-cal-title {
  font-size: 14px;
  font-weight: 600;
  color: var(--win-text);
}
.win-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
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

.win-cal-week,
.win-cal-grid {
  display: grid;
  grid-template-columns: repeat(7, 1fr);
  row-gap: 2px;
}
.win-cal-weekday {
  text-align: center;
  font-size: 12px;
  color: var(--win-text-2);
  padding: 4px 0;
}

.win-cal-day {
  position: relative;
  width: 36px;
  height: 36px;
  margin: 0 auto;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: var(--win-text);
  font-family: inherit;
  font-size: 13px;
  cursor: default;
}
.win-cal-day.outside {
  color: var(--win-text-3);
}
.win-cal-day:not(.outside):hover {
  background: var(--win-card-hover);
}
.win-cal-day.today {
  background: var(--win-accent);
  color: #fff;
  font-weight: 600;
}
.win-cal-day.today:hover {
  background: var(--win-accent-hover);
}
</style>
