<script setup lang="ts">
/**
 * 来源图标：Fluent 应用图标语义——方形圆角色块 + 白色图标。
 * 16px 服务 attribution 行，44px 服务面板条目。
 */
import { computed } from "vue";
import type { WinSource } from "../lib/sources";

const props = withDefaults(
  defineProps<{
    source: WinSource;
    size?: number;
  }>(),
  { size: 16 },
);

const px = computed(() => `${props.size}px`);
const radius = computed(() => `${Math.max(3, Math.round(props.size * 0.25))}px`);
const glyph = computed(() => `${Math.round(props.size * 0.62)}px`);
</script>

<template>
  <span
    class="win-source-icon"
    :style="{ width: px, height: px, borderRadius: radius, background: source.tint }"
  >
    <component :is="source.icon" :style="{ width: glyph, height: glyph }" :stroke-width="2" />
  </span>
</template>

<style scoped>
.win-source-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  color: #fff;
}
.win-source-icon > svg {
  display: block;
}
</style>
