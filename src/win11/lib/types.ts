/**
 * Windows 复刻壳的视图类型：presentations/history 的公共形状。
 * （组件只消费这些字段；live/history 的差异字段（dwell 等）不进视图。）
 */
import type { NotificationAction } from "@/types";

export interface WinNotif {
  id: string;
  title: string;
  bodyMarkdown: string;
  timestamp: number;
  actions: NotificationAction[];
  group: string | null;
  clickUrl: string | null;
  read: boolean;
  /** 活动 presentation（正以 toast 形式在屏）：面板里不带未读竖条——
   *  Windows 面板语义，未读呈现由 toast 本身承担。 */
  live: boolean;
}

/** 按应用分组（组内条目按时间倒序，items[0] 是最新）。 */
export interface WinGroup {
  key: string;
  items: WinNotif[];
}
