<script setup lang="ts">
/**
 * 通知中心本体。窗口是透明的（tauri.conf.json: transparent +
 * macOSPrivateApi），整个 App 只有这一棵组件树——没有主窗口、
 * 没有 Dock 图标（Rust 启动时设为 accessory 激活策略）。
 */
import ToastStack from "@/components/toast/ToastStack.vue";

/**
 * 调试纯色模式：VITE_DEBUG_SOLID=1（.env）。
 *
 * 毛玻璃在亮色壁纸下难辨，调试期用 DOM 纯色盖住原生材质面。
 * 默认**关**——开着的话整张卡被不透明底色盖住，下面那套
 * NSVisualEffectView 机制等于被静音，既看不见也验不了。
 */
const debugSolid = import.meta.env.VITE_DEBUG_SOLID === "1";
</script>

<template>
  <div :data-debug-solid="debugSolid" class="h-screen w-screen">
    <ToastStack />
  </div>
</template>
