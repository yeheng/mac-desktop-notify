/**
 * 所有 Tauri 调用的唯一入口。
 *
 * 失败必须**看得见**。以前每个调用都是 `void invoke(...)`：失败只变成一个
 * 没人看的 unhandled rejection——设置没保存、历史没加载、动作没点着，界面上
 * 一点痕迹都没有。现在失败会被推成一条本地诊断通知（Rust 的 notify_error
 * 命令），走的是和「动作回调失败」同一条路。
 */
import { invoke } from "@tauri-apps/api/core";

export type InvokeResult<T> =
  | { ok: true; value: T }
  | { ok: false; error: string };

function reasonOf(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === "string") return e;
  try {
    return JSON.stringify(e);
  } catch {
    return String(e);
  }
}

/**
 * 调用一个 Tauri 命令；失败时推一条诊断通知。
 *
 * @param context 失败时给用户看的一句话（哪一步失败了）。省略则只报原因。
 */
export async function invokeSafe<T>(
  command: string,
  args?: Record<string, unknown>,
  context?: string,
): Promise<InvokeResult<T>> {
  try {
    const value = await invoke<T>(command, args);
    return { ok: true, value };
  } catch (e) {
    const error = reasonOf(e);
    console.error(`[invoke] ${command} failed`, e);
    try {
      await invoke("notify_error", {
        message: context ? `${context}\n\n${error}` : error,
      });
    } catch {
      // 连诊断都送不出去（窗口正在销毁）：只剩控制台这一条路了。
    }
    return { ok: false, error };
  }
}

/**
 * 高频路径的调用（每帧的帧上报、鼠标悬停）：失败只记日志，**不**推通知。
 *
 * 每帧失败一次就推一条诊断 = 把用户的屏幕刷满通知。悬停同理——鼠标在卡
 * 上来回移动就能刷出几十条。这些失败本身也不需要用户处理。
 */
export async function invokeQuiet<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<InvokeResult<T>> {
  try {
    const value = await invoke<T>(command, args);
    return { ok: true, value };
  } catch (e) {
    console.error(`[invoke] ${command} failed`, e);
    return { ok: false, error: reasonOf(e) };
  }
}
