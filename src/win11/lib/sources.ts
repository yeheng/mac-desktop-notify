/**
 * group → 来源显示名 / 图标 / 色块映射。
 *
 * 数据模型里没有 app_name/app_icon 字段（CardPayload 只有 `group`），Windows
 * attribution 区的应用名与图标由这层映射承担：匹配到 group 用专属外观，
 * 未匹配回落到通用铃铛 + group 原文（或"通知"）。
 */
import {
  Bell,
  Bot,
  MessageSquare,
  Package,
  Server,
  Settings,
  Sparkles,
  Terminal,
  Zap,
  type LucideIcon,
} from "lucide-vue-next";

export interface WinSource {
  /** attribution 区显示的应用名（Windows 语义）。 */
  name: string;
  icon: LucideIcon;
  /** 16px 色块底色（Fluent 应用图标一律方形彩底）。 */
  tint: string;
}

const SOURCES: Record<string, WinSource> = {
  demo: { name: "演示", icon: Sparkles, tint: "#0078d4" },
  script: { name: "脚本", icon: Terminal, tint: "#8764b8" },
  system: { name: "系统", icon: Settings, tint: "#5d5d5d" },
  server: { name: "服务", icon: Server, tint: "#0f7b6c" },
  api: { name: "API", icon: Zap, tint: "#ca5010" },
  chat: { name: "消息", icon: MessageSquare, tint: "#036c70" },
  build: { name: "构建", icon: Package, tint: "#82591c" },
  bot: { name: "机器人", icon: Bot, tint: "#4f6bed" },
};

const FALLBACK: WinSource = { name: "通知", icon: Bell, tint: "#5d5d5d" };

export function winSource(group: string | null): WinSource {
  if (!group) return FALLBACK;
  const key = group.trim().toLowerCase();
  return SOURCES[key] ?? { name: group, icon: FALLBACK.icon, tint: FALLBACK.tint };
}
