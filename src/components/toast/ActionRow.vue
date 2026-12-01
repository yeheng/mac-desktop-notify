<script setup lang="ts">
/**
 * Swift MessageCards.ActionRow：第一个按钮渲染为主按钮（系统强调色），
 * 其余为 label 色盥洗。`wantsComment` 的按钮不直接点火——先开一行批注
 * （&input=1），提交时回执才带上 comment。
 *
 * 批注行需要键盘：非激活面板平时不是 key window，字段开合时向 Rust 借还
 * key 状态（Swift ToastPresenter.setCommentEditing 的同款处理）。历史窗
 * 是普通窗口、自带键盘，borrowKeys=false 跳过借还（Swift 同款注释）。
 *
 * 执行器可注入：toast 卡走 toastStore，历史行走 settingsStore 的
 * perform_action 命令（Swift 的 ActionRow 也是按调用方给 perform 闭包）。
 */
import { nextTick, onBeforeUnmount, ref } from "vue";
import { toastStore } from "@/stores/notifications";
import type { NotificationAction } from "@/types";

const props = withDefaults(
  defineProps<{
    cardId: string;
    actions: NotificationAction[];
    /** 动作执行出口；缺省走 toastStore（toast 窗）。 */
    performer?: (cardId: string, action: NotificationAction, comment?: string) => void;
    /** 批注框开合时是否向 Rust 借还键盘（toast 面板 true，历史窗 false）。 */
    borrowKeys?: boolean;
  }>(),
  {
    performer: (cardId, action, comment) => toastStore.performAction(cardId, action, comment),
    borrowKeys: true,
  },
);

const pending = ref<number | null>(null);
const comment = ref("");
const input = ref<HTMLInputElement | null>(null);

function request(index: number) {
  const action = props.actions[index];
  if (!action) return;
  if (!action.wantsComment) {
    props.performer(props.cardId, action);
    return;
  }
  pending.value = index;
  comment.value = "";
  void nextTick(() => {
    input.value?.focus();
    if (props.borrowKeys) toastStore.borrowKey();
  });
}

function submit() {
  const index = pending.value;
  if (index === null) return;
  const action = props.actions[index];
  if (action) props.performer(props.cardId, action, comment.value);
  close();
}

function close() {
  pending.value = null;
  comment.value = "";
  if (props.borrowKeys) toastStore.releaseKey();
}

// 卡片在批注框开着的时候被退役（点别处、划走、到期）：组件卸载，
// 但面板**仍然是 key 窗口**——前台应用再也拿不到键盘焦点，不可见的面板
// 把按键全吃掉。归还必须跟着卸载走。
onBeforeUnmount(() => {
  if (pending.value !== null && props.borrowKeys) toastStore.releaseKey();
});
</script>

<template>
  <div class="toast-actions">
    <div class="toast-actions-row">
      <button
        v-for="(action, index) in actions"
        :key="index"
        class="toast-action-capsule"
        :data-primary="index === 0"
        type="button"
        :title="action.wantsComment ? `操作：${action.label}，需要填写原因` : `操作：${action.label}`"
        :aria-label="`操作：${action.label}`"
        @click.stop="request(index)"
      >
        {{ action.label }}
      </button>
    </div>
    <div v-if="pending !== null" class="toast-comment">
      <span class="toast-comment-label">{{ actions[pending]?.label }}：填写原因（可选）</span>
      <div class="toast-comment-row">
        <input
          ref="input"
          v-model="comment"
          class="toast-comment-input"
          type="text"
          placeholder="原因"
          :aria-label="`${actions[pending]?.label} 的原因`"
          @keydown.enter.stop="submit"
          @keydown.esc.stop="close"
        />
        <button class="toast-action-capsule" data-primary="true" type="button" :aria-label="`提交 ${actions[pending]?.label}`" @click.stop="submit">
          提交
        </button>
        <button class="toast-action-capsule" data-primary="false" type="button" :aria-label="`取消 ${actions[pending]?.label}`" @click.stop="close">
          取消
        </button>
      </div>
    </div>
  </div>
</template>
