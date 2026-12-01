<script setup lang="ts">
/**
 * 设置窗「外观」页的实时卡片预览：与真卡共用 MarkdownBody / ProgressCapsule，
 * 只是喂一份样例数据，让材质/字号/动效改动即时可见（Swift 外观页同款）。
 */
import ProgressCapsule from "@/components/toast/ProgressCapsule.vue";
import MarkdownBody from "@/components/toast/MarkdownBody.vue";
import type { ToastSettings } from "@/types";

defineProps<{ settings: ToastSettings }>();

const sampleBody = "## 部署预览\n\n- API Server：✅\n- Web App：✅\n\n版本 `v1.2.3` 已就绪。";
</script>

<template>
  <div class="preview-stage">
    <div
      class="preview-card"
      :data-reduce-transparency="settings.reduceTransparency"
      :style="{ '--toast-body-size': `${settings.contentFontSize}px` }"
    >
      <div class="preview-title">部署预览</div>
      <ProgressCapsule :progress="0.62" />
      <MarkdownBody :body-markdown="sampleBody" :font-size="settings.contentFontSize" />
    </div>
  </div>
</template>

<style scoped>
.preview-stage {
  display: flex;
  justify-content: center;
  padding: 20px 12px;
  border-radius: 12px;
  background:
    linear-gradient(135deg, rgba(120, 120, 128, 0.28), rgba(60, 60, 67, 0.16)),
    repeating-linear-gradient(45deg, rgba(255, 255, 255, 0.06) 0 8px, transparent 8px 16px);
}
.preview-card {
  width: 300px;
  border-radius: 16px;
  padding: 14px 16px;
  background: rgba(245, 245, 247, 0.72);
  backdrop-filter: blur(30px) saturate(1.6);
  border: 1px solid rgba(0, 0, 0, 0.1);
  box-shadow: 0 8px 28px rgba(0, 0, 0, 0.18);
  color: #000;
}
.preview-card[data-reduce-transparency="true"] {
  backdrop-filter: none;
  background: rgb(245, 245, 247);
}
.preview-title {
  font-size: 13px;
  font-weight: 600;
  margin-bottom: 4px;
}
</style>
